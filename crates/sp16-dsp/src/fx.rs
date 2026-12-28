//! Unified `#![no_std]` Zero-Allocation Stock & Flagship FX Architecture (`TailState`,
//! `StockFxKind`, `FxParams`, `FxProcessor`, `StockFxInstance`) with 14 inline processors:
//! - Upgraded Core 7: `StockFilterFx` (12/24 dB ZDF + clickless smoothing),
//!   `StockDelayFx` (4,000 ms `DelayBuffer` + tempo sync + Digital 16 ms xfade + Tape glide),
//!   `StockReverbFx` (8-line Walsh-Hadamard FDN + 4 stereo allpass + Jot T60 + 4-LFO + size glide + pre-delay),
//!   `StockDriveFx`, `StockBitcrusherFx` (Pre/Post resonant SVF + preamp drive),
//!   `StockChorusFx`, `StockStereoWidthFx`
//! - 7 New Flagship FX: `FlangerFx`, `PhaserFx`, `VintagePitchFx`, `AutoFilterFx`,
//!   `MasterLimiterFx`, `BeatRepeatFx`, `UtilityFx`
//! - Real-time per-FX visual telemetry (`FxVisualSnapshot`).

use sp16_core::{FxSlotId, FxSlotTarget, RackId, TrackId};

pub use crate::flagship_fx::{
    AutoFilterFx, BeatRepeatFx, FlangerFx, MasterLimiterFx, PhaserFx, UtilityFx, VintagePitchFx,
    BEAT_REPEAT_INLINE_MAX_SLICE, BEAT_REPEAT_RING_LEN, FLANGER_RING_LEN,
    LIMITER_LOOKAHEAD_SAMPLES, LIMITER_RING_LEN, PHASER_STAGES, VINTAGE_PITCH_RING_LEN,
};
pub use crate::fx_visual::{
    DelayBuffer, DelayMode, FilterSlope, FxVisualSnapshot, TempoDivision, DELAY_4S_LEN,
    DELAY_DIGITAL_XFADE_SAMPLES, DELAY_MAX_MS, FX_VISUAL_BINS, FX_VISUAL_CURVE_POINTS,
};

use crate::fx_visual::{eval_reverb_decay_32, eval_svf_curve_64, read_ring_frac, walsh_hadamard_8};
use crate::lfo::{Lfo, LfoShape};
use crate::math::{
    abs_f32, clamp_f32, clamp_unit, equal_power_gains, exp2_f32, floor_f32, map_exp_freq,
    one_pole_coeff, scrub_f32, scrub_stereo_block, sin_f32, sqrt_f32, tanh_approx_f32, TAU,
};
use crate::svf::{SvfFilter, SvfMode};
use crate::{peak_abs, BLOCK_FRAMES, SAMPLE_RATE_F32};

/// Linear silence floor corresponding to `-96 dBFS` (`10^(-96/20)`).
pub const SILENCE_THRESHOLD_LINEAR: f32 = 1.584_893e-5;

/// Fixed stereo delay ring buffer size (`16,384` samples ~= `371.5 ms` @ `44.1 kHz`, power of two).
pub const DELAY_RING_LEN: usize = 16_384;
const DELAY_RING_MASK: usize = DELAY_RING_LEN - 1;

/// Fixed stereo chorus modulated delay buffer size (`2,048` samples ~= `46.4 ms` @ `44.1 kHz`).
pub const CHORUS_RING_LEN: usize = 2_048;
const CHORUS_RING_MASK: usize = CHORUS_RING_LEN - 1;

/// Pre-delay buffer length for [`StockReverbFx`] (`2,205` samples = `50 ms` @ `44.1 kHz`).
pub const STOCK_REVERB_PREDELAY_LEN: usize = 2_205;

// 4 mutually prime stereo allpass diffuser lengths + 8 mutually prime Walsh-Hadamard FDN lines.
const REV_AP1_LEN: usize = 149;
const REV_AP2_LEN: usize = 211;
const REV_AP3_LEN: usize = 337;
const REV_AP4_LEN: usize = 467;

const REV_FDN_LEN: [usize; 8] = [1_181, 1_399, 1_657, 1_973, 2_339, 2_777, 3_299, 3_911];

/// FX-owned tail/sleep lifecycle enabling `ActiveTrackFxPool` and the Muted-Rack Zero-Cost Gate
/// to skip DSP math cleanly on silent channels.
#[derive(Copy, Clone, Eq, PartialEq, Debug, Default)]
pub enum TailState {
    #[default]
    Sleeping,
    Active,
    TailRemaining(u32),
}

impl TailState {
    #[inline]
    pub const fn is_sleeping(self) -> bool {
        matches!(self, Self::Sleeping)
    }

    #[inline]
    pub const fn is_active(self) -> bool {
        matches!(self, Self::Active)
    }

    /// Advance a `TailRemaining` counter by `frames`, transitioning to `Sleeping` at zero.
    #[inline]
    pub const fn advance(self, frames: u32) -> Self {
        match self {
            Self::Sleeping => Self::Sleeping,
            Self::Active => Self::Active,
            Self::TailRemaining(rem) => {
                let left = rem.saturating_sub(frames);
                if left == 0 {
                    Self::Sleeping
                } else {
                    Self::TailRemaining(left)
                }
            }
        }
    }
}

/// Canonical Stock + Flagship FX catalog (`FxPickerSheet [STOCK]`).
#[repr(u8)]
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum StockFxKind {
    Filter = 0,
    Delay = 1,
    Reverb = 2,
    Drive = 3,
    Bitcrusher = 4,
    Chorus = 5,
    StereoWidth = 6,
    Flanger = 7,
    Phaser = 8,
    VintagePitch = 9,
    AutoFilter = 10,
    MasterLimiter = 11,
    BeatRepeat = 12,
    Utility = 13,
}

impl StockFxKind {
    /// All 14 Stock + Flagship FX kinds in catalog order.
    pub const ALL: [Self; 14] = [
        Self::Filter,
        Self::Delay,
        Self::Reverb,
        Self::Drive,
        Self::Bitcrusher,
        Self::Chorus,
        Self::StereoWidth,
        Self::Flanger,
        Self::Phaser,
        Self::VintagePitch,
        Self::AutoFilter,
        Self::MasterLimiter,
        Self::BeatRepeat,
        Self::Utility,
    ];
}

/// Normalized `[0.0..=1.0]` parameter block mapping directly to hardware encoders `K1..K6`.
#[derive(Copy, Clone, PartialEq, Debug)]
pub struct FxParams(pub [f32; 6]);

impl FxParams {
    #[inline]
    pub const fn new(values: [f32; 6]) -> Self {
        Self(values)
    }

    /// Sanitize and clamp all 6 parameters strictly into `[0.0, 1.0]` (NaN -> `0.0`).
    #[inline]
    pub fn normalized(values: [f32; 6]) -> Self {
        Self([
            clamp_unit(values[0]),
            clamp_unit(values[1]),
            clamp_unit(values[2]),
            clamp_unit(values[3]),
            clamp_unit(values[4]),
            clamp_unit(values[5]),
        ])
    }

    /// Read parameter `idx` (`0..6`), returning `0.0` if out of bounds, always clamped `[0.0, 1.0]`.
    #[inline]
    pub fn get(&self, idx: usize) -> f32 {
        if idx < 6 {
            clamp_unit(self.0[idx])
        } else {
            0.0
        }
    }

    /// Write parameter `idx` (`0..6`), clamped to `[0.0, 1.0]`.
    #[inline]
    pub fn set(&mut self, idx: usize, value: f32) {
        if idx < 6 {
            self.0[idx] = clamp_unit(value);
        }
    }

    #[inline]
    pub const fn as_array(&self) -> &[f32; 6] {
        &self.0
    }
}

impl Default for FxParams {
    fn default() -> Self {
        Self([0.5, 0.25, 0.0, 0.0, 0.5, 1.0])
    }
}

impl From<[f32; 6]> for FxParams {
    #[inline]
    fn from(values: [f32; 6]) -> Self {
        Self::normalized(values)
    }
}

/// Type-safe binding of an FX processor slot to a `sp16_core::FxSlotTarget` address.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub struct FxSlotBinding {
    pub target: FxSlotTarget,
    pub kind: StockFxKind,
    pub bypassed: bool,
}

impl FxSlotBinding {
    #[inline]
    pub const fn track_slot(
        rack: RackId,
        track: TrackId,
        slot: FxSlotId,
        kind: StockFxKind,
    ) -> Self {
        Self {
            target: FxSlotTarget::Track { rack, track, slot },
            kind,
            bypassed: false,
        }
    }

    #[inline]
    pub const fn new(target: FxSlotTarget, kind: StockFxKind) -> Self {
        Self {
            target,
            kind,
            bypassed: false,
        }
    }
}

/// Unified real-time stereo block FX processor contract (`64`-frame blocks, zero heap allocs).
pub trait FxProcessor {
    fn process_block(&mut self, left: &mut [f32; BLOCK_FRAMES], right: &mut [f32; BLOCK_FRAMES]);
    fn tail_state(&self) -> TailState;
    fn set_params(&mut self, p: FxParams);
    fn reset(&mut self);
}

#[inline]
fn stereo_peak(left: &[f32; BLOCK_FRAMES], right: &[f32; BLOCK_FRAMES]) -> f32 {
    let pl = peak_abs(left);
    let pr = peak_abs(right);
    if pl >= pr {
        pl
    } else {
        pr
    }
}

#[inline]
fn sanitize_sample_rate(sample_rate: f32) -> f32 {
    if sample_rate >= 1_000.0 && sample_rate.is_finite() {
        sample_rate
    } else {
        SAMPLE_RATE_F32
    }
}

// ============================================================================
// 1. StockFilterFx (Stereo 12/24 dB Cytomic ZDF SVF + Clickless Smoothing)
// ============================================================================

/// Stereo 12 dB & 24 dB/oct Cytomic ZDF SVF FX with clickless cutoff/resonance smoothing
/// and 64-sample equal-power mode crossfade.
///
/// `FxParams`: `K1` Cutoff, `K2` Resonance, `K3` Mode (`LP`/`HP`/`BP`/`Notch`),
/// `K4` Drive, `K5` Stereo Spread, `K6` Wet Mix.
#[derive(Copy, Clone, Debug)]
pub struct StockFilterFx {
    sample_rate: f32,
    left_svf: SvfFilter,
    right_svf: SvfFilter,
    left_svf2: SvfFilter,
    right_svf2: SvfFilter,
    // Secondary SVFs used during 64-sample clickless mode/slope crossfade
    xfade_l: SvfFilter,
    xfade_r: SvfFilter,
    xfade_l2: SvfFilter,
    xfade_r2: SvfFilter,
    xfade_is_cascade: bool,
    xfade_rem: u8,
    mode: SvfMode,
    slope: FilterSlope,
    params: FxParams,
    target_cutoff_hz: f32,
    cur_cutoff_hz: f32,
    target_res: f32,
    cur_res: f32,
    spread_oct: f32,
    smooth_coeff: f32,
    drive: f32,
    mix: f32,
    tail_state: TailState,
    tail_budget_samples: u32,
}

impl StockFilterFx {
    pub fn new(sample_rate: f32) -> Self {
        let sr = sanitize_sample_rate(sample_rate);
        let mut fx = Self {
            sample_rate: sr,
            left_svf: SvfFilter::new(sr),
            right_svf: SvfFilter::new(sr),
            left_svf2: SvfFilter::new(sr),
            right_svf2: SvfFilter::new(sr),
            xfade_l: SvfFilter::new(sr),
            xfade_r: SvfFilter::new(sr),
            xfade_l2: SvfFilter::new(sr),
            xfade_r2: SvfFilter::new(sr),
            xfade_is_cascade: false,
            xfade_rem: 0,
            mode: SvfMode::LowPass,
            slope: FilterSlope::Slope12Db,
            params: FxParams([0.75, 0.15, 0.0, 0.0, 0.5, 1.0]),
            target_cutoff_hz: 3_500.0,
            cur_cutoff_hz: 3_500.0,
            target_res: 0.15,
            cur_res: 0.15,
            spread_oct: 0.0,
            smooth_coeff: one_pole_coeff(40.0, sr),
            drive: 1.0,
            mix: 1.0,
            tail_state: TailState::Sleeping,
            tail_budget_samples: 256,
        };
        fx.apply_params();
        fx.snap_smoothing();
        fx
    }

