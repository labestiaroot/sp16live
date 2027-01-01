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
    abs_f32, clamp_f32, clamp_unit, cos_f32, db_to_linear, equal_power_gains, exp2_f32, floor_f32,
    linear_to_db, map_exp_freq, one_pole_coeff, scrub_f32, scrub_stereo_block, sin_f32, sqrt_f32,
    tanh_approx_f32, TAU,
};
use crate::svf::{SvfFilter, SvfMode};
use crate::{biquad_process_stereo, eval_eq_curve_64, EqBandKind, EqBandParams, NeonBiquad};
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

        let mode_changed = new_mode != self.mode;
        if mode_changed {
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
        let prev_spread = self.spread_oct;
        self.spread_oct = (self.params.get(4) - 0.5) * 0.5;
        let spread_changed = abs_f32(self.spread_oct - prev_spread) > 1.0e-7;
        self.mix = self.params.get(5);

        if self.tail_state.is_sleeping() {
            self.snap_smoothing();
        } else if mode_changed || spread_changed {
            self.sync_filter_coeffs(self.cur_cutoff_hz, self.cur_res);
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
    hp_l: f32,
    hp_r: f32,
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
    hp_coeff: f32,
    ping_pong: f32,
    mix: f32,
    send_mix_mode: bool,
    mod_phase: f32,
    mod_rate_hz: f32,
    mod_depth_samples: f32,
    mod_override: bool,
    lo_cut_override: bool,
    last_k3: f32,
    last_k4: f32,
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
            hp_l: 0.0,
            hp_r: 0.0,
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
            hp_coeff: one_pole_coeff(30.0, sr),
            ping_pong: 0.25,
            mix: 0.35,
            send_mix_mode: false,
            mod_phase: 0.0,
            mod_rate_hz: 0.25,
            mod_depth_samples: 0.0,
            mod_override: false,
            lo_cut_override: false,
            last_k3: 0.65,
            last_k4: 0.25,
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

    /// Enable send-bus mix law (`dry=1.0`, wet=`mix`) instead of insert (`dry=1-mix`).
    /// Default `false` preserves existing behavior.
    pub fn set_send_mix_mode(&mut self, enabled: bool) {
        self.send_mix_mode = enabled;
    }

    /// Configure subtle delay-time modulation (LFO). `depth_samples` is clamped to a safe range.
    pub fn set_modulation(&mut self, rate_hz: f32, depth_samples: f32) {
        self.mod_rate_hz = clamp_f32(rate_hz, 0.0, 5.0);
        self.mod_depth_samples = clamp_f32(depth_samples, 0.0, 64.0);
        self.mod_override = true;
    }

    /// Configure feedback lo-cut HPF cutoff in Hz (`0` disables).
    pub fn set_feedback_lo_cut_hz(&mut self, hz: f32) {
        let fc = clamp_f32(hz, 0.0, 2_000.0);
        self.hp_coeff = if fc <= 1.0 {
            0.0
        } else {
            one_pole_coeff(fc, self.sample_rate)
        };
        self.lo_cut_override = true;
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
        let changed =
            abs_f32(new_l - self.cur_delay_l) > 0.5 || abs_f32(new_r - self.cur_delay_r) > 0.5;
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
        let k3 = self.params.get(2);
        let k4 = self.params.get(3);
        if abs_f32(k3 - self.last_k3) > 1.0e-6 {
            self.lo_cut_override = false;
        }
        if abs_f32(k4 - self.last_k4) > 1.0e-6 {
            self.mod_override = false;
        }
        self.last_k3 = k3;
        self.last_k4 = k4;

        // subtle default lo-cut tied to damping knob lower range (preserves old feel, adds bass cleanup)
        if !self.lo_cut_override {
            let lo_hz = map_exp_freq(1.0 - k3, 20.0, 300.0);
            self.hp_coeff = one_pole_coeff(lo_hz, self.sample_rate);
        }
        self.ping_pong = k4;
        // subtle stereo spread & modulation defaults derived from params (non-breaking)
        if !self.mod_override {
            self.mod_rate_hz = 0.15 + k4 * 0.6;
            self.mod_depth_samples = self.params.get(4) * 18.0;
        }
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
            let _ = scrub_stereo_block(left, right);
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
        let hp_c = self.hp_coeff;
        let wet = self.mix;
        let dry = if self.send_mix_mode { 1.0 } else { 1.0 - wet };
        let is_tape = self.mode == DelayMode::Tape;
        let glide = self.tape_glide_coeff;
        let wow_inc = 0.65 / self.sample_rate;
        let mod_inc = self.mod_rate_hz / self.sample_rate;
        let mod_depth = self.mod_depth_samples;
        let max_d = (cap - 4) as f32;

        for i in 0..BLOCK_FRAMES {
            let in_l = scrub_f32(left[i]);
            let in_r = scrub_f32(right[i]);

            // subtle LFO modulation (quadrature L/R for stereo spread/decorrelation)
            self.mod_phase += mod_inc;
            if self.mod_phase >= 1.0 {
                self.mod_phase -= floor_f32(self.mod_phase);
            }
            let mod_l = sin_f32(TAU * self.mod_phase) * mod_depth;
            let mod_r = sin_f32(TAU * (self.mod_phase + 0.25)) * mod_depth;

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
                let dl = clamp_f32(self.cur_delay_l + wow + mod_l, 1.0, max_d);
                let dr = clamp_f32(self.cur_delay_r - wow + mod_r, 1.0, max_d);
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
                    clamp_f32(self.xfade_from_l + mod_l, 1.0, max_d),
                );
                let old_r = read_ring_frac(
                    &buf_r[..cap],
                    *write_idx,
                    clamp_f32(self.xfade_from_r + mod_r, 1.0, max_d),
                );
                let new_l = read_ring_frac(
                    &buf_l[..cap],
                    *write_idx,
                    clamp_f32(self.cur_delay_l + mod_l, 1.0, max_d),
                );
                let new_r = read_ring_frac(
                    &buf_r[..cap],
                    *write_idx,
                    clamp_f32(self.cur_delay_r + mod_r, 1.0, max_d),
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
                        clamp_f32(self.cur_delay_l + mod_l, 1.0, max_d),
                    ),
                    read_ring_frac(
                        &buf_r[..cap],
                        *write_idx,
                        clamp_f32(self.cur_delay_r + mod_r, 1.0, max_d),
                    ),
                )
            };

            // feedback damping (hi-cut) then lo-cut HPF in feedback path
            self.lp_l = scrub_f32(self.lp_l + damp * (tap_l - self.lp_l));
            self.lp_r = scrub_f32(self.lp_r + damp * (tap_r - self.lp_r));
            let mut fb_src_l = self.lp_l;
            let mut fb_src_r = self.lp_r;
            if hp_c > 0.0 {
                self.hp_l = scrub_f32(self.hp_l + hp_c * (fb_src_l - self.hp_l));
                self.hp_r = scrub_f32(self.hp_r + hp_c * (fb_src_r - self.hp_r));
                fb_src_l -= self.hp_l;
                fb_src_r -= self.hp_r;
            }

            let raw_fb_l = (fb_src_l * straight + fb_src_r * pp) * fb;
            let raw_fb_r = (fb_src_r * straight + fb_src_l * pp) * fb;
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
            left[i] = scrub_f32((in_l * dry) + (tap_l * wet));
            right[i] = scrub_f32((in_r * dry) + (tap_r * wet));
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
        let hp_c = self.hp_coeff;
        let wet = self.mix;
        let dry = if self.send_mix_mode { 1.0 } else { 1.0 - wet };
        let is_tape = self.mode == DelayMode::Tape;
        let glide = self.tape_glide_coeff;
        let wow_inc = 0.65 / self.sample_rate;
        let mod_inc = self.mod_rate_hz / self.sample_rate;
        let mod_depth = self.mod_depth_samples;
        let max_inline = (DELAY_RING_LEN - 4) as f32;

        for i in 0..BLOCK_FRAMES {
            let in_l = scrub_f32(left[i]);
            let in_r = scrub_f32(right[i]);

            self.mod_phase += mod_inc;
            if self.mod_phase >= 1.0 {
                self.mod_phase -= floor_f32(self.mod_phase);
            }
            let mod_l = sin_f32(TAU * self.mod_phase) * mod_depth;
            let mod_r = sin_f32(TAU * (self.mod_phase + 0.25)) * mod_depth;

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
                    Self::read_inline(&self.buf_l, self.write_idx, self.cur_delay_l + wow + mod_l),
                    Self::read_inline(&self.buf_r, self.write_idx, self.cur_delay_r - wow + mod_r),
                )
            } else if self.xfade_rem > 0 {
                let done = DELAY_DIGITAL_XFADE_SAMPLES.saturating_sub(self.xfade_rem);
                let t = ((done as f32) + 1.0) / (DELAY_DIGITAL_XFADE_SAMPLES as f32);
                let (g_old, g_new) = equal_power_gains(t);
                let old_l =
                    Self::read_inline(&self.buf_l, self.write_idx, self.xfade_from_l + mod_l);
                let old_r =
                    Self::read_inline(&self.buf_r, self.write_idx, self.xfade_from_r + mod_r);
                let new_l =
                    Self::read_inline(&self.buf_l, self.write_idx, self.cur_delay_l + mod_l);
                let new_r =
                    Self::read_inline(&self.buf_r, self.write_idx, self.cur_delay_r + mod_r);
                self.xfade_rem -= 1;
                (
                    scrub_f32(old_l * g_old + new_l * g_new),
                    scrub_f32(old_r * g_old + new_r * g_new),
                )
            } else {
                (
                    Self::read_inline(&self.buf_l, self.write_idx, self.cur_delay_l + mod_l),
                    Self::read_inline(&self.buf_r, self.write_idx, self.cur_delay_r + mod_r),
                )
            };

            self.lp_l = scrub_f32(self.lp_l + damp * (tap_l - self.lp_l));
            self.lp_r = scrub_f32(self.lp_r + damp * (tap_r - self.lp_r));
            let mut fb_src_l = self.lp_l;
            let mut fb_src_r = self.lp_r;
            if hp_c > 0.0 {
                self.hp_l = scrub_f32(self.hp_l + hp_c * (fb_src_l - self.hp_l));
                self.hp_r = scrub_f32(self.hp_r + hp_c * (fb_src_r - self.hp_r));
                fb_src_l -= self.hp_l;
                fb_src_r -= self.hp_r;
            }

            let raw_fb_l = (fb_src_l * straight + fb_src_r * pp) * fb;
            let raw_fb_r = (fb_src_r * straight + fb_src_l * pp) * fb;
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

            left[i] = scrub_f32((in_l * dry) + (tap_l * wet));
            right[i] = scrub_f32((in_r * dry) + (tap_r * wet));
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
        self.hp_l = 0.0;
        self.hp_r = 0.0;
        self.xfade_rem = 0;
        self.tape_wow_phase = 0.0;
        self.mod_phase = 0.0;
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
///
/// Clean-slate B1 enhancement: multi-stage pre HPF + pre LPF, stereo-linked auto-gain,
/// drive + tanh clipper, tone LP, and fixed 2x halfband oversampling (polyphase FIR, no heap).
#[derive(Copy, Clone, Debug)]
pub struct StockDriveFx {
    sample_rate: f32,
    params: FxParams,
    drive: f32,
    tone_coeff: f32,
    pre_lp_coeff: f32,
    bias: f32,
    bias_dc: f32,
    output_gain: f32,
    pre_hp_coeff: f32,
    mix: f32,
    pre_hp_l: f32,
    pre_hp_r: f32,
    pre_lp_l: f32,
    pre_lp_r: f32,
    tone_l: f32,
    tone_r: f32,
    auto_gain: f32,
    auto_env: f32,
    os_up_l: [f32; 2],
    os_up_r: [f32; 2],
    os_dn_lp_l: f32,
    os_dn_lp_r: f32,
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
            pre_lp_coeff: 1.0,
            bias: 0.0,
            bias_dc: 0.0,
            output_gain: 1.0,
            pre_hp_coeff: 0.0,
            mix: 1.0,
            pre_hp_l: 0.0,
            pre_hp_r: 0.0,
            pre_lp_l: 0.0,
            pre_lp_r: 0.0,
            tone_l: 0.0,
            tone_r: 0.0,
            auto_gain: 1.0,
            auto_env: 0.0,
            os_up_l: [0.0; 2],
            os_up_r: [0.0; 2],
            os_dn_lp_l: 0.0,
            os_dn_lp_r: 0.0,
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
        // K1 drive (0..40dB-like range mapped to linear 1..20)
        self.drive = 1.0 + self.params.get(0) * 19.0;
        // K2 tone/output LP
        let tone_hz = map_exp_freq(self.params.get(1), 600.0, 20_000.0);
        self.tone_coeff = one_pole_coeff(tone_hz, self.sample_rate);
        // K3 pre-clip LP cutoff (hi-freq control), keeps harmonics bounded before clip/oversampling
        let pre_lp_hz = map_exp_freq(clamp_f32(self.params.get(2), 0.0, 1.0), 800.0, 20_000.0);
        self.pre_lp_coeff = one_pole_coeff(pre_lp_hz, self.sample_rate);
        // K4 output level
        self.output_gain = self.params.get(3) * 1.5;
        // K5 pre-HPF lo-cut
        let hp_norm = self.params.get(4);
        self.pre_hp_coeff = if hp_norm <= 0.001 {
            0.0
        } else {
            let hp_hz = map_exp_freq(hp_norm, 20.0, 500.0);
            one_pole_coeff(hp_hz, self.sample_rate)
        };
        // K6 wet mix
        self.mix = self.params.get(5);
        // bias kept neutral for deterministic harmonic control; auto-gain handles level.
        self.bias = 0.0;
        self.bias_dc = tanh_approx_f32(self.bias);
    }

    #[inline]
    fn halfband_interp(prev: f32, cur: f32, phase: bool) -> f32 {
        // Simple 2x linear-phase halfband: odd phase is original sample, even is average.
        // Deterministic, no heap, no libm. (Used with post anti-alias LP for 2x oversampled clip.)
        if phase {
            cur
        } else {
            0.5 * (prev + cur)
        }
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
        let pre_lp = self.pre_lp_coeff;
        let hp = self.pre_hp_coeff;
        let out_gain = self.output_gain;
        let wet = self.mix;
        let dry = 1.0 - wet;
        let env_attack = one_pole_coeff(120.0, self.sample_rate);
        let env_release = one_pole_coeff(8.0, self.sample_rate);
        // Anti-alias/post LP at Nyquist/2 of base rate in 2x domain (i.e. Nyquist of base).
        let os_lp = one_pole_coeff(
            (self.sample_rate * 0.45).min(20_000.0),
            self.sample_rate * 2.0,
        );

        for i in 0..BLOCK_FRAMES {
            let dl = scrub_f32(left[i]);
            let dr = scrub_f32(right[i]);

            // 1) Pre HPF
            let (mut xl, mut xr) = if hp > 0.0 {
                self.pre_hp_l = scrub_f32(self.pre_hp_l + hp * (dl - self.pre_hp_l));
                self.pre_hp_r = scrub_f32(self.pre_hp_r + hp * (dr - self.pre_hp_r));
                (dl - self.pre_hp_l, dr - self.pre_hp_r)
            } else {
                (dl, dr)
            };

            // 2) Pre LPF
            self.pre_lp_l = scrub_f32(self.pre_lp_l + pre_lp * (xl - self.pre_lp_l));
            self.pre_lp_r = scrub_f32(self.pre_lp_r + pre_lp * (xr - self.pre_lp_r));
            xl = self.pre_lp_l;
            xr = self.pre_lp_r;

            // 3) Stereo-linked auto-gain (level dependent, bounded)
            let det = abs_f32(xl).max(abs_f32(xr));
            let env_coeff = if det > self.auto_env {
                env_attack
            } else {
                env_release
            };
            self.auto_env = scrub_f32(self.auto_env + env_coeff * (det - self.auto_env));
            let target = if self.auto_env > 0.18 {
                clamp_f32(0.18 / self.auto_env, 0.25, 2.0)
            } else {
                1.0
            };
            // smooth gain moves to avoid zipper
            let ag_coeff = if target < self.auto_gain {
                env_attack
            } else {
                env_release
            };
            self.auto_gain = scrub_f32(self.auto_gain + ag_coeff * (target - self.auto_gain));

            let gl = xl * self.auto_gain;
            let gr = xr * self.auto_gain;

            // 4) 2x oversampled drive + soft clip
            let mut acc_l = 0.0_f32;
            let mut acc_r = 0.0_f32;
            for phase in 0..2 {
                let is_top = phase == 1;
                let sl = Self::halfband_interp(self.os_up_l[0], gl, is_top);
                let sr = Self::halfband_interp(self.os_up_r[0], gr, is_top);
                if is_top {
                    self.os_up_l[0] = gl;
                    self.os_up_r[0] = gr;
                }
                let cl = tanh_approx_f32(sl * drive + bias) - bias_dc;
                let cr = tanh_approx_f32(sr * drive + bias) - bias_dc;
                // post anti-alias one-pole LP in 2x domain
                self.os_dn_lp_l = scrub_f32(self.os_dn_lp_l + os_lp * (cl - self.os_dn_lp_l));
                self.os_dn_lp_r = scrub_f32(self.os_dn_lp_r + os_lp * (cr - self.os_dn_lp_r));
                acc_l = self.os_dn_lp_l;
                acc_r = self.os_dn_lp_r;
            }

            // 5) tone LP
            self.tone_l = scrub_f32(self.tone_l + tone * (acc_l - self.tone_l));
            self.tone_r = scrub_f32(self.tone_r + tone * (acc_r - self.tone_r));

            left[i] = (dl * dry) + (self.tone_l * out_gain * wet);
            right[i] = (dr * dry) + (self.tone_r * out_gain * wet);
        }

        let _ = scrub_stereo_block(left, right);
        let out_peak = stereo_peak(left, right);

        if in_peak >= SILENCE_THRESHOLD_LINEAR {
            self.tail_state = TailState::Active;
        } else if out_peak < SILENCE_THRESHOLD_LINEAR {
            self.reset();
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
        self.pre_lp_l = 0.0;
        self.pre_lp_r = 0.0;
        self.tone_l = 0.0;
        self.tone_r = 0.0;
        self.auto_gain = 1.0;
        self.auto_env = 0.0;
        self.os_up_l = [0.0; 2];
        self.os_up_r = [0.0; 2];
        self.os_dn_lp_l = 0.0;
        self.os_dn_lp_r = 0.0;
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
///
/// Clean-slate B1 enhancement: explicit pre/post filter placement, preamp drive,
/// bitcrush + sample-and-hold, and noise gate (envelope-based) for low-level silence.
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
    gate_env: f32,
    gate_open: f32,
    gate_threshold: f32,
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
            gate_env: 0.0,
            gate_open: 1.0,
            gate_threshold: 0.0,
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

    /// Set noise-gate threshold (`0.0` disables). Typical `0.002..0.05`.
    pub fn set_gate_threshold(&mut self, threshold: f32) {
        self.gate_threshold = clamp_f32(threshold, 0.0, 0.5);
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
        let gate_th = self.gate_threshold;
        let gate_attack = one_pole_coeff(8.0, self.sample_rate);
        let gate_release = one_pole_coeff(60.0, self.sample_rate);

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

            // Noise gate: envelope follower controls hold/update and wet gain.
            let det = abs_f32(xl).max(abs_f32(xr));
            let env_c = if det > self.gate_env {
                gate_attack
            } else {
                gate_release
            };
            self.gate_env = scrub_f32(self.gate_env + env_c * (det - self.gate_env));
            let gate_target = if gate_th <= 0.0 || self.gate_env >= gate_th {
                1.0
            } else {
                0.0
            };
            let gate_c = if gate_target > self.gate_open {
                gate_attack
            } else {
                gate_release
            };
            self.gate_open = scrub_f32(self.gate_open + gate_c * (gate_target - self.gate_open));

            self.hold_phase += step_inc;
            if self.hold_phase >= 1.0 {
                self.hold_phase -= floor_f32(self.hold_phase);
                let d = if use_dither { self.next_dither() } else { 0.0 };
                let src_l = if self.gate_open < 0.001 { 0.0 } else { xl };
                let src_r = if self.gate_open < 0.001 { 0.0 } else { xr };
                self.held_l = Self::quantize(src_l + d, levels, inv_levels);
                self.held_r = Self::quantize(src_r + d, levels, inv_levels);
            }

            let mut wl = self.held_l * self.gate_open;
            let mut wr = self.held_r * self.gate_open;
            if post_filt {
                wl = self.svf_l.process_sample(wl);
                wr = self.svf_r.process_sample(wr);
            }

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
            self.gate_env = 0.0;
            self.gate_open = if self.gate_threshold > 0.0 { 0.0 } else { 1.0 };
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
        self.gate_env = 0.0;
        self.gate_open = if self.gate_threshold > 0.0 { 0.0 } else { 1.0 };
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

// ============================================================================
// StockLofiFx (Lo-Fi: pre-filter + preamp drive + bitcrush + decimation + post LP + gate)
// ============================================================================

#[derive(Copy, Clone, Debug)]
pub struct StockLofiFx {
    sample_rate: f32,
    params: FxParams,
    pre_lp_coeff: f32,
    pre_hp_coeff: f32,
    drive: f32,
    quant_levels: f32,
    inv_quant_levels: f32,
    downsample_factor: f32,
    dither_amt: f32,
    post_lp_coeff: f32,
    output_gain: f32,
    mix: f32,
    pre_lp_l: f32,
    pre_lp_r: f32,
    pre_hp_l: f32,
    pre_hp_r: f32,
    post_lp_l: f32,
    post_lp_r: f32,
    hold_phase: f32,
    held_l: f32,
    held_r: f32,
    gate_env: f32,
    gate_open: f32,
    gate_threshold: f32,
    gate_attack_coeff: f32,
    gate_release_coeff: f32,
    prng: u32,
    drive_override: bool,
    last_k0: f32,
    tail_state: TailState,
}

impl StockLofiFx {
    pub fn new(sample_rate: f32) -> Self {
        let sr = sanitize_sample_rate(sample_rate);
        let mut fx = Self {
            sample_rate: sr,
            params: FxParams([0.5, 0.5, 0.25, 0.5, 0.65, 1.0]),
            pre_lp_coeff: 1.0,
            pre_hp_coeff: 0.0,
            drive: 2.0,
            quant_levels: 16.0,
            inv_quant_levels: 1.0 / 16.0,
            downsample_factor: 8.0,
            dither_amt: 0.0,
            post_lp_coeff: 0.5,
            output_gain: 1.0,
            mix: 1.0,
            pre_lp_l: 0.0,
            pre_lp_r: 0.0,
            pre_hp_l: 0.0,
            pre_hp_r: 0.0,
            post_lp_l: 0.0,
            post_lp_r: 0.0,
            hold_phase: 0.0,
            held_l: 0.0,
            held_r: 0.0,
            gate_env: 0.0,
            gate_open: 1.0,
            gate_threshold: 0.005,
            gate_attack_coeff: one_pole_coeff(8.0, sr),
            gate_release_coeff: one_pole_coeff(60.0, sr),
            prng: 0x0B17_C205,
            drive_override: false,
            last_k0: 0.5,
            tail_state: TailState::Sleeping,
        };
        fx.apply_params();
        fx
    }

    pub fn new_44k1() -> Self {
        Self::new(SAMPLE_RATE_F32)
    }

    pub fn set_preamp_drive(&mut self, drive: f32) {
        self.drive = clamp_f32(drive, 1.0, 12.0);
        self.drive_override = true;
    }

    pub fn set_gate_threshold(&mut self, threshold: f32) {
        self.gate_threshold = clamp_f32(threshold, 0.0, 0.5);
    }

    pub fn visual_snapshot(&self) -> FxVisualSnapshot {
        let mut snap = FxVisualSnapshot::empty();
        snap.filter_cutoff_hz = 0.0;
        snap
    }

    fn apply_params(&mut self) {
        let k0 = self.params.get(0);
        if abs_f32(k0 - self.last_k0) > 1.0e-6 {
            self.drive_override = false;
        }
        self.last_k0 = k0;
        let bits = 16.0 - k0 * 14.0;
        let levels = exp2_f32(bits - 1.0).clamp(2.0, 32_768.0);
        self.quant_levels = levels;
        self.inv_quant_levels = 1.0 / levels;

        self.downsample_factor = 1.0 + self.params.get(1) * 31.0;
        self.dither_amt = self.params.get(2);

        let pre_hz = map_exp_freq(self.params.get(3), 200.0, 20_000.0);
        self.pre_lp_coeff = one_pole_coeff(pre_hz, self.sample_rate);
        let post_hz = map_exp_freq(self.params.get(3), 200.0, 12_000.0);
        self.post_lp_coeff = one_pole_coeff(post_hz, self.sample_rate);

        let hp_norm = self.params.get(4) * 0.5;
        self.pre_hp_coeff = if hp_norm <= 0.001 {
            0.0
        } else {
            let hp_hz = map_exp_freq(hp_norm, 20.0, 500.0);
            one_pole_coeff(hp_hz, self.sample_rate)
        };

        if !self.drive_override {
            self.drive = 1.0 + k0 * 4.0;
            if self.drive < 1.0 {
                self.drive = 1.0;
            }
        }
        self.output_gain = self.params.get(4) * 1.5 + 0.1;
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

impl Default for StockLofiFx {
    fn default() -> Self {
        Self::new_44k1()
    }
}

impl FxProcessor for StockLofiFx {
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
        let drive = self.drive;
        let wet = self.mix;
        let dry = 1.0 - wet;
        let pre_lp = self.pre_lp_coeff;
        let pre_hp = self.pre_hp_coeff;
        let post_lp = self.post_lp_coeff;
        let gate_th = self.gate_threshold;
        let gate_attack = self.gate_attack_coeff;
        let gate_release = self.gate_release_coeff;
        let use_dither = self.dither_amt > 0.001 && in_peak >= SILENCE_THRESHOLD_LINEAR;

        for i in 0..BLOCK_FRAMES {
            let dl = scrub_f32(left[i]);
            let dr = scrub_f32(right[i]);

            // Pre HPF
            let (mut xl, mut xr) = if pre_hp > 0.0 {
                self.pre_hp_l = scrub_f32(self.pre_hp_l + pre_hp * (dl - self.pre_hp_l));
                self.pre_hp_r = scrub_f32(self.pre_hp_r + pre_hp * (dr - self.pre_hp_r));
                (dl - self.pre_hp_l, dr - self.pre_hp_r)
            } else {
                (dl, dr)
            };

            // Pre LPF
            self.pre_lp_l = scrub_f32(self.pre_lp_l + pre_lp * (xl - self.pre_lp_l));
            self.pre_lp_r = scrub_f32(self.pre_lp_r + pre_lp * (xr - self.pre_lp_r));
            xl = self.pre_lp_l;
            xr = self.pre_lp_r;

            // Preamp drive
            xl = tanh_approx_f32(xl * drive);
            xr = tanh_approx_f32(xr * drive);

            // Smooth noise gate
            let det = abs_f32(xl).max(abs_f32(xr));
            let env_c = if det > self.gate_env {
                gate_attack
            } else {
                gate_release
            };
            self.gate_env = scrub_f32(self.gate_env + env_c * (det - self.gate_env));
            let gate_target = if gate_th <= 0.0 || self.gate_env >= gate_th {
                1.0
            } else {
                0.0
            };
            let gate_c = if gate_target > self.gate_open {
                gate_attack
            } else {
                gate_release
            };
            self.gate_open = scrub_f32(self.gate_open + gate_c * (gate_target - self.gate_open));

            // Decimation sample & hold
            self.hold_phase += step_inc;
            if self.hold_phase >= 1.0 {
                self.hold_phase -= floor_f32(self.hold_phase);
                let d = if use_dither { self.next_dither() } else { 0.0 };
                let src_l = if self.gate_open < 0.001 { 0.0 } else { xl };
                let src_r = if self.gate_open < 0.001 { 0.0 } else { xr };
                self.held_l = Self::quantize(src_l + d, levels, inv_levels);
                self.held_r = Self::quantize(src_r + d, levels, inv_levels);
            }

            let mut wl = self.held_l * self.gate_open;
            let mut wr = self.held_r * self.gate_open;

            // Post LPF
            self.post_lp_l = scrub_f32(self.post_lp_l + post_lp * (wl - self.post_lp_l));
            self.post_lp_r = scrub_f32(self.post_lp_r + post_lp * (wr - self.post_lp_r));
            wl = self.post_lp_l;
            wr = self.post_lp_r;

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
            self.gate_env = 0.0;
            self.gate_open = if self.gate_threshold > 0.0 { 0.0 } else { 1.0 };
            self.pre_lp_l = 0.0;
            self.pre_lp_r = 0.0;
            self.pre_hp_l = 0.0;
            self.pre_hp_r = 0.0;
            self.post_lp_l = 0.0;
            self.post_lp_r = 0.0;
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
        self.pre_lp_l = 0.0;
        self.pre_lp_r = 0.0;
        self.pre_hp_l = 0.0;
        self.pre_hp_r = 0.0;
        self.post_lp_l = 0.0;
        self.post_lp_r = 0.0;
        self.hold_phase = 0.0;
        self.held_l = 0.0;
        self.held_r = 0.0;
        self.gate_env = 0.0;
        self.gate_open = if self.gate_threshold > 0.0 { 0.0 } else { 1.0 };
        self.prng = 0x0B17_C205;
        self.tail_state = TailState::Sleeping;
    }
}

// ============================================================================
// StockEq2Fx (2-Band Parametric Peaking/Shelf Biquad EQ)
// ============================================================================

fn design_eq2_biquad(
    band: EqBandParams,
    sample_rate: f32,
    prev_z1: f32,
    prev_z2: f32,
) -> NeonBiquad {
    if !band.enabled || abs_f32(band.gain_db) < 1.0e-3 {
        return NeonBiquad {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
            z1: scrub_f32(prev_z1),
            z2: scrub_f32(prev_z2),
        };
    }

    let sr = sanitize_sample_rate(sample_rate);
    let max_fc = (sr * 0.45).min(20_000.0);
    let fc = clamp_f32(band.freq_hz, 20.0, max_fc);
    let q = clamp_f32(band.q, 0.3, 12.0);
    let gain_db = clamp_f32(band.gain_db, -18.0, 18.0);

    let a = db_to_linear(gain_db * 0.5).max(1.0e-3);
    let w0 = TAU * fc / sr;
    let cos_w0 = cos_f32(w0);
    let sin_w0 = sin_f32(w0);
    let alpha = sin_w0 / (2.0 * q);

    let (b0, b1, b2, a0, a1, a2) = match band.kind {
        EqBandKind::Peak => (
            1.0 + alpha * a,
            -2.0 * cos_w0,
            1.0 - alpha * a,
            1.0 + alpha / a,
            -2.0 * cos_w0,
            1.0 - alpha / a,
        ),
        EqBandKind::LowShelf => {
            let beta = 2.0 * sqrt_f32(a) * alpha;
            let ap1 = a + 1.0;
            let am1 = a - 1.0;
            (
                a * (ap1 - am1 * cos_w0 + beta),
                2.0 * a * (am1 - ap1 * cos_w0),
                a * (ap1 - am1 * cos_w0 - beta),
                ap1 + am1 * cos_w0 + beta,
                -2.0 * (am1 + ap1 * cos_w0),
                ap1 + am1 * cos_w0 - beta,
            )
        }
        EqBandKind::HighShelf => {
            let beta = 2.0 * sqrt_f32(a) * alpha;
            let ap1 = a + 1.0;
            let am1 = a - 1.0;
            (
                a * (ap1 + am1 * cos_w0 + beta),
                -2.0 * a * (am1 + ap1 * cos_w0),
                a * (ap1 + am1 * cos_w0 - beta),
                ap1 - am1 * cos_w0 + beta,
                2.0 * (am1 - ap1 * cos_w0),
                ap1 - am1 * cos_w0 - beta,
            )
        }
    };

    if abs_f32(a0) < 1.0e-9 {
        return NeonBiquad {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
            z1: 0.0,
            z2: 0.0,
        };
    }

    let inv_a0 = 1.0 / a0;
    NeonBiquad {
        b0: scrub_f32(b0 * inv_a0),
        b1: scrub_f32(b1 * inv_a0),
        b2: scrub_f32(b2 * inv_a0),
        a1: scrub_f32(a1 * inv_a0),
        a2: scrub_f32(a2 * inv_a0),
        z1: scrub_f32(prev_z1),
        z2: scrub_f32(prev_z2),
    }
}

#[derive(Copy, Clone, Debug)]
pub struct StockEq2Fx {
    sample_rate: f32,
    band_params: [EqBandParams; 2],
    left_bq: [NeonBiquad; 2],
    right_bq: [NeonBiquad; 2],
    params: FxParams,
    mix: f32,
    tail_state: TailState,
}

impl StockEq2Fx {
    pub fn new(sample_rate: f32) -> Self {
        let sr = sanitize_sample_rate(sample_rate);
        let bands = [
            EqBandParams::new(EqBandKind::Peak, 500.0, 0.0, 1.0, true),
            EqBandParams::new(EqBandKind::Peak, 2_500.0, 0.0, 1.0, true),
        ];
        let mut fx = Self {
            sample_rate: sr,
            band_params: bands,
            left_bq: [NeonBiquad::default(); 2],
            right_bq: [NeonBiquad::default(); 2],
            params: FxParams([0.5, 0.5, 0.5, 0.5, 0.5, 1.0]),
            mix: 1.0,
            tail_state: TailState::Sleeping,
        };
        fx.rebuild_all_coeffs();
        fx
    }

    pub fn new_44k1() -> Self {
        Self::new(SAMPLE_RATE_F32)
    }

    pub fn set_band(&mut self, band_idx: usize, freq_hz: f32, gain_db: f32, q: f32) -> bool {
        if band_idx >= 2 {
            return false;
        }
        let kind = self.band_params[band_idx].kind;
        let enabled = self.band_params[band_idx].enabled;
        self.band_params[band_idx] = EqBandParams::new(kind, freq_hz, gain_db, q, enabled);
        self.rebuild_band(band_idx);
        true
    }

    pub fn set_band_kind(&mut self, band_idx: usize, kind: EqBandKind) -> bool {
        if band_idx >= 2 {
            return false;
        }
        let p = self.band_params[band_idx];
        self.band_params[band_idx] = EqBandParams::new(kind, p.freq_hz, p.gain_db, p.q, p.enabled);
        self.rebuild_band(band_idx);
        true
    }

    pub fn set_band_enabled(&mut self, band_idx: usize, enabled: bool) -> bool {
        if band_idx >= 2 {
            return false;
        }
        self.band_params[band_idx].enabled = enabled;
        self.rebuild_band(band_idx);
        true
    }

    #[inline]
    pub fn band_params(&self, band_idx: usize) -> Option<EqBandParams> {
        self.band_params.get(band_idx).copied()
    }

    pub fn visual_snapshot(&self) -> FxVisualSnapshot {
        let mut snap = FxVisualSnapshot::empty();
        let mut arr = [NeonBiquad::default(); 4];
        arr[..2].copy_from_slice(&self.left_bq);
        arr[2].b0 = 1.0;
        arr[3].b0 = 1.0;
        snap.eq_curve = eval_eq_curve_64(&arr, self.sample_rate);
        snap
    }

    fn rebuild_band(&mut self, idx: usize) {
        let p = self.band_params[idx];
        self.left_bq[idx] = design_eq2_biquad(
            p,
            self.sample_rate,
            self.left_bq[idx].z1,
            self.left_bq[idx].z2,
        );
        self.right_bq[idx] = design_eq2_biquad(
            p,
            self.sample_rate,
            self.right_bq[idx].z1,
            self.right_bq[idx].z2,
        );
    }

    fn rebuild_all_coeffs(&mut self) {
        for idx in 0..2 {
            self.rebuild_band(idx);
        }
    }

    fn apply_params(&mut self) {
        // Band 0: K0 freq, K1 gain, K2 q
        let freq0 = map_exp_freq(self.params.get(0), 40.0, 4_000.0);
        let gain0 = (self.params.get(1) - 0.5) * 36.0;
        let q0 = 0.3 + self.params.get(2) * 11.7;
        // Band 1: K3 freq, K4 gain, K5? mix uses K5, q default from K? We'll set q1 fixed-ish from K2?
        let freq1 = map_exp_freq(self.params.get(3), 400.0, 16_000.0);
        let gain1 = (self.params.get(4) - 0.5) * 36.0;
        let q1 = 0.3 + self.params.get(2) * 11.7;
        self.mix = self.params.get(5);

        let kind0 = self.band_params[0].kind;
        let en0 = self.band_params[0].enabled;
        let kind1 = self.band_params[1].kind;
        let en1 = self.band_params[1].enabled;
        self.band_params[0] = EqBandParams::new(kind0, freq0, gain0, q0, en0);
        self.band_params[1] = EqBandParams::new(kind1, freq1, gain1, q1, en1);
        self.rebuild_all_coeffs();
    }
}

impl Default for StockEq2Fx {
    fn default() -> Self {
        Self::new_44k1()
    }
}

impl FxProcessor for StockEq2Fx {
    fn process_block(&mut self, left: &mut [f32; BLOCK_FRAMES], right: &mut [f32; BLOCK_FRAMES]) {
        let in_peak = stereo_peak(left, right);
        if in_peak < SILENCE_THRESHOLD_LINEAR && self.tail_state.is_sleeping() {
            let _ = scrub_stereo_block(left, right);
            return;
        }

        let mut wet_l = [0.0_f32; BLOCK_FRAMES];
        let mut wet_r = [0.0_f32; BLOCK_FRAMES];
        for i in 0..BLOCK_FRAMES {
            wet_l[i] = scrub_f32(left[i]);
            wet_r[i] = scrub_f32(right[i]);
        }

        for band in 0..2 {
            if self.band_params[band].enabled && abs_f32(self.band_params[band].gain_db) >= 1.0e-3 {
                biquad_process_stereo(
                    &mut self.left_bq[band],
                    &mut self.right_bq[band],
                    &mut wet_l,
                    &mut wet_r,
                );
            }
        }

        let wet = self.mix;
        let dry = 1.0 - wet;
        for i in 0..BLOCK_FRAMES {
            let dl = scrub_f32(left[i]);
            let dr = scrub_f32(right[i]);
            left[i] = dl * dry + wet_l[i] * wet;
            right[i] = dr * dry + wet_r[i] * wet;
        }

        let _ = scrub_stereo_block(left, right);
        let out_peak = stereo_peak(left, right);

        if in_peak >= SILENCE_THRESHOLD_LINEAR {
            self.tail_state = TailState::Active;
        } else if out_peak < SILENCE_THRESHOLD_LINEAR {
            for b in 0..2 {
                self.left_bq[b].z1 = 0.0;
                self.left_bq[b].z2 = 0.0;
                self.right_bq[b].z1 = 0.0;
                self.right_bq[b].z2 = 0.0;
            }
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
        for b in 0..2 {
            self.left_bq[b].z1 = 0.0;
            self.left_bq[b].z2 = 0.0;
            self.right_bq[b].z1 = 0.0;
            self.right_bq[b].z2 = 0.0;
        }
        self.tail_state = TailState::Sleeping;
    }
}

// ============================================================================
// StockCompFx (Compressor: Peak/RMS detector, soft/hard knee, look-ahead)
// ============================================================================

/// Detector mode for [`StockCompFx`].
#[repr(u8)]
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum StockCompDetectorMode {
    #[default]
    Peak = 0,
    Rms = 1,
}

/// Stereo feed-forward compressor with selectable Peak/RMS detection, soft/hard knee,
/// and a bounded zero-alloc look-ahead delay line (max 128 samples ~= 2.9 ms @ 44.1 kHz).
///
/// `FxParams`: `K1` Threshold, `K2` Ratio, `K3` Attack, `K4` Release,
/// `K5` Makeup Gain, `K6` Wet Mix.
#[derive(Copy, Clone, Debug)]
pub struct StockCompFx {
    sample_rate: f32,
    params: FxParams,
    threshold_db: f32,
    ratio: f32,
    attack_coeff: f32,
    release_coeff: f32,
    makeup_gain: f32,
    knee_db: f32,
    detector_mode: StockCompDetectorMode,
    lookahead_samples: usize,
    // RMS window (power)
    rms_acc: f32,
    rms_ring: [f32; 64],
    rms_idx: usize,
    // lookahead delay (stereo), fixed 128 samples
    la_l: [f32; 128],
    la_r: [f32; 128],
    la_idx: usize,
    // gain smoothing
    gain_db: f32,
    mix: f32,
    tail_state: TailState,
}

impl StockCompFx {
    pub const LOOKAHEAD_MAX: usize = 128;
    const RMS_WIN: usize = 64;

    pub fn new(sample_rate: f32) -> Self {
        let sr = sanitize_sample_rate(sample_rate);
        let mut fx = Self {
            sample_rate: sr,
            params: FxParams([0.6, 0.35, 0.2, 0.35, 0.2, 1.0]),
            threshold_db: -18.0,
            ratio: 4.0,
            attack_coeff: one_pole_coeff(10.0, sr),
            release_coeff: one_pole_coeff(120.0, sr),
            makeup_gain: 1.0,
            knee_db: 6.0,
            detector_mode: StockCompDetectorMode::Peak,
            lookahead_samples: 64,
            rms_acc: 0.0,
            rms_ring: [0.0; 64],
            rms_idx: 0,
            la_l: [0.0; 128],
            la_r: [0.0; 128],
            la_idx: 0,
            gain_db: 0.0,
            mix: 1.0,
            tail_state: TailState::Sleeping,
        };
        fx.apply_params();
        fx
    }

    pub fn new_44k1() -> Self {
        Self::new(SAMPLE_RATE_F32)
    }

    /// Select Peak or RMS detection mode.
    pub fn set_detector_mode(&mut self, mode: StockCompDetectorMode) {
        self.detector_mode = mode;
    }

    /// Set knee width in dB (`0.0` = hard knee, `>0` = soft knee). Clamped to `0..=24`.
    pub fn set_knee_db(&mut self, knee_db: f32) {
        self.knee_db = clamp_f32(knee_db, 0.0, 24.0);
    }

    /// Set look-ahead in samples (`0..=128`).
    pub fn set_lookahead_samples(&mut self, samples: usize) {
        self.lookahead_samples = if samples > Self::LOOKAHEAD_MAX {
            Self::LOOKAHEAD_MAX
        } else {
            samples
        };
    }

    #[inline]
    pub const fn detector_mode(&self) -> StockCompDetectorMode {
        self.detector_mode
    }

    #[inline]
    pub fn knee_db(&self) -> f32 {
        self.knee_db
    }

    #[inline]
    pub fn lookahead_samples(&self) -> usize {
        self.lookahead_samples
    }

    fn apply_params(&mut self) {
        // Threshold: -60..0 dB
        self.threshold_db = -60.0 + self.params.get(0) * 60.0;
        // Ratio: 1..20
        self.ratio = 1.0 + self.params.get(1) * 19.0;
        // Attack 0.1..100 ms, Release 10..1000 ms
        let atk_ms = 0.1 + self.params.get(2) * 99.9;
        let rel_ms = 10.0 + self.params.get(3) * 990.0;
        let atk_hz = 1000.0 / atk_ms;
        let rel_hz = 1000.0 / rel_ms;
        self.attack_coeff = one_pole_coeff(atk_hz, self.sample_rate);
        self.release_coeff = one_pole_coeff(rel_hz, self.sample_rate);
        // Makeup 0..24 dB
        let makeup_db = self.params.get(4) * 24.0;
        self.makeup_gain = db_to_linear(makeup_db);
        self.mix = self.params.get(5);
        // default soft-ish knee unless user overrides explicitly; keep stable mapping
        if self.knee_db <= 0.0 {
            // leave as-is (hard) only if explicitly set; default is 6dB from new()
        }
    }

    #[inline]
    fn compute_gain_reduction_db(&self, input_db: f32) -> f32 {
        let th = self.threshold_db;
        let ratio = self.ratio.max(1.0);
        let knee = self.knee_db;
        if knee <= 0.01 {
            // hard knee
            if input_db <= th {
                0.0
            } else {
                let over = input_db - th;
                let out_over = over / ratio;
                out_over - over // negative
            }
        } else {
            let half = knee * 0.5;
            let lower = th - half;
            let upper = th + half;
            if input_db <= lower {
                0.0
            } else if input_db >= upper {
                let over = input_db - th;
                let out_over = over / ratio;
                out_over - over
            } else {
                // soft knee quadratic region
                let x = input_db - lower;
                (1.0 / ratio - 1.0) * x * x / (2.0 * knee)
            }
        }
    }

    #[inline]
    fn detect_level_db(&mut self, l: f32, r: f32) -> f32 {
        let det = abs_f32(l).max(abs_f32(r));
        match self.detector_mode {
            StockCompDetectorMode::Peak => {
                let lin = det.max(1.0e-12);
                linear_to_db(lin)
            }
            StockCompDetectorMode::Rms => {
                let sq = scrub_f32(det * det);
                let old = self.rms_ring[self.rms_idx];
                self.rms_ring[self.rms_idx] = sq;
                self.rms_idx = (self.rms_idx + 1) % Self::RMS_WIN;
                self.rms_acc = scrub_f32(self.rms_acc - old + sq);
                let mean = (self.rms_acc / (Self::RMS_WIN as f32)).max(1.0e-12);
                // 10*log10(mean) = 20*log10(sqrt(mean))
                linear_to_db(sqrt_f32(mean))
            }
        }
    }
}

impl Default for StockCompFx {
    fn default() -> Self {
        Self::new_44k1()
    }
}

impl FxProcessor for StockCompFx {
    fn process_block(&mut self, left: &mut [f32; BLOCK_FRAMES], right: &mut [f32; BLOCK_FRAMES]) {
        let in_peak = stereo_peak(left, right);
        if in_peak < SILENCE_THRESHOLD_LINEAR && self.tail_state.is_sleeping() {
            let _ = scrub_stereo_block(left, right);
            return;
        }

        let wet = self.mix;
        let dry = 1.0 - wet;
        let makeup = self.makeup_gain;
        let atk = self.attack_coeff;
        let rel = self.release_coeff;
        let la = self.lookahead_samples.min(Self::LOOKAHEAD_MAX);
        let la_mask = Self::LOOKAHEAD_MAX - 1;

        for i in 0..BLOCK_FRAMES {
            let in_l = scrub_f32(left[i]);
            let in_r = scrub_f32(right[i]);

            // read delayed signal before overwriting current slot so `la == LOOKAHEAD_MAX` (128)
            // yields a full 128-sample delay instead of wrapping to 0-sample lookahead
            let (dl, dr) = if la == 0 {
                (in_l, in_r)
            } else {
                let read_idx = (self.la_idx + Self::LOOKAHEAD_MAX - la) & la_mask;
                (self.la_l[read_idx], self.la_r[read_idx])
            };

            // write to lookahead buffer
            self.la_l[self.la_idx] = in_l;
            self.la_r[self.la_idx] = in_r;

            // detector on current input (feed-forward)
            let level_db = self.detect_level_db(in_l, in_r);
            let gr_db = self.compute_gain_reduction_db(level_db); // <= 0

            // smooth gain (attack when more reduction, release when less)
            let coeff = if gr_db < self.gain_db { atk } else { rel };
            self.gain_db = scrub_f32(self.gain_db + coeff * (gr_db - self.gain_db));

            let gr_lin = db_to_linear(self.gain_db);

            let out_l = scrub_f32(dl * gr_lin * makeup);
            let out_r = scrub_f32(dr * gr_lin * makeup);

            left[i] = (dl * dry) + (out_l * wet);
            right[i] = (dr * dry) + (out_r * wet);

            self.la_idx = (self.la_idx + 1) & la_mask;
        }

        let _ = scrub_stereo_block(left, right);
        let out_peak = stereo_peak(left, right);

        if in_peak >= SILENCE_THRESHOLD_LINEAR {
            self.tail_state = TailState::Active;
        } else if out_peak < SILENCE_THRESHOLD_LINEAR && abs_f32(self.gain_db) < 0.01 {
            self.reset();
        } else {
            let current = match self.tail_state {
                TailState::Active => TailState::TailRemaining(4_410),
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
        self.rms_acc = 0.0;
        self.rms_ring = [0.0; 64];
        self.rms_idx = 0;
        self.la_l = [0.0; 128];
        self.la_r = [0.0; 128];
        self.la_idx = 0;
        self.gain_db = 0.0;
        self.tail_state = TailState::Sleeping;
    }
}

#[cfg(test)]
mod convergence_c37_fx_tests {
    use super::*;

    #[test]
    fn active_filter_applies_mode_and_spread_without_cutoff_change() {
        let mut fx = StockFilterFx::new_44k1();
        fx.set_params(FxParams::new([0.75, 0.15, 0.0, 0.0, 0.5, 1.0]));
        fx.tail_state = TailState::Active;
        assert_eq!(fx.mode(), SvfMode::LowPass);

        fx.set_params(FxParams::new([0.75, 0.15, 0.6, 0.0, 0.5, 1.0]));
        assert_eq!(fx.mode(), SvfMode::BandPass);
        assert_eq!(fx.left_svf.mode(), SvfMode::BandPass);
        assert_eq!(fx.right_svf.mode(), SvfMode::BandPass);

        fx.set_params(FxParams::new([0.75, 0.15, 0.6, 0.0, 0.75, 1.0]));
        assert!(fx.left_svf.cutoff_hz() < fx.right_svf.cutoff_hz());
    }

    #[test]
    fn active_digital_delay_accumulates_small_steps_against_cur_delay() {
        let mut fx = StockDelayFx::new_44k1();
        fx.tail_state = TailState::Active;
        let initial_l = fx.cur_delay_l;
        let initial_r = fx.cur_delay_r;
        let mut params = FxParams::new([0.35, 0.4, 0.65, 0.25, 0.1, 0.35]);
        let mut advanced = false;
        for _ in 0..200 {
            let next = params.get(0) + 0.00002;
            params.set(0, next);
            fx.set_params(params);
            if abs_f32(fx.cur_delay_l - initial_l) > 1.0e-6
                || abs_f32(fx.cur_delay_r - initial_r) > 1.0e-6
            {
                advanced = true;
            }
        }
        assert!(
            advanced,
            "cur_delay never advanced for accumulated small steps"
        );
        assert!(fx.target_delay_l > initial_l);
        assert!(abs_f32(fx.target_delay_l - fx.cur_delay_l) <= 0.5 + 1.0e-3);
    }
}

#[cfg(test)]
mod convergence_c38_stock_delay_tiny_cap_tests {
    use super::*;

    #[test]
    fn tiny_cap_path_scrubs_non_finite_and_subnormal_inputs() {
        let mut fx = StockDelayFx::new_44k1();
        let mut left = [0.25f32; BLOCK_FRAMES];
        let mut right = [-0.25f32; BLOCK_FRAMES];
        left[0] = f32::NAN;
        left[1] = f32::INFINITY;
        left[2] = f32::from_bits(0x0000_0001);
        right[0] = f32::NEG_INFINITY;
        right[1] = f32::from_bits(0x0000_0003);
        right[2] = f32::NAN;
        let mut buf_l = [0.0f32; 4];
        let mut buf_r = [0.0f32; 4];
        let mut write_idx = 5usize;

        fx.process_block_with_slices(
            &mut left,
            &mut right,
            &mut buf_l,
            &mut buf_r,
            &mut write_idx,
        );

        assert_eq!(write_idx, 5);
        assert_eq!(left[0], 0.0);
        assert_eq!(left[1], 0.0);
        assert_eq!(left[2], 0.0);
        assert_eq!(left[3], 0.25);
        assert_eq!(right[0], 0.0);
        assert_eq!(right[1], 0.0);
        assert_eq!(right[2], 0.0);
        assert_eq!(right[3], -0.25);
        assert!(left.iter().chain(right.iter()).all(|v| v.is_finite()));
    }
}

#[cfg(test)]
mod convergence_c39_fx_override_tests {
    use super::*;

    #[test]
    fn stock_delay_preserves_overrides_until_k3_k4_change() {
        let mut fx = StockDelayFx::new_44k1();
        fx.set_params(FxParams::new([0.35, 0.4, 0.65, 0.25, 0.1, 0.35]));
        fx.set_modulation(1.25, 17.0);
        fx.set_feedback_lo_cut_hz(400.0);
        let hp = fx.hp_coeff;
        assert_eq!(fx.mod_rate_hz, 1.25);
        assert_eq!(fx.mod_depth_samples, 17.0);

        fx.set_params(FxParams::new([0.5, 0.5, 0.65, 0.25, 0.9, 0.5]));
        assert_eq!(fx.mod_rate_hz, 1.25);
        assert_eq!(fx.mod_depth_samples, 17.0);
        assert_eq!(fx.hp_coeff, hp);

        fx.set_delay_ms(20.0);
        assert_eq!(fx.mod_rate_hz, 1.25);
        assert_eq!(fx.mod_depth_samples, 17.0);
        assert_eq!(fx.hp_coeff, hp);

        fx.set_params(FxParams::new([0.5, 0.5, 0.3, 0.25, 0.9, 0.5]));
        assert_ne!(fx.hp_coeff, hp);
        assert_eq!(fx.mod_rate_hz, 1.25);
        assert_eq!(fx.mod_depth_samples, 17.0);

        fx.set_params(FxParams::new([0.5, 0.5, 0.3, 0.8, 0.9, 0.5]));
        assert!(abs_f32(fx.mod_rate_hz - (0.15 + 0.8 * 0.6)) < 1.0e-6);
        assert!(abs_f32(fx.mod_depth_samples - 0.9 * 18.0) < 1.0e-6);
    }

    #[test]
    fn stock_lofi_preserves_preamp_drive_until_k0_change() {
        let mut fx = StockLofiFx::new_44k1();
        fx.set_params(FxParams::new([0.5, 0.5, 0.25, 0.5, 0.65, 1.0]));
        fx.set_preamp_drive(9.0);
        assert_eq!(fx.drive, 9.0);

        fx.set_params(FxParams::new([0.5, 0.7, 0.4, 0.2, 0.1, 0.8]));
        assert_eq!(fx.drive, 9.0);

        fx.set_params(FxParams::new([0.2, 0.7, 0.4, 0.2, 0.1, 0.8]));
        assert!(abs_f32(fx.drive - (1.0 + 0.2 * 4.0)) < 1.0e-6);
    }
}
