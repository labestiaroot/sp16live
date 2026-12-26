//! Unified M1 Stock FX architecture (`TailState`, `StockFxKind`, `FxParams`, `FxProcessor`)
//! and 7 deterministic, zero-allocation `#![no_std]` stock processors:
//! `StockFilterFx`, `StockDelayFx`, `StockReverbFx`, `StockDriveFx`,
//! `StockBitcrusherFx`, `StockChorusFx`, and `StockStereoWidthFx`.

use sp16_core::{FxSlotId, FxSlotTarget, RackId, TrackId};

use crate::lfo::{Lfo, LfoShape};
use crate::math::{
    abs_f32, clamp_f32, clamp_unit, exp2_f32, floor_f32, map_exp_freq, one_pole_coeff, scrub_f32,
    scrub_stereo_block, tanh_approx_f32,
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

// Mutually prime FDN and allpass diffuser lengths for StockReverbFx (~43 KiB total).
const REV_AP1_LEN: usize = 211;
const REV_AP2_LEN: usize = 337;
const REV_FDN0_LEN: usize = 1_487;
const REV_FDN1_LEN: usize = 1_993;
const REV_FDN2_LEN: usize = 2_683;
const REV_FDN3_LEN: usize = 3_527;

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

/// Canonical M1 Stock FX catalog (`FxPickerSheet [STOCK]`).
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
}

