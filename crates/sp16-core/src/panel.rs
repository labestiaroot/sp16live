//! Pure `#![no_std]` SP-16 Front Panel SPI (`ECSPI1 CS1`, `128 B @ 3 ms`) protocol framing,
//! CRC-16/X-25 verification, `SPI_CS_WORD` `swab32` packing, tactile button/encoder/pot/pad
//! decoding, RGB + mono + DIM LED encoding, and `POWER` key debouncer.
//!
//! Hardware truth (`docs/00-inception/SP16-HARDWARE-TRUTH-612.md`,
//! `docs/reference/hardware-atlas/01-hardware-protocols/subucom-spi-protocol.md`,
//! and `docs/00-inception/THREAT-MODEL-AND-HARDWARE-SAFETY-V3.md` §1.2):
//! - `TX[0] = 0x02`, `RX[0] = 0x01`, CRC-16/X-25 LE at `[124..=125]` over `[0..124]`.
//! - `TX[1..=48]` = Steps 1..16 RGB LEDs (16..31), `TX[49..=96]` = Pads 1..16 RGB LEDs (0..15),
//!   all strictly clamped `<= 74` (`0x4A`).
//! - `TX[97..=101]` = monochrome LED bitfields (active-HIGH); `TX[105..=107]` = DIM flags.
//! - `TX[110]` dimmer strictly clamped `1..=4`; `TX[119]` (`0x77`) sync marker fixed to `0xAA`.
//! - `RX[1..=5]` tactile buttons are ACTIVE-HIGH (`1 = pressed`, `0 = released`, idle `0x00`),
//!   EXCEPT `POWER / STANDBY` (`RX[5] bit 4`, `0x10`), which is ACTIVE-LOW
//!   (`0 = pressed`, `1 = released`, idle `RX[1..=5] = [0x00, 0x00, 0x00, 0x00, 0x10]`, NEVER `RX[62]`).
//! - `RX[0x30..=0x3D]` = 7 cumulative big-endian `i16` encoder counters (compute wrapping delta).

use crate::hardware::{
    DimLevel, LampFrame, LedLevel, SPI_DIMMER_MAX, SPI_DIMMER_MIN, SPI_LED_RGB_MAX,
};
use crate::surface::{ControlId, POWER_SHEET_HOLD_MS};
use crate::touch::RawTouchSample;

pub const PANEL_FRAME_LEN: usize = 128;
pub const PANEL_FRAME_WORDS: usize = 32;
pub const PANEL_CRC_LEN: usize = 124;

pub const PANEL_TX_HEADER: u8 = 0x02;
pub const PANEL_RX_HEADER: u8 = 0x01;
pub const PANEL_LED_COUNT: usize = 96;

pub const PANEL_TX_PADS_RGB_START_IDX: usize = 49;
pub const PANEL_TX_STEPS_RGB_START_IDX: usize = 1;
pub const PANEL_TX_MONO_START_IDX: usize = 97;
pub const PANEL_TX_STRIP_LEDS_IDX: usize = 98;
pub const PANEL_TX_HARD_MUTE_IDX: usize = 102;
pub const PANEL_TX_STANDBY_ACK_IDX: usize = 103;
pub const PANEL_TX_HEARTBEAT_IDX: usize = 104;
pub const PANEL_TX_DIM_START_IDX: usize = 105;
pub const PANEL_TX_DIMMER_IDX: usize = 110;
pub const PANEL_TX_SYNC_IDX: usize = 119;
pub const PANEL_TX_SYNC_MARKER: u8 = 0xAA;

pub const PANEL_TICK_MS: u16 = 3;
pub const POWER_DEBOUNCE_FRAMES: u16 = 17; // >= 50 ms at 3 ms tick (51 ms)

/// Verified `SHIFT` modifier bit position in RX frame (`RX[2] bit 0`, active-HIGH: `1 = pressed`).
pub const PANEL_SHIFT_RX_BYTE: usize = 2;
pub const PANEL_SHIFT_BIT_MASK: u8 = 0x01;

/// Verified `POWER / STANDBY` switch bit position in RX frame (`RX[5] bit 4`, active-LOW).
pub const PANEL_POWER_RX_BYTE: usize = 5;
pub const PANEL_POWER_BIT_MASK: u8 = 0x10;

/// Hardware FSR pad ADC calibration thresholds (`subucom-spi-protocol.md` §3).
pub const PAD_HIT_THRESHOLD: u16 = 169;
pub const PAD_RELEASE_THRESHOLD: u16 = 84;
pub const PAD_VELOCITY_FLOOR: u16 = 172;
pub const PAD_VELOCITY_CEILING: u16 = 874;
pub const PAD_CONTACT_ON_THRESHOLD: u16 = 60;
pub const PAD_CONTACT_OFF_THRESHOLD: u16 = 40;
pub const PAD_PEAK_HOLD_FRAMES: u8 = 2; // 6 ms peak capture window @ 3 ms tick
pub const PAD_RETRIGGER_BLANK_FRAMES: u8 = 6; // 18 ms anti-retrigger blanking @ 3 ms tick

/// Analog potentiometer ADC calibration constants (10-bit `0..=1023`).
pub const POT_ADC_MAX: u16 = 1023;
pub const POT_DEADBAND_LSB: u16 = 4;
pub const POT_ENDZONE_LSB: u16 = 2;

/// One tactile button bit position inside `RX[1..=5]` (all tactile buttons in `PANEL_BUTTON_MAP`
/// are active-HIGH: `1 = pressed`; only `POWER` at `RX[5] bit 4` is active-LOW).
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub struct PanelButtonMapping {
    /// 1-based byte offset in the 128-byte RX frame (`1..=5`).
    pub rx_byte: u8,
    /// Bit index within `RX[rx_byte]` (`0..=7`).
    pub bit: u8,
    /// Logical control identifier.
    pub control: ControlId,
}

impl PanelButtonMapping {
    #[inline]
    pub const fn new(rx_byte: u8, bit: u8, control: ControlId) -> Self {
        Self {
            rx_byte,
            bit,
            control,
        }
    }

    /// 0-based index into `PanelRxFrame::buttons()` (`rx_byte - 1`).
    #[inline]
    pub const fn buttons_index(self) -> usize {
        (self.rx_byte as usize).saturating_sub(1)
    }

    /// Single-bit mask (`1 << bit`).
    #[inline]
    pub const fn mask(self) -> u8 {
        1u8 << self.bit
    }
}

/// Complete verified SP-16 active-HIGH tactile button map across `RX[1..=5]`.
///
/// `SHIFT` (`RX[2] bit 0`, active-HIGH) is handled as a live modifier via
/// `PanelRxFrame::is_shift_pressed()`, and `POWER` (`RX[5] bit 4`, the ONLY active-LOW key)
/// is handled strictly by `PowerKeyDebouncer`.
pub const PANEL_BUTTON_MAP: &[PanelButtonMapping] = &[
    // RX[1]: Navigation & Pad Mode keys
    PanelButtonMapping::new(1, 1, ControlId::SelectorPush),
    PanelButtonMapping::new(1, 2, ControlId::BackBtn),
    PanelButtonMapping::new(1, 3, ControlId::HomeBtn),
    PanelButtonMapping::new(1, 4, ControlId::TrackBtn),
    PanelButtonMapping::new(1, 5, ControlId::MuteBtn),
    PanelButtonMapping::new(1, 6, ControlId::SliceBtn),
    PanelButtonMapping::new(1, 7, ControlId::ScaleBtn),
    // RX[2]: Transport, Touch Strip, Scene & Pattern (bit 0 = Shift modifier)
    PanelButtonMapping::new(2, 1, ControlId::TransportRec),
    PanelButtonMapping::new(2, 2, ControlId::TransportStop),
    PanelButtonMapping::new(2, 3, ControlId::TransportPlay),
    PanelButtonMapping::new(2, 4, ControlId::StripHoldBtn),
    PanelButtonMapping::new(2, 5, ControlId::StripModeBtn),
    PanelButtonMapping::new(2, 6, ControlId::SceneBtn),
    PanelButtonMapping::new(2, 7, ControlId::PatternBtn),
    // RX[3]: Step buttons 1..=8
    PanelButtonMapping::new(3, 0, ControlId::StepBtn(0)),
    PanelButtonMapping::new(3, 1, ControlId::StepBtn(1)),
    PanelButtonMapping::new(3, 2, ControlId::StepBtn(2)),
    PanelButtonMapping::new(3, 3, ControlId::StepBtn(3)),
    PanelButtonMapping::new(3, 4, ControlId::StepBtn(4)),
    PanelButtonMapping::new(3, 5, ControlId::StepBtn(5)),
    PanelButtonMapping::new(3, 6, ControlId::StepBtn(6)),
    PanelButtonMapping::new(3, 7, ControlId::StepBtn(7)),
    // RX[4]: Step buttons 9..=16
    PanelButtonMapping::new(4, 0, ControlId::StepBtn(8)),
    PanelButtonMapping::new(4, 1, ControlId::StepBtn(9)),
    PanelButtonMapping::new(4, 2, ControlId::StepBtn(10)),
    PanelButtonMapping::new(4, 3, ControlId::StepBtn(11)),
    PanelButtonMapping::new(4, 4, ControlId::StepBtn(12)),
    PanelButtonMapping::new(4, 5, ControlId::StepBtn(13)),
    PanelButtonMapping::new(4, 6, ControlId::StepBtn(14)),
    PanelButtonMapping::new(4, 7, ControlId::StepBtn(15)),
    // RX[5]: Bar 1..=4 (bits 0..=3), AfsActive (bit 5), UsbStop (bit 6); bit 4 = active-LOW POWER
    PanelButtonMapping::new(5, 0, ControlId::BarBtn(0)),
    PanelButtonMapping::new(5, 1, ControlId::BarBtn(1)),
    PanelButtonMapping::new(5, 2, ControlId::BarBtn(2)),
    PanelButtonMapping::new(5, 3, ControlId::BarBtn(3)),
    PanelButtonMapping::new(5, 5, ControlId::AfsActiveBtn),
    PanelButtonMapping::new(5, 6, ControlId::UsbStopBtn),
];

