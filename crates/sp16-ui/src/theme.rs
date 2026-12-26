//! Industrial dark high-contrast stage palette (`TORAIZ PRO STUDIO`) for the
//! native `800 x 480` `CWX4352` LVDS RGB565 display (`PRD §6.1`).

use sp16_core::SPI_LED_RGB_MAX;

use crate::ColorRgba8;

pub const BG_CANVAS: ColorRgba8 = ColorRgba8::rgb(11, 14, 20);
pub const BG_HEADER: ColorRgba8 = ColorRgba8::rgb(19, 24, 34);
pub const BG_BODY: ColorRgba8 = ColorRgba8::rgb(15, 19, 27);
pub const BG_PANEL: ColorRgba8 = ColorRgba8::rgb(22, 28, 39);
pub const BG_CARD: ColorRgba8 = ColorRgba8::rgb(28, 35, 49);
pub const BG_CARD_ACTIVE: ColorRgba8 = ColorRgba8::rgb(35, 45, 64);
pub const BG_FOOTER: ColorRgba8 = ColorRgba8::rgb(20, 25, 36);
pub const BG_MODAL_SCRIM: ColorRgba8 = ColorRgba8::rgba(6, 8, 12, 210);
pub const BG_MODAL: ColorRgba8 = ColorRgba8::rgb(24, 31, 45);
pub const BG_METER_TRACK: ColorRgba8 = ColorRgba8::rgb(14, 18, 26);

pub const BORDER_SUBTLE: ColorRgba8 = ColorRgba8::rgb(43, 53, 72);
pub const BORDER_STRONG: ColorRgba8 = ColorRgba8::rgb(68, 84, 112);

pub const ACCENT_BLUE: ColorRgba8 = ColorRgba8::rgb(47, 129, 247); // #2F81F7
pub const ACCENT_GREEN: ColorRgba8 = ColorRgba8::rgb(46, 160, 67);
pub const ACCENT_AMBER: ColorRgba8 = ColorRgba8::rgb(227, 160, 8);
pub const ACCENT_RED: ColorRgba8 = ColorRgba8::rgb(248, 81, 73);
pub const ACCENT_CYAN: ColorRgba8 = ColorRgba8::rgb(57, 197, 207);

pub const TEXT_PRIMARY: ColorRgba8 = ColorRgba8::rgb(240, 246, 252);
pub const TEXT_SECONDARY: ColorRgba8 = ColorRgba8::rgb(155, 169, 190);
pub const TEXT_MUTED: ColorRgba8 = ColorRgba8::rgb(110, 124, 145);

/// 16 distinct high-contrast swatch colors for Racks `R01..R16` and Tracks `T01..T16`.
pub const RACK_COLORS: [ColorRgba8; 16] = [
    ColorRgba8::rgb(235, 87, 87),   // R01 Coral Red
    ColorRgba8::rgb(242, 153, 74),  // R02 Amber Orange
    ColorRgba8::rgb(242, 201, 76),  // R03 Warm Gold
    ColorRgba8::rgb(111, 207, 151), // R04 Mint Green
    ColorRgba8::rgb(46, 160, 67),   // R05 Emerald
    ColorRgba8::rgb(57, 197, 207),  // R06 Cyan
    ColorRgba8::rgb(47, 129, 247),  // R07 Cobalt Blue
    ColorRgba8::rgb(121, 134, 248), // R08 Indigo
    ColorRgba8::rgb(163, 113, 247), // R09 Violet
    ColorRgba8::rgb(219, 97, 162),  // R10 Magenta
    ColorRgba8::rgb(247, 120, 186), // R11 Rose
    ColorRgba8::rgb(255, 123, 114), // R12 Salmon
    ColorRgba8::rgb(210, 153, 34),  // R13 Ochre
    ColorRgba8::rgb(86, 211, 100),  // R14 Lime
    ColorRgba8::rgb(88, 166, 255),  // R15 Sky
    ColorRgba8::rgb(188, 140, 255), // R16 Lavender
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
