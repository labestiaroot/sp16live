//! High-level Pro Instrument draw command language (`ProDrawCmd`), `ProRenderPlan`,
//! and `ProRasterizer` ready for Wave 2A flagship `800 x 480` UI composition.

use sp16_core::{LampFrame, ScreenId, SPI_LED_RGB_MAX};
use sp16_ui::{ColorRgba8, DrawCmd, RectI16, RenderPlan, SCREEN_H, SCREEN_W};

use crate::font_atlas::{TextAlign, TextStyle};
use crate::frame_diff::FrameDiff;
use crate::icons::VectorIcon;
use crate::primitives::RgbaFramebuffer;
use crate::software::SoftwareRasterizer;
use crate::{DamageTracker, RenderError, MAX_DAMAGE_RECTS};

/// Rich anti-aliased draw primitives for SP16:LIVE's commercial flagship UI.
#[derive(Clone, PartialEq, Debug)]
pub enum ProDrawCmd {
    Clear {
        color: ColorRgba8,
    },
    FillRect {
        rect: RectI16,
        color: ColorRgba8,
    },
    StrokeRect {
        rect: RectI16,
        color: ColorRgba8,
        thickness: u8,
    },
    FillRoundedRect {
        rect: RectI16,
        radius_px: f32,
        color: ColorRgba8,
    },
    StrokeRoundedRect {
        rect: RectI16,
        radius_px: f32,
        stroke_px: f32,
        color: ColorRgba8,
    },
    FillVerticalGradient {
        rect: RectI16,
        radius_px: f32,
        top_color: ColorRgba8,
        bottom_color: ColorRgba8,
    },
    DropShadow {
        rect: RectI16,
        radius_px: f32,
        blur_px: f32,
        color: ColorRgba8,
    },
    LineAa {
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        thickness: f32,
        color: ColorRgba8,
    },
    PolylineAa {
        bounds: RectI16,
        points: Vec<(f32, f32)>,
        thickness: f32,
        color: ColorRgba8,
        fill_under_color: Option<ColorRgba8>,
    },
    ArcAa {
        cx: f32,
        cy: f32,
        radius: f32,
        thickness: f32,
        start_deg: f32,
        end_deg: f32,
        color: ColorRgba8,
    },
    KnobArc {
        cx: f32,
        cy: f32,
        radius: f32,
        value_01: f32,
        bipolar: bool,
        accent: ColorRgba8,
        track_bg: ColorRgba8,
    },
    Waveform {
        rect: RectI16,
        peaks: Vec<(i8, i8)>,
        fill_color: ColorRgba8,
        crest_color: ColorRgba8,
        zero_color: ColorRgba8,
    },
    Icon {
        icon: VectorIcon,
        rect: RectI16,
        color: ColorRgba8,
    },
    Text {
        rect: RectI16,
        text: String,
        color: ColorRgba8,
        style: TextStyle,
        align: TextAlign,
        ellipsis: bool,
    },
    Crosshair {
        cx: i16,
        cy: i16,
        radius: u16,
        color: ColorRgba8,
    },
    BlitRgba {
        dst_rect: RectI16,
        src_w: u16,
        src_h: u16,
        rgba: Vec<u8>,
    },
    PushClip {
        rect: RectI16,
    },
    PopClip,
    DocumentIcon {
        rect: RectI16,
        color: ColorRgba8,
    },
    ConsoleFader {
        rect: RectI16,
        value_01: f32,
        active: bool,
    },
    LedMeter {
        rect: RectI16,
        level_01: f32,
        peak_01: f32,
        low_color: ColorRgba8,
        mid_color: ColorRgba8,
        high_color: ColorRgba8,
    },
    MiniRingKnob {
        cx: f32,
        cy: f32,
        radius: f32,
        value_01: f32,
        bipolar: bool,
        letter: char,
        active_arc: ColorRgba8,
        bg: ColorRgba8,
    },
    FooterSlider {
        rect: RectI16,
        value_01: f32,
        bipolar: bool,
        stepped_enum: bool,
        active_color: ColorRgba8,
        track_color: ColorRgba8,
    },
}

