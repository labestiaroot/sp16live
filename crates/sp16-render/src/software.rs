//! Damage-clipped `800 x 480` RGBA8 software rasterizer implementing `RendererBackend`.

use sp16_ui::{ColorRgba8, DrawCmd, FontSize, RectI16, RenderPlan, SCREEN_H, SCREEN_W};

use crate::font::{font_metrics, glyph_bitmap, sample_scaled_glyph};
use crate::png::encode_png_rgba8;
use crate::{validate_plan_and_damage, RenderError, RendererBackend};

pub const FRAMEBUFFER_BYTES: usize = (SCREEN_W as usize) * (SCREEN_H as usize) * 4;

/// Pure-Rust `800 x 480` RGBA8 software rasterizer clipped strictly to `damage` rects.
#[derive(Clone, Eq, PartialEq, Debug)]
pub struct SoftwareRasterizer {
    framebuffer: Vec<u8>,
    frames_submitted: u64,
    commands_executed: u64,
    last_revision: u64,
}

impl SoftwareRasterizer {
    pub fn new() -> Self {
        Self {
            framebuffer: vec![0u8; FRAMEBUFFER_BYTES],
            frames_submitted: 0,
            commands_executed: 0,
            last_revision: 0,
        }
    }

    #[inline]
    pub fn width(&self) -> u32 {
        u32::from(SCREEN_W)
    }

    #[inline]
    pub fn height(&self) -> u32 {
        u32::from(SCREEN_H)
    }

    #[inline]
    pub fn framebuffer(&self) -> &[u8] {
        &self.framebuffer
    }

    #[inline]
    pub fn pixel_at(&self, x: u16, y: u16) -> Option<[u8; 4]> {
        if x >= SCREEN_W || y >= SCREEN_H {
            return None;
        }
        let idx = ((y as usize) * (SCREEN_W as usize) + (x as usize)) * 4;
        if idx + 4 > self.framebuffer.len() {
            return None;
        }
        Some([
            self.framebuffer[idx],
            self.framebuffer[idx + 1],
            self.framebuffer[idx + 2],
            self.framebuffer[idx + 3],
        ])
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
        encode_png_rgba8(self.width(), self.height(), &self.framebuffer)
    }

    #[inline]
    fn blend_pixel(&mut self, x: usize, y: usize, color: ColorRgba8) {
        if x >= SCREEN_W as usize || y >= SCREEN_H as usize {
            return;
        }
        let idx = (y * (SCREEN_W as usize) + x) * 4;
        if idx + 4 > self.framebuffer.len() {
            return;
        }
        if color.a == 255 {
            self.framebuffer[idx] = color.r;
            self.framebuffer[idx + 1] = color.g;
            self.framebuffer[idx + 2] = color.b;
            self.framebuffer[idx + 3] = 255;
        } else if color.a > 0 {
            let a = u16::from(color.a);
            let inv = 255 - a;
            self.framebuffer[idx] =
                ((u16::from(color.r) * a + u16::from(self.framebuffer[idx]) * inv) / 255) as u8;
            self.framebuffer[idx + 1] =
                ((u16::from(color.g) * a + u16::from(self.framebuffer[idx + 1]) * inv) / 255) as u8;
            self.framebuffer[idx + 2] =
                ((u16::from(color.b) * a + u16::from(self.framebuffer[idx + 2]) * inv) / 255) as u8;
            self.framebuffer[idx + 3] = 255;
        }
    }

    fn fill_rect_clipped(&mut self, rect: RectI16, color: ColorRgba8, clip: RectI16) {
        let region = rect.clamp_to_screen().intersect(clip);
        if region.is_empty() {
            return;
        }
        let x0 = region.x as usize;
        let y0 = region.y as usize;
        let x1 = region.right() as usize;
        let y1 = region.bottom() as usize;

        if color.a == 255 {
            for y in y0..y1 {
                let row_base = y * (SCREEN_W as usize) * 4;
                for x in x0..x1 {
                    let idx = row_base + x * 4;
                    self.framebuffer[idx] = color.r;
                    self.framebuffer[idx + 1] = color.g;
                    self.framebuffer[idx + 2] = color.b;
                    self.framebuffer[idx + 3] = 255;
                }
            }
        } else if color.a > 0 {
            for y in y0..y1 {
                for x in x0..x1 {
                    self.blend_pixel(x, y, color);
                }
            }
        }
    }

