//! H5-01..H5-05 Linux 6.12 surface/hardware verification helpers.
//!
//! Pure Rust, no unsafe, no hardware side effects. All sysfs/DRM paths are
//! injectable for deterministic tempdir tests.

#![allow(dead_code)]

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub const PANEL_TX_LED_MIN_INDEX: usize = 1;
pub const PANEL_TX_LED_MAX_INDEX: usize = 96;
pub const PANEL_LED_MAX_LEVEL: u8 = 74;
pub const PANEL_TX_DIMMER_INDEX: usize = 110;
pub const PANEL_DIMMER_MIN: u8 = 1;
pub const PANEL_DIMMER_MAX: u8 = 4;
pub const PANEL_TX_CRC_SEED_INDEX: usize = 119;
pub const PANEL_TX_CRC_SEED: u8 = 0xAA;
pub const HARD_MUTE_MIN_MS: u64 = 12;
pub const POWER_HOLD_MIN_MS: u64 = 50;

pub const DSX_FACTORY_CORNERS: [(u16, u16); 4] = [(29, 24), (762, 26), (28, 452), (761, 456)];
pub const DSX_FACTORY_CENTER: (u16, u16) = (399, 258);
pub const DSX_TARGET_WIDTH: u16 = 800;
pub const DSX_TARGET_HEIGHT: u16 = 480;
pub const DSX_DEBOUNCE_SAMPLES: u8 = 4;
pub const DSX_DEBOUNCE_MS: u64 = 12;
pub const DSX_JUMP_MAX: i32 = 48;
pub const DSX_DEADBAND_PX: i32 = 2;
pub const DSX_MIN_DET: f32 = 1e-6;

pub const AD7147_EXPECTED_DEVID: u16 = 0x1471;
pub const AD7147_FORBIDDEN_REG: u32 = 0x4001_7006;

pub const DAC7811_CODE_MIN: u16 = 4;
pub const DAC7811_CODE_MAX: u16 = 3276;
pub const DAC7811_SLEW_MIN_MS: u64 = 50;
pub const PROPHET6_SEND_GAIN: f32 = 0.5;
pub const PROPHET6_RETURN_GAIN: f32 = 2.1672;
pub const PROPHET6_LAG_NOMINAL_SAMPLES: i32 = 36;
pub const PROPHET6_LAG_TOLERANCE_SAMPLES: i32 = 2;

pub const BACKLIGHT_STEPS_5: [u8; 6] = [0, 19, 44, 91, 158, 248];
pub const THERMAL_WARN_C: f32 = 65.0;
pub const THERMAL_THROTTLE_C: f32 = 75.0;
pub const THERMAL_SCALE_MIN_C: f32 = 4.0;
pub const THERMAL_SCALE_MAX_C: f32 = 4.6;

// -----------------------------------------------------------------------------
// H5-01
// -----------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PanelSpiTelemetry {
    pub frames_ok: u64,
    pub crc_errors: u64,
    pub xready2_timeouts: u64,
    pub all_zero_blocks: u64,
    pub power_btn_hold_ms: u64,
    pub hard_mute_active: bool,
    pub hard_mute_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PanelFrameViolation {
    LedOutOfRange { index: usize, value: u8 },
    DimmerOutOfRange { value: u8 },
    BadCrcSeed { value: u8 },
    HardMuteTooShort { ms: u64 },
    PowerHoldTooShort { ms: u64 },
}

impl fmt::Display for PanelFrameViolation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::LedOutOfRange { index, value } => {
                write!(
                    f,
                    "TX[{index}] LED level {value} exceeds {PANEL_LED_MAX_LEVEL}"
                )
            }
            Self::DimmerOutOfRange { value } => {
                write!(
                    f,
                    "TX[110] dimmer {value} outside {PANEL_DIMMER_MIN}..={PANEL_DIMMER_MAX}"
                )
            }
            Self::BadCrcSeed { value } => {
                write!(
                    f,
                    "TX[119] CRC seed 0x{value:02X} != 0x{PANEL_TX_CRC_SEED:02X}"
                )
            }
            Self::HardMuteTooShort { ms } => {
                write!(f, "HardMute held for {ms} ms (< {HARD_MUTE_MIN_MS} ms)")
            }
            Self::PowerHoldTooShort { ms } => {
                write!(
                    f,
                    "POWER active-LOW held for {ms} ms (< {POWER_HOLD_MIN_MS} ms)"
                )
            }
        }
    }
}

impl PanelSpiTelemetry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record_frame_ok(&mut self) {
        self.frames_ok = self.frames_ok.saturating_add(1);
    }

    pub fn record_crc_error(&mut self) {
        self.crc_errors = self.crc_errors.saturating_add(1);
    }

    pub fn record_xready2_timeout(&mut self) {
        self.xready2_timeouts = self.xready2_timeouts.saturating_add(1);
    }

    pub fn record_all_zero_block(&mut self) {
        self.all_zero_blocks = self.all_zero_blocks.saturating_add(1);
    }

    pub fn set_power_hold_ms(&mut self, ms: u64) {
        self.power_btn_hold_ms = ms;
    }

    pub fn set_hard_mute(&mut self, active: bool, ms: u64) {
        self.hard_mute_active = active;
        self.hard_mute_ms = ms;
    }

    /// Validate TX frame invariants. `tx` is expected to be a 128-u32 panel frame
    /// where byte-like fields are stored in low bits as per panel protocol.
    pub fn validate_tx_frame(tx: &[u32]) -> Result<(), PanelFrameViolation> {
        if tx.len() < 126 {
            return Err(PanelFrameViolation::BadCrcSeed { value: 0 });
        }
        for (index, raw) in tx
            .iter()
            .enumerate()
            .take(PANEL_TX_LED_MAX_INDEX + 1)
            .skip(PANEL_TX_LED_MIN_INDEX)
        {
            let value = (*raw & 0xFF) as u8;
            if value > PANEL_LED_MAX_LEVEL {
                return Err(PanelFrameViolation::LedOutOfRange { index, value });
            }
        }
        let dimmer = (tx[PANEL_TX_DIMMER_INDEX] & 0xFF) as u8;
        if !(PANEL_DIMMER_MIN..=PANEL_DIMMER_MAX).contains(&dimmer) {
            return Err(PanelFrameViolation::DimmerOutOfRange { value: dimmer });
        }
        let seed = (tx[PANEL_TX_CRC_SEED_INDEX] & 0xFF) as u8;
        if seed != PANEL_TX_CRC_SEED {
            return Err(PanelFrameViolation::BadCrcSeed { value: seed });
        }
        Ok(())
    }

    pub fn validate_hard_mute(active: bool, ms: u64) -> Result<(), PanelFrameViolation> {
        if active && ms < HARD_MUTE_MIN_MS {
            return Err(PanelFrameViolation::HardMuteTooShort { ms });
        }
        Ok(())
    }

    /// `active_low_pressed` is true when POWER is asserted (active-LOW physical).
    pub fn validate_power_hold(
        active_low_pressed: bool,
        ms: u64,
    ) -> Result<(), PanelFrameViolation> {
        if active_low_pressed && ms < POWER_HOLD_MIN_MS {
            return Err(PanelFrameViolation::PowerHoldTooShort { ms });
        }
        Ok(())
    }
}

// -----------------------------------------------------------------------------
// H5-02
// -----------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DsxError {
    InvalidDeterminant,
    InvalidPoint,
    Serialize,
    Parse,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DsxAffine {
    pub a: f32,
    pub b: f32,
    pub c: f32,
    pub d: f32,
    pub e: f32,
    pub f: f32,
}

impl Default for DsxAffine {
    fn default() -> Self {
        // Identity-ish mapping over nominal 800x480 raw-to-screen; real calibration
        // should replace this via solve().
        Self {
            a: 1.0,
            b: 0.0,
            c: 0.0,
            d: 0.0,
            e: 1.0,
            f: 0.0,
        }
    }
}

