//! Pure `#![no_std]` SP-16 Front Panel SPI (`ECSPI1 CS1`, `128 B @ 3 ms`) protocol framing,
//! CRC-16/X-25 verification, `SPI_CS_WORD` `swab32` packing, and `POWER` key debouncer.
//!
//! Hardware truth (`docs/reference/hardware-atlas/01-hardware-protocols/subucom-spi-protocol.md`
//! and `docs/00-inception/THREAT-MODEL-AND-HARDWARE-SAFETY-V3.md` §1.2):
//! - `TX[0] = 0x02`, `RX[0] = 0x01`, CRC-16/X-25 LE at `[124..=125]` over `[0..124]`.
//! - `TX[1..=96]` RGB LEDs strictly clamped `<= 74` (`0x4A`).
//! - `TX[110]` dimmer strictly clamped `1..=4`.
//! - `TX[119]` (`0x77`) sync marker fixed to `0xAA`.
//! - `POWER` key read strictly from `RX[5] bit 4 == 0` (active-LOW), NEVER `RX[62]`.

use crate::hardware::{
    DimLevel, LampFrame, LedLevel, SPI_DIMMER_MAX, SPI_DIMMER_MIN, SPI_LED_RGB_MAX,
};
use crate::surface::POWER_SHEET_HOLD_MS;
use crate::touch::RawTouchSample;

pub const PANEL_FRAME_LEN: usize = 128;
pub const PANEL_FRAME_WORDS: usize = 32;
pub const PANEL_CRC_LEN: usize = 124;

pub const PANEL_TX_HEADER: u8 = 0x02;
pub const PANEL_RX_HEADER: u8 = 0x01;
pub const PANEL_LED_COUNT: usize = 96;

pub const PANEL_TX_HARD_MUTE_IDX: usize = 102;
pub const PANEL_TX_STANDBY_ACK_IDX: usize = 103;
pub const PANEL_TX_HEARTBEAT_IDX: usize = 104;
pub const PANEL_TX_DIMMER_IDX: usize = 110;
pub const PANEL_TX_SYNC_IDX: usize = 119;
pub const PANEL_TX_SYNC_MARKER: u8 = 0xAA;

