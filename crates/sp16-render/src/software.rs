//! Damage-clipped `800 x 480` RGBA8 software rasterizer implementing `RendererBackend`.
//!
//! Powered by `RgbaFramebuffer` and the embedded 8-bit anti-aliased multi-size `GlyphAtlas`
//! so both legacy `RenderPlan` and flagship `ProRenderPlan` frames render with razor-sharp
//! typography and analytic SDF anti-aliased primitives.

use sp16_ui::{DrawCmd, RectI16, RenderPlan, SCREEN_H, SCREEN_W};

use crate::font_atlas::{TextAlign, TextStyle};
use crate::primitives::RgbaFramebuffer;
use crate::pro::{execute_pro_cmd, validate_pro_plan_and_damage, ProDrawCmd, ProRenderPlan};
use crate::{validate_plan_and_damage, RenderError, RendererBackend};

pub const FRAMEBUFFER_BYTES: usize = (SCREEN_W as usize) * (SCREEN_H as usize) * 4;

/// Pure-Rust `800 x 480` RGBA8 software rasterizer clipped strictly to `damage` rects.
#[derive(Clone, Eq, PartialEq, Debug)]
pub struct SoftwareRasterizer {
    surface: RgbaFramebuffer,
    frames_submitted: u64,
    commands_executed: u64,
    last_revision: u64,
}

impl SoftwareRasterizer {
    pub fn new() -> Self {
        Self {
            surface: RgbaFramebuffer::new_screen(),
            frames_submitted: 0,
            commands_executed: 0,
            last_revision: 0,
        }
    }

    #[inline]
    pub fn width(&self) -> u32 {
        u32::from(self.surface.width())
    }

    #[inline]
    pub fn height(&self) -> u32 {
        u32::from(self.surface.height())
    }

    #[inline]
    pub fn framebuffer(&self) -> &[u8] {
        self.surface.pixels()
    }

    #[inline]
    pub fn surface(&self) -> &RgbaFramebuffer {
        &self.surface
    }

    #[inline]
    pub fn surface_mut(&mut self) -> &mut RgbaFramebuffer {
        &mut self.surface
    }

    #[inline]
    pub fn pixel_at(&self, x: u16, y: u16) -> Option<[u8; 4]> {
        self.surface.pixel_at(x, y)
    }

    #[inline]
    pub const fn frames_submitted(&self) -> u64 {
        self.frames_submitted
    }

    #[inline]
    pub const fn commands_executed(&self) -> u64 {
        self.commands_executed
    }

    #[inline]
    pub const fn last_revision(&self) -> u64 {
        self.last_revision
    }

    /// Encodes the current `800 x 480` RGBA8 framebuffer into a standards-compliant PNG.
    pub fn to_png(&self) -> Result<Vec<u8>, RenderError> {
        self.surface.to_png()
    }

    /// Submits a flagship `ProRenderPlan` clipped strictly to `damage` rects.
    pub fn submit_pro(
        &mut self,
        plan: &ProRenderPlan,
        damage: &[RectI16],
    ) -> Result<usize, RenderError> {
        validate_pro_plan_and_damage(plan, damage)?;

        for &raw_clip in damage {
            let clip = raw_clip.clamp_to_screen();
            if clip.is_empty() {
                continue;
            }
            self.surface.set_clip(clip);
            for cmd in &plan.commands {
                if let Some(bounds) = pro_cmd_bounds(cmd) {
                    if !rects_intersect(bounds, clip) {
                        continue;
                    }
                }
                execute_pro_cmd(&mut self.surface, cmd);
            }
        }
        self.surface.reset_clip();

        let cmd_count = plan.commands.len();
        self.frames_submitted = self.frames_submitted.saturating_add(1);
        self.commands_executed = self.commands_executed.saturating_add(cmd_count as u64);
        self.last_revision = plan.frame_revision;
        Ok(cmd_count)
    }
}

impl Default for SoftwareRasterizer {
    fn default() -> Self {
        Self::new()
    }
}

