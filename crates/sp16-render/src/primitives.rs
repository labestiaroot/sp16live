//! Analytic SDF anti-aliased RGBA8 rasterizer surface (`RgbaFramebuffer` / `ProSurface`).
//!
//! Pure safe Rust, zero external runtime dependencies, strictly bounded to active clip
//! rectangles, with fast interior span fills for smooth 60 fps software rendering at `800 x 480`.

use std::f32::consts::{PI, TAU};

use sp16_ui::{ColorRgba8, RectI16, SCREEN_H, SCREEN_W};

use crate::font_atlas::{GlyphAtlas, TextAlign, TextStyle};
use crate::icons::{draw_vector_icon, VectorIcon};
use crate::png::encode_png_rgba8;
use crate::RenderError;

/// Maximum nested clip stack depth for scrollable lists and embedded plot bounds.
pub const MAX_CLIP_DEPTH: usize = 16;

/// Alias for ergonomics across `sp16-render` and Wave 2A UI layers.
pub type ProSurface = RgbaFramebuffer;

/// Owned RGBA8 rasterization surface with damage/scissor clip stack and analytic SDF primitives.
#[derive(Clone, Eq, PartialEq, Debug)]
pub struct RgbaFramebuffer {
    width: u16,
    height: u16,
    pixels: Vec<u8>,
    clip: RectI16,
    clip_stack: Vec<RectI16>,
}

impl RgbaFramebuffer {
    /// Creates a zero-initialized `800 x 480` native SP-16 RGBA8 framebuffer.
    pub fn new_screen() -> Self {
        Self::new(SCREEN_W, SCREEN_H)
    }

    /// Creates a zero-initialized RGBA8 framebuffer of arbitrary dimensions `(width, height)`.
    pub fn new(width: u16, height: u16) -> Self {
        let len = usize::from(width)
            .checked_mul(usize::from(height))
            .and_then(|pixels| pixels.checked_mul(4));
        let (width, height, len) = match len {
            Some(len) => (width, height, len),
            None => (0, 0, 0),
        };
        Self {
            width,
            height,
            pixels: vec![0u8; len],
            clip: RectI16::new(0, 0, width, height),
            clip_stack: Vec::with_capacity(4),
        }
    }

    #[inline]
    pub const fn width(&self) -> u16 {
        self.width
    }

    #[inline]
    pub const fn height(&self) -> u16 {
        self.height
    }

    #[inline]
    pub const fn bounds(&self) -> RectI16 {
        RectI16::new(0, 0, self.width, self.height)
    }

    #[inline]
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    #[inline]
    pub fn pixels_mut(&mut self) -> &mut [u8] {
        &mut self.pixels
    }

    #[inline]
    pub const fn clip(&self) -> RectI16 {
        self.clip
    }

    /// Replaces the active clip rectangle (clamped to surface bounds) and clears the clip stack.
    #[inline]
    pub fn set_clip(&mut self, rect: RectI16) {
        self.clip_stack.clear();
        self.clip = self.clamp_to_bounds(rect);
    }

    /// Resets clip to the full surface bounds and clears the clip stack.
    #[inline]
    pub fn reset_clip(&mut self) {
        self.clip_stack.clear();
        self.clip = self.bounds();
    }

    /// Pushes a nested clip rectangle intersected with the current clip.
    pub fn push_clip(&mut self, rect: RectI16) {
        if self.clip_stack.len() < MAX_CLIP_DEPTH {
            self.clip_stack.push(self.clip);
            let clamped = self.clamp_to_bounds(rect);
            self.clip = self.clip.intersect(clamped);
        }
    }

    /// Pops the most recently pushed clip rectangle.
    pub fn pop_clip(&mut self) {
        if let Some(prev) = self.clip_stack.pop() {
            self.clip = prev;
        }
    }

    #[inline]
    fn clamp_to_bounds(&self, rect: RectI16) -> RectI16 {
        if rect.is_empty() {
            return RectI16::new(0, 0, 0, 0);
        }
        let x0 = i32::from(rect.x).max(0);
        let y0 = i32::from(rect.y).max(0);
        let x1 = rect.right().min(i32::from(self.width));
        let y1 = rect.bottom().min(i32::from(self.height));
        if x1 <= x0 || y1 <= y0 {
            return RectI16::new(0, 0, 0, 0);
        }
        RectI16::new(x0 as i16, y0 as i16, (x1 - x0) as u16, (y1 - y0) as u16)
    }

