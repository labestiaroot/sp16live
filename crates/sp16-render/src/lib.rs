#![forbid(unsafe_code)]

//! Damage-tracked `800 x 480` renderer abstraction, coalescing `DamageTracker`,
//! 8-bit anti-aliased multi-size `GlyphAtlas`, analytic SDF `RgbaFramebuffer` (`ProSurface`),
//! 32 vector-rasterized `VectorIcons`, automatic order-preserving `FrameDiff`,
//! `ProDrawCmd` / `ProRenderPlan` / `ProRasterizer`, zero-dependency PNG encoder, and
//! triple-buffered GLES 2.0 `VboRing` + `Gles2PlanCompiler` + `Gles2Runtime` (`ADR §4.1`).

pub mod font;
pub mod font_atlas;
pub(crate) mod font_atlas_data;
pub mod frame_diff;
pub mod gles2;
pub mod icons;
pub mod png;
pub mod primitives;
pub mod pro;
pub mod software;

use sp16_core::SPI_LED_RGB_MAX;
use sp16_ui::{RectI16, RenderPlan, UiIcon, UiTextAlign, UiTextStyle, SCREEN_H, SCREEN_W};

pub use font_atlas::{FontStyleMetrics, GlyphAtlas, GlyphEntry, TextAlign, TextStyle};
pub use frame_diff::FrameDiff;
pub use gles2::{
    rect_to_egl_damage, shader_sources, ActiveRenderBackend, CompiledDrawBatch, Gles2Capabilities,
    Gles2DrawRun, Gles2FrameOutput, Gles2PlanCompiler, Gles2Runtime, ProCompiledDrawBatch,
    ShaderKind, ShaderSourcePair, UiVertex, VboChunkInfo, VboRing, SHADER_SOURCES,
    UI_VERTEX_STRIDE_BYTES, VBO_RING_SLOTS, VBO_SLOT_CAPACITY_BYTES,
};
pub use icons::{VectorIcon, VectorIcons};
pub use png::{
    adler32, crc32_chunk, encode_png_rgba8, encode_png_rgba8 as encode_png_rgba, PNG_SIGNATURE,
};
pub use primitives::{ProSurface, RgbaFramebuffer, MAX_CLIP_DEPTH};
pub use pro::{ProDrawCmd, ProRasterizer, ProRenderPlan};
pub use software::{SoftwareRasterizer, FRAMEBUFFER_BYTES};

pub const MAX_DAMAGE_RECTS: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RenderBackend {
    #[default]
    Auto,
    Gc320,
    Software,
    Gles2,
}

impl RenderBackend {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "auto" => Some(Self::Auto),
            "gc320" => Some(Self::Gc320),
            "software" => Some(Self::Software),
            "gles2" => Some(Self::Gles2),
            _ => None,
        }
    }

    pub fn from_cli_str(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "gc320" => Some(Self::Gc320),
            "software" => Some(Self::Software),
            "gles2" => Some(Self::Gles2),
            _ => None,
        }
    }

    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Gc320 => "gc320",
            Self::Software => "software",
            Self::Gles2 => "gles2",
        }
    }
}

impl std::fmt::Display for RenderBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Gc320Calibration {
    pub mask_way: u8,
    pub whole_step: u8,
    pub verified_on_hw: bool,
}

pub fn gc320_pixels_within_tolerance(
    expected_rgba: &[u8],
    actual_rgba: &[u8],
    max_channel_delta: u8,
) -> (bool, usize) {
    if expected_rgba.len() != actual_rgba.len() {
        return (false, usize::MAX);
    }
    let mut mismatches = 0usize;
    let mut i = 0usize;
    while i < expected_rgba.len() {
        let a = expected_rgba[i];
        let b = actual_rgba[i];
        let delta = a.abs_diff(b);
        if delta > max_channel_delta {
            mismatches += 1;
        }
        i += 1;
    }
    (mismatches == 0, mismatches)
}

#[inline]
pub const fn map_ui_text_style(style: UiTextStyle) -> TextStyle {
    match style {
        UiTextStyle::Caption => TextStyle::Caption,
        UiTextStyle::Badge => TextStyle::Badge,
        UiTextStyle::Body => TextStyle::Body,
        UiTextStyle::BodyStrong => TextStyle::BodyStrong,
        UiTextStyle::Value => TextStyle::Value,
        UiTextStyle::Display => TextStyle::Display,
    }
}

#[inline]
pub const fn map_ui_text_align(align: UiTextAlign) -> TextAlign {
    match align {
        UiTextAlign::Left => TextAlign::Left,
        UiTextAlign::Center => TextAlign::Center,
        UiTextAlign::Right => TextAlign::Right,
    }
}

#[inline]
pub const fn map_ui_icon(icon: UiIcon) -> VectorIcon {
    match icon {
        UiIcon::Play => VectorIcon::Play,
        UiIcon::Stop => VectorIcon::Stop,
        UiIcon::Rec => VectorIcon::Rec,
        UiIcon::Mixer => VectorIcon::Mixer,
        UiIcon::Fx => VectorIcon::Fx,
        UiIcon::Song => VectorIcon::Song,
        UiIcon::Utility => VectorIcon::Utility,
        UiIcon::Home => VectorIcon::Home,
        UiIcon::Track => VectorIcon::Track,
        UiIcon::Folder | UiIcon::Document => VectorIcon::Folder,
        UiIcon::Usb => VectorIcon::Usb,
        UiIcon::Lock => VectorIcon::Lock,
        UiIcon::Power => VectorIcon::Power,
        UiIcon::Wave => VectorIcon::Wave,
        UiIcon::Mute => VectorIcon::Mute,
        UiIcon::Solo => VectorIcon::Solo,
        UiIcon::Link => VectorIcon::Link,
        UiIcon::Midi => VectorIcon::Midi,
        UiIcon::Plug => VectorIcon::Plug,
        UiIcon::Check => VectorIcon::Check,
        UiIcon::Warn => VectorIcon::Warn,
        UiIcon::Undo => VectorIcon::Undo,
        UiIcon::Sliders => VectorIcon::Sliders,
        UiIcon::Speaker => VectorIcon::Speaker,
        UiIcon::Settings => VectorIcon::Settings,
        UiIcon::Search => VectorIcon::Search,
        UiIcon::Trash => VectorIcon::Trash,
        UiIcon::Plus => VectorIcon::Plus,
        UiIcon::Minus => VectorIcon::Minus,
        UiIcon::ChevronLeft => VectorIcon::ChevronLeft,
        UiIcon::ChevronRight => VectorIcon::ChevronRight,
        UiIcon::Close => VectorIcon::Close,
    }
}

