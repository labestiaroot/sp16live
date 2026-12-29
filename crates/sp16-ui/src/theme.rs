//! Authoritative `sixteen-ui` Matte Charcoal Studio Console Palette
//! for the native `800 x 480` `CWX4352` LVDS display (`PRD §6.1`).
//!
//! Strict visual restraint:
//! - Matte charcoal surfaces (`#090B0E` -> `#13161B` -> `#1A1E25` -> `#242A35`)
//! - Uniform `1 px` `#2A313D` hairlines on resting controls (zero rainbow neon outlines!)
//! - Semantic color strictly reserved for active focus (`#2E8BFF`), play/LED (`#38DF82`),
//!   P-Lock/mod (`#FF5C70`), caution/arm-mute (`#F7B83D`), REC/clip (`#FF5C70`), and
//!   warm copper DSP curves (`#E68A3E`).

use sp16_core::SPI_LED_RGB_MAX;

use crate::ColorRgba8;

// ---------------------------------------------------------------------------
// Core `sixteen-ui` Matte Charcoal Surfaces
// ---------------------------------------------------------------------------
pub const BG_CANVAS: ColorRgba8 = ColorRgba8::rgb(9, 11, 14); // #090B0E
pub const SURFACE_1: ColorRgba8 = ColorRgba8::rgb(19, 22, 27); // #13161B
pub const SURFACE_2: ColorRgba8 = ColorRgba8::rgb(26, 30, 37); // #1A1E25
pub const SURFACE_3: ColorRgba8 = ColorRgba8::rgb(36, 42, 53); // #242A35

pub const BG_HEADER: ColorRgba8 = SURFACE_1;
pub const BG_HEADER_TOP: ColorRgba8 = SURFACE_1;
pub const BG_HEADER_BOT: ColorRgba8 = SURFACE_1;

pub const BG_BODY: ColorRgba8 = BG_CANVAS;
pub const BG_PANEL: ColorRgba8 = SURFACE_1;
pub const BG_PANEL_TOP: ColorRgba8 = SURFACE_1;
pub const BG_PANEL_BOT: ColorRgba8 = SURFACE_1;

pub const BG_CARD: ColorRgba8 = SURFACE_2;
pub const BG_CARD_TOP: ColorRgba8 = SURFACE_2;
pub const BG_CARD_BOT: ColorRgba8 = SURFACE_2;
pub const BG_CARD_ACTIVE: ColorRgba8 = SURFACE_3;
pub const BG_CARD_ACTIVE_TOP: ColorRgba8 = SURFACE_3;
pub const BG_CARD_ACTIVE_BOT: ColorRgba8 = SURFACE_3;
/// Matte `#1A1E25` + `16%` `#2E8BFF29` selection fill (pre-blended opaque for crisp contrast).
pub const BG_CARD_SEL: ColorRgba8 = ColorRgba8::rgb(29, 47, 71); // #1D2F47

pub const BG_FOOTER: ColorRgba8 = SURFACE_1;
pub const BG_FOOTER_TOP: ColorRgba8 = SURFACE_1;
pub const BG_FOOTER_BOT: ColorRgba8 = SURFACE_1;

pub const BG_MODAL_SCRIM: ColorRgba8 = ColorRgba8::rgba(9, 11, 14, 184); // #090B0EB8
pub const BG_MODAL: ColorRgba8 = SURFACE_1;
pub const BG_MODAL_TOP: ColorRgba8 = SURFACE_2;
pub const BG_MODAL_BOT: ColorRgba8 = SURFACE_1;
pub const SHADOW_MODAL: ColorRgba8 = ColorRgba8::rgba(0, 0, 0, 150);
pub const SHADOW_CARD: ColorRgba8 = ColorRgba8::rgba(0, 0, 0, 72);

pub const BG_METER_TRACK: ColorRgba8 = ColorRgba8::rgb(20, 24, 31); // #14181F
pub const BG_GRAPH: ColorRgba8 = ColorRgba8::rgb(14, 17, 22); // #0E1116 deep plot cavity
pub const BG_FADER_SLOT: ColorRgba8 = BG_CANVAS;
pub const FADER_CAP_TOP: ColorRgba8 = ColorRgba8::rgb(232, 236, 242);
pub const FADER_CAP_BOT: ColorRgba8 = ColorRgba8::rgb(198, 204, 214);

/// Subtle dark-emerald active rack surface tint (`core-home-global.png`).
pub const RACK_ACTIVE_TINT: ColorRgba8 = ColorRgba8::rgb(30, 57, 50); // #1E3932
/// Subtle warm charcoal surface tint for loaded tracks (`core-home-global.png`).
pub const TRACK_LOADED_TINT: ColorRgba8 = ColorRgba8::rgb(33, 27, 25); // #211B19
/// Subtle inactive/empty card fill inside recessed panes (`core-home-global.png`).
pub const TILE_EMPTY_BG: ColorRgba8 = ColorRgba8::rgb(16, 19, 24); // #101318