    /// Reads the RGBA8 pixel at `(x, y)` if inside surface bounds.
    #[inline]
    pub fn pixel_at(&self, x: u16, y: u16) -> Option<[u8; 4]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let idx = (usize::from(y) * usize::from(self.width) + usize::from(x)) * 4;
        if idx + 4 > self.pixels.len() {
            return None;
        }
        Some([
            self.pixels[idx],
            self.pixels[idx + 1],
            self.pixels[idx + 2],
            self.pixels[idx + 3],
        ])
    }

    /// Encodes the current framebuffer into a standards-compliant RGBA8 PNG.
    pub fn to_png(&self) -> Result<Vec<u8>, RenderError> {
        encode_png_rgba8(u32::from(self.width), u32::from(self.height), &self.pixels)
    }

    /// Blends `color` scaled by coverage `cov_u8` (`0..=255`) at `(x, y)` respecting bounds.
    #[inline]
    pub fn blend_pixel_alpha(&mut self, x: usize, y: usize, color: ColorRgba8, cov_u8: u8) {
        if cov_u8 == 0 || color.a == 0 {
            return;
        }
        let w = usize::from(self.width);
        let h = usize::from(self.height);
        if x >= w || y >= h {
            return;
        }
        let idx = (y * w + x) * 4;
        if idx + 4 > self.pixels.len() {
            return;
        }
        let eff_a = if cov_u8 == 255 {
            color.a
        } else if color.a == 255 {
            cov_u8
        } else {
            ((u16::from(color.a) * u16::from(cov_u8) + 127) / 255) as u8
        };

        if eff_a == 0 {
            return;
        }
        if eff_a == 255 {
            self.pixels[idx] = color.r;
            self.pixels[idx + 1] = color.g;
            self.pixels[idx + 2] = color.b;
            self.pixels[idx + 3] = 255;
        } else {
            let a = u16::from(eff_a);
            let inv = 255 - a;
            self.pixels[idx] =
                ((u16::from(color.r) * a + u16::from(self.pixels[idx]) * inv + 127) / 255) as u8;
            self.pixels[idx + 1] =
                ((u16::from(color.g) * a + u16::from(self.pixels[idx + 1]) * inv + 127) / 255)
                    as u8;
            self.pixels[idx + 2] =
                ((u16::from(color.b) * a + u16::from(self.pixels[idx + 2]) * inv + 127) / 255)
                    as u8;
            self.pixels[idx + 3] = 255;
        }
    }

    #[inline]
    fn blend_pixel_cov(&mut self, x: usize, y: usize, color: ColorRgba8, cov: f32) {
        if cov <= 0.0 || !cov.is_finite() {
            return;
        }
        let cov_u8 = if cov >= 1.0 {
            255u8
        } else {
            (cov * 255.0 + 0.5).clamp(0.0, 255.0) as u8
        };
        self.blend_pixel_alpha(x, y, color, cov_u8);
    }

    /// Fills a sharp axis-aligned rectangle clipped to `self.clip`.
    pub fn fill_rect(&mut self, rect: RectI16, color: ColorRgba8) {
        if color.a == 0 {
            return;
        }
        let region = self.clamp_to_bounds(rect).intersect(self.clip);
        if region.is_empty() {
            return;
        }
        let x0 = region.x as usize;
        let y0 = region.y as usize;
        let x1 = region.right() as usize;
        let y1 = region.bottom() as usize;
        let stride = usize::from(self.width) * 4;

        if color.a == 255 {
            for y in y0..y1 {
                let row_base = y * stride;
                for x in x0..x1 {
                    let idx = row_base + x * 4;
                    if idx + 4 <= self.pixels.len() {
                        self.pixels[idx] = color.r;
                        self.pixels[idx + 1] = color.g;
                        self.pixels[idx + 2] = color.b;
                        self.pixels[idx + 3] = 255;
                    }
                }
            }
        } else {
            for y in y0..y1 {
                for x in x0..x1 {
                    self.blend_pixel_alpha(x, y, color, 255);
                }
            }
        }
    }

    /// Strokes a sharp axis-aligned rectangle border clipped to `self.clip`.
    pub fn stroke_rect(&mut self, rect: RectI16, color: ColorRgba8, thickness: u8) {
        if rect.is_empty() || color.a == 0 {
            return;
        }
        let t = u16::from(thickness.max(1)).min(rect.w).min(rect.h);
        self.fill_rect(RectI16::new(rect.x, rect.y, rect.w, t), color);
        let bot_y = rect.y.saturating_add((rect.h - t) as i16);
        self.fill_rect(RectI16::new(rect.x, bot_y, rect.w, t), color);
        let mid_h = rect.h.saturating_sub(t.saturating_mul(2));
        if mid_h > 0 {
            self.fill_rect(
                RectI16::new(rect.x, rect.y.saturating_add(t as i16), t, mid_h),
                color,
            );
            let right_x = rect.x.saturating_add((rect.w - t) as i16);
            self.fill_rect(
                RectI16::new(right_x, rect.y.saturating_add(t as i16), t, mid_h),
                color,
            );
        }
    }

    /// Draws an axis-aligned 3 px calibration crosshair centered at `(cx, cy)`.
    pub fn draw_crosshair(&mut self, cx: i16, cy: i16, radius: u16, color: ColorRgba8) {
        let r = i32::from(radius);
        let cx_i = i32::from(cx);
        let cy_i = i32::from(cy);
        let span = (r.saturating_mul(2).saturating_add(1)).min(i32::from(self.width)) as u16;
        let h_rect = RectI16::new((cx_i - r) as i16, (cy_i - 1) as i16, span, 3);
        let v_rect = RectI16::new((cx_i - 1) as i16, (cy_i - r) as i16, 3, span);
        self.fill_rect(h_rect, color);
        self.fill_rect(v_rect, color);
    }

    /// Analytic SDF anti-aliased rounded rectangle fill with smooth corner coverage.
    pub fn fill_rounded_rect(&mut self, rect: RectI16, radius_px: f32, color: ColorRgba8) {
        if rect.is_empty() || color.a == 0 {
            return;
        }
        let r_sanitized = if radius_px.is_finite() {
            radius_px.max(0.0)
        } else {
            0.0
        };
        if r_sanitized <= 0.25 {
            self.fill_rect(rect, color);
            return;
        }

        let region = self.clamp_to_bounds(rect).intersect(self.clip);
        if region.is_empty() {
            return;
        }

        let hx = f32::from(rect.w) * 0.5;
        let hy = f32::from(rect.h) * 0.5;
        let cx = f32::from(rect.x) + hx;
        let cy = f32::from(rect.y) + hy;
        let r = r_sanitized.min(hx).min(hy);
        let r_ceil = r.ceil() as i32 + 1;

        let inner_y0 = i32::from(rect.y) + r_ceil;
        let inner_y1 = rect.bottom() - r_ceil;
        let inner_x0 = i32::from(rect.x) + r_ceil;
        let inner_x1 = rect.right() - r_ceil;

        let x0 = i32::from(region.x);
        let y0 = i32::from(region.y);
        let x1 = region.right();
        let y1 = region.bottom();

        for y in y0..y1 {
            let py = y as f32 + 0.5;
            if y >= inner_y0 && y < inner_y1 && color.a == 255 {
                // Fast opaque interior scanline (away from rounded corners)
                let row_base = (y as usize) * usize::from(self.width) * 4;
                for x in x0..x1 {
                    let idx = row_base + (x as usize) * 4;
                    if idx + 4 <= self.pixels.len() {
                        self.pixels[idx] = color.r;
                        self.pixels[idx + 1] = color.g;
                        self.pixels[idx + 2] = color.b;
                        self.pixels[idx + 3] = 255;
                    }
                }
                continue;
            }
            for x in x0..x1 {
                // Pixels strictly between the left/right corner columns sit on straight edges
                // (or interior) where analytic coverage is identically 1.0.
                if x >= inner_x0 && x < inner_x1 {
                    self.blend_pixel_alpha(x as usize, y as usize, color, 255);
                    continue;
                }
                let px = x as f32 + 0.5;
                let d = rounded_rect_sdf(px, py, cx, cy, hx, hy, r);
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_pixel_cov(x as usize, y as usize, color, cov);
                }
            }
        }
    }

    /// Analytic SDF anti-aliased rounded rectangle border stroke.
    ///
    /// Uses a single-pass exact parallel offset (`d_in = d_out + stroke`) so `1.0 px`
    /// hairlines and thicker focus rings maintain uniform anti-aliased intensity around
    /// all four corners with zero double-bright corner overlap.
    pub fn stroke_rounded_rect(
        &mut self,
        rect: RectI16,
        radius_px: f32,
        stroke_px: f32,
        color: ColorRgba8,
    ) {
        if rect.is_empty() || color.a == 0 || !stroke_px.is_finite() || stroke_px <= 0.0 {
            return;
        }
        let r_sanitized = if radius_px.is_finite() {
            radius_px.max(0.0)
        } else {
            0.0
        };
        if r_sanitized <= 0.25 && stroke_px >= 1.0 && (stroke_px - stroke_px.round()).abs() < 0.05 {
            self.stroke_rect(rect, color, stroke_px.round().clamp(1.0, 255.0) as u8);
            return;
        }

        let region = self.clamp_to_bounds(rect).intersect(self.clip);
        if region.is_empty() {
            return;
        }

        let hx = f32::from(rect.w) * 0.5;
        let hy = f32::from(rect.h) * 0.5;
        let cx = f32::from(rect.x) + hx;
        let cy = f32::from(rect.y) + hy;
        let r_out = r_sanitized.min(hx).min(hy);
        let stroke = stroke_px.min(hx).min(hy);
        let solid_interior = stroke >= hx || stroke >= hy;

        // Skip hollow interior strictly inside the inner stroke box
        let margin = (r_out.max(stroke)).ceil() as i32 + 2;
        let skip_x0 = i32::from(rect.x) + margin;
        let skip_x1 = rect.right() - margin;
        let skip_y0 = i32::from(rect.y) + margin;
        let skip_y1 = rect.bottom() - margin;

        let x0 = i32::from(region.x);
        let y0 = i32::from(region.y);
        let x1 = region.right();
        let y1 = region.bottom();

        for y in y0..y1 {
            let py = y as f32 + 0.5;
            let in_skip_y = !solid_interior && y >= skip_y0 && y < skip_y1;
            let mut x = x0;
            while x < x1 {
                if in_skip_y && x >= skip_x0 && x < skip_x1 {
                    x = skip_x1.min(x1);
                    continue;
                }
                let px = x as f32 + 0.5;
                let d_out = rounded_rect_sdf(px, py, cx, cy, hx, hy, r_out);
                let cov_out = (0.5 - d_out).clamp(0.0, 1.0);
                if cov_out > 0.0 {
                    let cov_in = if solid_interior {
                        0.0
                    } else {
                        (0.5 - (d_out + stroke)).clamp(0.0, 1.0)
                    };
                    let cov = (cov_out - cov_in).clamp(0.0, 1.0);
                    if cov > 0.0 {
                        self.blend_pixel_cov(x as usize, y as usize, color, cov);
                    }
                }
                x += 1;
            }
        }
    }

    /// Analytic AA rounded rectangle filled with a smooth vertical gradient (`top_color -> bottom_color`).
    pub fn fill_vertical_gradient(
        &mut self,
        rect: RectI16,
        radius_px: f32,
        top_color: ColorRgba8,
        bottom_color: ColorRgba8,
    ) {
        if rect.is_empty() || (top_color.a == 0 && bottom_color.a == 0) {
            return;
        }
        let region = self.clamp_to_bounds(rect).intersect(self.clip);
        if region.is_empty() {
            return;
        }

        let hx = f32::from(rect.w) * 0.5;
        let hy = f32::from(rect.h) * 0.5;
        let cx = f32::from(rect.x) + hx;
        let cy = f32::from(rect.y) + hy;
        let r = if radius_px.is_finite() {
            radius_px.max(0.0).min(hx).min(hy)
        } else {
            0.0
        };
        let r_ceil = if r > 0.25 { r.ceil() as i32 + 1 } else { 0 };
        let inner_y0 = i32::from(rect.y) + r_ceil;
        let inner_y1 = rect.bottom() - r_ceil;

        let inv_h = 1.0 / f32::from(rect.h).max(1.0);
        let x0 = i32::from(region.x);
        let y0 = i32::from(region.y);
        let x1 = region.right();
        let y1 = region.bottom();

        for y in y0..y1 {
            let t = ((y as f32 + 0.5 - f32::from(rect.y)) * inv_h).clamp(0.0, 1.0);
            let row_color = lerp_color(top_color, bottom_color, t);
            if row_color.a == 0 {
                continue;
            }
            if r <= 0.25 || (y >= inner_y0 && y < inner_y1) {
                if row_color.a == 255 {
                    let row_base = (y as usize) * usize::from(self.width) * 4;
                    for x in x0..x1 {
                        let idx = row_base + (x as usize) * 4;
                        if idx + 4 <= self.pixels.len() {
                            self.pixels[idx] = row_color.r;
                            self.pixels[idx + 1] = row_color.g;
                            self.pixels[idx + 2] = row_color.b;
                            self.pixels[idx + 3] = 255;
                        }
                    }
                } else {
                    for x in x0..x1 {
                        self.blend_pixel_alpha(x as usize, y as usize, row_color, 255);
                    }
                }
                continue;
            }

            let py = y as f32 + 0.5;
            for x in x0..x1 {
                let px = x as f32 + 0.5;
                let d = rounded_rect_sdf(px, py, cx, cy, hx, hy, r);
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_pixel_cov(x as usize, y as usize, row_color, cov);
                }
            }
        }
    }

    /// Soft analytic SDF drop shadow around `rect` for floating modals, menus, and sheets.
    pub fn draw_drop_shadow(
        &mut self,
        rect: RectI16,
        radius_px: f32,
        blur_px: f32,
        color: ColorRgba8,
    ) {
        if rect.is_empty() || color.a == 0 {
            return;
        }
        let blur = if blur_px.is_finite() {
            blur_px.clamp(0.0, 64.0)
        } else {
            0.0
        };
        if blur <= 0.5 {
            self.fill_rounded_rect(rect, radius_px, color);
            return;
        }

        let pad = (blur * 1.25).ceil() as i32;
        let bx0 = (i32::from(rect.x) - pad).max(i32::from(self.clip.x));
        let by0 = (i32::from(rect.y) - pad).max(i32::from(self.clip.y));
        let bx1 = (rect.right() + pad).min(self.clip.right());
        let by1 = (rect.bottom() + pad).min(self.clip.bottom());
        if bx1 <= bx0 || by1 <= by0 {
            return;
        }

        let hx = f32::from(rect.w) * 0.5;
        let hy = f32::from(rect.h) * 0.5;
        let cx = f32::from(rect.x) + hx;
        let cy = f32::from(rect.y) + hy;
        let r = if radius_px.is_finite() {
            radius_px.max(0.0).min(hx).min(hy)
        } else {
            0.0
        };
        let inv_span = 1.0 / (blur * 1.5).max(1.0);

        for y in by0..by1 {
            let py = y as f32 + 0.5;
            for x in bx0..bx1 {
                let px = x as f32 + 0.5;
                let d = rounded_rect_sdf(px, py, cx, cy, hx, hy, r);
                let u = ((blur - d) * inv_span).clamp(0.0, 1.0);
                if u > 0.0 {
                    let s = u * u * (3.0 - 2.0 * u);
                    let cov = s * s;
                    self.blend_pixel_cov(x as usize, y as usize, color, cov);
                }
            }
        }
    }

    /// Analytic SDF anti-aliased filled circle.
    pub fn fill_circle_aa(&mut self, cx: f32, cy: f32, radius: f32, color: ColorRgba8) {
        if !cx.is_finite()
            || !cy.is_finite()
            || !radius.is_finite()
            || radius <= 0.0
            || color.a == 0
        {
            return;
        }
        let x0 = ((cx - radius - 1.5).floor() as i32).max(i32::from(self.clip.x));
        let y0 = ((cy - radius - 1.5).floor() as i32).max(i32::from(self.clip.y));
        let x1 = ((cx + radius + 1.5).ceil() as i32).min(self.clip.right());
        let y1 = ((cy + radius + 1.5).ceil() as i32).min(self.clip.bottom());
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        for y in y0..y1 {
            let dy = (y as f32 + 0.5) - cy;
            for x in x0..x1 {
                let dx = (x as f32 + 0.5) - cx;
                let dist = dx.hypot(dy);
                let cov = (radius + 0.5 - dist).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_pixel_cov(x as usize, y as usize, color, cov);
                }
            }
        }
    }

    /// Analytic SDF anti-aliased filled triangle (used by vector icons & directional indicators).
    pub fn fill_triangle_aa(
        &mut self,
        p0: (f32, f32),
        p1: (f32, f32),
        p2: (f32, f32),
        color: ColorRgba8,
    ) {
        if color.a == 0
            || !p0.0.is_finite()
            || !p0.1.is_finite()
            || !p1.0.is_finite()
            || !p1.1.is_finite()
            || !p2.0.is_finite()
            || !p2.1.is_finite()
        {
            return;
        }
        let min_x = p0.0.min(p1.0).min(p2.0);
        let max_x = p0.0.max(p1.0).max(p2.0);
        let min_y = p0.1.min(p1.1).min(p2.1);
        let max_y = p0.1.max(p1.1).max(p2.1);

        let x0 = ((min_x - 1.5).floor() as i32).max(i32::from(self.clip.x));
        let y0 = ((min_y - 1.5).floor() as i32).max(i32::from(self.clip.y));
        let x1 = ((max_x + 1.5).ceil() as i32).min(self.clip.right());
        let y1 = ((max_y + 1.5).ceil() as i32).min(self.clip.bottom());
        if x1 <= x0 || y1 <= y0 {
            return;
        }

        // Ensure consistent winding sign
        let area2 = (p1.0 - p0.0) * (p2.1 - p0.1) - (p1.1 - p0.1) * (p2.0 - p0.0);
        if area2.abs() < 1e-4 {
            return;
        }
        let sign = if area2 > 0.0 { 1.0 } else { -1.0 };

        for y in y0..y1 {
            let py = y as f32 + 0.5;
            for x in x0..x1 {
                let px = x as f32 + 0.5;
                let e0 = ((p1.0 - p0.0) * (py - p0.1) - (p1.1 - p0.1) * (px - p0.0)) * sign;
                let e1 = ((p2.0 - p1.0) * (py - p1.1) - (p2.1 - p1.1) * (px - p1.0)) * sign;
                let e2 = ((p0.0 - p2.0) * (py - p2.1) - (p0.1 - p2.1) * (px - p2.0)) * sign;

                let d0 = segment_distance(px, py, p0.0, p0.1, p1.0, p1.1);
                let d1 = segment_distance(px, py, p1.0, p1.1, p2.0, p2.1);
                let d2 = segment_distance(px, py, p2.0, p2.1, p0.0, p0.1);
                let edge_dist = d0.min(d1).min(d2);
                let inside = e0 >= 0.0 && e1 >= 0.0 && e2 >= 0.0;
                let sdf = if inside { -edge_dist } else { edge_dist };
                let cov = (0.5 - sdf).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_pixel_cov(x as usize, y as usize, color, cov);
                }
            }
        }
    }

    /// Analytic capsule-SDF anti-aliased line segment with smooth round end-caps.
    pub fn draw_line_aa(
        &mut self,
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        thickness: f32,
        color: ColorRgba8,
    ) {
        if color.a == 0
            || !x0.is_finite()
            || !y0.is_finite()
            || !x1.is_finite()
            || !y1.is_finite()
            || !thickness.is_finite()
            || thickness <= 0.0
        {
            return;
        }
        let half_t = thickness * 0.5;
        let pad = half_t + 1.5;
        let bx0 = ((x0.min(x1) - pad).floor() as i32).max(i32::from(self.clip.x));
        let by0 = ((y0.min(y1) - pad).floor() as i32).max(i32::from(self.clip.y));
        let bx1 = ((x0.max(x1) + pad).ceil() as i32).min(self.clip.right());
        let by1 = ((y0.max(y1) + pad).ceil() as i32).min(self.clip.bottom());
        if bx1 <= bx0 || by1 <= by0 {
            return;
        }

        for y in by0..by1 {
            let py = y as f32 + 0.5;
            for x in bx0..bx1 {
                let px = x as f32 + 0.5;
                let dist = segment_distance(px, py, x0, y0, x1, y1);
                let cov = (half_t + 0.5 - dist).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_pixel_cov(x as usize, y as usize, color, cov);
                }
            }
        }
    }

    /// Analytic anti-aliased polyline with optional translucent fill under the curve (EQ Bode,
    /// compressor transfer curve, ADSR envelope, LFO waveform, delay taps, reverb decay).
    ///
    /// Uses single-pass minimum-SDF coverage so polyline joints never double-darken!
    pub fn draw_polyline_aa(
        &mut self,
        points: &[(f32, f32)],
        thickness: f32,
        color: ColorRgba8,
        fill_under_color: Option<ColorRgba8>,
    ) {
        if points.len() < 2 || !thickness.is_finite() || thickness <= 0.0 {
            return;
        }
        let baseline_y = self.clip.bottom() as f32;
        self.draw_polyline_aa_with_baseline(points, thickness, color, fill_under_color, baseline_y);
    }

    /// Draws an anti-aliased polyline clipped to `bounds`, filling under the curve to `bounds.bottom()`.
    pub fn draw_polyline_aa_in_rect(
        &mut self,
        bounds: RectI16,
        points: &[(f32, f32)],
        thickness: f32,
        color: ColorRgba8,
        fill_under_color: Option<ColorRgba8>,
    ) {
        if bounds.is_empty() || points.len() < 2 {
            return;
        }
        self.push_clip(bounds);
        self.draw_polyline_aa_with_baseline(
            points,
            thickness,
            color,
            fill_under_color,
            bounds.bottom() as f32,
        );
        self.pop_clip();
    }

    fn draw_polyline_aa_with_baseline(
        &mut self,
        points: &[(f32, f32)],
        thickness: f32,
        color: ColorRgba8,
        fill_under_color: Option<ColorRgba8>,
        baseline_y: f32,
    ) {
        let clip_x0 = i32::from(self.clip.x);
        let clip_y0 = i32::from(self.clip.y);
        let clip_x1 = self.clip.right();
        let clip_y1 = self.clip.bottom();
        if clip_x1 <= clip_x0 || clip_y1 <= clip_y0 {
            return;
        }

        // 1. Optional translucent fill beneath each monotonic segment down to `baseline_y`
        if let Some(fill) = fill_under_color {
            if fill.a > 0 && baseline_y.is_finite() {
                let y_bot = (baseline_y.ceil() as i32).min(clip_y1);
                for win in points.windows(2) {
                    let (ax, ay) = win[0];
                    let (bx, by) = win[1];
                    if !ax.is_finite() || !ay.is_finite() || !bx.is_finite() || !by.is_finite() {
                        continue;
                    }
                    let (lx, ly, rx, ry) = if ax <= bx {
                        (ax, ay, bx, by)
                    } else {
                        (bx, by, ax, ay)
                    };
                    let dx = rx - lx;
                    if dx < 1e-4 {
                        continue;
                    }
                    let sx0 = (lx.floor() as i32).max(clip_x0);
                    let sx1 = (rx.ceil() as i32).min(clip_x1);
                    for x in sx0..sx1 {
                        let px = x as f32 + 0.5;
                        if px < lx || px > rx {
                            continue;
                        }
                        let t = ((px - lx) / dx).clamp(0.0, 1.0);
                        let curve_y = ly + t * (ry - ly);
                        let sy0 = ((curve_y - 1.0).floor() as i32).max(clip_y0);
                        let span_h = (baseline_y - curve_y).max(1.0);
                        for y in sy0..y_bot {
                            let py = y as f32 + 0.5;
                            let edge_cov = (py - curve_y + 0.5).clamp(0.0, 1.0);
                            if edge_cov > 0.0 {
                                // Gentle vertical fade from full fill alpha at curve to 25% at baseline
                                let depth = ((py - curve_y) / span_h).clamp(0.0, 1.0);
                                let fade = 1.0 - 0.75 * depth;
                                self.blend_pixel_cov(x as usize, y as usize, fill, edge_cov * fade);
                            }
                        }
                    }
                }
            }
        }

        // 2. Analytic AA polyline stroke using per-pixel min distance across segments
        if color.a == 0 {
            return;
        }
        let half_t = thickness * 0.5;
        let pad = half_t + 1.5;

        let mut min_x = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for &(px, py) in points {
            if px.is_finite() && py.is_finite() {
                min_x = min_x.min(px);
                max_x = max_x.max(px);
                min_y = min_y.min(py);
                max_y = max_y.max(py);
            }
        }
        if !min_x.is_finite() {
            return;
        }

        let bx0 = ((min_x - pad).floor() as i32).max(clip_x0);
        let by0 = ((min_y - pad).floor() as i32).max(clip_y0);
        let bx1 = ((max_x + pad).ceil() as i32).min(clip_x1);
        let by1 = ((max_y + pad).ceil() as i32).min(clip_y1);
        if bx1 <= bx0 || by1 <= by0 {
            return;
        }

        let box_w = (bx1 - bx0) as usize;
        let box_h = (by1 - by0) as usize;
        // Allocate a compact local coverage buffer only for the polyline's tight bounding box
        let mut cov_buf = vec![0u8; box_w * box_h];

        for win in points.windows(2) {
            let (ax, ay) = win[0];
            let (bx, by) = win[1];
            if !ax.is_finite() || !ay.is_finite() || !bx.is_finite() || !by.is_finite() {
                continue;
            }
            let sx0 = ((ax.min(bx) - pad).floor() as i32).max(bx0);
            let sy0 = ((ay.min(by) - pad).floor() as i32).max(by0);
            let sx1 = ((ax.max(bx) + pad).ceil() as i32).min(bx1);
            let sy1 = ((ay.max(by) + pad).ceil() as i32).min(by1);
            for y in sy0..sy1 {
                let py = y as f32 + 0.5;
                let row = ((y - by0) as usize) * box_w;
                for x in sx0..sx1 {
                    let px = x as f32 + 0.5;
                    let dist = segment_distance(px, py, ax, ay, bx, by);
                    let cov = (half_t + 0.5 - dist).clamp(0.0, 1.0);
                    if cov > 0.0 {
                        let cov_u8 = (cov * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                        let cell = &mut cov_buf[row + (x - bx0) as usize];
                        if cov_u8 > *cell {
                            *cell = cov_u8;
                        }
                    }
                }
            }
        }

        for ly in 0..box_h {
            let y = (by0 + ly as i32) as usize;
            let row = ly * box_w;
            for lx in 0..box_w {
                let cov_u8 = cov_buf[row + lx];
                if cov_u8 > 0 {
                    let x = (bx0 + lx as i32) as usize;
                    self.blend_pixel_alpha(x, y, color, cov_u8);
                }
            }
        }
    }

    /// Analytic SDF anti-aliased circular arc with round end-caps.
    ///
    /// Angles are in screen degrees clockwise from +X (`0° = 3 o'clock`, `90° = 6 o'clock`,
    /// `135° = 7:30`, `270° = 12 o'clock`, `405° = 4:30`).
    #[allow(clippy::too_many_arguments)]
    pub fn draw_arc_aa(
        &mut self,
        cx: f32,
        cy: f32,
        radius: f32,
        thickness: f32,
        start_deg: f32,
        end_deg: f32,
        color: ColorRgba8,
    ) {
        if color.a == 0
            || !cx.is_finite()
            || !cy.is_finite()
            || !radius.is_finite()
            || !thickness.is_finite()
            || !start_deg.is_finite()
            || !end_deg.is_finite()
            || radius <= 0.0
            || thickness <= 0.0
        {
            return;
        }

        let (a_start_deg, a_end_deg) = if start_deg <= end_deg {
            (start_deg, end_deg)
        } else {
            (end_deg, start_deg)
        };
        let span_deg = a_end_deg - a_start_deg;
        if span_deg <= 0.01 {
            // Degenerate arc -> crisp dot at start angle
            let rad = a_start_deg * (PI / 180.0);
            self.fill_circle_aa(
                cx + radius * rad.cos(),
                cy + radius * rad.sin(),
                thickness * 0.5,
                color,
            );
            return;
        }

        let full_circle = span_deg >= 359.9;
        let half_t = thickness * 0.5;
        let outer = radius + half_t + 1.5;

        let x0 = ((cx - outer).floor() as i32).max(i32::from(self.clip.x));
        let y0 = ((cy - outer).floor() as i32).max(i32::from(self.clip.y));
        let x1 = ((cx + outer).ceil() as i32).min(self.clip.right());
        let y1 = ((cy + outer).ceil() as i32).min(self.clip.bottom());
        if x1 <= x0 || y1 <= y0 {
            return;
        }

        let start_rad = (a_start_deg * (PI / 180.0)).rem_euclid(TAU);
        let span_rad = (span_deg * (PI / 180.0)).min(TAU);
        let end_rad = (start_rad + span_rad).rem_euclid(TAU);

        let sx = cx + radius * start_rad.cos();
        let sy = cy + radius * start_rad.sin();
        let ex = cx + radius * end_rad.cos();
        let ey = cy + radius * end_rad.sin();

        let inner_skip = (radius - half_t - 1.5).max(0.0);
        let inner_skip_sq = inner_skip * inner_skip;
        let outer_sq = outer * outer;

        for y in y0..y1 {
            let py = y as f32 + 0.5;
            let dy = py - cy;
            for x in x0..x1 {
                let px = x as f32 + 0.5;
                let dx = px - cx;
                let r_sq = dx * dx + dy * dy;
                if r_sq > outer_sq || (full_circle && r_sq < inner_skip_sq) {
                    continue;
                }
                let dist_center = r_sq.sqrt();
                let sdf = if full_circle {
                    (dist_center - radius).abs() - half_t
                } else {
                    let ang = dy.atan2(dx).rem_euclid(TAU);
                    let rel = (ang - start_rad).rem_euclid(TAU);
                    if rel <= span_rad {
                        (dist_center - radius).abs() - half_t
                    } else {
                        let ds = (px - sx).hypot(py - sy);
                        let de = (px - ex).hypot(py - ey);
                        ds.min(de) - half_t
                    }
                };
                let cov = (0.5 - sdf).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_pixel_cov(x as usize, y as usize, color, cov);
                }
            }
        }
    }

    /// Draws a commercial-grade 270° rotary encoder ring (`135°..=405°`) with value arc,
    /// optional bipolar 12 o'clock origin, recessed dial cap, and crisp pointer needle.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_knob_arc(
        &mut self,
        cx: f32,
        cy: f32,
        radius: f32,
        value_01: f32,
        bipolar: bool,
        accent: ColorRgba8,
        track_bg: ColorRgba8,
    ) {
        if !cx.is_finite() || !cy.is_finite() || !radius.is_finite() || radius < 4.0 {
            return;
        }
        let v = if value_01.is_finite() {
            value_01.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let thickness = (radius * 0.22).clamp(2.2, 6.0);
        let arc_r = (radius - thickness * 0.5).max(2.0);
        let start_deg = 135.0;
        let end_deg = 405.0;
        let val_deg = start_deg + v * 270.0;

        // Subtle recessed inner hardware dial cap
        let cap_r = (arc_r - thickness * 0.85).max(1.5);
        self.fill_circle_aa(cx, cy, cap_r, ColorRgba8::rgba(22, 28, 40, 230));

        // 270° track background arc
        self.draw_arc_aa(cx, cy, arc_r, thickness, start_deg, end_deg, track_bg);

        // Active accent value arc
        if bipolar {
            let center_deg = 270.0;
            if (val_deg - center_deg).abs() > 0.5 {
                let (a0, a1) = if val_deg < center_deg {
                    (val_deg, center_deg)
                } else {
                    (center_deg, val_deg)
                };
                self.draw_arc_aa(cx, cy, arc_r, thickness, a0, a1, accent);
            } else {
                // Crisp center detent pip at 12 o'clock
                self.fill_circle_aa(cx, cy - arc_r, thickness * 0.55, accent);
            }
        } else if v > 0.002 {
            self.draw_arc_aa(cx, cy, arc_r, thickness, start_deg, val_deg, accent);
        }

        // Crisp pointer indicator line from inner cap toward active angle
        let rad = val_deg * (PI / 180.0);
        let p_in = cap_r * 0.28;
        let p_out = cap_r * 0.88;
        let needle_t = (thickness * 0.55).clamp(1.4, 2.8);
        self.draw_line_aa(
            cx + p_in * rad.cos(),
            cy + p_in * rad.sin(),
            cx + p_out * rad.cos(),
            cy + p_out * rad.sin(),
            needle_t,
            ColorRgba8::rgb(240, 246, 252),
        );
    }

    /// Draws a true min/max PCM sample waveform with zero-axis line, filled body, and AA crest.
    pub fn draw_waveform(
        &mut self,
        rect: RectI16,
        peaks: &[(i8, i8)],
        fill_color: ColorRgba8,
        crest_color: ColorRgba8,
        zero_color: ColorRgba8,
    ) {
        if rect.is_empty() {
            return;
        }
        let region = self.clamp_to_bounds(rect).intersect(self.clip);
        if region.is_empty() {
            return;
        }
        let mid_y = f32::from(rect.y) + f32::from(rect.h) * 0.5;
        let half_h = (f32::from(rect.h) * 0.5 - 1.0).max(1.0);

        // Zero-crossing horizontal reference line
        if zero_color.a > 0 {
            self.fill_rect(
                RectI16::new(rect.x, mid_y.round() as i16, rect.w, 1),
                zero_color,
            );
        }

        if peaks.is_empty() {
            return;
        }

        let w = usize::from(rect.w);
        let n = peaks.len();
        let mut top_pts: Vec<(f32, f32)> = Vec::with_capacity(w);
        let mut bot_pts: Vec<(f32, f32)> = Vec::with_capacity(w);

        let clip_x0 = i32::from(region.x);
        let clip_x1 = region.right();
        let clip_y0 = i32::from(region.y);
        let clip_y1 = region.bottom();

        for col in 0..w {
            let x_i32 = i32::from(rect.x) + col as i32;
            let bin_start = (col * n) / w;
            let bin_end = (((col + 1) * n) / w).max(bin_start + 1).min(n);

            let mut lo: i8 = 127;
            let mut hi: i8 = -128;
            for &(p_min, p_max) in &peaks[bin_start..bin_end] {
                let a = p_min.min(p_max);
                let b = p_min.max(p_max);
                if a < lo {
                    lo = a;
                }
                if b > hi {
                    hi = b;
                }
            }

            // Positive amplitude goes UP (-Y), negative amplitude goes DOWN (+Y)
            let y_top = (mid_y - (f32::from(hi) / 127.0) * half_h)
                .clamp(f32::from(rect.y), rect.bottom() as f32 - 1.0);
            let y_bot = (mid_y - (f32::from(lo) / 128.0) * half_h)
                .clamp(f32::from(rect.y), rect.bottom() as f32 - 1.0);

            top_pts.push((x_i32 as f32 + 0.5, y_top));
            bot_pts.push((x_i32 as f32 + 0.5, y_bot));

            if fill_color.a > 0 && x_i32 >= clip_x0 && x_i32 < clip_x1 {
                let sy0 = (y_top.floor() as i32).max(clip_y0);
                let sy1 = (y_bot.ceil() as i32).max(sy0 + 1).min(clip_y1);
                for y in sy0..sy1 {
                    self.blend_pixel_alpha(x_i32 as usize, y as usize, fill_color, 255);
                }
            }
        }

        if crest_color.a > 0 && top_pts.len() >= 2 {
            self.push_clip(rect);
            self.draw_polyline_aa_with_baseline(&top_pts, 1.35, crest_color, None, mid_y);
            self.draw_polyline_aa_with_baseline(&bot_pts, 1.35, crest_color, None, mid_y);
            self.pop_clip();
        }
    }

    /// Renders a crisp vector-rasterized icon scaled cleanly to `rect`.
    pub fn draw_icon(&mut self, icon_id: VectorIcon, rect: RectI16, color: ColorRgba8) {
        draw_vector_icon(self, icon_id, rect, color);
    }

    /// Renders 8-bit anti-aliased text from the shared `GlyphAtlas`, vertically centered in `rect`.
    pub fn draw_text_styled(
        &mut self,
        rect: RectI16,
        text: &str,
        color: ColorRgba8,
        style: TextStyle,
        align: TextAlign,
        ellipsis: bool,
    ) {
        if text.is_empty() || color.a == 0 {
            return;
        }
        let text_clip = self.clamp_to_bounds(rect).intersect(self.clip);
        if text_clip.is_empty() {
            return;
        }

        let atlas = GlyphAtlas::global();
        let owned: String;
        let render_str: &str = if ellipsis {
            owned = atlas.truncate_with_ellipsis(text, style, rect.w);
            &owned
        } else {
            text
        };
        if render_str.is_empty() {
            return;
        }

        let (text_w, line_h) = atlas.measure_text(render_str, style);
        let start_x: i32 = match align {
            TextAlign::Left => i32::from(rect.x),
            TextAlign::Center => i32::from(rect.x) + ((i32::from(rect.w) - i32::from(text_w)) / 2),
            TextAlign::Right => i32::from(rect.x) + (i32::from(rect.w) - i32::from(text_w)),
        };
        let start_y: i32 = i32::from(rect.y) + ((i32::from(rect.h) - i32::from(line_h)) / 2);

        let clip_x0 = i32::from(text_clip.x);
        let clip_y0 = i32::from(text_clip.y);
        let clip_x1 = text_clip.right();
        let clip_y1 = text_clip.bottom();

        let atlas_w = usize::from(atlas.width());
        let atlas_alpha = atlas.alpha_pixels();

        let mut cursor_x = start_x;
        for ch in render_str.chars() {
            let g = atlas.glyph(style, ch);
            if g.w > 0 && g.h > 0 {
                let gx0 = cursor_x + i32::from(g.bearing_x);
                let gy0 = start_y + i32::from(g.bearing_y);
                let gx1 = gx0 + i32::from(g.w);
                let gy1 = gy0 + i32::from(g.h);

                if gx1 > clip_x0 && gx0 < clip_x1 && gy1 > clip_y0 && gy0 < clip_y1 {
                    let vis_x0 = gx0.max(clip_x0);
                    let vis_y0 = gy0.max(clip_y0);
                    let vis_x1 = gx1.min(clip_x1);
                    let vis_y1 = gy1.min(clip_y1);

                    for py in vis_y0..vis_y1 {
                        let sy = usize::from(g.atlas_y) + (py - gy0) as usize;
                        let atlas_row = sy * atlas_w;
                        for px in vis_x0..vis_x1 {
                            let sx = usize::from(g.atlas_x) + (px - gx0) as usize;
                            let alpha = atlas_alpha.get(atlas_row + sx).copied().unwrap_or(0);
                            if alpha > 0 {
                                self.blend_pixel_alpha(px as usize, py as usize, color, alpha);
                            }
                        }
                    }
                }
            }
            cursor_x = cursor_x.saturating_add(i32::from(g.advance_x));
            if cursor_x >= clip_x1 {
                break;
            }
        }
    }

    /// Blits an external RGBA8 image (e.g., embedded CLAP plugin GUI) scaled with bilinear
    /// interpolation into `dst_rect`, clipped strictly to `self.clip`.
    pub fn blit_rgba_scaled(&mut self, src_rgba: &[u8], src_w: u16, src_h: u16, dst_rect: RectI16) {
        if src_w == 0 || src_h == 0 || dst_rect.is_empty() {
            return;
        }
        let Some(needed) = usize::from(src_w)
            .checked_mul(usize::from(src_h))
            .and_then(|px| px.checked_mul(4))
        else {
            return;
        };
        if src_rgba.len() < needed {
            return;
        }
        let region = self.clamp_to_bounds(dst_rect).intersect(self.clip);
        if region.is_empty() {
            return;
        }

        let rx0 = i32::from(region.x);
        let ry0 = i32::from(region.y);
        let rx1 = region.right();
        let ry1 = region.bottom();

        // Exact 1:1 fast path
        if src_w == dst_rect.w && src_h == dst_rect.h {
            let sw = usize::from(src_w);
            for y in ry0..ry1 {
                let sy = (y - i32::from(dst_rect.y)) as usize;
                for x in rx0..rx1 {
                    let sx = (x - i32::from(dst_rect.x)) as usize;
                    if let Some(idx) = sy
                        .checked_mul(sw)
                        .and_then(|row| row.checked_add(sx))
                        .and_then(|px| px.checked_mul(4))
                    {
                        if idx.checked_add(4).is_some_and(|end| end <= src_rgba.len()) {
                            let c = ColorRgba8::rgba(
                                src_rgba[idx],
                                src_rgba[idx + 1],
                                src_rgba[idx + 2],
                                src_rgba[idx + 3],
                            );
                            self.blend_pixel_alpha(x as usize, y as usize, c, 255);
                        }
                    }
                }
            }
            return;
        }

        let sw_f = f32::from(src_w);
        let sh_f = f32::from(src_h);
        let dw_f = f32::from(dst_rect.w);
        let dh_f = f32::from(dst_rect.h);
        let sw_usize = usize::from(src_w);
        let max_sx = usize::from(src_w - 1);
        let max_sy = usize::from(src_h - 1);

        for y in ry0..ry1 {
            let fy = ((y - i32::from(dst_rect.y)) as f32 + 0.5) * (sh_f / dh_f) - 0.5;
            let fy_c = fy.clamp(0.0, max_sy as f32);
            let sy0 = fy_c.floor() as usize;
            let sy1 = (sy0 + 1).min(max_sy);
            let ty = fy_c - sy0 as f32;

            for x in rx0..rx1 {
                let fx = ((x - i32::from(dst_rect.x)) as f32 + 0.5) * (sw_f / dw_f) - 0.5;
                let fx_c = fx.clamp(0.0, max_sx as f32);
                let sx0 = fx_c.floor() as usize;
                let sx1 = (sx0 + 1).min(max_sx);
                let tx = fx_c - sx0 as f32;

                let p00 = sample_rgba(src_rgba, sw_usize, sx0, sy0);
                let p10 = sample_rgba(src_rgba, sw_usize, sx1, sy0);
                let p01 = sample_rgba(src_rgba, sw_usize, sx0, sy1);
                let p11 = sample_rgba(src_rgba, sw_usize, sx1, sy1);

                let w00 = (1.0 - tx) * (1.0 - ty);
                let w10 = tx * (1.0 - ty);
                let w01 = (1.0 - tx) * ty;
                let w11 = tx * ty;

                let r = (f32::from(p00[0]) * w00
                    + f32::from(p10[0]) * w10
                    + f32::from(p01[0]) * w01
                    + f32::from(p11[0]) * w11
                    + 0.5)
                    .clamp(0.0, 255.0) as u8;
                let g = (f32::from(p00[1]) * w00
                    + f32::from(p10[1]) * w10
                    + f32::from(p01[1]) * w01
                    + f32::from(p11[1]) * w11
                    + 0.5)
                    .clamp(0.0, 255.0) as u8;
                let b = (f32::from(p00[2]) * w00
                    + f32::from(p10[2]) * w10
                    + f32::from(p01[2]) * w01
                    + f32::from(p11[2]) * w11
                    + 0.5)
                    .clamp(0.0, 255.0) as u8;
                let a = (f32::from(p00[3]) * w00
                    + f32::from(p10[3]) * w10
                    + f32::from(p01[3]) * w01
                    + f32::from(p11[3]) * w11
                    + 0.5)
                    .clamp(0.0, 255.0) as u8;

                if a > 0 {
                    self.blend_pixel_alpha(
                        x as usize,
                        y as usize,
                        ColorRgba8::rgba(r, g, b, a),
                        255,
                    );
                }
            }
        }
    }

    /// Draws a sleek studio mixer fader: `2 px` recessed dark vertical rail + horizontal
    /// `w x 5 px` crisp white/silver fader cap with a `1 px` dark center groove.
    ///
    /// `value_01` maps `0.0` to the bottom of `track_rect` and `1.0` to the top.
    pub fn draw_console_fader(&mut self, track_rect: RectI16, value_01: f32, active: bool) {
        if track_rect.w < 4 || track_rect.h < 9 {
            return;
        }
        let v = if value_01.is_finite() {
            value_01.clamp(0.0, 1.0)
        } else {
            0.0
        };

        // 1. Sleek 2 px recessed dark rail centered horizontally inside track_rect
        let rail_x = i32::from(track_rect.x) + (i32::from(track_rect.w) - 2) / 2;
        let rail_y = i32::from(track_rect.y) + 2;
        let rail_h = i32::from(track_rect.h).saturating_sub(4).max(1) as u16;
        // Subtle 1 px outer slot rim so the recessed groove reads cleanly on matte charcoal
        if track_rect.w >= 4 {
            self.fill_rect(
                RectI16::new((rail_x - 1) as i16, rail_y as i16, 4, rail_h),
                ColorRgba8::rgba(42, 48, 59, 120),
            );
        }
        self.fill_rect(
            RectI16::new(rail_x as i16, rail_y as i16, 2, rail_h),
            ColorRgba8::rgb(11, 13, 16),
        );

        // 2. Studio horizontal fader cap (w x 5 px) with 1 px dark center groove
        let cap_h: i32 = 5;
        let cap_w = i32::from(track_rect.w)
            .saturating_sub(2)
            .max(6)
            .min(i32::from(track_rect.w)) as u16;
        let cap_x = i32::from(track_rect.x) + (i32::from(track_rect.w) - i32::from(cap_w)) / 2;
        let travel_top = i32::from(track_rect.y) + 1;
        let travel_span = (i32::from(track_rect.h) - cap_h - 2).max(0);
        let cap_y = travel_top + ((1.0 - v) * travel_span as f32 + 0.5).floor() as i32;

        // Subtle 1 px dark shadow halo around cap so it floats cleanly over bright LED meters
        let halo_rect = RectI16::new(
            (cap_x - 1) as i16,
            (cap_y - 1) as i16,
            cap_w.saturating_add(2),
            (cap_h + 2) as u16,
        );
        self.fill_rounded_rect(halo_rect, 1.5, ColorRgba8::rgba(11, 13, 16, 225));

        let cap_body = if active {
            ColorRgba8::rgb(236, 240, 246)
        } else {
            ColorRgba8::rgb(198, 204, 214)
        };
        let cap_rect = RectI16::new(cap_x as i16, cap_y as i16, cap_w, cap_h as u16);
        self.fill_rounded_rect(cap_rect, 1.0, cap_body);

        // Crisp 1 px dark center groove bisecting the 5 px cap (row 2 of 0..5)
        let groove_inset = if cap_w >= 8 { 1 } else { 0 };
        let groove_w = cap_w.saturating_sub(groove_inset * 2).max(1);
        self.fill_rect(
            RectI16::new(
                (cap_x + i32::from(groove_inset)) as i16,
                (cap_y + 2) as i16,
                groove_w,
                1,
            ),
            ColorRgba8::rgb(21, 25, 32),
        );
    }

    /// Draws a slim vertical studio LED level meter with 3 dBFS color zones and a floating
    /// crisp white peak-hold tick.
    ///
    /// Thresholds match studio console ballistics:
    /// - `[0.00, 0.82]`: `low_col` (emerald `#4ADD8C`)
    /// - `(0.82, 0.95]`: `mid_col` (amber `#F7B83D`, > `-6 dBFS`)
    /// - `(0.95, 1.00]`: `high_col` (red `#F53C41`, > `-1 dBFS` / clip)
    #[allow(clippy::too_many_arguments)]
    pub fn draw_led_meter_vertical(
        &mut self,
        rect: RectI16,
        level_01: f32,
        peak_01: f32,
        low_col: ColorRgba8,
        mid_col: ColorRgba8,
        high_col: ColorRgba8,
    ) {
        if rect.is_empty() {
            return;
        }
        let lvl = if level_01.is_finite() {
            level_01.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let raw_pk = if peak_01.is_finite() {
            peak_01.clamp(0.0, 1.0)
        } else {
            0.0
        };
        // Peak-hold must never sit below the active signal bar (prevents white tick slicing
        // across the middle of an active green meter bar).
        let pk = raw_pk.max(lvl);

        // Recessed dark meter trough
        self.fill_rect(rect, ColorRgba8::rgb(20, 24, 31));

        let h_f = f32::from(rect.h);
        let bottom = rect.bottom();
        let top = i32::from(rect.y);

        // Active signal bar split across emerald / amber (-6 dB) / red (-1 dB) zones
        const MID_THR: f32 = 0.82;
        const HIGH_THR: f32 = 0.95;

        let total_px = (lvl * h_f + 0.5).floor() as i32;
        if total_px > 0 {
            let low_top = bottom - ((lvl.min(MID_THR) * h_f) + 0.5).floor() as i32;
            let low_y0 = low_top.clamp(top, bottom);
            if bottom > low_y0 {
                self.fill_rect(
                    RectI16::new(rect.x, low_y0 as i16, rect.w, (bottom - low_y0) as u16),
                    low_col,
                );
            }

            if lvl > MID_THR {
                let mid_top = bottom - ((lvl.min(HIGH_THR) * h_f) + 0.5).floor() as i32;
                let mid_y0 = mid_top.clamp(top, low_y0);
                if low_y0 > mid_y0 {
                    self.fill_rect(
                        RectI16::new(rect.x, mid_y0 as i16, rect.w, (low_y0 - mid_y0) as u16),
                        mid_col,
                    );
                }

                if lvl > HIGH_THR {
                    let hi_top = bottom - total_px;
                    let hi_y0 = hi_top.clamp(top, mid_y0);
                    if mid_y0 > hi_y0 {
                        self.fill_rect(
                            RectI16::new(rect.x, hi_y0 as i16, rect.w, (mid_y0 - hi_y0) as u16),
                            high_col,
                        );
                    }
                }
            }
        }

        // Floating crisp white peak-hold tick (always at or above active bar crest)
        if pk > 0.005 {
            let tick_h = if rect.h >= 80 { 2i32 } else { 1i32 };
            let peak_y = (bottom - (pk * h_f + 0.5).floor() as i32)
                .clamp(top, bottom.saturating_sub(tick_h));
            self.fill_rect(
                RectI16::new(rect.x, peak_y as i16, rect.w, tick_h as u16),
                ColorRgba8::rgb(232, 236, 242),
            );
        }
    }

    /// Draws a sleek dark circular mini-knob (`S` send / `P` pan) with centered Inter caption
    /// glyph and subtle thin 270° value arc.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_mini_ring_knob(
        &mut self,
        cx: f32,
        cy: f32,
        radius: f32,
        value_01: f32,
        bipolar: bool,
        letter: char,
        active_arc: ColorRgba8,
        bg: ColorRgba8,
    ) {
        if !cx.is_finite() || !cy.is_finite() || !radius.is_finite() || radius < 4.5 {
            return;
        }
        let v = if value_01.is_finite() {
            value_01.clamp(0.0, 1.0)
        } else {
            0.0
        };

        let ring_t = (radius * 0.16).clamp(1.25, 2.0);
        let arc_r = (radius - ring_t * 0.5).max(2.5);
        let body_r = (arc_r - ring_t * 0.45).max(2.0);

        // Dark circular cap body
        self.fill_circle_aa(cx, cy, body_r, bg);

        // Subtle 270° recessed track arc
        let start_deg = 135.0;
        let end_deg = 405.0;
        let val_deg = start_deg + v * 270.0;
        self.draw_arc_aa(
            cx,
            cy,
            arc_r,
            ring_t,
            start_deg,
            end_deg,
            ColorRgba8::rgb(42, 48, 59),
        );

        // Thin crisp active value arc
        let mut is_lit = false;
        if bipolar {
            let center_deg = 270.0;
            if (val_deg - center_deg).abs() > 1.0 {
                is_lit = true;
                let (a0, a1) = if val_deg < center_deg {
                    (val_deg, center_deg)
                } else {
                    (center_deg, val_deg)
                };
                self.draw_arc_aa(cx, cy, arc_r, ring_t, a0, a1, active_arc);
            } else {
                // Place 12-o'clock bipolar center detent strictly on the outer ring radius
                // (`cy - radius`) so it never collides with the centered `'P'` glyph even at `r = 7`.
                let tick_r = (ring_t * 0.45).clamp(0.6, 0.95);
                self.fill_circle_aa(cx, cy - radius, tick_r, active_arc);
            }
        } else if v > 0.005 {
            is_lit = true;
            self.draw_arc_aa(cx, cy, arc_r, ring_t, start_deg, val_deg, active_arc);
        }

        // Crisp optically cap-centered letter ('S', 'P', etc.)
        let mut utf8 = [0u8; 4];
        let glyph_str = letter.encode_utf8(&mut utf8);
        let box_d = (radius * 2.0).ceil() as u16;
        let text_rect = RectI16::new(
            (cx - f32::from(box_d) * 0.5).round() as i16,
            (cy - f32::from(box_d) * 0.5).round() as i16 + 1,
            box_d,
            box_d,
        );
        let text_col = if is_lit {
            ColorRgba8::rgb(220, 226, 235)
        } else {
            ColorRgba8::rgb(138, 146, 160)
        };
        self.draw_text_styled(
            text_rect,
            glyph_str,
            text_col,
            TextStyle::Caption,
            TextAlign::Center,
            false,
        );
    }

    /// Draws the iconic razor-thin `2 px` footer trackbar beneath centered `K1..K6` values.
    ///
    /// When `bipolar` is `true`, draws a `1 x 6 px` vertical center detent tick and fills
    /// outward from the midpoint toward `value_01`.
    pub fn draw_footer_slider(
        &mut self,
        rect: RectI16,
        value_01: f32,
        bipolar: bool,
        active_color: ColorRgba8,
        track_color: ColorRgba8,
    ) {
        if rect.w < 4 || rect.h < 2 {
            return;
        }
        let v = if value_01.is_finite() {
            value_01.clamp(0.0, 1.0)
        } else {
            0.0
        };

        let bar_h: u16 = 2;
        let bar_y = i32::from(rect.y) + (i32::from(rect.h) - i32::from(bar_h)) / 2;
        let track_rect = RectI16::new(rect.x, bar_y as i16, rect.w, bar_h);
        self.fill_rounded_rect(track_rect, 1.0, track_color);

        let w_f = f32::from(rect.w);
        if bipolar {
            let mid_x = i32::from(rect.x) + i32::from(rect.w) / 2;
            let pos_x = i32::from(rect.x) + (v * w_f + 0.5).floor() as i32;
            let fill_x0 = mid_x.min(pos_x).max(i32::from(rect.x));
            let fill_x1 = mid_x.max(pos_x).min(rect.right());
            if fill_x1 > fill_x0 {
                self.fill_rounded_rect(
                    RectI16::new(
                        fill_x0 as i16,
                        bar_y as i16,
                        (fill_x1 - fill_x0) as u16,
                        bar_h,
                    ),
                    1.0,
                    active_color,
                );
            }
            // Crisp vertical center detent tick (1 x 6 px) matching Pan / Pitch controls
            let tick_h = i32::from(rect.h).clamp(4, 6);
            let tick_y = i32::from(rect.y) + (i32::from(rect.h) - tick_h) / 2;
            self.fill_rect(
                RectI16::new(mid_x as i16, tick_y as i16, 1, tick_h as u16),
                active_color,
            );
        } else {
            let fill_w = (v * w_f + 0.5).floor().clamp(0.0, w_f) as u16;
            if fill_w > 0 {
                self.fill_rounded_rect(
                    RectI16::new(rect.x, bar_y as i16, fill_w, bar_h),
                    1.0,
                    active_color,
                );
            }
        }
    }

    /// Draws the stepped-enum footer trackbar (`2 px` hairline rail flanked by crisp `<` and `>`
    /// micro-chevrons) for discrete `K1..K6` options (`TIME STRETCH`, `LOOP`, `TRIGGER MODE`).
    pub fn draw_footer_enum_slider(
        &mut self,
        rect: RectI16,
        active_color: ColorRgba8,
        track_color: ColorRgba8,
    ) {
        if rect.w < 14 || rect.h < 4 {
            return;
        }
        let cy = f32::from(rect.y) + f32::from(rect.h) * 0.5;
        let bar_y = i32::from(rect.y) + (i32::from(rect.h) - 2) / 2;
        let chevron_pad: i32 = 6;
        let rail_x = i32::from(rect.x) + chevron_pad;
        let rail_w = i32::from(rect.w).saturating_sub(chevron_pad * 2).max(2) as u16;
        self.fill_rounded_rect(
            RectI16::new(rail_x as i16, bar_y as i16, rail_w, 2),
            1.0,
            track_color,
        );

        // Left '<' and right '>' hairline chevrons
        let lx = f32::from(rect.x) + 1.5;
        let rx = rect.right() as f32 - 1.5;
        let ch = (f32::from(rect.h) * 0.38).clamp(2.0, 3.0);
        let stroke = 1.1;
        self.draw_line_aa(lx + ch, cy - ch, lx, cy, stroke, active_color);
        self.draw_line_aa(lx, cy, lx + ch, cy + ch, stroke, active_color);
        self.draw_line_aa(rx - ch, cy - ch, rx, cy, stroke, active_color);
        self.draw_line_aa(rx, cy, rx - ch, cy + ch, stroke, active_color);
    }

    /// Rounded dark XY pad surface with crosshair grid and glowing cursor puck.
    ///
    /// `cx`/`cy` may be normalized (`0.0..=1.0`) or absolute pixels; `touched` enables the
    /// trail ring around the puck.
    pub fn draw_xy_pad(&mut self, rect: RectI16, cx: f32, cy: f32, touched: bool) {
        if rect.is_empty() || rect.w < 8 || rect.h < 8 {
            return;
        }
        let surface = ColorRgba8::rgb(0x13, 0x16, 0x1B);
        let border = ColorRgba8::rgb(0x2A, 0x30, 0x3B);
        let accent = ColorRgba8::rgb(0x56, 0x9D, 0xFF);
        self.fill_rounded_rect(rect, 6.0, surface);
        self.stroke_rounded_rect(rect, 6.0, 1.0, border);

        // Crosshair grid.
        let grid = ColorRgba8::rgba(0x2A, 0x30, 0x3B, 160);
        let mid_x = i32::from(rect.x) + i32::from(rect.w) / 2;
        let mid_y = i32::from(rect.y) + i32::from(rect.h) / 2;
        self.fill_rect(RectI16::new(rect.x, mid_y as i16, rect.w, 1), grid);
        self.fill_rect(RectI16::new(mid_x as i16, rect.y, 1, rect.h), grid);

        // Resolve cursor position (normalized or absolute).
        let px = if (0.0..=1.0).contains(&cx) {
            f32::from(rect.x) + cx * f32::from(rect.w)
        } else {
            cx
        };
        let py = if (0.0..=1.0).contains(&cy) {
            f32::from(rect.y) + cy * f32::from(rect.h)
        } else {
            cy
        };
        let clamped_x = px.clamp(f32::from(rect.x) + 4.0, rect.right() as f32 - 4.0);
        let clamped_y = py.clamp(f32::from(rect.y) + 4.0, rect.bottom() as f32 - 4.0);

        if touched {
            self.fill_circle_aa(
                clamped_x,
                clamped_y,
                9.0,
                ColorRgba8::rgba(0x56, 0x9D, 0xFF, 70),
            );
        }
        self.fill_circle_aa(clamped_x, clamped_y, 5.0, accent);
    }

    /// Segmented LED meter (discrete segments) with peak-hold invariant `pk >= lvl`.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_segmented_led_meter(
        &mut self,
        rect: RectI16,
        level_01: f32,
        peak_01: f32,
        segments: u16,
        low_color: ColorRgba8,
        mid_color: ColorRgba8,
        high_color: ColorRgba8,
    ) {
        if rect.is_empty() {
            return;
        }
        let lvl = if level_01.is_finite() {
            level_01.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let raw_pk = if peak_01.is_finite() {
            peak_01.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let pk = raw_pk.max(lvl);

        // Recessed trough.
        self.fill_rect(rect, ColorRgba8::rgb(20, 24, 31));

        let segs = segments.clamp(1, 64) as usize;
        let h_f = f32::from(rect.h);
        let seg_h = (h_f / segs as f32).max(1.0);
        let lit = (lvl * segs as f32).round() as usize;
        let peak_seg = (pk * segs as f32).round() as usize;

        for i in 0..segs {
            let y = rect.bottom() - ((i + 1) as i32) * (seg_h as i32);
            let seg_rect = RectI16::new(rect.x, y as i16, rect.w, seg_h.ceil() as u16);
            let frac = (i + 1) as f32 / segs as f32;
            let col = if frac <= 0.82 {
                low_color
            } else if frac <= 0.95 {
                mid_color
            } else {
                high_color
            };
            if i < lit {
                self.fill_rect(seg_rect, col);
            }
            // Peak hold tick.
            if i + 1 == peak_seg {
                self.fill_rect(seg_rect, ColorRgba8::rgb(232, 236, 242));
            }
        }
    }
}

#[inline]
fn sample_rgba(buf: &[u8], width: usize, x: usize, y: usize) -> [u8; 4] {
    let Some(idx) = y
        .checked_mul(width)
        .and_then(|row| row.checked_add(x))
        .and_then(|px| px.checked_mul(4))
    else {
        return [0, 0, 0, 0];
    };
    if idx.checked_add(4).is_some_and(|end| end <= buf.len()) {
        [buf[idx], buf[idx + 1], buf[idx + 2], buf[idx + 3]]
    } else {
        [0, 0, 0, 0]
    }
}

/// Exact signed distance to a rounded rectangle centered at `(cx, cy)` with half-extents `(hx, hy)`
/// and corner radius `r`. Negative inside, positive outside.
#[inline]
pub(crate) fn rounded_rect_sdf(
    px: f32,
    py: f32,
    cx: f32,
    cy: f32,
    hx: f32,
    hy: f32,
    r: f32,
) -> f32 {
    let qx = (px - cx).abs() - (hx - r);
    let qy = (py - cy).abs() - (hy - r);
    let outside = qx.max(0.0).hypot(qy.max(0.0));
    let inside = qx.max(qy).min(0.0);
    outside + inside - r
}

/// Euclidean distance from point `(px, py)` to line segment `(ax, ay) -> (bx, by)`.
#[inline]
fn segment_distance(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let dx = bx - ax;
    let dy = by - ay;
    let len_sq = dx * dx + dy * dy;
    if len_sq <= 1e-6 {
        return (px - ax).hypot(py - ay);
    }
    let t = (((px - ax) * dx + (py - ay) * dy) / len_sq).clamp(0.0, 1.0);
    let proj_x = ax + t * dx;
    let proj_y = ay + t * dy;
    (px - proj_x).hypot(py - proj_y)
}

#[inline]
fn lerp_u8(a: u8, b: u8, t: f32) -> u8 {
    let v = f32::from(a) + (f32::from(b) - f32::from(a)) * t;
    (v + 0.5).clamp(0.0, 255.0) as u8
}

#[inline]
fn lerp_color(a: ColorRgba8, b: ColorRgba8, t: f32) -> ColorRgba8 {
    ColorRgba8::rgba(
        lerp_u8(a.r, b.r, t),
        lerp_u8(a.g, b.g, t),
        lerp_u8(a.b, b.b, t),
        lerp_u8(a.a, b.a, t),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hairline_stroke_rounded_rect_has_uniform_1px_border_and_clean_interior() {
        let mut fb = RgbaFramebuffer::new(64, 48);
        let bg = ColorRgba8::rgb(11, 13, 16);
        let border = ColorRgba8::rgb(86, 157, 255);
        fb.fill_rect(fb.bounds(), bg);

        fb.stroke_rounded_rect(RectI16::new(8, 8, 40, 24), 4.0, 1.0, border);
        // Straight top border is exactly 1 px thick (y=8 lit, y=9 untouched background)
        assert_eq!(fb.pixel_at(28, 8), Some([86, 157, 255, 255]));
        assert_eq!(fb.pixel_at(28, 9), Some([11, 13, 16, 255]));
        // Straight left border is exactly 1 px thick (x=8 lit, x=9 untouched background)
        assert_eq!(fb.pixel_at(8, 20), Some([86, 157, 255, 255]));
        assert_eq!(fb.pixel_at(9, 20), Some([11, 13, 16, 255]));
        // Outer rounded corner pixel (8, 8) stays untouched background
        assert_eq!(fb.pixel_at(8, 8), Some([11, 13, 16, 255]));
        // Hollow interior untouched
        assert_eq!(fb.pixel_at(28, 20), Some([11, 13, 16, 255]));
    }

    #[test]
    fn console_fader_meter_mini_knob_and_footer_sliders_render_cleanly() {
        let mut fb = RgbaFramebuffer::new(240, 180);
        fb.fill_rect(fb.bounds(), ColorRgba8::rgb(19, 22, 27));

        // 1. Console fader: cap painted near midpoint with dark center groove
        fb.draw_console_fader(RectI16::new(10, 10, 24, 120), 0.5, true);
        let mid_y = 68u16;
        let top_cap = fb.pixel_at(22, mid_y).unwrap_or([0; 4]);
        let groove = fb.pixel_at(22, mid_y + 2).unwrap_or([255; 4]);
        assert!(
            top_cap[0] > 200,
            "Expected bright fader cap, got {top_cap:?}"
        );
        assert!(
            groove[0] < 40,
            "Expected dark 1 px center groove, got {groove:?}"
        );

        // 2. Vertical LED meter: emerald low, amber mid (> -6 dB), red high (> -1 dB), white peak
        let low = ColorRgba8::rgb(74, 221, 140);
        let mid = ColorRgba8::rgb(247, 184, 61);
        let high = ColorRgba8::rgb(245, 60, 65);
        fb.draw_led_meter_vertical(RectI16::new(48, 10, 6, 100), 0.98, 1.0, low, mid, high);
        assert_eq!(fb.pixel_at(50, 95), Some([74, 221, 140, 255]));
        assert_eq!(fb.pixel_at(50, 22), Some([247, 184, 61, 255]));
        assert_eq!(fb.pixel_at(50, 13), Some([245, 60, 65, 255]));
        assert_eq!(fb.pixel_at(50, 10), Some([232, 236, 242, 255]));

        // 3. Mini ring knob ('S' unipolar & 'P' bipolar)
        fb.draw_mini_ring_knob(
            82.0,
            30.0,
            10.0,
            0.65,
            false,
            'S',
            ColorRgba8::rgb(74, 221, 140),
            ColorRgba8::rgb(35, 40, 51),
        );
        fb.draw_mini_ring_knob(
            110.0,
            30.0,
            10.0,
            0.50,
            true,
            'P',
            ColorRgba8::rgb(86, 157, 255),
            ColorRgba8::rgb(35, 40, 51),
        );
        let knob_px = fb.pixel_at(82, 30).unwrap_or([0; 4]);
        assert!(knob_px[0] > 30);

        // 4. Footer sliders (unipolar, bipolar with center tick, and stepped enum with chevrons)
        let track = ColorRgba8::rgb(42, 48, 59);
        let active = ColorRgba8::rgb(163, 172, 186);
        fb.draw_footer_slider(RectI16::new(10, 145, 90, 8), 0.75, false, active, track);
        assert_eq!(fb.pixel_at(30, 149), Some([163, 172, 186, 255]));
        assert_eq!(fb.pixel_at(92, 149), Some([42, 48, 59, 255]));

        fb.draw_footer_slider(RectI16::new(110, 145, 90, 8), 0.5, true, active, track);
        // Bipolar center detent tick at x = 110 + 45 = 155
        assert_eq!(fb.pixel_at(155, 147), Some([163, 172, 186, 255]));

        fb.draw_footer_enum_slider(RectI16::new(10, 162, 90, 8), active, track);
        assert_eq!(fb.pixel_at(55, 166), Some([42, 48, 59, 255]));
    }

    #[test]
    fn c38_draw_xy_pad_small_rects_return_safely() {
        let mut fb = RgbaFramebuffer::new(16, 16);
        let bg = ColorRgba8::rgb(1, 2, 3);
        fb.fill_rect(fb.bounds(), bg);
        fb.draw_xy_pad(RectI16::new(0, 0, 1, 1), 0.5, 0.5, true);
        fb.draw_xy_pad(RectI16::new(0, 0, 7, 16), 0.0, 1.0, false);
        fb.draw_xy_pad(RectI16::new(0, 0, 16, 7), 0.5, 0.5, true);
        assert_eq!(fb.pixel_at(0, 0), Some([1, 2, 3, 255]));
        fb.draw_xy_pad(RectI16::new(0, 0, 8, 8), 0.5, 0.5, true);
    }

    #[test]
    fn w1_c01_blit_rgba_scaled_and_sample_rgba_checked_overflow() {
        let mut fb = RgbaFramebuffer::new(32, 32);
        let bg = ColorRgba8::rgb(12, 34, 56);
        fb.fill_rect(fb.bounds(), bg);

        // Large dimensions (u16::MAX x u16::MAX * 4 overflows 32-bit usize) with an undersized
        // buffer must return early without panicking or mutating the canvas.
        let tiny = [255u8; 16];
        fb.blit_rgba_scaled(&tiny, u16::MAX, u16::MAX, RectI16::new(0, 0, 32, 32));
        assert_eq!(fb.pixel_at(0, 0), Some([12, 34, 56, 255]));
        assert_eq!(fb.pixel_at(31, 31), Some([12, 34, 56, 255]));

        // Overflowing coordinates in `sample_rgba` must safely return transparent black.
        assert_eq!(sample_rgba(&tiny, usize::MAX, 1, 2), [0, 0, 0, 0]);
        assert_eq!(sample_rgba(&tiny, 4, usize::MAX, 0), [0, 0, 0, 0]);
        assert_eq!(sample_rgba(&tiny, 4, usize::MAX / 4, 0), [0, 0, 0, 0]);
    }
}