impl StockFxKind {
    /// All 7 M1 stock FX kinds in catalog order.
    pub const ALL: [Self; 7] = [
        Self::Filter,
        Self::Delay,
        Self::Reverb,
        Self::Drive,
        Self::Bitcrusher,
        Self::Chorus,
        Self::StereoWidth,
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
// 1. StockFilterFx (Stereo Cytomic ZDF SVF)
// ============================================================================

/// Stereo Cytomic ZDF SVF FX (`K1` Cutoff, `K2` Resonance, `K3` Mode, `K4` Drive, `K5` Spread, `K6` Mix).
#[derive(Copy, Clone, Debug)]
pub struct StockFilterFx {
    left_svf: SvfFilter,
    right_svf: SvfFilter,
    params: FxParams,
    drive: f32,
    mix: f32,
    tail_state: TailState,
    tail_budget_samples: u32,
}

impl StockFilterFx {
    pub fn new(sample_rate: f32) -> Self {
        let sr = sanitize_sample_rate(sample_rate);
        let mut fx = Self {
            left_svf: SvfFilter::new(sr),
            right_svf: SvfFilter::new(sr),
            params: FxParams([0.75, 0.15, 0.0, 0.0, 0.5, 1.0]),
            drive: 1.0,
            mix: 1.0,
            tail_state: TailState::Sleeping,
            tail_budget_samples: 256,
        };
        fx.apply_params();
        fx
    }

    pub fn new_44k1() -> Self {
        Self::new(SAMPLE_RATE_F32)
    }

    fn apply_params(&mut self) {
        let cutoff = map_exp_freq(self.params.get(0), 20.0, 20_000.0);
        let res = clamp_f32(self.params.get(1) * 0.98, 0.0, 0.98);
        let mode_val = self.params.get(2);
        let mode = if mode_val < 0.25 {
            SvfMode::LowPass
        } else if mode_val < 0.5 {
            SvfMode::HighPass
        } else if mode_val < 0.75 {
            SvfMode::BandPass
        } else {
            SvfMode::Notch
        };

        self.drive = 1.0 + self.params.get(3) * 3.0;
        let spread_oct = (self.params.get(4) - 0.5) * 0.5;
        let left_fc = cutoff * exp2_f32(-spread_oct);
        let right_fc = cutoff * exp2_f32(spread_oct);
        self.mix = self.params.get(5);

        self.left_svf.set_params(mode, left_fc, res);
        self.right_svf.set_params(mode, right_fc, res);

        // Resonant ringing tail scales with Q; capped at ~0.5 s.
        let res_factor = 1.0 / (1.0 - res).max(0.02);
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

        for i in 0..BLOCK_FRAMES {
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
            let fl = self.left_svf.process_sample(in_l);
            let fr = self.right_svf.process_sample(in_r);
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
        self.tail_state = TailState::Sleeping;
    }
}

// ============================================================================
// 2. StockDelayFx (Fixed Stereo Ring Buffer + Ping-Pong + Damping)
// ============================================================================

/// Stereo feedback delay with fixed internal ring buffer (`K1` Time, `K2` Feedback,
/// `K3` Damping LP, `K4` Ping-Pong, `K5` Stereo Offset, `K6` Wet Mix).
#[derive(Clone, Debug)]
pub struct StockDelayFx {
    sample_rate: f32,
    buf_l: [f32; DELAY_RING_LEN],
    buf_r: [f32; DELAY_RING_LEN],
    write_idx: usize,
    lp_l: f32,
    lp_r: f32,
    params: FxParams,
    delay_l_samples: f32,
    delay_r_samples: f32,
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
            delay_l_samples: 4_410.0,
            delay_r_samples: 4_410.0,
            feedback: 0.4,
            damp_coeff: 0.5,
            ping_pong: 0.25,
            mix: 0.35,
            tail_state: TailState::Sleeping,
            tail_budget_samples: 44_100,
        };
        fx.apply_params();
        fx
    }

    pub fn new_44k1() -> Self {
        Self::new(SAMPLE_RATE_F32)
    }

    fn apply_params(&mut self) {
        let max_delay = (DELAY_RING_LEN - 4) as f32;
        let min_delay = (self.sample_rate * 0.001).clamp(1.0, max_delay);
        let base_delay = min_delay + self.params.get(0) * (max_delay - min_delay);
        let offset_ratio = self.params.get(4) * 0.25;
        self.delay_l_samples = clamp_f32(base_delay, 1.0, max_delay);
        self.delay_r_samples = clamp_f32(base_delay * (1.0 - offset_ratio), 1.0, max_delay);

        self.feedback = clamp_f32(self.params.get(1) * 0.92, 0.0, 0.92);
        let damp_hz = map_exp_freq(self.params.get(2), 500.0, 18_000.0);
        self.damp_coeff = one_pole_coeff(damp_hz, self.sample_rate);
        self.ping_pong = self.params.get(3);
        self.mix = self.params.get(5);

        let max_tap = if self.delay_l_samples >= self.delay_r_samples {
            self.delay_l_samples
        } else {
            self.delay_r_samples
        };
        let repeats = if self.feedback <= 0.01 {
            1.0
        } else {
            (11.5 / (1.0 - self.feedback)).clamp(1.0, 145.0)
        };
        self.tail_budget_samples = ((max_tap * repeats) as u32)
            .saturating_add(BLOCK_FRAMES as u32 * 2)
            .clamp(BLOCK_FRAMES as u32 * 2, 264_600);
    }

    #[inline]
    fn read_frac(buf: &[f32; DELAY_RING_LEN], write_idx: usize, delay_samples: f32) -> f32 {
        let whole = floor_f32(delay_samples) as usize;
        let frac = delay_samples - (whole as f32);
        let idx0 = write_idx.wrapping_sub(whole) & DELAY_RING_MASK;
        let idx1 = write_idx.wrapping_sub(whole + 1) & DELAY_RING_MASK;
        let s0 = scrub_f32(buf[idx0]);
        let s1 = scrub_f32(buf[idx1]);
        scrub_f32(s0 + (s1 - s0) * frac)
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

        for i in 0..BLOCK_FRAMES {
            let in_l = scrub_f32(left[i]);
            let in_r = scrub_f32(right[i]);

            let tap_l = Self::read_frac(&self.buf_l, self.write_idx, self.delay_l_samples);
            let tap_r = Self::read_frac(&self.buf_r, self.write_idx, self.delay_r_samples);

            self.lp_l = scrub_f32(self.lp_l + damp * (tap_l - self.lp_l));
            self.lp_r = scrub_f32(self.lp_r + damp * (tap_r - self.lp_r));

            let fb_l = (self.lp_l * straight + self.lp_r * pp) * fb;
            let fb_r = (self.lp_r * straight + self.lp_l * pp) * fb;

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
        self.lp_l = 0.0;
        self.lp_r = 0.0;
        self.tail_state = TailState::Sleeping;
    }
}

// ============================================================================
// 3. StockReverbFx (2-Stage Diffuser + 4-Line Householder FDN, Fixed Buffers)
// ============================================================================

/// Zero-allocation 4-line Householder FDN reverb with stereo input allpass diffusers
/// (`K1` Decay, `K2` Damping, `K3` Size, `K4` Diffusion, `K5` Stereo Width, `K6` Wet Mix).
#[derive(Clone, Debug)]
pub struct StockReverbFx {
    sample_rate: f32,
    ap1_l: [f32; REV_AP1_LEN],
    ap1_r: [f32; REV_AP1_LEN],
    ap2_l: [f32; REV_AP2_LEN],
    ap2_r: [f32; REV_AP2_LEN],
    ap1_idx: usize,
    ap2_idx: usize,
    fdn0: [f32; REV_FDN0_LEN],
    fdn1: [f32; REV_FDN1_LEN],
    fdn2: [f32; REV_FDN2_LEN],
    fdn3: [f32; REV_FDN3_LEN],
    fdn_idx: [usize; 4],
    lp_state: [f32; 4],
    params: FxParams,
    feedback: f32,
    damp_coeff: f32,
    size_scale: f32,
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
            ap1_l: [0.0; REV_AP1_LEN],
            ap1_r: [0.0; REV_AP1_LEN],
            ap2_l: [0.0; REV_AP2_LEN],
            ap2_r: [0.0; REV_AP2_LEN],
            ap1_idx: 0,
            ap2_idx: 0,
            fdn0: [0.0; REV_FDN0_LEN],
            fdn1: [0.0; REV_FDN1_LEN],
            fdn2: [0.0; REV_FDN2_LEN],
            fdn3: [0.0; REV_FDN3_LEN],
            fdn_idx: [0; 4],
            lp_state: [0.0; 4],
            params: FxParams([0.55, 0.6, 0.75, 0.65, 0.8, 0.30]),
            feedback: 0.62,
            damp_coeff: 0.4,
            size_scale: 0.875,
            diffusion: 0.45,
            width: 0.8,
            mix: 0.30,
            tail_state: TailState::Sleeping,
            tail_budget_samples: 88_200,
        };
        fx.apply_params();
        fx
    }