/// Rasterizes any `UiIcon` onto `surface`, routing `UiIcon::Document` to `VectorIcons::draw_document`.
#[inline]
pub fn draw_ui_icon(
    surface: &mut RgbaFramebuffer,
    icon: UiIcon,
    rect: RectI16,
    color: sp16_ui::ColorRgba8,
) {
    match icon {
        UiIcon::Document => VectorIcons::draw_document(surface, rect, color),
        other => surface.draw_icon(map_ui_icon(other), rect, color),
    }
}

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
            compact_hit_targets: vec![],
            drag_targets: vec![],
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
            compact_hit_targets: vec![],
            drag_targets: vec![],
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

        // Verify AA text actually painted anti-aliased intermediate shades inside label rect!
        let mut saw_aa_blend = false;
        let mut saw_lit_text = false;
        for y in 56..76u16 {
            for x in 14..50u16 {
                if let Some(px) = rast.pixel_at(x, y) {
                    if px[0] > 180 && px[1] > 180 && px[2] > 180 {
                        saw_lit_text = true;
                    } else if px[0] > 20 && px[0] < 220 {
                        saw_aa_blend = true;
                    }
                }
            }
        }
        assert!(saw_lit_text, "Expected lit glyph pixels for 'R01'");
        assert!(
            saw_aa_blend,
            "Expected 8-bit anti-aliased edge pixels for 'R01'"
        );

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
            compact_hit_targets: vec![],
            drag_targets: vec![],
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
            compact_hit_targets: vec![],
            drag_targets: vec![],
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

    #[test]
    fn glyph_atlas_decodes_8bit_aa_tabular_digits_and_musical_symbols() {
        let atlas = GlyphAtlas::global();
        assert!(atlas.width().is_power_of_two());
        assert!(atlas.height().is_power_of_two());
        assert_eq!(
            atlas.alpha_pixels().len(),
            usize::from(atlas.width()) * usize::from(atlas.height())
        );

        // Must contain true 8-bit anti-aliased intermediate alpha levels (1..=254)
        let intermediate_count = atlas
            .alpha_pixels()
            .iter()
            .filter(|&&a| a > 0 && a < 255)
            .count();
        assert!(
            intermediate_count > 1_000,
            "Atlas must have rich 8-bit AA edges"
        );

        // Tabular numerals: '0'..='9' MUST share identical advance_x in every style!
        for style in TextStyle::ALL {
            let expected_adv = atlas.metrics(style).digit_advance;
            assert!(expected_adv >= 5);
            for d in '0'..='9' {
                assert_eq!(
                    atlas.glyph(style, d).advance_x,
                    expected_adv,
                    "Digit {d} in {style:?} broke tabular alignment"
                );
            }
            // Lowercase and uppercase must be distinct glyphs (not mapped to uppercase!)
            let g_upper = atlas.glyph(style, 'A');
            let g_lower = atlas.glyph(style, 'a');
            assert_ne!(g_upper.codepoint, g_lower.codepoint);
            assert_ne!(
                (g_upper.atlas_x, g_upper.atlas_y),
                (g_lower.atlas_x, g_lower.atlas_y)
            );
        }

        // Essential UI & musical symbols must all have non-empty alpha bitmaps
        let required_symbols = [
            '·', '→', '←', '↑', '↓', '±', '∞', '♯', '♭', '♪', '▶', '■', '●', '▲', '▼', '×', '✓',
            '—', '–', '…', '°', 'µ',
        ];
        for sym in required_symbols {
            let g = atlas.glyph(TextStyle::Body, sym);
            assert_eq!(g.codepoint, sym as u32);
            assert!(
                g.w > 0 && g.h > 0,
                "Symbol '{sym}' must have non-empty glyph box"
            );
            let uv = atlas.glyph_uv(g);
            assert!(uv[0] >= 0.0 && uv[2] <= 1.0 && uv[2] > uv[0]);
            assert!(uv[1] >= 0.0 && uv[3] <= 1.0 && uv[3] > uv[1]);
        }

        // Truncation with ellipsis respects max width
        let trunc =
            atlas.truncate_with_ellipsis("SuperLongSampleFilename_128BPM.wav", TextStyle::Body, 80);
        assert!(trunc.ends_with('…'));
        assert!(atlas.measure_text(&trunc, TextStyle::Body).0 <= 80);
    }

    #[test]
    fn analytic_sdf_primitives_and_all_32_vector_icons_render_cleanly() {
        let mut fb = RgbaFramebuffer::new(320, 240);
        fb.fill_rect(fb.bounds(), ColorRgba8::rgb(11, 14, 20));

        // 1. Rounded rect: corner pixel untouched, interior solid, edge AA blended
        fb.fill_rounded_rect(
            RectI16::new(10, 10, 80, 40),
            10.0,
            ColorRgba8::rgb(47, 129, 247),
        );
        assert_eq!(fb.pixel_at(10, 10), Some([11, 14, 20, 255])); // Outside rounded corner!
        assert_eq!(fb.pixel_at(50, 30), Some([47, 129, 247, 255])); // Interior solid!

        // 2. Stroke rounded rect: hollow interior untouched, border painted
        fb.stroke_rounded_rect(
            RectI16::new(100, 10, 60, 40),
            8.0,
            2.0,
            ColorRgba8::rgb(240, 246, 252),
        );
        assert_eq!(fb.pixel_at(130, 30), Some([11, 14, 20, 255])); // Hollow interior!
        assert_eq!(fb.pixel_at(130, 10), Some([240, 246, 252, 255])); // Top border!

        // 3. Vertical gradient: top brighter/bluer than bottom
        fb.fill_vertical_gradient(
            RectI16::new(170, 10, 60, 40),
            6.0,
            ColorRgba8::rgb(80, 100, 140),
            ColorRgba8::rgb(20, 24, 34),
        );
        let top_px = fb.pixel_at(200, 14).unwrap_or([0; 4]);
        let bot_px = fb.pixel_at(200, 46).unwrap_or([0; 4]);
        assert!(top_px[2] > bot_px[2] + 50);

        // 4. Drop shadow paints soft alpha halo outside rect bounds
        fb.draw_drop_shadow(
            RectI16::new(250, 15, 40, 30),
            6.0,
            8.0,
            ColorRgba8::rgba(0, 0, 0, 180),
        );
        let shadow_px = fb.pixel_at(248, 30).unwrap_or([255; 4]);
        assert!(shadow_px[2] < 20);

        // 5. Polyline AA with translucent fill under curve (EQ Bode style)
        let eq_pts = [(10.0, 100.0), (40.0, 75.0), (70.0, 95.0), (110.0, 70.0)];
        fb.draw_polyline_aa_in_rect(
            RectI16::new(10, 60, 100, 60),
            &eq_pts,
            2.0,
            ColorRgba8::rgb(57, 197, 207),
            Some(ColorRgba8::rgba(57, 197, 207, 70)),
        );
        let fill_px = fb.pixel_at(40, 95).unwrap_or([0; 4]);
        assert!(fill_px[2] > 25, "Expected translucent fill under EQ curve");

        // 6. Knob arc (unipolar + bipolar)
        fb.draw_knob_arc(
            150.0,
            90.0,
            20.0,
            0.75,
            false,
            ColorRgba8::rgb(47, 129, 247),
            ColorRgba8::rgb(43, 53, 72),
        );
        fb.draw_knob_arc(
            205.0,
            90.0,
            20.0,
            0.25,
            true,
            ColorRgba8::rgb(227, 160, 8),
            ColorRgba8::rgb(43, 53, 72),
        );

        // 7. Waveform min/max envelope
        let peaks: Vec<(i8, i8)> = (0..64)
            .map(|i| {
                let amp = ((i as f32 * 0.25).sin().abs() * 110.0) as i8;
                (-amp, amp)
            })
            .collect();
        fb.draw_waveform(
            RectI16::new(240, 65, 70, 50),
            &peaks,
            ColorRgba8::rgba(47, 129, 247, 120),
            ColorRgba8::rgb(120, 190, 255),
            ColorRgba8::rgb(68, 84, 112),
        );

        // 8. Blit RGBA scaled (2x2 source -> 20x20 dst)
        let src_2x2: [u8; 16] = [
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 0, 255,
        ];
        fb.blit_rgba_scaled(&src_2x2, 2, 2, RectI16::new(10, 130, 20, 20));
        let blitted = fb.pixel_at(12, 132).unwrap_or([0; 4]);
        assert!(blitted[0] > 180);

        // 9. Every single one of the 32 VectorIcons must rasterize non-background pixels!
        for &icon in &VectorIcons::ALL {
            let mut icon_fb = RgbaFramebuffer::new(24, 24);
            VectorIcons::draw(
                &mut icon_fb,
                icon,
                RectI16::new(2, 2, 20, 20),
                ColorRgba8::rgb(240, 246, 252),
            );
            let lit = icon_fb
                .pixels()
                .chunks_exact(4)
                .filter(|px| px[0] > 0 || px[1] > 0 || px[2] > 0)
                .count();
            assert!(
                lit >= 10,
                "VectorIcon::{icon:?} rendered too few pixels ({lit})"
            );
        }
    }

    #[test]
    fn frame_diff_emits_zero_damage_on_idle_and_minimal_rects_on_change() {
        let mut diff = FrameDiff::new();

        let mut plan = ProRenderPlan::new(1, ScreenId::Home);
        plan.push(ProDrawCmd::Clear {
            color: ColorRgba8::rgb(11, 14, 20),
        });
        plan.push(ProDrawCmd::FillRoundedRect {
            rect: RectI16::new(12, 8, 120, 36),
            radius_px: 6.0,
            color: ColorRgba8::rgb(28, 35, 49),
        });
        plan.push(ProDrawCmd::Text {
            rect: RectI16::new(20, 14, 100, 24),
            text: "120.0 BPM".to_owned(),
            color: ColorRgba8::rgb(240, 246, 252),
            style: TextStyle::Value,
            align: TextAlign::Left,
            ellipsis: false,
        });

        // Frame 1: first frame -> full screen
        let d1 = diff.diff_pro_plan(&plan);
        assert_eq!(d1.rects(), &[RectI16::FULL_SCREEN]);

        // Frame 2: identical commands -> 0 dirty rects (idle skip!)
        plan.frame_revision = 2;
        let d2 = diff.diff_pro_plan(&plan);
        assert!(d2.is_empty());
        assert_eq!(diff.idle_frames_skipped(), 1);

        // Frame 3: only BPM text changed -> single minimal rect (20, 14, 100, 24)!
        plan.frame_revision = 3;
        plan.commands[2] = ProDrawCmd::Text {
            rect: RectI16::new(20, 14, 100, 24),
            text: "128.0 BPM".to_owned(),
            color: ColorRgba8::rgb(240, 246, 252),
            style: TextStyle::Value,
            align: TextAlign::Left,
            ellipsis: false,
        };
        let d3 = diff.diff_pro_plan(&plan);
        assert_eq!(d3.rects(), &[RectI16::new(20, 14, 100, 24)]);

        // Frame 4: modal appended -> only modal rect dirtied!
        plan.frame_revision = 4;
        plan.push(ProDrawCmd::FillRoundedRect {
            rect: RectI16::new(200, 100, 400, 240),
            radius_px: 10.0,
            color: ColorRgba8::rgb(24, 31, 45),
        });
        let d4 = diff.diff_pro_plan(&plan);
        assert_eq!(d4.rects(), &[RectI16::new(200, 100, 400, 240)]);

        // Frame 5: screen switched -> full screen redraw
        plan.frame_revision = 5;
        plan.active_screen = ScreenId::Mixer;
        let d5 = diff.diff_pro_plan(&plan);
        assert_eq!(d5.rects(), &[RectI16::FULL_SCREEN]);
    }

    #[test]
    fn gles2_emits_per_glyph_uv_quads_shader_runs_and_runtime_skips_idle() {
        // Verify all 4 GLSL ES 1.00 shader pairs are real and well-formed
        for pair in SHADER_SOURCES {
            assert!(pair.vertex_src.contains("#version 100"));
            assert!(pair.fragment_src.contains("#version 100"));
            assert!(pair.vertex_src.contains("gl_Position"));
            assert!(pair.fragment_src.contains("gl_FragColor"));
            assert_eq!(shader_sources(pair.kind).name, pair.name);
        }

        // Verify per-glyph quad emission fixes legacy 1-quad-per-string bug!
        let mut compiler = Gles2PlanCompiler::new();
        let text_plan = RenderPlan {
            frame_revision: 1,
            active_screen: ScreenId::Home,
            full_redraw: true,
            dirty_rects: vec![RectI16::FULL_SCREEN],
            commands: vec![DrawCmd::TextLabel {
                rect: RectI16::new(10, 10, 200, 30),
                text: "128.0 BPM".to_owned(), // 8 visible glyphs + 1 space
                color: ColorRgba8::rgb(240, 246, 252),
                size: FontSize::Value,
            }],
            touch_targets: vec![],
            hit_targets: vec![],
            compact_hit_targets: vec![],
            drag_targets: vec![],
            lamp_frame: LampFrame::new(),
        };
        let batch = compiler.compile(&text_plan, &[RectI16::FULL_SCREEN]);
        assert!(batch.is_ok());
        let Ok(b) = batch else { return };
        assert_eq!(
            b.quad_count, 8,
            "Expected 1 textured quad per visible glyph"
        );
        assert_eq!(b.vertex_count, 48);

        // Verify ProRenderPlan shader runs + Gles2Runtime idle skipping + AA software fallback
        let mut pro_plan = ProRenderPlan::new(1, ScreenId::Home);
        pro_plan.push(ProDrawCmd::Clear {
            color: ColorRgba8::rgb(11, 14, 20),
        });
        pro_plan.push(ProDrawCmd::FillRoundedRect {
            rect: RectI16::new(16, 60, 200, 80),
            radius_px: 8.0,
            color: ColorRgba8::rgb(28, 35, 49),
        });
        pro_plan.push(ProDrawCmd::Text {
            rect: RectI16::new(24, 72, 180, 24),
            text: "R01 · Kick 909".to_owned(),
            color: ColorRgba8::rgb(240, 246, 252),
            style: TextStyle::BodyStrong,
            align: TextAlign::Left,
            ellipsis: true,
        });
        pro_plan.push(ProDrawCmd::BlitRgba {
            dst_rect: RectI16::new(240, 60, 32, 32),
            src_w: 2,
            src_h: 2,
            rgba: vec![255u8; 16],
        });

        let mut runtime = Gles2Runtime::with_capabilities(Gles2Capabilities::software_only());
        assert_eq!(runtime.active_backend(), ActiveRenderBackend::SoftwareAa);

        let f1 = runtime.submit_pro_plan(&pro_plan);
        assert!(f1.is_ok());
        let Ok(out1) = f1 else { return };
        assert!(!out1.skipped_idle);
        assert!(out1.pro_batch.is_none());
        assert!(out1.batch.is_none());

        let hw_caps = Gles2Capabilities {
            hardware_gles2_ready: true,
            preferred_backend: ActiveRenderBackend::Gles2Etnaviv,
            ..Gles2Capabilities::software_only()
        };
        let mut hw_runtime = Gles2Runtime::with_capabilities(hw_caps);
        let hw_frame = hw_runtime.submit_pro_plan(&pro_plan);
        assert!(hw_frame.is_ok());
        let Ok(hw_out) = hw_frame else { return };
        assert!(!hw_out.skipped_idle);
        assert!(hw_out.pro_batch.is_some());
        if let Some(pb) = hw_out.pro_batch {
            assert!(pb.glyph_quad_count >= 11);
            assert_eq!(pb.sdf_quad_count, 1);
            assert_eq!(pb.image_quad_count, 1);
            assert!(pb.draw_runs.len() >= 4);
        }

        // Identical frame -> skipped idle (0 work!)
        pro_plan.frame_revision = 2;
        let f2 = runtime.submit_pro_plan(&pro_plan);
        assert!(f2.is_ok());
        let Ok(out2) = f2 else { return };
        assert!(out2.skipped_idle);
        assert!(out2.batch.is_none());
        assert_eq!(runtime.idle_frames_skipped(), 1);

        // ProRasterizer auto-diff verifies 0 commands executed on idle frame
        let mut pro_rast = ProRasterizer::new();
        let r1 = pro_rast.submit_pro_auto_diff(&pro_plan);
        assert!(matches!(r1, Ok((4, _))));
        let r2 = pro_rast.submit_pro_auto_diff(&pro_plan);
        assert!(matches!(r2, Ok((0, ref t)) if t.is_empty()));
    }

    #[test]
    fn wave2a_all_new_draw_cmds_rasterize_diff_and_compile() {
        let plan = RenderPlan {
            frame_revision: 42,
            active_screen: ScreenId::TrackView,
            full_redraw: false,
            dirty_rects: vec![RectI16::FULL_SCREEN],
            commands: vec![
                DrawCmd::Clear {
                    color: ColorRgba8::rgb(11, 14, 20),
                },
                DrawCmd::DropShadow {
                    rect: RectI16::new(20, 20, 120, 80),
                    radius: 6,
                    blur: 8,
                    color: ColorRgba8::rgba(0, 0, 0, 160),
                },
                DrawCmd::FillRoundedRect {
                    rect: RectI16::new(20, 20, 120, 80),
                    radius: 6,
                    color: ColorRgba8::rgb(28, 35, 49),
                },
                DrawCmd::StrokeRoundedRect {
                    rect: RectI16::new(20, 20, 120, 80),
                    radius: 6,
                    stroke_width: 2,
                    color: ColorRgba8::rgb(52, 138, 255),
                },
                DrawCmd::FillGradientRect {
                    rect: RectI16::new(160, 20, 120, 80),
                    radius: 6,
                    top_color: ColorRgba8::rgb(42, 56, 84),
                    bottom_color: ColorRgba8::rgb(18, 23, 33),
                },
                DrawCmd::Polyline {
                    bounds: RectI16::new(300, 20, 160, 80),
                    points: vec![(310, 90), (350, 35), (410, 60), (450, 90)],
                    thickness: 2,
                    color: ColorRgba8::rgb(240, 168, 24),
                    fill_under: Some(ColorRgba8::rgba(240, 168, 24, 60)),
                },
                DrawCmd::KnobArc {
                    cx: 520,
                    cy: 60,
                    radius: 20,
                    value_01: 0.72,
                    bipolar: false,
                    accent: ColorRgba8::rgb(57, 204, 214),
                    track_bg: ColorRgba8::rgb(38, 47, 66),
                },
                DrawCmd::Waveform {
                    rect: RectI16::new(20, 140, 240, 80),
                    peaks: vec![(-70, 90), (-40, 50), (-110, 120), (-20, 30)],
                    fill_color: ColorRgba8::rgba(232, 98, 176, 180),
                    crest_color: ColorRgba8::rgb(232, 98, 176),
                    zero_color: ColorRgba8::rgb(130, 150, 184),
                },
                DrawCmd::Icon {
                    icon: UiIcon::Mixer,
                    rect: RectI16::new(280, 150, 28, 28),
                    color: ColorRgba8::rgb(242, 247, 253),
                },
                DrawCmd::StyledText {
                    rect: RectI16::new(330, 150, 220, 30),
                    text: "128.0 BPM".to_owned(),
                    style: UiTextStyle::Value,
                    align: UiTextAlign::Center,
                    color: ColorRgba8::rgb(46, 184, 92),
                },
                DrawCmd::BlitRgba {
                    rect: RectI16::new(600, 140, 40, 40),
                    width: 2,
                    height: 2,
                    pixels: vec![255u8; 16],
                },
            ],
            touch_targets: vec![],
            hit_targets: vec![],
            compact_hit_targets: vec![],
            drag_targets: vec![],
            lamp_frame: LampFrame::new(),
        };

        // 1. SoftwareRasterizer executes all 11 commands cleanly and paints pixels!
        let mut rast = SoftwareRasterizer::new();
        assert_eq!(rast.submit(&plan, &[RectI16::FULL_SCREEN]), Ok(11));
        assert_eq!(rast.pixel_at(620, 160), Some([255, 255, 255, 255]));
        assert_ne!(rast.pixel_at(50, 50), Some([11, 14, 20, 255]));

        // 2. FrameDiff produces full redraw on frame 1, 0 dirty rects on identical frame 2!
        let mut diff = FrameDiff::new();
        let d1 = diff.diff_render_plan(&plan);
        assert!(!d1.is_empty());
        let d2 = diff.diff_render_plan(&plan);
        assert!(d2.is_empty());

        // Mutating KnobArc value produces ONLY a localized dirty rect around the knob!
        let mut plan_mod = plan.clone();
        plan_mod.commands[6] = DrawCmd::KnobArc {
            cx: 520,
            cy: 60,
            radius: 20,
            value_01: 0.25,
            bipolar: false,
            accent: ColorRgba8::rgb(57, 204, 214),
            track_bg: ColorRgba8::rgb(38, 47, 66),
        };
        let d3 = diff.diff_render_plan(&plan_mod);
        assert_eq!(d3.rects().len(), 1);
        assert!(d3.rects()[0].w <= 60 && d3.rects()[0].h <= 60);

        // 3. Gles2PlanCompiler compiles all 11 commands cleanly into non-empty vertex quads!
        let mut compiler = Gles2PlanCompiler::new();
        let compiled = compiler.compile(&plan, &[RectI16::FULL_SCREEN]);
        assert!(compiled.is_ok());
        if let Ok(batch) = compiled {
            assert!(batch.quad_count >= 18);
            assert_eq!(batch.vertex_count, batch.quad_count * 6);
        }

        // 4. ProRenderPlan conversion covers all new DrawCmd variants seamlessly.
        let pro = ProRenderPlan::from(&plan);
        assert_eq!(pro.commands.len(), plan.commands.len());
    }

    #[test]
    fn wave2a_dense_16ch_mixer_streaming_vbo_damage_culling_and_idle_skip() {
        // Construct a realistic dense 16-ch Split Mixer RenderPlan (>1,500 quads:
        // 16 Racks + 16 Tracks + 3 Global Buses with gradients, strokes, meters, mini knobs, text).
        let mut commands = Vec::with_capacity(600);
        commands.push(DrawCmd::Clear {
            color: ColorRgba8::rgb(9, 11, 16),
        });
        for layer in 0..2i16 {
            let base_y = 98 + layer * 160;
            for ch in 0..16i16 {
                let x = 4 + ch * 42;
                commands.push(DrawCmd::FillGradientRect {
                    rect: RectI16::new(x, base_y, 40, 155),
                    radius: 3,
                    top_color: ColorRgba8::rgb(31, 39, 55),
                    bottom_color: ColorRgba8::rgb(20, 25, 36),
                });
                commands.push(DrawCmd::StrokeRoundedRect {
                    rect: RectI16::new(x, base_y, 40, 155),
                    radius: 3,
                    stroke_width: 1,
                    color: ColorRgba8::rgb(44, 55, 76),
                });
                commands.push(DrawCmd::StyledText {
                    rect: RectI16::new(x + 1, base_y + 2, 38, 13),
                    text: "-3.2".to_owned(),
                    style: UiTextStyle::Caption,
                    align: UiTextAlign::Center,
                    color: ColorRgba8::rgb(240, 168, 24),
                });
                commands.push(DrawCmd::KnobArc {
                    cx: x + 11,
                    cy: base_y + 22,
                    radius: 7,
                    value_01: 0.4,
                    bipolar: false,
                    accent: ColorRgba8::rgb(46, 184, 92),
                    track_bg: ColorRgba8::rgb(38, 47, 66),
                });
                commands.push(DrawCmd::KnobArc {
                    cx: x + 29,
                    cy: base_y + 22,
                    radius: 7,
                    value_01: 0.5,
                    bipolar: true,
                    accent: ColorRgba8::rgb(57, 204, 214),
                    track_bg: ColorRgba8::rgb(38, 47, 66),
                });
                commands.push(DrawCmd::FillRect {
                    rect: RectI16::new(x + 14, base_y + 50, 4, 80),
                    color: ColorRgba8::rgb(46, 184, 92),
                });
                commands.push(DrawCmd::FillRect {
                    rect: RectI16::new(x + 20, base_y + 54, 4, 76),
                    color: ColorRgba8::rgb(46, 184, 92),
                });
                commands.push(DrawCmd::FillRect {
                    rect: RectI16::new(x + 6, base_y + 72, 28, 8),
                    color: ColorRgba8::rgb(215, 224, 238),
                });
                commands.push(DrawCmd::StyledText {
                    rect: RectI16::new(x + 2, base_y + 32, 36, 14),
                    text: "M  S".to_owned(),
                    style: UiTextStyle::Caption,
                    align: UiTextAlign::Center,
                    color: ColorRgba8::rgb(248, 81, 73),
                });
                commands.push(DrawCmd::StyledText {
                    rect: RectI16::new(x + 2, base_y + 135, 36, 18),
                    text: format!("R{:02}P01", ch + 1),
                    style: UiTextStyle::Badge,
                    align: UiTextAlign::Center,
                    color: ColorRgba8::rgb(242, 247, 253),
                });
                // Extra fine meter tick marks & channel sub-labels to stress >1,200 quads.
                for seg in 0..16i16 {
                    commands.push(DrawCmd::FillRect {
                        rect: RectI16::new(x + 14, base_y + 48 + seg * 5, 10, 3),
                        color: ColorRgba8::rgb(46, 184, 92),
                    });
                }
            }
        }
        for i in 0..6i16 {
            commands.push(DrawCmd::StyledText {
                rect: RectI16::new(4 + i * 132, 424, 124, 24),
                text: format!("K{} -2.4dB", i + 1),
                style: UiTextStyle::Value,
                align: UiTextAlign::Left,
                color: ColorRgba8::rgb(242, 247, 253),
            });
        }

        let plan = RenderPlan {
            frame_revision: 10,
            active_screen: ScreenId::Mixer,
            full_redraw: false,
            dirty_rects: vec![RectI16::new(0, 52, 800, 364)],
            commands,
            touch_targets: vec![],
            hit_targets: vec![],
            compact_hit_targets: vec![],
            drag_targets: vec![],
            lamp_frame: LampFrame::new(),
        };

        // 1. Full-screen compile succeeds even with >1,100 quads while keeping active VBO <= 128 KiB!
        let mut compiler = Gles2PlanCompiler::new();
        let full = compiler.compile(&plan, &[RectI16::FULL_SCREEN]);
        assert!(full.is_ok(), "dense 16-ch Split Mixer overflowed: {full:?}");
        let Ok(batch_full) = full else { return };
        assert!(
            batch_full.quad_count > 1_092,
            "expected >1092 quads on dense 16-ch Split Mixer, got {}",
            batch_full.quad_count
        );
        assert!(batch_full.byte_len <= VBO_SLOT_CAPACITY_BYTES);
        assert_eq!(batch_full.vertex_count, batch_full.quad_count * 6);
        assert_eq!(batch_full.chunks.len(), 2);
        assert_eq!(
            batch_full
                .chunks
                .iter()
                .map(|chunk| chunk.quad_count)
                .sum::<usize>(),
            batch_full.quad_count,
            "chunked VBO must preserve every emitted quad across chunk flushes"
        );
        assert_eq!(
            batch_full
                .chunks
                .iter()
                .map(|chunk| chunk.vertex_count)
                .sum::<usize>(),
            batch_full.vertex_count
        );
        for chunk in &batch_full.chunks {
            assert!(chunk.byte_len <= VBO_SLOT_CAPACITY_BYTES);
            assert_eq!(chunk.byte_len, chunk.vertex_count * UI_VERTEX_STRIDE_BYTES);
            assert_eq!(chunk.vertex_count, chunk.quad_count * 6);
        }
        assert!(!batch_full.draw_runs.is_empty());
        for run in &batch_full.draw_runs {
            assert!(run.chunk_index < batch_full.chunks.len());
            let Some(chunk) = batch_full.chunks.get(run.chunk_index) else {
                continue;
            };
            assert!(run.first_vertex + run.vertex_count <= chunk.vertex_count);
            assert_eq!(run.vertex_count % 6, 0);
        }

        // 2. Partial damage culling drastically reduces quad count when only one strip changes!
        let partial = compiler.compile(&plan, &[RectI16::new(4, 98, 40, 155)]);
        assert!(partial.is_ok());
        let Ok(batch_partial) = partial else { return };
        assert!(
            batch_partial.quad_count < batch_full.quad_count / 4,
            "damage culling failed: partial={} vs full={}",
            batch_partial.quad_count,
            batch_full.quad_count
        );

        // 3. ProRenderPlan compile_pro also succeeds cleanly on dense 16-ch Split Mixer!
        let pro = ProRenderPlan::from(&plan);
        let pro_full = compiler.compile_pro(&pro, &[RectI16::FULL_SCREEN]);
        assert!(pro_full.is_ok());
        if let Ok(pro_batch) = pro_full {
            assert!(pro_batch.base.quad_count > 0);
            assert_eq!(pro_batch.base.vertex_count, pro_batch.base.quad_count * 6);
            assert!(pro_batch.base.chunks.len() >= 2);
            assert!(pro_batch.base.chunks.len() <= VBO_RING_SLOTS);
            assert_eq!(
                pro_batch
                    .base
                    .chunks
                    .iter()
                    .map(|chunk| chunk.quad_count)
                    .sum::<usize>(),
                pro_batch.base.quad_count
            );
            for chunk in &pro_batch.base.chunks {
                assert!(chunk.byte_len <= VBO_SLOT_CAPACITY_BYTES);
                assert_eq!(chunk.vertex_count, chunk.quad_count * 6);
            }
            assert!(!pro_batch.draw_runs.is_empty());
            for run in &pro_batch.draw_runs {
                assert!(run.chunk_index < pro_batch.base.chunks.len());
                let Some(chunk) = pro_batch.base.chunks.get(run.chunk_index) else {
                    continue;
                };
                assert!(run.first_vertex + run.vertex_count <= chunk.vertex_count);
            }
        }

        // 4. FrameDiff + Gles2Runtime skip consecutive identical frames cleanly!
        let mut diff = FrameDiff::new();
        assert!(!diff.diff_render_plan(&plan).is_empty());
        assert!(diff.diff_render_plan(&plan).is_empty());

        let mut rt = Gles2Runtime::with_capabilities(Gles2Capabilities::software_only());
        let r1 = rt.submit_plan(&plan);
        assert!(matches!(r1, Ok(ref o) if !o.skipped_idle));
        let r2 = rt.submit_plan(&plan);
        assert!(matches!(r2, Ok(ref o) if o.skipped_idle));
        assert_eq!(rt.idle_frames_skipped(), 1);
    }

    #[test]
    fn sixteen_ui_console_draw_cmds_rasterize_diff_and_compile() {
        let mut plan = RenderPlan {
            frame_revision: 70,
            active_screen: ScreenId::Mixer,
            full_redraw: true,
            dirty_rects: vec![RectI16::FULL_SCREEN],
            commands: vec![
                DrawCmd::Clear {
                    color: ColorRgba8::rgb(11, 13, 16),
                },
                DrawCmd::Icon {
                    icon: sp16_ui::UiIcon::Document,
                    rect: RectI16::new(16, 24, 18, 18),
                    color: ColorRgba8::rgb(232, 236, 242),
                },
                DrawCmd::ConsoleFader {
                    rect: RectI16::new(40, 110, 22, 120),
                    value_01: 0.72,
                    active: true,
                },
                DrawCmd::LedMeter {
                    rect: RectI16::new(80, 110, 4, 120),
                    level_01: 0.97,
                    peak_01: 0.99,
                    low_color: ColorRgba8::rgb(74, 221, 140),
                    mid_color: ColorRgba8::rgb(247, 184, 61),
                    high_color: ColorRgba8::rgb(245, 60, 65),
                },
                DrawCmd::MiniRingKnob {
                    cx: 120,
                    cy: 130,
                    radius: 8,
                    value_01: 0.65,
                    bipolar: false,
                    letter: 'S',
                    active_arc: ColorRgba8::rgb(74, 221, 140),
                    bg: ColorRgba8::rgb(26, 30, 37),
                },
                DrawCmd::FooterSlider {
                    rect: RectI16::new(16, 468, 100, 8),
                    value_01: 0.5,
                    bipolar: true,
                    stepped_enum: false,
                    active_color: ColorRgba8::rgb(163, 172, 186),
                    track_color: ColorRgba8::rgb(42, 48, 59),
                },
                DrawCmd::FooterSlider {
                    rect: RectI16::new(150, 468, 100, 8),
                    value_01: 0.0,
                    bipolar: false,
                    stepped_enum: true,
                    active_color: ColorRgba8::rgb(163, 172, 186),
                    track_color: ColorRgba8::rgb(42, 48, 59),
                },
            ],
            touch_targets: vec![],
            hit_targets: vec![],
            compact_hit_targets: vec![],
            drag_targets: vec![],
            lamp_frame: LampFrame::new(),
        };

        // 1. SoftwareRasterizer renders both RenderPlan and ProRenderPlan identically.
        let mut sw_a = SoftwareRasterizer::new();
        assert!(sw_a.submit(&plan, &[RectI16::FULL_SCREEN]).is_ok());

        let pro = ProRenderPlan::from(&plan);
        let mut sw_b = SoftwareRasterizer::new();
        assert!(sw_b.submit_pro(&pro, &[RectI16::FULL_SCREEN]).is_ok());
        assert_eq!(sw_a.framebuffer(), sw_b.framebuffer());

        // 2. FrameDiff skips identical steady-state frames and detects ConsoleFader movement cleanly.
        plan.full_redraw = false;
        let mut diff = FrameDiff::new();
        assert!(!diff.diff_render_plan(&plan).is_empty());
        assert!(diff.diff_render_plan(&plan).is_empty());
        plan.frame_revision = 71;
        if let Some(DrawCmd::ConsoleFader { value_01, .. }) = plan.commands.get_mut(2) {
            *value_01 = 0.25;
        }
        let dmg = diff.diff_render_plan(&plan);
        assert!(!dmg.is_empty());
        assert!(dmg
            .rects()
            .iter()
            .any(|r| r.intersects(RectI16::new(40, 110, 22, 120))));

        // 3. Gles2PlanCompiler compiles all new console DrawCmds cleanly.
        let mut compiler = Gles2PlanCompiler::new();
        let batch = compiler.compile(&plan, &[RectI16::FULL_SCREEN]);
        assert!(batch.is_ok());
        let Ok(compiled) = batch else { return };
        assert!(compiled.quad_count >= 10);
    }

    #[test]
    fn s07_02_pro_compile_emits_all_commands_culls_damage_and_tracks_clips() {
        let mut plan = ProRenderPlan::new(1, ScreenId::Mixer);
        plan.push(ProDrawCmd::ArcAa {
            cx: 120.0,
            cy: 120.0,
            radius: 24.0,
            thickness: 3.0,
            start_deg: 20.0,
            end_deg: 200.0,
            color: ColorRgba8::rgb(90, 200, 255),
        });
        plan.push(ProDrawCmd::KnobArc {
            cx: 200.0,
            cy: 120.0,
            radius: 18.0,
            value_01: 0.6,
            bipolar: false,
            accent: ColorRgba8::rgb(46, 184, 92),
            track_bg: ColorRgba8::rgb(38, 47, 66),
        });
        plan.push(ProDrawCmd::Waveform {
            rect: RectI16::new(240, 80, 140, 70),
            peaks: vec![(-80, 90), (-40, 60), (10, 100), (-20, 40)],
            fill_color: ColorRgba8::rgb(36, 120, 190),
            crest_color: ColorRgba8::rgb(180, 230, 255),
            zero_color: ColorRgba8::rgb(90, 100, 110),
        });
        plan.push(ProDrawCmd::Icon {
            icon: VectorIcon::Play,
            rect: RectI16::new(420, 80, 24, 24),
            color: ColorRgba8::rgb(240, 246, 252),
        });
        plan.push(ProDrawCmd::DocumentIcon {
            rect: RectI16::new(460, 80, 24, 24),
            color: ColorRgba8::rgb(240, 246, 252),
        });
        plan.push(ProDrawCmd::ConsoleFader {
            rect: RectI16::new(520, 100, 22, 120),
            value_01: 0.7,
            active: true,
        });
        plan.push(ProDrawCmd::LedMeter {
            rect: RectI16::new(560, 100, 5, 120),
            level_01: 0.9,
            peak_01: 0.95,
            low_color: ColorRgba8::rgb(74, 221, 140),
            mid_color: ColorRgba8::rgb(247, 184, 61),
            high_color: ColorRgba8::rgb(245, 60, 65),
        });
        plan.push(ProDrawCmd::MiniRingKnob {
            cx: 620.0,
            cy: 140.0,
            radius: 10.0,
            value_01: 0.55,
            bipolar: false,
            letter: 'S',
            active_arc: ColorRgba8::rgb(74, 221, 140),
            bg: ColorRgba8::rgb(26, 30, 37),
        });
        plan.push(ProDrawCmd::FooterSlider {
            rect: RectI16::new(660, 200, 100, 8),
            value_01: 0.5,
            bipolar: true,
            stepped_enum: false,
            active_color: ColorRgba8::rgb(190, 200, 215),
            track_color: ColorRgba8::rgb(42, 48, 59),
        });

        let mut compiler = Gles2PlanCompiler::new();
        let full = compiler.compile_pro(&plan, &[RectI16::FULL_SCREEN]);
        assert!(full.is_ok());
        let Ok(batch) = full else { return };
        assert!(batch.base.quad_count > 20);
        assert_eq!(batch.base.vertex_count, batch.base.quad_count * 6);
        assert!(!batch.draw_runs.is_empty());
        assert!(batch.sdf_quad_count > 0);
        assert!(batch.glyph_quad_count > 0);
        assert_eq!(
            batch
                .base
                .chunks
                .iter()
                .map(|chunk| chunk.quad_count)
                .sum::<usize>(),
            batch.base.quad_count
        );

        let far_damage = RectI16::new(0, 460, 20, 20);
        let culled = compiler.compile_pro(&plan, &[far_damage]);
        assert!(culled.is_ok());
        if let Ok(culled_batch) = culled {
            assert_eq!(culled_batch.base.quad_count, 0);
            assert!(culled_batch.draw_runs.is_empty());
        }

        let damage = RectI16::new(400, 200, 80, 80);
        let mut clip_plan = ProRenderPlan::new(2, ScreenId::Mixer);
        clip_plan.push(ProDrawCmd::PushClip {
            rect: RectI16::new(0, 0, 100, 100),
        });
        clip_plan.push(ProDrawCmd::FillRect {
            rect: RectI16::new(410, 210, 40, 40),
            color: ColorRgba8::rgb(200, 40, 40),
        });
        clip_plan.push(ProDrawCmd::PopClip);
        clip_plan.push(ProDrawCmd::FillRect {
            rect: RectI16::new(420, 220, 30, 30),
            color: ColorRgba8::rgb(40, 200, 40),
        });
        let clipped = compiler.compile_pro(&clip_plan, &[damage]);
        assert!(clipped.is_ok());
        if let Ok(clip_batch) = clipped {
            assert_eq!(clip_batch.base.quad_count, 1);
            assert_eq!(clip_batch.base.draw_runs.len(), 1);
        }
    }

    #[test]
    fn s07_03_legacy_draw_runs_and_waveform_crest_color_are_preserved() {
        let fill = ColorRgba8::rgb(20, 80, 160);
        let crest = ColorRgba8::rgb(0, 255, 0);
        let zero = ColorRgba8::rgb(0, 0, 255);
        let plan = RenderPlan {
            frame_revision: 3,
            active_screen: ScreenId::Mixer,
            full_redraw: true,
            dirty_rects: vec![RectI16::FULL_SCREEN],
            commands: vec![DrawCmd::Waveform {
                rect: RectI16::new(20, 20, 120, 80),
                peaks: vec![(-100, 100), (-80, 60), (-20, 90), (20, 110)],
                fill_color: fill,
                crest_color: crest,
                zero_color: zero,
            }],
            touch_targets: vec![],
            hit_targets: vec![],
            compact_hit_targets: vec![],
            drag_targets: vec![],
            lamp_frame: LampFrame::new(),
        };
        let mut compiler = Gles2PlanCompiler::new();
        let result = compiler.compile(&plan, &[RectI16::FULL_SCREEN]);
        assert!(result.is_ok());
        let Ok(batch) = result else { return };
        assert!(!batch.draw_runs.is_empty());
        assert!(batch
            .draw_runs
            .iter()
            .all(|run| run.shader == ShaderKind::Solid));
        let run_vertices: usize = batch.draw_runs.iter().map(|run| run.vertex_count).sum();
        assert_eq!(run_vertices, batch.vertex_count);
        let bytes = compiler.vbo_ring().active_bytes();
        let mut saw_fill = false;
        let mut saw_crest = false;
        let mut saw_zero = false;
        for vertex in bytes.chunks_exact(UI_VERTEX_STRIDE_BYTES) {
            let rgba = &vertex[16..20];
            saw_fill |= rgba == [fill.r, fill.g, fill.b, fill.a];
            saw_crest |= rgba == [crest.r, crest.g, crest.b, crest.a];
            saw_zero |= rgba == [zero.r, zero.g, zero.b, zero.a];
        }
        assert!(saw_fill && saw_crest && saw_zero);
    }

    #[test]
    fn s07_04_failed_frames_do_not_commit_frame_diff_state() {
        let mut plan = ProRenderPlan::new(1, ScreenId::Home);
        plan.push(ProDrawCmd::FillRect {
            rect: RectI16::new(10, 10, 40, 40),
            color: ColorRgba8::rgb(100, 120, 140),
        });
        plan.lamp_frame.pads_rgb[0][0] = 200;
        let mut runtime = Gles2Runtime::with_capabilities(Gles2Capabilities::software_only());
        assert!(runtime.submit_pro_plan(&plan).is_err());
        assert_eq!(runtime.frames_presented(), 0);
        plan.lamp_frame.pads_rgb[0][0] = 0;
        let recovered = runtime.submit_pro_plan(&plan);
        assert!(matches!(recovered, Ok(ref out) if !out.skipped_idle));
        assert_eq!(runtime.frames_presented(), 1);

        let mut probe_plan = ProRenderPlan::new(1, ScreenId::Home);
        probe_plan.push(ProDrawCmd::FillRect {
            rect: RectI16::new(20, 20, 30, 30),
            color: ColorRgba8::rgb(90, 110, 130),
        });
        probe_plan.lamp_frame.step_rgb[0][1] = 200;
        let mut raster = ProRasterizer::new();
        assert!(raster.submit_pro_auto_diff(&probe_plan).is_err());
        probe_plan.lamp_frame.step_rgb[0][1] = 0;
        let auto = raster.submit_pro_auto_diff(&probe_plan);
        assert!(matches!(auto, Ok((cmds, ref tracker)) if cmds > 0 && !tracker.is_empty()));

        let mut legacy = RenderPlan {
            frame_revision: 1,
            active_screen: ScreenId::Home,
            full_redraw: false,
            dirty_rects: vec![],
            commands: vec![DrawCmd::FillRect {
                rect: RectI16::new(5, 5, 20, 20),
                color: ColorRgba8::rgb(10, 20, 30),
            }],
            touch_targets: vec![],
            hit_targets: vec![],
            compact_hit_targets: vec![],
            drag_targets: vec![],
            lamp_frame: LampFrame::new(),
        };
        let mut rt_legacy = Gles2Runtime::with_capabilities(Gles2Capabilities::software_only());
        legacy.lamp_frame.pads_rgb[1][0] = 200;
        assert!(rt_legacy.submit_plan(&legacy).is_err());
        legacy.lamp_frame.pads_rgb[1][0] = 0;
        let ok = rt_legacy.submit_plan(&legacy);
        assert!(matches!(ok, Ok(ref out) if !out.skipped_idle));
    }

    #[test]
    fn s07_05_drop_shadow_clamp_and_pad_are_unified() {
        let legacy_plan = |blur: u8| RenderPlan {
            frame_revision: 1,
            active_screen: ScreenId::Home,
            full_redraw: false,
            dirty_rects: vec![],
            commands: vec![DrawCmd::DropShadow {
                rect: RectI16::new(100, 100, 50, 50),
                radius: 4,
                blur,
                color: ColorRgba8::rgb(0, 0, 0),
            }],
            touch_targets: vec![],
            hit_targets: vec![],
            compact_hit_targets: vec![],
            drag_targets: vec![],
            lamp_frame: LampFrame::new(),
        };
        let edge_damage = [RectI16::new(200, 150, 10, 10)];
        let mut compiler = Gles2PlanCompiler::new();
        let a = compiler.compile(&legacy_plan(64), &edge_damage);
        assert!(a.is_ok());
        let Ok(batch_a) = a else { return };
        assert_eq!(batch_a.quad_count, 1);
        let bytes_a = compiler.vbo_ring().active_bytes().to_vec();
        let b = compiler.compile(&legacy_plan(200), &edge_damage);
        assert!(b.is_ok());
        let Ok(batch_b) = b else { return };
        assert_eq!(batch_b.quad_count, 1);
        assert_eq!(bytes_a, compiler.vbo_ring().active_bytes());

        let pro_plan = |blur_px: f32| {
            let mut plan = ProRenderPlan::new(1, ScreenId::Home);
            plan.push(ProDrawCmd::DropShadow {
                rect: RectI16::new(100, 100, 50, 50),
                radius_px: 4.0,
                blur_px,
                color: ColorRgba8::rgb(0, 0, 0),
            });
            plan
        };
        let p1 = compiler.compile_pro(&pro_plan(64.0), &edge_damage);
        assert!(p1.is_ok());
        let Ok(pb1) = p1 else { return };
        assert_eq!(pb1.base.quad_count, 1);
        let p2 = compiler.compile_pro(&pro_plan(128.0), &edge_damage);
        assert!(p2.is_ok());
        let Ok(pb2) = p2 else { return };
        assert_eq!(pb2.base.quad_count, 1);
        assert_eq!(
            pb1.draw_runs.iter().map(|r| r.vertex_count).sum::<usize>(),
            pb2.draw_runs.iter().map(|r| r.vertex_count).sum::<usize>()
        );

        let mut fb64 = RgbaFramebuffer::new(240, 240);
        let mut fb128 = RgbaFramebuffer::new(240, 240);
        fb64.draw_drop_shadow(
            RectI16::new(80, 80, 60, 60),
            4.0,
            64.0,
            ColorRgba8::rgb(0, 0, 0),
        );
        fb128.draw_drop_shadow(
            RectI16::new(80, 80, 60, 60),
            4.0,
            128.0,
            ColorRgba8::rgb(0, 0, 0),
        );
        assert_eq!(fb64.pixels(), fb128.pixels());
    }

    #[test]
    fn s07_06_framebuffer_allocates_checked_rgba8_length() {
        let fb = RgbaFramebuffer::new(7, 5);
        assert_eq!(fb.pixels().len(), 7 * 5 * 4);
        let empty = RgbaFramebuffer::new(0, u16::MAX);
        assert!(empty.pixels().is_empty());
        #[cfg(target_pointer_width = "32")]
        {
            let overflow = RgbaFramebuffer::new(u16::MAX, u16::MAX);
            assert_eq!(overflow.width(), 0);
            assert_eq!(overflow.height(), 0);
            assert!(overflow.pixels().is_empty());
        }
    }
}
