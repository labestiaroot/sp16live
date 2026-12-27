pub const SPI_LED_RGB_MAX: u8 = 74;
pub const SPI_DIMMER_MIN: u8 = 1;
pub const SPI_DIMMER_MAX: u8 = 4;
pub const DAC7811_MIN_CODE: u16 = 4;
pub const DAC7811_MAX_CODE: u16 = 3276;
pub const DAC7811_CTRL_LOAD: u16 = 0x1000;

#[repr(transparent)]
#[derive(Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Debug, Default)]
pub struct LedLevel(u8);

impl LedLevel {
    pub const OFF: Self = Self(0);
    pub const MAX: Self = Self(SPI_LED_RGB_MAX);

    #[inline]
    pub const fn new(raw: u8) -> Option<Self> {
        if raw <= SPI_LED_RGB_MAX {
            Some(Self(raw))
        } else {
            None
        }
    }

    #[inline]
    pub const fn clamped(raw: u8) -> Self {
        if raw <= SPI_LED_RGB_MAX {
            Self(raw)
        } else {
            Self(SPI_LED_RGB_MAX)
        }
    }

    #[inline]
    pub const fn get(self) -> u8 {
        self.0
    }
}

#[repr(transparent)]
#[derive(Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Debug)]
pub struct DimLevel(u8);

impl DimLevel {
    pub const MIN: Self = Self(SPI_DIMMER_MIN);
    pub const MAX: Self = Self(SPI_DIMMER_MAX);

    #[inline]
    pub const fn new(raw: u8) -> Option<Self> {
        if raw >= SPI_DIMMER_MIN && raw <= SPI_DIMMER_MAX {
            Some(Self(raw))
        } else {
            None
        }
    }

    #[inline]
    pub const fn clamped(raw: u8) -> Self {
        if raw < SPI_DIMMER_MIN {
            Self(SPI_DIMMER_MIN)
        } else if raw > SPI_DIMMER_MAX {
            Self(SPI_DIMMER_MAX)
        } else {
            Self(raw)
        }
    }

    #[inline]
    pub const fn get(self) -> u8 {
        self.0
    }
}

impl Default for DimLevel {
    fn default() -> Self {
        Self::MAX
    }
}

#[repr(transparent)]
#[derive(Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Debug)]
pub struct Dac7811Code(u16);

impl Dac7811Code {
    pub const MIN: Self = Self(DAC7811_MIN_CODE);
    pub const MAX: Self = Self(DAC7811_MAX_CODE);

    #[inline]
    pub const fn new(raw: u16) -> Option<Self> {
        if raw >= DAC7811_MIN_CODE && raw <= DAC7811_MAX_CODE {
            Some(Self(raw))
        } else {
            None
        }
    }

    #[inline]
    pub const fn clamped(raw: u16) -> Self {
        if raw < DAC7811_MIN_CODE {
            Self(DAC7811_MIN_CODE)
        } else if raw > DAC7811_MAX_CODE {
            Self(DAC7811_MAX_CODE)
        } else {
            Self(raw)
        }
    }

    #[inline]
    pub const fn get(self) -> u16 {
        self.0
    }

    #[inline]
    pub const fn to_be_wire(self) -> [u8; 2] {
        let word = DAC7811_CTRL_LOAD | self.0;
        word.to_be_bytes()
    }
}

impl Default for Dac7811Code {
    fn default() -> Self {
        Self::MIN
    }
}

#[repr(C)]
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct LampFrame {
    pub pads_rgb: [[u8; 3]; 16],
    pub step_rgb: [[u8; 3]; 16],
    /// Legacy 16-bit button LED bitfield (OR'd into `TX[97..=98]` for backwards compatibility).
    pub button_leds: u16,
    /// Full 5-byte monochrome LED bitfield (`TX[97..=101]`, active-HIGH).
    /// - `[0]` (`TX[97]`): BarPos1..4 (bits 0..3), Bar1..4 (bits 4..7)
    /// - `[1]` (`TX[98]`): StripLed1..8 (bits 0..7)
    /// - `[2]` (`TX[99]`): StripHold(0), Mute(1), Slice(2), Scale(3), Track(4), Stop(5), Rec(6)
    /// - `[3]` (`TX[100]`): StripModePitch(0), Repeat(1), User1(2), User2(3), Play(4), Pattern(5), Scene(6)
    /// - `[4]` (`TX[101]`): AfsOver(1), AfsActive(3)
    pub mono_leds: [u8; 5],
    /// Monochrome LED DIM flags (`TX[105..=107]` = `0x69..=0x6B`).
    pub dim_flags: [u8; 3],
    pub dimmer: u8,
    pub hard_mute: bool,
    pub standby_req: bool,
}