    fn stroke_rect_clipped(
        &mut self,
        rect: RectI16,
        color: ColorRgba8,
        thickness: u8,
        clip: RectI16,
    ) {
        if rect.is_empty() {
            return;
        }
        let t = u16::from(thickness.max(1)).min(rect.w).min(rect.h);
        // Top edge
        self.fill_rect_clipped(RectI16::new(rect.x, rect.y, rect.w, t), color, clip);
        // Bottom edge
        let bot_y = rect.y + (rect.h - t) as i16;
        self.fill_rect_clipped(RectI16::new(rect.x, bot_y, rect.w, t), color, clip);
        // Left & Right inner edges
        let mid_h = rect.h.saturating_sub(t.saturating_mul(2));
        if mid_h > 0 {
            self.fill_rect_clipped(
                RectI16::new(rect.x, rect.y + t as i16, t, mid_h),
                color,
                clip,
            );
            let right_x = rect.x + (rect.w - t) as i16;
            self.fill_rect_clipped(
                RectI16::new(right_x, rect.y + t as i16, t, mid_h),
                color,
                clip,
            );
        }
    }

    fn draw_crosshair_clipped(
        &mut self,
        cx: i16,
        cy: i16,
        radius: u16,
        color: ColorRgba8,
        clip: RectI16,
    ) {
        let r = radius as i32;
        let cx_i = i32::from(cx);
        let cy_i = i32::from(cy);
        let span = (r.saturating_mul(2).saturating_add(1)).min(i32::from(SCREEN_W)) as u16;
        let h_rect = RectI16::new((cx_i - r) as i16, (cy_i - 1) as i16, span, 3);
        let v_rect = RectI16::new((cx_i - 1) as i16, (cy_i - r) as i16, 3, span);
        self.fill_rect_clipped(h_rect, color, clip);
        self.fill_rect_clipped(v_rect, color, clip);
    }

    fn draw_text_clipped(
        &mut self,
        rect: RectI16,
        text: &str,
        color: ColorRgba8,
        size: FontSize,
        clip: RectI16,
    ) {
        let text_clip = rect.clamp_to_screen().intersect(clip);
        if text_clip.is_empty() || text.is_empty() {
            return;
        }
        let (gw, gh, adv) = font_metrics(size);
        let start_x = i32::from(rect.x);
        let start_y = if usize::from(rect.h) > gh {
            i32::from(rect.y) + ((usize::from(rect.h) - gh) / 2) as i32
        } else {
            i32::from(rect.y)
        };

        let clip_x0 = i32::from(text_clip.x);
        let clip_y0 = i32::from(text_clip.y);
        let clip_x1 = text_clip.right();
        let clip_y1 = text_clip.bottom();

        let mut cursor_x = start_x;
        for ch in text.chars() {
            if cursor_x >= clip_x1 {
                break;
            }
            if cursor_x + (gw as i32) > clip_x0 {
                let bitmap = glyph_bitmap(ch);
                for dy in 0..gh {
                    let py = start_y + (dy as i32);
                    if py < clip_y0 || py >= clip_y1 {
                        continue;
                    }
                    for dx in 0..gw {
                        let px = cursor_x + (dx as i32);
                        if px < clip_x0 || px >= clip_x1 {
                            continue;
                        }
                        if sample_scaled_glyph(&bitmap, dx, dy, gw, gh) {
                            self.blend_pixel(px as usize, py as usize, color);
                        }
                    }
                }
            }
            cursor_x = cursor_x.saturating_add(adv as i32);
        }
    }
}

impl Default for SoftwareRasterizer {
    fn default() -> Self {
        Self::new()
    }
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
            for cmd in &plan.commands {
                match cmd {
                    DrawCmd::Clear { color } => {
                        self.fill_rect_clipped(RectI16::FULL_SCREEN, *color, clip);
                    }
                    DrawCmd::FillRect { rect, color } => {
                        self.fill_rect_clipped(*rect, *color, clip);
                    }
                    DrawCmd::StrokeRect {
                        rect,
                        color,
                        thickness,
                    } => {
                        self.stroke_rect_clipped(*rect, *color, *thickness, clip);
                    }
                    DrawCmd::TextLabel {
                        rect,
                        text,
                        color,
                        size,
                    } => {
                        self.draw_text_clipped(*rect, text, *color, *size, clip);
                    }
                    DrawCmd::Crosshair {
                        cx,
                        cy,
                        radius,
                        color,
                    } => {
                        self.draw_crosshair_clipped(*cx, *cy, *radius, *color, clip);
                    }
                }
            }
        }

        let cmd_count = plan.commands.len();
        self.frames_submitted = self.frames_submitted.saturating_add(1);
        self.commands_executed = self.commands_executed.saturating_add(cmd_count as u64);
        self.last_revision = plan.frame_revision;
        Ok(cmd_count)
    }
}