    pub fn new_44k1() -> Self {
        Self::new(SAMPLE_RATE_F32)
    }

    /// Select `12 dB/oct` (2-pole) or `24 dB/oct` (4-pole cascaded) filter slope.
    pub fn set_slope(&mut self, slope: FilterSlope) {
        if slope != self.slope {
            if !self.tail_state.is_sleeping() {
                self.xfade_l = self.left_svf;
                self.xfade_r = self.right_svf;
                self.xfade_l2 = self.left_svf2;
                self.xfade_r2 = self.right_svf2;
                self.xfade_is_cascade = self.slope == FilterSlope::Slope24Db;
                self.xfade_rem = BLOCK_FRAMES as u8;
            }
            self.slope = slope;
            self.sync_filter_coeffs(self.cur_cutoff_hz, self.cur_res);
        }
    }

    #[inline]
    pub const fn slope(&self) -> FilterSlope {
        self.slope
    }

    #[inline]
    pub const fn mode(&self) -> SvfMode {
        self.mode
    }

    #[inline]
    pub const fn cutoff_hz(&self) -> f32 {
        self.cur_cutoff_hz
    }

    pub fn visual_snapshot(&self) -> FxVisualSnapshot {
        let mut snap = FxVisualSnapshot::empty();
        snap.filter_cutoff_hz = self.cur_cutoff_hz;
        snap.filter_res = self.cur_res;
        snap.filter_slope_24db = self.slope == FilterSlope::Slope24Db;
        snap.filter_curve = eval_svf_curve_64(
            self.mode,
            self.cur_cutoff_hz,
            self.cur_res,
            self.slope,
            self.sample_rate,
        );
        snap
    }

    fn snap_smoothing(&mut self) {
        self.cur_cutoff_hz = self.target_cutoff_hz;
        self.cur_res = self.target_res;
        self.sync_filter_coeffs(self.cur_cutoff_hz, self.cur_res);
    }

    fn sync_filter_coeffs(&mut self, cutoff: f32, res: f32) {
        let left_fc = cutoff * exp2_f32(-self.spread_oct);
        let right_fc = cutoff * exp2_f32(self.spread_oct);
        let stage_res = if self.slope == FilterSlope::Slope24Db {
            clamp_f32(res * 0.85, 0.0, 0.92)
        } else {
            res
        };
        self.left_svf.set_params(self.mode, left_fc, stage_res);
        self.right_svf.set_params(self.mode, right_fc, stage_res);
        if self.slope == FilterSlope::Slope24Db {
            self.left_svf2.set_params(self.mode, left_fc, stage_res);
            self.right_svf2.set_params(self.mode, right_fc, stage_res);
        }
    }

    fn apply_params(&mut self) {
        self.target_cutoff_hz = map_exp_freq(self.params.get(0), 20.0, 20_000.0);
        self.target_res = clamp_f32(self.params.get(1) * 0.98, 0.0, 0.98);
        let mode_val = self.params.get(2);
        let new_mode = if mode_val < 0.25 {
            SvfMode::LowPass
        } else if mode_val < 0.5 {
            SvfMode::HighPass
        } else if mode_val < 0.75 {
            SvfMode::BandPass
        } else {
            SvfMode::Notch
        };

        if new_mode != self.mode {
            if !self.tail_state.is_sleeping() {
                self.xfade_l = self.left_svf;
                self.xfade_r = self.right_svf;
                self.xfade_l2 = self.left_svf2;
                self.xfade_r2 = self.right_svf2;
                self.xfade_is_cascade = self.slope == FilterSlope::Slope24Db;
                self.xfade_rem = BLOCK_FRAMES as u8;
            }
            self.mode = new_mode;
        }

        self.drive = 1.0 + self.params.get(3) * 3.0;
        self.spread_oct = (self.params.get(4) - 0.5) * 0.5;
        self.mix = self.params.get(5);

        if self.tail_state.is_sleeping() {
            self.snap_smoothing();
        }

        let res_factor = 1.0 / (1.0 - self.target_res).max(0.02);
        self.tail_budget_samples = ((res_factor * 96.0) as u32).clamp(128, 22_050);
    }
}

impl Default for StockFilterFx {
    fn default() -> Self {
        Self::new_44k1()
    }
}

impl FxProcessor for StockFilterFx {
    fn process_block(&mut self, left: &mut [f32; BLOCK_FRAMES], right: &mut [f32; BLOCK_FRAMES]) {
        let in_peak = stereo_peak(left, right);
        if in_peak < SILENCE_THRESHOLD_LINEAR && self.tail_state.is_sleeping() {
            let _ = scrub_stereo_block(left, right);
            return;
        }

        let wet = self.mix;
        let dry = 1.0 - wet;
        let drive = self.drive;
        let use_drive = drive > 1.001;
        let is_24db = self.slope == FilterSlope::Slope24Db;
        let sm = self.smooth_coeff;

        for i in 0..BLOCK_FRAMES {
            // Smooth cutoff & resonance continuously to eliminate zipper noise.
            let need_update = abs_f32(self.target_cutoff_hz - self.cur_cutoff_hz) > 0.1
                || abs_f32(self.target_res - self.cur_res) > 1.0e-4;
            if need_update {
                self.cur_cutoff_hz = scrub_f32(
                    self.cur_cutoff_hz + sm * (self.target_cutoff_hz - self.cur_cutoff_hz),
                );
                self.cur_res = scrub_f32(self.cur_res + sm * (self.target_res - self.cur_res));
                if (i & 3) == 0 {
                    self.sync_filter_coeffs(self.cur_cutoff_hz, self.cur_res);
                }
            }

            let dl = scrub_f32(left[i]);
            let dr = scrub_f32(right[i]);
            let in_l = if use_drive {
                tanh_approx_f32(dl * drive)
            } else {
                dl
            };
            let in_r = if use_drive {
                tanh_approx_f32(dr * drive)
            } else {
                dr
            };

            let mut fl = self.left_svf.process_sample(in_l);
            let mut fr = self.right_svf.process_sample(in_r);
            if is_24db {
                fl = self.left_svf2.process_sample(fl);
                fr = self.right_svf2.process_sample(fr);
            }

            if self.xfade_rem > 0 {
                let mut old_l = self.xfade_l.process_sample(in_l);
                let mut old_r = self.xfade_r.process_sample(in_r);
                if self.xfade_is_cascade {
                    old_l = self.xfade_l2.process_sample(old_l);
                    old_r = self.xfade_r2.process_sample(old_r);
                }
                let done = (BLOCK_FRAMES as u8).saturating_sub(self.xfade_rem);
                let t = ((done as f32) + 1.0) / (BLOCK_FRAMES as f32);
                let (g_old, g_new) = equal_power_gains(t);
                fl = scrub_f32(old_l * g_old + fl * g_new);
                fr = scrub_f32(old_r * g_old + fr * g_new);
                self.xfade_rem -= 1;
            }

            left[i] = (dl * dry) + (fl * wet);
            right[i] = (dr * dry) + (fr * wet);
        }

        let _ = scrub_stereo_block(left, right);
        let out_peak = stereo_peak(left, right);

        if in_peak >= SILENCE_THRESHOLD_LINEAR {
            self.tail_state = TailState::Active;
        } else {
            let current = match self.tail_state {
                TailState::Active => TailState::TailRemaining(self.tail_budget_samples),
                other => other,
            };
            let next = current.advance(BLOCK_FRAMES as u32);
            if next.is_sleeping() || out_peak < SILENCE_THRESHOLD_LINEAR {
                self.left_svf.reset();
                self.right_svf.reset();
                self.left_svf2.reset();
                self.right_svf2.reset();
                self.xfade_l.reset();
                self.xfade_r.reset();
                self.xfade_l2.reset();
                self.xfade_r2.reset();
                self.xfade_is_cascade = false;
                self.xfade_rem = 0;
                self.tail_state = TailState::Sleeping;
            } else {
                self.tail_state = next;
            }
        }
    }

    #[inline]
    fn tail_state(&self) -> TailState {
        self.tail_state
    }

    fn set_params(&mut self, p: FxParams) {
        self.params = FxParams::normalized(p.0);
        self.apply_params();
    }

    fn reset(&mut self) {
        self.left_svf.reset();
        self.right_svf.reset();
        self.left_svf2.reset();
        self.right_svf2.reset();
        self.xfade_l.reset();
        self.xfade_r.reset();
        self.xfade_l2.reset();
        self.xfade_r2.reset();
        self.xfade_is_cascade = false;
        self.xfade_rem = 0;
        self.tail_state = TailState::Sleeping;
        self.snap_smoothing();
    }
}

// ============================================================================
// 2. StockDelayFx (Up to 4,000 ms via DelayBuffer + Tempo Sync + Digital 16 ms Xfade + Tape Mode)
// ============================================================================

/// Stereo feedback delay with inline ring buffer (`371 ms`) AND external 4,000 ms [`DelayBuffer`]
/// support, tempo sync (`1/16..8 beats`), Digital 16 ms clickless crossfade, and Tape pitch-glide mode.
///
/// `FxParams`: `K1` Time, `K2` Feedback, `K3` Damping LP, `K4` Ping-Pong,
/// `K5` Stereo Offset, `K6` Wet Mix.
#[derive(Clone, Debug)]
pub struct StockDelayFx {
    sample_rate: f32,
    buf_l: [f32; DELAY_RING_LEN],
    buf_r: [f32; DELAY_RING_LEN],
    write_idx: usize,
    lp_l: f32,
    lp_r: f32,
    params: FxParams,
    mode: DelayMode,
    tempo_sync: bool,
    use_external_buffer_range: bool,
    bpm: f32,
    division: TempoDivision,
    explicit_delay_ms: Option<f32>,
    target_delay_l: f32,
    target_delay_r: f32,
    cur_delay_l: f32,
    cur_delay_r: f32,
    xfade_from_l: f32,
    xfade_from_r: f32,
    xfade_rem: u16,
    tape_glide_coeff: f32,
    tape_wow_phase: f32,
    feedback: f32,
    damp_coeff: f32,
    ping_pong: f32,
    mix: f32,
    tail_state: TailState,
    tail_budget_samples: u32,
}

impl StockDelayFx {
    pub fn new(sample_rate: f32) -> Self {
        let sr = sanitize_sample_rate(sample_rate);
        let mut fx = Self {
            sample_rate: sr,
            buf_l: [0.0; DELAY_RING_LEN],
            buf_r: [0.0; DELAY_RING_LEN],
            write_idx: 0,
            lp_l: 0.0,
            lp_r: 0.0,
            params: FxParams([0.35, 0.4, 0.65, 0.25, 0.1, 0.35]),
            mode: DelayMode::Digital,
            tempo_sync: false,
            use_external_buffer_range: false,
            bpm: 120.0,
            division: TempoDivision::EighthDotted,
            explicit_delay_ms: None,
            target_delay_l: 4_410.0,
            target_delay_r: 4_410.0,
            cur_delay_l: 4_410.0,
            cur_delay_r: 4_410.0,
            xfade_from_l: 4_410.0,
            xfade_from_r: 4_410.0,
            xfade_rem: 0,
            tape_glide_coeff: one_pole_coeff(6.0, sr),
            tape_wow_phase: 0.0,
            feedback: 0.4,
            damp_coeff: 0.5,
            ping_pong: 0.25,
            mix: 0.35,
            tail_state: TailState::Sleeping,
            tail_budget_samples: 44_100,
        };
        fx.apply_params();
        fx.cur_delay_l = fx.target_delay_l;
        fx.cur_delay_r = fx.target_delay_r;
        fx
    }

    pub fn new_44k1() -> Self {
        Self::new(SAMPLE_RATE_F32)
    }