/// Monochrome LED address & optional DIM flag byte in the 128-byte TX frame (`TX[97..=101]`,
/// `TX[105..=107]`).
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum MonoLed {
    // TX[97] (0x61), DIM in TX[105] (0x69)
    BarPos1,
    BarPos2,
    BarPos3,
    BarPos4,
    Bar1,
    Bar2,
    Bar3,
    Bar4,
    // TX[98] (0x62), no hardware DIM flag
    StripLed1,
    StripLed2,
    StripLed3,
    StripLed4,
    StripLed5,
    StripLed6,
    StripLed7,
    StripLed8,
    // TX[99] (0x63), DIM in TX[106] (0x6A)
    StripHold,
    Mute,
    Slice,
    Scale,
    Track,
    Stop,
    Rec,
    // TX[100] (0x64), DIM in TX[107] (0x6B) for Play/Pattern/Scene only
    StripModePitch,
    StripModeRepeat,
    StripModeUser1,
    StripModeUser2,
    Play,
    Pattern,
    Scene,
    // TX[101] (0x65), no hardware DIM flag
    AfsOver,
    AfsActive,
}

impl MonoLed {
    /// Returns `(tx_byte_idx, bit, optional_dim_tx_byte_idx)`.
    #[inline]
    pub const fn wire_location(self) -> (usize, u8, Option<usize>) {
        match self {
            Self::BarPos1 => (97, 0, Some(105)),
            Self::BarPos2 => (97, 1, Some(105)),
            Self::BarPos3 => (97, 2, Some(105)),
            Self::BarPos4 => (97, 3, Some(105)),
            Self::Bar1 => (97, 4, Some(105)),
            Self::Bar2 => (97, 5, Some(105)),
            Self::Bar3 => (97, 6, Some(105)),
            Self::Bar4 => (97, 7, Some(105)),
            Self::StripLed1 => (98, 0, None),
            Self::StripLed2 => (98, 1, None),
            Self::StripLed3 => (98, 2, None),
            Self::StripLed4 => (98, 3, None),
            Self::StripLed5 => (98, 4, None),
            Self::StripLed6 => (98, 5, None),
            Self::StripLed7 => (98, 6, None),
            Self::StripLed8 => (98, 7, None),
            Self::StripHold => (99, 0, Some(106)),
            Self::Mute => (99, 1, Some(106)),
            Self::Slice => (99, 2, Some(106)),
            Self::Scale => (99, 3, Some(106)),
            Self::Track => (99, 4, Some(106)),
            Self::Stop => (99, 5, Some(106)),
            Self::Rec => (99, 6, Some(106)),
            Self::StripModePitch => (100, 0, None),
            Self::StripModeRepeat => (100, 1, None),
            Self::StripModeUser1 => (100, 2, None),
            Self::StripModeUser2 => (100, 3, None),
            Self::Play => (100, 4, Some(107)),
            Self::Pattern => (100, 5, Some(107)),
            Self::Scene => (100, 6, Some(107)),
            Self::AfsOver => (101, 1, None),
            Self::AfsActive => (101, 3, None),
        }
    }

    /// Returns the `MonoLed` for touch-strip LED index `0..=7`.
    #[inline]
    pub const fn strip_led(index: u8) -> Option<Self> {
        match index {
            0 => Some(Self::StripLed1),
            1 => Some(Self::StripLed2),
            2 => Some(Self::StripLed3),
            3 => Some(Self::StripLed4),
            4 => Some(Self::StripLed5),
            5 => Some(Self::StripLed6),
            6 => Some(Self::StripLed7),
            7 => Some(Self::StripLed8),
            _ => None,
        }
    }
}

/// CRC-16/X-25 (`poly = 0x8408` reflected, `init = 0xFFFF`, final XOR `0xFFFF`).
/// Standard check vector: `crc16_x25(b"123456789") == 0x906E`.
pub const fn crc16_x25(data: &[u8]) -> u16 {
    crc16_x25_prefix(data, data.len())
}

const fn crc16_x25_prefix(data: &[u8], len: usize) -> u16 {
    let mut crc: u16 = 0xFFFF;
    let mut i = 0;
    while i < len {
        crc ^= data[i] as u16;
        let mut bit = 0;
        while bit < 8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0x8408;
            } else {
                crc >>= 1;
            }
            bit += 1;
        }
        i += 1;
    }
    !crc
}

const _: () = {
    assert!(
        crc16_x25(b"123456789") == 0x906E,
        "CRC-16/X-25 check vector mismatch"
    );
};

/// Unpacks `32` big-endian-ordered 32-bit SPI words (from Linux 6.12 `SPI_CS_WORD` RX)
/// back into plain protocol byte order `[u8; 128]`.
pub const fn unswab32_rx(words: &[u32; PANEL_FRAME_WORDS]) -> [u8; PANEL_FRAME_LEN] {
    let mut out = [0u8; PANEL_FRAME_LEN];
    let mut i = 0;
    while i < PANEL_FRAME_WORDS {
        let bytes = words[i].to_be_bytes();
        let base = i * 4;
        out[base] = bytes[0];
        out[base + 1] = bytes[1];
        out[base + 2] = bytes[2];
        out[base + 3] = bytes[3];
        i += 1;
    }
    out
}

/// Outbound `128`-byte panel SPI frame (`Host -> M2 -> M1`) with private buffer enforcing
/// hardware safety invariants (`TX[0]=0x02`, `TX[1..=96] <= 74`, `TX[110] in 1..=4`,
/// `TX[119]=0xAA`, and CRC-16/X-25 LE at `[124..=125]`).
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct PanelTxFrame {
    buf: [u8; PANEL_FRAME_LEN],
}

impl PanelTxFrame {
    /// Fail-safe all-dark HardMute frame (`TX[102]=1`, `TX[103]=0`, `TX[110]=1`, `TX[119]=0xAA`).
    #[inline]
    pub const fn new_hard_mute() -> Self {
        let mut buf = [0u8; PANEL_FRAME_LEN];
        buf[0] = PANEL_TX_HEADER;
        buf[PANEL_TX_HARD_MUTE_IDX] = 1;
        buf[PANEL_TX_STANDBY_ACK_IDX] = 0;
        buf[PANEL_TX_HEARTBEAT_IDX] = 0;
        buf[PANEL_TX_DIMMER_IDX] = SPI_DIMMER_MIN;
        buf[PANEL_TX_SYNC_IDX] = PANEL_TX_SYNC_MARKER;
        Self { buf }
    }

    /// Builds a hardware-safe TX frame from a logical `LampFrame`.
    ///
    /// Verified SP-16 M1 IC8005 wire LED layout:
    /// - `TX[1..=48]`: `step_rgb` (Panel/Steps 1..16, RGB channels `16..=31`), clamped `0..=74`.
    /// - `TX[49..=96]`: `pads_rgb` (Pads 1..16, RGB channels `0..=15`), clamped `0..=74`.
    /// - `TX[97..=101]`: monochrome LEDs (`mono_leds`, with legacy `button_leds` OR'd into `[97..=98]`).
    /// - `TX[102]`: `hard_mute`, `TX[103]`: `standby_req`, `TX[105..=107]`: `dim_flags`,
    ///   `TX[110]`: clamped dimmer `1..=4`.
    pub fn from_lamp_frame(frame: &LampFrame) -> Self {
        let mut tx = Self::new_hard_mute();

        for (i, &rgb) in frame.pads_rgb.iter().enumerate() {
            tx.set_pad_rgb(i, rgb);
        }

        for (i, &rgb) in frame.step_rgb.iter().enumerate() {
            tx.set_step_rgb(i, rgb);
        }

        let btn = frame.button_leds.to_le_bytes();
        let mut mono = frame.mono_leds;
        mono[0] |= btn[0];
        mono[1] |= btn[1];
        tx.set_mono_leds(mono);
        tx.set_dim_flags(frame.dim_flags);

        tx.set_dimmer(DimLevel::clamped(frame.dimmer));
        tx.set_hard_mute(frame.hard_mute);
        tx.set_standby_ack(frame.standby_req);
        tx
    }

    /// Sets one RGB channel byte (`idx` in `0..96`, mapping to `TX[1 + idx]`) using a
    /// type-safe `LedLevel` (`0..=74`). Returns `false` if `idx >= 96`.
    #[inline]
    pub fn set_led(&mut self, idx: usize, level: LedLevel) -> bool {
        if idx < PANEL_LED_COUNT {
            self.buf[1 + idx] = level.get();
            true
        } else {
            false
        }
    }

    /// Sets RGB color for physical Pad `0..16` (`TX[49 + pad*3 ..= 51 + pad*3]`), clamped `<= 74`.
    #[inline]
    pub fn set_pad_rgb(&mut self, pad: usize, rgb: [u8; 3]) -> bool {
        if pad >= 16 {
            return false;
        }
        let base = 48 + pad * 3;
        self.set_led(base, LedLevel::clamped(rgb[0]));
        self.set_led(base + 1, LedLevel::clamped(rgb[1]));
        self.set_led(base + 2, LedLevel::clamped(rgb[2]));
        true
    }

    /// Sets RGB color for physical Step key `0..16` (`TX[1 + step*3 ..= 3 + step*3]`), clamped `<= 74`.
    #[inline]
    pub fn set_step_rgb(&mut self, step: usize, rgb: [u8; 3]) -> bool {
        if step >= 16 {
            return false;
        }
        let base = step * 3;
        self.set_led(base, LedLevel::clamped(rgb[0]));
        self.set_led(base + 1, LedLevel::clamped(rgb[1]));
        self.set_led(base + 2, LedLevel::clamped(rgb[2]));
        true
    }

    /// Sets monochrome LED bitfield bytes `TX[97..=101]`.
    #[inline]
    pub fn set_mono_leds(&mut self, mono: [u8; 5]) {
        self.buf[PANEL_TX_MONO_START_IDX..=PANEL_TX_MONO_START_IDX + 4].copy_from_slice(&mono);
    }

    /// Reads monochrome LED bitfield bytes `TX[97..=101]`.
    #[inline]
    pub const fn mono_leds(&self) -> [u8; 5] {
        [
            self.buf[97],
            self.buf[98],
            self.buf[99],
            self.buf[100],
            self.buf[101],
        ]
    }

