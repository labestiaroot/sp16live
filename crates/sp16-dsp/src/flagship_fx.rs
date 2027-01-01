//! 7 New Flagship `#![no_std]` Zero-Allocation DSP FX Algorithms:
//! 1. [`FlangerFx`] — Tempo-synced LFO, bipolar depth & feedback, soft-knee feedback saturation.
//! 2. [`PhaserFx`] — 6-stage cascaded allpass, feedback LP, cubic triangle LFO, tempo sync.
//! 3. [`VintagePitchFx`] — Eventide-style 10-bit μ-law companded harmonizer with splice crossfade & `AGE` macro.
//! 4. [`AutoFilterFx`] — Envelope follower + tempo-synced LFO + 12/24 dB/oct ZDF SVF.
//! 5. [`MasterLimiterFx`] — 2 ms (`88`-sample) look-ahead 4x true-peak bounded ring-buffer brickwall limiter.
//! 6. [`BeatRepeatFx`] — Tempo-synced live glitch / stutter / gate / pitch-drop repeat FX (+ 4s `DelayBuffer`).
//! 7. [`UtilityFx`] — Gain, M/S width, bass-mono SVF HPF, L/R phase invert, pan, DC block + live correlation meter.

use crate::fx::{FxParams, FxProcessor, TailState, SILENCE_THRESHOLD_LINEAR};
use crate::fx_visual::{
    eval_svf_curve_64, DelayBuffer, FilterSlope, FxVisualSnapshot, TempoDivision, FX_VISUAL_BINS,
};
use crate::lfo::{Lfo, LfoShape};
use crate::math::{
    abs_f32, clamp_f32, clamp_unit, db_to_linear, equal_power_gains, exp2_f32, floor_f32,
    floor_f64, linear_to_db, log2_approx_f32, map_exp_freq, one_pole_coeff, scrub_f32,
    scrub_stereo_block, semitones_to_ratio, sin_f32, sqrt_f32, tanh_approx_f32, time_const_coeff,
    PI,
};
use crate::neon_ffi;
use crate::svf::{SvfFilter, SvfMode};
use crate::{peak_abs, BLOCK_FRAMES, SAMPLE_RATE_F32};

/// Stereo flanger modulated delay buffer size (`2,048` samples ~= `46.4 ms` @ `44.1 kHz`).
pub const FLANGER_RING_LEN: usize = 2_048;
const FLANGER_RING_MASK: usize = FLANGER_RING_LEN - 1;

/// Number of cascaded 1st-order allpass stages per channel in [`PhaserFx`].
pub const PHASER_STAGES: usize = 6;

/// Dual-head pitch-shifter ring length in [`VintagePitchFx`] (`4,096` samples ~= `92.9 ms`).
pub const VINTAGE_PITCH_RING_LEN: usize = 4_096;
const VINTAGE_PITCH_RING_MASK: usize = VINTAGE_PITCH_RING_LEN - 1;

/// Look-ahead delay for [`MasterLimiterFx`] (`88` samples = `2.0 ms` @ `44.1 kHz`).
pub const LIMITER_LOOKAHEAD_SAMPLES: usize = 88;
/// Fixed bounded ring buffer capacity for [`MasterLimiterFx`] (`128` power of 2; immune to deque overflow).
pub const LIMITER_RING_LEN: usize = 128;
const LIMITER_RING_MASK: usize = LIMITER_RING_LEN - 1;

/// Inline capture ring size for [`BeatRepeatFx`] (`16,384` samples ~= `371.5 ms`; also supports 4s [`DelayBuffer`]).
pub const BEAT_REPEAT_RING_LEN: usize = 16_384;
/// Effective maximum inline slice length (`ring - 16` guard samples = `16,368`).
/// Longer divisions are clamped to this bound in inline mode and reported clamped in metadata.
pub const BEAT_REPEAT_INLINE_MAX_SLICE: usize = BEAT_REPEAT_RING_LEN - 16;
const BEAT_REPEAT_RING_MASK: usize = BEAT_REPEAT_RING_LEN - 1;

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
fn sanitize_sr(sr: f32) -> f32 {
    if sr >= 1_000.0 && sr.is_finite() {
        sr
    } else {
        SAMPLE_RATE_F32
    }
}

/// Soft-knee feedback limiter preserving linear gain below `knee` and gently saturating above.
#[inline]
fn knee_saturate(x: f32, knee: f32) -> f32 {
    let v = scrub_f32(x);
    let k = clamp_f32(knee, 0.1, 1.0);
    let a = abs_f32(v);
    if a <= k {
        v
    } else {
        let sign = if v >= 0.0 { 1.0 } else { -1.0 };
        let excess = a - k;
        let headroom = (1.0 - k).max(0.05);
        sign * (k + headroom * tanh_approx_f32(excess / headroom))
    }
}

/// Read fractional sample with 4-point Hermite interpolation from a power-of-2 ring buffer.
#[inline]
fn read_ring_hermite_pow2(buf: &[f32], mask: usize, write_idx: usize, delay: f32) -> f32 {
    let max_d = (mask.saturating_sub(3)) as f32;
    let clamped = clamp_f32(delay, 1.0, max_d);
    let whole = floor_f32(clamped) as usize;
    let frac = clamped - (whole as f32);
    let i0 = write_idx.wrapping_sub(whole.wrapping_sub(1)) & mask;
    let i1 = write_idx.wrapping_sub(whole) & mask;
    let i2 = write_idx.wrapping_sub(whole + 1) & mask;
    let i3 = write_idx.wrapping_sub(whole + 2) & mask;
    neon_ffi::hermite_interp_f32(buf[i0], buf[i1], buf[i2], buf[i3], frac)
}

// ============================================================================
// 1. FlangerFx (Tempo-Synced LFO, Bipolar Depth/Feedback, Soft-Knee Gain)
// ============================================================================

/// Flagship stereo Flanger with tempo-synced LFO, bipolar depth, bipolar feedback,
/// and musical soft-knee feedback saturation.
///
/// `FxParams`: `K1` Rate, `K2` Bipolar Depth (`0.5` = 0, `<0.5` inverted), `K3` Manual Delay
/// (`0.2..12 ms`), `K4` Bipolar Feedback (`0.5` = 0), `K5` Stereo Phase Spread, `K6` Wet Mix.
#[derive(Clone, Debug)]
pub struct FlangerFx {
    sample_rate: f32,
    buf_l: [f32; FLANGER_RING_LEN],
    buf_r: [f32; FLANGER_RING_LEN],
    write_idx: usize,
    lfo_l: Lfo,
    lfo_r: Lfo,
    tempo_sync: bool,
    bpm: f32,
    division: TempoDivision,
    params: FxParams,
    manual_delay_samples: f32,
    bipolar_depth: f32,
    feedback: f32,
    knee_gain: f32,
    phase_spread: f32,
    mix: f32,
    tail_state: TailState,
    tail_budget_samples: u32,
}

impl FlangerFx {
    pub fn new(sample_rate: f32) -> Self {
        let sr = sanitize_sr(sample_rate);
        let mut lfo_l = Lfo::new(sr);
        let mut lfo_r = Lfo::new(sr);
        lfo_l.set_shape(LfoShape::Triangle);
        lfo_r.set_shape(LfoShape::Triangle);
        lfo_r.sync_phase(0.25);

        let mut fx = Self {
            sample_rate: sr,
            buf_l: [0.0; FLANGER_RING_LEN],
            buf_r: [0.0; FLANGER_RING_LEN],
            write_idx: 0,
            lfo_l,
            lfo_r,
            tempo_sync: false,
            bpm: 120.0,
            division: TempoDivision::Bar1,
            params: FxParams([0.15, 0.80, 0.25, 0.72, 0.5, 0.5]),
            manual_delay_samples: 120.0,
            bipolar_depth: 0.6,
            feedback: 0.44,
            knee_gain: 0.75,
            phase_spread: 0.25,
            mix: 0.5,
            tail_state: TailState::Sleeping,
            tail_budget_samples: 4_096,
        };
        fx.apply_params();
        fx
    }

    pub fn new_44k1() -> Self {
        Self::new(SAMPLE_RATE_F32)
    }

    #[inline]
    pub const fn is_tempo_sync(&self) -> bool {
        self.tempo_sync
    }

    /// Enable or disable tempo-synced LFO rate.
    pub fn set_tempo_sync(&mut self, enabled: bool, bpm: f32, division: TempoDivision) {
        if !enabled && !self.tempo_sync {
            return;
        }
        self.tempo_sync = enabled;
        self.bpm = clamp_f32(bpm, 20.0, 300.0);
        self.division = division;
        self.apply_params();
    }

    /// Set feedback soft-knee threshold (`0.2..=0.95`).
    pub fn set_knee_gain(&mut self, knee: f32) {
        self.knee_gain = clamp_f32(knee, 0.2, 0.95);
    }

    /// Export real-time visual telemetry snapshot.
    pub fn visual_snapshot(&self) -> FxVisualSnapshot {
        let mut snap = FxVisualSnapshot::empty();
        snap.lfo_phase = self.lfo_l.phase();
        snap.lfo_value = self.lfo_l.last_value();
        snap.delay_tap_ms[0] = (self.manual_delay_samples * 1_000.0) / self.sample_rate;
        snap.delay_tap_gain[0] = abs_f32(self.bipolar_depth);
        snap.delay_feedback = abs_f32(self.feedback);
        snap
    }

    fn apply_params(&mut self) {
        if self.tempo_sync {
            let beats = self.division.beats();
            self.lfo_l.set_tempo_sync(true, self.bpm, beats);
            self.lfo_r.set_tempo_sync(true, self.bpm, beats);
        } else {
            let hz = 0.05 + self.params.get(0) * 9.95;
            self.lfo_l.set_rate_hz(hz);
            self.lfo_r.set_rate_hz(hz);
        }

        // K2 bipolar depth: 0.5 -> 0, 1.0 -> +1.0, 0.0 -> -1.0 (inverted wet polarity)
        self.bipolar_depth = clamp_f32((self.params.get(1) - 0.5) * 2.0, -1.0, 1.0);
        // K3 manual delay: 0.25..12.0 ms
        let manual_ms = 0.25 + self.params.get(2) * 11.75;
        self.manual_delay_samples =
            (manual_ms * 0.001 * self.sample_rate).clamp(2.0, (FLANGER_RING_LEN - 64) as f32);
        // K4 bipolar feedback: -0.92..+0.92
        self.feedback = clamp_f32((self.params.get(3) - 0.5) * 1.84, -0.92, 0.92);

        let new_spread = self.params.get(4) * 0.5;
        if abs_f32(new_spread - self.phase_spread) > 1.0e-4 {
            self.phase_spread = new_spread;
            self.lfo_r.sync_phase(self.lfo_l.phase() + new_spread);
        }
        self.mix = self.params.get(5);

        let fb_abs = abs_f32(self.feedback);
        let repeats = (11.5 / (1.0 - fb_abs).max(0.08)).clamp(1.0, 96.0);
        self.tail_budget_samples =
            ((self.manual_delay_samples * 2.0 * repeats) as u32).clamp(512, 88_200);
    }
}

impl Default for FlangerFx {
    fn default() -> Self {
        Self::new_44k1()
    }
}