impl LampFrame {
    #[inline]
    pub const fn new() -> Self {
        Self {
            pads_rgb: [[0; 3]; 16],
            step_rgb: [[0; 3]; 16],
            button_leds: 0,
            mono_leds: [0; 5],
            dim_flags: [0; 3],
            dimmer: SPI_DIMMER_MAX,
            hard_mute: false,
            standby_req: false,
        }
    }

    /// Sets the 8-LED capacitive touch-strip bar bitmask (`TX[98]`).
    #[inline]
    pub fn set_strip_leds(&mut self, mask: u8) {
        self.mono_leds[1] = mask;
    }

    /// Sets the 4 BAR button LEDs (`TX[97]` bits 4..=7) and 4 bar-position LEDs (`TX[97]` bits 0..=3).
    #[inline]
    pub fn set_bar_leds(&mut self, bar_buttons_mask: u8, bar_pos_mask: u8) {
        self.mono_leds[0] = ((bar_buttons_mask & 0x0F) << 4) | (bar_pos_mask & 0x0F);
    }

    /// Sets a bit in `mono_leds[byte_idx]` (`0..5`, corresponding to `TX[97 + byte_idx]`).
    #[inline]
    pub fn set_mono_bit(&mut self, byte_idx: usize, bit: u8, on: bool) {
        if byte_idx < 5 && bit < 8 {
            let mask = 1u8 << bit;
            if on {
                self.mono_leds[byte_idx] |= mask;
            } else {
                self.mono_leds[byte_idx] &= !mask;
            }
        }
    }

    /// Sets a DIM flag bit in `dim_flags[dim_idx]` (`0..3`, corresponding to `TX[105 + dim_idx]`).
    #[inline]
    pub fn set_dim_bit(&mut self, dim_idx: usize, bit: u8, dim: bool) {
        if dim_idx < 3 && bit < 8 {
            let mask = 1u8 << bit;
            if dim {
                self.dim_flags[dim_idx] |= mask;
            } else {
                self.dim_flags[dim_idx] &= !mask;
            }
        }
    }

    pub fn clamp_in_place(&mut self) {
        for rgb in self.pads_rgb.iter_mut().chain(self.step_rgb.iter_mut()) {
            rgb[0] = rgb[0].min(SPI_LED_RGB_MAX);
            rgb[1] = rgb[1].min(SPI_LED_RGB_MAX);
            rgb[2] = rgb[2].min(SPI_LED_RGB_MAX);
        }
        self.dimmer = self.dimmer.clamp(SPI_DIMMER_MIN, SPI_DIMMER_MAX);
    }
}

impl Default for LampFrame {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn led_dimmer_and_dac_bounds_are_enforced() {
        assert_eq!(LedLevel::new(74).map(LedLevel::get), Some(74));
        assert_eq!(LedLevel::new(75), None);
        assert_eq!(LedLevel::clamped(255).get(), 74);

        assert_eq!(DimLevel::new(0), None);
        assert_eq!(DimLevel::new(5), None);
        assert_eq!(DimLevel::clamped(0).get(), 1);
        assert_eq!(DimLevel::clamped(9).get(), 4);

        assert_eq!(Dac7811Code::new(3), None);
        assert_eq!(Dac7811Code::new(3277), None);
        assert_eq!(Dac7811Code::clamped(0).to_be_wire(), [0x10, 0x04]);
        assert_eq!(Dac7811Code::clamped(4095).to_be_wire(), [0x1C, 0xCC]);
    }

    #[test]
    fn lamp_frame_clamp_in_place_caps_all_leds_and_dimmer() {
        let mut frame = LampFrame::new();
        frame.pads_rgb[0] = [255, 100, 74];
        frame.step_rgb[15] = [80, 0, 200];
        frame.dimmer = 0;

        frame.clamp_in_place();

        assert_eq!(frame.pads_rgb[0], [74, 74, 74]);
        assert_eq!(frame.step_rgb[15], [74, 0, 74]);
        assert_eq!(frame.dimmer, 1);

        frame.dimmer = 99;
        frame.clamp_in_place();
        assert_eq!(frame.dimmer, 4);
    }
}