// ---------------------------------------------------------------------------
// Hairlines & Plot Grids
// ---------------------------------------------------------------------------
pub const BORDER_HAIRLINE: ColorRgba8 = ColorRgba8::rgb(42, 49, 61); // #2A313D
pub const BORDER_SUBTLE: ColorRgba8 = ColorRgba8::rgb(42, 49, 61); // #2A313D
pub const BORDER_STRONG: ColorRgba8 = ColorRgba8::rgb(66, 76, 94); // #424C5E
pub const GRID_LINE: ColorRgba8 = ColorRgba8::rgb(30, 35, 44); // #1E232C
pub const GRID_ZERO: ColorRgba8 = ColorRgba8::rgb(46, 54, 69); // #2E3645

// ---------------------------------------------------------------------------
// Semantic Accents & DSP Plot Colors
// ---------------------------------------------------------------------------
pub const ACCENT_BLUE: ColorRgba8 = ColorRgba8::rgb(46, 139, 255); // #2E8BFF focus / selection
pub const ACCENT_WEAK: ColorRgba8 = ColorRgba8::rgba(46, 139, 255, 41); // #2E8BFF29 (16% tint)
pub const ACCENT_MOD: ColorRgba8 = ColorRgba8::rgb(255, 92, 112); // #FF5C70 coral dot / P-Lock
pub const ACCENT_GREEN: ColorRgba8 = ColorRgba8::rgb(56, 223, 130); // #38DF82 emerald play / LED
pub const ACCENT_AMBER: ColorRgba8 = ColorRgba8::rgb(247, 184, 61); // #F7B83D warn / arm-mute / -6dB
pub const ACCENT_RED: ColorRgba8 = ColorRgba8::rgb(255, 92, 112); // #FF5C70 REC / clip / danger
pub const ACCENT_CYAN: ColorRgba8 = ColorRgba8::rgb(46, 139, 255); // Unified calm studio blue
pub const ACCENT_VIOLET: ColorRgba8 = ColorRgba8::rgb(148, 142, 232); // Muted studio slate-violet
pub const ACCENT_MAGENTA: ColorRgba8 = ACCENT_MOD; // Coral mod accent
pub const DSP_COPPER: ColorRgba8 = ColorRgba8::rgb(230, 138, 62); // #E68A3E signature DSP curve
pub const DSP_COPPER_FILL: ColorRgba8 = ColorRgba8::rgba(230, 138, 62, 36); // 14% copper fill
pub const WAVE_ROSE: ColorRgba8 = ColorRgba8::rgb(180, 97, 148); // #B46194
pub const WAVE_ROSE_FILL: ColorRgba8 = ColorRgba8::rgba(180, 97, 148, 160);
pub const KNOB_TRACK_BG: ColorRgba8 = BORDER_HAIRLINE;

// ---------------------------------------------------------------------------
// High-Contrast Crisp Inter Typography Tiers
// ---------------------------------------------------------------------------
pub const TEXT_PRIMARY: ColorRgba8 = ColorRgba8::rgb(232, 236, 242); // #E8ECF2
pub const TEXT_SECONDARY: ColorRgba8 = ColorRgba8::rgb(163, 172, 186); // #A3ACBA
pub const TEXT_MUTED: ColorRgba8 = ColorRgba8::rgb(107, 116, 130); // #6B7482

/// 16 OKLCH-balanced hardware-matched channel colors (`sixteen-ui` `tokens.json`).
pub const RACK_COLORS: [ColorRgba8; 16] = [
    ColorRgba8::rgb(255, 126, 114), // 1  #FF7E72
    ColorRgba8::rgb(253, 131, 88),  // 2  #FD8358
    ColorRgba8::rgb(246, 140, 54),  // 3  #F68C36
    ColorRgba8::rgb(234, 150, 2),   // 4  #EA9602
    ColorRgba8::rgb(217, 161, 0),   // 5  #D9A100
    ColorRgba8::rgb(195, 172, 0),   // 6  #C3AC00
    ColorRgba8::rgb(148, 187, 59),  // 7  #94BB3B
    ColorRgba8::rgb(81, 198, 114),  // 8  #51C672
    ColorRgba8::rgb(0, 202, 155),   // 9  #00CA9B
    ColorRgba8::rgb(0, 199, 210),   // 10 #00C7D2
    ColorRgba8::rgb(63, 179, 255),  // 11 #3FB3FF
    ColorRgba8::rgb(136, 162, 255), // 12 #88A2FF
    ColorRgba8::rgb(179, 148, 255), // 13 #B394FF
    ColorRgba8::rgb(215, 135, 233), // 14 #D787E9
    ColorRgba8::rgb(240, 126, 194), // 15 #F07EC2
    ColorRgba8::rgb(254, 123, 148), // 16 #FE7B94
];