    /// Select `DelayMode::Digital` (16 ms clickless crossfade) or `DelayMode::Tape` (moving-head glide).
    pub fn set_delay_mode(&mut self, mode: DelayMode) {
        if mode == self.mode {
            return;
        }
        if mode == DelayMode::Digital && self.mode == DelayMode::Tape {
            let mid_l = abs_f32(self.cur_delay_l - self.target_delay_l) > 0.5;
            let mid_r = abs_f32(self.cur_delay_r - self.target_delay_r) > 0.5;
            if mid_l || mid_r {
                if self.tail_state.is_sleeping() {
                    self.cur_delay_l = self.target_delay_l;
                    self.cur_delay_r = self.target_delay_r;
                    self.xfade_rem = 0;
                } else {
                    self.xfade_from_l = self.cur_delay_l;
                    self.xfade_from_r = self.cur_delay_r;
                    self.cur_delay_l = self.target_delay_l;
                    self.cur_delay_r = self.target_delay_r;
                    self.xfade_rem = DELAY_DIGITAL_XFADE_SAMPLES;
                }
            }
        }
        self.mode = mode;
    }

    #[inline]
    pub const fn delay_mode(&self) -> DelayMode {
        self.mode
    }

    /// Enable full `4,000 ms` (`DELAY_4S_LEN`) K1 delay-time range when an external
    /// [`DelayBuffer`] is attached.
    pub fn set_external_buffer_attached(&mut self, attached: bool) {
        if self.use_external_buffer_range != attached {
            self.use_external_buffer_range = attached;
            self.apply_params();
        }
    }

    #[inline]
    pub const fn is_external_buffer_attached(&self) -> bool {
        self.use_external_buffer_range
    }

    #[inline]
    pub const fn is_tempo_sync(&self) -> bool {
        self.tempo_sync
    }

    /// Enable or disable tempo sync (`1/16`..`8 beats`, `20..=300 BPM`).
    pub fn set_tempo_sync(&mut self, enabled: bool, bpm: f32, division: TempoDivision) {
        if !enabled && !self.tempo_sync {
            return;
        }
        self.tempo_sync = enabled;
        self.bpm = clamp_f32(bpm, 20.0, 300.0);
        self.division = division;
        self.explicit_delay_ms = None;
        self.apply_params();
    }

    /// Set delay time directly in milliseconds (`1.0..=4000.0 ms`, disables tempo sync).
    /// Full `4,000 ms` operates when called with [`Self::process_block_with_buffer`].
    pub fn set_delay_ms(&mut self, ms: f32) {
        self.tempo_sync = false;
        self.explicit_delay_ms = Some(clamp_f32(ms, 1.0, DELAY_MAX_MS));
        self.apply_params();
    }

    #[inline]
    pub fn target_delay_ms(&self) -> f32 {
        (self.target_delay_l * 1_000.0) / self.sample_rate
    }

    pub fn visual_snapshot(&self) -> FxVisualSnapshot {
        let mut snap = FxVisualSnapshot::empty();
        let ms_l = (self.cur_delay_l * 1_000.0) / self.sample_rate;
        let ms_r = (self.cur_delay_r * 1_000.0) / self.sample_rate;
        snap.delay_tap_ms = [ms_l, ms_r, ms_l * 2.0, ms_r * 2.0];
        snap.delay_tap_gain = [1.0, 1.0, self.feedback, self.feedback];
        snap.delay_feedback = self.feedback;
        snap.delay_is_tape = self.mode == DelayMode::Tape;
        snap
    }

    fn apply_params(&mut self) {
        let max_4s = (DELAY_4S_LEN - 4) as f32;
        let min_delay = (self.sample_rate * 0.001).clamp(1.0, max_4s);
        let base_delay = if let Some(ms) = self.explicit_delay_ms {
            (ms * 0.001 * self.sample_rate).clamp(min_delay, max_4s)
        } else if self.tempo_sync {
            self.division
                .to_samples(self.bpm, self.sample_rate)
                .clamp(min_delay, max_4s)
        } else {
            // Sweep full 4,000 ms when an external DelayBuffer is attached, otherwise inline ring.
            let max_knob = if self.use_external_buffer_range {
                max_4s
            } else {
                (DELAY_RING_LEN - 4) as f32
            };
            min_delay + self.params.get(0) * (max_knob - min_delay)
        };

        let offset_ratio = self.params.get(4) * 0.25;
        let new_l = clamp_f32(base_delay, 1.0, max_4s);
        let new_r = clamp_f32(base_delay * (1.0 - offset_ratio), 1.0, max_4s);

        // Trigger 16 ms equal-power crossfade on Digital delay time changes while active.
        let changed = abs_f32(new_l - self.target_delay_l) > 0.5
            || abs_f32(new_r - self.target_delay_r) > 0.5;
        if self.tail_state.is_sleeping() {
            self.cur_delay_l = new_l;
            self.cur_delay_r = new_r;
            self.xfade_rem = 0;
        } else if changed && self.mode == DelayMode::Digital {
            self.xfade_from_l = self.cur_delay_l;
            self.xfade_from_r = self.cur_delay_r;
            self.cur_delay_l = new_l;
            self.cur_delay_r = new_r;
            self.xfade_rem = DELAY_DIGITAL_XFADE_SAMPLES;
        }
        self.target_delay_l = new_l;
        self.target_delay_r = new_r;

        self.feedback = clamp_f32(self.params.get(1) * 0.92, 0.0, 0.92);
        let damp_hz = map_exp_freq(self.params.get(2), 500.0, 18_000.0);
        self.damp_coeff = one_pole_coeff(damp_hz, self.sample_rate);
        self.ping_pong = self.params.get(3);
        self.mix = self.params.get(5);

        let max_tap = self.target_delay_l.max(self.target_delay_r);
        let repeats = if self.feedback <= 0.01 {
            1.0
        } else {
            (11.5 / (1.0 - self.feedback)).clamp(1.0, 145.0)
        };
        self.tail_budget_samples = ((max_tap * repeats) as u32)
            .saturating_add(BLOCK_FRAMES as u32 * 2)
            .clamp(BLOCK_FRAMES as u32 * 2, 705_600);
    }

    #[inline]
    fn read_inline(buf: &[f32; DELAY_RING_LEN], write_idx: usize, delay_samples: f32) -> f32 {
        let clamped = clamp_f32(delay_samples, 1.0, (DELAY_RING_LEN - 3) as f32);
        let whole = floor_f32(clamped) as usize;
        let frac = clamped - (whole as f32);
        let idx0 = write_idx.wrapping_sub(whole) & DELAY_RING_MASK;
        let idx1 = write_idx.wrapping_sub(whole + 1) & DELAY_RING_MASK;
        let s0 = scrub_f32(buf[idx0]);
        let s1 = scrub_f32(buf[idx1]);
        scrub_f32(s0 + (s1 - s0) * frac)
    }

    /// Process a stereo block using an external 4,000 ms [`DelayBuffer`] (`176,640` stereo frames).
    /// Supports full `4,000 ms` delay @ `44.1 kHz`, tempo sync, Digital 16 ms xfade, and Tape mode.
    pub fn process_block_with_buffer(
        &mut self,
        left: &mut [f32; BLOCK_FRAMES],
        right: &mut [f32; BLOCK_FRAMES],
        ext_buf: &mut DelayBuffer,
    ) {
        if !self.use_external_buffer_range {
            self.set_external_buffer_attached(true);
        }
        let mut w = ext_buf.write_idx;
        self.process_block_with_slices(left, right, &mut ext_buf.buf_l, &mut ext_buf.buf_r, &mut w);
        ext_buf.write_idx = w;
    }

    /// Process a stereo block using caller-owned arbitrary-length ring slices (`buf_l`, `buf_r`),
    /// supporting up to `4,000 ms` (`176,400` frames @ `44.1 kHz`) with zero stack copies.
    pub fn process_block_with_slices(
        &mut self,
        left: &mut [f32; BLOCK_FRAMES],
        right: &mut [f32; BLOCK_FRAMES],
        buf_l: &mut [f32],
        buf_r: &mut [f32],
        write_idx: &mut usize,
    ) {
        let cap = buf_l.len().min(buf_r.len());
        if cap < 8 {
            return;
        }
        if cap >= DELAY_4S_LEN && !self.use_external_buffer_range {
            self.set_external_buffer_attached(true);
        }
        if *write_idx >= cap {
            *write_idx = 0;
        }
        let in_peak = stereo_peak(left, right);
        if in_peak < SILENCE_THRESHOLD_LINEAR && self.tail_state.is_sleeping() {
            let _ = scrub_stereo_block(left, right);
            return;
        }

        let fb = self.feedback;
        let pp = self.ping_pong;
        let straight = 1.0 - pp;
        let damp = self.damp_coeff;
        let wet = self.mix;
        let dry = 1.0 - wet;
        let is_tape = self.mode == DelayMode::Tape;
        let glide = self.tape_glide_coeff;
        let wow_inc = 0.65 / self.sample_rate;
        let max_d = (cap - 4) as f32;

        for i in 0..BLOCK_FRAMES {
            let in_l = scrub_f32(left[i]);
            let in_r = scrub_f32(right[i]);

            let (tap_l, tap_r) = if is_tape {
                self.cur_delay_l =
                    scrub_f32(self.cur_delay_l + glide * (self.target_delay_l - self.cur_delay_l));
                self.cur_delay_r =
                    scrub_f32(self.cur_delay_r + glide * (self.target_delay_r - self.cur_delay_r));
                self.tape_wow_phase += wow_inc;
                if self.tape_wow_phase >= 1.0 {
                    self.tape_wow_phase -= 1.0;
                }
                let wow = sin_f32(TAU * self.tape_wow_phase) * 3.5;
                let dl = clamp_f32(self.cur_delay_l + wow, 1.0, max_d);
                let dr = clamp_f32(self.cur_delay_r - wow, 1.0, max_d);
                (
                    read_ring_frac(&buf_l[..cap], *write_idx, dl),
                    read_ring_frac(&buf_r[..cap], *write_idx, dr),
                )
            } else if self.xfade_rem > 0 {
                let done = DELAY_DIGITAL_XFADE_SAMPLES.saturating_sub(self.xfade_rem);
                let t = ((done as f32) + 1.0) / (DELAY_DIGITAL_XFADE_SAMPLES as f32);
                let (g_old, g_new) = equal_power_gains(t);
                let old_l = read_ring_frac(
                    &buf_l[..cap],
                    *write_idx,
                    clamp_f32(self.xfade_from_l, 1.0, max_d),
                );
                let old_r = read_ring_frac(
                    &buf_r[..cap],
                    *write_idx,
                    clamp_f32(self.xfade_from_r, 1.0, max_d),
                );
                let new_l = read_ring_frac(
                    &buf_l[..cap],
                    *write_idx,
                    clamp_f32(self.cur_delay_l, 1.0, max_d),
                );
                let new_r = read_ring_frac(
                    &buf_r[..cap],
                    *write_idx,
                    clamp_f32(self.cur_delay_r, 1.0, max_d),
                );
                self.xfade_rem -= 1;
                (
                    scrub_f32(old_l * g_old + new_l * g_new),
                    scrub_f32(old_r * g_old + new_r * g_new),
                )
            } else {
                (
                    read_ring_frac(
                        &buf_l[..cap],
                        *write_idx,
                        clamp_f32(self.cur_delay_l, 1.0, max_d),
                    ),
                    read_ring_frac(
                        &buf_r[..cap],
                        *write_idx,
                        clamp_f32(self.cur_delay_r, 1.0, max_d),
                    ),
                )
            };

            self.lp_l = scrub_f32(self.lp_l + damp * (tap_l - self.lp_l));
            self.lp_r = scrub_f32(self.lp_r + damp * (tap_r - self.lp_r));

            let raw_fb_l = (self.lp_l * straight + self.lp_r * pp) * fb;
            let raw_fb_r = (self.lp_r * straight + self.lp_l * pp) * fb;
            let (fb_l, fb_r) = if is_tape {
                (
                    tanh_approx_f32(raw_fb_l * 1.25),
                    tanh_approx_f32(raw_fb_r * 1.25),
                )
            } else {
                (raw_fb_l, raw_fb_r)
            };

            buf_l[*write_idx] = scrub_f32(in_l + fb_l);
            buf_r[*write_idx] = scrub_f32(in_r + fb_r);
            *write_idx += 1;
            if *write_idx >= cap {
                *write_idx = 0;
            }
            left[i] = (in_l * dry) + (tap_l * wet);
            right[i] = (in_r * dry) + (tap_r * wet);
        }

        let _ = scrub_stereo_block(left, right);

        if in_peak >= SILENCE_THRESHOLD_LINEAR {
            self.tail_state = TailState::Active;
        } else {
            let current = match self.tail_state {
                TailState::Active => TailState::TailRemaining(self.tail_budget_samples),
                other => other,
            };
            let next = current.advance(BLOCK_FRAMES as u32);
            if next.is_sleeping() {
                buf_l[..cap].fill(0.0);
                buf_r[..cap].fill(0.0);
                *write_idx = 0;
                self.reset();
            } else {
                self.tail_state = next;
            }
        }
    }
}