pub const PANEL_TICK_MS: u16 = 3;
pub const POWER_DEBOUNCE_FRAMES: u16 = 17; // >= 50 ms at 3 ms tick (51 ms)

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
    /// Wire LED layout per `subucom-spi-protocol.md` §4:
    /// - `TX[1..=48]`: `step_rgb` (panel RGB LEDs 16..31), clamped `0..=74`.
    /// - `TX[49..=96]`: `pads_rgb` (pad RGB LEDs 0..15), clamped `0..=74`.
    /// - `TX[97..=98]`: monochrome button LEDs (`button_leds` LE).
    /// - `TX[102]`: `hard_mute`, `TX[103]`: `standby_req`, `TX[110]`: clamped dimmer `1..=4`.
    pub fn from_lamp_frame(frame: &LampFrame) -> Self {
        let mut tx = Self::new_hard_mute();

        for (i, rgb) in frame.step_rgb.iter().enumerate() {
            let base = i * 3;
            tx.set_led(base, LedLevel::clamped(rgb[0]));
            tx.set_led(base + 1, LedLevel::clamped(rgb[1]));
            tx.set_led(base + 2, LedLevel::clamped(rgb[2]));
        }

        for (i, rgb) in frame.pads_rgb.iter().enumerate() {
            let base = 48 + i * 3;
            tx.set_led(base, LedLevel::clamped(rgb[0]));
            tx.set_led(base + 1, LedLevel::clamped(rgb[1]));
            tx.set_led(base + 2, LedLevel::clamped(rgb[2]));
        }

        let btn = frame.button_leds.to_le_bytes();
        tx.buf[97] = btn[0];
        tx.buf[98] = btn[1];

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

    /// Sets monochrome LED bitfield bytes `TX[97..=101]`.
    #[inline]
    pub fn set_mono_leds(&mut self, mono: [u8; 5]) {
        self.buf[97..=101].copy_from_slice(&mono);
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
        (self.buf[5] & 0x10) == 0
    }

    /// Raw tactile button bitfield bytes `RX[1..=5]` (active-LOW: `0 = pressed`).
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

    /// Raw `DSX1128` 10-bit resistive touch coordinates from big-endian `RX[0x2C..=0x2F]`.
    #[inline]
    pub const fn raw_touch(&self) -> RawTouchSample {
        let x = u16::from_be_bytes([self.buf[0x2C], self.buf[0x2D]]);
        let y = u16::from_be_bytes([self.buf[0x2E], self.buf[0x2F]]);
        RawTouchSample::new(x, y)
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

    /// `3` analog potentiometers (`DSF_DRIVE`, `MAIN_VOLUME`, `DSF_HP_CUTOFF`) from
    /// big-endian `RX[0x26..=0x2B]`.
    pub fn pots(&self) -> [u16; 3] {
        [
            u16::from_be_bytes([self.buf[0x26], self.buf[0x27]]),
            u16::from_be_bytes([self.buf[0x28], self.buf[0x29]]),
            u16::from_be_bytes([self.buf[0x2A], self.buf[0x2B]]),
        ]
    }

    /// `7` rotary encoder deltas (`6` parameter encoders + `1` browse selector) from
    /// big-endian `RX[0x30..=0x3D]`.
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

#[cfg(test)]
mod tests {
    use super::*;

    fn make_valid_rx(power_pressed: bool, hard_mute_echo: bool) -> [u8; PANEL_FRAME_LEN] {
        let mut raw = [0u8; PANEL_FRAME_LEN];
        raw[0] = PANEL_RX_HEADER;
        // All buttons released (active-LOW = 0xFF).
        raw[1] = 0xFF;
        raw[2] = 0xFF;
        raw[3] = 0xFF;
        raw[4] = 0xFF;
        raw[5] = if power_pressed { !0x10u8 } else { 0xFF };
        raw[62] = u8::from(hard_mute_echo);
        let crc = crc16_x25(&raw[..PANEL_CRC_LEN]);
        raw[124] = (crc & 0xFF) as u8;
        raw[125] = (crc >> 8) as u8;
        raw
    }

    #[test]
    fn crc16_x25_matches_standard_vector() {
        assert_eq!(crc16_x25(b"123456789"), 0x906E);
    }

    #[test]
    fn panel_tx_frame_enforces_all_hardware_invariants_and_swab32() {
        let mut lamp = LampFrame::new();
        lamp.step_rgb[0] = [255, 100, 74];
        lamp.pads_rgb[15] = [99, 80, 12];
        lamp.dimmer = 99;
        lamp.hard_mute = false;
        lamp.standby_req = false;

        let mut tx = PanelTxFrame::from_lamp_frame(&lamp);
        assert!(tx.set_led(0, LedLevel::clamped(200)));
        assert!(!tx.set_led(96, LedLevel::MAX));

        let sealed = tx.seal();
        assert_eq!(sealed[0], 0x02);
        assert_eq!(sealed[1], 74);
        assert_eq!(sealed[2], 74);
        assert_eq!(sealed[3], 74);
        assert_eq!(sealed[94], 74);
        assert_eq!(sealed[95], 74);
        assert_eq!(sealed[96], 12);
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
    fn panel_rx_frame_verifies_header_crc_and_decodes_all_fields() {
        let mut raw = make_valid_rx(false, true);
        // Pad 0 = 512, Pad 15 = 874
        raw[0x06..=0x07].copy_from_slice(&512u16.to_be_bytes());
        raw[0x24..=0x25].copy_from_slice(&874u16.to_be_bytes());
        // Pots: 100, 512, 1023
        raw[0x26..=0x27].copy_from_slice(&100u16.to_be_bytes());
        raw[0x28..=0x29].copy_from_slice(&512u16.to_be_bytes());
        raw[0x2A..=0x2B].copy_from_slice(&1023u16.to_be_bytes());
        // Touch: (940, 87)
        raw[0x2C..=0x2D].copy_from_slice(&940u16.to_be_bytes());
        raw[0x2E..=0x2F].copy_from_slice(&87u16.to_be_bytes());
        // Encoders: [-3, 0, 1, 2, -1, 4, -7]
        let enc_expected = [-3i16, 0, 1, 2, -1, 4, -7];
        for (i, &val) in enc_expected.iter().enumerate() {
            let off = 0x30 + i * 2;
            raw[off..=off + 1].copy_from_slice(&val.to_be_bytes());
        }
        let crc = crc16_x25(&raw[..124]);
        raw[124..=125].copy_from_slice(&crc.to_le_bytes());

        let parsed = PanelRxFrame::parse(&raw);
        assert!(parsed.is_ok());
        if let Ok(rx) = parsed {
            // RX[62] is 1 (hard_mute_echo), but RX[5] bit 4 is 1 -> power_pressed MUST be false!
            assert!(!rx.power_pressed());
            assert!(rx.hard_mute_echo());
            assert_eq!(rx.raw_touch(), RawTouchSample::new(940, 87));
            assert_eq!(rx.pad_pressures()[0], 512);
            assert_eq!(rx.pad_pressures()[15], 874);
            assert_eq!(rx.pots(), [100, 512, 1023]);
            assert_eq!(rx.encoders(), enc_expected);
        }

        // Bad header rejected.
        let mut bad_hdr = raw;
        bad_hdr[0] = 0x00;
        assert_eq!(
            PanelRxFrame::parse(&bad_hdr),
            Err(PanelRxError::InvalidHeader { found: 0x00 })
        );

        // Bad CRC rejected.
        let mut bad_crc = raw;
        bad_crc[10] ^= 0x01;
        assert!(matches!(
            PanelRxFrame::parse(&bad_crc),
            Err(PanelRxError::CrcMismatch { .. })
        ));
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
}