/// Dimmed matte channel colors (`sixteen-ui` `tokens.json` `dim`, OKLCH L=0.42 C=0.10)
/// for quiet resting/unloaded channel badges and mixer tags.
pub const RACK_COLORS_DIM: [ColorRgba8; 16] = [
    ColorRgba8::rgb(122, 52, 46),  // 1  #7A342E
    ColorRgba8::rgb(121, 55, 30),  // 2  #79371E
    ColorRgba8::rgb(117, 59, 7),   // 3  #753B07
    ColorRgba8::rgb(111, 65, 0),   // 4  #6F4100
    ColorRgba8::rgb(102, 71, 0),   // 5  #664700
    ColorRgba8::rgb(90, 77, 0),    // 6  #5A4D00
    ColorRgba8::rgb(65, 86, 10),   // 7  #41560A
    ColorRgba8::rgb(25, 92, 46),   // 8  #195C2E
    ColorRgba8::rgb(0, 94, 69),    // 9  #005E45
    ColorRgba8::rgb(0, 92, 98),    // 10 #005C62
    ColorRgba8::rgb(11, 81, 127),  // 11 #0B517F
    ColorRgba8::rgb(58, 72, 131),  // 12 #3A4883
    ColorRgba8::rgb(82, 64, 125),  // 13 #52407D
    ColorRgba8::rgb(101, 57, 111), // 14 #65396F
    ColorRgba8::rgb(114, 52, 89),  // 15 #723459
    ColorRgba8::rgb(121, 50, 64),  // 16 #793240
];

#[inline]
const fn scale_led_channel(v: u8, dim_shift: u8) -> u8 {
    let scaled = ((v as u16) * (SPI_LED_RGB_MAX as u16)) / 255;
    let shifted = (scaled as u8) >> dim_shift;
    if shifted > SPI_LED_RGB_MAX {
        SPI_LED_RGB_MAX
    } else {
        shifted
    }
}

/// Converts an 8-bit display swatch color into a hardware-safe panel LED RGB triple
/// strictly clamped to `0..=SPI_LED_RGB_MAX` (`0..=74`).
#[inline]
pub const fn swatch_to_led(c: ColorRgba8, dim_shift: u8) -> [u8; 3] {
    [
        scale_led_channel(c.r, dim_shift),
        scale_led_channel(c.g, dim_shift),
        scale_led_channel(c.b, dim_shift),
    ]
}

#[inline]
pub const fn rack_color(index: usize) -> ColorRgba8 {
    RACK_COLORS[index & 0x0F]
}

#[inline]
pub const fn rack_color_dim(index: usize) -> ColorRgba8 {
    RACK_COLORS_DIM[index & 0x0F]
}

/// Returns a translucent tint of `c` with explicit alpha `a`.
#[inline]
pub const fn with_alpha(c: ColorRgba8, a: u8) -> ColorRgba8 {
    ColorRgba8::rgba(c.r, c.g, c.b, a)
}

/// Alpha-blends `fg` over opaque `bg` and returns an opaque color.
#[inline]
pub const fn blend_over(bg: ColorRgba8, fg: ColorRgba8) -> ColorRgba8 {
    let a = fg.a as u16;
    let inv = 255u16 - a;
    let r = ((fg.r as u16 * a) + (bg.r as u16 * inv) + 127) / 255;
    let g = ((fg.g as u16 * a) + (bg.g as u16 * inv) + 127) / 255;
    let b = ((fg.b as u16 * a) + (bg.b as u16 * inv) + 127) / 255;
    ColorRgba8::rgb(r as u8, g as u8, b as u8)
}

/// Formats linear gain (`0.0..=2.0`, where `1.0 == 0.0 dB`) into a compact tabular dB label.
pub fn format_gain_db(linear: f32) -> String {
    if !linear.is_finite() || linear <= 0.001 {
        return "-inf".to_owned();
    }
    let db = 20.0 * linear.log10();
    if db.abs() < 0.05 {
        "0.0 dB".to_owned()
    } else if db > 0.0 {
        format!("+{db:.1} dB")
    } else {
        format!("{db:.1} dB")
    }
}

/// Formats normalized pan (`-1.0..=1.0`) into `C`, `L50`, `R32`.
pub fn format_pan(pan: f32) -> String {
    if !pan.is_finite() || pan.abs() < 0.02 {
        return "C".to_owned();
    }
    let pct = (pan.abs().clamp(0.0, 1.0) * 50.0).round() as u8;
    if pan < 0.0 {
        format!("L{pct}")
    } else {
        format!("R{pct}")
    }
}

/// Formats frequency in Hz cleanly (`80 Hz`, `1.24 kHz`).
pub fn format_freq_hz(hz: f32) -> String {
    let f = if hz.is_finite() {
        hz.clamp(20.0, 20_000.0)
    } else {
        1_000.0
    };
    if f >= 1_000.0 {
        format!("{:.2} kHz", f / 1_000.0)
    } else {
        format!("{:.0} Hz", f)
    }
}

/// Formats millisecond durations cleanly (`0.5 ms`, `240 ms`, `1.45 s`).
pub fn format_ms(ms: f32) -> String {
    let v = if ms.is_finite() { ms.max(0.0) } else { 0.0 };
    if v >= 1_000.0 {
        format!("{:.2} s", v / 1_000.0)
    } else if v >= 10.0 {
        format!("{:.0} ms", v)
    } else {
        format!("{:.1} ms", v)
    }
}
