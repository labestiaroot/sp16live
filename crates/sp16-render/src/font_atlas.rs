//! Embedded 8-bit anti-aliased multi-size glyph atlas (`512 x 256` power-of-two `GL_ALPHA`).
//!
//! Baked from SIL OFL 1.1 **Inter 4.1** (Regular / Medium with tabular open numerals /
//! SemiBold) + DejaVu Sans symbol fallback via `scripts/gen_font_atlas.py`, with strict
//! tabular numerals (`0`..=`9`) across all 6 tiers so live BPM, dB, pan, and time displays
//! never jitter horizontally.

use std::sync::OnceLock;

use sp16_ui::FontSize;

use crate::font_atlas_data::{
    ASCII_GLYPHS, ASCII_GLYPH_COUNT, ATLAS_ALPHA_RLE, ATLAS_HEIGHT, ATLAS_RLE_BYTES_LEN,
    ATLAS_WIDTH, STYLE_COUNT, STYLE_METRICS, SYMBOL_CODEPOINTS, SYMBOL_GLYPHS,
};

const _: () = {
    assert!(
        ATLAS_ALPHA_RLE.len() == ATLAS_RLE_BYTES_LEN,
        "Embedded RLE glyph atlas length must match generated table"
    );
};

pub const ASCII_FIRST: u32 = 0x20;
pub const ASCII_LAST: u32 = 0x7E;

const HYPHEN_ASCII_IDX: usize = (b'-' as u32 - ASCII_FIRST) as usize;

/// Inter-Medium bakes `'-'` with full tabular `digit_advance` (e.g. `advance_x = 12` for a
/// `6 px` stroke at `Value` `18 px`), creating a wide visual space (`"- 14.7 dB"`).
/// Tighten sidebearings to `1 px` left / `1 px` right whenever raw advance exceeds `w + 2`
/// so negative dB/pan/pitch readouts render tightly like `"+5.3 dB"` across software & GLES2.
const fn tight_hyphen_entry(style_idx: usize) -> GlyphEntry {
    let base = ASCII_GLYPHS[style_idx][HYPHEN_ASCII_IDX];
    let tight_adv = base.w.saturating_add(2);
    if base.w > 0 && base.advance_x > tight_adv {
        GlyphEntry {
            bearing_x: 1,
            advance_x: tight_adv,
            ..base
        }
    } else {
        base
    }
}

const TIGHT_HYPHEN_GLYPHS: [GlyphEntry; STYLE_COUNT] = [
    tight_hyphen_entry(0),
    tight_hyphen_entry(1),
    tight_hyphen_entry(2),
    tight_hyphen_entry(3),
    tight_hyphen_entry(4),
    tight_hyphen_entry(5),
];

/// 6 native 1:1 `800 x 480` Inter 4.1 typography styles baked into the shared 8-bit alpha atlas.
#[repr(u8)]
#[derive(Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Debug, Default)]
pub enum TextStyle {
    /// 10 px Inter-Medium — crisp micro-captions (`VOLUME`, `PAN`, `BPM`, `-2.0`, `M`, `S`, `SMPL`).
    Caption = 0,
    /// 10 px Inter-SemiBold — compact channel badges (`1..16`, `R01`, `P01`, `1FX`, `SND A`).
    Badge = 1,
    /// 12 px Inter-Regular — sample names, breadcrumbs, and standard list body copy.
    #[default]
    Body = 2,
    /// 12 px Inter-SemiBold — rack titles (`KICK`, `PERC`, `BASS`), active tabs, headers.
    BodyStrong = 3,
    /// 18 px Inter-Medium — centered tabular live values (`118`, `C`, `0.0`, `128.0`, `001:04:04`).
    Value = 4,
    /// 22 px Inter-Medium — hero numeric readouts & modal titles with tabular numerals.
    Display = 5,
}

impl TextStyle {
    pub const ALL: [Self; STYLE_COUNT] = [
        Self::Caption,
        Self::Badge,
        Self::Body,
        Self::BodyStrong,
        Self::Value,
        Self::Display,
    ];

    #[inline]
    pub const fn index(self) -> usize {
        self as usize
    }

    #[inline]
    pub const fn metrics(self) -> FontStyleMetrics {
        STYLE_METRICS[self as usize]
    }
}

impl From<FontSize> for TextStyle {
    #[inline]
    fn from(size: FontSize) -> Self {
        match size {
            FontSize::Badge => Self::Badge,
            FontSize::Body => Self::Body,
            FontSize::Value => Self::Value,
        }
    }
}

/// Horizontal text alignment inside a bounding rectangle.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum TextAlign {
    #[default]
    Left,
    Center,
    Right,
}

/// Line-box metrics for one typography style.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub struct FontStyleMetrics {
    pub px_size: u8,
    pub line_height: u8,
    pub ascent: i8,
    pub descent: i8,
    pub digit_advance: u8,
}

/// Packed glyph placement and advance metrics in the shared 8-bit alpha atlas.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub struct GlyphEntry {
    pub codepoint: u32,
    pub atlas_x: u16,
    pub atlas_y: u16,
    pub w: u8,
    pub h: u8,
    pub bearing_x: i8,
    pub bearing_y: i8,
    pub advance_x: u8,
}