impl Default for StockDelayFx {
    fn default() -> Self {
        Self::new_44k1()
    }
}

impl FxProcessor for StockDelayFx {
    fn process_block(&mut self, left: &mut [f32; BLOCK_FRAMES], right: &mut [f32; BLOCK_FRAMES]) {
        let in_peak = stereo_peak(left, right);
        if in_peak < SILENCE_THRESHOLD_LINEAR && self.tail_state.is_sleeping() {
            let _ = scrub_stereo_block(left, right);
            return;
        }

        let fb = self.feedback;
        let pp = self.ping_pong;
        let straight = 1.0 - pp;
        let damp = self.damp_coeff;
        let wet = self.mix;
        let dry = 1.0 - wet;
        let is_tape = self.mode == DelayMode::Tape;
        let glide = self.tape_glide_coeff;
        let wow_inc = 0.65 / self.sample_rate;
        let max_inline = (DELAY_RING_LEN - 4) as f32;

        for i in 0..BLOCK_FRAMES {
            let in_l = scrub_f32(left[i]);
            let in_r = scrub_f32(right[i]);

            let (tap_l, tap_r) = if is_tape {
                let tgt_l = self.target_delay_l.min(max_inline);
                let tgt_r = self.target_delay_r.min(max_inline);
                self.cur_delay_l = scrub_f32(self.cur_delay_l + glide * (tgt_l - self.cur_delay_l));
                self.cur_delay_r = scrub_f32(self.cur_delay_r + glide * (tgt_r - self.cur_delay_r));
                self.tape_wow_phase += wow_inc;
                if self.tape_wow_phase >= 1.0 {
                    self.tape_wow_phase -= 1.0;
                }
                let wow = sin_f32(TAU * self.tape_wow_phase) * 3.5;
                (
                    Self::read_inline(&self.buf_l, self.write_idx, self.cur_delay_l + wow),
                    Self::read_inline(&self.buf_r, self.write_idx, self.cur_delay_r - wow),
                )
            } else if self.xfade_rem > 0 {
                let done = DELAY_DIGITAL_XFADE_SAMPLES.saturating_sub(self.xfade_rem);
                let t = ((done as f32) + 1.0) / (DELAY_DIGITAL_XFADE_SAMPLES as f32);
                let (g_old, g_new) = equal_power_gains(t);
                let old_l = Self::read_inline(&self.buf_l, self.write_idx, self.xfade_from_l);
                let old_r = Self::read_inline(&self.buf_r, self.write_idx, self.xfade_from_r);
                let new_l = Self::read_inline(&self.buf_l, self.write_idx, self.cur_delay_l);
                let new_r = Self::read_inline(&self.buf_r, self.write_idx, self.cur_delay_r);
                self.xfade_rem -= 1;
                (
                    scrub_f32(old_l * g_old + new_l * g_new),
                    scrub_f32(old_r * g_old + new_r * g_new),
                )
            } else {
                (
                    Self::read_inline(&self.buf_l, self.write_idx, self.cur_delay_l),
                    Self::read_inline(&self.buf_r, self.write_idx, self.cur_delay_r),
                )
            };

            self.lp_l = scrub_f32(self.lp_l + damp * (tap_l - self.lp_l));
            self.lp_r = scrub_f32(self.lp_r + damp * (tap_r - self.lp_r));

            let raw_fb_l = (self.lp_l * straight + self.lp_r * pp) * fb;
            let raw_fb_r = (self.lp_r * straight + self.lp_l * pp) * fb;
            let (fb_l, fb_r) = if is_tape {
                (
                    tanh_approx_f32(raw_fb_l * 1.25),
                    tanh_approx_f32(raw_fb_r * 1.25),
                )
            } else {
                (raw_fb_l, raw_fb_r)
            };

            self.buf_l[self.write_idx] = scrub_f32(in_l + fb_l);
            self.buf_r[self.write_idx] = scrub_f32(in_r + fb_r);
            self.write_idx = (self.write_idx + 1) & DELAY_RING_MASK;

            left[i] = (in_l * dry) + (tap_l * wet);
            right[i] = (in_r * dry) + (tap_r * wet);
        }

        let _ = scrub_stereo_block(left, right);

        if in_peak >= SILENCE_THRESHOLD_LINEAR {
            self.tail_state = TailState::Active;
        } else {
            let current = match self.tail_state {
                TailState::Active => {
                    TailState::TailRemaining(self.tail_budget_samples.min(264_600))
                }
                other => other,
            };
            let next = current.advance(BLOCK_FRAMES as u32);
            if next.is_sleeping() {
                self.reset();
            } else {
                self.tail_state = next;
            }
        }
    }

    #[inline]
    fn tail_state(&self) -> TailState {
        self.tail_state
    }

    fn set_params(&mut self, p: FxParams) {
        let new_params = FxParams::normalized(p.0);
        if abs_f32(new_params.get(0) - self.params.get(0)) > 1.0e-6 {
            self.explicit_delay_ms = None;
        }
        self.params = new_params;
        self.apply_params();
    }

    fn reset(&mut self) {
        self.buf_l.fill(0.0);
        self.buf_r.fill(0.0);
        self.write_idx = 0;
        self.lp_l = 0.0;
        self.lp_r = 0.0;
        self.xfade_rem = 0;
        self.tape_wow_phase = 0.0;
        self.cur_delay_l = self.target_delay_l;
        self.cur_delay_r = self.target_delay_r;
        self.xfade_from_l = self.target_delay_l;
        self.xfade_from_r = self.target_delay_r;
        self.tail_state = TailState::Sleeping;
    }
}

// ============================================================================
// 3. StockReverbFx (8-Line Walsh-Hadamard FDN + 4 Stereo Allpass + Jot T60 + 4-LFO + Size Glide)
// ============================================================================

/// Zero-allocation 8-line Walsh-Hadamard FDN reverb with 4 stereo allpass diffusers,
/// Jot per-line T60 absorbent damping, 4-line LFO shimmer modulation, smooth room-size
/// interpolation glide, and pre-delay.
///
/// `FxParams`: `K1` Decay (RT60), `K2` Damping (HF T60), `K3` Room Size, `K4` Diffusion,
/// `K5` Stereo Width, `K6` Wet Mix.
#[derive(Clone, Debug)]
pub struct StockReverbFx {
    sample_rate: f32,
    pre_l: [f32; STOCK_REVERB_PREDELAY_LEN],
    pre_r: [f32; STOCK_REVERB_PREDELAY_LEN],
    pre_idx: usize,
    pre_delay_samples: usize,
    ap1_l: [f32; REV_AP1_LEN],
    ap1_r: [f32; REV_AP1_LEN],
    ap2_l: [f32; REV_AP2_LEN],
    ap2_r: [f32; REV_AP2_LEN],
    ap3_l: [f32; REV_AP3_LEN],
    ap3_r: [f32; REV_AP3_LEN],
    ap4_l: [f32; REV_AP4_LEN],
    ap4_r: [f32; REV_AP4_LEN],
    ap_idx: [usize; 4],
    fdn0: [f32; REV_FDN_LEN[0]],
    fdn1: [f32; REV_FDN_LEN[1]],
    fdn2: [f32; REV_FDN_LEN[2]],
    fdn3: [f32; REV_FDN_LEN[3]],
    fdn4: [f32; REV_FDN_LEN[4]],
    fdn5: [f32; REV_FDN_LEN[5]],
    fdn6: [f32; REV_FDN_LEN[6]],
    fdn7: [f32; REV_FDN_LEN[7]],
    fdn_idx: [usize; 8],
    lp_state: [f32; 8],
    // Jot per-line T60 absorbent filter gains & pole coefficients
    jot_g_dc: [f32; 8],
    jot_b: [f32; 8],
    // 4-line LFO modulation phases & rates
    lfo_phase: [f32; 4],
    lfo_inc: [f32; 4],
    lfo_depth: f32,
    params: FxParams,
    rt60_dc_s: f32,
    rt60_nyq_s: f32,
    target_size_scale: f32,
    cur_size_scale: f32,
    size_glide_coeff: f32,
    diffusion: f32,
    width: f32,
    mix: f32,
    tail_state: TailState,
    tail_budget_samples: u32,
}

impl StockReverbFx {
    pub fn new(sample_rate: f32) -> Self {
        let sr = sanitize_sample_rate(sample_rate);
        let mut fx = Self {
            sample_rate: sr,
            pre_l: [0.0; STOCK_REVERB_PREDELAY_LEN],
            pre_r: [0.0; STOCK_REVERB_PREDELAY_LEN],
            pre_idx: 0,
            pre_delay_samples: 0,
            ap1_l: [0.0; REV_AP1_LEN],
            ap1_r: [0.0; REV_AP1_LEN],
            ap2_l: [0.0; REV_AP2_LEN],
            ap2_r: [0.0; REV_AP2_LEN],
            ap3_l: [0.0; REV_AP3_LEN],
            ap3_r: [0.0; REV_AP3_LEN],
            ap4_l: [0.0; REV_AP4_LEN],
            ap4_r: [0.0; REV_AP4_LEN],
            ap_idx: [0; 4],
            fdn0: [0.0; REV_FDN_LEN[0]],
            fdn1: [0.0; REV_FDN_LEN[1]],
            fdn2: [0.0; REV_FDN_LEN[2]],
            fdn3: [0.0; REV_FDN_LEN[3]],
            fdn4: [0.0; REV_FDN_LEN[4]],
            fdn5: [0.0; REV_FDN_LEN[5]],
            fdn6: [0.0; REV_FDN_LEN[6]],
            fdn7: [0.0; REV_FDN_LEN[7]],
            fdn_idx: [0; 8],
            lp_state: [0.0; 8],
            jot_g_dc: [0.75; 8],
            jot_b: [0.25; 8],
            lfo_phase: [0.0, 0.25, 0.5, 0.75],
            lfo_inc: [0.31 / sr, 0.47 / sr, 0.63 / sr, 0.89 / sr],
            lfo_depth: 6.0,
            params: FxParams([0.55, 0.6, 0.75, 0.65, 0.8, 0.30]),
            rt60_dc_s: 2.0,
            rt60_nyq_s: 1.0,
            target_size_scale: 0.875,
            cur_size_scale: 0.875,
            size_glide_coeff: one_pole_coeff(8.0, sr),
            diffusion: 0.45,
            width: 0.8,
            mix: 0.30,
            tail_state: TailState::Sleeping,
            tail_budget_samples: 88_200,
        };
        fx.apply_params();
        fx.cur_size_scale = fx.target_size_scale;
        fx.update_jot_coeffs(fx.cur_size_scale);
        fx
    }

    pub fn new_44k1() -> Self {
        Self::new(SAMPLE_RATE_F32)
    }

    /// Configure pre-delay in milliseconds (`0.0..=50.0 ms`).
    pub fn set_predelay_ms(&mut self, ms: f32) {
        let clamped = clamp_f32(ms, 0.0, 50.0);
        self.pre_delay_samples =
            ((clamped * 0.001 * self.sample_rate) as usize).min(STOCK_REVERB_PREDELAY_LEN - 1);
    }

    /// Configure 4-line LFO modulation depth in samples (`0.0..=16.0`).
    pub fn set_mod_depth(&mut self, samples: f32) {
        self.lfo_depth = clamp_f32(samples, 0.0, 16.0);
    }

    pub fn visual_snapshot(&self) -> FxVisualSnapshot {
        let mut snap = FxVisualSnapshot::empty();
        let pre_ms = (self.pre_delay_samples as f32 * 1_000.0) / self.sample_rate;
        snap.reverb_predelay_ms = pre_ms;
        snap.reverb_rt60_s = self.rt60_dc_s;
        snap.reverb_decay_env = eval_reverb_decay_32(self.rt60_dc_s, pre_ms);
        snap.stereo_width = self.width;
        snap
    }