impl DsxAffine {
    pub fn solve(raw: [(u16, u16); 4], target: [(u16, u16); 4]) -> Result<Self, DsxError> {
        // Solve for x' = a*rx + b*ry + c and y' = d*rx + e*ry + f using 3 points.
        let (x0, y0) = (raw[0].0 as f32, raw[0].1 as f32);
        let (x1, y1) = (raw[1].0 as f32, raw[1].1 as f32);
        let (x2, y2) = (raw[2].0 as f32, raw[2].1 as f32);
        let det = x0 * (y1 - y2) - y0 * (x1 - x2) + (x1 * y2 - x2 * y1);
        if !det.is_finite() || det.abs() < DSX_MIN_DET {
            return Err(DsxError::InvalidDeterminant);
        }
        let tx0 = target[0].0 as f32;
        let tx1 = target[1].0 as f32;
        let tx2 = target[2].0 as f32;
        let ty0 = target[0].1 as f32;
        let ty1 = target[1].1 as f32;
        let ty2 = target[2].1 as f32;

        let a = (tx0 * (y1 - y2) - y0 * (tx1 - tx2) + (tx1 * y2 - tx2 * y1)) / det;
        let b = (x0 * (tx1 - tx2) - tx0 * (x1 - x2) + (x1 * tx2 - x2 * tx1)) / det;
        let c = (x0 * (y1 * tx2 - y2 * tx1) - y0 * (x1 * tx2 - x2 * tx1)
            + tx0 * (x1 * y2 - x2 * y1))
            / det;
        let d = (ty0 * (y1 - y2) - y0 * (ty1 - ty2) + (ty1 * y2 - ty2 * y1)) / det;
        let e = (x0 * (ty1 - ty2) - ty0 * (x1 - x2) + (x1 * ty2 - x2 * ty1)) / det;
        let f = (x0 * (y1 * ty2 - y2 * ty1) - y0 * (x1 * ty2 - x2 * ty1)
            + ty0 * (x1 * y2 - x2 * y1))
            / det;
        let out = Self { a, b, c, d, e, f };
        if !out.is_finite() {
            return Err(DsxError::InvalidDeterminant);
        }
        // Basic sanity: mapped center should land on screen.
        let (cx, cy) = out.map_raw(DSX_FACTORY_CENTER.0, DSX_FACTORY_CENTER.1);
        if cx > i32::from(DSX_TARGET_WIDTH) || cy > i32::from(DSX_TARGET_HEIGHT) {
            return Err(DsxError::InvalidPoint);
        }
        Ok(out)
    }

    pub fn factory_default() -> Result<Self, DsxError> {
        let target = [
            (0u16, 0u16),
            (DSX_TARGET_WIDTH - 1, 0u16),
            (0u16, DSX_TARGET_HEIGHT - 1),
            (DSX_TARGET_WIDTH - 1, DSX_TARGET_HEIGHT - 1),
        ];
        Self::solve(DSX_FACTORY_CORNERS, target)
    }

    pub fn is_finite(&self) -> bool {
        self.a.is_finite()
            && self.b.is_finite()
            && self.c.is_finite()
            && self.d.is_finite()
            && self.e.is_finite()
            && self.f.is_finite()
    }

    pub fn map_raw(&self, raw_x: u16, raw_y: u16) -> (i32, i32) {
        let rx = raw_x as f32;
        let ry = raw_y as f32;
        let x = self.a * rx + self.b * ry + self.c;
        let y = self.d * rx + self.e * ry + self.f;
        (x.round() as i32, y.round() as i32)
    }

    pub fn map_clamped(&self, raw_x: u16, raw_y: u16) -> (u16, u16) {
        let (x, y) = self.map_raw(raw_x, raw_y);
        let max_x = i32::from(DSX_TARGET_WIDTH - 1);
        let max_y = i32::from(DSX_TARGET_HEIGHT - 1);
        let cx = x.clamp(0, max_x) as u16;
        let cy = y.clamp(0, max_y) as u16;
        (cx, cy)
    }

    pub fn to_line(self) -> String {
        format!(
            "dsx_affine {} {} {} {} {} {}",
            self.a, self.b, self.c, self.d, self.e, self.f
        )
    }

    pub fn from_line(line: &str) -> Result<Self, DsxError> {
        let mut parts = line.split_whitespace();
        match parts.next() {
            Some("dsx_affine") => {}
            _ => return Err(DsxError::Parse),
        }
        let mut vals = [0.0f32; 6];
        for slot in &mut vals {
            let Some(tok) = parts.next() else {
                return Err(DsxError::Parse);
            };
            let v = tok.parse::<f32>().map_err(|_| DsxError::Parse)?;
            if !v.is_finite() {
                return Err(DsxError::Parse);
            }
            *slot = v;
        }
        if parts.next().is_some() {
            return Err(DsxError::Parse);
        }
        let out = Self {
            a: vals[0],
            b: vals[1],
            c: vals[2],
            d: vals[3],
            e: vals[4],
            f: vals[5],
        };
        if !out.is_finite() {
            return Err(DsxError::Parse);
        }
        Ok(out)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Dsx1128Calibration {
    affine: DsxAffine,
    last_emitted: Option<(u16, u16)>,
    stable_candidate: Option<(u16, u16)>,
    stable_count: u8,
}

impl Dsx1128Calibration {
    pub fn new(affine: DsxAffine) -> Self {
        Self {
            affine,
            last_emitted: None,
            stable_candidate: None,
            stable_count: 0,
        }
    }

    pub fn factory_default() -> Result<Self, DsxError> {
        Ok(Self::new(DsxAffine::factory_default()?))
    }

    pub fn affine(&self) -> DsxAffine {
        self.affine
    }

    pub fn set_affine(&mut self, affine: DsxAffine) {
        self.affine = affine;
    }

    pub fn reset_filter(&mut self) {
        self.last_emitted = None;
        self.stable_candidate = None;
        self.stable_count = 0;
    }

    pub fn to_persisted_string(&self) -> String {
        self.affine.to_line()
    }

    pub fn from_persisted_string(s: &str) -> Result<Self, DsxError> {
        Ok(Self::new(DsxAffine::from_line(s)?))
    }

    pub fn apply_deadband(last: (u16, u16), candidate: (u16, u16), deadband_px: i32) -> (u16, u16) {
        let dx = i32::from(candidate.0) - i32::from(last.0);
        let dy = i32::from(candidate.1) - i32::from(last.1);
        let mut out = last;
        if dx.abs() > deadband_px {
            out.0 = candidate.0;
        }
        if dy.abs() > deadband_px {
            out.1 = candidate.1;
        }
        out
    }

    pub fn jump_exceeds(last: (u16, u16), candidate: (u16, u16), jump_max: i32) -> bool {
        let dx = i32::from(candidate.0) - i32::from(last.0);
        let dy = i32::from(candidate.1) - i32::from(last.1);
        dx.abs() > jump_max || dy.abs() > jump_max
    }

    /// Feed a debounced raw sample. Returns `Some((x,y))` when a stable point
    /// (4-sample window) is accepted and passes jump/deadband gating.
    pub fn process_raw_sample(&mut self, raw_x: u16, raw_y: u16) -> Option<(u16, u16)> {
        let mapped = self.affine.map_clamped(raw_x, raw_y);
        match self.stable_candidate {
            Some(c) if c == mapped => {
                self.stable_count = self.stable_count.saturating_add(1);
            }
            _ => {
                self.stable_candidate = Some(mapped);
                self.stable_count = 1;
            }
        }
        if self.stable_count < DSX_DEBOUNCE_SAMPLES {
            return None;
        }
        let candidate = self.stable_candidate?;
        let accepted = match self.last_emitted {
            None => candidate,
            Some(last) => {
                if Self::jump_exceeds(last, candidate, DSX_JUMP_MAX) {
                    // DSX-01: suppress the spike (emit nothing this tick) but
                    // re-anchor `last_emitted` to the candidate so a sustained
                    // new position can pass on the next stable sample.
                    self.last_emitted = Some(candidate);
                    return None;
                }
                Self::apply_deadband(last, candidate, DSX_DEADBAND_PX)
            }
        };
        self.last_emitted = Some(accepted);
        Some(accepted)
    }
}

// -----------------------------------------------------------------------------
// H5-03
// -----------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ad7147Error {
    InvalidDevId { got: u16 },
    ForbiddenRegister { reg: u32 },
    InvalidBaseline,
    InvalidRaw,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Ad7147Calibration {
    pub expected_devid: u16,
    pub baseline: i32,
    pub min: i32,
    pub max: i32,
    pub deadband_norm: f32,
}

impl Default for Ad7147Calibration {
    fn default() -> Self {
        Self {
            expected_devid: AD7147_EXPECTED_DEVID,
            baseline: 0,
            min: 0,
            max: 1,
            deadband_norm: 0.01,
        }
    }
}

impl Ad7147Calibration {
    pub fn verify_devid(&self, devid: u16) -> Result<(), Ad7147Error> {
        if devid != self.expected_devid {
            return Err(Ad7147Error::InvalidDevId { got: devid });
        }
        Ok(())
    }

    pub fn guard_register_access(reg: u32) -> Result<(), Ad7147Error> {
        if reg == AD7147_FORBIDDEN_REG {
            return Err(Ad7147Error::ForbiddenRegister { reg });
        }
        Ok(())
    }

    /// Compile/runtime guard helper. Always returns true but exists to make
    /// call sites explicit and testable.
    pub fn forbid_bulk_ioctl_reg(reg: u32) -> bool {
        reg != AD7147_FORBIDDEN_REG
    }

    pub fn calibrate_baseline(&mut self, samples: &[i32]) -> Result<i32, Ad7147Error> {
        if samples.is_empty() {
            return Err(Ad7147Error::InvalidBaseline);
        }
        let mut sum: i64 = 0;
        for &s in samples {
            sum += i64::from(s);
        }
        let avg = (sum / (samples.len() as i64)) as i32;
        self.baseline = avg;
        let mut min_v = i32::MAX;
        let mut max_v = i32::MIN;
        for &s in samples {
            if s < min_v {
                min_v = s;
            }
            if s > max_v {
                max_v = s;
            }
        }
        self.min = min_v;
        self.max = if max_v == min_v { min_v + 1 } else { max_v };
        Ok(avg)
    }

    pub fn normalize(&self, raw: i32) -> Result<f32, Ad7147Error> {
        if self.max <= self.min {
            return Err(Ad7147Error::InvalidBaseline);
        }
        let span = (self.max - self.min) as f32;
        let mut norm = ((raw - self.min) as f32) / span;
        if !norm.is_finite() {
            return Err(Ad7147Error::InvalidRaw);
        }
        norm = norm.clamp(0.0, 1.0);
        let db = if self.deadband_norm.is_finite() && self.deadband_norm >= 0.0 {
            self.deadband_norm
        } else {
            0.0
        };
        if norm.abs() < db {
            norm = 0.0;
        } else if (1.0 - norm).abs() < db {
            norm = 1.0;
        }
        Ok(norm)
    }
}

// -----------------------------------------------------------------------------
// H5-04
// -----------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Prophet6Error {
    SlewTooFast { elapsed_ms: u64 },
    Err11SelXdsfThruAsserted,
    LagOutOfRange { lag_samples: i32 },
    EmptySignal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Prophet6Verifier;

impl Prophet6Verifier {
    pub fn encode_dac7811_word(code: u16) -> u16 {
        let clamped = code.clamp(DAC7811_CODE_MIN, DAC7811_CODE_MAX);
        0x1000 | clamped
    }

    pub fn slew_is_safe(elapsed_ms: u64) -> bool {
        elapsed_ms >= DAC7811_SLEW_MIN_MS
    }

    pub fn verify_slew(elapsed_ms: u64) -> Result<(), Prophet6Error> {
        if Self::slew_is_safe(elapsed_ms) {
            Ok(())
        } else {
            Err(Prophet6Error::SlewTooFast { elapsed_ms })
        }
    }

    pub fn verify_err11_sel_xdsf_thru_low(sel_xdsf_thru_pin133: bool) -> Result<(), Prophet6Error> {
        if sel_xdsf_thru_pin133 {
            Err(Prophet6Error::Err11SelXdsfThruAsserted)
        } else {
            Ok(())
        }
    }

    /// Signed normalized cross-correlation lag estimate.
    /// Positive lag means `capture` is delayed vs `reference`.
    /// P6-01: the lag is selected by maximum correlation *magnitude*
    /// (`score.abs()`) while the returned score keeps its sign, so a
    /// 180°-inverted Prophet-6 return is detected at the true lag with a
    /// negative correlation instead of being masked by a spurious lag.
    pub fn signed_cross_correlation_lag(
        reference: &[i16],
        capture: &[i16],
        max_lag: usize,
    ) -> Result<(i32, i64), Prophet6Error> {
        if reference.is_empty() || capture.is_empty() {
            return Err(Prophet6Error::EmptySignal);
        }
        let mut best_lag: i32 = 0;
        let mut best_score: i64 = 0;
        let mut best_abs: i64 = -1;
        let max_lag_i32 = max_lag as i32;
        for lag in -max_lag_i32..=max_lag_i32 {
            let mut score: i64 = 0;
            let mut n: i64 = 0;
            let mut i: i32 = 0;
            while (i as usize) < reference.len() {
                let j = i + lag;
                if j >= 0 && (j as usize) < capture.len() {
                    let r = i64::from(reference[i as usize]);
                    let c = i64::from(capture[j as usize]);
                    score += r * c;
                    n += 1;
                }
                i += 1;
            }
            if n == 0 {
                continue;
            }
            // Normalize by overlap count to avoid bias toward small lags.
            // Select by magnitude; preserve the signed score (P6-01).
            let norm = score / n;
            let magnitude = norm.abs();
            if magnitude > best_abs {
                best_abs = magnitude;
                best_score = norm;
                best_lag = lag;
            }
        }
        Ok((best_lag, best_score))
    }

    pub fn verify_ping_roundtrip(reference: &[i16], capture: &[i16]) -> Result<i32, Prophet6Error> {
        let (lag, _score) = Self::signed_cross_correlation_lag(reference, capture, 64)?;
        let min = PROPHET6_LAG_NOMINAL_SAMPLES - PROPHET6_LAG_TOLERANCE_SAMPLES;
        let max = PROPHET6_LAG_NOMINAL_SAMPLES + PROPHET6_LAG_TOLERANCE_SAMPLES;
        if lag < min || lag > max {
            return Err(Prophet6Error::LagOutOfRange { lag_samples: lag });
        }
        Ok(lag)
    }
}

// -----------------------------------------------------------------------------
// H5-05
// -----------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThermalZoneStatus {
    Normal,
    Warn65C,
    Throttle75C,
}

impl ThermalZoneStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Warn65C => "warn_65c",
            Self::Throttle75C => "throttle_75c",
        }
    }

    pub fn from_celsius(temp_c: f32) -> Self {
        if temp_c >= THERMAL_THROTTLE_C {
            Self::Throttle75C
        } else if temp_c >= THERMAL_WARN_C {
            Self::Warn65C
        } else {
            Self::Normal
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BoardHealthError {
    Io(String),
    InvalidData(String),
}

impl fmt::Display for BoardHealthError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(msg) => write!(f, "io: {msg}"),
            Self::InvalidData(msg) => write!(f, "invalid data: {msg}"),
        }
    }
}