impl ProDrawCmd {
    /// Conservative screen-clamped bounding box touched by this draw command (for `FrameDiff`).
    pub fn bounds(&self) -> RectI16 {
        match self {
            Self::Clear { .. } => RectI16::FULL_SCREEN,
            Self::FillRect { rect, .. }
            | Self::StrokeRect { rect, .. }
            | Self::FillRoundedRect { rect, .. }
            | Self::StrokeRoundedRect { rect, .. }
            | Self::FillVerticalGradient { rect, .. }
            | Self::PolylineAa { bounds: rect, .. }
            | Self::Waveform { rect, .. }
            | Self::Icon { rect, .. }
            | Self::DocumentIcon { rect, .. }
            | Self::ConsoleFader { rect, .. }
            | Self::LedMeter { rect, .. }
            | Self::FooterSlider { rect, .. }
            | Self::Text { rect, .. }
            | Self::BlitRgba { dst_rect: rect, .. }
            | Self::PushClip { rect } => rect.clamp_to_screen(),
            Self::DropShadow { rect, blur_px, .. } => {
                let pad = if blur_px.is_finite() {
                    (blur_px.clamp(0.0, 64.0) * 1.25).ceil() as i32
                } else {
                    0
                };
                expand_rect_clamped(*rect, pad)
            }
            Self::LineAa {
                x0,
                y0,
                x1,
                y1,
                thickness,
                ..
            } => {
                if !x0.is_finite() || !y0.is_finite() || !x1.is_finite() || !y1.is_finite() {
                    return RectI16::new(0, 0, 0, 0);
                }
                let pad = if thickness.is_finite() {
                    thickness.max(0.0) * 0.5 + 2.0
                } else {
                    2.0
                };
                rect_from_f32_bounds(
                    x0.min(*x1) - pad,
                    y0.min(*y1) - pad,
                    x0.max(*x1) + pad,
                    y0.max(*y1) + pad,
                )
            }
            Self::ArcAa {
                cx,
                cy,
                radius,
                thickness,
                ..
            } => {
                if !cx.is_finite() || !cy.is_finite() || !radius.is_finite() {
                    return RectI16::new(0, 0, 0, 0);
                }
                let pad = radius.max(0.0)
                    + if thickness.is_finite() {
                        thickness.max(0.0) * 0.5
                    } else {
                        1.0
                    }
                    + 2.0;
                rect_from_f32_bounds(cx - pad, cy - pad, cx + pad, cy + pad)
            }
            Self::KnobArc { cx, cy, radius, .. } | Self::MiniRingKnob { cx, cy, radius, .. } => {
                if !cx.is_finite() || !cy.is_finite() || !radius.is_finite() {
                    return RectI16::new(0, 0, 0, 0);
                }
                let pad = radius.max(0.0) + 4.0;
                rect_from_f32_bounds(cx - pad, cy - pad, cx + pad, cy + pad)
            }
            Self::Crosshair { cx, cy, radius, .. } => {
                let r = i32::from(*radius).saturating_add(2);
                let x0 = i32::from(*cx) - r;
                let y0 = i32::from(*cy) - r;
                let x1 = i32::from(*cx) + r + 1;
                let y1 = i32::from(*cy) + r + 1;
                rect_from_i32_bounds(x0, y0, x1, y1)
            }
            Self::PopClip => RectI16::new(0, 0, 0, 0),
        }
    }
}