    /// Compute exact Jot per-line T60 absorbent filter gains (`g_dc`, `b`) for active `size_scale`.
    fn update_jot_coeffs(&mut self, size_scale: f32) {
        let sr = self.sample_rate;
        let t60_dc = self.rt60_dc_s.max(0.15);
        let t60_nyq = self.rt60_nyq_s.clamp(0.08, t60_dc);
        for k in 0..8 {
            let eff_len = ((REV_FDN_LEN[k] as f32) * size_scale).max(64.0);
            // 10^(-3 * L / (sr * T60)) = 2^(-9.965784 * L / (sr * T60))
            let g_dc = clamp_f32(exp2_f32(-9.965_784 * eff_len / (sr * t60_dc)), 0.05, 0.992);
            let g_nyq = clamp_f32(exp2_f32(-9.965_784 * eff_len / (sr * t60_nyq)), 0.02, g_dc);
            let r = (g_nyq / g_dc).clamp(0.05, 1.0);
            // Jot 1-pole absorbent pole: b = (1 - r) / (1 + r)
            let b = clamp_f32((1.0 - r) / (1.0 + r), 0.0, 0.92);
            self.jot_g_dc[k] = g_dc;
            self.jot_b[k] = b;
        }
    }

    fn apply_params(&mut self) {
        // K1: RT60 from 0.25 s .. 6.5 s exponentially
        self.rt60_dc_s = 0.25 * exp2_f32(self.params.get(0) * 4.7);
        // K2: Damping controls HF/DC RT60 ratio (0.0 = dark 0.15x, 1.0 = bright 0.95x)
        let hf_ratio = 0.15 + self.params.get(1) * 0.80;
        self.rt60_nyq_s = (self.rt60_dc_s * hf_ratio).max(0.08);
        self.target_size_scale = clamp_f32(0.45 + self.params.get(2) * 0.52, 0.45, 0.97);
        self.diffusion = clamp_f32(self.params.get(3) * 0.68, 0.0, 0.68);
        self.width = self.params.get(4);
        self.mix = self.params.get(5);

        if self.tail_state.is_sleeping() {
            self.cur_size_scale = self.target_size_scale;
        }
        self.update_jot_coeffs(self.cur_size_scale);

        // Tail budget tracks exact RT60 (~1.4 * RT60 reaches -84 dB, bounded <= 8s).
        let tail_s = (self.rt60_dc_s * 1.45).clamp(0.15, 7.5);
        self.tail_budget_samples = ((tail_s * self.sample_rate) as u32)
            .saturating_add(self.pre_delay_samples as u32)
            .clamp(4_096, 352_800);
    }

    #[inline]
    fn process_allpass<const N: usize>(buf: &mut [f32; N], idx: usize, input: f32, g: f32) -> f32 {
        let delayed = scrub_f32(buf[idx]);
        let v = scrub_f32(input + delayed * g);
        buf[idx] = v;
        scrub_f32(delayed - v * g)
    }

    #[inline]
    fn read_fdn_frac<const N: usize>(buf: &[f32; N], write_idx: usize, delay_samples: f32) -> f32 {
        read_ring_frac(buf, write_idx, delay_samples)
    }
}

impl Default for StockReverbFx {
    fn default() -> Self {
        Self::new_44k1()
    }
}

impl FxProcessor for StockReverbFx {
    fn process_block(&mut self, left: &mut [f32; BLOCK_FRAMES], right: &mut [f32; BLOCK_FRAMES]) {
        let in_peak = stereo_peak(left, right);
        if in_peak < SILENCE_THRESHOLD_LINEAR && self.tail_state.is_sleeping() {
            let _ = scrub_stereo_block(left, right);
            return;
        }

        let pre_d = self.pre_delay_samples;
        let diff = self.diffusion;
        let width = self.width;
        let wet = self.mix;
        let dry = 1.0 - wet;
        let mod_depth = self.lfo_depth;
        let glide = self.size_glide_coeff;

        for i in 0..BLOCK_FRAMES {
            // Smooth interpolated room-size glide
            if abs_f32(self.target_size_scale - self.cur_size_scale) > 1.0e-5 {
                self.cur_size_scale = scrub_f32(
                    self.cur_size_scale + glide * (self.target_size_scale - self.cur_size_scale),
                );
                if (i & 15) == 0 {
                    self.update_jot_coeffs(self.cur_size_scale);
                }
            }
            let size = self.cur_size_scale;

            let in_l = scrub_f32(left[i]);
            let in_r = scrub_f32(right[i]);

            // Optional pre-delay stage (ring always advances so enabling later never replays stale audio).
            let r_idx = if self.pre_idx >= pre_d {
                self.pre_idx - pre_d
            } else {
                self.pre_idx + STOCK_REVERB_PREDELAY_LEN - pre_d
            };
            let (p_l, p_r) = if pre_d == 0 {
                (in_l, in_r)
            } else {
                (scrub_f32(self.pre_l[r_idx]), scrub_f32(self.pre_r[r_idx]))
            };
            self.pre_l[self.pre_idx] = in_l;
            self.pre_r[self.pre_idx] = in_r;
            self.pre_idx += 1;
            if self.pre_idx >= STOCK_REVERB_PREDELAY_LEN {
                self.pre_idx = 0;
            }

            // 4-stage cascaded stereo Schroeder allpass diffusers
            let d1_l = Self::process_allpass(&mut self.ap1_l, self.ap_idx[0], p_l, diff);
            let d1_r = Self::process_allpass(&mut self.ap1_r, self.ap_idx[0], p_r, diff);
            self.ap_idx[0] += 1;
            if self.ap_idx[0] >= REV_AP1_LEN {
                self.ap_idx[0] = 0;
            }

            let d2_l = Self::process_allpass(&mut self.ap2_l, self.ap_idx[1], d1_l, diff * 0.90);
            let d2_r = Self::process_allpass(&mut self.ap2_r, self.ap_idx[1], d1_r, diff * 0.90);
            self.ap_idx[1] += 1;
            if self.ap_idx[1] >= REV_AP2_LEN {
                self.ap_idx[1] = 0;
            }

            let d3_l = Self::process_allpass(&mut self.ap3_l, self.ap_idx[2], d2_l, diff * 0.80);
            let d3_r = Self::process_allpass(&mut self.ap3_r, self.ap_idx[2], d2_r, diff * 0.80);
            self.ap_idx[2] += 1;
            if self.ap_idx[2] >= REV_AP3_LEN {
                self.ap_idx[2] = 0;
            }

            let d4_l = Self::process_allpass(&mut self.ap4_l, self.ap_idx[3], d3_l, diff * 0.70);
            let d4_r = Self::process_allpass(&mut self.ap4_r, self.ap_idx[3], d3_r, diff * 0.70);
            self.ap_idx[3] += 1;
            if self.ap_idx[3] >= REV_AP4_LEN {
                self.ap_idx[3] = 0;
            }

            // Advance 4 incommensurate LFOs for shimmer-free FDN line modulation
            let mut m = [0.0_f32; 4];
            for ch in 0..4 {
                m[ch] = sin_f32(TAU * self.lfo_phase[ch]) * mod_depth;
                self.lfo_phase[ch] += self.lfo_inc[ch];
                if self.lfo_phase[ch] >= 1.0 {
                    self.lfo_phase[ch] -= 1.0;
                }
            }

            // Read 8 mutually prime FDN lines (lines 0..4 LFO-modulated, all size-glided)
            let mut taps = [
                Self::read_fdn_frac(
                    &self.fdn0,
                    self.fdn_idx[0],
                    (REV_FDN_LEN[0] as f32) * size + m[0],
                ),
                Self::read_fdn_frac(
                    &self.fdn1,
                    self.fdn_idx[1],
                    (REV_FDN_LEN[1] as f32) * size + m[1],
                ),
                Self::read_fdn_frac(
                    &self.fdn2,
                    self.fdn_idx[2],
                    (REV_FDN_LEN[2] as f32) * size + m[2],
                ),
                Self::read_fdn_frac(
                    &self.fdn3,
                    self.fdn_idx[3],
                    (REV_FDN_LEN[3] as f32) * size + m[3],
                ),
                Self::read_fdn_frac(&self.fdn4, self.fdn_idx[4], (REV_FDN_LEN[4] as f32) * size),
                Self::read_fdn_frac(&self.fdn5, self.fdn_idx[5], (REV_FDN_LEN[5] as f32) * size),
                Self::read_fdn_frac(&self.fdn6, self.fdn_idx[6], (REV_FDN_LEN[6] as f32) * size),
                Self::read_fdn_frac(&self.fdn7, self.fdn_idx[7], (REV_FDN_LEN[7] as f32) * size),
            ];

            // Jot per-line T60 absorbent filter: y = g_dc * ((1 - b)*x + b*y_prev)
            let mut fb_vec = [0.0_f32; 8];
            for k in 0..8 {
                let b = self.jot_b[k];
                let lp = scrub_f32((1.0 - b) * taps[k] + b * self.lp_state[k]);
                self.lp_state[k] = lp;
                fb_vec[k] = scrub_f32(lp * self.jot_g_dc[k]);
            }

            // Orthogonal 8-line Walsh-Hadamard mixing matrix (H_8 / sqrt(8))
            walsh_hadamard_8(&mut fb_vec);

            // Balanced stereo injection across all 8 FDN lines
            let inj_l = d4_l * 0.353_553_38;
            let inj_r = d4_r * 0.353_553_38;
            self.fdn0[self.fdn_idx[0]] = scrub_f32(fb_vec[0] + inj_l);
            self.fdn1[self.fdn_idx[1]] = scrub_f32(fb_vec[1] + inj_r);
            self.fdn2[self.fdn_idx[2]] = scrub_f32(fb_vec[2] + inj_l);
            self.fdn3[self.fdn_idx[3]] = scrub_f32(fb_vec[3] - inj_r);
            self.fdn4[self.fdn_idx[4]] = scrub_f32(fb_vec[4] - inj_l);
            self.fdn5[self.fdn_idx[5]] = scrub_f32(fb_vec[5] + inj_r);
            self.fdn6[self.fdn_idx[6]] = scrub_f32(fb_vec[6] + inj_l);
            self.fdn7[self.fdn_idx[7]] = scrub_f32(fb_vec[7] - inj_r);

            for k in 0..8 {
                self.fdn_idx[k] += 1;
                if self.fdn_idx[k] >= REV_FDN_LEN[k] {
                    self.fdn_idx[k] = 0;
                }
            }

            // Decorrelated stereo tap summation with M/S width control
            let raw_l = (taps[0] + taps[2] - taps[4] + taps[6]) * 0.35;
            let raw_r = (taps[1] - taps[3] + taps[5] - taps[7]) * 0.35;
            taps[0] = raw_l;
            let mid = (taps[0] + raw_r) * 0.5;
            let side = (taps[0] - raw_r) * 0.5 * width;
            let wet_l = mid + side;
            let wet_r = mid - side;

            left[i] = (in_l * dry) + (wet_l * wet);
            right[i] = (in_r * dry) + (wet_r * wet);
        }

        let _ = scrub_stereo_block(left, right);

        if in_peak >= SILENCE_THRESHOLD_LINEAR {
            self.tail_state = TailState::Active;
        } else {
            let current = match self.tail_state {
                TailState::Active => TailState::TailRemaining(self.tail_budget_samples),
                other => other,
            };
            let next = current.advance(BLOCK_FRAMES as u32);
            if next.is_sleeping() {
                self.reset();
            } else {
                self.tail_state = next;
            }
        }
    }

    #[inline]
    fn tail_state(&self) -> TailState {
        self.tail_state
    }

    fn set_params(&mut self, p: FxParams) {
        self.params = FxParams::normalized(p.0);
        self.apply_params();
    }

