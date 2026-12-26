#![deny(unsafe_code)]

//! Damage-tracked `800 x 480` renderer abstraction, coalescing `DamageTracker`,
//! software RGBA8 rasterizer, zero-dependency PNG encoder, and triple-buffered
//! GLES 2.0 `VboRing` + `Gles2PlanCompiler` (`ADR §4.1`).

pub mod font;
pub mod gles2;
pub mod png;
pub mod software;

use sp16_core::SPI_LED_RGB_MAX;
use sp16_ui::{RectI16, RenderPlan, SCREEN_H, SCREEN_W};

pub use gles2::{
    rect_to_egl_damage, CompiledDrawBatch, Gles2PlanCompiler, UiVertex, VboRing,
    UI_VERTEX_STRIDE_BYTES, VBO_RING_SLOTS, VBO_SLOT_CAPACITY_BYTES,
};
pub use png::{adler32, crc32_chunk, encode_png_rgba8, PNG_SIGNATURE};
pub use software::{SoftwareRasterizer, FRAMEBUFFER_BYTES};

pub const MAX_DAMAGE_RECTS: usize = 16;

#[derive(Clone, Eq, PartialEq, Debug)]
pub struct DamageTracker {
    rects: [RectI16; MAX_DAMAGE_RECTS],
    len: usize,
}

impl DamageTracker {
    #[inline]
    pub const fn new() -> Self {
        Self {
            rects: [RectI16::new(0, 0, 0, 0); MAX_DAMAGE_RECTS],
            len: 0,
        }
    }

    #[inline]
    pub fn rects(&self) -> &[RectI16] {
        &self.rects[..self.len]
    }

    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    #[inline]
    pub fn clear(&mut self) {
        self.len = 0;
    }

    pub fn mark_full_screen(&mut self) {
        self.rects[0] = RectI16::FULL_SCREEN;
        self.len = 1;
    }

    pub fn mark_dirty(&mut self, raw: RectI16) {
        let mut rect = raw.clamp_to_screen();
        if rect.is_empty() {
            return;
        }

        let mut merged_any = true;
        while merged_any {
            merged_any = false;
            let mut idx = 0;
            while idx < self.len {
                if self.rects[idx].intersects(rect) {
                    rect = self.rects[idx].union(rect).clamp_to_screen();
                    self.len -= 1;
                    self.rects[idx] = self.rects[self.len];
                    merged_any = true;
                } else {
                    idx += 1;
                }
            }
        }

        if self.len < MAX_DAMAGE_RECTS {
            self.rects[self.len] = rect;
            self.len += 1;
            return;
        }

        let mut best_idx = 0;
        let mut best_overhead = u32::MAX;
        for (idx, existing) in self.rects[..self.len].iter().enumerate() {
            let candidate = existing.union(rect);
            let overhead = candidate.area().saturating_sub(existing.area());
            if overhead < best_overhead {
                best_overhead = overhead;
                best_idx = idx;
            }
        }
        self.rects[best_idx] = self.rects[best_idx].union(rect).clamp_to_screen();
    }
}