    pub fn new_44k1() -> Self {
        Self::new(SAMPLE_RATE_F32)
    }

    fn apply_params(&mut self) {
        self.feedback = clamp_f32(0.25 + self.params.get(0) * 0.67, 0.25, 0.92);
        let damp_hz = map_exp_freq(self.params.get(1), 800.0, 18_000.0);
        self.damp_coeff = one_pole_coeff(damp_hz, self.sample_rate);
        self.size_scale = clamp_f32(0.5 + self.params.get(2) * 0.5, 0.5, 1.0);
        self.diffusion = clamp_f32(self.params.get(3) * 0.70, 0.0, 0.70);
        self.width = self.params.get(4);
        self.mix = self.params.get(5);

        let max_line = (REV_FDN3_LEN as f32) * self.size_scale;
        let repeats = (11.5 / (1.0 - self.feedback)).clamp(2.0, 145.0);
        self.tail_budget_samples = ((max_line * repeats) as u32).clamp(4_096, 352_800);
    }

    #[inline]
    fn process_allpass<const N: usize>(buf: &mut [f32; N], idx: usize, input: f32, g: f32) -> f32 {
        let delayed = scrub_f32(buf[idx]);
        let v = scrub_f32(input + delayed * g);
        buf[idx] = v;
        scrub_f32(delayed - v * g)
    }