    fn reset(&mut self) {
        self.pre_l.fill(0.0);
        self.pre_r.fill(0.0);
        self.pre_idx = 0;
        self.ap1_l.fill(0.0);
        self.ap1_r.fill(0.0);
        self.ap2_l.fill(0.0);
        self.ap2_r.fill(0.0);
        self.ap3_l.fill(0.0);
        self.ap3_r.fill(0.0);
        self.ap4_l.fill(0.0);
        self.ap4_r.fill(0.0);
        self.ap_idx = [0; 4];
        self.fdn0.fill(0.0);
        self.fdn1.fill(0.0);
        self.fdn2.fill(0.0);
        self.fdn3.fill(0.0);
        self.fdn4.fill(0.0);
        self.fdn5.fill(0.0);
        self.fdn6.fill(0.0);
        self.fdn7.fill(0.0);
        self.fdn_idx = [0; 8];
        self.lp_state = [0.0; 8];
        self.lfo_phase = [0.0, 0.25, 0.5, 0.75];
        self.cur_size_scale = self.target_size_scale;
        self.update_jot_coeffs(self.cur_size_scale);
        self.tail_state = TailState::Sleeping;
    }
}

// ============================================================================
// 4. StockDriveFx (Soft-Clip tanh Approx + Bias/DC-Block + Tone LP)
// ============================================================================

/// Soft-clipping overdrive/saturator (`K1` Drive, `K2` Tone LP, `K3` Asymmetric Bias,
/// `K4` Output Level, `K5` Pre-HPF, `K6` Wet Mix).
#[derive(Copy, Clone, Debug)]
pub struct StockDriveFx {
    sample_rate: f32,
    params: FxParams,
    drive: f32,
    tone_coeff: f32,
    bias: f32,
    bias_dc: f32,
    output_gain: f32,
    pre_hp_coeff: f32,
    mix: f32,
    pre_hp_l: f32,
    pre_hp_r: f32,
    tone_l: f32,
    tone_r: f32,
    tail_state: TailState,
}

impl StockDriveFx {
    pub fn new(sample_rate: f32) -> Self {
        let sr = sanitize_sample_rate(sample_rate);
        let mut fx = Self {
            sample_rate: sr,
            params: FxParams([0.35, 0.75, 0.0, 0.65, 0.0, 1.0]),
            drive: 4.0,
            tone_coeff: 0.7,
            bias: 0.0,
            bias_dc: 0.0,
            output_gain: 1.0,
            pre_hp_coeff: 0.0,
            mix: 1.0,
            pre_hp_l: 0.0,
            pre_hp_r: 0.0,
            tone_l: 0.0,
            tone_r: 0.0,
            tail_state: TailState::Sleeping,
        };
        fx.apply_params();
        fx
    }

    pub fn new_44k1() -> Self {
        Self::new(SAMPLE_RATE_F32)
    }

    pub fn visual_snapshot(&self) -> FxVisualSnapshot {
        let mut snap = FxVisualSnapshot::empty();
        let denom = (FX_VISUAL_BINS - 1) as f32;
        for (i, slot) in snap.comp_transfer.iter_mut().enumerate() {
            let x = -1.0 + 2.0 * ((i as f32) / denom);
            *slot = tanh_approx_f32(x * self.drive + self.bias) - self.bias_dc;
        }
        snap
    }

    fn apply_params(&mut self) {
        self.drive = 1.0 + self.params.get(0) * 19.0;
        let tone_hz = map_exp_freq(self.params.get(1), 600.0, 20_000.0);
        self.tone_coeff = one_pole_coeff(tone_hz, self.sample_rate);
        self.bias = self.params.get(2) * 0.4;
        self.bias_dc = tanh_approx_f32(self.bias);
        self.output_gain = self.params.get(3) * 1.5;
        let hp_norm = self.params.get(4);
        self.pre_hp_coeff = if hp_norm <= 0.001 {
            0.0
        } else {
            let hp_hz = map_exp_freq(hp_norm, 20.0, 500.0);
            one_pole_coeff(hp_hz, self.sample_rate)
        };
        self.mix = self.params.get(5);
    }
}

impl Default for StockDriveFx {
    fn default() -> Self {
        Self::new_44k1()
    }
}

impl FxProcessor for StockDriveFx {
    fn process_block(&mut self, left: &mut [f32; BLOCK_FRAMES], right: &mut [f32; BLOCK_FRAMES]) {
        let in_peak = stereo_peak(left, right);
        if in_peak < SILENCE_THRESHOLD_LINEAR && self.tail_state.is_sleeping() {
            let _ = scrub_stereo_block(left, right);
            return;
        }

        let drive = self.drive;
        let bias = self.bias;
        let bias_dc = self.bias_dc;
        let tone = self.tone_coeff;
        let hp = self.pre_hp_coeff;
        let out_gain = self.output_gain;
        let wet = self.mix;
        let dry = 1.0 - wet;

        for i in 0..BLOCK_FRAMES {
            let dl = scrub_f32(left[i]);
            let dr = scrub_f32(right[i]);

            let (xl, xr) = if hp > 0.0 {
                self.pre_hp_l = scrub_f32(self.pre_hp_l + hp * (dl - self.pre_hp_l));
                self.pre_hp_r = scrub_f32(self.pre_hp_r + hp * (dr - self.pre_hp_r));
                (dl - self.pre_hp_l, dr - self.pre_hp_r)
            } else {
                (dl, dr)
            };

            let sat_l = tanh_approx_f32(xl * drive + bias) - bias_dc;
            let sat_r = tanh_approx_f32(xr * drive + bias) - bias_dc;

            self.tone_l = scrub_f32(self.tone_l + tone * (sat_l - self.tone_l));
            self.tone_r = scrub_f32(self.tone_r + tone * (sat_r - self.tone_r));

            left[i] = (dl * dry) + (self.tone_l * out_gain * wet);
            right[i] = (dr * dry) + (self.tone_r * out_gain * wet);
        }

        let _ = scrub_stereo_block(left, right);
        let out_peak = stereo_peak(left, right);

        if in_peak >= SILENCE_THRESHOLD_LINEAR {
            self.tail_state = TailState::Active;
        } else if out_peak < SILENCE_THRESHOLD_LINEAR {
            self.pre_hp_l = 0.0;
            self.pre_hp_r = 0.0;
            self.tone_l = 0.0;
            self.tone_r = 0.0;
            self.tail_state = TailState::Sleeping;
        } else {
            let current = match self.tail_state {
                TailState::Active => TailState::TailRemaining(256),
                other => other,
            };
            let next = current.advance(BLOCK_FRAMES as u32);
            if next.is_sleeping() {
                self.reset();
            } else {
                self.tail_state = next;
            }
        }
    }

    #[inline]
    fn tail_state(&self) -> TailState {
        self.tail_state
    }

    fn set_params(&mut self, p: FxParams) {
        self.params = FxParams::normalized(p.0);
        self.apply_params();
    }

    fn reset(&mut self) {
        self.pre_hp_l = 0.0;
        self.pre_hp_r = 0.0;
        self.tone_l = 0.0;
        self.tone_r = 0.0;
        self.tail_state = TailState::Sleeping;
    }
}

// ============================================================================
// 5. StockBitcrusherFx (Pre/Post Resonant Multimode SVF + Preamp Drive + Crush)
// ============================================================================

/// Placement of the resonant multimode filter inside [`StockBitcrusherFx`].
#[repr(u8)]
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum CrusherFilterPos {
    #[default]
    Post = 0,
    Pre = 1,
}

/// Lo-fi bit-depth quantizer and sample-rate decimator with switchable Pre/Post
/// resonant multimode ZDF SVF and preamp drive.
///
/// `FxParams`: `K1` Bit Crush, `K2` Downsample, `K3` Dither, `K4` Filter Cutoff,
/// `K5` Output Level, `K6` Wet Mix.
#[derive(Copy, Clone, Debug)]
pub struct StockBitcrusherFx {
    sample_rate: f32,
    params: FxParams,
    quant_levels: f32,
    inv_quant_levels: f32,
    downsample_factor: f32,
    dither_amt: f32,
    preamp_drive: f32,
    filter_pos: CrusherFilterPos,
    filter_mode: SvfMode,
    filter_cutoff_hz: f32,
    filter_res: f32,
    svf_l: SvfFilter,
    svf_r: SvfFilter,
    output_gain: f32,
    mix: f32,
    hold_phase: f32,
    held_l: f32,
    held_r: f32,
    prng: u32,
    tail_state: TailState,
}

impl StockBitcrusherFx {
    pub fn new(sample_rate: f32) -> Self {
        let sr = sanitize_sample_rate(sample_rate);
        let mut fx = Self {
            sample_rate: sr,
            params: FxParams([0.4, 0.25, 0.0, 0.9, 0.67, 1.0]),
            quant_levels: 256.0,
            inv_quant_levels: 1.0 / 256.0,
            downsample_factor: 4.0,
            dither_amt: 0.0,
            preamp_drive: 1.0,
            filter_pos: CrusherFilterPos::Post,
            filter_mode: SvfMode::LowPass,
            filter_cutoff_hz: 18_000.0,
            filter_res: 0.0,
            svf_l: SvfFilter::new(sr),
            svf_r: SvfFilter::new(sr),
            output_gain: 1.0,
            mix: 1.0,
            hold_phase: 0.0,
            held_l: 0.0,
            held_r: 0.0,
            prng: 0x0B17_C205,
            tail_state: TailState::Sleeping,
        };
        fx.apply_params();
        fx
    }

    pub fn new_44k1() -> Self {
        Self::new(SAMPLE_RATE_F32)
    }

    /// Switch resonant multimode filter between Pre-crush and Post-crush placement.
    pub fn set_filter_pos(&mut self, pos: CrusherFilterPos) {
        self.filter_pos = pos;
    }

    /// Configure multimode filter response (`LowPass`/`HighPass`/`BandPass`/`Notch`) and resonance.
    pub fn set_filter_config(&mut self, mode: SvfMode, resonance: f32) {
        self.filter_mode = mode;
        self.filter_res = clamp_f32(resonance, 0.0, 0.92);
        self.svf_l
            .set_params(self.filter_mode, self.filter_cutoff_hz, self.filter_res);
        self.svf_r
            .set_params(self.filter_mode, self.filter_cutoff_hz, self.filter_res);
    }

    /// Set soft-clipped preamp drive (`1.0..=12.0`).
    pub fn set_preamp_drive(&mut self, drive: f32) {
        self.preamp_drive = clamp_f32(drive, 1.0, 12.0);
    }

    #[inline]
    pub const fn filter_pos(&self) -> CrusherFilterPos {
        self.filter_pos
    }

    pub fn visual_snapshot(&self) -> FxVisualSnapshot {
        let mut snap = FxVisualSnapshot::empty();
        snap.filter_cutoff_hz = self.filter_cutoff_hz;
        snap.filter_res = self.filter_res;
        snap.filter_curve = eval_svf_curve_64(
            self.filter_mode,
            self.filter_cutoff_hz,
            self.filter_res,
            FilterSlope::Slope12Db,
            self.sample_rate,
        );
        snap
    }

    fn apply_params(&mut self) {
        let bits = 16.0 - self.params.get(0) * 14.0;
        let levels = exp2_f32(bits - 1.0).clamp(2.0, 32_768.0);
        self.quant_levels = levels;
        self.inv_quant_levels = 1.0 / levels;

        self.downsample_factor = 1.0 + self.params.get(1) * 31.0;
        self.dither_amt = self.params.get(2);
        self.filter_cutoff_hz = map_exp_freq(self.params.get(3), 400.0, 20_000.0);
        self.svf_l
            .set_params(self.filter_mode, self.filter_cutoff_hz, self.filter_res);
        self.svf_r
            .set_params(self.filter_mode, self.filter_cutoff_hz, self.filter_res);
        self.output_gain = self.params.get(4) * 1.5;
        self.mix = self.params.get(5);
    }

    #[inline]
    fn next_dither(&mut self) -> f32 {
        let mut x = self.prng;
        if x == 0 {
            x = 0x0B17_C205;
        }
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.prng = x;
        let u = ((x >> 8) as f32) * (1.0 / 16_777_215.0);
        (u - 0.5) * self.inv_quant_levels * self.dither_amt
    }

    #[inline]
    fn quantize(x: f32, levels: f32, inv_levels: f32) -> f32 {
        let scaled = clamp_f32(x, -2.0, 2.0) * levels;
        let rounded = floor_f32(scaled + 0.5);
        scrub_f32(rounded * inv_levels)
    }
}

impl Default for StockBitcrusherFx {
    fn default() -> Self {
        Self::new_44k1()
    }
}