impl FxProcessor for FlangerFx {
    fn process_block(&mut self, left: &mut [f32; BLOCK_FRAMES], right: &mut [f32; BLOCK_FRAMES]) {
        let in_peak = stereo_peak(left, right);
        if in_peak < SILENCE_THRESHOLD_LINEAR && self.tail_state.is_sleeping() {
            let _ = scrub_stereo_block(left, right);
            return;
        }

        let base = self.manual_delay_samples;
        let depth_abs = abs_f32(self.bipolar_depth);
        let depth_sign = if self.bipolar_depth < 0.0 { -1.0 } else { 1.0 };
        let sweep_samples = (depth_abs * 0.005 * self.sample_rate).clamp(0.0, 280.0);
        let fb = self.feedback;
        let knee = self.knee_gain;
        let wet = self.mix;
        let dry = 1.0 - wet;

        for i in 0..BLOCK_FRAMES {
            let in_l = scrub_f32(left[i]);
            let in_r = scrub_f32(right[i]);

            let mod_l = (self.lfo_l.next_sample() * 0.5 + 0.5) * sweep_samples;
            let mod_r = (self.lfo_r.next_sample() * 0.5 + 0.5) * sweep_samples;

            let tap_l = read_ring_hermite_pow2(
                &self.buf_l,
                FLANGER_RING_MASK,
                self.write_idx,
                base + mod_l,
            );
            let tap_r = read_ring_hermite_pow2(
                &self.buf_r,
                FLANGER_RING_MASK,
                self.write_idx,
                base + mod_r,
            );

            self.buf_l[self.write_idx] = knee_saturate(in_l + tap_l * fb, knee);
            self.buf_r[self.write_idx] = knee_saturate(in_r + tap_r * fb, knee);
            self.write_idx = (self.write_idx + 1) & FLANGER_RING_MASK;

            left[i] = in_l * dry + (tap_l * depth_sign) * wet;
            right[i] = in_r * dry + (tap_r * depth_sign) * wet;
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
// 2. PhaserFx (6-Stage Allpass, Feedback LP, Cubic Triangle LFO, Tempo Sync)
// ============================================================================

/// Flagship 6-stage stereo analog Phaser with feedback LP, smooth cubic-shaped triangle LFO,
/// and tempo sync.
///
/// `FxParams`: `K1` Rate, `K2` Depth, `K3` Center Freq (`120..5000 Hz`), `K4` Bipolar Feedback,
/// `K5` Feedback LP + Stereo Spread, `K6` Wet Mix.
#[derive(Copy, Clone, Debug)]
pub struct PhaserFx {
    sample_rate: f32,
    ap_x_l: [f32; PHASER_STAGES],
    ap_y_l: [f32; PHASER_STAGES],
    ap_x_r: [f32; PHASER_STAGES],
    ap_y_r: [f32; PHASER_STAGES],
    fb_lp_l: f32,
    fb_lp_r: f32,
    lfo_phase_l: f32,
    lfo_phase_r: f32,
    lfo_inc: f32,
    last_lfo: f32,
    tempo_sync: bool,
    bpm: f32,
    division: TempoDivision,
    params: FxParams,
    center_hz: f32,
    depth_oct: f32,
    feedback: f32,
    fb_lp_coeff: f32,
    phase_spread: f32,
    mix: f32,
    tail_state: TailState,
}

impl PhaserFx {
    pub fn new(sample_rate: f32) -> Self {
        let sr = sanitize_sr(sample_rate);
        let mut fx = Self {
            sample_rate: sr,
            ap_x_l: [0.0; PHASER_STAGES],
            ap_y_l: [0.0; PHASER_STAGES],
            ap_x_r: [0.0; PHASER_STAGES],
            ap_y_r: [0.0; PHASER_STAGES],
            fb_lp_l: 0.0,
            fb_lp_r: 0.0,
            lfo_phase_l: 0.0,
            lfo_phase_r: 0.25,
            lfo_inc: 0.5 / sr,
            last_lfo: 0.0,
            tempo_sync: false,
            bpm: 120.0,
            division: TempoDivision::Bar1,
            params: FxParams([0.18, 0.70, 0.45, 0.75, 0.65, 0.5]),
            center_hz: 900.0,
            depth_oct: 2.0,
            feedback: 0.45,
            fb_lp_coeff: one_pole_coeff(4_500.0, sr),
            phase_spread: 0.25,
            mix: 0.5,
            tail_state: TailState::Sleeping,
        };
        fx.apply_params();
        fx
    }

    pub fn new_44k1() -> Self {
        Self::new(SAMPLE_RATE_F32)
    }

    #[inline]
    pub const fn is_tempo_sync(&self) -> bool {
        self.tempo_sync
    }

    pub fn set_tempo_sync(&mut self, enabled: bool, bpm: f32, division: TempoDivision) {
        if !enabled && !self.tempo_sync {
            return;
        }
        self.tempo_sync = enabled;
        self.bpm = clamp_f32(bpm, 20.0, 300.0);
        self.division = division;
        self.apply_params();
    }

    /// Cubic-shaped smooth triangle wave in `[-1.0, 1.0]` (`1.5 * tri - 0.5 * tri^3`).
    #[inline]
    fn cubic_triangle(phase: f32) -> f32 {
        let p = phase - floor_f32(phase);
        let tri = if p < 0.25 {
            4.0 * p
        } else if p < 0.75 {
            2.0 - 4.0 * p
        } else {
            4.0 * p - 4.0
        };
        clamp_f32(1.5 * tri - 0.5 * tri * tri * tri, -1.0, 1.0)
    }

    /// Convert notch center frequency `fc` into stable 1st-order bilinear allpass coefficient.
    #[inline]
    fn allpass_coeff(fc_hz: f32, sr: f32) -> f32 {
        let clamped_fc = clamp_f32(fc_hz, 30.0, sr * 0.42);
        let t = crate::math::tan_f32(PI * clamped_fc / sr);
        clamp_f32((1.0 - t) / (1.0 + t), -0.97, 0.97)
    }

    pub fn visual_snapshot(&self) -> FxVisualSnapshot {
        let mut snap = FxVisualSnapshot::empty();
        snap.lfo_phase = self.lfo_phase_l;
        snap.lfo_value = self.last_lfo;
        snap.filter_cutoff_hz = self.center_hz;
        snap.filter_res = abs_f32(self.feedback);
        snap
    }

    fn apply_params(&mut self) {
        let hz = if self.tempo_sync {
            clamp_f32(self.division.to_hz(self.bpm), 0.05, 16.0)
        } else {
            0.05 + self.params.get(0) * 7.95
        };
        self.lfo_inc = scrub_f32(hz / self.sample_rate);
        self.depth_oct = self.params.get(1) * 3.0;
        self.center_hz = map_exp_freq(self.params.get(2), 120.0, 5_000.0);
        self.feedback = clamp_f32((self.params.get(3) - 0.5) * 1.76, -0.88, 0.88);
        let k5 = self.params.get(4);
        let fb_lp_hz = map_exp_freq(k5, 800.0, 14_000.0);
        self.fb_lp_coeff = one_pole_coeff(fb_lp_hz, self.sample_rate);
        let new_spread = k5 * 0.5;
        if abs_f32(new_spread - self.phase_spread) > 1.0e-4 {
            self.phase_spread = new_spread;
            let p = self.lfo_phase_l + new_spread;
            self.lfo_phase_r = p - floor_f32(p);
        }
        self.mix = self.params.get(5);
    }
}

impl Default for PhaserFx {
    fn default() -> Self {
        Self::new_44k1()
    }
}

impl FxProcessor for PhaserFx {
    fn process_block(&mut self, left: &mut [f32; BLOCK_FRAMES], right: &mut [f32; BLOCK_FRAMES]) {
        let in_peak = stereo_peak(left, right);
        if in_peak < SILENCE_THRESHOLD_LINEAR && self.tail_state.is_sleeping() {
            let _ = scrub_stereo_block(left, right);
            return;
        }

        let fb = self.feedback;
        let lp_c = self.fb_lp_coeff;
        let wet = self.mix;
        let dry = 1.0 - wet;

        for i in 0..BLOCK_FRAMES {
            let in_l = scrub_f32(left[i]);
            let in_r = scrub_f32(right[i]);

            let lfo_l = Self::cubic_triangle(self.lfo_phase_l);
            let lfo_r = Self::cubic_triangle(self.lfo_phase_r);
            self.last_lfo = lfo_l;

            self.lfo_phase_l += self.lfo_inc;
            if self.lfo_phase_l >= 1.0 {
                self.lfo_phase_l -= floor_f32(self.lfo_phase_l);
            }
            self.lfo_phase_r += self.lfo_inc;
            if self.lfo_phase_r >= 1.0 {
                self.lfo_phase_r -= floor_f32(self.lfo_phase_r);
            }

            let fc_l = self.center_hz * exp2_f32(lfo_l * self.depth_oct * 0.5);
            let fc_r = self.center_hz * exp2_f32(lfo_r * self.depth_oct * 0.5);
            let a_l = Self::allpass_coeff(fc_l, self.sample_rate);
            let a_r = Self::allpass_coeff(fc_r, self.sample_rate);

            // 6 cascaded 1st-order allpass stages with LP-filtered soft-saturated feedback.
            let mut yl = scrub_f32(in_l + tanh_approx_f32(self.fb_lp_l * fb));
            let mut yr = scrub_f32(in_r + tanh_approx_f32(self.fb_lp_r * fb));
            for st in 0..PHASER_STAGES {
                let nl = scrub_f32(-a_l * yl + self.ap_x_l[st] + a_l * self.ap_y_l[st]);
                self.ap_x_l[st] = yl;
                self.ap_y_l[st] = nl;
                yl = nl;

                let nr = scrub_f32(-a_r * yr + self.ap_x_r[st] + a_r * self.ap_y_r[st]);
                self.ap_x_r[st] = yr;
                self.ap_y_r[st] = nr;
                yr = nr;
            }

            self.fb_lp_l = scrub_f32(self.fb_lp_l + lp_c * (yl - self.fb_lp_l));
            self.fb_lp_r = scrub_f32(self.fb_lp_r + lp_c * (yr - self.fb_lp_r));

            left[i] = in_l * dry + (0.5 * (in_l + yl)) * wet;
            right[i] = in_r * dry + (0.5 * (in_r + yr)) * wet;
        }

        let _ = scrub_stereo_block(left, right);
        let out_peak = stereo_peak(left, right);

        if in_peak >= SILENCE_THRESHOLD_LINEAR {
            self.tail_state = TailState::Active;
        } else if out_peak < SILENCE_THRESHOLD_LINEAR {
            self.reset();
        } else {
            let current = match self.tail_state {
                TailState::Active => TailState::TailRemaining(2_048),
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
        self.ap_x_l.fill(0.0);
        self.ap_y_l.fill(0.0);
        self.ap_x_r.fill(0.0);
        self.ap_y_r.fill(0.0);
        self.fb_lp_l = 0.0;
        self.fb_lp_r = 0.0;
        self.lfo_phase_l = 0.0;
        self.lfo_phase_r = self.phase_spread;
        self.last_lfo = 0.0;
        self.tail_state = TailState::Sleeping;
    }
}

// ============================================================================
// 3. VintagePitchFx (Eventide-style 10-bit Companded Harmonizer + AGE Macro)
// ============================================================================

/// Eventide-inspired dual-head harmonizer / pitch shifter with 10-bit μ-law companding,
/// smooth Hann splice crossfade, cascading feedback, and `AGE` character macro.
///
/// `FxParams`: `K1` Pitch (`-12..+12 st`, 0.5 = 0 st), `K2` Fine (`-50..+50 cents`),
/// `K3` Feedback (`0..0.85`), `K4` Grain/Splice Window (`15..80 ms`), `K5` `AGE` Macro (`0..1`),
/// `K6` Wet Mix.
#[derive(Clone, Debug)]
pub struct VintagePitchFx {
    sample_rate: f32,
    buf_l: [f32; VINTAGE_PITCH_RING_LEN],
    buf_r: [f32; VINTAGE_PITCH_RING_LEN],
    write_idx: usize,
    phase_a: f32,
    lp_l: f32,
    lp_r: f32,
    prng: u32,
    params: FxParams,
    pitch_semitones: f32,
    fine_cents: f32,
    pitch_ratio: f32,
    window_samples: f32,
    feedback: f32,
    age: f32,
    lp_coeff: f32,
    mix: f32,
    tail_state: TailState,
    tail_budget_samples: u32,
}

impl VintagePitchFx {
    pub fn new(sample_rate: f32) -> Self {
        let sr = sanitize_sr(sample_rate);
        let mut fx = Self {
            sample_rate: sr,
            buf_l: [0.0; VINTAGE_PITCH_RING_LEN],
            buf_r: [0.0; VINTAGE_PITCH_RING_LEN],
            write_idx: 0,
            phase_a: 0.0,
            lp_l: 0.0,
            lp_r: 0.0,
            prng: 0x0910_0949,
            params: FxParams([0.5, 0.5, 0.2, 0.45, 0.35, 0.5]),
            pitch_semitones: 0.0,
            fine_cents: 0.0,
            pitch_ratio: 1.0,
            window_samples: 1_536.0,
            feedback: 0.2,
            age: 0.35,
            lp_coeff: 0.7,
            mix: 0.5,
            tail_state: TailState::Sleeping,
            tail_budget_samples: 16_384,
        };
        fx.apply_params();
        fx
    }

    pub fn new_44k1() -> Self {
        Self::new(SAMPLE_RATE_F32)
    }

    /// Set pitch shift directly (`-12.0..=+12.0` semitones, `-50.0..=+50.0` cents).
    pub fn set_pitch(&mut self, semitones: f32, fine_cents: f32) {
        self.pitch_semitones = clamp_f32(semitones, -12.0, 12.0);
        self.fine_cents = clamp_f32(fine_cents, -50.0, 50.0);
        self.pitch_ratio = semitones_to_ratio(self.pitch_semitones, self.fine_cents) as f32;
    }

    /// Set the `AGE` macro (`0.0` = clean modern, `1.0` = 10-bit μ-law companded + warm LP + jitter).
    pub fn set_age(&mut self, age: f32) {
        self.age = clamp_unit(age);
        let lp_hz = map_exp_freq(1.0 - self.age, 3_500.0, 20_000.0);
        self.lp_coeff = one_pole_coeff(lp_hz, self.sample_rate);
    }

    /// 10-bit μ-law companding (μ = 255, 512 signed amplitude levels per polarity).
    #[inline]
    fn compand_10bit_mulaw(x: f32) -> f32 {
        const MU: f32 = 255.0;
        const INV_LOG2_256: f32 = 1.0 / 8.0; // log2(1 + 255) = 8.0 exact!
        const HALF_LEVELS: f32 = 511.0; // 10-bit signed magnitude (sign + 9 bits)

        let v = clamp_f32(x, -1.0, 1.0);
        let a = abs_f32(v);
        if a <= 1.0e-6 {
            return 0.0;
        }
        let sign = if v >= 0.0 { 1.0 } else { -1.0 };
        // Compress: y = log2(1 + 255*|x|) / 8
        let y = clamp_unit(log2_approx_f32(1.0 + MU * a) * INV_LOG2_256);
        // Quantize to 10-bit precision
        let q = floor_f32(y * HALF_LEVELS + 0.5) / HALF_LEVELS;
        // Expand: |x_hat| = (2^(8*q) - 1) / 255
        let expanded = (exp2_f32(8.0 * q) - 1.0) / MU;
        scrub_f32(sign * clamp_unit(expanded))
    }

    #[inline]
    fn next_jitter(&mut self) -> f32 {
        let mut x = self.prng;
        if x == 0 {
            x = 0x0910_0949;
        }
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.prng = x;
        let u = ((x >> 8) as f32) * (1.0 / 16_777_215.0);
        (u - 0.5) * 2.0
    }

    pub fn visual_snapshot(&self) -> FxVisualSnapshot {
        let mut snap = FxVisualSnapshot::empty();
        snap.pitch_ratio = self.pitch_ratio;
        snap.pitch_semitones = self.pitch_semitones + self.fine_cents * 0.01;
        snap.pitch_age = self.age;
        snap.delay_feedback = self.feedback;
        snap
    }

    fn apply_params(&mut self) {
        self.pitch_semitones = clamp_f32((self.params.get(0) - 0.5) * 24.0, -12.0, 12.0);
        self.fine_cents = clamp_f32((self.params.get(1) - 0.5) * 100.0, -50.0, 50.0);
        self.pitch_ratio = semitones_to_ratio(self.pitch_semitones, self.fine_cents) as f32;
        self.feedback = clamp_f32(self.params.get(2) * 0.85, 0.0, 0.85);
        let win_ms = 15.0 + self.params.get(3) * 65.0; // 15..80 ms
        self.window_samples =
            (win_ms * 0.001 * self.sample_rate).clamp(256.0, (VINTAGE_PITCH_RING_LEN - 64) as f32);
        self.set_age(self.params.get(4));
        self.mix = self.params.get(5);

        let repeats = (11.5 / (1.0 - self.feedback).max(0.1)).clamp(1.0, 64.0);
        self.tail_budget_samples = ((self.window_samples * repeats) as u32).clamp(1_024, 132_300);
    }
}

impl Default for VintagePitchFx {
    fn default() -> Self {
        Self::new_44k1()
    }
}

impl FxProcessor for VintagePitchFx {
    fn process_block(&mut self, left: &mut [f32; BLOCK_FRAMES], right: &mut [f32; BLOCK_FRAMES]) {
        let in_peak = stereo_peak(left, right);
        if in_peak < SILENCE_THRESHOLD_LINEAR && self.tail_state.is_sleeping() {
            let _ = scrub_stereo_block(left, right);
            return;
        }

        let win = self.window_samples;
        // Phase advance rate per output sample: (1 - pitch_ratio) / win
        let phase_step = (1.0 - self.pitch_ratio) / win;
        let fb = self.feedback;
        let age = self.age;
        let lp_c = self.lp_coeff;
        let wet = self.mix;
        let dry = 1.0 - wet;

        for i in 0..BLOCK_FRAMES {
            let in_l = scrub_f32(left[i]);
            let in_r = scrub_f32(right[i]);

            // Subtle clock jitter when AGE > 0
            let jitter = if age > 0.02 {
                self.next_jitter() * age * 1.5
            } else {
                0.0
            };

            let pa = self.phase_a;
            let pb = pa + 0.5 - floor_f32(pa + 0.5);

            // Smooth raised-sine (sin^2) splice crossfade between dual read heads (sum == 1.0 exact!).
            let s_a = sin_f32(PI * pa);
            let w_a = s_a * s_a;
            let w_b = 1.0 - w_a;

            let d_a = (pa * win + 8.0 + jitter).clamp(2.0, (VINTAGE_PITCH_RING_LEN - 8) as f32);
            let d_b = (pb * win + 8.0 + jitter).clamp(2.0, (VINTAGE_PITCH_RING_LEN - 8) as f32);

            let tap_l =
                read_ring_hermite_pow2(&self.buf_l, VINTAGE_PITCH_RING_MASK, self.write_idx, d_a)
                    * w_a
                    + read_ring_hermite_pow2(
                        &self.buf_l,
                        VINTAGE_PITCH_RING_MASK,
                        self.write_idx,
                        d_b,
                    ) * w_b;
            let tap_r =
                read_ring_hermite_pow2(&self.buf_r, VINTAGE_PITCH_RING_MASK, self.write_idx, d_a)
                    * w_a
                    + read_ring_hermite_pow2(
                        &self.buf_r,
                        VINTAGE_PITCH_RING_MASK,
                        self.write_idx,
                        d_b,
                    ) * w_b;

            // Apply AGE macro: 10-bit μ-law compander + vintage anti-aliasing LP.
            let aged_l = if age > 0.005 {
                let comp = Self::compand_10bit_mulaw(tap_l);
                tap_l * (1.0 - age) + comp * age
            } else {
                tap_l
            };
            let aged_r = if age > 0.005 {
                let comp = Self::compand_10bit_mulaw(tap_r);
                tap_r * (1.0 - age) + comp * age
            } else {
                tap_r
            };

            self.lp_l = scrub_f32(self.lp_l + lp_c * (aged_l - self.lp_l));
            self.lp_r = scrub_f32(self.lp_r + lp_c * (aged_r - self.lp_r));

            self.buf_l[self.write_idx] = tanh_approx_f32(in_l + self.lp_l * fb);
            self.buf_r[self.write_idx] = tanh_approx_f32(in_r + self.lp_r * fb);
            self.write_idx = (self.write_idx + 1) & VINTAGE_PITCH_RING_MASK;

            // Advance head phase wrapped strictly into [0.0, 1.0)
            let mut next_pa = pa + phase_step;
            next_pa -= floor_f32(next_pa);
            self.phase_a = if next_pa < 0.0 || next_pa >= 1.0 {
                0.0
            } else {
                next_pa
            };

            left[i] = in_l * dry + self.lp_l * wet;
            right[i] = in_r * dry + self.lp_r * wet;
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
        self.phase_a = 0.0;
        self.lp_l = 0.0;
        self.lp_r = 0.0;
        self.prng = 0x0910_0949;
        self.tail_state = TailState::Sleeping;
    }
}

// ============================================================================
// 4. AutoFilterFx (Envelope Follower + Tempo-Synced LFO + 12/24 dB ZDF SVF)
// ============================================================================

/// Flagship stereo AutoFilter combining an envelope follower, tempo-synced LFO,
/// and switchable 12 dB / 24 dB/oct ZDF SVF.
///
/// `FxParams`: `K1` Base Cutoff (`20..20k Hz`), `K2` Resonance (`0..0.96`),
/// `K3` Envelope Amount (bipolar: `0.5` = 0, `>0.5` up, `<0.5` down),
/// `K4` LFO Rate, `K5` LFO Depth, `K6` Wet Mix.
#[derive(Copy, Clone, Debug)]
pub struct AutoFilterFx {
    sample_rate: f32,
    svf_l1: SvfFilter,
    svf_r1: SvfFilter,
    svf_l2: SvfFilter,
    svf_r2: SvfFilter,
    mode: SvfMode,
    slope: FilterSlope,
    lfo: Lfo,
    tempo_sync: bool,
    bpm: f32,
    division: TempoDivision,
    params: FxParams,
    base_cutoff_hz: f32,
    last_cutoff_hz: f32,
    resonance: f32,
    env_amount: f32,
    lfo_depth: f32,
    env_atk_coeff: f32,
    env_rel_coeff: f32,
    env_state: f32,
    mix: f32,
    tail_state: TailState,
}

impl AutoFilterFx {
    pub fn new(sample_rate: f32) -> Self {
        let sr = sanitize_sr(sample_rate);
        let mut fx = Self {
            sample_rate: sr,
            svf_l1: SvfFilter::new(sr),
            svf_r1: SvfFilter::new(sr),
            svf_l2: SvfFilter::new(sr),
            svf_r2: SvfFilter::new(sr),
            mode: SvfMode::LowPass,
            slope: FilterSlope::Slope24Db,
            lfo: Lfo::new(sr),
            tempo_sync: false,
            bpm: 120.0,
            division: TempoDivision::Quarter,
            params: FxParams([0.35, 0.45, 0.78, 0.25, 0.35, 1.0]),
            base_cutoff_hz: 600.0,
            last_cutoff_hz: 600.0,
            resonance: 0.45,
            env_amount: 0.56,
            lfo_depth: 0.35,
            env_atk_coeff: time_const_coeff(6.0, sr),
            env_rel_coeff: time_const_coeff(90.0, sr),
            env_state: 0.0,
            mix: 1.0,
            tail_state: TailState::Sleeping,
        };
        fx.apply_params();
        fx
    }

    pub fn new_44k1() -> Self {
        Self::new(SAMPLE_RATE_F32)
    }

    pub fn set_filter_mode(&mut self, mode: SvfMode) {
        self.mode = mode;
    }

    pub fn set_slope(&mut self, slope: FilterSlope) {
        self.slope = slope;
    }

    pub fn set_envelope_times_ms(&mut self, attack_ms: f32, release_ms: f32) {
        self.env_atk_coeff = time_const_coeff(clamp_f32(attack_ms, 0.5, 100.0), self.sample_rate);
        self.env_rel_coeff =
            time_const_coeff(clamp_f32(release_ms, 5.0, 1_000.0), self.sample_rate);
    }

    #[inline]
    pub const fn is_tempo_sync(&self) -> bool {
        self.tempo_sync
    }

    pub fn set_tempo_sync(&mut self, enabled: bool, bpm: f32, division: TempoDivision) {
        if !enabled && !self.tempo_sync {
            return;
        }
        self.tempo_sync = enabled;
        self.bpm = clamp_f32(bpm, 20.0, 300.0);
        self.division = division;
        self.apply_params();
    }

    #[inline]
    pub const fn slope(&self) -> FilterSlope {
        self.slope
    }

    #[inline]
    pub const fn current_cutoff_hz(&self) -> f32 {
        self.last_cutoff_hz
    }

    pub fn visual_snapshot(&self) -> FxVisualSnapshot {
        let mut snap = FxVisualSnapshot::empty();
        snap.filter_cutoff_hz = self.last_cutoff_hz;
        snap.filter_res = self.resonance;
        snap.filter_slope_24db = self.slope == FilterSlope::Slope24Db;
        snap.filter_curve = eval_svf_curve_64(
            self.mode,
            self.last_cutoff_hz,
            self.resonance,
            self.slope,
            self.sample_rate,
        );
        snap.lfo_phase = self.lfo.phase();
        snap.lfo_value = self.lfo.last_value();
        snap
    }

    fn apply_params(&mut self) {
        self.base_cutoff_hz = map_exp_freq(self.params.get(0), 20.0, 20_000.0);
        self.resonance = clamp_f32(self.params.get(1) * 0.96, 0.0, 0.96);
        self.env_amount = clamp_f32((self.params.get(2) - 0.5) * 2.0, -1.0, 1.0);
        if self.tempo_sync {
            self.lfo
                .set_tempo_sync(true, self.bpm, self.division.beats());
        } else {
            let hz = 0.05 + self.params.get(3) * 15.95;
            self.lfo.set_rate_hz(hz);
        }
        self.lfo_depth = self.params.get(4);
        self.mix = self.params.get(5);
    }
}

impl Default for AutoFilterFx {
    fn default() -> Self {
        Self::new_44k1()
    }
}

impl FxProcessor for AutoFilterFx {
    fn process_block(&mut self, left: &mut [f32; BLOCK_FRAMES], right: &mut [f32; BLOCK_FRAMES]) {
        let in_peak = stereo_peak(left, right);
        if in_peak < SILENCE_THRESHOLD_LINEAR && self.tail_state.is_sleeping() {
            let _ = scrub_stereo_block(left, right);
            return;
        }

        let atk = self.env_atk_coeff;
        let rel = self.env_rel_coeff;
        let env_amt = self.env_amount;
        let lfo_depth = self.lfo_depth;
        let base_fc = self.base_cutoff_hz;
        let res = self.resonance;
        let mode = self.mode;
        let is_24db = self.slope == FilterSlope::Slope24Db;
        let stage_res = if is_24db {
            clamp_f32(res * 0.85, 0.0, 0.92)
        } else {
            res
        };
        let wet = self.mix;
        let dry = 1.0 - wet;

        for i in 0..BLOCK_FRAMES {
            let dl = scrub_f32(left[i]);
            let dr = scrub_f32(right[i]);

            let det = abs_f32(dl).max(abs_f32(dr));
            let c = if det > self.env_state { atk } else { rel };
            self.env_state = scrub_f32(self.env_state + c * (det - self.env_state));

            let lfo_val = self.lfo.next_sample();
            let mod_oct = clamp_f32(
                self.env_state * env_amt * 5.0 + lfo_val * lfo_depth * 3.0,
                -5.0,
                5.0,
            );
            let fc = clamp_f32(
                base_fc * exp2_f32(mod_oct),
                20.0,
                (self.sample_rate * 0.48).min(20_000.0),
            );
            self.last_cutoff_hz = fc;

            // Update filter coefficients every 4 samples for smooth zero-zipper sweep + low CPU.
            if (i & 3) == 0 {
                self.svf_l1.set_params(mode, fc, stage_res);
                self.svf_r1.set_params(mode, fc, stage_res);
                if is_24db {
                    self.svf_l2.set_params(mode, fc, stage_res);
                    self.svf_r2.set_params(mode, fc, stage_res);
                }
            }

            let mut fl = self.svf_l1.process_sample(dl);
            let mut fr = self.svf_r1.process_sample(dr);
            if is_24db {
                fl = self.svf_l2.process_sample(fl);
                fr = self.svf_r2.process_sample(fr);
            }

            left[i] = dl * dry + fl * wet;
            right[i] = dr * dry + fr * wet;
        }

        let _ = scrub_stereo_block(left, right);
        let out_peak = stereo_peak(left, right);

        if in_peak >= SILENCE_THRESHOLD_LINEAR {
            self.tail_state = TailState::Active;
        } else if out_peak < SILENCE_THRESHOLD_LINEAR && self.env_state < SILENCE_THRESHOLD_LINEAR {
            self.reset();
        } else {
            let current = match self.tail_state {
                TailState::Active => TailState::TailRemaining(4_096),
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
        self.svf_l1.reset();
        self.svf_r1.reset();
        self.svf_l2.reset();
        self.svf_r2.reset();
        self.lfo.reset();
        self.last_cutoff_hz = self.base_cutoff_hz;
        self.env_state = 0.0;
        self.tail_state = TailState::Sleeping;
    }
}

#[inline]
fn limiter_soft_knee_gain(peak: f32, ceil: f32, knee: f32) -> f32 {
    if peak <= 0.0 || ceil <= 0.0 {
        return 1.0;
    }
    let k = clamp_f32(knee, 0.0, 1.0);
    if k <= 1.0e-6 {
        return if peak > ceil {
            clamp_f32(ceil / peak, 0.0, 1.0)
        } else {
            1.0
        };
    }
    let width_db = k * 6.0;
    let x_db = linear_to_db(peak);
    let thr_db = linear_to_db(ceil);
    let half = width_db * 0.5;
    let gr_db = if x_db <= thr_db - half {
        0.0
    } else if x_db < thr_db + half {
        let t = x_db - (thr_db - half);
        (t * t) / (2.0 * width_db)
    } else {
        x_db - thr_db
    };
    clamp_f32(db_to_linear(-gr_db), 0.0, 1.0)
}

#[inline]
fn deque_push_max_ring(
    seq_arr: &mut [u32; LIMITER_RING_LEN],
    val_arr: &mut [f32; LIMITER_RING_LEN],
    head: &mut usize,
    tail: &mut usize,
    seq: u32,
    val: f32,
) -> f32 {
    while *head != *tail {
        let age = seq.wrapping_sub(seq_arr[*head]);
        if age > LIMITER_LOOKAHEAD_SAMPLES as u32 {
            *head = (*head + 1) & LIMITER_RING_MASK;
        } else {
            break;
        }
    }
    while *head != *tail {
        let back = tail.wrapping_sub(1) & LIMITER_RING_MASK;
        if val_arr[back] <= val {
            *tail = back;
        } else {
            break;
        }
    }
    let next_tail = (*tail + 1) & LIMITER_RING_MASK;
    if next_tail == *head {
        *head = (*head + 1) & LIMITER_RING_MASK;
    }
    seq_arr[*tail] = seq;
    val_arr[*tail] = val;
    *tail = next_tail;
    val_arr[*head]
}

// ============================================================================
// 5. MasterLimiterFx (2 ms Look-Ahead 4x True-Peak Bounded Ring-Buffer Limiter)
// ============================================================================

/// Flagship Mastering Brickwall Limiter with **2 ms (`88`-sample) look-ahead**,
/// **4x oversampled Hermite true-peak detection**, and a strictly fixed-size bounded
/// monotonic ring-buffer max queue (immune to legacy `VecDeque` unbounded growth).
///
/// `FxParams`: `K1` Input Gain (`0..+18 dB`), `K2` Ceiling (`-6..0 dBFS`),
/// `K3` Release (`10..500 ms`), `K4` Soft-Clip Knee (`0..1`), `K5` Stereo Link (`0..1`),
/// `K6` Wet Mix (`0..1`).
#[derive(Copy, Clone, Debug)]
pub struct MasterLimiterFx {
    sample_rate: f32,
    delay_l: [f32; LIMITER_RING_LEN],
    delay_r: [f32; LIMITER_RING_LEN],
    write_idx: usize,
    // Fixed bounded monotonic max-deque storing (sample_seq, true_peak).
    deque_seq: [u32; LIMITER_RING_LEN],
    deque_val: [f32; LIMITER_RING_LEN],
    deque_head: usize,
    deque_tail: usize,
    deque_seq_r: [u32; LIMITER_RING_LEN],
    deque_val_r: [f32; LIMITER_RING_LEN],
    deque_head_r: usize,
    deque_tail_r: usize,
    sample_seq: u32,
    // 4-sample history per channel for 4x Hermite inter-sample true-peak detection.
    hist_l: [f32; 4],
    hist_r: [f32; 4],
    params: FxParams,
    input_gain_db: f32,
    input_gain_lin: f32,
    ceiling_db: f32,
    ceiling_lin: f32,
    release_ms: f32,
    attack_coeff: f32,
    release_coeff: f32,
    soft_knee: f32,
    mix: f32,
    gain_smooth: f32,
    gain_smooth_r: f32,
    input_level_db: f32,
    output_level_db: f32,
    gain_reduction_db: f32,
    true_peak_db: f32,
    tail_state: TailState,
}

impl MasterLimiterFx {
    pub fn new(sample_rate: f32) -> Self {
        let sr = sanitize_sr(sample_rate);
        let mut fx = Self {
            sample_rate: sr,
            delay_l: [0.0; LIMITER_RING_LEN],
            delay_r: [0.0; LIMITER_RING_LEN],
            write_idx: 0,
            deque_seq: [0; LIMITER_RING_LEN],
            deque_val: [0.0; LIMITER_RING_LEN],
            deque_head: 0,
            deque_tail: 0,
            deque_seq_r: [0; LIMITER_RING_LEN],
            deque_val_r: [0.0; LIMITER_RING_LEN],
            deque_head_r: 0,
            deque_tail_r: 0,
            sample_seq: 0,
            hist_l: [0.0; 4],
            hist_r: [0.0; 4],
            params: FxParams([0.0, 0.95, 0.20, 0.25, 1.0, 1.0]),
            input_gain_db: 0.0,
            input_gain_lin: 1.0,
            ceiling_db: -0.3,
            ceiling_lin: db_to_linear(-0.3),
            release_ms: 80.0,
            attack_coeff: 1.0,
            release_coeff: time_const_coeff(80.0, sr),
            soft_knee: 0.25,
            mix: 1.0,
            gain_smooth: 1.0,
            gain_smooth_r: 1.0,
            input_level_db: -120.0,
            output_level_db: -120.0,
            gain_reduction_db: 0.0,
            true_peak_db: -120.0,
            tail_state: TailState::Sleeping,
        };
        fx.update_coeffs();
        fx
    }

    pub fn new_44k1() -> Self {
        Self::new(SAMPLE_RATE_F32)
    }

    pub fn set_ceiling_db(&mut self, ceiling_db: f32) {
        self.ceiling_db = clamp_f32(ceiling_db, -12.0, 0.0);
        self.ceiling_lin = db_to_linear(self.ceiling_db);
    }

    pub fn set_input_gain_db(&mut self, gain_db: f32) {
        self.input_gain_db = clamp_f32(gain_db, -12.0, 24.0);
        self.input_gain_lin = db_to_linear(self.input_gain_db);
    }

    pub fn set_release_ms(&mut self, release_ms: f32) {
        self.release_ms = clamp_f32(release_ms, 5.0, 1_000.0);
        self.update_coeffs();
    }

    #[inline]
    pub const fn lookahead_samples(&self) -> usize {
        LIMITER_LOOKAHEAD_SAMPLES
    }

    #[inline]
    pub const fn input_level_db(&self) -> f32 {
        self.input_level_db
    }

    #[inline]
    pub const fn output_level_db(&self) -> f32 {
        self.output_level_db
    }

    #[inline]
    pub const fn gain_reduction_db(&self) -> f32 {
        self.gain_reduction_db
    }

    #[inline]
    pub const fn true_peak_db(&self) -> f32 {
        self.true_peak_db
    }

    #[inline]
    pub const fn ceiling_db(&self) -> f32 {
        self.ceiling_db
    }

    pub fn visual_snapshot(&self) -> FxVisualSnapshot {
        let mut snap = FxVisualSnapshot::empty();
        snap.comp_in_db = self.input_level_db;
        snap.comp_out_db = self.output_level_db;
        snap.comp_gr_db = self.gain_reduction_db;
        let denom = (FX_VISUAL_BINS - 1) as f32;
        for (i, slot) in snap.comp_transfer.iter_mut().enumerate() {
            let in_db = -60.0 + ((i as f32) / denom) * 60.0;
            let driven = in_db + self.input_gain_db;
            *slot = if driven > self.ceiling_db {
                self.ceiling_db
            } else {
                driven
            };
        }
        snap
    }

    fn update_coeffs(&mut self) {
        self.input_gain_lin = db_to_linear(self.input_gain_db);
        self.ceiling_lin = db_to_linear(self.ceiling_db);
        // Smooth look-ahead attack spanning ~0.7 ms (reaches target well before 2 ms peak arrives).
        self.attack_coeff = time_const_coeff(0.5, self.sample_rate);
        self.release_coeff = time_const_coeff(self.release_ms, self.sample_rate);
    }

    fn apply_params(&mut self) {
        self.input_gain_db = clamp_f32(self.params.get(0) * 18.0, 0.0, 18.0);
        self.ceiling_db = clamp_f32(-6.0 + self.params.get(1) * 6.0, -6.0, 0.0);
        self.release_ms = clamp_f32(10.0 + self.params.get(2) * 490.0, 10.0, 500.0);
        self.soft_knee = self.params.get(3);
        self.mix = self.params.get(5);
        self.update_coeffs();
    }

    /// 4x oversampled Hermite true-peak magnitude across the interval `[hist[1], hist[2]]`.
    #[inline]
    fn true_peak_4x(h: &[f32; 4]) -> f32 {
        let mut pk = abs_f32(h[1]).max(abs_f32(h[2]));
        for frac in [0.25_f32, 0.50_f32, 0.75_f32] {
            let v = neon_ffi::hermite_interp_f32(h[0], h[1], h[2], h[3], frac);
            let a = abs_f32(v);
            if a > pk {
                pk = a;
            }
        }
        pk
    }
}

impl Default for MasterLimiterFx {
    fn default() -> Self {
        Self::new_44k1()
    }
}

impl FxProcessor for MasterLimiterFx {
    fn process_block(&mut self, left: &mut [f32; BLOCK_FRAMES], right: &mut [f32; BLOCK_FRAMES]) {
        let in_peak = stereo_peak(left, right);
        if in_peak < SILENCE_THRESHOLD_LINEAR && self.tail_state.is_sleeping() {
            let _ = scrub_stereo_block(left, right);
            self.input_level_db = -120.0;
            self.output_level_db = -120.0;
            self.gain_reduction_db = 0.0;
            self.true_peak_db = -120.0;
            return;
        }

        let in_g = self.input_gain_lin;
        let ceil = self.ceiling_lin.max(1.0e-4);
        let atk = self.attack_coeff;
        let rel = self.release_coeff;
        let wet = self.mix;
        let dry = 1.0 - wet;
        let knee = clamp_unit(self.soft_knee);
        let link = clamp_unit(self.params.get(4));

        let mut blk_in_pk = 0.0_f32;
        let mut blk_out_pk = 0.0_f32;
        let mut blk_tp = 0.0_f32;
        let mut min_gain = 1.0_f32;

        for i in 0..BLOCK_FRAMES {
            let raw_l = scrub_f32(left[i]);
            let raw_r = scrub_f32(right[i]);
            let dl = scrub_f32(raw_l * in_g);
            let dr = scrub_f32(raw_r * in_g);

            let cur_l = abs_f32(dl);
            let cur_r = abs_f32(dr);
            let cur_in = cur_l.max(cur_r);
            if cur_in > blk_in_pk {
                blk_in_pk = cur_in;
            }

            // Shift 4-point history for 4x true-peak measurement.
            self.hist_l[0] = self.hist_l[1];
            self.hist_l[1] = self.hist_l[2];
            self.hist_l[2] = self.hist_l[3];
            self.hist_l[3] = dl;

            self.hist_r[0] = self.hist_r[1];
            self.hist_r[1] = self.hist_r[2];
            self.hist_r[2] = self.hist_r[3];
            self.hist_r[3] = dr;

            let tp_l = Self::true_peak_4x(&self.hist_l);
            let tp_r = Self::true_peak_4x(&self.hist_r);
            let tp = tp_l.max(tp_r);
            if tp > blk_tp {
                blk_tp = tp;
            }

            // Push into 2 ms (88-sample) look-ahead delay & bounded max-deques.
            self.delay_l[self.write_idx] = dl;
            self.delay_r[self.write_idx] = dr;
            let read_idx =
                self.write_idx.wrapping_sub(LIMITER_LOOKAHEAD_SAMPLES) & LIMITER_RING_MASK;
            self.write_idx = (self.write_idx + 1) & LIMITER_RING_MASK;

            let det_l = tp_l.max(cur_l);
            let det_r = tp_r.max(cur_r);
            let shared = det_l.max(det_r);
            let eff_l = shared * link + det_l * (1.0 - link);
            let eff_r = shared * link + det_r * (1.0 - link);

            self.sample_seq = self.sample_seq.wrapping_add(1);
            let win_l = deque_push_max_ring(
                &mut self.deque_seq,
                &mut self.deque_val,
                &mut self.deque_head,
                &mut self.deque_tail,
                self.sample_seq,
                eff_l,
            );
            let win_r = deque_push_max_ring(
                &mut self.deque_seq_r,
                &mut self.deque_val_r,
                &mut self.deque_head_r,
                &mut self.deque_tail_r,
                self.sample_seq,
                eff_r,
            );

            let target_gain_l = limiter_soft_knee_gain(win_l, ceil, knee);
            let target_gain_r = limiter_soft_knee_gain(win_r, ceil, knee);

            let coeff_l = if target_gain_l < self.gain_smooth {
                atk
            } else {
                rel
            };
            self.gain_smooth =
                scrub_f32(self.gain_smooth + coeff_l * (target_gain_l - self.gain_smooth));
            let coeff_r = if target_gain_r < self.gain_smooth_r {
                atk
            } else {
                rel
            };
            self.gain_smooth_r =
                scrub_f32(self.gain_smooth_r + coeff_r * (target_gain_r - self.gain_smooth_r));

            // Immediate brickwall guarantee against look-ahead samples.
            let del_l = scrub_f32(self.delay_l[read_idx]);
            let del_r = scrub_f32(self.delay_r[read_idx]);
            let del_pk_l = abs_f32(del_l);
            let del_pk_r = abs_f32(del_r);
            let hard_g_l = if del_pk_l * self.gain_smooth > ceil && del_pk_l > 1.0e-9 {
                ceil / del_pk_l
            } else {
                self.gain_smooth
            };
            let hard_g_r = if del_pk_r * self.gain_smooth_r > ceil && del_pk_r > 1.0e-9 {
                ceil / del_pk_r
            } else {
                self.gain_smooth_r
            };
            let hard_g = hard_g_l.min(hard_g_r);
            if hard_g < min_gain {
                min_gain = hard_g;
            }

            let lim_l = clamp_f32(del_l * hard_g_l, -ceil, ceil);
            let lim_r = clamp_f32(del_r * hard_g_r, -ceil, ceil);
            let out_l = del_l * dry + lim_l * wet;
            let out_r = del_r * dry + lim_r * wet;

            let op = abs_f32(out_l).max(abs_f32(out_r));
            if op > blk_out_pk {
                blk_out_pk = op;
            }
            left[i] = out_l;
            right[i] = out_r;
        }

        let _ = scrub_stereo_block(left, right);
        self.input_level_db = linear_to_db(blk_in_pk);
        self.output_level_db = linear_to_db(blk_out_pk);
        self.true_peak_db = linear_to_db(blk_tp);
        self.gain_reduction_db = clamp_f32(-linear_to_db(min_gain.max(1.0e-5)), 0.0, 96.0);

        if in_peak >= SILENCE_THRESHOLD_LINEAR {
            self.tail_state = TailState::Active;
        } else {
            let current = match self.tail_state {
                TailState::Active => {
                    let rel_samps = ((self.release_ms * 0.002 * self.sample_rate) as u32)
                        .saturating_add(LIMITER_LOOKAHEAD_SAMPLES as u32 + 128)
                        .clamp(256, 44_100);
                    TailState::TailRemaining(rel_samps)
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
        self.params = FxParams::normalized(p.0);
        self.apply_params();
    }

    fn reset(&mut self) {
        self.delay_l.fill(0.0);
        self.delay_r.fill(0.0);
        self.write_idx = 0;
        self.deque_seq.fill(0);
        self.deque_val.fill(0.0);
        self.deque_head = 0;
        self.deque_tail = 0;
        self.deque_seq_r.fill(0);
        self.deque_val_r.fill(0.0);
        self.deque_head_r = 0;
        self.deque_tail_r = 0;
        self.sample_seq = 0;
        self.hist_l = [0.0; 4];
        self.hist_r = [0.0; 4];
        self.gain_smooth = 1.0;
        self.gain_smooth_r = 1.0;
        self.input_level_db = -120.0;
        self.output_level_db = -120.0;
        self.gain_reduction_db = 0.0;
        self.true_peak_db = -120.0;
        self.tail_state = TailState::Sleeping;
    }
}

// ============================================================================
// 6. BeatRepeatFx (Tempo-Synced Live Glitch / Stutter / Gate / Pitch-Drop FX)
// ============================================================================

/// Flagship tempo-synced live glitch / stutter / gate / pitch-drop Beat Repeat FX.
///
/// Continuously captures live stereo input and, when engaged, loops a tempo-synced slice
/// with configurable gate duty cycle, clickless edge ramps, per-repeat downward pitch drop,
/// and optional external 4,000 ms [`DelayBuffer`] support for multi-bar stutters!
///
/// `FxParams`: `K1` Engage/Amount (`>0.05` active), `K2` Grid Division (`1/32..1/2`),
/// `K3` Gate Duty (`0.1..1.0`), `K4` Pitch Drop (`0..6 st/repeat`), `K5` Repeat Decay (`0..1`),
/// `K6` Wet Mix (`0..1`).
#[derive(Clone, Debug)]
pub struct BeatRepeatFx {
    sample_rate: f32,
    buf_l: [f32; BEAT_REPEAT_RING_LEN],
    buf_r: [f32; BEAT_REPEAT_RING_LEN],
    write_idx: usize,
    params: FxParams,
    bpm: f32,
    division: TempoDivision,
    repeat_active: bool,
    was_repeating: bool,
    slice_start: usize,
    slice_len: usize,
    read_phase: f64,
    repeat_count: u32,
    gate_duty: f32,
    pitch_drop_st: f32,
    decay_per_repeat: f32,
    mix: f32,
    tail_state: TailState,
}

impl BeatRepeatFx {
    pub fn new(sample_rate: f32) -> Self {
        let sr = sanitize_sr(sample_rate);
        let mut fx = Self {
            sample_rate: sr,
            buf_l: [0.0; BEAT_REPEAT_RING_LEN],
            buf_r: [0.0; BEAT_REPEAT_RING_LEN],
            write_idx: 0,
            params: FxParams([0.0, 0.25, 0.85, 0.15, 0.15, 1.0]),
            bpm: 120.0,
            division: TempoDivision::Sixteenth,
            repeat_active: false,
            was_repeating: false,
            slice_start: 0,
            slice_len: 5_512,
            read_phase: 0.0,
            repeat_count: 0,
            gate_duty: 0.85,
            pitch_drop_st: 0.5,
            decay_per_repeat: 0.92,
            mix: 1.0,
            tail_state: TailState::Sleeping,
        };
        fx.apply_params();
        fx
    }

    pub fn new_44k1() -> Self {
        Self::new(SAMPLE_RATE_F32)
    }

    pub fn set_bpm(&mut self, bpm: f32) {
        self.bpm = clamp_f32(bpm, 20.0, 300.0);
    }

    pub fn set_division(&mut self, division: TempoDivision) {
        self.division = division;
    }

    pub fn set_repeat_active(&mut self, active: bool) {
        self.repeat_active = active;
        if !active {
            self.was_repeating = false;
            self.repeat_count = 0;
        }
    }

    #[inline]
    pub const fn is_repeating(&self) -> bool {
        self.repeat_active
    }

    #[inline]
    pub const fn repeat_count(&self) -> u32 {
        self.repeat_count
    }

    #[inline]
    pub const fn max_inline_slice_samples(&self) -> usize {
        BEAT_REPEAT_INLINE_MAX_SLICE
    }

    pub fn visual_snapshot(&self) -> FxVisualSnapshot {
        let mut snap = FxVisualSnapshot::empty();
        let grid_samps = self.division.to_samples(self.bpm, self.sample_rate);
        let effective_slice = (grid_samps as usize).clamp(64, BEAT_REPEAT_INLINE_MAX_SLICE) as f32;
        snap.delay_tap_ms[0] = (effective_slice * 1_000.0) / self.sample_rate;
        snap.delay_tap_gain[0] = if self.repeat_active { 1.0 } else { 0.0 };
        snap.pitch_semitones =
            (-(self.pitch_drop_st * (self.repeat_count.min(8) as f32))).max(-24.0);
        snap.pitch_ratio = semitones_to_ratio(snap.pitch_semitones, 0.0) as f32;
        snap
    }

    fn apply_params(&mut self) {
        self.repeat_active = self.params.get(0) > 0.05;
        if !self.repeat_active {
            self.was_repeating = false;
            self.repeat_count = 0;
        }
        const GRID: [TempoDivision; 6] = [
            TempoDivision::ThirtySecond,
            TempoDivision::Sixteenth,
            TempoDivision::EighthTriplet,
            TempoDivision::Eighth,
            TempoDivision::Quarter,
            TempoDivision::Half,
        ];
        let g_idx = ((self.params.get(1) * 5.999) as usize).min(GRID.len() - 1);
        self.division = GRID[g_idx];
        self.gate_duty = clamp_f32(0.10 + self.params.get(2) * 0.90, 0.10, 1.0);
        self.pitch_drop_st = self.params.get(3) * 6.0;
        self.decay_per_repeat = clamp_f32(1.0 - self.params.get(4) * 0.45, 0.55, 1.0);
        self.mix = self.params.get(5);
    }

    /// Core stereo BeatRepeat engine operating on arbitrary ring slices (`inline` or 4s `DelayBuffer`).
    fn process_with_slices(
        &mut self,
        left: &mut [f32; BLOCK_FRAMES],
        right: &mut [f32; BLOCK_FRAMES],
        ring_l: &mut [f32],
        ring_r: &mut [f32],
        write_idx: &mut usize,
    ) {
        let cap = ring_l.len().min(ring_r.len());
        if cap < 64 {
            return;
        }
        let in_peak = stereo_peak(left, right);
        if in_peak < SILENCE_THRESHOLD_LINEAR && self.tail_state.is_sleeping() {
            let _ = scrub_stereo_block(left, right);
            return;
        }

        let max_slice = cap.saturating_sub(16).max(64);
        let desired_len =
            (self.division.to_samples(self.bpm, self.sample_rate) as usize).clamp(64, max_slice);
        let wet = self.mix;
        let dry = 1.0 - wet;

        for i in 0..BLOCK_FRAMES {
            let in_l = scrub_f32(left[i]);
            let in_r = scrub_f32(right[i]);

            if !self.repeat_active {
                ring_l[*write_idx] = in_l;
                ring_r[*write_idx] = in_r;
                *write_idx += 1;
                if *write_idx >= cap {
                    *write_idx = 0;
                }
                self.was_repeating = false;
                self.repeat_count = 0;
                continue;
            }

            // Capture trigger edge: freeze the immediately preceding slice of length `desired_len`.
            if !self.was_repeating {
                self.was_repeating = true;
                self.slice_len = desired_len;
                self.slice_start = if *write_idx >= desired_len {
                    *write_idx - desired_len
                } else {
                    *write_idx + cap - desired_len
                };
                self.read_phase = 0.0;
                self.repeat_count = 0;
            }

            let cur_len = self.slice_len.clamp(64, cap - 4);
            let gate_len = ((cur_len as f32) * self.gate_duty).max(32.0);
            let pos_f = self.read_phase as f32;
            let fade = (gate_len * 0.5).min(32.0);

            // Clickless non-overlapping equal-power gate envelope at slice start and gate end.
            let gate_gain = if pos_f >= gate_len {
                0.0
            } else if pos_f < fade {
                let (_, g_in) = equal_power_gains(pos_f / fade);
                g_in
            } else if pos_f > gate_len - fade {
                let (g_out, _) = equal_power_gains((pos_f - (gate_len - fade)) / fade);
                g_out
            } else {
                1.0
            };

            // Read from frozen slice via fractional Hermite interpolation.
            let base = floor_f64(self.read_phase) as usize;
            let frac = (self.read_phase - (base as f64)) as f32;
            let idx_of = |offset: usize| -> usize { (self.slice_start + (offset % cur_len)) % cap };
            let i0 = idx_of(base.saturating_sub(1));
            let i1 = idx_of(base);
            let i2 = idx_of(base + 1);
            let i3 = idx_of(base + 2);

            let rep_l =
                neon_ffi::hermite_interp_f32(ring_l[i0], ring_l[i1], ring_l[i2], ring_l[i3], frac);
            let rep_r =
                neon_ffi::hermite_interp_f32(ring_r[i0], ring_r[i1], ring_r[i2], ring_r[i3], frac);

            // Progressive repeat volume decay.
            let mut decay = 1.0_f32;
            let steps = self.repeat_count.min(16);
            for _ in 0..steps {
                decay *= self.decay_per_repeat;
            }

            let amp = gate_gain * decay;
            left[i] = in_l * dry + (rep_l * amp) * wet;
            right[i] = in_r * dry + (rep_r * amp) * wet;

            // Pitch-drop: each repeat drops by `pitch_drop_st` semitones (slower playhead).
            let st_drop = (-(self.pitch_drop_st * (self.repeat_count.min(8) as f32))).max(-24.0);
            let speed = semitones_to_ratio(st_drop, 0.0);
            self.read_phase += speed;
            if self.read_phase >= (cur_len as f64) {
                self.read_phase -= cur_len as f64;
                self.repeat_count = self.repeat_count.saturating_add(1);
            }
        }

        let _ = scrub_stereo_block(left, right);

        if in_peak >= SILENCE_THRESHOLD_LINEAR {
            self.tail_state = TailState::Active;
        } else {
            let current = match self.tail_state {
                TailState::Active => {
                    let budget = if self.repeat_active {
                        ((self.slice_len as u32).saturating_mul(4)).clamp(512, 88_200)
                    } else {
                        256
                    };
                    TailState::TailRemaining(budget)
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

    /// Process BeatRepeat using an external 4,000 ms [`DelayBuffer`] for multi-bar stutter captures.
    pub fn process_block_with_buffer(
        &mut self,
        left: &mut [f32; BLOCK_FRAMES],
        right: &mut [f32; BLOCK_FRAMES],
        ext_buf: &mut DelayBuffer,
    ) {
        let mut w = ext_buf.write_idx;
        self.process_with_slices(left, right, &mut ext_buf.buf_l, &mut ext_buf.buf_r, &mut w);
        ext_buf.write_idx = w;
    }
}

impl Default for BeatRepeatFx {
    fn default() -> Self {
        Self::new_44k1()
    }
}

impl FxProcessor for BeatRepeatFx {
    fn process_block(&mut self, left: &mut [f32; BLOCK_FRAMES], right: &mut [f32; BLOCK_FRAMES]) {
        // Inline buffer path using disjoint field borrows via temporary index.
        let cap = BEAT_REPEAT_RING_LEN;
        let in_peak = stereo_peak(left, right);
        if in_peak < SILENCE_THRESHOLD_LINEAR && self.tail_state.is_sleeping() {
            let _ = scrub_stereo_block(left, right);
            return;
        }

        let max_slice = cap.saturating_sub(16).max(64);
        let desired_len =
            (self.division.to_samples(self.bpm, self.sample_rate) as usize).clamp(64, max_slice);
        let wet = self.mix;
        let dry = 1.0 - wet;

        for i in 0..BLOCK_FRAMES {
            let in_l = scrub_f32(left[i]);
            let in_r = scrub_f32(right[i]);

            if !self.repeat_active {
                self.buf_l[self.write_idx] = in_l;
                self.buf_r[self.write_idx] = in_r;
                self.write_idx = (self.write_idx + 1) & BEAT_REPEAT_RING_MASK;
                self.was_repeating = false;
                self.repeat_count = 0;
                continue;
            }

            if !self.was_repeating {
                self.was_repeating = true;
                self.slice_len = desired_len;
                self.slice_start = self.write_idx.wrapping_sub(desired_len) & BEAT_REPEAT_RING_MASK;
                self.read_phase = 0.0;
                self.repeat_count = 0;
            }

            let cur_len = self.slice_len.clamp(64, cap - 4);
            let gate_len = ((cur_len as f32) * self.gate_duty).max(32.0);
            let pos_f = self.read_phase as f32;
            let fade = (gate_len * 0.5).min(32.0);

            let gate_gain = if pos_f >= gate_len {
                0.0
            } else if pos_f < fade {
                let (_, g_in) = equal_power_gains(pos_f / fade);
                g_in
            } else if pos_f > gate_len - fade {
                let (g_out, _) = equal_power_gains((pos_f - (gate_len - fade)) / fade);
                g_out
            } else {
                1.0
            };

            let base = floor_f64(self.read_phase) as usize;
            let frac = (self.read_phase - (base as f64)) as f32;
            let idx_of = |offset: usize| -> usize {
                (self.slice_start + (offset % cur_len)) & BEAT_REPEAT_RING_MASK
            };
            let i0 = idx_of(base.saturating_sub(1));
            let i1 = idx_of(base);
            let i2 = idx_of(base + 1);
            let i3 = idx_of(base + 2);

            let rep_l = neon_ffi::hermite_interp_f32(
                self.buf_l[i0],
                self.buf_l[i1],
                self.buf_l[i2],
                self.buf_l[i3],
                frac,
            );
            let rep_r = neon_ffi::hermite_interp_f32(
                self.buf_r[i0],
                self.buf_r[i1],
                self.buf_r[i2],
                self.buf_r[i3],
                frac,
            );

            let mut decay = 1.0_f32;
            for _ in 0..self.repeat_count.min(16) {
                decay *= self.decay_per_repeat;
            }

            let amp = gate_gain * decay;
            left[i] = in_l * dry + (rep_l * amp) * wet;
            right[i] = in_r * dry + (rep_r * amp) * wet;

            let st_drop = (-(self.pitch_drop_st * (self.repeat_count.min(8) as f32))).max(-24.0);
            let speed = semitones_to_ratio(st_drop, 0.0);
            self.read_phase += speed;
            if self.read_phase >= (cur_len as f64) {
                self.read_phase -= cur_len as f64;
                self.repeat_count = self.repeat_count.saturating_add(1);
            }
        }

        let _ = scrub_stereo_block(left, right);

        if in_peak >= SILENCE_THRESHOLD_LINEAR {
            self.tail_state = TailState::Active;
        } else {
            let current = match self.tail_state {
                TailState::Active => {
                    let budget = if self.repeat_active {
                        ((self.slice_len as u32).saturating_mul(4)).clamp(512, 88_200)
                    } else {
                        256
                    };
                    TailState::TailRemaining(budget)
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
        self.params = FxParams::normalized(p.0);
        self.apply_params();
    }

    fn reset(&mut self) {
        self.buf_l.fill(0.0);
        self.buf_r.fill(0.0);
        self.write_idx = 0;
        self.repeat_active = self.params.get(0) > 0.05;
        self.was_repeating = false;
        self.slice_start = 0;
        self.slice_len = 5_512;
        self.read_phase = 0.0;
        self.repeat_count = 0;
        self.tail_state = TailState::Sleeping;
    }
}

// ============================================================================
// 7. UtilityFx (Gain, M/S Width, Bass-Mono HPF, Phase Invert L/R, Pan, DC Block, Correlation)
// ============================================================================

/// Flagship Mastering & Mix-Bus Utility FX:
/// Gain (`-36..+36 dB`), M/S Width (`0..200%`), Bass-Mono 2nd-order SVF HPF (`20..400 Hz`),
/// Phase Invert L/R, Constant-Power Pan, DC Blocker (`10 Hz`), and Live Phase Correlation Meter.
///
/// `FxParams`: `K1` Gain (`-24..+24 dB`, 0.5 = 0 dB), `K2` M/S Width (`0..200%`, 0.5 = 100%),
/// `K3` Pan (`-1..+1`, 0.5 = center), `K4` Bass-Mono HPF (`0` = off, `20..400 Hz`),
/// `K5` Phase Invert (`<0.25` none, `<0.5` inv L, `<0.75` inv R, `>=0.75` inv both),
/// `K6` Wet Mix.
#[derive(Copy, Clone, Debug)]
pub struct UtilityFx {
    sample_rate: f32,
    params: FxParams,
    gain_db: f32,
    gain_lin: f32,
    width: f32,
    pan: f32,
    pan_l: f32,
    pan_r: f32,
    bass_mono_enabled: bool,
    bass_mono_hz: f32,
    side_hpf: SvfFilter,
    invert_l: bool,
    invert_r: bool,
    dc_block_enabled: bool,
    dc_coeff: f32,
    dc_l: f32,
    dc_r: f32,
    mix: f32,
    // Live smoothed phase correlation accumulators
    corr_coeff: f32,
    corr_lr: f32,
    corr_ll: f32,
    corr_rr: f32,
    correlation: f32,
    tail_state: TailState,
}

impl UtilityFx {
    pub fn new(sample_rate: f32) -> Self {
        let sr = sanitize_sr(sample_rate);
        let mut hpf = SvfFilter::new(sr);
        hpf.set_params(SvfMode::HighPass, 120.0, 0.0);
        let mut fx = Self {
            sample_rate: sr,
            params: FxParams([0.5, 0.5, 0.5, 0.0, 0.0, 1.0]),
            gain_db: 0.0,
            gain_lin: 1.0,
            width: 1.0,
            pan: 0.0,
            pan_l: 1.0,
            pan_r: 1.0,
            bass_mono_enabled: false,
            bass_mono_hz: 120.0,
            side_hpf: hpf,
            invert_l: false,
            invert_r: false,
            dc_block_enabled: true,
            dc_coeff: one_pole_coeff(10.0, sr),
            dc_l: 0.0,
            dc_r: 0.0,
            mix: 1.0,
            corr_coeff: time_const_coeff(50.0, sr),
            corr_lr: 0.0,
            corr_ll: 0.0,
            corr_rr: 0.0,
            correlation: 1.0,
            tail_state: TailState::Sleeping,
        };
        fx.apply_params();
        fx
    }

    pub fn new_44k1() -> Self {
        Self::new(SAMPLE_RATE_F32)
    }

    #[inline]
    pub const fn sample_rate(&self) -> f32 {
        self.sample_rate
    }

    pub fn set_gain_db(&mut self, gain_db: f32) {
        self.gain_db = clamp_f32(gain_db, -36.0, 36.0);
        self.gain_lin = db_to_linear(self.gain_db);
    }

    pub fn set_width(&mut self, width: f32) {
        self.width = clamp_f32(width, 0.0, 2.0);
    }

    pub fn set_pan(&mut self, pan: f32) {
        self.pan = clamp_f32(pan, -1.0, 1.0);
        // Constant-power pan law normalized so center (pan == 0.0) is unity (1.0, 1.0).
        let t = (self.pan + 1.0) * 0.5;
        let (gl, gr) = equal_power_gains(t);
        const SQRT2: f32 = core::f32::consts::SQRT_2;
        self.pan_l = clamp_f32(gl * SQRT2, 0.0, SQRT2);
        self.pan_r = clamp_f32(gr * SQRT2, 0.0, SQRT2);
    }

    pub fn set_bass_mono(&mut self, enabled: bool, cutoff_hz: f32) {
        self.bass_mono_enabled = enabled;
        self.bass_mono_hz = clamp_f32(cutoff_hz, 20.0, 400.0);
        self.side_hpf
            .set_params(SvfMode::HighPass, self.bass_mono_hz, 0.0);
    }

    pub fn set_phase_invert(&mut self, invert_l: bool, invert_r: bool) {
        self.invert_l = invert_l;
        self.invert_r = invert_r;
    }

    pub fn set_dc_block(&mut self, enabled: bool) {
        self.dc_block_enabled = enabled;
    }

    /// Live stereo phase correlation meter in `[-1.0, +1.0]` (`+1` = mono, `0` = wide, `-1` = out-of-phase).
    #[inline]
    pub const fn correlation(&self) -> f32 {
        self.correlation
    }

    pub fn visual_snapshot(&self) -> FxVisualSnapshot {
        let mut snap = FxVisualSnapshot::empty();
        snap.stereo_correlation = self.correlation;
        snap.stereo_width = self.width;
        snap
    }

    fn apply_params(&mut self) {
        self.set_gain_db((self.params.get(0) - 0.5) * 48.0); // -24..+24 dB
        self.set_width(self.params.get(1) * 2.0);
        self.set_pan((self.params.get(2) - 0.5) * 2.0);
        let bm = self.params.get(3);
        if bm <= 0.01 {
            self.bass_mono_enabled = false;
        } else {
            let hz = map_exp_freq(bm, 20.0, 400.0);
            self.set_bass_mono(true, hz);
        }
        let ph = self.params.get(4);
        self.invert_l = (0.25..0.5).contains(&ph) || ph >= 0.75;
        self.invert_r = ph >= 0.5;
        self.mix = self.params.get(5);
    }
}

impl Default for UtilityFx {
    fn default() -> Self {
        Self::new_44k1()
    }
}

impl FxProcessor for UtilityFx {
    fn process_block(&mut self, left: &mut [f32; BLOCK_FRAMES], right: &mut [f32; BLOCK_FRAMES]) {
        let in_peak = stereo_peak(left, right);
        if in_peak < SILENCE_THRESHOLD_LINEAR && self.tail_state.is_sleeping() {
            let _ = scrub_stereo_block(left, right);
            return;
        }

        let gain = self.gain_lin;
        let width = self.width;
        let pan_l = self.pan_l;
        let pan_r = self.pan_r;
        let sign_l = if self.invert_l { -1.0_f32 } else { 1.0_f32 };
        let sign_r = if self.invert_r { -1.0_f32 } else { 1.0_f32 };
        let dc_en = self.dc_block_enabled;
        let dc_c = self.dc_coeff;
        let bm_en = self.bass_mono_enabled;
        let corr_c = self.corr_coeff;
        let wet = self.mix;
        let dry = 1.0 - wet;

        for i in 0..BLOCK_FRAMES {
            let dl = scrub_f32(left[i]);
            let dr = scrub_f32(right[i]);

            // Optional DC blocker (10 Hz HPF).
            let (ac_l, ac_r) = if dc_en {
                self.dc_l = scrub_f32(self.dc_l + dc_c * (dl - self.dc_l));
                self.dc_r = scrub_f32(self.dc_r + dc_c * (dr - self.dc_r));
                (dl - self.dc_l, dr - self.dc_r)
            } else {
                (dl, dr)
            };

            // Phase invert L/R.
            let pl = ac_l * sign_l;
            let pr = ac_r * sign_r;

            // Mid/Side width + optional 2nd-order SVF bass-mono HPF on Side.
            let mid = (pl + pr) * 0.5;
            let raw_side = (pl - pr) * 0.5;
            let clean_side = if bm_en {
                self.side_hpf.process_sample(raw_side)
            } else {
                raw_side
            };
            let side = clean_side * width;

            let wl = (mid + side) * gain * pan_l;
            let wr = (mid - side) * gain * pan_r;

            let ol = scrub_f32(dl * dry + wl * wet);
            let or = scrub_f32(dr * dry + wr * wet);
            left[i] = ol;
            right[i] = or;

            // Live smoothed phase correlation E[L*R] / sqrt(E[L^2] * E[R^2]).
            self.corr_lr = scrub_f32(self.corr_lr + corr_c * (ol * or - self.corr_lr));
            self.corr_ll = scrub_f32(self.corr_ll + corr_c * (ol * ol - self.corr_ll));
            self.corr_rr = scrub_f32(self.corr_rr + corr_c * (or * or - self.corr_rr));
        }

        let denom = sqrt_f32(self.corr_ll * self.corr_rr);
        if denom > 1.0e-7 {
            self.correlation = clamp_f32(self.corr_lr / denom, -1.0, 1.0);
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
        self.side_hpf.reset();
        self.dc_l = 0.0;
        self.dc_r = 0.0;
        self.corr_lr = 0.0;
        self.corr_ll = 0.0;
        self.corr_rr = 0.0;
        self.correlation = 1.0;
        self.tail_state = TailState::Sleeping;
    }
}

#[cfg(test)]
mod wave3_audit_tests {
    use super::*;

    #[test]
    fn vintage_pitch_reset_restores_deterministic_prng_seed() {
        let mut fx = VintagePitchFx::new_44k1();
        fx.set_age(1.0);
        let mut left = [0.5f32; BLOCK_FRAMES];
        let mut right = [-0.5f32; BLOCK_FRAMES];
        fx.process_block(&mut left, &mut right);
        assert_ne!(fx.prng, 0x0910_0949);
        fx.reset();
        assert_eq!(fx.prng, 0x0910_0949);
    }

    #[test]
    fn w1_b01_beat_repeat_clamps_pitch_drop_at_minus_24_semitones() {
        let params = FxParams([1.0, 0.0, 0.85, 1.0, 0.0, 1.0]);
        let expected_phase_step = (BLOCK_FRAMES as f64) * 0.25;

        // 1. Inline buffer path (`FxProcessor::process_block`).
        let mut fx = BeatRepeatFx::new_44k1();
        fx.set_bpm(300.0);
        fx.set_params(params);
        let mut left = [0.5f32; BLOCK_FRAMES];
        let mut right = [-0.5f32; BLOCK_FRAMES];
        for _ in 0..1024 {
            left.fill(0.5);
            right.fill(-0.5);
            fx.process_block(&mut left, &mut right);
            if fx.repeat_count() >= 6 {
                break;
            }
        }
        assert!(fx.repeat_count() >= 6);
        let snap_inline = fx.visual_snapshot();
        assert_eq!(snap_inline.pitch_semitones, -24.0);
        let phase_before = fx.read_phase;
        left.fill(0.5);
        right.fill(-0.5);
        fx.process_block(&mut left, &mut right);
        let phase_delta = fx.read_phase - phase_before;
        assert!((phase_delta - expected_phase_step).abs() < 1.0e-4);

        // 2. External/slice buffer path (`BeatRepeatFx::process_with_slices`).
        fx.reset();
        fx.set_repeat_active(false);
        fx.set_bpm(300.0);
        fx.set_params(params);
        let mut ring_l = [0.0f32; 256];
        let mut ring_r = [0.0f32; 256];
        let mut write_idx = 0usize;
        for _ in 0..1024 {
            left.fill(0.5);
            right.fill(-0.5);
            fx.process_with_slices(
                &mut left,
                &mut right,
                &mut ring_l,
                &mut ring_r,
                &mut write_idx,
            );
            if fx.repeat_count() >= 6 {
                break;
            }
        }
        assert!(fx.repeat_count() >= 6);
        let snap_slices = fx.visual_snapshot();
        assert_eq!(snap_slices.pitch_semitones, -24.0);
        let phase_before = fx.read_phase;
        left.fill(0.5);
        right.fill(-0.5);
        fx.process_with_slices(
            &mut left,
            &mut right,
            &mut ring_l,
            &mut ring_r,
            &mut write_idx,
        );
        let phase_delta = fx.read_phase - phase_before;
        assert!((phase_delta - expected_phase_step).abs() < 1.0e-4);
    }

    #[test]
    fn beat_repeat_gate_envelope_is_smooth_for_short_gate_len() {
        let params = FxParams([1.0, 0.0, 0.0, 0.0, 0.0, 1.0]);
        let mut inline_fx = BeatRepeatFx::new(8_000.0);
        inline_fx.set_bpm(300.0);
        inline_fx.set_division(TempoDivision::ThirtySecond);
        inline_fx.set_params(params);
        assert_eq!(inline_fx.gate_duty, 0.10);
        inline_fx.buf_l.fill(1.0);
        inline_fx.buf_r.fill(1.0);
        inline_fx.write_idx = 0;
        inline_fx.was_repeating = false;
        inline_fx.read_phase = 0.0;
        let mut left = [1.0_f32; BLOCK_FRAMES];
        let mut right = [1.0_f32; BLOCK_FRAMES];
        inline_fx.process_block(&mut left, &mut right);

        assert!(left[0].abs() <= 1.0e-4);
        assert!(left[15] > 0.9);
        assert!(left[16] > 0.95);
        assert!(left[31] < 0.15);
        assert!(left[32].abs() <= 1.0e-4);
        let max_step_inline = left
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0_f32, f32::max);
        assert!(max_step_inline < 0.2, "inline step={max_step_inline}");

        let mut slice_fx = BeatRepeatFx::new(8_000.0);
        slice_fx.set_bpm(300.0);
        slice_fx.set_division(TempoDivision::ThirtySecond);
        slice_fx.set_params(params);
        let mut ring_l = [1.0_f32; 256];
        let mut ring_r = [1.0_f32; 256];
        let mut write_idx = 0usize;
        let mut slice_left = [1.0_f32; BLOCK_FRAMES];
        let mut slice_right = [1.0_f32; BLOCK_FRAMES];
        slice_fx.process_with_slices(
            &mut slice_left,
            &mut slice_right,
            &mut ring_l,
            &mut ring_r,
            &mut write_idx,
        );
        assert!(slice_left[0].abs() <= 1.0e-4);
        assert!(slice_left[15] > 0.9);
        assert!(slice_left[16] > 0.95);
        assert!(slice_left[31] < 0.15);
        assert!(slice_left[32].abs() <= 1.0e-4);
        let max_step_slices = slice_left
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0_f32, f32::max);
        assert!(max_step_slices < 0.2, "slice step={max_step_slices}");
        for (i, (&a, &b)) in left.iter().zip(slice_left.iter()).enumerate() {
            assert!(
                (a - b).abs() <= 1.0e-5,
                "inline vs slice mismatch at {i}: {a} vs {b}"
            );
        }
    }
}

#[cfg(test)]
mod convergence_c38_master_limiter_tests {
    use super::*;

    #[test]
    fn dry_path_is_aligned_with_lookahead_delay() {
        let mut fx = MasterLimiterFx::new_44k1();
        fx.set_params(FxParams([0.0, 1.0, 0.2, 0.25, 1.0, 0.5]));
        let mut left = [0.0f32; BLOCK_FRAMES];
        let mut right = [0.0f32; BLOCK_FRAMES];
        left[0] = 0.5;

        fx.process_block(&mut left, &mut right);
        assert!(left.iter().all(|&sample| sample == 0.0));

        left.fill(0.0);
        right.fill(0.0);
        fx.process_block(&mut left, &mut right);
        let delayed_idx = LIMITER_LOOKAHEAD_SAMPLES - BLOCK_FRAMES;
        assert!(left[..delayed_idx].iter().all(|&sample| sample == 0.0));
        assert!((left[delayed_idx] - 0.5).abs() < 1.0e-3);
    }
}

#[cfg(test)]
mod convergence_c39_master_limiter_deque_tests {
    use super::{deque_push_max_ring, LIMITER_LOOKAHEAD_SAMPLES, LIMITER_RING_LEN};

    #[test]
    fn limiter_deque_expires_strictly_after_lookahead_age() {
        let mut seq_arr = [0u32; LIMITER_RING_LEN];
        let mut val_arr = [0.0f32; LIMITER_RING_LEN];
        let mut head = 0usize;
        let mut tail = 0usize;
        let first = deque_push_max_ring(&mut seq_arr, &mut val_arr, &mut head, &mut tail, 1, 1.0);
        assert_eq!(first, 1.0);
        let at_exact_age = deque_push_max_ring(
            &mut seq_arr,
            &mut val_arr,
            &mut head,
            &mut tail,
            1 + LIMITER_LOOKAHEAD_SAMPLES as u32,
            0.0,
        );
        assert_eq!(at_exact_age, 1.0);
        let after_lookahead = deque_push_max_ring(
            &mut seq_arr,
            &mut val_arr,
            &mut head,
            &mut tail,
            2 + LIMITER_LOOKAHEAD_SAMPLES as u32,
            0.0,
        );
        assert_eq!(after_lookahead, 0.0);
    }
}