    /// Sets a single monochrome LED (`TX[97..=101]`) and optional hardware DIM flag (`TX[105..=107]`).
    #[inline]
    pub fn set_mono_led(&mut self, led: MonoLed, on: bool, dim: bool) {
        let (byte_idx, bit, dim_byte) = led.wire_location();
        let mask = 1u8 << bit;
        if on {
            self.buf[byte_idx] |= mask;
        } else {
            self.buf[byte_idx] &= !mask;
        }
        if let Some(dim_idx) = dim_byte {
            if on && dim {
                self.buf[dim_idx] |= mask;
            } else {
                self.buf[dim_idx] &= !mask;
            }
        }
    }

    /// Sets the 8 capacitive touch-strip LEDs (`TX[98]`).
    #[inline]
    pub fn set_strip_leds(&mut self, mask: u8) {
        self.buf[PANEL_TX_STRIP_LEDS_IDX] = mask;
    }

    /// Sets monochrome DIM control flag bytes `TX[105..=107]` (`0x69..=0x6B`).
    #[inline]
    pub fn set_dim_flags(&mut self, dim: [u8; 3]) {
        self.buf[PANEL_TX_DIM_START_IDX..=PANEL_TX_DIM_START_IDX + 2].copy_from_slice(&dim);
    }

    /// Reads monochrome DIM control flag bytes `TX[105..=107]`.
    #[inline]
    pub const fn dim_flags(&self) -> [u8; 3] {
        [self.buf[105], self.buf[106], self.buf[107]]
    }

    /// Sets global LED dimmer (`TX[110]`) using a type-safe `DimLevel` (`1..=4`).
    #[inline]
    pub fn set_dimmer(&mut self, level: DimLevel) {
        self.buf[PANEL_TX_DIMMER_IDX] = level.get();
    }

    /// Sets `HardMute` (`TX[102] bit 0`: `true` = muted fail-safe, `false` = unmuted).
    #[inline]
    pub fn set_hard_mute(&mut self, muted: bool) {
        self.buf[PANEL_TX_HARD_MUTE_IDX] = u8::from(muted);
    }

    /// Sets `Standby ACK` (`TX[103] bit 0`: ONLY asserted in the final `poweroff` path).
    #[inline]
    pub fn set_standby_ack(&mut self, ack: bool) {
        self.buf[PANEL_TX_STANDBY_ACK_IDX] = u8::from(ack);
    }

    /// Seals the 128-byte frame in plain protocol byte order, re-enforcing every hardware
    /// bound (`TX[0]=0x02`, `TX[1..=96] <= 74`, `TX[110] in 1..=4`, `TX[119]=0xAA`) and
    /// writing CRC-16/X-25 little-endian at `[124..=125]`.
    pub const fn seal(&self) -> [u8; PANEL_FRAME_LEN] {
        let mut out = self.buf;
        out[0] = PANEL_TX_HEADER;

        let mut i = 1;
        while i <= PANEL_LED_COUNT {
            if out[i] > SPI_LED_RGB_MAX {
                out[i] = SPI_LED_RGB_MAX;
            }
            i += 1;
        }

        out[PANEL_TX_HARD_MUTE_IDX] &= 1;
        out[PANEL_TX_STANDBY_ACK_IDX] &= 1;
        out[PANEL_TX_HEARTBEAT_IDX] &= 1;

        if out[PANEL_TX_DIMMER_IDX] < SPI_DIMMER_MIN {
            out[PANEL_TX_DIMMER_IDX] = SPI_DIMMER_MIN;
        } else if out[PANEL_TX_DIMMER_IDX] > SPI_DIMMER_MAX {
            out[PANEL_TX_DIMMER_IDX] = SPI_DIMMER_MAX;
        }

        out[PANEL_TX_SYNC_IDX] = PANEL_TX_SYNC_MARKER;

        let crc = crc16_x25_prefix(&out, PANEL_CRC_LEN);
        out[124] = (crc & 0xFF) as u8;
        out[125] = (crc >> 8) as u8;
        out[126] = 0;
        out[127] = 0;
        out
    }

    /// Seals the frame and packs it into `32` `u32` words for Linux 6.12 `spidev`
    /// `BPW=32` + `SPI_CS_WORD` (MSB-first wire order, equivalent to `swab32` on LE hosts).
    pub const fn seal_swab32(&self) -> [u32; PANEL_FRAME_WORDS] {
        let bytes = self.seal();
        let mut words = [0u32; PANEL_FRAME_WORDS];
        let mut i = 0;
        while i < PANEL_FRAME_WORDS {
            let base = i * 4;
            words[i] = u32::from_be_bytes([
                bytes[base],
                bytes[base + 1],
                bytes[base + 2],
                bytes[base + 3],
            ]);
            i += 1;
        }
        words
    }
}

impl Default for PanelTxFrame {
    #[inline]
    fn default() -> Self {
        Self::new_hard_mute()
    }
}

/// Pre-sealed `.rodata` fail-safe HardMute frame for async-signal-safe `CrashGuard`.
pub const TX_HARD_MUTE_FRAME: [u8; PANEL_FRAME_LEN] = PanelTxFrame::new_hard_mute().seal();

/// Pre-swab32'd `.rodata` fail-safe HardMute frame for Linux 6.12 `SPI_CS_WORD` `CrashGuard`.
pub const TX_HARD_MUTE_FRAME_SWAB32: [u32; PANEL_FRAME_WORDS] =
    PanelTxFrame::new_hard_mute().seal_swab32();

/// Validation failure returned by `PanelRxFrame::parse`.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum PanelRxError {
    InvalidHeader { found: u8 },
    CrcMismatch { expected: u16, actual: u16 },
}

/// Verified inbound `128`-byte panel SPI frame (`M2 uCOM -> Host`).
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct PanelRxFrame {
    buf: [u8; PANEL_FRAME_LEN],
}

impl PanelRxFrame {
    /// Parses and authenticates a 128-byte RX frame, verifying `RX[0] == 0x01` and
    /// CRC-16/X-25 LE at `[124..=125]`.
    pub fn parse(raw: &[u8; PANEL_FRAME_LEN]) -> Result<Self, PanelRxError> {
        if raw[0] != PANEL_RX_HEADER {
            return Err(PanelRxError::InvalidHeader { found: raw[0] });
        }
        let expected = crc16_x25(&raw[..PANEL_CRC_LEN]);
        let actual = u16::from_le_bytes([raw[124], raw[125]]);
        if expected != actual {
            return Err(PanelRxError::CrcMismatch { expected, actual });
        }
        Ok(Self { buf: *raw })
    }

    /// Unpacks `32` `SPI_CS_WORD` `u32` words and parses the resulting RX frame.
    pub fn parse_swab32(words: &[u32; PANEL_FRAME_WORDS]) -> Result<Self, PanelRxError> {
        let raw = unswab32_rx(words);
        Self::parse(&raw)
    }

    /// Physical `POWER / STANDBY` switch state strictly from `RX[5] bit 4 == 0` (active-LOW).
    /// NEVER reads `RX[62]` (`HardMute` echo).
    #[inline]
    pub const fn power_pressed(&self) -> bool {
        (self.buf[PANEL_POWER_RX_BYTE] & PANEL_POWER_BIT_MASK) == 0
    }

    /// Physical `SHIFT` modifier key state from `RX[2] bit 0` (active-HIGH: `1 = pressed`).
    #[inline]
    pub const fn is_shift_pressed(&self) -> bool {
        (self.buf[PANEL_SHIFT_RX_BYTE] & PANEL_SHIFT_BIT_MASK) != 0
    }

    /// Raw tactile button bitfield bytes `RX[1..=5]`.
    ///
    /// All tactile buttons in `RX[1..=5]` are ACTIVE-HIGH (`1 = pressed`, `0 = released`,
    /// idle `0x00`), EXCEPT `POWER / STANDBY` (`RX[5] bit 4`, `0x10`) which is ACTIVE-LOW
    /// (`0 = pressed`, `1 = released`, so idle `RX[1..=5] = [0x00, 0x00, 0x00, 0x00, 0x10]`).
    #[inline]
    pub const fn buttons(&self) -> [u8; 5] {
        [
            self.buf[1],
            self.buf[2],
            self.buf[3],
            self.buf[4],
            self.buf[5],
        ]
    }

    /// Returns whether the tactile button at `(rx_byte, bit)` (`rx_byte` in `1..=5`, `bit`
    /// in `0..=7`) is pressed.
    ///
    /// Only `POWER / STANDBY` (`rx_byte == 5 && bit == 4`) is active-LOW (`== 0`); all other
    /// tactile buttons in `RX[1..=5]` are active-HIGH (`!= 0`).
    #[inline]
    pub const fn is_button_pressed(&self, rx_byte: usize, bit: u8) -> bool {
        if rx_byte < 1 || rx_byte > 5 || bit > 7 {
            return false;
        }
        if rx_byte == PANEL_POWER_RX_BYTE && bit == 4 {
            return self.power_pressed();
        }
        let mask = 1u8 << bit;
        (self.buf[rx_byte] & mask) != 0
    }

    /// Returns whether a mapped physical `ControlId` button is currently pressed.
    pub const fn is_control_pressed(&self, control: ControlId) -> bool {
        match control {
            ControlId::PowerKey => self.power_pressed(),
            ControlId::SelectorPush => self.is_button_pressed(1, 1),
            ControlId::BackBtn => self.is_button_pressed(1, 2),
            ControlId::HomeBtn => self.is_button_pressed(1, 3),
            ControlId::TrackBtn => self.is_button_pressed(1, 4),
            ControlId::MuteBtn => self.is_button_pressed(1, 5),
            ControlId::SliceBtn => self.is_button_pressed(1, 6),
            ControlId::ScaleBtn => self.is_button_pressed(1, 7),
            ControlId::TransportRec => self.is_button_pressed(2, 1),
            ControlId::TransportStop => self.is_button_pressed(2, 2),
            ControlId::TransportPlay => self.is_button_pressed(2, 3),
            ControlId::StripHoldBtn => self.is_button_pressed(2, 4),
            ControlId::StripModeBtn => self.is_button_pressed(2, 5),
            ControlId::SceneBtn => self.is_button_pressed(2, 6),
            ControlId::PatternBtn => self.is_button_pressed(2, 7),
            ControlId::StepBtn(s) if s < 8 => self.is_button_pressed(3, s),
            ControlId::StepBtn(s) if s < 16 => self.is_button_pressed(4, s - 8),
            ControlId::BarBtn(b) if b < 4 => self.is_button_pressed(5, b),
            ControlId::AfsActiveBtn => self.is_button_pressed(5, 5),
            ControlId::UsbStopBtn => self.is_button_pressed(5, 6),
            _ => false,
        }
    }