impl FxProcessor for StockBitcrusherFx {
    fn process_block(&mut self, left: &mut [f32; BLOCK_FRAMES], right: &mut [f32; BLOCK_FRAMES]) {
        let in_peak = stereo_peak(left, right);
        if in_peak < SILENCE_THRESHOLD_LINEAR && self.tail_state.is_sleeping() {
            let _ = scrub_stereo_block(left, right);
            return;
        }

        let levels = self.quant_levels;
        let inv_levels = self.inv_quant_levels;
        let step_inc = 1.0 / self.downsample_factor;
        let out_gain = self.output_gain;
        let drive = self.preamp_drive;
        let use_drive = drive > 1.001;
        let filter_active = self.filter_mode != SvfMode::LowPass
            || self.filter_cutoff_hz < 19_500.0
            || self.filter_res > 0.01;
        let pre_filt = filter_active && self.filter_pos == CrusherFilterPos::Pre;
        let post_filt = filter_active && self.filter_pos == CrusherFilterPos::Post;
        let wet = self.mix;
        let dry = 1.0 - wet;
        let use_dither = self.dither_amt > 0.001 && in_peak >= SILENCE_THRESHOLD_LINEAR;

        for i in 0..BLOCK_FRAMES {
            let dl = scrub_f32(left[i]);
            let dr = scrub_f32(right[i]);

            let (mut xl, mut xr) = if use_drive {
                (tanh_approx_f32(dl * drive), tanh_approx_f32(dr * drive))
            } else {
                (dl, dr)
            };

            if pre_filt {
                xl = self.svf_l.process_sample(xl);
                xr = self.svf_r.process_sample(xr);
            }

            self.hold_phase += step_inc;
            if self.hold_phase >= 1.0 {
                self.hold_phase -= floor_f32(self.hold_phase);
                let d = if use_dither { self.next_dither() } else { 0.0 };
                self.held_l = Self::quantize(xl + d, levels, inv_levels);
                self.held_r = Self::quantize(xr + d, levels, inv_levels);
            }

            let (wl, wr) = if post_filt {
                (
                    self.svf_l.process_sample(self.held_l),
                    self.svf_r.process_sample(self.held_r),
                )
            } else {
                (self.held_l, self.held_r)
            };

            left[i] = (dl * dry) + (wl * out_gain * wet);
            right[i] = (dr * dry) + (wr * out_gain * wet);
        }

        let _ = scrub_stereo_block(left, right);
        let out_peak = stereo_peak(left, right);

        if in_peak >= SILENCE_THRESHOLD_LINEAR {
            self.tail_state = TailState::Active;
        } else if out_peak < SILENCE_THRESHOLD_LINEAR {
            self.held_l = 0.0;
            self.held_r = 0.0;
            self.svf_l.reset();
            self.svf_r.reset();
            self.tail_state = TailState::Sleeping;
        } else {
            let current = match self.tail_state {
                TailState::Active => TailState::TailRemaining(512),
                other => other,
            };
            let next = current.advance(BLOCK_FRAMES as u32);
            if next.is_sleeping() {
                self.reset();
            } else {
                self.tail_state = next;
            }
        }
    }

    #[inline]
    fn tail_state(&self) -> TailState {
        self.tail_state
    }

    fn set_params(&mut self, p: FxParams) {
        self.params = FxParams::normalized(p.0);
        self.apply_params();
    }

    fn reset(&mut self) {
        self.hold_phase = 0.0;
        self.held_l = 0.0;
        self.held_r = 0.0;
        self.svf_l.reset();
        self.svf_r.reset();
        self.prng = 0x0B17_C205;
        self.tail_state = TailState::Sleeping;
    }
}

// ============================================================================
// 6. StockChorusFx (Quadrature Modulated Stereo Delay)
// ============================================================================

/// Modulated stereo chorus with quadrature LFOs (`K1` Rate, `K2` Depth,
/// `K3` Base Delay, `K4` Feedback, `K5` Stereo Phase Spread, `K6` Wet Mix).
#[derive(Clone, Debug)]
pub struct StockChorusFx {
    sample_rate: f32,
    buf_l: [f32; CHORUS_RING_LEN],
    buf_r: [f32; CHORUS_RING_LEN],
    write_idx: usize,
    lfo_l: Lfo,
    lfo_r: Lfo,
    params: FxParams,
    base_delay_samples: f32,
    depth_samples: f32,
    feedback: f32,
    phase_spread: f32,
    mix: f32,
    tail_state: TailState,
    tail_budget_samples: u32,
}

impl StockChorusFx {
    pub fn new(sample_rate: f32) -> Self {
        let sr = sanitize_sample_rate(sample_rate);
        let mut lfo_l = Lfo::new(sr);
        let mut lfo_r = Lfo::new(sr);
        lfo_l.set_shape(LfoShape::Sine);
        lfo_r.set_shape(LfoShape::Sine);
        lfo_r.sync_phase(0.25);

        let mut fx = Self {
            sample_rate: sr,
            buf_l: [0.0; CHORUS_RING_LEN],
            buf_r: [0.0; CHORUS_RING_LEN],
            write_idx: 0,
            lfo_l,
            lfo_r,
            params: FxParams([0.2, 0.5, 0.35, 0.15, 0.5, 0.5]),
            base_delay_samples: 441.0,
            depth_samples: 176.0,
            feedback: 0.1,
            phase_spread: 0.25,
            mix: 0.5,
            tail_state: TailState::Sleeping,
            tail_budget_samples: 2_048,
        };
        fx.apply_params();
        fx
    }

    pub fn new_44k1() -> Self {
        Self::new(SAMPLE_RATE_F32)
    }

    pub fn visual_snapshot(&self) -> FxVisualSnapshot {
        let mut snap = FxVisualSnapshot::empty();
        snap.lfo_phase = self.lfo_l.phase();
        snap.lfo_value = self.lfo_l.last_value();
        snap.delay_tap_ms[0] = (self.base_delay_samples * 1_000.0) / self.sample_rate;
        snap.delay_feedback = self.feedback;
        snap
    }

    fn apply_params(&mut self) {
        let rate_hz = 0.05 + self.params.get(0) * 7.95;
        self.lfo_l.set_rate_hz(rate_hz);
        self.lfo_r.set_rate_hz(rate_hz);

        let base_ms = 4.0 + self.params.get(2) * 21.0;
        let depth_ms = self.params.get(1) * 12.0;
        self.base_delay_samples = (base_ms * 0.001 * self.sample_rate).clamp(4.0, 1_500.0);
        self.depth_samples = (depth_ms * 0.001 * self.sample_rate).clamp(0.0, 500.0);
        self.feedback = clamp_f32(self.params.get(3) * 0.65, 0.0, 0.65);

        let new_spread = self.params.get(4) * 0.5;
        if abs_f32(new_spread - self.phase_spread) > 1e-4 {
            self.phase_spread = new_spread;
            self.lfo_r.sync_phase(self.lfo_l.phase() + new_spread);
        }
        self.mix = self.params.get(5);

        let max_d = (self.base_delay_samples + self.depth_samples) as u32;
        let repeats = (1.0 + (self.feedback * 10.0)) as u32;
        self.tail_budget_samples = max_d
            .saturating_mul(repeats.max(1))
            .saturating_add(BLOCK_FRAMES as u32 * 2)
            .clamp(256, 16_384);
    }

    #[inline]
    fn read_frac(buf: &[f32; CHORUS_RING_LEN], write_idx: usize, delay: f32) -> f32 {
        let clamped = clamp_f32(delay, 1.0, (CHORUS_RING_LEN - 3) as f32);
        let whole = floor_f32(clamped) as usize;
        let frac = clamped - (whole as f32);
        let idx0 = write_idx.wrapping_sub(whole) & CHORUS_RING_MASK;
        let idx1 = write_idx.wrapping_sub(whole + 1) & CHORUS_RING_MASK;
        let s0 = scrub_f32(buf[idx0]);
        let s1 = scrub_f32(buf[idx1]);
        scrub_f32(s0 + (s1 - s0) * frac)
    }
}

impl Default for StockChorusFx {
    fn default() -> Self {
        Self::new_44k1()
    }
}

impl FxProcessor for StockChorusFx {
    fn process_block(&mut self, left: &mut [f32; BLOCK_FRAMES], right: &mut [f32; BLOCK_FRAMES]) {
        let in_peak = stereo_peak(left, right);
        if in_peak < SILENCE_THRESHOLD_LINEAR && self.tail_state.is_sleeping() {
            let _ = scrub_stereo_block(left, right);
            return;
        }

        let base = self.base_delay_samples;
        let depth = self.depth_samples;
        let fb = self.feedback;
        let wet = self.mix;
        let dry = 1.0 - wet;

        for i in 0..BLOCK_FRAMES {
            let in_l = scrub_f32(left[i]);
            let in_r = scrub_f32(right[i]);

            let mod_l = (self.lfo_l.next_sample() * 0.5 + 0.5) * depth;
            let mod_r = (self.lfo_r.next_sample() * 0.5 + 0.5) * depth;

            let tap_l = Self::read_frac(&self.buf_l, self.write_idx, base + mod_l);
            let tap_r = Self::read_frac(&self.buf_r, self.write_idx, base + mod_r);

            self.buf_l[self.write_idx] = scrub_f32(in_l + tap_l * fb);
            self.buf_r[self.write_idx] = scrub_f32(in_r + tap_r * fb);
            self.write_idx = (self.write_idx + 1) & CHORUS_RING_MASK;

            left[i] = (in_l * dry) + (tap_l * wet);
            right[i] = (in_r * dry) + (tap_r * wet);
        }

        let _ = scrub_stereo_block(left, right);

        if in_peak >= SILENCE_THRESHOLD_LINEAR {
            self.tail_state = TailState::Active;
        } else {
            let current = match self.tail_state {
                TailState::Active => TailState::TailRemaining(self.tail_budget_samples),
                other => other,
            };
            let next = current.advance(BLOCK_FRAMES as u32);
            if next.is_sleeping() {
                self.reset();
            } else {
                self.tail_state = next;
            }
        }
    }

    #[inline]
    fn tail_state(&self) -> TailState {
        self.tail_state
    }

    fn set_params(&mut self, p: FxParams) {
        self.params = FxParams::normalized(p.0);
        self.apply_params();
    }

    fn reset(&mut self) {
        self.buf_l.fill(0.0);
        self.buf_r.fill(0.0);
        self.write_idx = 0;
        self.lfo_l.reset();
        self.lfo_r.reset();
        self.lfo_r.sync_phase(self.phase_spread);
        self.tail_state = TailState::Sleeping;
    }
}

// ============================================================================
// 7. StockStereoWidthFx (Mid/Side Width + Bass-Mono + Balance + Correlation)
// ============================================================================

/// Mid/Side stereo imager with bass-mono side filter (`K1` Width `0..200%`,
/// `K2` Mid Gain, `K3` Side Gain, `K4` Bass-Mono Cutoff, `K5` Balance, `K6` Wet Mix).
#[derive(Copy, Clone, Debug)]
pub struct StockStereoWidthFx {
    sample_rate: f32,
    params: FxParams,
    width: f32,
    mid_gain: f32,
    side_gain: f32,
    bass_mono_coeff: f32,
    bal_l: f32,
    bal_r: f32,
    mix: f32,
    side_lp: f32,
    correlation: f32,
    tail_state: TailState,
}

impl StockStereoWidthFx {
    pub fn new(sample_rate: f32) -> Self {
        let sr = sanitize_sample_rate(sample_rate);
        let mut fx = Self {
            sample_rate: sr,
            params: FxParams([0.5, 0.5, 0.5, 0.0, 0.5, 1.0]),
            width: 1.0,
            mid_gain: 1.0,
            side_gain: 1.0,
            bass_mono_coeff: 0.0,
            bal_l: 1.0,
            bal_r: 1.0,
            mix: 1.0,
            side_lp: 0.0,
            correlation: 1.0,
            tail_state: TailState::Sleeping,
        };
        fx.apply_params();
        fx
    }

    pub fn new_44k1() -> Self {
        Self::new(SAMPLE_RATE_F32)
    }

    pub fn visual_snapshot(&self) -> FxVisualSnapshot {
        let mut snap = FxVisualSnapshot::empty();
        snap.stereo_width = self.width;
        snap.stereo_correlation = self.correlation;
        snap
    }