impl From<&DrawCmd> for ProDrawCmd {
    fn from(cmd: &DrawCmd) -> Self {
        match cmd {
            DrawCmd::Clear { color } => Self::Clear { color: *color },
            DrawCmd::FillRect { rect, color } => Self::FillRect {
                rect: *rect,
                color: *color,
            },
            DrawCmd::StrokeRect {
                rect,
                color,
                thickness,
            } => Self::StrokeRect {
                rect: *rect,
                color: *color,
                thickness: *thickness,
            },
            DrawCmd::TextLabel {
                rect,
                text,
                color,
                size,
            } => Self::Text {
                rect: *rect,
                text: text.clone(),
                color: *color,
                style: TextStyle::from(*size),
                align: TextAlign::Left,
                ellipsis: false,
            },
            DrawCmd::Crosshair {
                cx,
                cy,
                radius,
                color,
            } => Self::Crosshair {
                cx: *cx,
                cy: *cy,
                radius: *radius,
                color: *color,
            },
            DrawCmd::FillRoundedRect {
                rect,
                radius,
                color,
            } => Self::FillRoundedRect {
                rect: *rect,
                radius_px: f32::from(*radius),
                color: *color,
            },
            DrawCmd::StrokeRoundedRect {
                rect,
                radius,
                stroke_width,
                color,
            } => Self::StrokeRoundedRect {
                rect: *rect,
                radius_px: f32::from(*radius),
                stroke_px: f32::from((*stroke_width).max(1)),
                color: *color,
            },
            DrawCmd::FillGradientRect {
                rect,
                radius,
                top_color,
                bottom_color,
            } => Self::FillVerticalGradient {
                rect: *rect,
                radius_px: f32::from(*radius),
                top_color: *top_color,
                bottom_color: *bottom_color,
            },
            DrawCmd::DropShadow {
                rect,
                radius,
                blur,
                color,
            } => Self::DropShadow {
                rect: *rect,
                radius_px: f32::from(*radius),
                blur_px: f32::from(*blur),
                color: *color,
            },
            DrawCmd::Polyline {
                bounds,
                points,
                thickness,
                color,
                fill_under,
            } => Self::PolylineAa {
                bounds: *bounds,
                points: points
                    .iter()
                    .map(|&(px, py)| (f32::from(px), f32::from(py)))
                    .collect(),
                thickness: f32::from((*thickness).max(1)),
                color: *color,
                fill_under_color: *fill_under,
            },
            DrawCmd::KnobArc {
                cx,
                cy,
                radius,
                value_01,
                bipolar,
                accent,
                track_bg,
            } => Self::KnobArc {
                cx: f32::from(*cx),
                cy: f32::from(*cy),
                radius: f32::from(*radius),
                value_01: *value_01,
                bipolar: *bipolar,
                accent: *accent,
                track_bg: *track_bg,
            },
            DrawCmd::Waveform {
                rect,
                peaks,
                fill_color,
                crest_color,
                zero_color,
            } => Self::Waveform {
                rect: *rect,
                peaks: peaks.clone(),
                fill_color: *fill_color,
                crest_color: *crest_color,
                zero_color: *zero_color,
            },
            DrawCmd::Icon { icon, rect, color } => match icon {
                sp16_ui::UiIcon::Document => Self::DocumentIcon {
                    rect: *rect,
                    color: *color,
                },
                other => Self::Icon {
                    icon: crate::map_ui_icon(*other),
                    rect: *rect,
                    color: *color,
                },
            },
            DrawCmd::StyledText {
                rect,
                text,
                style,
                align,
                color,
            } => Self::Text {
                rect: *rect,
                text: text.clone(),
                color: *color,
                style: crate::map_ui_text_style(*style),
                align: crate::map_ui_text_align(*align),
                ellipsis: true,
            },
            DrawCmd::BlitRgba {
                rect,
                width,
                height,
                pixels,
            } => Self::BlitRgba {
                dst_rect: *rect,
                src_w: *width,
                src_h: *height,
                rgba: pixels.clone(),
            },
            DrawCmd::ConsoleFader {
                rect,
                value_01,
                active,
            } => Self::ConsoleFader {
                rect: *rect,
                value_01: *value_01,
                active: *active,
            },
            DrawCmd::LedMeter {
                rect,
                level_01,
                peak_01,
                low_color,
                mid_color,
                high_color,
            } => Self::LedMeter {
                rect: *rect,
                level_01: *level_01,
                peak_01: *peak_01,
                low_color: *low_color,
                mid_color: *mid_color,
                high_color: *high_color,
            },
            DrawCmd::MiniRingKnob {
                cx,
                cy,
                radius,
                value_01,
                bipolar,
                letter,
                active_arc,
                bg,
            } => Self::MiniRingKnob {
                cx: f32::from(*cx),
                cy: f32::from(*cy),
                radius: f32::from(*radius),
                value_01: *value_01,
                bipolar: *bipolar,
                letter: *letter,
                active_arc: *active_arc,
                bg: *bg,
            },
            DrawCmd::FooterSlider {
                rect,
                value_01,
                bipolar,
                stepped_enum,
                active_color,
                track_color,
            } => Self::FooterSlider {
                rect: *rect,
                value_01: *value_01,
                bipolar: *bipolar,
                stepped_enum: *stepped_enum,
                active_color: *active_color,
                track_color: *track_color,
            },
        }
    }
}