    /// Active-pressed 16-bit mask of Step buttons 1..=16 (`RX[3]` = bits `0..=7`, `RX[4]` = bits `8..=15`, active-HIGH).
    #[inline]
    pub const fn step_buttons_mask(&self) -> u16 {
        u16::from_le_bytes([self.buf[3], self.buf[4]])
    }

    /// Active-pressed 4-bit mask of Bar buttons 1..=4 (`RX[5]` bits `0..=3`, active-HIGH).
    #[inline]
    pub const fn bar_buttons_mask(&self) -> u8 {
        self.buf[5] & 0x0F
    }

    /// Raw `DSX1128` 10-bit resistive touch coordinates from big-endian `RX[0x2C..=0x2F]`.
    #[inline]
    pub const fn raw_touch(&self) -> RawTouchSample {
        let x = u16::from_be_bytes([self.buf[0x2C], self.buf[0x2D]]);
        let y = u16::from_be_bytes([self.buf[0x2E], self.buf[0x2F]]);
        RawTouchSample::from_raw_unclamped(x, y)
    }

    /// `16` FSR pad peak pressures (`M2 AD0..AD7`) from big-endian `RX[0x06..=0x25]`.
    pub fn pad_pressures(&self) -> [u16; 16] {
        let mut out = [0u16; 16];
        for (i, slot) in out.iter_mut().enumerate() {
            let off = 0x06 + i * 2;
            *slot = u16::from_be_bytes([self.buf[off], self.buf[off + 1]]);
        }
        out
    }

    /// `16` FSR pad fast contact words from big-endian `RX[0x3F..=0x5E]`.
    pub fn pad_contacts(&self) -> [u16; 16] {
        let mut out = [0u16; 16];
        for (i, slot) in out.iter_mut().enumerate() {
            let off = 0x3F + i * 2;
            *slot = u16::from_be_bytes([self.buf[off], self.buf[off + 1]]);
        }
        out
    }

    /// `3` raw analog potentiometers (`DSF_DRIVE`, `MAIN_VOLUME`, `DSF_HP_CUTOFF`) from
    /// big-endian `RX[0x26..=0x2B]`. Use `PotDecoder` for polarity correction and deadband filtering.
    pub fn pots(&self) -> [u16; 3] {
        [
            u16::from_be_bytes([self.buf[0x26], self.buf[0x27]]),
            u16::from_be_bytes([self.buf[0x28], self.buf[0x29]]),
            u16::from_be_bytes([self.buf[0x2A], self.buf[0x2B]]),
        ]
    }

    /// `7` cumulative rotary encoder counters (`0..6` = K1..K6 parameter encoders, `6` = Browse
    /// selector) from big-endian `RX[0x30..=0x3D]`. Feed into `EncoderDeltaTracker` to obtain
    /// per-tick wrapping deltas.
    pub fn encoders(&self) -> [i16; 7] {
        let mut out = [0i16; 7];
        for (i, slot) in out.iter_mut().enumerate() {
            let off = 0x30 + i * 2;
            *slot = i16::from_be_bytes([self.buf[off], self.buf[off + 1]]);
        }
        out
    }

    /// `UIHardMuteStatus` echo from `RX[62] & 1` (mirrors `M1 P7_5` / `TX[102] & 1`).
    #[inline]
    pub const fn hard_mute_echo(&self) -> bool {
        (self.buf[62] & 1) != 0
    }

    /// Read-only view of the CRC-verified 128-byte RX buffer.
    #[inline]
    pub const fn raw_bytes(&self) -> &[u8; PANEL_FRAME_LEN] {
        &self.buf
    }
}

/// Edge event emitted by `ButtonEdgeTracker` for active-HIGH tactile buttons.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub struct ButtonEdge {
    pub control: ControlId,
    pub pressed: bool,
}

/// `#![no_std]` rising/falling edge detector for all active-HIGH buttons in `PANEL_BUTTON_MAP`
/// plus live `SHIFT` modifier tracking.
///
/// Captures baseline button state on the first frame so keys held during boot never generate
/// phantom edges. `POWER` (`RX[5] bit 4`, active-LOW) is intentionally excluded and handled
/// solely by `PowerKeyDebouncer`.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct ButtonEdgeTracker {
    prev_buttons: [u8; 5],
    initialized: bool,
}

impl Default for ButtonEdgeTracker {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

impl ButtonEdgeTracker {
    #[inline]
    pub const fn new() -> Self {
        Self {
            prev_buttons: [0x00, 0x00, 0x00, 0x00, PANEL_POWER_BIT_MASK],
            initialized: false,
        }
    }

    #[inline]
    pub fn reset(&mut self) {
        self.prev_buttons = [0x00, 0x00, 0x00, 0x00, PANEL_POWER_BIT_MASK];
        self.initialized = false;
    }

    #[inline]
    pub const fn is_initialized(&self) -> bool {
        self.initialized
    }

    /// Processes a CRC-verified RX frame, writing active-HIGH button transitions into `out` and
    /// returning `(edge_count, shift_changed_to)`.
    pub fn update(
        &mut self,
        rx: &PanelRxFrame,
        out: &mut [Option<ButtonEdge>; 36],
    ) -> (usize, Option<bool>) {
        let cur = rx.buttons();
        if !self.initialized {
            self.prev_buttons = cur;
            self.initialized = true;
            for slot in out.iter_mut() {
                *slot = None;
            }
            return (0, Some(rx.is_shift_pressed()));
        }

        let prev_shift = (self.prev_buttons[PANEL_SHIFT_RX_BYTE - 1] & PANEL_SHIFT_BIT_MASK) != 0;
        let cur_shift = (cur[PANEL_SHIFT_RX_BYTE - 1] & PANEL_SHIFT_BIT_MASK) != 0;
        let shift_change = if cur_shift != prev_shift {
            Some(cur_shift)
        } else {
            None
        };

        let mut count = 0usize;
        for &mapping in PANEL_BUTTON_MAP {
            let idx = mapping.buttons_index();
            let mask = mapping.mask();
            let was_down = (self.prev_buttons[idx] & mask) != 0;
            let is_down = (cur[idx] & mask) != 0;
            if was_down != is_down && count < out.len() {
                out[count] = Some(ButtonEdge {
                    control: mapping.control,
                    pressed: is_down,
                });
                count += 1;
            }
        }
        for slot in out.iter_mut().skip(count) {
            *slot = None;
        }

        self.prev_buttons = cur;
        (count, shift_change)
    }
}

/// `#![no_std]` cumulative rotary encoder delta tracker for all 7 SP-16 encoders
/// (`0..6` = K1..K6 parameter encoders, `6` = Browse selector).
///
/// M2 uCOM transmits cumulative 16-bit counters in `RX[0x30..=0x3D]`. Computing `wrapping_sub`
/// against the previous frame ensures smooth signed deltas across `i16` overflow boundaries
/// and prevents infinite spinning when an encoder stops at a non-zero counter value.
#[derive(Copy, Clone, Eq, PartialEq, Debug, Default)]
pub struct EncoderDeltaTracker {
    prev: [i16; 7],
    initialized: bool,
}

impl EncoderDeltaTracker {
    #[inline]
    pub const fn new() -> Self {
        Self {
            prev: [0; 7],
            initialized: false,
        }
    }

    #[inline]
    pub fn reset(&mut self) {
        self.prev = [0; 7];
        self.initialized = false;
    }

    #[inline]
    pub const fn is_initialized(&self) -> bool {
        self.initialized
    }

    #[inline]
    pub const fn last_counters(&self) -> [i16; 7] {
        self.prev
    }

    /// Feeds raw cumulative 16-bit counters and returns per-tick signed wrapping deltas.
    /// The first call initializes the baseline and returns `[0; 7]`.
    pub fn update(&mut self, counters: [i16; 7]) -> [i16; 7] {
        if !self.initialized {
            self.prev = counters;
            self.initialized = true;
            return [0; 7];
        }
        let mut deltas = [0i16; 7];
        let mut i = 0;
        while i < 7 {
            deltas[i] = counters[i].wrapping_sub(self.prev[i]);
            self.prev[i] = counters[i];
            i += 1;
        }
        deltas
    }

    /// Convenience helper extracting cumulative counters directly from a `PanelRxFrame`.
    #[inline]
    pub fn update_from_rx(&mut self, rx: &PanelRxFrame) -> [i16; 7] {
        self.update(rx.encoders())
    }
}

/// Identifier for the 3 analog potentiometers on the SP-16 front panel (`RX[0x26..=0x2B]`).
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
#[repr(u8)]
pub enum PotId {
    /// `RX[0x26..=0x27]` (`AD7`, inverted `1023 - raw`).
    DsfDrive = 0,
    /// `RX[0x28..=0x29]` (`AD3`, direct `raw`).
    MainVolume = 1,
    /// `RX[0x2A..=0x2B]` (`AD5`, inverted `1023 - raw`).
    DsfHpCutoff = 2,
}

impl PotId {
    #[inline]
    pub const fn index(self) -> usize {
        self as usize
    }

    #[inline]
    pub const fn is_inverted(self) -> bool {
        matches!(self, Self::DsfDrive | Self::DsfHpCutoff)
    }