    #[inline]
    fn read_scaled<const N: usize>(buf: &[f32; N], write_idx: usize, scale: f32) -> f32 {
        let delay = (((N - 1) as f32) * scale) as usize;
        let d = delay.clamp(1, N - 1);
        let read_idx = if write_idx >= d {
            write_idx - d
        } else {
            write_idx + N - d
        };
        scrub_f32(buf[read_idx])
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

        let fb = self.feedback;
        let damp = self.damp_coeff;
        let size = self.size_scale;
        let diff = self.diffusion;
        let width = self.width;
        let wet = self.mix;
        let dry = 1.0 - wet;

        for i in 0..BLOCK_FRAMES {
            let in_l = scrub_f32(left[i]);
            let in_r = scrub_f32(right[i]);

            // 2-stage stereo Schroeder allpass input diffusion.
            let d1_l = Self::process_allpass(&mut self.ap1_l, self.ap1_idx, in_l, diff);
            let d1_r = Self::process_allpass(&mut self.ap1_r, self.ap1_idx, in_r, diff);
            self.ap1_idx += 1;
            if self.ap1_idx >= REV_AP1_LEN {
                self.ap1_idx = 0;
            }

            let d2_l = Self::process_allpass(&mut self.ap2_l, self.ap2_idx, d1_l, diff * 0.85);
            let d2_r = Self::process_allpass(&mut self.ap2_r, self.ap2_idx, d1_r, diff * 0.85);
            self.ap2_idx += 1;
            if self.ap2_idx >= REV_AP2_LEN {
                self.ap2_idx = 0;
            }

            // Read 4 mutually prime FDN delay taps.
            let t0 = Self::read_scaled(&self.fdn0, self.fdn_idx[0], size);
            let t1 = Self::read_scaled(&self.fdn1, self.fdn_idx[1], size);
            let t2 = Self::read_scaled(&self.fdn2, self.fdn_idx[2], size);
            let t3 = Self::read_scaled(&self.fdn3, self.fdn_idx[3], size);

            // Per-line 1-pole LP damping.
            self.lp_state[0] = scrub_f32(self.lp_state[0] + damp * (t0 - self.lp_state[0]));
            self.lp_state[1] = scrub_f32(self.lp_state[1] + damp * (t1 - self.lp_state[1]));
            self.lp_state[2] = scrub_f32(self.lp_state[2] + damp * (t2 - self.lp_state[2]));
            self.lp_state[3] = scrub_f32(self.lp_state[3] + damp * (t3 - self.lp_state[3]));

            // Orthogonal Householder mixing matrix H = I - 0.5 * 1 * 1^T (||H||_2 == 1).
            let half_sum =
                (self.lp_state[0] + self.lp_state[1] + self.lp_state[2] + self.lp_state[3]) * 0.5;
            let h0 = (self.lp_state[0] - half_sum) * fb;
            let h1 = (self.lp_state[1] - half_sum) * fb;
            let h2 = (self.lp_state[2] - half_sum) * fb;
            let h3 = (self.lp_state[3] - half_sum) * fb;

            // Inject diffused stereo input symmetrically across the 4 FDN channels.
            self.fdn0[self.fdn_idx[0]] = scrub_f32(h0 + d2_l * 0.5);
            self.fdn1[self.fdn_idx[1]] = scrub_f32(h1 + d2_r * 0.5);
            self.fdn2[self.fdn_idx[2]] = scrub_f32(h2 + d2_l * 0.5);
            self.fdn3[self.fdn_idx[3]] = scrub_f32(h3 - d2_r * 0.5);

            self.fdn_idx[0] = (self.fdn_idx[0] + 1) % REV_FDN0_LEN;
            self.fdn_idx[1] = (self.fdn_idx[1] + 1) % REV_FDN1_LEN;
            self.fdn_idx[2] = (self.fdn_idx[2] + 1) % REV_FDN2_LEN;
            self.fdn_idx[3] = (self.fdn_idx[3] + 1) % REV_FDN3_LEN;

            // Decorrelated stereo wet sum with width control.
            let raw_l = (t0 + t2) * 0.5;
            let raw_r = (t1 - t3) * 0.5;
            let mid = (raw_l + raw_r) * 0.5;
            let side = (raw_l - raw_r) * 0.5 * width;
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
        self.ap1_l.fill(0.0);
        self.ap1_r.fill(0.0);
        self.ap2_l.fill(0.0);
        self.ap2_r.fill(0.0);
        self.ap1_idx = 0;
        self.ap2_idx = 0;
        self.fdn0.fill(0.0);
        self.fdn1.fill(0.0);
        self.fdn2.fill(0.0);
        self.fdn3.fill(0.0);
        self.fdn_idx = [0; 4];
        self.lp_state = [0.0; 4];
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
// 5. StockBitcrusherFx (Bit-Depth Quantization + Sample-Rate Decimation)
// ============================================================================

/// Lo-fi bit-depth quantizer and sample-rate decimator (`K1` Bit Crush, `K2` Downsample,
/// `K3` Dither, `K4` Post-LP Tone, `K5` Output Level, `K6` Wet Mix).
#[derive(Copy, Clone, Debug)]
pub struct StockBitcrusherFx {
    sample_rate: f32,
    params: FxParams,
    quant_levels: f32,
    inv_quant_levels: f32,
    downsample_factor: f32,
    dither_amt: f32,
    lp_coeff: f32,
    output_gain: f32,
    mix: f32,
    hold_phase: f32,
    held_l: f32,
    held_r: f32,
    lp_l: f32,
    lp_r: f32,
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
            lp_coeff: 0.9,
            output_gain: 1.0,
            mix: 1.0,
            hold_phase: 0.0,
            held_l: 0.0,
            held_r: 0.0,
            lp_l: 0.0,
            lp_r: 0.0,
            prng: 0x0B17_C205,
            tail_state: TailState::Sleeping,
        };
        fx.apply_params();
        fx
    }

    pub fn new_44k1() -> Self {
        Self::new(SAMPLE_RATE_F32)
    }

    fn apply_params(&mut self) {
        // K1: 0.0 => 16 bits (clean), 1.0 => 2 bits (heavy crush)
        let bits = 16.0 - self.params.get(0) * 14.0;
        let levels = exp2_f32(bits - 1.0).clamp(2.0, 32_768.0);
        self.quant_levels = levels;
        self.inv_quant_levels = 1.0 / levels;

        // K2: 0.0 => 1x (44.1 kHz), 1.0 => 32x (~1.38 kHz)
        self.downsample_factor = 1.0 + self.params.get(1) * 31.0;
        self.dither_amt = self.params.get(2);
        let lp_hz = map_exp_freq(self.params.get(3), 800.0, 20_000.0);
        self.lp_coeff = one_pole_coeff(lp_hz, self.sample_rate);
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
        let lp = self.lp_coeff;
        let out_gain = self.output_gain;
        let wet = self.mix;
        let dry = 1.0 - wet;
        let use_dither = self.dither_amt > 0.001 && in_peak >= SILENCE_THRESHOLD_LINEAR;

        for i in 0..BLOCK_FRAMES {
            let dl = scrub_f32(left[i]);
            let dr = scrub_f32(right[i]);

            self.hold_phase += step_inc;
            if self.hold_phase >= 1.0 {
                self.hold_phase -= floor_f32(self.hold_phase);
                let d = if use_dither { self.next_dither() } else { 0.0 };
                self.held_l = Self::quantize(dl + d, levels, inv_levels);
                self.held_r = Self::quantize(dr + d, levels, inv_levels);
            }

            self.lp_l = scrub_f32(self.lp_l + lp * (self.held_l - self.lp_l));
            self.lp_r = scrub_f32(self.lp_r + lp * (self.held_r - self.lp_r));

            left[i] = (dl * dry) + (self.lp_l * out_gain * wet);
            right[i] = (dr * dry) + (self.lp_r * out_gain * wet);
        }

        let _ = scrub_stereo_block(left, right);
        let out_peak = stereo_peak(left, right);

        if in_peak >= SILENCE_THRESHOLD_LINEAR {
            self.tail_state = TailState::Active;
        } else if out_peak < SILENCE_THRESHOLD_LINEAR {
            self.held_l = 0.0;
            self.held_r = 0.0;
            self.lp_l = 0.0;
            self.lp_r = 0.0;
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
        self.hold_phase = 0.0;
        self.held_l = 0.0;
        self.held_r = 0.0;
        self.lp_l = 0.0;
        self.lp_r = 0.0;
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

    fn apply_params(&mut self) {
        let rate_hz = 0.05 + self.params.get(0) * 7.95;
        self.lfo_l.set_rate_hz(rate_hz);
        self.lfo_r.set_rate_hz(rate_hz);

        let base_ms = 4.0 + self.params.get(2) * 21.0; // 4..25 ms
        let depth_ms = self.params.get(1) * 12.0; // 0..12 ms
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
// 7. StockStereoWidthFx (Mid/Side Width + Bass-Mono + Balance)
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
            tail_state: TailState::Sleeping,
        };
        fx.apply_params();
        fx
    }

    pub fn new_44k1() -> Self {
        Self::new(SAMPLE_RATE_F32)
    }

    fn apply_params(&mut self) {
        self.width = self.params.get(0) * 2.0; // 0.0 = mono, 1.0 = unity, 2.0 = wide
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

            left[i] = (dl * dry) + (wl * wet);
            right[i] = (dr * dry) + (wr * wet);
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
        self.tail_state = TailState::Sleeping;
    }
}

// ============================================================================
// Unified StockFxInstance Enum Wrapper
// ============================================================================

/// Zero-allocation inline enum wrapper over all 7 M1 Stock FX processors.
///
/// `#![no_std]` forbids heap boxing (`Box`), so ring buffers live inline inside fixed pools.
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
}

impl StockFxInstance {
    /// Instantiate a stock FX at the canonical `44,100 Hz` SP-16 sample rate.
    pub fn new(kind: StockFxKind) -> Self {
        Self::with_sample_rate(kind, SAMPLE_RATE_F32)
    }

    /// Instantiate a stock FX at an explicit sample rate.
    pub fn with_sample_rate(kind: StockFxKind, sample_rate: f32) -> Self {
        match kind {
            StockFxKind::Filter => Self::Filter(StockFilterFx::new(sample_rate)),
            StockFxKind::Delay => Self::Delay(StockDelayFx::new(sample_rate)),
            StockFxKind::Reverb => Self::Reverb(StockReverbFx::new(sample_rate)),
            StockFxKind::Drive => Self::Drive(StockDriveFx::new(sample_rate)),
            StockFxKind::Bitcrusher => Self::Bitcrusher(StockBitcrusherFx::new(sample_rate)),
            StockFxKind::Chorus => Self::Chorus(StockChorusFx::new(sample_rate)),
            StockFxKind::StereoWidth => Self::StereoWidth(StockStereoWidthFx::new(sample_rate)),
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
        }
    }
}