/// Complete frame plan using the flagship `ProDrawCmd` set.
#[derive(Clone, PartialEq, Debug)]
pub struct ProRenderPlan {
    pub frame_revision: u64,
    pub active_screen: ScreenId,
    pub full_redraw: bool,
    pub dirty_rects: Vec<RectI16>,
    pub commands: Vec<ProDrawCmd>,
    pub lamp_frame: LampFrame,
}

impl ProRenderPlan {
    pub fn new(frame_revision: u64, active_screen: ScreenId) -> Self {
        Self {
            frame_revision,
            active_screen,
            full_redraw: false,
            dirty_rects: Vec::new(),
            commands: Vec::new(),
            lamp_frame: LampFrame::new(),
        }
    }

    #[inline]
    pub fn push(&mut self, cmd: ProDrawCmd) {
        self.commands.push(cmd);
    }
}

impl From<&RenderPlan> for ProRenderPlan {
    fn from(plan: &RenderPlan) -> Self {
        Self {
            frame_revision: plan.frame_revision,
            active_screen: plan.active_screen,
            full_redraw: plan.full_redraw,
            dirty_rects: plan.dirty_rects.clone(),
            commands: plan.commands.iter().map(ProDrawCmd::from).collect(),
            lamp_frame: plan.lamp_frame,
        }
    }
}

pub(crate) fn validate_pro_plan_and_damage(
    plan: &ProRenderPlan,
    damage: &[RectI16],
) -> Result<(), RenderError> {
    if damage.len() > MAX_DAMAGE_RECTS {
        return Err(RenderError::TooManyDamageRects(damage.len()));
    }
    for &rect in damage {
        if rect.x < 0
            || rect.y < 0
            || rect.right() > i32::from(SCREEN_W)
            || rect.bottom() > i32::from(SCREEN_H)
        {
            return Err(RenderError::RectOutOfBounds(rect));
        }
    }
    for rgb in plan
        .lamp_frame
        .pads_rgb
        .iter()
        .chain(plan.lamp_frame.step_rgb.iter())
    {
        for &ch in rgb {
            if ch > SPI_LED_RGB_MAX {
                return Err(RenderError::UnsafeLedLevel(ch));
            }
        }
    }
    Ok(())
}