impl Default for DamageTracker {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum RenderError {
    TooManyDamageRects(usize),
    RectOutOfBounds(RectI16),
    UnsafeLedLevel(u8),
    InvalidDimensions,
    InvalidFramebufferSize { expected: usize, actual: usize },
    VboSlotOverflow { capacity: usize, attempted: usize },
}

pub(crate) fn validate_plan_and_damage(
    plan: &RenderPlan,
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

pub trait RendererBackend {
    type Error;

    fn submit(&mut self, plan: &RenderPlan, damage: &[RectI16]) -> Result<usize, Self::Error>;
}

#[derive(Copy, Clone, Eq, PartialEq, Debug, Default)]
pub struct HeadlessRenderer {
    frames_submitted: u64,
    commands_executed: u64,
    last_revision: u64,
}

impl HeadlessRenderer {
    #[inline]
    pub const fn new() -> Self {
        Self {
            frames_submitted: 0,
            commands_executed: 0,
            last_revision: 0,
        }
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
}

impl RendererBackend for HeadlessRenderer {
    type Error = RenderError;

    fn submit(&mut self, plan: &RenderPlan, damage: &[RectI16]) -> Result<usize, Self::Error> {
        validate_plan_and_damage(plan, damage)?;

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
    use sp16_core::{LampFrame, ScreenId};
    use sp16_ui::{ColorRgba8, DrawCmd, FontSize};

    #[test]
    fn damage_tracker_coalesces_and_never_exceeds_16_rects() {
        let mut tracker = DamageTracker::new();
        for row in 0..10i16 {
            for col in 0..5i16 {
                tracker.mark_dirty(RectI16::new(col * 150, row * 45, 20, 20));
            }
        }
        assert!(!tracker.is_empty());
        assert!(tracker.rects().len() <= MAX_DAMAGE_RECTS);

        tracker.clear();
        tracker.mark_dirty(RectI16::new(10, 10, 40, 40));
        tracker.mark_dirty(RectI16::new(30, 30, 40, 40));
        assert_eq!(tracker.rects(), &[RectI16::new(10, 10, 60, 60)]);
    }

    #[test]
    fn headless_renderer_accepts_valid_plan_and_damage() {
        let plan = RenderPlan {
            frame_revision: 1,
            active_screen: ScreenId::Home,
            full_redraw: true,
            dirty_rects: vec![RectI16::FULL_SCREEN],
            commands: vec![DrawCmd::Clear {
                color: ColorRgba8::rgb(0, 0, 0),
            }],
            touch_targets: vec![RectI16::new(0, 416, 200, 64)],
            hit_targets: vec![],
            lamp_frame: LampFrame::new(),
        };
        let mut tracker = DamageTracker::new();
        tracker.mark_full_screen();

        let mut backend = HeadlessRenderer::new();
        let submitted = backend.submit(&plan, tracker.rects());
        assert_eq!(submitted, Ok(1));
        assert_eq!(backend.frames_submitted(), 1);
    }

    #[test]
    fn software_rasterizer_clips_to_damage_and_encodes_valid_800x480_png() {
        let plan = RenderPlan {
            frame_revision: 7,
            active_screen: ScreenId::TouchCal,
            full_redraw: false,
            dirty_rects: vec![RectI16::new(0, 0, 100, 100)],
            commands: vec![
                DrawCmd::Clear {
                    color: ColorRgba8::rgb(12, 16, 24),
                },
                DrawCmd::FillRect {
                    rect: RectI16::new(10, 10, 40, 40),
                    color: ColorRgba8::rgb(47, 129, 247),
                },
                DrawCmd::StrokeRect {
                    rect: RectI16::new(10, 10, 40, 40),
                    color: ColorRgba8::rgb(240, 246, 252),
                    thickness: 2,
                },
                DrawCmd::Crosshair {
                    cx: 75,
                    cy: 75,
                    radius: 12,
                    color: ColorRgba8::rgb(57, 197, 207),
                },
                DrawCmd::TextLabel {
                    rect: RectI16::new(14, 56, 80, 20),
                    text: "R01".to_owned(),
                    color: ColorRgba8::rgb(240, 246, 252),
                    size: FontSize::Badge,
                },
            ],
            touch_targets: vec![],
            hit_targets: vec![],
            lamp_frame: LampFrame::new(),
        };

        let mut rast = SoftwareRasterizer::new();
        // Clip strictly to top-left 100x100 quadrant; outside must stay untouched [0,0,0,0].
        let submitted = rast.submit(&plan, &[RectI16::new(0, 0, 100, 100)]);
        assert_eq!(submitted, Ok(5));
        assert_eq!(rast.pixel_at(10, 10), Some([240, 246, 252, 255]));
        assert_eq!(rast.pixel_at(25, 25), Some([47, 129, 247, 255]));
        assert_eq!(rast.pixel_at(75, 75), Some([57, 197, 207, 255]));
        assert_eq!(rast.pixel_at(150, 150), Some([0, 0, 0, 0]));

        // Full-screen PNG export must carry valid PNG signature, 800x480 IHDR, and IEND.
        let png = rast.to_png();
        assert!(png.is_ok());
        let Ok(bytes) = png else { return };
        assert_eq!(&bytes[0..8], &PNG_SIGNATURE);
        assert_eq!(&bytes[12..16], b"IHDR");
        let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        assert_eq!((w, h), (800, 480));
        assert_eq!(bytes[24], 8); // 8-bit
        assert_eq!(bytes[25], 6); // RGBA
        assert_eq!(&bytes[bytes.len() - 8..bytes.len() - 4], b"IEND");
        assert_eq!(&bytes[bytes.len() - 4..], &0xAE42_6082u32.to_be_bytes());
    }

    #[test]
    fn vbo_ring_rotates_3_slots_and_gles2_compiler_inverts_egl_damage_y() {
        let mut compiler = Gles2PlanCompiler::new();
        let plan = RenderPlan {
            frame_revision: 3,
            active_screen: ScreenId::Home,
            full_redraw: false,
            dirty_rects: vec![RectI16::new(4, 4, 176, 44)],
            commands: vec![
                DrawCmd::FillRect {
                    rect: RectI16::new(4, 4, 176, 44),
                    color: ColorRgba8::rgb(28, 35, 49),
                },
                DrawCmd::StrokeRect {
                    rect: RectI16::new(4, 4, 176, 44),
                    color: ColorRgba8::rgb(47, 129, 247),
                    thickness: 2,
                },
            ],
            touch_targets: vec![],
            hit_targets: vec![],
            lamp_frame: LampFrame::new(),
        };

        let damage = [RectI16::new(4, 4, 176, 44)];
        let b0 = compiler.compile(&plan, &damage);
        let b1 = compiler.compile(&plan, &damage);
        let b2 = compiler.compile(&plan, &damage);
        let b3 = compiler.compile(&plan, &damage);
        assert!(b0.is_ok() && b1.is_ok() && b2.is_ok() && b3.is_ok());

        let (Ok(b0), Ok(b1), Ok(b2), Ok(b3)) = (b0, b1, b2, b3) else {
            return;
        };
        assert_eq!(
            [b0.slot_index, b1.slot_index, b2.slot_index, b3.slot_index],
            [0, 1, 2, 0]
        );
        assert_eq!(b0.quad_count, 5); // 1 FillRect + 4 StrokeRect border quads
        assert_eq!(b0.vertex_count, 30);
        assert_eq!(b0.byte_len, 30 * UI_VERTEX_STRIDE_BYTES);
        assert!(!b0.full_swap_fallback);
        // Top-left (4, 4, 176, 44) -> bottom = 48 -> EGL inverted-Y = 480 - 48 = 432.
        assert_eq!(b0.egl_damage_rects, vec![[4, 432, 176, 44]]);
        assert_eq!(b0.scissor_rects, vec![[4, 432, 176, 44]]);
        assert_eq!(
            compiler.vbo_ring().slot_capacity_bytes(),
            VBO_SLOT_CAPACITY_BYTES
        );
    }

    #[test]
    fn png_encoder_rejects_bad_dimensions_or_buffer_size() {
        assert_eq!(
            encode_png_rgba8(0, 10, &[]),
            Err(RenderError::InvalidDimensions)
        );
        assert_eq!(
            encode_png_rgba8(2, 2, &[0u8; 8]),
            Err(RenderError::InvalidFramebufferSize {
                expected: 16,
                actual: 8,
            })
        );
    }

    #[test]
    fn png_chunks_verify_crc32_and_zlib_stored_block_adler32() {
        let rgba = vec![0xAAu8; 4 * 2 * 4];
        let encoded = encode_png_rgba8(4, 2, &rgba);
        assert!(encoded.is_ok());
        let Ok(bytes) = encoded else { return };

        let mut cursor = 8usize;
        let mut idat_payload = Vec::new();
        let mut saw_ihdr = false;
        let mut saw_iend = false;
        while cursor + 12 <= bytes.len() {
            let len = u32::from_be_bytes([
                bytes[cursor],
                bytes[cursor + 1],
                bytes[cursor + 2],
                bytes[cursor + 3],
            ]) as usize;
            let ctype = [
                bytes[cursor + 4],
                bytes[cursor + 5],
                bytes[cursor + 6],
                bytes[cursor + 7],
            ];
            let data = &bytes[cursor + 8..cursor + 8 + len];
            let crc_stored = u32::from_be_bytes([
                bytes[cursor + 8 + len],
                bytes[cursor + 9 + len],
                bytes[cursor + 10 + len],
                bytes[cursor + 11 + len],
            ]);
            assert_eq!(crc32_chunk(&ctype, data), crc_stored);
            if &ctype == b"IHDR" {
                saw_ihdr = true;
            } else if &ctype == b"IDAT" {
                idat_payload.extend_from_slice(data);
            } else if &ctype == b"IEND" {
                saw_iend = true;
            }
            cursor += 12 + len;
        }
        assert!(saw_ihdr && saw_iend);
        assert_eq!(cursor, bytes.len());

        assert!(idat_payload.len() >= 11);
        let zhdr = (u16::from(idat_payload[0]) << 8) | u16::from(idat_payload[1]);
        assert_eq!(zhdr % 31, 0);
        assert_eq!(idat_payload[2], 0x01);
        let blk_len = u16::from_le_bytes([idat_payload[3], idat_payload[4]]);
        let blk_nlen = u16::from_le_bytes([idat_payload[5], idat_payload[6]]);
        assert_eq!(blk_len, !blk_nlen);
        let raw_scanlines = &idat_payload[7..7 + usize::from(blk_len)];
        assert_eq!(raw_scanlines.len(), 2 * (1 + 4 * 4));
        let stored_adler = u32::from_be_bytes([
            idat_payload[idat_payload.len() - 4],
            idat_payload[idat_payload.len() - 3],
            idat_payload[idat_payload.len() - 2],
            idat_payload[idat_payload.len() - 1],
        ]);
        assert_eq!(adler32(raw_scanlines), stored_adler);
    }

    #[test]
    fn vbo_ring_enforces_128kib_ceiling_and_rasterizer_guards_led_safety() {
        let mut ring = VboRing::new();
        ring.advance_slot();
        let v = UiVertex {
            x: 0.0,
            y: 0.0,
            u: 0.0,
            v: 0.0,
            rgba: [255, 255, 255, 255],
        };
        let max_quads = VBO_SLOT_CAPACITY_BYTES / (6 * UI_VERTEX_STRIDE_BYTES);
        for _ in 0..max_quads {
            assert_eq!(ring.push_quad([v; 6]), Ok(()));
        }
        assert!(matches!(
            ring.push_quad([v; 6]),
            Err(RenderError::VboSlotOverflow { .. })
        ));

        let mut bad_lamp = LampFrame::new();
        bad_lamp.pads_rgb[0] = [75, 0, 0];
        let bad_plan = RenderPlan {
            frame_revision: 1,
            active_screen: ScreenId::Home,
            full_redraw: true,
            dirty_rects: vec![RectI16::FULL_SCREEN],
            commands: vec![],
            touch_targets: vec![],
            hit_targets: vec![],
            lamp_frame: bad_lamp,
        };
        let mut rast = SoftwareRasterizer::new();
        assert_eq!(
            rast.submit(&bad_plan, &[RectI16::FULL_SCREEN]),
            Err(RenderError::UnsafeLedLevel(75))
        );
        let mut compiler = Gles2PlanCompiler::new();
        assert_eq!(
            compiler.compile(&bad_plan, &[RectI16::FULL_SCREEN]),
            Err(RenderError::UnsafeLedLevel(75))
        );
    }
}