/// Decodes the PackBits-style RLE alpha buffer into a `width * height` 8-bit slice.
///
/// Header `0..=127` emits `(hdr + 1)` literal bytes; header `128..=255` repeats the
/// following byte `(257 - hdr)` times. Truncated streams pad cleanly with `0`.
pub fn decode_packbits_rle(encoded: &[u8], expected_len: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(expected_len);
    let mut i = 0usize;
    let n = encoded.len();

    while i < n && out.len() < expected_len {
        let hdr = encoded[i];
        i += 1;
        if hdr <= 127 {
            let count = (usize::from(hdr) + 1).min(expected_len - out.len());
            let avail = n.saturating_sub(i);
            let take = count.min(avail);
            out.extend_from_slice(&encoded[i..i + take]);
            i += take;
        } else {
            let count = (257usize - usize::from(hdr)).min(expected_len - out.len());
            let val = encoded.get(i).copied().unwrap_or(0);
            if i < n {
                i += 1;
            }
            out.resize(out.len() + count, val);
        }
    }

    if out.len() < expected_len {
        out.resize(expected_len, 0);
    }
    out
}

/// Shared 8-bit anti-aliased glyph atlas usable by both `SoftwareRasterizer` and GLES 2.0.
#[derive(Clone, Debug)]
pub struct GlyphAtlas {
    width: u16,
    height: u16,
    alpha: Vec<u8>,
}

static GLOBAL_ATLAS: OnceLock<GlyphAtlas> = OnceLock::new();

impl GlyphAtlas {
    /// Returns the process-wide lazily decoded `GlyphAtlas` singleton (`512 x 256`, 128 KiB).
    pub fn global() -> &'static Self {
        GLOBAL_ATLAS.get_or_init(Self::decode_embedded)
    }

    /// Decodes the embedded RLE alpha texture into a fresh `GlyphAtlas` instance.
    pub fn decode_embedded() -> Self {
        let expected = usize::from(ATLAS_WIDTH) * usize::from(ATLAS_HEIGHT);
        let alpha = decode_packbits_rle(ATLAS_ALPHA_RLE, expected);
        Self {
            width: ATLAS_WIDTH,
            height: ATLAS_HEIGHT,
            alpha,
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

    /// Raw `width * height` 8-bit alpha bytes, ready for `glTexImage2D(GL_ALPHA)`.
    #[inline]
    pub fn alpha_pixels(&self) -> &[u8] {
        &self.alpha
    }

    #[inline]
    pub const fn metrics(&self, style: TextStyle) -> FontStyleMetrics {
        style.metrics()
    }

    /// Looks up a glyph entry in O(1) for ASCII `0x20..=0x7E` or O(log N) for Unicode symbols.
    /// Unknown characters fall back cleanly to `'?'`.
    #[inline]
    pub fn glyph(&self, style: TextStyle, ch: char) -> &'static GlyphEntry {
        let style_idx = style.index();
        if ch == '-' {
            return &TIGHT_HYPHEN_GLYPHS[style_idx];
        }
        let cp = ch as u32;
        if (ASCII_FIRST..=ASCII_LAST).contains(&cp) {
            let idx = (cp - ASCII_FIRST) as usize;
            return &ASCII_GLYPHS[style_idx][idx];
        }
        if let Ok(sym_idx) = SYMBOL_CODEPOINTS.binary_search(&cp) {
            return &SYMBOL_GLYPHS[style_idx][sym_idx];
        }
        // Fallback to '?' (0x3F)
        let fallback_idx = ((b'?' as u32) - ASCII_FIRST) as usize;
        &ASCII_GLYPHS[style_idx][fallback_idx.min(ASCII_GLYPH_COUNT - 1)]
    }

    /// Normalized `[u0, v0, u1, v1]` texture coordinates in `[0.0, 1.0]` for GLES 2.0 quads.
    #[inline]
    pub fn glyph_uv(&self, entry: &GlyphEntry) -> [f32; 4] {
        let inv_w = 1.0 / f32::from(self.width);
        let inv_h = 1.0 / f32::from(self.height);
        let u0 = f32::from(entry.atlas_x) * inv_w;
        let v0 = f32::from(entry.atlas_y) * inv_h;
        let u1 = f32::from(entry.atlas_x.saturating_add(u16::from(entry.w))) * inv_w;
        let v1 = f32::from(entry.atlas_y.saturating_add(u16::from(entry.h))) * inv_h;
        [u0, v0, u1, v1]
    }

    /// Samples a single 8-bit alpha coverage value at atlas pixel `(x, y)`.
    #[inline]
    pub fn sample_alpha(&self, x: u16, y: u16) -> u8 {
        if x >= self.width || y >= self.height {
            return 0;
        }
        let idx = usize::from(y) * usize::from(self.width) + usize::from(x);
        self.alpha.get(idx).copied().unwrap_or(0)
    }

    /// Measures `(advance_width_px, line_height_px)` for a single-line string.
    pub fn measure_text(&self, text: &str, style: TextStyle) -> (u16, u16) {
        let mut width: u32 = 0;
        for ch in text.chars() {
            let g = self.glyph(style, ch);
            width = width.saturating_add(u32::from(g.advance_x));
        }
        let w = width.min(u32::from(u16::MAX)) as u16;
        (w, u16::from(style.metrics().line_height))
    }

    /// Truncates `text` with `'…'` (`U+2026`) if its measured pixel width exceeds `max_w`.
    pub fn truncate_with_ellipsis(&self, text: &str, style: TextStyle, max_w: u16) -> String {
        let (full_w, _) = self.measure_text(text, style);
        if full_w <= max_w {
            return text.to_owned();
        }
        let ellipsis_w = u16::from(self.glyph(style, '\u{2026}').advance_x);
        if max_w < ellipsis_w {
            return String::new();
        }
        let budget = max_w - ellipsis_w;
        let mut out = String::with_capacity(text.len());
        let mut acc: u16 = 0;
        for ch in text.chars() {
            let adv = u16::from(self.glyph(style, ch).advance_x);
            if acc.saturating_add(adv) > budget {
                break;
            }
            out.push(ch);
            acc = acc.saturating_add(adv);
        }
        out.push('\u{2026}');
        out
    }
}