    #[inline]
    pub const fn from_index(idx: usize) -> Option<Self> {
        match idx {
            0 => Some(Self::DsfDrive),
            1 => Some(Self::MainVolume),
            2 => Some(Self::DsfHpCutoff),
            _ => None,
        }
    }
}

/// Decoded analog potentiometer value emitted by `PotDecoder`.
#[derive(Copy, Clone, PartialEq, Debug)]
pub struct PotReading {
    pub pot: PotId,
    /// Polarity-corrected, end-zone-snapped 10-bit value (`0..=1023`).
    pub value_10bit: u16,
    /// Normalized `0.0..=1.0` clockwise position.
    pub normalized: f32,
}

/// `#![no_std]` polarity-correcting, jitter-deadband, end-zone-snapping decoder for all 3
/// SP-16 analog potentiometers (`DSF_DRIVE`, `MAIN_VOLUME`, `DSF_HP_CUTOFF`).
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct PotDecoder {
    last_reported: [Option<u16>; 3],
    deadband_lsb: u16,
    endzone_lsb: u16,
}

impl PotDecoder {
    #[inline]
    pub const fn new() -> Self {
        Self {
            last_reported: [None; 3],
            deadband_lsb: POT_DEADBAND_LSB,
            endzone_lsb: POT_ENDZONE_LSB,
        }
    }

    #[inline]
    pub const fn with_thresholds(deadband_lsb: u16, endzone_lsb: u16) -> Self {
        let eff_deadband = if deadband_lsb < 1 { 1 } else { deadband_lsb };
        Self {
            last_reported: [None; 3],
            deadband_lsb: eff_deadband,
            endzone_lsb,
        }
    }

    #[inline]
    pub fn reset(&mut self) {
        self.last_reported = [None; 3];
    }

    /// Corrects ADC polarity (`1023 - raw` for `DsfDrive` and `DsfHpCutoff`, direct for
    /// `MainVolume`) and snaps within `endzone_lsb` of `0` or `1023`.
    #[inline]
    pub const fn condition_raw(&self, pot: PotId, raw: u16) -> u16 {
        let clamped = if raw > POT_ADC_MAX { POT_ADC_MAX } else { raw };
        let oriented = if pot.is_inverted() {
            POT_ADC_MAX - clamped
        } else {
            clamped
        };
        if oriented <= self.endzone_lsb {
            0
        } else if oriented >= POT_ADC_MAX.saturating_sub(self.endzone_lsb) {
            POT_ADC_MAX
        } else {
            oriented
        }
    }

    /// Converts a conditioned 10-bit value (`0..=1023`) into normalized `0.0..=1.0`.
    #[inline]
    pub fn normalized(value_10bit: u16) -> f32 {
        f32::from(value_10bit.min(POT_ADC_MAX)) / f32::from(POT_ADC_MAX)
    }

    /// Maps a conditioned `DSF_DRIVE` 10-bit reading (`0..=1023`) to Prophet-6 pre-gain `1.0..=4.0`.
    #[inline]
    pub fn dsf_drive_gain(value_10bit: u16) -> f32 {
        1.0 + 3.0 * Self::normalized(value_10bit)
    }

    /// Returns the last reported 10-bit value for a potentiometer, if initialized.
    #[inline]
    pub const fn last_value(&self, pot: PotId) -> Option<u16> {
        self.last_reported[pot.index()]
    }

    /// Updates one potentiometer and returns `Some(PotReading)` on initial sample or when
    /// movement exceeds `deadband_lsb` (or reaches an exact endpoint `0`/`1023`).
    pub fn update_pot(&mut self, pot: PotId, raw: u16) -> Option<PotReading> {
        let val = self.condition_raw(pot, raw);
        let idx = pot.index();
        let emit = match self.last_reported[idx] {
            None => true,
            Some(prev) => {
                if val == prev {
                    false
                } else if val == 0 || val == POT_ADC_MAX {
                    true
                } else {
                    val.abs_diff(prev) >= self.deadband_lsb
                }
            }
        };
        if emit {
            self.last_reported[idx] = Some(val);
            Some(PotReading {
                pot,
                value_10bit: val,
                normalized: Self::normalized(val),
            })
        } else {
            None
        }
    }

    /// Updates all 3 potentiometers from raw ADC words `[DSF_DRIVE, MAIN_VOLUME, DSF_HP_CUTOFF]`.
    pub fn update_all(&mut self, raw_pots: [u16; 3]) -> [Option<PotReading>; 3] {
        [
            self.update_pot(PotId::DsfDrive, raw_pots[0]),
            self.update_pot(PotId::MainVolume, raw_pots[1]),
            self.update_pot(PotId::DsfHpCutoff, raw_pots[2]),
        ]
    }

    /// Convenience helper decoding all 3 potentiometers directly from a `PanelRxFrame`.
    #[inline]
    pub fn update_from_rx(&mut self, rx: &PanelRxFrame) -> [Option<PotReading>; 3] {
        self.update_all(rx.pots())
    }
}

impl Default for PotDecoder {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

/// Output event emitted by `PadVelocityTracker` for one of the 16 FSR pads.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum PadEvent {
    /// Confirmed strike after peak-hold capture (`velocity` in `1..=127`).
    NoteOn { pad: u8, velocity: u8 },
    /// Polyphonic aftertouch pressure change while pad is held (`pressure` in `0..=127`).
    Aftertouch { pad: u8, pressure: u8 },
    /// Pad released below hysteresis threshold (`pressure <= 84` and `contact < 40`).
    NoteOff { pad: u8 },
}

#[derive(Copy, Clone, Eq, PartialEq, Debug, Default)]
enum PadState {
    #[default]
    Idle,
    /// Capturing peak velocity over `PAD_PEAK_HOLD_FRAMES` ticks after strike onset.
    PeakHold { frames_left: u8, peak_pressure: u16 },
    /// Pad held after `NoteOn`; tracking aftertouch and waiting for release hysteresis.
    Held {
        blank_frames: u8,
        last_aftertouch: u8,
    },
    /// Post-release anti-retrigger blanking period.
    ReleaseBlank { frames_left: u8 },
}

/// `#![no_std]` 16-pad FSR velocity tracker featuring peak-hold strike capture,
/// anti-retrigger blanking, polyphonic aftertouch pressure tracking, and clean Note-Off release.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct PadVelocityTracker {
    states: [PadState; 16],
    peak_hold_frames: u8,
    retrigger_blank_frames: u8,
    aftertouch_hysteresis: u8,
}

impl PadVelocityTracker {
    #[inline]
    pub const fn new() -> Self {
        Self {
            states: [PadState::Idle; 16],
            peak_hold_frames: PAD_PEAK_HOLD_FRAMES,
            retrigger_blank_frames: PAD_RETRIGGER_BLANK_FRAMES,
            aftertouch_hysteresis: 2,
        }
    }

    #[inline]
    pub fn reset(&mut self) {
        self.states = [PadState::Idle; 16];
    }

    /// Maps raw 10-bit FSR peak pressure (`PAD_VELOCITY_FLOOR..=PAD_VELOCITY_CEILING`)
    /// into MIDI velocity (`1..=127`), strictly monotonic and zero-float.
    #[inline]
    pub const fn pressure_to_velocity(peak_pressure: u16) -> u8 {
        if peak_pressure <= PAD_VELOCITY_FLOOR {
            return 16;
        }
        if peak_pressure >= PAD_VELOCITY_CEILING {
            return 127;
        }
        let span = (PAD_VELOCITY_CEILING - PAD_VELOCITY_FLOOR) as u32;
        let offset = (peak_pressure - PAD_VELOCITY_FLOOR) as u32;
        let scaled = 16u32 + (offset * 111u32 + (span / 2)) / span;
        if scaled > 127 {
            127
        } else {
            scaled as u8
        }
    }

    /// Maps live held FSR pressure (`PAD_RELEASE_THRESHOLD..=PAD_VELOCITY_CEILING`)
    /// into 7-bit aftertouch (`0..=127`).
    #[inline]
    pub const fn pressure_to_aftertouch(pressure: u16) -> u8 {
        if pressure <= PAD_RELEASE_THRESHOLD {
            return 0;
        }
        if pressure >= PAD_VELOCITY_CEILING {
            return 127;
        }
        let span = (PAD_VELOCITY_CEILING - PAD_RELEASE_THRESHOLD) as u32;
        let offset = (pressure - PAD_RELEASE_THRESHOLD) as u32;
        let scaled = (offset * 127u32 + (span / 2)) / span;
        if scaled > 127 {
            127
        } else {
            scaled as u8
        }
    }

    /// Returns `true` if `pad` (`0..16`) is currently in the held/active state.
    #[inline]
    pub const fn is_held(&self, pad: usize) -> bool {
        if pad >= 16 {
            return false;
        }
        matches!(self.states[pad], PadState::Held { .. })
    }