    fn apply_params(&mut self) {
        self.width = self.params.get(0) * 2.0;
        self.mid_gain = self.params.get(1) * 2.0;
        self.side_gain = self.params.get(2) * 2.0;

        let bm = self.params.get(3);
        self.bass_mono_coeff = if bm <= 0.001 {
            0.0
        } else {
            let hz = map_exp_freq(bm, 40.0, 300.0);
            one_pole_coeff(hz, self.sample_rate)
        };

        let bal = self.params.get(4);
        self.bal_l = if bal > 0.5 { 2.0 * (1.0 - bal) } else { 1.0 };
        self.bal_r = if bal < 0.5 { 2.0 * bal } else { 1.0 };
        self.mix = self.params.get(5);
    }
}

impl Default for StockStereoWidthFx {
    fn default() -> Self {
        Self::new_44k1()
    }
}

impl FxProcessor for StockStereoWidthFx {
    fn process_block(&mut self, left: &mut [f32; BLOCK_FRAMES], right: &mut [f32; BLOCK_FRAMES]) {
        let in_peak = stereo_peak(left, right);
        if in_peak < SILENCE_THRESHOLD_LINEAR && self.tail_state.is_sleeping() {
            let _ = scrub_stereo_block(left, right);
            return;
        }

        let width_scale = self.width * self.side_gain;
        let mid_gain = self.mid_gain;
        let bm = self.bass_mono_coeff;
        let bal_l = self.bal_l;
        let bal_r = self.bal_r;
        let wet = self.mix;
        let dry = 1.0 - wet;

        let mut lr = 0.0_f32;
        let mut ll = 0.0_f32;
        let mut rr = 0.0_f32;

        for i in 0..BLOCK_FRAMES {
            let dl = scrub_f32(left[i]);
            let dr = scrub_f32(right[i]);

            let mid = (dl + dr) * 0.5 * mid_gain;
            let raw_side = (dl - dr) * 0.5;
            let clean_side = if bm > 0.0 {
                self.side_lp = scrub_f32(self.side_lp + bm * (raw_side - self.side_lp));
                raw_side - self.side_lp
            } else {
                raw_side
            };
            let side = clean_side * width_scale;

            let wl = (mid + side) * bal_l;
            let wr = (mid - side) * bal_r;

            let ol = (dl * dry) + (wl * wet);
            let or = (dr * dry) + (wr * wet);
            left[i] = ol;
            right[i] = or;
            lr += ol * or;
            ll += ol * ol;
            rr += or * or;
        }

        let denom = sqrt_f32(ll * rr);
        if denom > 1.0e-7 {
            self.correlation = clamp_f32(lr / denom, -1.0, 1.0);
        }

        let _ = scrub_stereo_block(left, right);
        let out_peak = stereo_peak(left, right);

        if in_peak >= SILENCE_THRESHOLD_LINEAR {
            self.tail_state = TailState::Active;
        } else if out_peak < SILENCE_THRESHOLD_LINEAR {
            self.side_lp = 0.0;
            self.tail_state = TailState::Sleeping;
        } else {
            let current = match self.tail_state {
                TailState::Active => TailState::TailRemaining(128),
                other => other,
            };
            let next = current.advance(BLOCK_FRAMES as u32);
            if next.is_sleeping() {
                self.reset();
            } else {
                self.tail_state = next;
            }
        }
    }

    #[inline]
    fn tail_state(&self) -> TailState {
        self.tail_state
    }

    fn set_params(&mut self, p: FxParams) {
        self.params = FxParams::normalized(p.0);
        self.apply_params();
    }

    fn reset(&mut self) {
        self.side_lp = 0.0;
        self.correlation = 1.0;
        self.tail_state = TailState::Sleeping;
    }
}

// ============================================================================
// Unified StockFxInstance Enum Wrapper (All 14 Stock + Flagship FX)
// ============================================================================

/// Zero-allocation inline enum wrapper over all 14 Stock + Flagship FX processors.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug)]
pub enum StockFxInstance {
    Filter(StockFilterFx),
    Delay(StockDelayFx),
    Reverb(StockReverbFx),
    Drive(StockDriveFx),
    Bitcrusher(StockBitcrusherFx),
    Chorus(StockChorusFx),
    StereoWidth(StockStereoWidthFx),
    Flanger(FlangerFx),
    Phaser(PhaserFx),
    VintagePitch(VintagePitchFx),
    AutoFilter(AutoFilterFx),
    MasterLimiter(MasterLimiterFx),
    BeatRepeat(BeatRepeatFx),
    Utility(UtilityFx),
}

impl StockFxInstance {
    /// Instantiate a stock/flagship FX at the canonical `44,100 Hz` SP-16 sample rate.
    pub fn new(kind: StockFxKind) -> Self {
        Self::with_sample_rate(kind, SAMPLE_RATE_F32)
    }

    /// Instantiate a stock/flagship FX at an explicit sample rate.
    pub fn with_sample_rate(kind: StockFxKind, sample_rate: f32) -> Self {
        match kind {
            StockFxKind::Filter => Self::Filter(StockFilterFx::new(sample_rate)),
            StockFxKind::Delay => Self::Delay(StockDelayFx::new(sample_rate)),
            StockFxKind::Reverb => Self::Reverb(StockReverbFx::new(sample_rate)),
            StockFxKind::Drive => Self::Drive(StockDriveFx::new(sample_rate)),
            StockFxKind::Bitcrusher => Self::Bitcrusher(StockBitcrusherFx::new(sample_rate)),
            StockFxKind::Chorus => Self::Chorus(StockChorusFx::new(sample_rate)),
            StockFxKind::StereoWidth => Self::StereoWidth(StockStereoWidthFx::new(sample_rate)),
            StockFxKind::Flanger => Self::Flanger(FlangerFx::new(sample_rate)),
            StockFxKind::Phaser => Self::Phaser(PhaserFx::new(sample_rate)),
            StockFxKind::VintagePitch => Self::VintagePitch(VintagePitchFx::new(sample_rate)),
            StockFxKind::AutoFilter => Self::AutoFilter(AutoFilterFx::new(sample_rate)),
            StockFxKind::MasterLimiter => Self::MasterLimiter(MasterLimiterFx::new(sample_rate)),
            StockFxKind::BeatRepeat => Self::BeatRepeat(BeatRepeatFx::new(sample_rate)),
            StockFxKind::Utility => Self::Utility(UtilityFx::new(sample_rate)),
        }
    }

    #[inline]
    pub const fn kind(&self) -> StockFxKind {
        match self {
            Self::Filter(_) => StockFxKind::Filter,
            Self::Delay(_) => StockFxKind::Delay,
            Self::Reverb(_) => StockFxKind::Reverb,
            Self::Drive(_) => StockFxKind::Drive,
            Self::Bitcrusher(_) => StockFxKind::Bitcrusher,
            Self::Chorus(_) => StockFxKind::Chorus,
            Self::StereoWidth(_) => StockFxKind::StereoWidth,
            Self::Flanger(_) => StockFxKind::Flanger,
            Self::Phaser(_) => StockFxKind::Phaser,
            Self::VintagePitch(_) => StockFxKind::VintagePitch,
            Self::AutoFilter(_) => StockFxKind::AutoFilter,
            Self::MasterLimiter(_) => StockFxKind::MasterLimiter,
            Self::BeatRepeat(_) => StockFxKind::BeatRepeat,
            Self::Utility(_) => StockFxKind::Utility,
        }
    }

    /// Capture real-time DSP telemetry snapshot for UI visualizers.
    pub fn visual_snapshot(&self) -> FxVisualSnapshot {
        match self {
            Self::Filter(fx) => fx.visual_snapshot(),
            Self::Delay(fx) => fx.visual_snapshot(),
            Self::Reverb(fx) => fx.visual_snapshot(),
            Self::Drive(fx) => fx.visual_snapshot(),
            Self::Bitcrusher(fx) => fx.visual_snapshot(),
            Self::Chorus(fx) => fx.visual_snapshot(),
            Self::StereoWidth(fx) => fx.visual_snapshot(),
            Self::Flanger(fx) => fx.visual_snapshot(),
            Self::Phaser(fx) => fx.visual_snapshot(),
            Self::VintagePitch(fx) => fx.visual_snapshot(),
            Self::AutoFilter(fx) => fx.visual_snapshot(),
            Self::MasterLimiter(fx) => fx.visual_snapshot(),
            Self::BeatRepeat(fx) => fx.visual_snapshot(),
            Self::Utility(fx) => fx.visual_snapshot(),
        }
    }
}

impl FxProcessor for StockFxInstance {
    fn process_block(&mut self, left: &mut [f32; BLOCK_FRAMES], right: &mut [f32; BLOCK_FRAMES]) {
        match self {
            Self::Filter(fx) => fx.process_block(left, right),
            Self::Delay(fx) => fx.process_block(left, right),
            Self::Reverb(fx) => fx.process_block(left, right),
            Self::Drive(fx) => fx.process_block(left, right),
            Self::Bitcrusher(fx) => fx.process_block(left, right),
            Self::Chorus(fx) => fx.process_block(left, right),
            Self::StereoWidth(fx) => fx.process_block(left, right),
            Self::Flanger(fx) => fx.process_block(left, right),
            Self::Phaser(fx) => fx.process_block(left, right),
            Self::VintagePitch(fx) => fx.process_block(left, right),
            Self::AutoFilter(fx) => fx.process_block(left, right),
            Self::MasterLimiter(fx) => fx.process_block(left, right),
            Self::BeatRepeat(fx) => fx.process_block(left, right),
            Self::Utility(fx) => fx.process_block(left, right),
        }
    }

    #[inline]
    fn tail_state(&self) -> TailState {
        match self {
            Self::Filter(fx) => fx.tail_state(),
            Self::Delay(fx) => fx.tail_state(),
            Self::Reverb(fx) => fx.tail_state(),
            Self::Drive(fx) => fx.tail_state(),
            Self::Bitcrusher(fx) => fx.tail_state(),
            Self::Chorus(fx) => fx.tail_state(),
            Self::StereoWidth(fx) => fx.tail_state(),
            Self::Flanger(fx) => fx.tail_state(),
            Self::Phaser(fx) => fx.tail_state(),
            Self::VintagePitch(fx) => fx.tail_state(),
            Self::AutoFilter(fx) => fx.tail_state(),
            Self::MasterLimiter(fx) => fx.tail_state(),
            Self::BeatRepeat(fx) => fx.tail_state(),
            Self::Utility(fx) => fx.tail_state(),
        }
    }

    fn set_params(&mut self, p: FxParams) {
        match self {
            Self::Filter(fx) => fx.set_params(p),
            Self::Delay(fx) => fx.set_params(p),
            Self::Reverb(fx) => fx.set_params(p),
            Self::Drive(fx) => fx.set_params(p),
            Self::Bitcrusher(fx) => fx.set_params(p),
            Self::Chorus(fx) => fx.set_params(p),
            Self::StereoWidth(fx) => fx.set_params(p),
            Self::Flanger(fx) => fx.set_params(p),
            Self::Phaser(fx) => fx.set_params(p),
            Self::VintagePitch(fx) => fx.set_params(p),
            Self::AutoFilter(fx) => fx.set_params(p),
            Self::MasterLimiter(fx) => fx.set_params(p),
            Self::BeatRepeat(fx) => fx.set_params(p),
            Self::Utility(fx) => fx.set_params(p),
        }
    }

    fn reset(&mut self) {
        match self {
            Self::Filter(fx) => fx.reset(),
            Self::Delay(fx) => fx.reset(),
            Self::Reverb(fx) => fx.reset(),
            Self::Drive(fx) => fx.reset(),
            Self::Bitcrusher(fx) => fx.reset(),
            Self::Chorus(fx) => fx.reset(),
            Self::StereoWidth(fx) => fx.reset(),
            Self::Flanger(fx) => fx.reset(),
            Self::Phaser(fx) => fx.reset(),
            Self::VintagePitch(fx) => fx.reset(),
            Self::AutoFilter(fx) => fx.reset(),
            Self::MasterLimiter(fx) => fx.reset(),
            Self::BeatRepeat(fx) => fx.reset(),
            Self::Utility(fx) => fx.reset(),
        }
    }
}