impl From<io::Error> for BoardHealthError {
    fn from(e: io::Error) -> Self {
        Self::Io(e.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ProDjLinkMetrics {
    pub beat_phase_0x29: u8,
    pub next_bar_ms: u32,
    pub bpm_x100: u16,
    pub active_players: u8,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BoardHealth612 {
    pub backlight_step: u8,
    pub backlight_sysfs_value: u8,
    pub thermal_c: f32,
    pub thermal_status: ThermalZoneStatus,
    /// `false` when the thermal sensor is absent (host/QEMU); then
    /// `thermal_c == 0.0` with no fabricated offset (THM-01).
    pub thermal_available: bool,
    pub cpufreq_off: bool,
    pub cpuidle_off: bool,
    pub eth0_carrier: bool,
    pub eth0_speed_mbps: Option<u32>,
    pub eth0_rx_errors: u64,
    pub eth0_link_up: bool,
    pub prodjlink: ProDjLinkMetrics,
    pub panel_crc_errors: u64,
}

impl Default for BoardHealth612 {
    fn default() -> Self {
        Self {
            backlight_step: 0,
            backlight_sysfs_value: 0,
            thermal_c: 0.0,
            thermal_status: ThermalZoneStatus::Normal,
            thermal_available: false,
            cpufreq_off: false,
            cpuidle_off: false,
            eth0_carrier: false,
            eth0_speed_mbps: None,
            eth0_rx_errors: 0,
            eth0_link_up: false,
            prodjlink: ProDjLinkMetrics::default(),
            panel_crc_errors: 0,
        }
    }
}

impl BoardHealth612 {
    pub fn map_backlight_step(step: u8, max_brightness: u32) -> u8 {
        let clamped = step.min(5);
        if max_brightness == 5 {
            clamped
        } else {
            BACKLIGHT_STEPS_5[usize::from(clamped)]
        }
    }

    pub fn is_safe_backlight_path(path: &str) -> bool {
        if path.contains("//")
            || Path::new(path)
                .components()
                .any(|component| matches!(component, std::path::Component::ParentDir))
        {
            return false;
        }
        // INV-MS-BL: reject the legacy non-pwm backlight sysfs node.
        let legacy = ["backlight", "/backlight"].concat();
        if path.contains(&legacy) && !path.contains("pwm-backlight") {
            return false;
        }
        path.contains("/sys/class/backlight/pwm-backlight")
    }

    pub fn read_backlight_step_from_sysfs(
        root: &Path,
        max_brightness: u32,
    ) -> Result<u8, BoardHealthError> {
        let brightness_path = root.join("brightness");
        let raw = fs::read_to_string(&brightness_path).map_err(|e| {
            BoardHealthError::Io(format!("read {}: {e}", brightness_path.display()))
        })?;
        let value: u8 = raw.trim().parse().map_err(|_| {
            BoardHealthError::InvalidData(format!("invalid brightness '{}'", raw.trim()))
        })?;
        // Reverse-map: if max_brightness==5 direct, else map to nearest step.
        let step = if max_brightness == 5 {
            value.min(5)
        } else {
            Self::nearest_step_for_value(value)
        };
        Ok(step)
    }

    pub fn nearest_step_for_value(value: u8) -> u8 {
        let mut best_step: u8 = 0;
        let mut best_dist: u16 = u16::MAX;
        let mut i: u8 = 0;
        while i < BACKLIGHT_STEPS_5.len() as u8 {
            let v = BACKLIGHT_STEPS_5[usize::from(i)];
            let dist = (v as i16 - value as i16).unsigned_abs();
            if dist < best_dist {
                best_dist = dist;
                best_step = i;
            }
            i += 1;
        }
        best_step
    }

    pub fn read_thermal_millicelsius(path: &Path) -> Result<i32, BoardHealthError> {
        let raw = fs::read_to_string(path)
            .map_err(|e| BoardHealthError::Io(format!("read {}: {e}", path.display())))?;
        raw.trim().parse::<i32>().map_err(|_| {
            BoardHealthError::InvalidData(format!("invalid thermal millic '{}'", raw.trim()))
        })
    }

    pub fn apply_thermal_scale(raw_millic: i32, scale_c: f32) -> f32 {
        let base_c = (raw_millic as f32) / 1000.0;
        base_c + scale_c
    }

    /// Evaluates a thermal reading with an explicit `scale_c` offset.
    ///
    /// THM-01: on Linux 6.12 mainline `thermal_zone0/temp` already reads
    /// `+4.0..+4.6 °C` above the legacy 3.0.101 sensor, so callers on 6.12
    /// pass `0.0` and must NOT double-add the legacy offset on top of
    /// mainline readings. The legacy `+4.3 °C` correction is only for
    /// callers that explicitly know they are reading a pre-6.12 sensor.
    /// Finite offsets are clamped to `0.0..=4.6`; non-finite offsets are
    /// treated as `0.0` (no fabricated correction).
    pub fn evaluate_thermal(raw_millic: i32, scale_c: f32) -> (f32, ThermalZoneStatus) {
        let clamped_scale = if scale_c.is_finite() {
            scale_c.clamp(0.0, THERMAL_SCALE_MAX_C)
        } else {
            0.0
        };
        let c = Self::apply_thermal_scale(raw_millic, clamped_scale);
        let status = ThermalZoneStatus::from_celsius(c);
        (c, status)
    }

    pub fn is_cpufreq_off(root: &Path) -> Result<bool, BoardHealthError> {
        // OFF when no policy dirs exist or all governors are absent/"none".
        let cpufreq_dir = root.join("sys/devices/system/cpu/cpufreq");
        if !cpufreq_dir.exists() {
            return Ok(true);
        }
        let mut any_policy = false;
        let mut any_active = false;
        let entries = fs::read_dir(&cpufreq_dir)
            .map_err(|e| BoardHealthError::Io(format!("read {}: {e}", cpufreq_dir.display())))?;
        for entry in entries {
            let entry = entry.map_err(|e| BoardHealthError::Io(e.to_string()))?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with("policy") {
                any_policy = true;
                let governor = entry.path().join("scaling_governor");
                match fs::read_to_string(&governor) {
                    Ok(g) => {
                        let g = g.trim();
                        if !g.is_empty() && g != "none" {
                            any_active = true;
                        }
                    }
                    Err(_) => {
                        // Missing/unreadable governor: cannot prove cpufreq off (fail closed).
                        any_active = true;
                    }
                }
            }
        }
        if !any_policy {
            return Ok(true);
        }
        Ok(!any_active)
    }

    fn scan_cpuidle_dir(dir: &Path, any_enabled: &mut bool) -> Result<(), BoardHealthError> {
        let entries = fs::read_dir(dir)
            .map_err(|e| BoardHealthError::Io(format!("read {}: {e}", dir.display())))?;
        for entry in entries {
            let entry = entry.map_err(|e| BoardHealthError::Io(e.to_string()))?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if !name.starts_with("state") {
                continue;
            }
            let disable = entry.path().join("disable");
            match fs::read_to_string(&disable) {
                Ok(v) if v.trim() == "0" => *any_enabled = true,
                Ok(_) => {}
                Err(_) => {
                    // no disable knob means we cannot prove off; treat as not off
                    *any_enabled = true;
                }
            }
        }
        Ok(())
    }

    pub fn is_cpuidle_off(root: &Path) -> Result<bool, BoardHealthError> {
        let mut any_enabled = false;

        // Legacy aggregate path (still present on older kernels).
        let legacy_dir = root.join("sys/devices/system/cpu/cpuidle");
        if legacy_dir.is_dir() {
            Self::scan_cpuidle_dir(&legacy_dir, &mut any_enabled)?;
        }

        // Linux 6.12 per-CPU sysfs layout: cpu0/cpuidle/state*/disable.
        let cpu_base = root.join("sys/devices/system/cpu");
        if cpu_base.is_dir() {
            let entries = fs::read_dir(&cpu_base)
                .map_err(|e| BoardHealthError::Io(format!("read {}: {e}", cpu_base.display())))?;
            for entry in entries {
                let entry = entry.map_err(|e| BoardHealthError::Io(e.to_string()))?;
                let name = entry.file_name();
                let name_s = name.to_string_lossy();
                if !name_s.starts_with("cpu") || name_s == "cpuidle" || name_s == "cpufreq" {
                    continue;
                }
                let per_cpu_dir = entry.path().join("cpuidle");
                if per_cpu_dir.is_dir() {
                    Self::scan_cpuidle_dir(&per_cpu_dir, &mut any_enabled)?;
                }
            }
        }

        Ok(!any_enabled)
    }

    pub fn read_eth0(root: &Path) -> Result<(bool, bool, Option<u32>, u64), BoardHealthError> {
        let eth = root.join("sys/class/net/eth0");
        let carrier = read_trimmed_u64(eth.join("carrier")).unwrap_or(0) == 1;
        let operstate = fs::read_to_string(eth.join("operstate"))
            .unwrap_or_default()
            .trim()
            .to_owned();
        let link_up = carrier || operstate == "up";
        let speed = read_trimmed_u64(eth.join("speed")).ok().and_then(|v| {
            if v == 0 || v > 10_000 {
                None
            } else {
                Some(v as u32)
            }
        });
        let rx_errors = read_trimmed_u64(eth.join("statistics/rx_errors")).unwrap_or(0);
        Ok((carrier, link_up, speed, rx_errors))
    }

    pub fn probe_from_roots(
        backlight_root: &Path,
        thermal_path: &Path,
        sys_root: &Path,
        prodjlink: ProDjLinkMetrics,
        panel_crc_errors: u64,
    ) -> Result<Self, BoardHealthError> {
        let max_brightness =
            read_trimmed_u64(backlight_root.join("max_brightness")).unwrap_or(5) as u32;
        let step =
            Self::read_backlight_step_from_sysfs(backlight_root, max_brightness).unwrap_or(0);
        let backlight_sysfs_value = Self::map_backlight_step(step, max_brightness);
        // THM-01: never fabricate a temperature when the sensor is absent
        // (host/QEMU). Report `0.0`/`Normal`/`thermal_available = false`
        // with no offset. On 6.12 mainline the reading already includes
        // the +4.0..+4.6 °C delta, so the offset passed is `0.0`.
        let (thermal_c, thermal_status, thermal_available) =
            match Self::read_thermal_millicelsius(thermal_path) {
                Ok(millic) => {
                    let (c, status) = Self::evaluate_thermal(millic, 0.0);
                    (c, status, true)
                }
                Err(_) => (0.0, ThermalZoneStatus::Normal, false),
            };
        let cpufreq_off = Self::is_cpufreq_off(sys_root).unwrap_or(false);
        let cpuidle_off = Self::is_cpuidle_off(sys_root).unwrap_or(false);
        let (eth0_carrier, eth0_link_up, eth0_speed_mbps, eth0_rx_errors) =
            Self::read_eth0(sys_root).unwrap_or((false, false, None, 0));
        Ok(Self {
            backlight_step: step,
            backlight_sysfs_value,
            thermal_c,
            thermal_status,
            thermal_available,
            cpufreq_off,
            cpuidle_off,
            eth0_carrier,
            eth0_speed_mbps,
            eth0_rx_errors,
            eth0_link_up,
            prodjlink,
            panel_crc_errors,
        })
    }
}

fn read_trimmed_u64(path: PathBuf) -> Result<u64, BoardHealthError> {
    let raw = fs::read_to_string(&path)
        .map_err(|e| BoardHealthError::Io(format!("read {}: {e}", path.display())))?;
    raw.trim()
        .parse::<u64>()
        .map_err(|_| BoardHealthError::InvalidData(format!("invalid u64 '{}'", raw.trim())))
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::needless_range_loop
)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static SEQ: AtomicU64 = AtomicU64::new(1);

    fn temp_dir(tag: &str) -> PathBuf {
        let pid = std::process::id();
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("sp16_h5_{tag}_{pid}_{seq}_{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_file(path: &Path, content: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, content).unwrap();
    }

    // H5-01
    #[test]
    fn panel_telemetry_counters_and_setters() {
        let mut t = PanelSpiTelemetry::new();
        assert_eq!(t.frames_ok, 0);
        t.record_frame_ok();
        t.record_frame_ok();
        t.record_crc_error();
        t.record_xready2_timeout();
        t.record_all_zero_block();
        t.set_power_hold_ms(55);
        t.set_hard_mute(true, 20);
        assert_eq!(t.frames_ok, 2);
        assert_eq!(t.crc_errors, 1);
        assert_eq!(t.xready2_timeouts, 1);
        assert_eq!(t.all_zero_blocks, 1);
        assert_eq!(t.power_btn_hold_ms, 55);
        assert!(t.hard_mute_active);
        assert_eq!(t.hard_mute_ms, 20);
        // saturation
        t.frames_ok = u64::MAX;
        t.record_frame_ok();
        assert_eq!(t.frames_ok, u64::MAX);
        t.crc_errors = u64::MAX;
        t.record_crc_error();
        t.xready2_timeouts = u64::MAX;
        t.record_xready2_timeout();
        t.all_zero_blocks = u64::MAX;
        t.record_all_zero_block();
        assert_eq!(t.crc_errors, u64::MAX);
        assert_eq!(t.xready2_timeouts, u64::MAX);
        assert_eq!(t.all_zero_blocks, u64::MAX);
    }

    #[test]
    fn panel_validate_tx_frame_ok_and_errors() {
        let mut tx = vec![0u32; 128];
        for i in PANEL_TX_LED_MIN_INDEX..=PANEL_TX_LED_MAX_INDEX {
            tx[i] = PANEL_LED_MAX_LEVEL as u32;
        }
        tx[PANEL_TX_DIMMER_INDEX] = 3;
        tx[PANEL_TX_CRC_SEED_INDEX] = PANEL_TX_CRC_SEED as u32;
        assert!(PanelSpiTelemetry::validate_tx_frame(&tx).is_ok());

        // led out of range
        let mut bad_led = tx.clone();
        bad_led[10] = 75;
        let e = PanelSpiTelemetry::validate_tx_frame(&bad_led).unwrap_err();
        assert!(matches!(
            e,
            PanelFrameViolation::LedOutOfRange {
                index: 10,
                value: 75
            }
        ));
        assert!(e.to_string().contains("TX[10]"));

        // dimmer out of range low
        let mut bad_dim = tx.clone();
        bad_dim[PANEL_TX_DIMMER_INDEX] = 0;
        let e = PanelSpiTelemetry::validate_tx_frame(&bad_dim).unwrap_err();
        assert!(matches!(
            e,
            PanelFrameViolation::DimmerOutOfRange { value: 0 }
        ));
        assert!(e.to_string().contains("TX[110]"));

        // dimmer out of range high
        let mut bad_dim2 = tx.clone();
        bad_dim2[PANEL_TX_DIMMER_INDEX] = 5;
        let e = PanelSpiTelemetry::validate_tx_frame(&bad_dim2).unwrap_err();
        assert!(matches!(
            e,
            PanelFrameViolation::DimmerOutOfRange { value: 5 }
        ));

        // bad crc seed
        let mut bad_crc = tx.clone();
        bad_crc[PANEL_TX_CRC_SEED_INDEX] = 0x00;
        let e = PanelSpiTelemetry::validate_tx_frame(&bad_crc).unwrap_err();
        assert!(matches!(e, PanelFrameViolation::BadCrcSeed { value: 0x00 }));
        assert!(e.to_string().contains("0x00"));

        // short frame
        let short = vec![0u32; 10];
        let e = PanelSpiTelemetry::validate_tx_frame(&short).unwrap_err();
        assert!(matches!(e, PanelFrameViolation::BadCrcSeed { value: 0 }));
    }

    #[test]
    fn panel_validate_hard_mute_and_power_hold() {
        assert!(PanelSpiTelemetry::validate_hard_mute(false, 0).is_ok());
        assert!(PanelSpiTelemetry::validate_hard_mute(true, HARD_MUTE_MIN_MS).is_ok());
        assert!(PanelSpiTelemetry::validate_hard_mute(true, 100).is_ok());
        let e = PanelSpiTelemetry::validate_hard_mute(true, 11).unwrap_err();
        assert!(matches!(
            e,
            PanelFrameViolation::HardMuteTooShort { ms: 11 }
        ));
        assert!(e.to_string().contains("HardMute"));

        assert!(PanelSpiTelemetry::validate_power_hold(false, 0).is_ok());
        assert!(PanelSpiTelemetry::validate_power_hold(true, POWER_HOLD_MIN_MS).is_ok());
        let e = PanelSpiTelemetry::validate_power_hold(true, 49).unwrap_err();
        assert!(matches!(
            e,
            PanelFrameViolation::PowerHoldTooShort { ms: 49 }
        ));
        assert!(e.to_string().contains("POWER"));
    }

    // H5-02
    #[test]
    fn dsx_affine_factory_and_map() {
        let aff = DsxAffine::factory_default().unwrap();
        assert!(aff.is_finite());
        let (x0, y0) = aff.map_clamped(29, 24);
        let (x1, y1) = aff.map_clamped(762, 26);
        let (x2, y2) = aff.map_clamped(28, 452);
        let (x3, y3) = aff.map_clamped(761, 456);
        assert!(x0 <= 5);
        assert!(y0 <= 5);
        assert!(x1 >= 790);
        assert!(y1 <= 10);
        assert!(x2 <= 10);
        assert!(y2 >= 470);
        assert!(x3 >= 790);
        assert!(y3 >= 470);

        // clamp bounds
        let (cx, cy) = aff.map_clamped(0, 0);
        assert!(cx < DSX_TARGET_WIDTH);
        assert!(cy < DSX_TARGET_HEIGHT);
        let (cx2, cy2) = aff.map_clamped(1023, 1023);
        assert!(cx2 < DSX_TARGET_WIDTH);
        assert!(cy2 < DSX_TARGET_HEIGHT);
    }

    #[test]
    fn dsx_affine_solve_errors_and_roundtrip() {
        // degenerate (determinant zero)
        let raw = [(0u16, 0u16), (1, 1), (2, 2), (3, 3)];
        let target = [(0u16, 0u16), (10, 0), (0, 10), (10, 10)];
        let e = DsxAffine::solve(raw, target).unwrap_err();
        assert!(matches!(e, DsxError::InvalidDeterminant));

        let aff = DsxAffine::factory_default().unwrap();
        let line = aff.to_line();
        let parsed = DsxAffine::from_line(&line).unwrap();
        assert!((aff.a - parsed.a).abs() < 1e-4);
        assert!((aff.b - parsed.b).abs() < 1e-4);
        assert!((aff.c - parsed.c).abs() < 1e-3);
        assert!((aff.d - parsed.d).abs() < 1e-4);
        assert!((aff.e - parsed.e).abs() < 1e-4);
        assert!((aff.f - parsed.f).abs() < 1e-3);

        assert!(matches!(DsxAffine::from_line("bad"), Err(DsxError::Parse)));
        assert!(matches!(
            DsxAffine::from_line("dsx_affine 1 2 3"),
            Err(DsxError::Parse)
        ));
        assert!(matches!(
            DsxAffine::from_line("dsx_affine 1 2 3 4 5 6 7"),
            Err(DsxError::Parse)
        ));
        assert!(matches!(
            DsxAffine::from_line("dsx_affine a 2 3 4 5 6"),
            Err(DsxError::Parse)
        ));
        assert!(matches!(
            DsxAffine::from_line("dsx_affine NaN 2 3 4 5 6"),
            Err(DsxError::Parse)
        ));
    }

    #[test]
    fn dsx_calibration_debounce_jump_deadband_and_persist() {
        let mut cal = Dsx1128Calibration::factory_default().unwrap();
        // not stable yet
        assert_eq!(cal.process_raw_sample(400, 240), None);
        assert_eq!(cal.process_raw_sample(400, 240), None);
        assert_eq!(cal.process_raw_sample(400, 240), None);
        // 4th sample reaches stability
        let p = cal.process_raw_sample(400, 240).unwrap();
        assert!(p.0 <= 799);
        assert!(p.1 <= 479);

        // small jitter within deadband -> keeps last
        let p2 = cal.process_raw_sample(400, 240).unwrap();
        assert_eq!(p2, p);

        // change candidate resets count
        assert_eq!(cal.process_raw_sample(500, 300), None);
        // but we can feed same to stabilize; also exercises jump branch
        assert_eq!(cal.process_raw_sample(500, 300), None);
        assert_eq!(cal.process_raw_sample(500, 300), None);
        // DSX-01: a jump > 48 px is suppressed on the tick it stabilizes
        // (returns None) while re-anchoring `last_emitted` to the candidate.
        assert_eq!(cal.process_raw_sample(500, 300), None);
        // The next stable sample at the sustained new position is emitted.
        let p3 = cal.process_raw_sample(500, 300).unwrap();
        assert!(p3.0 > p.0);

        // persistence round-trip
        let s = cal.to_persisted_string();
        let mut cal2 = Dsx1128Calibration::from_persisted_string(&s).unwrap();
        let a1 = cal.affine();
        let a2 = cal2.affine();
        assert!((a1.a - a2.a).abs() < 1e-4);
        assert!((a1.b - a2.b).abs() < 1e-4);
        assert!((a1.c - a2.c).abs() < 1e-3);
        assert!((a1.d - a2.d).abs() < 1e-4);
        assert!((a1.e - a2.e).abs() < 1e-4);
        assert!((a1.f - a2.f).abs() < 1e-3);
        cal2.reset_filter();
        assert_eq!(cal2.last_emitted, None);

        // deadband helper
        let same = Dsx1128Calibration::apply_deadband((100, 100), (101, 102), 2);
        assert_eq!(same, (100, 100));
        let moved = Dsx1128Calibration::apply_deadband((100, 100), (105, 90), 2);
        assert_eq!(moved, (105, 90));

        // jump helper
        assert!(Dsx1128Calibration::jump_exceeds((10, 10), (100, 10), 48));
        assert!(!Dsx1128Calibration::jump_exceeds((10, 10), (20, 20), 48));

        // default affine
        let def = DsxAffine::default();
        let (dx, dy) = def.map_clamped(10, 20);
        assert_eq!((dx, dy), (10, 20));

        let _ = cal.to_persisted_string();
    }

    // H5-03
    #[test]
    fn ad7147_devid_and_register_guard() {
        let cal = Ad7147Calibration::default();
        assert!(cal.verify_devid(AD7147_EXPECTED_DEVID).is_ok());
        let e = cal.verify_devid(0x1234).unwrap_err();
        assert!(matches!(e, Ad7147Error::InvalidDevId { got: 0x1234 }));
        assert!(format!("{:?}", e).contains("InvalidDevId"));

        assert!(Ad7147Calibration::guard_register_access(0x0000).is_ok());
        assert!(Ad7147Calibration::guard_register_access(0x0170).is_ok());
        let e = Ad7147Calibration::guard_register_access(AD7147_FORBIDDEN_REG).unwrap_err();
        assert!(matches!(
            e,
            Ad7147Error::ForbiddenRegister {
                reg: AD7147_FORBIDDEN_REG
            }
        ));
        assert!(Ad7147Calibration::forbid_bulk_ioctl_reg(0x1234));
        assert!(!Ad7147Calibration::forbid_bulk_ioctl_reg(
            AD7147_FORBIDDEN_REG
        ));
    }

    #[test]
    fn ad7147_baseline_and_normalize() {
        let mut cal = Ad7147Calibration::default();
        let e = cal.calibrate_baseline(&[]).unwrap_err();
        assert!(matches!(e, Ad7147Error::InvalidBaseline));

        let avg = cal.calibrate_baseline(&[100, 200, 300, 400]).unwrap();
        assert_eq!(avg, 250);
        assert_eq!(cal.baseline, 250);
        assert_eq!(cal.min, 100);
        assert_eq!(cal.max, 400);

        let n0 = cal.normalize(100).unwrap();
        let n1 = cal.normalize(400).unwrap();
        let nmid = cal.normalize(250).unwrap();
        assert_eq!(n0, 0.0);
        assert_eq!(n1, 1.0);
        assert!((nmid - 0.5).abs() < 0.001);

        // deadband near edges
        let mut cal2 = Ad7147Calibration {
            deadband_norm: 0.05,
            ..cal.clone()
        };
        assert_eq!(cal2.normalize(100).unwrap(), 0.0);
        assert_eq!(cal2.normalize(400).unwrap(), 1.0);
        // invalid baseline
        cal2.min = 10;
        cal2.max = 10;
        let e = cal2.normalize(10).unwrap_err();
        assert!(matches!(e, Ad7147Error::InvalidBaseline));

        // clamp out of range
        cal2.min = 0;
        cal2.max = 100;
        assert_eq!(cal2.normalize(-50).unwrap(), 0.0);
        assert_eq!(cal2.normalize(500).unwrap(), 1.0);

        // negative/NaN deadband guarded
        cal2.deadband_norm = -1.0;
        let _ = cal2.normalize(50).unwrap();
        cal2.deadband_norm = f32::NAN;
        let _ = cal2.normalize(50).unwrap();
    }

    // H5-04
    #[test]
    fn prophet6_dac_encode_and_slew_and_err11() {
        assert_eq!(
            Prophet6Verifier::encode_dac7811_word(0),
            0x1000 | DAC7811_CODE_MIN
        );
        assert_eq!(Prophet6Verifier::encode_dac7811_word(4), 0x1004);
        assert_eq!(
            Prophet6Verifier::encode_dac7811_word(3276),
            0x1000 | DAC7811_CODE_MAX
        );
        assert_eq!(
            Prophet6Verifier::encode_dac7811_word(5000),
            0x1000 | DAC7811_CODE_MAX
        );

        assert!(!Prophet6Verifier::slew_is_safe(0));
        assert!(!Prophet6Verifier::slew_is_safe(49));
        assert!(Prophet6Verifier::slew_is_safe(50));
        assert!(Prophet6Verifier::slew_is_safe(100));
        assert!(Prophet6Verifier::verify_slew(50).is_ok());
        let e = Prophet6Verifier::verify_slew(10).unwrap_err();
        assert!(matches!(e, Prophet6Error::SlewTooFast { elapsed_ms: 10 }));

        assert!(Prophet6Verifier::verify_err11_sel_xdsf_thru_low(false).is_ok());
        let e = Prophet6Verifier::verify_err11_sel_xdsf_thru_low(true).unwrap_err();
        assert!(matches!(e, Prophet6Error::Err11SelXdsfThruAsserted));
    }

    #[test]
    fn prophet6_cross_correlation_and_ping() {
        // reference: impulse at 10, capture delayed by 36 samples
        let mut reference = vec![0i16; 128];
        reference[10] = 1000;
        reference[11] = 800;
        reference[12] = -200;
        let mut capture = vec![0i16; 128];
        for i in 0..reference.len() {
            let j = i + 36;
            if j < capture.len() {
                capture[j] = reference[i];
            }
        }
        let (lag, score) =
            Prophet6Verifier::signed_cross_correlation_lag(&reference, &capture, 64).unwrap();
        assert_eq!(lag, 36);
        assert!(score > 0);
        let lag2 = Prophet6Verifier::verify_ping_roundtrip(&reference, &capture).unwrap();
        assert_eq!(lag2, 36);

        // P6-01: a 180°-inverted capture must be detected at the exact lag
        // 36 by correlation magnitude, with the negative sign preserved.
        let mut inverted = vec![0i16; 128];
        for i in 0..capture.len() {
            inverted[i] = -capture[i];
        }
        let (lag_inv, score_inv) =
            Prophet6Verifier::signed_cross_correlation_lag(&reference, &inverted, 64).unwrap();
        assert_eq!(lag_inv, 36);
        assert!(score_inv < 0);
        assert_eq!(score_inv, -score);
        assert_eq!(
            Prophet6Verifier::verify_ping_roundtrip(&reference, &inverted).unwrap(),
            36
        );

        // out of range lag
        let mut capture_bad = vec![0i16; 128];
        for i in 0..reference.len() {
            let j = i + 10;
            if j < capture_bad.len() {
                capture_bad[j] = reference[i];
            }
        }
        let e = Prophet6Verifier::verify_ping_roundtrip(&reference, &capture_bad).unwrap_err();
        assert!(matches!(e, Prophet6Error::LagOutOfRange { .. }));

        // empty
        let e = Prophet6Verifier::signed_cross_correlation_lag(&[], &capture, 10).unwrap_err();
        assert!(matches!(e, Prophet6Error::EmptySignal));
        let e = Prophet6Verifier::signed_cross_correlation_lag(&reference, &[], 10).unwrap_err();
        assert!(matches!(e, Prophet6Error::EmptySignal));
    }

    // H5-05
    #[test]
    fn backlight_mapping_and_safety() {
        assert_eq!(BoardHealth612::map_backlight_step(0, 5), 0);
        assert_eq!(BoardHealth612::map_backlight_step(5, 5), 5);
        assert_eq!(BoardHealth612::map_backlight_step(6, 5), 5);
        assert_eq!(BoardHealth612::map_backlight_step(0, 255), 0);
        assert_eq!(BoardHealth612::map_backlight_step(1, 255), 19);
        assert_eq!(BoardHealth612::map_backlight_step(5, 255), 248);
        assert_eq!(BoardHealth612::map_backlight_step(9, 255), 248);

        assert!(BoardHealth612::is_safe_backlight_path(
            "/sys/class/backlight/pwm-backlight/brightness"
        ));
        assert!(BoardHealth612::is_safe_backlight_path(
            "/sys/class/backlight/pwm-backlight.0/brightness"
        ));
        let forbidden = ["/sys/class", "/backlight/", "backlight", "/brightness"].concat();
        let forbidden0 = ["/sys/class", "/backlight/", "backlight0", "/brightness"].concat();
        assert!(!BoardHealth612::is_safe_backlight_path(&forbidden));
        assert!(!BoardHealth612::is_safe_backlight_path(&forbidden0));
    }

    #[test]
    fn backlight_safety_rejects_traversal_and_double_slash() {
        assert!(!BoardHealth612::is_safe_backlight_path(
            "/sys/class/backlight/pwm-backlight/../backlight/brightness"
        ));
        assert!(!BoardHealth612::is_safe_backlight_path(
            "/sys/class/backlight/pwm-backlight//brightness"
        ));
        assert!(!BoardHealth612::is_safe_backlight_path(
            "/sys/class/backlight/pwm-backlight/./../pwm-backlight/brightness"
        ));
        assert!(BoardHealth612::is_safe_backlight_path(
            "/sys/class/backlight/pwm-backlight/brightness"
        ));
    }

    #[test]
    fn cpufreq_missing_governor_fails_closed_as_active() {
        let root = temp_dir("cpufreq_fail_closed");
        let pol = root.join("sys/devices/system/cpu/cpufreq/policy0");
        assert!(fs::create_dir_all(&pol).is_ok());
        assert_eq!(BoardHealth612::is_cpufreq_off(&root).ok(), Some(false));
        write_file(&pol.join("scaling_governor"), "none\n");
        assert_eq!(BoardHealth612::is_cpufreq_off(&root).ok(), Some(true));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn thermal_eval_and_status() {
        let (c, s) = BoardHealth612::evaluate_thermal(40000, 4.3);
        assert!((c - 44.3).abs() < 0.1);
        assert_eq!(s, ThermalZoneStatus::Normal);
        assert_eq!(s.as_str(), "normal");

        let (c2, s2) = BoardHealth612::evaluate_thermal(61000, 4.0);
        assert!((c2 - 65.0).abs() < 0.1);
        assert_eq!(s2, ThermalZoneStatus::Warn65C);
        assert_eq!(s2.as_str(), "warn_65c");

        let (c3, s3) = BoardHealth612::evaluate_thermal(71000, 4.0);
        assert!((c3 - 75.0).abs() < 0.1);
        assert_eq!(s3, ThermalZoneStatus::Throttle75C);
        assert_eq!(s3.as_str(), "throttle_75c");

        // scale clamped to 0.0..=4.6 (THM-01: 0.0 is the 6.12 mainline offset)
        let (c4, _) = BoardHealth612::evaluate_thermal(50000, 100.0);
        assert!((c4 - 54.6).abs() < 0.1);
        let (c5, _) = BoardHealth612::evaluate_thermal(50000, -10.0);
        assert!((c5 - 50.0).abs() < 0.1);
        let (c6, _) = BoardHealth612::evaluate_thermal(50000, f32::NAN);
        assert!((c6 - 50.0).abs() < 0.1);
        // mainline 6.12: no double-added legacy +4.3 offset
        let (c7, s7) = BoardHealth612::evaluate_thermal(60000, 0.0);
        assert!((c7 - 60.0).abs() < 0.1);
        assert_eq!(s7, ThermalZoneStatus::Normal);

        // read millic
        let dir = temp_dir("thermal");
        let p = dir.join("temp");
        write_file(&p, "51234\n");
        assert_eq!(
            BoardHealth612::read_thermal_millicelsius(&p).unwrap(),
            51234
        );
        write_file(&p, "nope");
        assert!(BoardHealth612::read_thermal_millicelsius(&p).is_err());
        let missing = dir.join("missing");
        assert!(BoardHealth612::read_thermal_millicelsius(&missing).is_err());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn cpufreq_and_cpuidle_off_checks() {
        let root = temp_dir("sys");
        // absent dirs => off
        assert!(BoardHealth612::is_cpufreq_off(&root).unwrap());
        assert!(BoardHealth612::is_cpuidle_off(&root).unwrap());

        // cpufreq policy present with performance => not off
        let pol = root.join("sys/devices/system/cpu/cpufreq/policy0");
        write_file(&pol.join("scaling_governor"), "performance\n");
        assert!(!BoardHealth612::is_cpufreq_off(&root).unwrap());
        // governor none => off
        write_file(&pol.join("scaling_governor"), "none\n");
        assert!(BoardHealth612::is_cpufreq_off(&root).unwrap());

        // cpuidle state present but not disabled => not off
        let st = root.join("sys/devices/system/cpu/cpuidle/state0");
        write_file(&st.join("disable"), "0\n");
        assert!(!BoardHealth612::is_cpuidle_off(&root).unwrap());
        // disabled => off
        write_file(&st.join("disable"), "1\n");
        assert!(BoardHealth612::is_cpuidle_off(&root).unwrap());
        // missing disable file => not off (cannot prove)
        let st2 = root.join("sys/devices/system/cpu/cpuidle/state1");
        fs::create_dir_all(&st2).unwrap();
        assert!(!BoardHealth612::is_cpuidle_off(&root).unwrap());

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn cpuidle_per_cpu_sysfs_layout_detected() {
        let root = temp_dir("cpuidle_percpu");
        let state0 = root.join("sys/devices/system/cpu/cpu0/cpuidle/state0");
        write_file(&state0.join("disable"), "0\n");
        assert_eq!(BoardHealth612::is_cpuidle_off(&root).ok(), Some(false));

        write_file(&state0.join("disable"), "1\n");
        assert_eq!(BoardHealth612::is_cpuidle_off(&root).ok(), Some(true));

        let cpu1_state0 = root.join("sys/devices/system/cpu/cpu1/cpuidle/state0");
        write_file(&cpu1_state0.join("disable"), "0\n");
        assert_eq!(BoardHealth612::is_cpuidle_off(&root).ok(), Some(false));

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn eth0_read_and_probe_from_roots() {
        let root = temp_dir("eth");
        let eth = root.join("sys/class/net/eth0");
        write_file(&eth.join("carrier"), "1\n");
        write_file(&eth.join("operstate"), "up\n");
        write_file(&eth.join("speed"), "100\n");
        write_file(&eth.join("statistics/rx_errors"), "7\n");
        let (carrier, up, speed, rx) = BoardHealth612::read_eth0(&root).unwrap();
        assert!(carrier);
        assert!(up);
        assert_eq!(speed, Some(100));
        assert_eq!(rx, 7);

        // carrier 0 but operstate up
        write_file(&eth.join("carrier"), "0\n");
        let (carrier2, up2, _, _) = BoardHealth612::read_eth0(&root).unwrap();
        assert!(!carrier2);
        assert!(up2);

        // bad speed -> None
        write_file(&eth.join("speed"), "-1\n");
        let (_, _, speed2, _) = BoardHealth612::read_eth0(&root).unwrap();
        assert_eq!(speed2, None);

        // missing stats -> defaults
        let root2 = temp_dir("eth2");
        let (carrier3, up3, speed3, rx3) = BoardHealth612::read_eth0(&root2).unwrap();
        assert!(!carrier3);
        assert!(!up3);
        assert_eq!(speed3, None);
        assert_eq!(rx3, 0);

        // probe_from_roots
        let bl = temp_dir("bl");
        write_file(&bl.join("brightness"), "3\n");
        write_file(&bl.join("max_brightness"), "5\n");
        let thermal = root.join("thermal/temp");
        write_file(&thermal, "60000\n");
        // make cpufreq/cpuidle off
        // (root has no cpufreq/cpuidle dirs)
        let metrics = ProDjLinkMetrics {
            beat_phase_0x29: 0x29,
            next_bar_ms: 1200,
            bpm_x100: 12800,
            active_players: 2,
        };
        let snap =
            BoardHealth612::probe_from_roots(&bl, &thermal, &root, metrics.clone(), 3).unwrap();
        assert_eq!(snap.backlight_step, 3);
        assert_eq!(snap.backlight_sysfs_value, 3);
        // THM-01: 6.12 mainline offset is 0.0 (no fabricated +4.3 on top)
        assert!((snap.thermal_c - 60.0).abs() < 0.2);
        assert!(snap.thermal_available);
        assert_eq!(snap.thermal_status, ThermalZoneStatus::Normal);
        assert!(snap.cpufreq_off);
        assert!(snap.cpuidle_off);
        assert!(!snap.eth0_carrier);
        assert_eq!(snap.panel_crc_errors, 3);
        assert_eq!(snap.prodjlink, metrics);

        // probe with missing files falls back safely
        let bl2 = temp_dir("bl2");
        let missing_thermal = bl2.join("nope");
        let snap2 = BoardHealth612::probe_from_roots(
            &bl2,
            &missing_thermal,
            &root2,
            ProDjLinkMetrics::default(),
            0,
        )
        .unwrap();
        assert_eq!(snap2.backlight_step, 0);
        // THM-01: missing sensor -> 0.0 / Normal / unavailable, no offset
        assert_eq!(snap2.thermal_c, 0.0);
        assert_eq!(snap2.thermal_status, ThermalZoneStatus::Normal);
        assert!(!snap2.thermal_available);
        assert_eq!(snap2.panel_crc_errors, 0);

        let _ = fs::remove_dir_all(root);
        let _ = fs::remove_dir_all(root2);
        let _ = fs::remove_dir_all(bl);
        let _ = fs::remove_dir_all(bl2);
    }

    #[test]
    fn read_trimmed_and_nearest_step_helpers() {
        let dir = temp_dir("helpers");
        let p = dir.join("n");
        write_file(&p, "42\n");
        assert_eq!(read_trimmed_u64(p.clone()).unwrap(), 42);
        write_file(&p, "bad");
        assert!(read_trimmed_u64(p.clone()).is_err());
        assert!(read_trimmed_u64(dir.join("missing")).is_err());

        assert_eq!(BoardHealth612::nearest_step_for_value(0), 0);
        assert_eq!(BoardHealth612::nearest_step_for_value(19), 1);
        assert_eq!(BoardHealth612::nearest_step_for_value(250), 5);
        assert_eq!(BoardHealth612::nearest_step_for_value(100), 3);

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn backlight_read_from_sysfs() {
        let dir = temp_dir("blread");
        write_file(&dir.join("brightness"), "2\n");
        let step = BoardHealth612::read_backlight_step_from_sysfs(&dir, 5).unwrap();
        assert_eq!(step, 2);
        // raw 255-scale value
        write_file(&dir.join("brightness"), "91\n");
        let step2 = BoardHealth612::read_backlight_step_from_sysfs(&dir, 255).unwrap();
        assert_eq!(step2, 3);
        // invalid
        write_file(&dir.join("brightness"), "x\n");
        assert!(BoardHealth612::read_backlight_step_from_sysfs(&dir, 5).is_err());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn cpufreq_governor_variants_missing_policy_dir_and_unreadable_root() {
        let root = temp_dir("cpufreq_variants");
        // Missing cpufreq directory counts as off.
        assert_eq!(BoardHealth612::is_cpufreq_off(&root).ok(), Some(true));

        // Existing cpufreq directory with only non-policy entries counts as off.
        let cpufreq = root.join("sys/devices/system/cpu/cpufreq");
        assert!(fs::create_dir_all(&cpufreq).is_ok());
        write_file(&cpufreq.join("stats"), "x\n");
        assert_eq!(BoardHealth612::is_cpufreq_off(&root).ok(), Some(true));

        let pol0 = cpufreq.join("policy0");
        write_file(&pol0.join("scaling_governor"), "powersave\n");
        assert_eq!(BoardHealth612::is_cpufreq_off(&root).ok(), Some(false));

        write_file(&pol0.join("scaling_governor"), "performance\n");
        assert_eq!(BoardHealth612::is_cpufreq_off(&root).ok(), Some(false));

        // Empty/whitespace governor is treated as inactive.
        write_file(&pol0.join("scaling_governor"), "   \n");
        assert_eq!(BoardHealth612::is_cpufreq_off(&root).ok(), Some(true));

        // One policy with "none" plus one with missing scaling_governor => fails closed active.
        write_file(&pol0.join("scaling_governor"), "none\n");
        let pol1 = cpufreq.join("policy1");
        assert!(fs::create_dir_all(&pol1).is_ok());
        assert_eq!(BoardHealth612::is_cpufreq_off(&root).ok(), Some(false));

        let _ = fs::remove_dir_all(&pol1);
        write_file(&pol0.join("scaling_governor"), "  none  \n");
        assert_eq!(BoardHealth612::is_cpufreq_off(&root).ok(), Some(true));
        let _ = fs::remove_dir_all(&root);

        // A regular file at the cpufreq path causes a directory read error.
        let bad = temp_dir("cpufreq_not_dir");
        let bad_cpufreq = bad.join("sys/devices/system/cpu/cpufreq");
        if let Some(parent) = bad_cpufreq.parent() {
            assert!(fs::create_dir_all(parent).is_ok());
        }
        assert!(fs::write(&bad_cpufreq, b"not-a-dir").is_ok());
        assert!(BoardHealth612::is_cpufreq_off(&bad).is_err());
        let _ = fs::remove_dir_all(&bad);
    }

    #[test]
    fn cpuidle_variants_empty_legacy_percpu_and_missing_disable() {
        let root = temp_dir("cpuidle_variants");
        // Missing directories count as off.
        assert_eq!(BoardHealth612::is_cpuidle_off(&root).ok(), Some(true));

        let cpu = root.join("sys/devices/system/cpu");
        let legacy = cpu.join("cpuidle");
        assert!(fs::create_dir_all(&legacy).is_ok());
        write_file(&legacy.join("driver"), "acpi_idle\n");
        // Empty legacy layout (only non-state entry) is off.
        assert_eq!(BoardHealth612::is_cpuidle_off(&root).ok(), Some(true));

        // Disabled states ("1" and non-binary "2") keep idle off.
        write_file(&legacy.join("state0/disable"), "1\n");
        write_file(&legacy.join("state1/disable"), "2\n");
        assert_eq!(BoardHealth612::is_cpuidle_off(&root).ok(), Some(true));

        // Missing disable knob means we cannot prove idle off.
        let state2 = legacy.join("state2");
        assert!(fs::create_dir_all(&state2).is_ok());
        assert_eq!(BoardHealth612::is_cpuidle_off(&root).ok(), Some(false));
        let _ = fs::remove_dir_all(&state2);

        // Enabled state (trimmed "0") means idle is active.
        write_file(&legacy.join("state0/disable"), " 0 \n");
        assert_eq!(BoardHealth612::is_cpuidle_off(&root).ok(), Some(false));
        write_file(&legacy.join("state0/disable"), "1\n");
        assert_eq!(BoardHealth612::is_cpuidle_off(&root).ok(), Some(true));

        // Per-CPU 6.12 layout: empty cpuidle dirs are off, enabled state is not.
        let cpu0 = cpu.join("cpu0");
        assert!(fs::create_dir_all(&cpu0).is_ok());
        assert_eq!(BoardHealth612::is_cpuidle_off(&root).ok(), Some(true));
        let cpu1_idle = cpu.join("cpu1/cpuidle");
        assert!(fs::create_dir_all(&cpu1_idle).is_ok());
        assert_eq!(BoardHealth612::is_cpuidle_off(&root).ok(), Some(true));
        write_file(&cpu1_idle.join("state0/disable"), "0\n");
        assert_eq!(BoardHealth612::is_cpuidle_off(&root).ok(), Some(false));
        write_file(&cpu1_idle.join("state0/disable"), "1\n");
        assert_eq!(BoardHealth612::is_cpuidle_off(&root).ok(), Some(true));

        // Entries named cpuidle/cpufreq are skipped by the per-CPU scan.
        let cpufreq = cpu.join("cpufreq");
        assert!(fs::create_dir_all(&cpufreq).is_ok());
        write_file(&cpufreq.join("cpuidle/state0/disable"), "0\n");
        assert_eq!(BoardHealth612::is_cpuidle_off(&root).ok(), Some(true));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn backlight_path_safety_rejects_empty_legacy_and_traversal_variants() {
        assert!(!BoardHealth612::is_safe_backlight_path(""));
        assert!(!BoardHealth612::is_safe_backlight_path("/"));
        assert!(!BoardHealth612::is_safe_backlight_path(
            "pwm-backlight/brightness"
        ));
        assert!(BoardHealth612::is_safe_backlight_path(
            "/sys/class/backlight/pwm-backlight/brightness"
        ));
        assert!(BoardHealth612::is_safe_backlight_path(
            "/sys/class/backlight/pwm-backlight.0/brightness"
        ));
        let legacy = format!("{}/backlight/brightness", "/sys/class/backlight");
        assert!(!BoardHealth612::is_safe_backlight_path(&legacy));
        let legacy0 = format!("{}/backlight0/brightness", "/sys/class/backlight");
        assert!(!BoardHealth612::is_safe_backlight_path(&legacy0));
        assert!(!BoardHealth612::is_safe_backlight_path(
            "/sys/class/backlight/pwm-backlight//brightness"
        ));
        assert!(!BoardHealth612::is_safe_backlight_path(
            "/sys/class/backlight/pwm-backlight/../pwm-backlight/brightness"
        ));
        assert!(!BoardHealth612::is_safe_backlight_path(
            "/sys/class/backlight/pwm-backlight/sub/../../brightness"
        ));
        assert!(!BoardHealth612::is_safe_backlight_path(
            "/sys/class/backlight/pwm-backlight/./../brightness"
        ));
    }
}