    /// Advances one pad (`0..16`) by one 3 ms tick with its ADC `pressure` and `contact` words.
    pub fn update_pad(&mut self, pad: usize, pressure: u16, contact: u16) -> Option<PadEvent> {
        if pad >= 16 {
            return None;
        }
        let pad_u8 = pad as u8;
        let hit = pressure >= PAD_HIT_THRESHOLD && contact >= PAD_CONTACT_ON_THRESHOLD;
        let released = pressure <= PAD_RELEASE_THRESHOLD && contact < PAD_CONTACT_OFF_THRESHOLD;

        match self.states[pad] {
            PadState::Idle => {
                if hit {
                    if self.peak_hold_frames <= 1 {
                        let vel = Self::pressure_to_velocity(pressure);
                        let at = Self::pressure_to_aftertouch(pressure);
                        self.states[pad] = PadState::Held {
                            blank_frames: self.retrigger_blank_frames,
                            last_aftertouch: at,
                        };
                        return Some(PadEvent::NoteOn {
                            pad: pad_u8,
                            velocity: vel,
                        });
                    }
                    self.states[pad] = PadState::PeakHold {
                        frames_left: self.peak_hold_frames - 1,
                        peak_pressure: pressure,
                    };
                }
                None
            }
            PadState::PeakHold {
                frames_left,
                peak_pressure,
            } => {
                let best = if pressure > peak_pressure {
                    pressure
                } else {
                    peak_pressure
                };
                if frames_left <= 1 {
                    if !hit {
                        self.states[pad] = if self.retrigger_blank_frames > 0 {
                            PadState::ReleaseBlank {
                                frames_left: self.retrigger_blank_frames,
                            }
                        } else {
                            PadState::Idle
                        };
                        return None;
                    }
                    let vel = Self::pressure_to_velocity(best);
                    let at = Self::pressure_to_aftertouch(pressure);
                    self.states[pad] = PadState::Held {
                        blank_frames: self.retrigger_blank_frames,
                        last_aftertouch: at,
                    };
                    Some(PadEvent::NoteOn {
                        pad: pad_u8,
                        velocity: vel,
                    })
                } else {
                    self.states[pad] = PadState::PeakHold {
                        frames_left: frames_left - 1,
                        peak_pressure: best,
                    };
                    None
                }
            }
            PadState::Held {
                blank_frames,
                last_aftertouch,
            } => {
                if blank_frames > 0 {
                    // During post-strike blanking window, stay latched unless fully lifted
                    // after at least half the blank window, preventing bounce double-hits.
                    let next_blank = blank_frames - 1;
                    if released && next_blank == 0 {
                        self.states[pad] = if self.retrigger_blank_frames > 0 {
                            PadState::ReleaseBlank {
                                frames_left: self.retrigger_blank_frames,
                            }
                        } else {
                            PadState::Idle
                        };
                        return Some(PadEvent::NoteOff { pad: pad_u8 });
                    }
                    self.states[pad] = PadState::Held {
                        blank_frames: next_blank,
                        last_aftertouch,
                    };
                    return None;
                }

                if released {
                    self.states[pad] = if self.retrigger_blank_frames > 0 {
                        PadState::ReleaseBlank {
                            frames_left: self.retrigger_blank_frames,
                        }
                    } else {
                        PadState::Idle
                    };
                    return Some(PadEvent::NoteOff { pad: pad_u8 });
                }

                let cur_at = Self::pressure_to_aftertouch(pressure);
                if cur_at.abs_diff(last_aftertouch) >= self.aftertouch_hysteresis {
                    self.states[pad] = PadState::Held {
                        blank_frames: 0,
                        last_aftertouch: cur_at,
                    };
                    return Some(PadEvent::Aftertouch {
                        pad: pad_u8,
                        pressure: cur_at,
                    });
                }
                None
            }
            PadState::ReleaseBlank { frames_left } => {
                if frames_left <= 1 {
                    self.states[pad] = PadState::Idle;
                } else {
                    self.states[pad] = PadState::ReleaseBlank {
                        frames_left: frames_left - 1,
                    };
                }
                None
            }
        }
    }

    /// Processes all 16 pads from a CRC-verified `PanelRxFrame`, writing emitted events into
    /// `out` and returning the total count of events produced.
    pub fn update_from_rx(&mut self, rx: &PanelRxFrame, out: &mut [Option<PadEvent>; 16]) -> usize {
        let pressures = rx.pad_pressures();
        let contacts = rx.pad_contacts();
        let mut count = 0usize;
        for pad in 0..16 {
            let ev = self.update_pad(pad, pressures[pad], contacts[pad]);
            if ev.is_some() {
                count += 1;
            }
            out[pad] = ev;
        }
        count
    }
}

impl Default for PadVelocityTracker {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

/// Output event from `PowerKeyDebouncer`.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum PowerKeyEvent {
    #[default]
    None,
    /// Power button confirmed pressed (`>= 17` consecutive valid CRC frames after idle).
    DebouncedPress,
    /// Power button held continuously `>= 1500 ms` — open Power / Exit Sheet once per hold.
    PowerSheetRequested,
    /// Power button released after confirmed press.
    Released,
}

/// Debouncer for physical `POWER / STANDBY` (`RX[5] bit 4 == 0`).
///
/// Safety rules:
/// 1. Must observe idle (`power_pressed() == false`) at least once after startup.
/// 2. Requires `>= 17` consecutive valid CRC frames (`>= 50 ms` at `3 ms` tick) with
///    `power_pressed() == true` before confirming a press.
/// 3. Tracks continuous hold duration in milliseconds and emits
///    `PowerKeyEvent::PowerSheetRequested` once held `>= 1500 ms`.
#[derive(Copy, Clone, Eq, PartialEq, Debug, Default)]
pub struct PowerKeyDebouncer {
    idle_observed: bool,
    consecutive_pressed: u32,
    held_ms: u32,
    debounced_active: bool,
    sheet_emitted: bool,
}

impl PowerKeyDebouncer {
    #[inline]
    pub const fn new() -> Self {
        Self {
            idle_observed: false,
            consecutive_pressed: 0,
            held_ms: 0,
            debounced_active: false,
            sheet_emitted: false,
        }
    }

    /// Feeds one CRC-verified `PanelRxFrame` with elapsed `tick_ms` (typically `3 ms`).
    pub fn update(&mut self, frame: &PanelRxFrame, tick_ms: u16) -> PowerKeyEvent {
        if !frame.power_pressed() {
            self.idle_observed = true;
            let was_active = self.debounced_active;
            self.consecutive_pressed = 0;
            self.held_ms = 0;
            self.debounced_active = false;
            self.sheet_emitted = false;
            return if was_active {
                PowerKeyEvent::Released
            } else {
                PowerKeyEvent::None
            };
        }

        if !self.idle_observed {
            return PowerKeyEvent::None;
        }

        self.consecutive_pressed = self.consecutive_pressed.saturating_add(1);
        self.held_ms = self.held_ms.saturating_add(tick_ms as u32);

        if !self.debounced_active {
            if self.consecutive_pressed >= POWER_DEBOUNCE_FRAMES as u32 {
                self.debounced_active = true;
                if !self.sheet_emitted && self.held_ms >= POWER_SHEET_HOLD_MS as u32 {
                    self.sheet_emitted = true;
                    return PowerKeyEvent::PowerSheetRequested;
                }
                return PowerKeyEvent::DebouncedPress;
            }
            return PowerKeyEvent::None;
        }

        if !self.sheet_emitted && self.held_ms >= POWER_SHEET_HOLD_MS as u32 {
            self.sheet_emitted = true;
            return PowerKeyEvent::PowerSheetRequested;
        }

        PowerKeyEvent::None
    }

    /// Convenience wrapper for the canonical `3 ms` panel SPI tick.
    #[inline]
    pub fn update_3ms(&mut self, frame: &PanelRxFrame) -> PowerKeyEvent {
        self.update(frame, PANEL_TICK_MS)
    }

    /// Resets any unconfirmed press streak when a corrupted/invalid-CRC frame is dropped.
    #[inline]
    pub fn on_invalid_frame(&mut self) {
        if !self.debounced_active {
            self.consecutive_pressed = 0;
            self.held_ms = 0;
        }
    }

    #[inline]
    pub const fn idle_observed(&self) -> bool {
        self.idle_observed
    }

    #[inline]
    pub const fn is_debounced_pressed(&self) -> bool {
        self.debounced_active
    }

    #[inline]
    pub const fn consecutive_frames(&self) -> u32 {
        self.consecutive_pressed
    }

    #[inline]
    pub const fn held_ms(&self) -> u32 {
        self.held_ms
    }

    #[inline]
    pub const fn power_sheet_triggered(&self) -> bool {
        self.sheet_emitted
    }
}

#[derive(Copy, Clone, Eq, PartialEq, Debug, Default)]
pub struct StripLive {
    pub touched: bool,
    pub position: u16,
    pub delta: i16,
    pub last_touch_ms: u64,
}