fn pro_cmd_bounds(cmd: &ProDrawCmd) -> Option<RectI16> {
    match cmd {
        ProDrawCmd::Clear { .. } | ProDrawCmd::PushClip { .. } | ProDrawCmd::PopClip => None,
        ProDrawCmd::FillRect { .. }
        | ProDrawCmd::StrokeRect { .. }
        | ProDrawCmd::FillRoundedRect { .. }
        | ProDrawCmd::StrokeRoundedRect { .. }
        | ProDrawCmd::FillVerticalGradient { .. }
        | ProDrawCmd::DropShadow { .. }
        | ProDrawCmd::LineAa { .. }
        | ProDrawCmd::PolylineAa { .. }
        | ProDrawCmd::ArcAa { .. }
        | ProDrawCmd::KnobArc { .. }
        | ProDrawCmd::Waveform { .. }
        | ProDrawCmd::Icon { .. }
        | ProDrawCmd::Text { .. }
        | ProDrawCmd::Crosshair { .. }
        | ProDrawCmd::BlitRgba { .. }
        | ProDrawCmd::DocumentIcon { .. }
        | ProDrawCmd::ConsoleFader { .. }
        | ProDrawCmd::LedMeter { .. }
        | ProDrawCmd::MiniRingKnob { .. }
        | ProDrawCmd::FooterSlider { .. } => Some(expand_for_cull(cmd.bounds(), 4)),
    }
}

fn expand_for_cull(rect: RectI16, pad: i32) -> RectI16 {
    if rect.is_empty() {
        return RectI16::new(0, 0, 0, 0);
    }
    let x0 = (i32::from(rect.x) - pad).max(0);
    let y0 = (i32::from(rect.y) - pad).max(0);
    let x1 = (rect.right() + pad).min(i32::from(SCREEN_W));
    let y1 = (rect.bottom() + pad).min(i32::from(SCREEN_H));
    if x1 <= x0 || y1 <= y0 {
        return RectI16::new(0, 0, 0, 0);
    }
    RectI16::new(x0 as i16, y0 as i16, (x1 - x0) as u16, (y1 - y0) as u16)
}

fn rects_intersect(a: RectI16, b: RectI16) -> bool {
    a.intersects(b)
}

impl RendererBackend for SoftwareRasterizer {
    type Error = RenderError;