/// Executes a single `ProDrawCmd` onto an `RgbaFramebuffer` honoring its active clip stack.
pub fn execute_pro_cmd(surface: &mut RgbaFramebuffer, cmd: &ProDrawCmd) {
    match cmd {
        ProDrawCmd::Clear { color } => {
            surface.fill_rect(surface.bounds(), *color);
        }
        ProDrawCmd::FillRect { rect, color } => {
            surface.fill_rect(*rect, *color);
        }
        ProDrawCmd::StrokeRect {
            rect,
            color,
            thickness,
        } => {
            surface.stroke_rect(*rect, *color, *thickness);
        }
        ProDrawCmd::FillRoundedRect {
            rect,
            radius_px,
            color,
        } => {
            surface.fill_rounded_rect(*rect, *radius_px, *color);
        }
        ProDrawCmd::StrokeRoundedRect {
            rect,
            radius_px,
            stroke_px,
            color,
        } => {
            surface.stroke_rounded_rect(*rect, *radius_px, *stroke_px, *color);
        }
        ProDrawCmd::FillVerticalGradient {
            rect,
            radius_px,
            top_color,
            bottom_color,
        } => {
            surface.fill_vertical_gradient(*rect, *radius_px, *top_color, *bottom_color);
        }
        ProDrawCmd::DropShadow {
            rect,
            radius_px,
            blur_px,
            color,
        } => {
            surface.draw_drop_shadow(*rect, *radius_px, *blur_px, *color);
        }
        ProDrawCmd::LineAa {
            x0,
            y0,
            x1,
            y1,
            thickness,
            color,
        } => {
            surface.draw_line_aa(*x0, *y0, *x1, *y1, *thickness, *color);
        }
        ProDrawCmd::PolylineAa {
            bounds,
            points,
            thickness,
            color,
            fill_under_color,
        } => {
            surface.draw_polyline_aa_in_rect(
                *bounds,
                points,
                *thickness,
                *color,
                *fill_under_color,
            );
        }
        ProDrawCmd::ArcAa {
            cx,
            cy,
            radius,
            thickness,
            start_deg,
            end_deg,
            color,
        } => {
            surface.draw_arc_aa(*cx, *cy, *radius, *thickness, *start_deg, *end_deg, *color);
        }
        ProDrawCmd::KnobArc {
            cx,
            cy,
            radius,
            value_01,
            bipolar,
            accent,
            track_bg,
        } => {
            surface.draw_knob_arc(*cx, *cy, *radius, *value_01, *bipolar, *accent, *track_bg);
        }
        ProDrawCmd::Waveform {
            rect,
            peaks,
            fill_color,
            crest_color,
            zero_color,
        } => {
            surface.draw_waveform(*rect, peaks, *fill_color, *crest_color, *zero_color);
        }
        ProDrawCmd::Icon { icon, rect, color } => {
            surface.draw_icon(*icon, *rect, *color);
        }
        ProDrawCmd::Text {
            rect,
            text,
            color,
            style,
            align,
            ellipsis,
        } => {
            surface.draw_text_styled(*rect, text, *color, *style, *align, *ellipsis);
        }
        ProDrawCmd::Crosshair {
            cx,
            cy,
            radius,
            color,
        } => {
            surface.draw_crosshair(*cx, *cy, *radius, *color);
        }
        ProDrawCmd::BlitRgba {
            dst_rect,
            src_w,
            src_h,
            rgba,
        } => {
            surface.blit_rgba_scaled(rgba, *src_w, *src_h, *dst_rect);
        }
        ProDrawCmd::PushClip { rect } => {
            surface.push_clip(*rect);
        }
        ProDrawCmd::PopClip => {
            surface.pop_clip();
        }
        ProDrawCmd::DocumentIcon { rect, color } => {
            crate::VectorIcons::draw_document(surface, *rect, *color);
        }
        ProDrawCmd::ConsoleFader {
            rect,
            value_01,
            active,
        } => {
            surface.draw_console_fader(*rect, *value_01, *active);
        }
        ProDrawCmd::LedMeter {
            rect,
            level_01,
            peak_01,
            low_color,
            mid_color,
            high_color,
        } => {
            surface.draw_led_meter_vertical(
                *rect,
                *level_01,
                *peak_01,
                *low_color,
                *mid_color,
                *high_color,
            );
        }
        ProDrawCmd::MiniRingKnob {
            cx,
            cy,
            radius,
            value_01,
            bipolar,
            letter,
            active_arc,
            bg,
        } => {
            surface.draw_mini_ring_knob(
                *cx,
                *cy,
                *radius,
                *value_01,
                *bipolar,
                *letter,
                *active_arc,
                *bg,
            );
        }
        ProDrawCmd::FooterSlider {
            rect,
            value_01,
            bipolar,
            stepped_enum,
            active_color,
            track_color,
        } => {
            if *stepped_enum {
                surface.draw_footer_enum_slider(*rect, *active_color, *track_color);
            } else {
                surface.draw_footer_slider(*rect, *value_01, *bipolar, *active_color, *track_color);
            }
        }
    }
}

/// High-level Pro rasterizer combining `SoftwareRasterizer` with automatic `FrameDiff`.
#[derive(Clone, Debug, Default)]
pub struct ProRasterizer {
    rasterizer: SoftwareRasterizer,
    diff: FrameDiff,
}

impl ProRasterizer {
    pub fn new() -> Self {
        Self {
            rasterizer: SoftwareRasterizer::new(),
            diff: FrameDiff::new(),
        }
    }

    #[inline]
    pub fn rasterizer(&self) -> &SoftwareRasterizer {
        &self.rasterizer
    }

    #[inline]
    pub fn rasterizer_mut(&mut self) -> &mut SoftwareRasterizer {
        &mut self.rasterizer
    }