impl StripLive {
    #[inline]
    pub fn update(&mut self, touched: bool, pos: u16, now_ms: u64) {
        self.delta = (i32::from(pos) - i32::from(self.position))
            .clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
        self.position = pos;
        self.touched = touched;
        if touched {
            self.last_touch_ms = now_ms;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seal_rx(raw: &mut [u8; PANEL_FRAME_LEN]) {
        raw[0] = PANEL_RX_HEADER;
        let crc = crc16_x25(&raw[..PANEL_CRC_LEN]);
        raw[124] = (crc & 0xFF) as u8;
        raw[125] = (crc >> 8) as u8;
    }

    fn make_valid_rx(power_pressed: bool, hard_mute_echo: bool) -> [u8; PANEL_FRAME_LEN] {
        let mut raw = [0u8; PANEL_FRAME_LEN];
        raw[0] = PANEL_RX_HEADER;
        // All tactile buttons are active-HIGH (0 = released, idle 0x00);
        // ONLY POWER (RX[5] bit 4, 0x10) is active-LOW (1 = released, 0 = pressed).
        raw[1] = 0x00;
        raw[2] = 0x00;
        raw[3] = 0x00;
        raw[4] = 0x00;
        raw[5] = if power_pressed {
            0x00
        } else {
            PANEL_POWER_BIT_MASK
        };
        raw[62] = u8::from(hard_mute_echo);
        seal_rx(&mut raw);
        raw
    }

    #[test]
    fn crc16_x25_matches_standard_vector() {
        assert_eq!(crc16_x25(b"123456789"), 0x906E);
    }

    #[test]
    fn panel_tx_frame_uses_verified_step_first_rgb_bank_order_and_mono_dim() {
        let mut lamp = LampFrame::new();
        lamp.pads_rgb[0] = [255, 100, 74];
        lamp.pads_rgb[15] = [60, 40, 20];
        lamp.step_rgb[0] = [10, 20, 30];
        lamp.step_rgb[15] = [99, 80, 12];
        lamp.set_strip_leds(0xA5);
        lamp.set_bar_leds(0b0101, 0b0010);
        lamp.dimmer = 99;
        lamp.hard_mute = false;
        lamp.standby_req = false;

        let mut tx = PanelTxFrame::from_lamp_frame(&lamp);
        tx.set_mono_led(MonoLed::Play, true, true);
        tx.set_mono_led(MonoLed::AfsActive, true, false);
        tx.set_mono_led(MonoLed::AfsOver, true, false);
        assert!(!tx.set_led(96, LedLevel::MAX));

        let sealed = tx.seal();
        assert_eq!(sealed[0], 0x02);
        // Steps 1..16 (Panel LEDs 16..31) -> TX[1..=48]
        assert_eq!(&sealed[1..=3], &[10, 20, 30]);
        assert_eq!(&sealed[46..=48], &[74, 74, 12]);
        // Pads 1..16 (LEDs 0..15) -> TX[49..=96]
        assert_eq!(&sealed[49..=51], &[74, 74, 74]);
        assert_eq!(&sealed[94..=96], &[60, 40, 20]);
        // Mono LEDs & DIM flags
        assert_eq!(sealed[97], 0b0101_0010);
        assert_eq!(sealed[98], 0xA5);
        assert_eq!(sealed[100] & (1 << 4), 1 << 4); // Play ON
        assert_eq!(sealed[107] & (1 << 4), 1 << 4); // Play DIM
        assert_eq!(sealed[101] & 0x0A, 0x0A); // AfsActive (bit 3) + AfsOver (bit 1)
        assert_eq!(sealed[102], 0);
        assert_eq!(sealed[103], 0);
        assert_eq!(sealed[110], 4);
        assert_eq!(sealed[119], 0xAA);
        assert_eq!(sealed[126], 0);
        assert_eq!(sealed[127], 0);

        for &led_byte in &sealed[1..=96] {
            assert!(led_byte <= SPI_LED_RGB_MAX);
        }

        let expected_crc = crc16_x25(&sealed[..124]);
        assert_eq!(u16::from_le_bytes([sealed[124], sealed[125]]), expected_crc);

        let words = tx.seal_swab32();
        assert_eq!(words[0] >> 24, 0x02);
        assert_eq!(unswab32_rx(&words), sealed);

        // Verify pre-sealed .rodata HardMute frame.
        assert_eq!(TX_HARD_MUTE_FRAME[0], 0x02);
        assert_eq!(TX_HARD_MUTE_FRAME[102], 1);
        assert_eq!(TX_HARD_MUTE_FRAME[103], 0);
        assert_eq!(TX_HARD_MUTE_FRAME[110], 1);
        assert_eq!(TX_HARD_MUTE_FRAME[119], 0xAA);
        assert_eq!(unswab32_rx(&TX_HARD_MUTE_FRAME_SWAB32), TX_HARD_MUTE_FRAME);
    }

    #[test]
    fn panel_rx_button_map_is_active_high_except_power_and_tx_banks_swapped() {
        // Test every single mapped tactile button in RX[1..=5] individually (active-HIGH).
        for &m in PANEL_BUTTON_MAP {
            let mut raw = make_valid_rx(false, false);
            raw[m.rx_byte as usize] |= m.mask();
            seal_rx(&mut raw);
            let parsed = PanelRxFrame::parse(&raw);
            assert!(parsed.is_ok());
            if let Ok(rx) = parsed {
                assert!(rx.is_control_pressed(m.control));
                assert!(rx.is_button_pressed(m.rx_byte as usize, m.bit));
                assert!(!rx.power_pressed());
                assert!(!rx.is_shift_pressed());
            }
        }

        // Shift = RX[2] bit 0 (active-HIGH: 1 = pressed).
        let mut raw_shift = make_valid_rx(false, false);
        raw_shift[2] |= 0x01;
        seal_rx(&mut raw_shift);
        if let Ok(rx) = PanelRxFrame::parse(&raw_shift) {
            assert!(rx.is_shift_pressed());
            assert!(rx.is_button_pressed(2, 0));
            assert!(!rx.power_pressed());
        }

        // Specific spot checks matching hardware truth:
        let mut raw = make_valid_rx(true, false);
        raw[1] = 0x02 | 0x08 | 0x80; // SelectorPush, Home, Scale
        raw[2] = 0x01 | 0x08 | 0x40; // Shift, Play, Scene
        raw[3] = 0x01; // Step 1
        raw[4] = 0x80; // Step 16
        raw[5] = 0x01 | 0x20; // Bar 1 + AfsActive (active-HIGH) + POWER pressed (bit 4 == 0)
        seal_rx(&mut raw);
        let parsed = PanelRxFrame::parse(&raw);
        assert!(parsed.is_ok());
        if let Ok(rx) = parsed {
            assert!(rx.power_pressed());
            assert!(rx.is_button_pressed(5, 4));
            assert!(rx.is_shift_pressed());
            assert!(rx.is_control_pressed(ControlId::SelectorPush));
            assert!(rx.is_control_pressed(ControlId::HomeBtn));
            assert!(rx.is_control_pressed(ControlId::ScaleBtn));
            assert!(!rx.is_control_pressed(ControlId::BackBtn));
            assert!(rx.is_control_pressed(ControlId::TransportPlay));
            assert!(rx.is_control_pressed(ControlId::SceneBtn));
            assert!(!rx.is_control_pressed(ControlId::PatternBtn));
            assert_eq!(rx.step_buttons_mask(), 0x8001);
            assert_eq!(rx.bar_buttons_mask(), 0x01);
            assert!(rx.is_control_pressed(ControlId::AfsActiveBtn));
            assert!(!rx.is_control_pressed(ControlId::UsbStopBtn));
        }

        // ButtonEdgeTracker: first frame sets baseline, second frame emits rising edges only.
        let mut tracker = ButtonEdgeTracker::new();
        let mut edges = [None; 36];
        let idle = PanelRxFrame::parse(&make_valid_rx(false, false));
        assert!(idle.is_ok());
        if let Ok(rx0) = idle {
            let (cnt0, shift0) = tracker.update(&rx0, &mut edges);
            assert_eq!(cnt0, 0);
            assert_eq!(shift0, Some(false));
        }
        let mut pressed = make_valid_rx(false, false);
        pressed[1] = 0x08; // Home (active-HIGH)
        pressed[2] = 0x01 | 0x08; // Shift + Play (active-HIGH)
        seal_rx(&mut pressed);
        if let Ok(rx1) = PanelRxFrame::parse(&pressed) {
            let (cnt1, shift1) = tracker.update(&rx1, &mut edges);
            assert_eq!(shift1, Some(true));
            assert_eq!(cnt1, 2);
            assert_eq!(
                edges[0],
                Some(ButtonEdge {
                    control: ControlId::HomeBtn,
                    pressed: true
                })
            );
            assert_eq!(
                edges[1],
                Some(ButtonEdge {
                    control: ControlId::TransportPlay,
                    pressed: true
                })
            );
        }
    }

    #[test]
    fn panel_rx_idle_baseline_and_shift_active_high_regression() {
        // Real hardware idle RX[1..=5] = [0x00, 0x00, 0x00, 0x00, 0x10].
        let mut idle_raw = [0u8; PANEL_FRAME_LEN];
        idle_raw[1..=5].copy_from_slice(&[0x00, 0x00, 0x00, 0x00, 0x10]);
        seal_rx(&mut idle_raw);
        let idle_rx = PanelRxFrame::parse(&idle_raw);
        assert!(idle_rx.is_ok());
        if let Ok(rx) = idle_rx {
            assert_eq!(rx.buttons(), [0x00, 0x00, 0x00, 0x00, 0x10]);
            assert!(!rx.is_shift_pressed());
            assert!(!rx.power_pressed());
            assert!(!rx.is_button_pressed(5, 4));
            assert_eq!(rx.step_buttons_mask(), 0);
            assert_eq!(rx.bar_buttons_mask(), 0);
            for &m in PANEL_BUTTON_MAP {
                assert!(!rx.is_control_pressed(m.control));
                assert!(!rx.is_button_pressed(m.rx_byte as usize, m.bit));
            }

            let mut tracker = ButtonEdgeTracker::new();
            let mut edges = [None; 36];
            let (cnt0, shift0) = tracker.update(&rx, &mut edges);
            assert_eq!(cnt0, 0);
            assert_eq!(shift0, Some(false));
            // Second identical idle frame must emit 0 edges and no shift change.
            let (cnt1, shift1) = tracker.update(&rx, &mut edges);
            assert_eq!(cnt1, 0);
            assert_eq!(shift1, None);
        }

        // Setting RX[2] = 0x01 asserts SHIFT (active-HIGH) without triggering POWER.
        let mut shift_raw = [0u8; PANEL_FRAME_LEN];
        shift_raw[1..=5].copy_from_slice(&[0x00, 0x01, 0x00, 0x00, 0x10]);
        seal_rx(&mut shift_raw);
        let shift_rx = PanelRxFrame::parse(&shift_raw);
        assert!(shift_rx.is_ok());
        if let Ok(rx) = shift_rx {
            assert!(rx.is_shift_pressed());
            assert!(rx.is_button_pressed(2, 0));
            assert!(!rx.power_pressed());
        }
    }

    #[test]
    fn encoder_delta_tracker_computes_wrapping_deltas_without_infinite_spin() {
        let mut enc = EncoderDeltaTracker::new();
        assert!(!enc.is_initialized());

        // First frame establishes baseline (never produces phantom spin).
        assert_eq!(
            enc.update([100, -50, 32767, -32768, 0, 500, -10]),
            [0, 0, 0, 0, 0, 0, 0]
        );
        assert!(enc.is_initialized());

        // Steady non-zero counters must produce 0 deltas (no infinite spin!).
        assert_eq!(
            enc.update([100, -50, 32767, -32768, 0, 500, -10]),
            [0, 0, 0, 0, 0, 0, 0]
        );

        // Positive/negative deltas including i16 wrap-around boundaries.
        assert_eq!(
            enc.update([103, -54, -32767, 32766, 1, 500, -9]),
            [3, -4, 2, -2, 1, 0, 1]
        );
    }

    #[test]
    fn pot_decoder_enforces_polarity_deadband_and_endzones() {
        let mut dec = PotDecoder::new();

        // Initial read emits all 3 with verified polarity:
        // DSF_DRIVE inverted (1023 -> 0), MAIN_VOLUME direct (512 -> 512), HPF inverted (1 -> 1022 -> snaps 1023).
        let r0 = dec.update_all([1023, 512, 1]);
        assert!(matches!(
            r0[0],
            Some(PotReading {
                pot: PotId::DsfDrive,
                value_10bit: 0,
                ..
            })
        ));
        assert!(matches!(
            r0[1],
            Some(PotReading {
                pot: PotId::MainVolume,
                value_10bit: 512,
                ..
            })
        ));
        assert!(matches!(
            r0[2],
            Some(PotReading {
                pot: PotId::DsfHpCutoff,
                value_10bit: 1023,
                ..
            })
        ));

        // Sub-deadband jitter (<= 3 LSB) suppressed.
        let r1 = dec.update_all([1021, 515, 2]);
        assert!(r1[0].is_none());
        assert!(r1[1].is_none());
        assert!(r1[2].is_none());

        // >= 4 LSB move emits updated reading.
        let r2 = dec.update_all([511, 520, 500]);
        assert!(matches!(
            r2[0],
            Some(PotReading {
                value_10bit: 512,
                ..
            })
        ));
        assert!(matches!(
            r2[1],
            Some(PotReading {
                value_10bit: 520,
                ..
            })
        ));
        assert!(matches!(
            r2[2],
            Some(PotReading {
                value_10bit: 523,
                ..
            })
        ));
        assert!((PotDecoder::dsf_drive_gain(0) - 1.0).abs() < 1e-5);
        assert!((PotDecoder::dsf_drive_gain(1023) - 4.0).abs() < 1e-5);
    }

    #[test]
    fn pad_velocity_tracker_handles_peak_hold_blanking_aftertouch_and_release() {
        let mut tracker = PadVelocityTracker::new();

        // Tick 1: rising edge crosses hit threshold -> enters PeakHold (no premature NoteOn).
        assert_eq!(tracker.update_pad(0, 220, 80), None);
        assert!(!tracker.is_held(0));

        // Tick 2: higher peak captured -> emits NoteOn with true peak velocity!
        let on = tracker.update_pad(0, 700, 120);
        assert!(matches!(
            on,
            Some(PadEvent::NoteOn {
                pad: 0,
                velocity
            }) if velocity > 90 && velocity <= 127
        ));
        assert!(tracker.is_held(0));

        // Blanking frames suppress bounce retrigger / premature aftertouch.
        for _ in 0..PAD_RETRIGGER_BLANK_FRAMES {
            assert_eq!(tracker.update_pad(0, 720, 120), None);
        }

        // After blanking, significant pressure change emits Aftertouch.
        let at = tracker.update_pad(0, 450, 90);
        assert!(matches!(at, Some(PadEvent::Aftertouch { pad: 0, .. })));

        // Release below hysteresis emits NoteOff and enters anti-retrigger blanking.
        assert_eq!(
            tracker.update_pad(0, 20, 10),
            Some(PadEvent::NoteOff { pad: 0 })
        );
        assert!(!tracker.is_held(0));

        // Mechanical bounce during release blanking is ignored.
        for _ in 0..PAD_RETRIGGER_BLANK_FRAMES {
            assert_eq!(tracker.update_pad(0, 300, 80), None);
        }

        // After blanking expires, a fresh strike triggers cleanly again.
        assert_eq!(tracker.update_pad(0, 400, 80), None);
        assert!(matches!(
            tracker.update_pad(0, 500, 90),
            Some(PadEvent::NoteOn { pad: 0, .. })
        ));
    }

    #[test]
    fn pad_velocity_tracker_ignores_single_frame_noise_spike() {
        let mut tracker = PadVelocityTracker::new();

        // Tick 1: single 3 ms noise spike above thresholds enters PeakHold.
        assert_eq!(tracker.update_pad(0, 500, 120), None);
        // Tick 2: pressure/contact vanish -> must NOT emit NoteOn; returns to blanking.
        assert_eq!(tracker.update_pad(0, 0, 0), None);
        assert!(!tracker.is_held(0));

        for _ in 0..=PAD_RETRIGGER_BLANK_FRAMES {
            assert_eq!(tracker.update_pad(0, 0, 0), None);
            assert!(!tracker.is_held(0));
        }

        // A real sustained strike after blank expiry triggers normally.
        assert_eq!(tracker.update_pad(0, 500, 120), None);
        assert!(matches!(
            tracker.update_pad(0, 600, 120),
            Some(PadEvent::NoteOn { pad: 0, .. })
        ));
        assert!(tracker.is_held(0));
    }

    #[test]
    fn pad_velocity_tracker_rejects_phantom_hits_on_light_finger_rest() {
        let mut tracker = PadVelocityTracker::new();

        // Resting a finger lightly (contact >= 60, pressure < 169) must NEVER trigger NoteOn.
        for _ in 0..10 {
            assert_eq!(tracker.update_pad(1, 0, 120), None);
            assert_eq!(tracker.update_pad(1, 168, 200), None);
            assert!(!tracker.is_held(1));
        }

        // Pressure noise without contact (pressure >= 169, contact < 60) must NEVER trigger NoteOn.
        for _ in 0..10 {
            assert_eq!(tracker.update_pad(2, 300, 0), None);
            assert_eq!(tracker.update_pad(2, 500, 59), None);
            assert!(!tracker.is_held(2));
        }

        // Real strike crossing BOTH thresholds (pressure >= 169 && contact >= 60) triggers cleanly.
        assert_eq!(tracker.update_pad(3, 169, 60), None);
        assert!(matches!(
            tracker.update_pad(3, 250, 75),
            Some(PadEvent::NoteOn { pad: 3, velocity }) if velocity >= 16
        ));
        assert!(tracker.is_held(3));
    }

    #[test]
    fn power_key_debouncer_requires_idle_then_17_frames_then_1500ms_hold() {
        let mut db = PowerKeyDebouncer::new();
        let pressed_raw = make_valid_rx(true, false);
        let idle_raw = make_valid_rx(false, true);

        let pressed = PanelRxFrame::parse(&pressed_raw);
        let idle = PanelRxFrame::parse(&idle_raw);
        assert!(pressed.is_ok());
        assert!(idle.is_ok());

        if let (Ok(p_frame), Ok(i_frame)) = (pressed, idle) {
            // Held at boot before idle observed -> strictly ignored.
            for _ in 0..600 {
                assert_eq!(db.update_3ms(&p_frame), PowerKeyEvent::None);
            }
            assert!(!db.idle_observed());
            assert!(!db.is_debounced_pressed());

            // Observe idle once.
            assert_eq!(db.update_3ms(&i_frame), PowerKeyEvent::None);
            assert!(db.idle_observed());

            // 16 frames (< 50 ms) do not confirm press.
            for _ in 0..16 {
                assert_eq!(db.update_3ms(&p_frame), PowerKeyEvent::None);
            }
            assert!(!db.is_debounced_pressed());
            assert_eq!(db.consecutive_frames(), 16);

            // 17th frame (51 ms) confirms debounced press.
            assert_eq!(db.update_3ms(&p_frame), PowerKeyEvent::DebouncedPress);
            assert!(db.is_debounced_pressed());
            assert_eq!(db.held_ms(), 51);

            // Continue holding until frame 499 (1497 ms): still no Power Sheet.
            for _ in 17..499 {
                assert_eq!(db.update_3ms(&p_frame), PowerKeyEvent::None);
            }
            assert_eq!(db.held_ms(), 1497);
            assert!(!db.power_sheet_triggered());

            // Frame 500 (1500 ms) triggers PowerSheetRequested exactly once.
            assert_eq!(db.update_3ms(&p_frame), PowerKeyEvent::PowerSheetRequested);
            assert!(db.power_sheet_triggered());
            assert_eq!(db.update_3ms(&p_frame), PowerKeyEvent::None);

            // Release resets state cleanly.
            assert_eq!(db.update_3ms(&i_frame), PowerKeyEvent::Released);
            assert!(!db.is_debounced_pressed());
            assert!(!db.power_sheet_triggered());
            assert_eq!(db.held_ms(), 0);
        }
    }

    #[test]
    fn panel_rx_raw_touch_preserves_out_of_range_frames_unclamped() {
        let mut raw = make_valid_rx(false, false);
        raw[0x2C] = 0xFF;
        raw[0x2D] = 0xFF;
        raw[0x2E] = 0xFF;
        raw[0x2F] = 0xFF;
        seal_rx(&mut raw);
        let parsed = PanelRxFrame::parse(&raw);
        assert!(parsed.is_ok());
        if let Ok(rx) = parsed {
            let sample = rx.raw_touch();
            assert_eq!(sample, RawTouchSample::from_raw_unclamped(0xFFFF, 0xFFFF));
            assert!(!sample.is_in_range());
            let mut db = crate::touch::Dsx1128Debouncer::default();
            for _ in 0..8 {
                assert_eq!(db.process(sample), crate::touch::TouchEvent::None);
            }
            assert!(!db.is_pressed());
        }
    }

    #[test]
    fn panel_rx_raw_touch_valid_sample_is_exact() {
        let mut raw = make_valid_rx(false, false);
        raw[0x2C] = 0x01;
        raw[0x2D] = 0x23;
        raw[0x2E] = 0x02;
        raw[0x2F] = 0x34;
        seal_rx(&mut raw);
        let parsed = PanelRxFrame::parse(&raw);
        assert!(parsed.is_ok());
        if let Ok(rx) = parsed {
            let sample = rx.raw_touch();
            assert_eq!(sample, RawTouchSample::from_raw_unclamped(0x0123, 0x0234));
            assert!(sample.is_in_range());
        }
    }

    #[test]
    fn strip_live_update_tracks_state() {
        let mut s = StripLive::default();
        s.update(true, 10, 5);
        assert!(s.touched);
        assert_eq!(s.position, 10);
        assert_eq!(s.last_touch_ms, 5);
        s.update(true, 15, 6);
        assert_eq!(s.position, 15);
        assert_eq!(s.delta, 5);
        s.update(false, 15, 7);
        assert!(!s.touched);
        assert_eq!(s.last_touch_ms, 6);
    }

    #[test]
    fn strip_live_update_clamps_extreme_position_jumps() {
        let mut s = StripLive {
            position: 1,
            ..Default::default()
        };
        s.update(true, 32768, 1);
        assert_eq!(s.delta, i16::MAX);

        s.position = 40000;
        s.update(true, 20000, 2);
        assert_eq!(s.delta, -20000);

        s.position = 0;
        s.update(true, 65535, 3);
        assert_eq!(s.delta, i16::MAX);

        s.position = 65535;
        s.update(true, 0, 4);
        assert_eq!(s.delta, i16::MIN);
    }
}