    fn submit(&mut self, plan: &RenderPlan, damage: &[RectI16]) -> Result<usize, Self::Error> {
        validate_plan_and_damage(plan, damage)?;

        for &raw_clip in damage {
            let clip = raw_clip.clamp_to_screen();
            if clip.is_empty() {
                continue;
            }
            self.surface.set_clip(clip);
            for cmd in &plan.commands {
                match cmd {
                    DrawCmd::Clear { color } => {
                        self.surface.fill_rect(RectI16::FULL_SCREEN, *color);
                    }
                    DrawCmd::FillRect { rect, color } => {
                        self.surface.fill_rect(*rect, *color);
                    }
                    DrawCmd::StrokeRect {
                        rect,
                        color,
                        thickness,
                    } => {
                        self.surface.stroke_rect(*rect, *color, *thickness);
                    }
                    DrawCmd::TextLabel {
                        rect,
                        text,
                        color,
                        size,
                    } => {
                        self.surface.draw_text_styled(
                            *rect,
                            text,
                            *color,
                            TextStyle::from(*size),
                            TextAlign::Left,
                            false,
                        );
                    }
                    DrawCmd::Crosshair {
                        cx,
                        cy,
                        radius,
                        color,
                    } => {
                        self.surface.draw_crosshair(*cx, *cy, *radius, *color);
                    }
                    DrawCmd::FillRoundedRect {
                        rect,
                        radius,
                        color,
                    } => {
                        self.surface
                            .fill_rounded_rect(*rect, f32::from(*radius), *color);
                    }
                    DrawCmd::StrokeRoundedRect {
                        rect,
                        radius,
                        stroke_width,
                        color,
                    } => {
                        self.surface.stroke_rounded_rect(
                            *rect,
                            f32::from(*radius),
                            f32::from((*stroke_width).max(1)),
                            *color,
                        );
                    }
                    DrawCmd::FillGradientRect {
                        rect,
                        radius,
                        top_color,
                        bottom_color,
                    } => {
                        self.surface.fill_vertical_gradient(
                            *rect,
                            f32::from(*radius),
                            *top_color,
                            *bottom_color,
                        );
                    }
                    DrawCmd::DropShadow {
                        rect,
                        radius,
                        blur,
                        color,
                    } => {
                        self.surface.draw_drop_shadow(
                            *rect,
                            f32::from(*radius),
                            f32::from(*blur),
                            *color,
                        );
                    }
                    DrawCmd::Polyline {
                        bounds,
                        points,
                        thickness,
                        color,
                        fill_under,
                    } => {
                        let pts: Vec<(f32, f32)> = points
                            .iter()
                            .map(|&(px, py)| (f32::from(px), f32::from(py)))
                            .collect();
                        self.surface.draw_polyline_aa_in_rect(
                            *bounds,
                            &pts,
                            f32::from((*thickness).max(1)),
                            *color,
                            *fill_under,
                        );
                    }
                    DrawCmd::KnobArc {
                        cx,
                        cy,
                        radius,
                        value_01,
                        bipolar,
                        accent,
                        track_bg,
                    } => {
                        self.surface.draw_knob_arc(
                            f32::from(*cx),
                            f32::from(*cy),
                            f32::from(*radius),
                            *value_01,
                            *bipolar,
                            *accent,
                            *track_bg,
                        );
                    }
                    DrawCmd::Waveform {
                        rect,
                        peaks,
                        fill_color,
                        crest_color,
                        zero_color,
                    } => {
                        self.surface.draw_waveform(
                            *rect,
                            peaks,
                            *fill_color,
                            *crest_color,
                            *zero_color,
                        );
                    }
                    DrawCmd::Icon { icon, rect, color } => {
                        crate::draw_ui_icon(&mut self.surface, *icon, *rect, *color);
                    }
                    DrawCmd::StyledText {
                        rect,
                        text,
                        style,
                        align,
                        color,
                    } => {
                        self.surface.draw_text_styled(
                            *rect,
                            text,
                            *color,
                            crate::map_ui_text_style(*style),
                            crate::map_ui_text_align(*align),
                            true,
                        );
                    }
                    DrawCmd::BlitRgba {
                        rect,
                        width,
                        height,
                        pixels,
                    } => {
                        self.surface
                            .blit_rgba_scaled(pixels, *width, *height, *rect);
                    }
                    DrawCmd::ConsoleFader {
                        rect,
                        value_01,
                        active,
                    } => {
                        self.surface.draw_console_fader(*rect, *value_01, *active);
                    }
                    DrawCmd::LedMeter {
                        rect,
                        level_01,
                        peak_01,
                        low_color,
                        mid_color,
                        high_color,
                    } => {
                        self.surface.draw_led_meter_vertical(
                            *rect,
                            *level_01,
                            *peak_01,
                            *low_color,
                            *mid_color,
                            *high_color,
                        );
                    }
                    DrawCmd::MiniRingKnob {
                        cx,
                        cy,
                        radius,
                        value_01,
                        bipolar,
                        letter,
                        active_arc,
                        bg,
                    } => {
                        self.surface.draw_mini_ring_knob(
                            f32::from(*cx),
                            f32::from(*cy),
                            f32::from(*radius),
                            *value_01,
                            *bipolar,
                            *letter,
                            *active_arc,
                            *bg,
                        );
                    }
                    DrawCmd::FooterSlider {
                        rect,
                        value_01,
                        bipolar,
                        stepped_enum,
                        active_color,
                        track_color,
                    } => {
                        if *stepped_enum {
                            self.surface.draw_footer_enum_slider(
                                *rect,
                                *active_color,
                                *track_color,
                            );
                        } else {
                            self.surface.draw_footer_slider(
                                *rect,
                                *value_01,
                                *bipolar,
                                *active_color,
                                *track_color,
                            );
                        }
                    }
                }
            }
        }
        self.surface.reset_clip();

        let cmd_count = plan.commands.len();
        self.frames_submitted = self.frames_submitted.saturating_add(1);
        self.commands_executed = self.commands_executed.saturating_add(cmd_count as u64);
        self.last_revision = plan.frame_revision;
        Ok(cmd_count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::font_atlas::{TextAlign, TextStyle};
    use crate::gles2::{Gles2Capabilities, Gles2Runtime};
    use crate::pro::ProDrawCmd;
    use sp16_core::ScreenId;
    use sp16_ui::ColorRgba8;

    #[test]
    fn pro_damage_culling_is_pixel_identical_and_software_runtime_skips_batch() {
        let mut base = ProRenderPlan::new(1, ScreenId::Home);
        base.push(ProDrawCmd::Clear {
            color: ColorRgba8::rgb(11, 14, 20),
        });

        let mut update = ProRenderPlan::new(2, ScreenId::Home);
        update.push(ProDrawCmd::FillRoundedRect {
            rect: RectI16::new(20, 20, 120, 80),
            radius_px: 8.0,
            color: ColorRgba8::rgb(28, 35, 49),
        });
        update.push(ProDrawCmd::StrokeRoundedRect {
            rect: RectI16::new(30, 30, 90, 50),
            radius_px: 6.0,
            stroke_px: 2.0,
            color: ColorRgba8::rgb(86, 157, 255),
        });
        update.push(ProDrawCmd::DropShadow {
            rect: RectI16::new(420, 180, 120, 80),
            radius_px: 6.0,
            blur_px: 8.0,
            color: ColorRgba8::rgba(0, 0, 0, 160),
        });
        update.push(ProDrawCmd::FillRect {
            rect: RectI16::new(600, 40, 140, 60),
            color: ColorRgba8::rgb(240, 120, 40),
        });
        update.push(ProDrawCmd::Text {
            rect: RectI16::new(600, 52, 140, 24),
            text: "SP16 Wave 2A".to_owned(),
            color: ColorRgba8::rgb(240, 246, 252),
            style: TextStyle::BodyStrong,
            align: TextAlign::Left,
            ellipsis: true,
        });

        let damage = [
            RectI16::new(0, 0, 200, 140),
            RectI16::new(380, 140, 200, 160),
            RectI16::new(560, 0, 240, 120),
        ];

        let mut full = SoftwareRasterizer::new();
        let mut damaged = SoftwareRasterizer::new();
        assert!(full.submit_pro(&base, &[RectI16::FULL_SCREEN]).is_ok());
        assert!(damaged.submit_pro(&base, &[RectI16::FULL_SCREEN]).is_ok());
        assert!(full.submit_pro(&update, &[RectI16::FULL_SCREEN]).is_ok());
        assert!(damaged.submit_pro(&update, &damage).is_ok());
        assert_eq!(damaged.framebuffer(), full.framebuffer());

        let mut runtime = Gles2Runtime::with_capabilities(Gles2Capabilities::software_only());
        let output = runtime.submit_pro_plan(&update);
        assert!(output.is_ok());
        if let Ok(output) = output {
            assert!(!output.skipped_idle);
            assert!(output.batch.is_none());
            assert!(output.pro_batch.is_none());
        }
        let mut expected = SoftwareRasterizer::new();
        assert!(expected
            .submit_pro(&update, &[RectI16::FULL_SCREEN])
            .is_ok());
        assert_eq!(runtime.framebuffer(), expected.framebuffer());
        assert!(runtime
            .framebuffer()
            .chunks_exact(4)
            .any(|px| px.iter().any(|&byte| byte != 0)));
    }
}