    #[inline]
    pub fn surface(&self) -> &RgbaFramebuffer {
        self.rasterizer.surface()
    }

    #[inline]
    pub fn surface_mut(&mut self) -> &mut RgbaFramebuffer {
        self.rasterizer.surface_mut()
    }

    #[inline]
    pub fn framebuffer(&self) -> &[u8] {
        self.rasterizer.framebuffer()
    }

    #[inline]
    pub fn pixel_at(&self, x: u16, y: u16) -> Option<[u8; 4]> {
        self.rasterizer.pixel_at(x, y)
    }

    #[inline]
    pub fn to_png(&self) -> Result<Vec<u8>, RenderError> {
        self.rasterizer.to_png()
    }

    #[inline]
    pub fn reset_diff(&mut self) {
        self.diff.reset();
    }

    /// Submits a `ProRenderPlan` clipped to explicit `damage` rectangles.
    pub fn submit_pro(
        &mut self,
        plan: &ProRenderPlan,
        damage: &[RectI16],
    ) -> Result<usize, RenderError> {
        self.rasterizer.submit_pro(plan, damage)
    }

    /// Computes minimal order-preserving dirty rectangles via `FrameDiff` and rasterizes ONLY
    /// those damaged regions (`0` raster work on idle frames!). Returns `(commands_executed, damage_rects)`.
    pub fn submit_pro_auto_diff(
        &mut self,
        plan: &ProRenderPlan,
    ) -> Result<(usize, DamageTracker), RenderError> {
        let snapshot = self.diff.clone();
        let tracker = self.diff.diff_pro_plan(plan);
        let result = if tracker.is_empty() {
            validate_pro_plan_and_damage(plan, &[]).map(|()| 0usize)
        } else {
            self.rasterizer.submit_pro(plan, tracker.rects())
        };
        match result {
            Ok(cmds) => Ok((cmds, tracker)),
            Err(err) => {
                self.diff = snapshot;
                Err(err)
            }
        }
    }

    /// Computes minimal dirty rectangles for a legacy `RenderPlan` and rasterizes ONLY damaged regions.
    pub fn submit_plan_auto_diff(
        &mut self,
        plan: &RenderPlan,
    ) -> Result<(usize, DamageTracker), RenderError> {
        let snapshot = self.diff.clone();
        let tracker = self.diff.diff_render_plan(plan);
        let result = if tracker.is_empty() {
            crate::validate_plan_and_damage(plan, &[]).map(|()| 0usize)
        } else {
            crate::RendererBackend::submit(&mut self.rasterizer, plan, tracker.rects())
        };
        match result {
            Ok(cmds) => Ok((cmds, tracker)),
            Err(err) => {
                self.diff = snapshot;
                Err(err)
            }
        }
    }
}

fn expand_rect_clamped(rect: RectI16, pad: i32) -> RectI16 {
    if rect.is_empty() {
        return RectI16::new(0, 0, 0, 0);
    }
    let x0 = i32::from(rect.x) - pad;
    let y0 = i32::from(rect.y) - pad;
    let x1 = rect.right() + pad;
    let y1 = rect.bottom() + pad;
    rect_from_i32_bounds(x0, y0, x1, y1)
}

fn rect_from_f32_bounds(x0: f32, y0: f32, x1: f32, y1: f32) -> RectI16 {
    rect_from_i32_bounds(
        x0.floor() as i32,
        y0.floor() as i32,
        x1.ceil() as i32,
        y1.ceil() as i32,
    )
}

fn rect_from_i32_bounds(x0: i32, y0: i32, x1: i32, y1: i32) -> RectI16 {
    let cx0 = x0.clamp(0, i32::from(SCREEN_W));
    let cy0 = y0.clamp(0, i32::from(SCREEN_H));
    let cx1 = x1.clamp(0, i32::from(SCREEN_W));
    let cy1 = y1.clamp(0, i32::from(SCREEN_H));
    if cx1 <= cx0 || cy1 <= cy0 {
        return RectI16::new(0, 0, 0, 0);
    }
    RectI16::new(
        cx0 as i16,
        cy0 as i16,
        (cx1 - cx0) as u16,
        (cy1 - cy0) as u16,
    )
}
