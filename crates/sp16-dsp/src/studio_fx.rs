//! Milestone M2 `#![no_std]` Studio DSP FX Suite & Cycle-Guarded Sidechain Graph:
//! - [`StudioEqFx`] (4-band biquad parametric EQ + zero-alloc 32-bin Hann-windowed FFT analyzer)
//! - [`StudioCompFx`] (RMS/Peak compressor with soft knee, GR metering, and external sidechain)
//! - [`SidechainGraph`] (deterministic DFS cycle-guarded graph over `16x16` Tracks, Racks, Sends, Master)
//! - [`StudioDuckerFx`] (beat-synced or external sidechain envelope ducker)
//! - [`StudioMultiDelayFx`] (stereo ping-pong multi-tap delay with feedback LP/HP filtering)
//! - [`StudioMultiReverbFx`] (Room/Plate/Hall 4-line Householder FDN + pre-delay + damping)
//! - [`StudioSaturatorFx`] (Tape/Tube/Foldback soft waveshaper)
//! - [`StudioFxKind`] & [`StudioFxInstance`] implementing [`FxProcessor`] with [`TailState`] auto-sleep.

use sp16_core::{RackId, SendBusId, TrackId, RACK_COUNT, SEND_BUS_COUNT, TRACK_COUNT};

pub use crate::flagship_fx::{
    AutoFilterFx, BeatRepeatFx, FlangerFx, MasterLimiterFx, PhaserFx, UtilityFx, VintagePitchFx,
};
pub use crate::fx_visual::{
    DelayBuffer, DelayMode, FilterSlope, FxVisualSnapshot, TempoDivision, DELAY_4S_LEN,
    DELAY_DIGITAL_XFADE_SAMPLES, DELAY_MAX_MS,
};

use crate::fx::{FxParams, FxProcessor, TailState, SILENCE_THRESHOLD_LINEAR};
use crate::fx_visual::{
    eval_eq_curve_64, eval_reverb_decay_32, read_ring_frac, walsh_hadamard_8, FX_VISUAL_BINS,
};
use crate::math::{
    abs_f32, clamp_f32, clamp_unit, cos_f32, db_to_linear, equal_power_gains, exp2_f32, floor_f32,
    linear_to_db, map_exp_freq, one_pole_coeff, scrub_f32, scrub_non_finite_block,
    scrub_stereo_block, sin_f32, sqrt_f32, tanh_approx_f32, time_const_coeff, TAU,
};
use crate::{biquad_process_stereo, peak_abs, NeonBiquad, BLOCK_FRAMES, SAMPLE_RATE_F32};

/// Fixed ring buffer size for [`StudioMultiDelayFx`] (`16,384` samples ~= `371.5 ms` @ `44.1 kHz`).
pub const STUDIO_DELAY_RING_LEN: usize = 16_384;
const STUDIO_DELAY_RING_MASK: usize = STUDIO_DELAY_RING_LEN - 1;

/// Maximum pre-delay ring length for [`StudioMultiReverbFx`] (`4,410` samples = `100 ms` @ `44.1 kHz`).
pub const STUDIO_REVERB_PREDELAY_LEN: usize = 4_410;

/// Maximum look-ahead length for [`StudioCompFx`] (`88` samples = `2.0 ms` @ `44.1 kHz`).
pub const COMP_LOOKAHEAD_SAMPLES: usize = 88;
const COMP_LOOKAHEAD_RING: usize = 128;
const COMP_LOOKAHEAD_MASK: usize = COMP_LOOKAHEAD_RING - 1;
/// Sliding RMS detector window length for [`StudioCompFx`] (`64` samples).
pub const COMP_RMS_WIN_SAMPLES: usize = 64;
/// Default hysteresis band for [`StudioCompFx`] (`+3.0 dB`).
pub const COMP_DEFAULT_HYSTERESIS_DB: f32 = 3.0;

// 4 mutually prime stereo allpass diffuser lengths + 8 mutually prime Walsh-Hadamard FDN lines.
const MREV_AP1_LEN: usize = 137;
const MREV_AP2_LEN: usize = 199;
const MREV_AP3_LEN: usize = 313;
const MREV_AP4_LEN: usize = 449;
const MREV_FDN_LEN: [usize; 8] = [1_223, 1_451, 1_721, 2_053, 2_441, 2_903, 3_449, 4_099];

/// Total addressable nodes in [`SidechainGraph`]:
/// `256` Tracks (`16 x 16`) + `16` Racks + `4` Send Buses + `1` Master Bus = `277`.
pub const SIDECHAIN_NODE_COUNT: usize =
    (RACK_COUNT * TRACK_COUNT) + RACK_COUNT + SEND_BUS_COUNT + 1;
/// Hard deterministic cap on incoming sidechain sources per destination node.
pub const MAX_SIDECHAIN_SOURCES_PER_NODE: usize = 16;
const SIDECHAIN_WORDS: usize = SIDECHAIN_NODE_COUNT.div_ceil(64);

const TRACK_NODE_OFFSET: usize = 0;
const RACK_NODE_OFFSET: usize = RACK_COUNT * TRACK_COUNT;
const SEND_NODE_OFFSET: usize = RACK_NODE_OFFSET + RACK_COUNT;
const MASTER_NODE_INDEX: usize = SEND_NODE_OFFSET + SEND_BUS_COUNT;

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
// Zero-Allocation 32-Bin Hann-Windowed FFT Spectrum Analyzer
// ============================================================================

// Precomputed 32-entry unit-circle quarter/half twiddle table for 64-pt radix-2 FFT:
// `W_64^k = cos(-2*pi*k/64) + i*sin(-2*pi*k/64)` for `k in 0..32`.
// Zero per-block `cos_f32`/`sin_f32` calls on Cortex-A9!
const FFT64_COS: [f32; 32] = [
    1.000_000_0,
    0.995_184_7,
    0.980_785_3,
    0.956_940_35,
    0.923_879_5,
    0.881_921_3,
    0.831_469_6,
    0.773_010_43,
    0.707_106_77,
    0.634_393_3,
    0.555_570_24,
    0.471_396_74,
    0.382_683_43,
    0.290_284_66,
    0.195_090_32,
    0.098_017_14,
    0.000_000_0,
    -0.098_017_14,
    -0.195_090_32,
    -0.290_284_66,
    -0.382_683_43,
    -0.471_396_74,
    -0.555_570_24,
    -0.634_393_3,
    -0.707_106_77,
    -0.773_010_43,
    -0.831_469_6,
    -0.881_921_3,
    -0.923_879_5,
    -0.956_940_35,
    -0.980_785_3,
    -0.995_184_7,
];

const FFT64_SIN_NEG: [f32; 32] = [
    0.000_000_0,
    -0.098_017_14,
    -0.195_090_32,
    -0.290_284_66,
    -0.382_683_43,
    -0.471_396_74,
    -0.555_570_24,
    -0.634_393_3,
    -0.707_106_77,
    -0.773_010_43,
    -0.831_469_6,
    -0.881_921_3,
    -0.923_879_5,
    -0.956_940_35,
    -0.980_785_3,
    -0.995_184_7,
    -1.000_000_0,
    -0.995_184_7,
    -0.980_785_3,
    -0.956_940_35,
    -0.923_879_5,
    -0.881_921_3,
    -0.831_469_6,
    -0.773_010_43,
    -0.707_106_77,
    -0.634_393_3,
    -0.555_570_24,
    -0.471_396_74,
    -0.382_683_43,
    -0.290_284_66,
    -0.195_090_32,
    -0.098_017_14,
];

/// Compute a zero-allocation 32-bin Hann-windowed FFT magnitude spectrum from a 64-sample block.
///
/// Uses precomputed `FFT64_COS`/`FFT64_SIN_NEG` tables (zero runtime trig calls on Cortex-A9).
/// Each bin represents magnitude in dB normalized strictly into `[0.0, 1.0]` over a
/// `[-96 dBFS, 0 dBFS]` dynamic range, with every input and output sample scrubbed of
/// `NaN`, `+/-Inf`, and subnormals via the `0x7F80_0000` exponent mask.
pub fn compute_spectrum_32(input: &[f32; 64]) -> [f32; 32] {
    let mut re = [0.0_f32; 64];
    let mut im = [0.0_f32; 64];

    // Apply 64-point periodic Hann window (`0.5 * (1 - cos(2*pi*n/64))`) and bit-reversed
    // permutation in one pass using `FFT64_COS` (zero runtime trig!).
    for (n, &raw) in input.iter().enumerate() {
        let s = scrub_f32(raw);
        let c = if n < 32 {
            FFT64_COS[n]
        } else {
            -FFT64_COS[n - 32]
        };
        let w = 0.5 * (1.0 - c);
        let rev = ((n as u8).reverse_bits() >> 2) as usize;
        re[rev] = scrub_f32(s * w);
    }

    // 6-stage in-place radix-2 Cooley-Tukey decimation-in-time FFT with precomputed twiddles.
    let mut m = 2usize;
    let mut stride = 32usize;
    while m <= 64 {
        let half = m >> 1;
        for j in 0..half {
            let tw_idx = j * stride;
            let wr = FFT64_COS[tw_idx];
            let wi = FFT64_SIN_NEG[tw_idx];

            let mut k = 0usize;
            while k < 64 {
                let even = k + j;
                let odd = even + half;

                let ur = re[even];
                let ui = im[even];
                let vr = re[odd];
                let vi = im[odd];

                let tr = wr * vr - wi * vi;
                let ti = wr * vi + wi * vr;

                re[even] = scrub_f32(ur + tr);
                im[even] = scrub_f32(ui + ti);
                re[odd] = scrub_f32(ur - tr);
                im[odd] = scrub_f32(ui - ti);

                k += m;
            }
        }
        m <<= 1;
        stride >>= 1;
    }

    // Convert bins 0..32 to dB normalized [0.0..=1.0] across [-96 dBFS..0 dBFS].
    let mut bins = [0.0_f32; 32];
    for (k, bin) in bins.iter_mut().enumerate() {
        let mag_raw = sqrt_f32(re[k] * re[k] + im[k] * im[k]);
        // Periodic 64-pt Hann coherent gain is 32.0 for DC (k == 0) and 16.0 for AC bins.
        let scale = if k == 0 { 1.0 / 32.0 } else { 1.0 / 16.0 };
        let mag = scrub_f32(mag_raw * scale);
        let db = linear_to_db(mag);
        *bin = clamp_unit((db + 96.0) * (1.0 / 96.0));
    }

    let _ = scrub_non_finite_block(&mut bins);
    bins
}

// ============================================================================
// 1. StudioEqFx (4-Band Biquad Parametric EQ + 32-Bin FFT Spectrum)
// ============================================================================

/// Band topology for [`StudioEqFx`].
#[repr(u8)]
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum EqBandKind {
    LowShelf = 0,
    Peak = 1,
    HighShelf = 2,
}

/// Parameters for a single band in [`StudioEqFx`].
#[derive(Copy, Clone, PartialEq, Debug)]
pub struct EqBandParams {
    pub kind: EqBandKind,
    pub freq_hz: f32,
    pub gain_db: f32,
    pub q: f32,
    pub enabled: bool,
}

impl EqBandParams {
    #[inline]
    pub fn new(kind: EqBandKind, freq_hz: f32, gain_db: f32, q: f32, enabled: bool) -> Self {
        Self {
            kind,
            freq_hz: clamp_f32(freq_hz, 20.0, 20_000.0),
            gain_db: clamp_f32(gain_db, -18.0, 18.0),
            q: clamp_f32(q, 0.3, 12.0),
            enabled,
        }
    }
}

/// Compute RBJ Audio EQ Cookbook Direct Form II Transposed biquad coefficients for [`NeonBiquad`].
fn design_eq_biquad(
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

    // A = 10^(gain_db / 40) = db_to_linear(gain_db * 0.5)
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

/// 4-band stereo biquad parametric EQ (`LowShelf`, `Peak1`, `Peak2`, `HighShelf`)
/// with built-in zero-allocation 32-bin Hann-windowed FFT spectrum analyzer.
///
/// `FxParams`: `K1` LowShelf Gain, `K2` Peak1 Gain, `K3` Peak2 Gain, `K4` HighShelf Gain,
/// `K5` Mid Band Frequency Shift (`0.5x..2.0x`), `K6` Wet/Dry Mix.
#[derive(Copy, Clone, Debug)]
pub struct StudioEqFx {
    sample_rate: f32,
    band_params: [EqBandParams; 4],
    left_bq: [NeonBiquad; 4],
    right_bq: [NeonBiquad; 4],
    params: FxParams,
    mix: f32,
    spectrum_enabled: bool,
    last_spectrum: [f32; 32],
    tail_state: TailState,
}

impl StudioEqFx {
    /// Construct a flat 4-band parametric EQ at `sample_rate` Hz.
    pub fn new(sample_rate: f32) -> Self {
        let sr = sanitize_sample_rate(sample_rate);
        let bands = [
            EqBandParams::new(EqBandKind::LowShelf, 100.0, 0.0, 0.707, true),
            EqBandParams::new(EqBandKind::Peak, 500.0, 0.0, 1.0, true),
            EqBandParams::new(EqBandKind::Peak, 2_500.0, 0.0, 1.0, true),
            EqBandParams::new(EqBandKind::HighShelf, 8_000.0, 0.0, 0.707, true),
        ];
        let mut fx = Self {
            sample_rate: sr,
            band_params: bands,
            left_bq: [NeonBiquad::default(); 4],
            right_bq: [NeonBiquad::default(); 4],
            params: FxParams([0.5, 0.5, 0.5, 0.5, 0.5, 1.0]),
            mix: 1.0,
            spectrum_enabled: true,
            last_spectrum: [0.0; 32],
            tail_state: TailState::Sleeping,
        };
        fx.rebuild_all_coeffs();
        fx
    }

    pub fn new_44k1() -> Self {
        Self::new(SAMPLE_RATE_F32)
    }

    /// Enable or disable per-block 64-pt FFT spectrum computation (gated to focused FX slot
    /// in `AudioEngine` to save Cortex-A9 CPU).
    #[inline]
    pub fn set_spectrum_enabled(&mut self, enabled: bool) {
        self.spectrum_enabled = enabled;
    }

    #[inline]
    pub const fn spectrum_enabled(&self) -> bool {
        self.spectrum_enabled
    }

    /// Zero-alloc 32-bin Hann-windowed FFT analyzer (`0.0..=1.0` normalized dB, NaN-scrubbed).
    #[inline]
    pub fn compute_spectrum_32(input: &[f32; 64]) -> [f32; 32] {
        compute_spectrum_32(input)
    }

    /// Read the most recent 32-bin output spectrum snapshot computed during `process_block`.
    #[inline]
    pub const fn last_spectrum(&self) -> &[f32; 32] {
        &self.last_spectrum
    }

    /// Capture real-time 64-pt analytical EQ magnitude curve + 32-bin FFT telemetry.
    pub fn visual_snapshot(&self) -> FxVisualSnapshot {
        let mut snap = FxVisualSnapshot::empty();
        snap.eq_curve = eval_eq_curve_64(&self.left_bq, self.sample_rate);
        snap.spectrum_32 = self.last_spectrum;
        snap
    }

    /// Configure a single EQ band (`0` = LowShelf, `1` = Peak1, `2` = Peak2, `3` = HighShelf).
    pub fn set_band(&mut self, band_idx: usize, freq_hz: f32, gain_db: f32, q: f32) -> bool {
        if band_idx >= 4 {
            return false;
        }
        let kind = self.band_params[band_idx].kind;
        let enabled = self.band_params[band_idx].enabled;
        self.band_params[band_idx] = EqBandParams::new(kind, freq_hz, gain_db, q, enabled);
        self.rebuild_band(band_idx);
        true
    }

    /// Enable or bypass an individual EQ band (`0..4`).
    pub fn set_band_enabled(&mut self, band_idx: usize, enabled: bool) -> bool {
        if band_idx >= 4 {
            return false;
        }
        self.band_params[band_idx].enabled = enabled;
        self.rebuild_band(band_idx);
        true
    }

    /// Inspect parameters of band `band_idx` (`0..4`).
    #[inline]
    pub fn band_params(&self, band_idx: usize) -> Option<EqBandParams> {
        self.band_params.get(band_idx).copied()
    }

    fn rebuild_band(&mut self, idx: usize) {
        let p = self.band_params[idx];
        self.left_bq[idx] = design_eq_biquad(
            p,
            self.sample_rate,
            self.left_bq[idx].z1,
            self.left_bq[idx].z2,
        );
        self.right_bq[idx] = design_eq_biquad(
            p,
            self.sample_rate,
            self.right_bq[idx].z1,
            self.right_bq[idx].z2,
        );
    }

    fn rebuild_all_coeffs(&mut self) {
        for idx in 0..4 {
            self.rebuild_band(idx);
        }
    }

    fn apply_params(&mut self) {
        let g0 = (self.params.get(0) - 0.5) * 36.0; // -18..+18 dB
        let g1 = (self.params.get(1) - 0.5) * 36.0;
        let g2 = (self.params.get(2) - 0.5) * 36.0;
        let g3 = (self.params.get(3) - 0.5) * 36.0;
        let mid_shift = exp2_f32((self.params.get(4) - 0.5) * 2.0); // 0.5x..2.0x

        self.band_params[0].gain_db = clamp_f32(g0, -18.0, 18.0);
        self.band_params[1].freq_hz = clamp_f32(500.0 * mid_shift, 80.0, 4_000.0);
        self.band_params[1].gain_db = clamp_f32(g1, -18.0, 18.0);
        self.band_params[2].freq_hz = clamp_f32(2_500.0 * mid_shift, 400.0, 12_000.0);
        self.band_params[2].gain_db = clamp_f32(g2, -18.0, 18.0);
        self.band_params[3].gain_db = clamp_f32(g3, -18.0, 18.0);
        self.mix = self.params.get(5);
        self.rebuild_all_coeffs();
    }
}

impl Default for StudioEqFx {
    fn default() -> Self {
        Self::new_44k1()
    }
}

impl FxProcessor for StudioEqFx {
    fn process_block(&mut self, left: &mut [f32; BLOCK_FRAMES], right: &mut [f32; BLOCK_FRAMES]) {
        let in_peak = stereo_peak(left, right);
        if in_peak < SILENCE_THRESHOLD_LINEAR && self.tail_state.is_sleeping() {
            let _ = scrub_stereo_block(left, right);
            if self.spectrum_enabled {
                self.last_spectrum.fill(0.0);
            }
            return;
        }

        let mut wet_l = [0.0_f32; BLOCK_FRAMES];
        let mut wet_r = [0.0_f32; BLOCK_FRAMES];
        for i in 0..BLOCK_FRAMES {
            wet_l[i] = scrub_f32(left[i]);
            wet_r[i] = scrub_f32(right[i]);
        }

        for band in 0..4 {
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
        let run_fft = self.spectrum_enabled;
        let mut mono = [0.0_f32; BLOCK_FRAMES];
        for i in 0..BLOCK_FRAMES {
            let dl = scrub_f32(left[i]);
            let dr = scrub_f32(right[i]);
            let ol = dl * dry + wet_l[i] * wet;
            let or = dr * dry + wet_r[i] * wet;
            left[i] = ol;
            right[i] = or;
            if run_fft {
                mono[i] = (ol + or) * 0.5;
            }
        }

        let _ = scrub_stereo_block(left, right);
        if run_fft {
            self.last_spectrum = compute_spectrum_32(&mono);
        }
        let out_peak = stereo_peak(left, right);

        if in_peak >= SILENCE_THRESHOLD_LINEAR {
            self.tail_state = TailState::Active;
        } else {
            let current = match self.tail_state {
                TailState::Active => TailState::TailRemaining(256),
                other => other,
            };
            let next = current.advance(BLOCK_FRAMES as u32);
            if next.is_sleeping() || out_peak < SILENCE_THRESHOLD_LINEAR {
                self.reset_states_only();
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
        self.reset_states_only();
        self.last_spectrum.fill(0.0);
        self.tail_state = TailState::Sleeping;
    }
}

impl StudioEqFx {
    fn reset_states_only(&mut self) {
        for bq in &mut self.left_bq {
            bq.z1 = 0.0;
            bq.z2 = 0.0;
        }
        for bq in &mut self.right_bq {
            bq.z1 = 0.0;
            bq.z2 = 0.0;
        }
    }
}

// ============================================================================
// 2. StudioCompFx (2 ms Look-Ahead + Hold + 3 dB Hysteresis + Windowed RMS/Peak + Metering)
// ============================================================================

/// Envelope detector topology for [`StudioCompFx`].
#[repr(u8)]
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum CompDetectorMode {
    Peak = 0,
    #[default]
    Rms = 1,
}

/// Studio stereo dynamics compressor with 2 ms (`88`-sample) look-ahead, hold,
/// `+3 dB` hysteresis, 64-sample windowed RMS/Peak detection, soft knee,
/// input/output/GR metering, and external audio sidechain input.
///
/// `FxParams`: `K1` Threshold (`-48..0 dB`), `K2` Ratio (`1..20`), `K3` Attack (`0.5..100 ms`),
/// `K4` Release (`10..1000 ms`), `K5` Makeup (`0..18 dB`), `K6` Wet/Dry Mix.
#[derive(Copy, Clone, Debug)]
pub struct StudioCompFx {
    sample_rate: f32,
    params: FxParams,
    detector_mode: CompDetectorMode,
    threshold_db: f32,
    ratio: f32,
    attack_ms: f32,
    release_ms: f32,
    hold_ms: f32,
    hold_samples: u32,
    hold_rem: u32,
    hysteresis_db: f32,
    engaged: bool,
    knee_db: f32,
    makeup_db: f32,
    makeup_lin: f32,
    mix: f32,
    attack_coeff: f32,
    release_coeff: f32,
    // 2 ms (88-sample) look-ahead stereo ring buffer
    lookahead_samples: usize,
    la_buf_l: [f32; COMP_LOOKAHEAD_RING],
    la_buf_r: [f32; COMP_LOOKAHEAD_RING],
    la_write_idx: usize,
    // 64-sample sliding-window RMS detector ring buffer
    rms_ring: [f32; COMP_RMS_WIN_SAMPLES],
    rms_idx: usize,
    rms_sum: f32,
    rms_recalc_ctr: u16,
    env_state: f32,
    input_level_db: f32,
    output_level_db: f32,
    gain_reduction_db: f32,
    tail_state: TailState,
}

impl StudioCompFx {
    pub fn new(sample_rate: f32) -> Self {
        let sr = sanitize_sample_rate(sample_rate);
        let mut fx = Self {
            sample_rate: sr,
            params: FxParams([0.625, 0.15789473, 0.09547739, 0.11111111, 0.0, 1.0]),
            detector_mode: CompDetectorMode::Rms,
            threshold_db: -18.0,
            ratio: 4.0,
            attack_ms: 10.0,
            release_ms: 120.0,
            hold_ms: 0.0,
            hold_samples: 0,
            hold_rem: 0,
            hysteresis_db: COMP_DEFAULT_HYSTERESIS_DB,
            engaged: false,
            knee_db: 6.0,
            makeup_db: 0.0,
            makeup_lin: 1.0,
            mix: 1.0,
            attack_coeff: 0.01,
            release_coeff: 0.001,
            lookahead_samples: 0,
            la_buf_l: [0.0; COMP_LOOKAHEAD_RING],
            la_buf_r: [0.0; COMP_LOOKAHEAD_RING],
            la_write_idx: 0,
            rms_ring: [0.0; COMP_RMS_WIN_SAMPLES],
            rms_idx: 0,
            rms_sum: 0.0,
            rms_recalc_ctr: 0,
            env_state: 0.0,
            input_level_db: -120.0,
            output_level_db: -120.0,
            gain_reduction_db: 0.0,
            tail_state: TailState::Sleeping,
        };
        fx.apply_params();
        fx
    }

    pub fn new_44k1() -> Self {
        Self::new(SAMPLE_RATE_F32)
    }

    /// Construct with `2.0 ms` (`88`-sample) look-ahead enabled out of the box.
    pub fn new_with_lookahead(sample_rate: f32) -> Self {
        let mut fx = Self::new(sample_rate);
        fx.set_lookahead_ms(2.0);
        fx
    }

    pub fn set_detector_mode(&mut self, mode: CompDetectorMode) {
        self.detector_mode = mode;
    }

    pub fn set_threshold_db(&mut self, threshold_db: f32) {
        self.threshold_db = clamp_f32(threshold_db, -60.0, 0.0);
    }

    pub fn set_ratio(&mut self, ratio: f32) {
        self.ratio = clamp_f32(ratio, 1.0, 20.0);
    }

    pub fn set_attack_ms(&mut self, attack_ms: f32) {
        self.attack_ms = clamp_f32(attack_ms, 0.1, 200.0);
        self.update_coeffs();
    }

    pub fn set_release_ms(&mut self, release_ms: f32) {
        self.release_ms = clamp_f32(release_ms, 5.0, 2_000.0);
        self.update_coeffs();
    }

    /// Configure peak-hold duration in milliseconds (`0.0..=250.0 ms`).
    pub fn set_hold_ms(&mut self, hold_ms: f32) {
        self.hold_ms = clamp_f32(hold_ms, 0.0, 250.0);
        self.hold_samples = ((self.hold_ms * 0.001 * self.sample_rate) as u32).min(22_050);
    }

    /// Configure look-ahead delay in milliseconds (`0.0..=2.0 ms`, up to `88` samples @ `44.1 kHz`).
    pub fn set_lookahead_ms(&mut self, lookahead_ms: f32) {
        let ms = clamp_f32(lookahead_ms, 0.0, 2.0);
        self.lookahead_samples =
            ((ms * 0.001 * self.sample_rate) as usize).min(COMP_LOOKAHEAD_SAMPLES);
    }

    /// Configure threshold hysteresis in dB (`0.0..=12.0 dB`, default `+3.0 dB`).
    pub fn set_hysteresis_db(&mut self, hysteresis_db: f32) {
        self.hysteresis_db = clamp_f32(hysteresis_db, 0.0, 12.0);
    }

    pub fn set_knee_db(&mut self, knee_db: f32) {
        self.knee_db = clamp_f32(knee_db, 0.0, 24.0);
    }

    pub fn set_makeup_db(&mut self, makeup_db: f32) {
        self.makeup_db = clamp_f32(makeup_db, 0.0, 24.0);
        self.makeup_lin = db_to_linear(self.makeup_db);
    }

    pub fn set_mix(&mut self, mix: f32) {
        self.mix = clamp_unit(mix);
    }

    #[inline]
    pub const fn lookahead_samples(&self) -> usize {
        self.lookahead_samples
    }

    #[inline]
    pub const fn hold_ms(&self) -> f32 {
        self.hold_ms
    }

    #[inline]
    pub const fn hysteresis_db(&self) -> f32 {
        self.hysteresis_db
    }

    /// Latest block input peak level in dBFS (`[-120.0..=+24.0]`).
    #[inline]
    pub const fn input_level_db(&self) -> f32 {
        self.input_level_db
    }

    /// Latest block output peak level in dBFS (`[-120.0..=+24.0]`).
    #[inline]
    pub const fn output_level_db(&self) -> f32 {
        self.output_level_db
    }

    /// Latest block peak gain reduction magnitude in dB (`>= 0.0`; `0.0` below threshold).
    #[inline]
    pub const fn gain_reduction_db(&self) -> f32 {
        self.gain_reduction_db
    }

    /// Signed gain change in dB (`<= 0.0`, equal to `-self.gain_reduction_db()`).
    #[inline]
    pub fn gain_change_db(&self) -> f32 {
        scrub_f32(-self.gain_reduction_db)
    }

    #[inline]
    pub const fn threshold_db(&self) -> f32 {
        self.threshold_db
    }

    #[inline]
    pub const fn ratio(&self) -> f32 {
        self.ratio
    }

    #[inline]
    pub const fn detector_mode(&self) -> CompDetectorMode {
        self.detector_mode
    }

    /// Evaluate static compressor output dBFS for a given `input_db` (for UI transfer curve).
    #[inline]
    pub fn transfer_curve_db(&self, input_db: f32) -> f32 {
        let gr = self.compute_gr_db(input_db);
        clamp_f32(input_db - gr + self.makeup_db, -120.0, 24.0)
    }

    pub fn visual_snapshot(&self) -> FxVisualSnapshot {
        let mut snap = FxVisualSnapshot::empty();
        snap.comp_in_db = self.input_level_db;
        snap.comp_out_db = self.output_level_db;
        snap.comp_gr_db = self.gain_reduction_db;
        let denom = (FX_VISUAL_BINS - 1) as f32;
        for (i, slot) in snap.comp_transfer.iter_mut().enumerate() {
            let in_db = -60.0 + ((i as f32) / denom) * 60.0;
            *slot = self.transfer_curve_db(in_db);
        }
        snap
    }

    fn update_coeffs(&mut self) {
        self.attack_coeff = time_const_coeff(self.attack_ms, self.sample_rate);
        self.release_coeff = time_const_coeff(self.release_ms, self.sample_rate);
        self.hold_samples = ((self.hold_ms * 0.001 * self.sample_rate) as u32).min(22_050);
        self.makeup_lin = db_to_linear(self.makeup_db);
    }

    fn apply_params(&mut self) {
        self.threshold_db = clamp_f32(-48.0 + self.params.get(0) * 48.0, -48.0, 0.0);
        self.ratio = clamp_f32(1.0 + self.params.get(1) * 19.0, 1.0, 20.0);
        self.attack_ms = clamp_f32(0.5 + self.params.get(2) * 99.5, 0.5, 100.0);
        self.release_ms = clamp_f32(10.0 + self.params.get(3) * 990.0, 10.0, 1_000.0);
        self.makeup_db = clamp_f32(self.params.get(4) * 18.0, 0.0, 18.0);
        self.mix = self.params.get(5);
        self.update_coeffs();
    }

    /// Compute positive gain reduction in dB for an envelope level `env_db`.
    #[inline]
    fn compute_gr_db(&self, env_db: f32) -> f32 {
        let slope = 1.0 - (1.0 / self.ratio);
        if slope <= 0.0 {
            return 0.0;
        }
        let over = env_db - self.threshold_db;
        let knee = self.knee_db;
        if knee <= 1.0e-3 {
            if over > 0.0 {
                scrub_f32(over * slope)
            } else {
                0.0
            }
        } else {
            let half_knee = knee * 0.5;
            if over <= -half_knee {
                0.0
            } else if over >= half_knee {
                scrub_f32(over * slope)
            } else {
                let x = over + half_knee;
                scrub_f32(slope * x * x / (2.0 * knee))
            }
        }
    }

    /// Compress stereo block `(left, right)` keyed by external sidechain `(sc_left, sc_right)`.
    pub fn process_block_sidechain(
        &mut self,
        left: &mut [f32; BLOCK_FRAMES],
        right: &mut [f32; BLOCK_FRAMES],
        sc_left: &[f32; BLOCK_FRAMES],
        sc_right: &[f32; BLOCK_FRAMES],
    ) {
        let in_peak = stereo_peak(left, right);
        let sc_peak = stereo_peak(sc_left, sc_right);
        let active_peak = if in_peak >= sc_peak { in_peak } else { sc_peak };

        if active_peak < SILENCE_THRESHOLD_LINEAR && self.tail_state.is_sleeping() {
            let _ = scrub_stereo_block(left, right);
            self.input_level_db = -120.0;
            self.output_level_db = -120.0;
            self.gain_reduction_db = 0.0;
            return;
        }

        let atk = self.attack_coeff;
        let rel = self.release_coeff;
        let makeup = self.makeup_lin;
        let wet = self.mix;
        let dry = 1.0 - wet;
        let la = self.lookahead_samples;
        let inv_rms_n = 1.0 / (COMP_RMS_WIN_SAMPLES as f32);
        let mut max_gr_db = 0.0_f32;
        let mut out_peak = 0.0_f32;

        for i in 0..BLOCK_FRAMES {
            let raw_l = scrub_f32(left[i]);
            let raw_r = scrub_f32(right[i]);
            let kl = scrub_f32(sc_left[i]);
            let kr = scrub_f32(sc_right[i]);

            // Optional 2 ms (up to 88-sample) look-ahead delay on audio path (sidechain is undelayed).
            let (dl, dr) = if la > 0 {
                self.la_buf_l[self.la_write_idx] = raw_l;
                self.la_buf_r[self.la_write_idx] = raw_r;
                let r_idx = self.la_write_idx.wrapping_sub(la) & COMP_LOOKAHEAD_MASK;
                self.la_write_idx = (self.la_write_idx + 1) & COMP_LOOKAHEAD_MASK;
                (
                    scrub_f32(self.la_buf_l[r_idx]),
                    scrub_f32(self.la_buf_r[r_idx]),
                )
            } else {
                (raw_l, raw_r)
            };

            let det_in = match self.detector_mode {
                CompDetectorMode::Peak => {
                    let al = abs_f32(kl);
                    let ar = abs_f32(kr);
                    if al >= ar {
                        al
                    } else {
                        ar
                    }
                }
                CompDetectorMode::Rms => {
                    // Exact 64-sample sliding window RMS with periodic drift-free recalc.
                    let sq = scrub_f32(0.5 * (kl * kl + kr * kr));
                    let old = self.rms_ring[self.rms_idx];
                    self.rms_ring[self.rms_idx] = sq;
                    self.rms_idx = (self.rms_idx + 1) & (COMP_RMS_WIN_SAMPLES - 1);
                    self.rms_sum = (self.rms_sum - old + sq).max(0.0);
                    self.rms_recalc_ctr = self.rms_recalc_ctr.wrapping_add(1);
                    if (self.rms_recalc_ctr & 0xFF) == 0 {
                        let mut sum = 0.0_f32;
                        for &v in &self.rms_ring {
                            sum += v;
                        }
                        self.rms_sum = scrub_f32(sum.max(0.0));
                    }
                    sqrt_f32(self.rms_sum * inv_rms_n)
                }
            };

            // +3 dB hysteresis gate prevents chatter around threshold boundary.
            let det_db = linear_to_db(det_in);
            let engage_thresh = self.threshold_db - self.knee_db * 0.5;
            let release_thresh = engage_thresh - self.hysteresis_db;
            if det_db >= engage_thresh {
                self.engaged = true;
            } else if det_db < release_thresh {
                self.engaged = false;
            }

            if det_in > self.env_state {
                self.env_state = scrub_f32(self.env_state + atk * (det_in - self.env_state));
                self.hold_rem = self.hold_samples;
            } else if self.hold_rem > 0 {
                self.hold_rem -= 1;
            } else {
                // Smooth release; slower release inside hysteresis zone to prevent pumping chatter.
                let eff_rel = if self.engaged && det_db >= release_thresh {
                    rel * 0.5
                } else {
                    rel
                };
                self.env_state = scrub_f32(self.env_state + eff_rel * (det_in - self.env_state));
            }

            let env_db = linear_to_db(self.env_state);
            let gr_db = self.compute_gr_db(env_db);
            if gr_db > max_gr_db {
                max_gr_db = gr_db;
            }

            let gain = db_to_linear(-gr_db) * makeup;
            let ol = dl * dry + (dl * gain) * wet;
            let or = dr * dry + (dr * gain) * wet;
            let pk = abs_f32(ol).max(abs_f32(or));
            if pk > out_peak {
                out_peak = pk;
            }
            left[i] = ol;
            right[i] = or;
        }

        let _ = scrub_stereo_block(left, right);
        self.input_level_db = linear_to_db(in_peak);
        self.output_level_db = linear_to_db(out_peak);
        self.gain_reduction_db = clamp_f32(max_gr_db, 0.0, 96.0);

        if active_peak >= SILENCE_THRESHOLD_LINEAR {
            self.tail_state = TailState::Active;
        } else if self.env_state < SILENCE_THRESHOLD_LINEAR && out_peak < SILENCE_THRESHOLD_LINEAR {
            self.reset();
        } else {
            let budget = ((self.release_ms * 0.004 * self.sample_rate) as u32)
                .saturating_add(self.hold_samples)
                .saturating_add(self.lookahead_samples as u32)
                .clamp(256, 88_200);
            let current = match self.tail_state {
                TailState::Active => TailState::TailRemaining(budget),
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
}

impl Default for StudioCompFx {
    fn default() -> Self {
        Self::new_44k1()
    }
}

impl FxProcessor for StudioCompFx {
    fn process_block(&mut self, left: &mut [f32; BLOCK_FRAMES], right: &mut [f32; BLOCK_FRAMES]) {
        let key_l = *left;
        let key_r = *right;
        self.process_block_sidechain(left, right, &key_l, &key_r);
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
        self.la_buf_l.fill(0.0);
        self.la_buf_r.fill(0.0);
        self.la_write_idx = 0;
        self.rms_ring.fill(0.0);
        self.rms_idx = 0;
        self.rms_sum = 0.0;
        self.rms_recalc_ctr = 0;
        self.hold_rem = 0;
        self.engaged = false;
        self.env_state = 0.0;
        self.input_level_db = -120.0;
        self.output_level_db = -120.0;
        self.gain_reduction_db = 0.0;
        self.tail_state = TailState::Sleeping;
    }
}

// ============================================================================
// 3. Cycle-Guarded SidechainGraph (16x16 Tracks + 16 Racks + 4 Sends + Master)
// ============================================================================

/// Addressable node in [`SidechainGraph`].
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum SidechainNode {
    Track { rack: RackId, track: TrackId },
    Rack(RackId),
    Send(SendBusId),
    Master,
}

impl SidechainNode {
    /// Bijective node index in `0..SIDECHAIN_NODE_COUNT` (`0..277`).
    #[inline]
    pub const fn index(self) -> usize {
        match self {
            Self::Track { rack, track } => {
                TRACK_NODE_OFFSET + rack.index() * TRACK_COUNT + track.index()
            }
            Self::Rack(rack) => RACK_NODE_OFFSET + rack.index(),
            Self::Send(bus) => SEND_NODE_OFFSET + bus.index(),
            Self::Master => MASTER_NODE_INDEX,
        }
    }

    /// Reconstruct a [`SidechainNode`] from its canonical index (`0..277`).
    #[inline]
    pub const fn from_index(idx: usize) -> Option<Self> {
        if idx < RACK_NODE_OFFSET {
            let rack = (idx / TRACK_COUNT) as u8;
            let track = (idx % TRACK_COUNT) as u8;
            match (RackId::new(rack), TrackId::new(track)) {
                (Some(r), Some(t)) => Some(Self::Track { rack: r, track: t }),
                _ => None,
            }
        } else if idx < SEND_NODE_OFFSET {
            match RackId::new((idx - RACK_NODE_OFFSET) as u8) {
                Some(r) => Some(Self::Rack(r)),
                None => None,
            }
        } else if idx < MASTER_NODE_INDEX {
            match SendBusId::new((idx - SEND_NODE_OFFSET) as u8) {
                Some(b) => Some(Self::Send(b)),
                None => None,
            }
        } else if idx == MASTER_NODE_INDEX {
            Some(Self::Master)
        } else {
            None
        }
    }
}

/// Tap point used when reading a sidechain source signal.
#[repr(u8)]
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum SidechainTapPoint {
    /// Before track/rack fader gain.
    PreFader = 0,
    /// After insert/track FX processing, before fader.
    PostInsert = 1,
    /// After fader (default, backward compatible).
    #[default]
    PostFader = 2,
}

/// Directed sidechain edge metadata.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct SidechainEdge {
    pub src: SidechainNode,
    pub dst: SidechainNode,
    pub tap: SidechainTapPoint,
}

/// Deterministic error returned when a sidechain route would introduce a feedback cycle (`INV-V3-15`).
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum SidechainCycleError {
    SelfLoop(SidechainNode),
    CycleDetected {
        src: SidechainNode,
        dst: SidechainNode,
    },
    /// Destination already has `MAX_SIDECHAIN_SOURCES_PER_NODE` (`16`) incoming edges.
    TooManySources(SidechainNode),
    /// Fixed `256`-slot edge metadata table is full.
    CapacityExceeded,
}

/// Zero-allocation `#![no_std]` cycle-guarded directed sidechain routing graph (`INV-V3-15`).
///
/// Backed by a fixed `277 x 277` bitset (`~11 KiB` inline) so every Track `(rack, track)`,
/// Rack bus, Send bus, and Master bus is directly indexed (eliminating legacy 128-chain
/// collision/bleed bugs `ENG-P0-15` / `ENG-P1-07`).
#[derive(Clone, Eq, PartialEq, Debug)]
pub struct SidechainGraph {
    adj: [[u64; SIDECHAIN_WORDS]; SIDECHAIN_NODE_COUNT],
    edges: usize,
    edge_meta: [SidechainEdge; 256],
}

impl SidechainGraph {
    /// Construct an empty acyclic sidechain routing graph.
    #[inline]
    pub const fn new() -> Self {
        Self {
            adj: [[0u64; SIDECHAIN_WORDS]; SIDECHAIN_NODE_COUNT],
            edges: 0,
            edge_meta: [SidechainEdge {
                src: SidechainNode::Master,
                dst: SidechainNode::Master,
                tap: SidechainTapPoint::PostFader,
            }; 256],
        }
    }

    #[inline]
    fn bit_is_set(words: &[u64; SIDECHAIN_WORDS], idx: usize) -> bool {
        let w = idx >> 6;
        let b = idx & 63;
        w < SIDECHAIN_WORDS && ((words[w] >> b) & 1) != 0
    }

    #[inline]
    fn set_bit(words: &mut [u64; SIDECHAIN_WORDS], idx: usize) {
        let w = idx >> 6;
        let b = idx & 63;
        if w < SIDECHAIN_WORDS {
            words[w] |= 1u64 << b;
        }
    }

    #[inline]
    fn clear_bit(words: &mut [u64; SIDECHAIN_WORDS], idx: usize) {
        let w = idx >> 6;
        let b = idx & 63;
        if w < SIDECHAIN_WORDS {
            words[w] &= !(1u64 << b);
        }
    }

    /// Deterministic iterative DFS checking whether `target_idx` is reachable from `start_idx`.
    fn is_reachable(&self, start_idx: usize, target_idx: usize) -> bool {
        let mut visited = [0u64; SIDECHAIN_WORDS];
        let mut stack = [0u16; SIDECHAIN_NODE_COUNT];
        let mut sp = 0usize;

        Self::set_bit(&mut visited, start_idx);
        stack[sp] = start_idx as u16;
        sp += 1;

        while sp > 0 {
            sp -= 1;
            let cur = stack[sp] as usize;
            if cur == target_idx {
                return true;
            }
            let row = &self.adj[cur];
            for (word_idx, &word_val) in row.iter().enumerate() {
                let mut w = word_val;
                while w != 0 {
                    let tz = w.trailing_zeros() as usize;
                    w &= w - 1;
                    let next = (word_idx << 6) + tz;
                    if next >= SIDECHAIN_NODE_COUNT {
                        break;
                    }
                    if next == target_idx {
                        return true;
                    }
                    if !Self::bit_is_set(&visited, next) && sp < SIDECHAIN_NODE_COUNT {
                        Self::set_bit(&mut visited, next);
                        stack[sp] = next as u16;
                        sp += 1;
                    }
                }
            }
        }
        false
    }

    fn incoming_count(&self, dst_idx: usize) -> usize {
        let mut count = 0usize;
        for row in &self.adj {
            if Self::bit_is_set(row, dst_idx) {
                count += 1;
            }
        }
        count
    }

    /// Add directed sidechain route `src -> dst` with default [`SidechainTapPoint::PostFader`].
    pub fn connect(
        &mut self,
        src: SidechainNode,
        dst: SidechainNode,
    ) -> Result<(), SidechainCycleError> {
        self.connect_tap(src, dst, SidechainTapPoint::PostFader)
    }

    /// Add directed sidechain route `src -> dst` with an explicit tap point.
    ///
    /// Rejects self-loops (`src == dst`), multi-hop cycles (`dst ->* src`), and attempts to
    /// exceed `MAX_SIDECHAIN_SOURCES_PER_NODE` (`16`) incoming edges to `dst` deterministically
    /// with `Err(SidechainCycleError)` while leaving the existing acyclic graph 100% unchanged.
    pub fn connect_tap(
        &mut self,
        src: SidechainNode,
        dst: SidechainNode,
        tap: SidechainTapPoint,
    ) -> Result<(), SidechainCycleError> {
        if src == dst {
            return Err(SidechainCycleError::SelfLoop(src));
        }

        let src_idx = src.index();
        let dst_idx = dst.index();

        // Idempotent connect when edge already exists: update tap point.
        if Self::bit_is_set(&self.adj[src_idx], dst_idx) {
            for i in 0..self.edges.min(self.edge_meta.len()) {
                if self.edge_meta[i].src == src && self.edge_meta[i].dst == dst {
                    self.edge_meta[i].tap = tap;
                    break;
                }
            }
            return Ok(());
        }

        if self.edges >= self.edge_meta.len() {
            return Err(SidechainCycleError::CapacityExceeded);
        }

        if self.incoming_count(dst_idx) >= MAX_SIDECHAIN_SOURCES_PER_NODE {
            return Err(SidechainCycleError::TooManySources(dst));
        }

        // If `src` is reachable from `dst`, inserting `src -> dst` closes a directed cycle.
        if self.is_reachable(dst_idx, src_idx) {
            return Err(SidechainCycleError::CycleDetected { src, dst });
        }

        Self::set_bit(&mut self.adj[src_idx], dst_idx);
        let slot = self.edges;
        self.edge_meta[slot] = SidechainEdge { src, dst, tap };
        self.edges += 1;
        Ok(())
    }

    /// Remove directed sidechain edge `src -> dst`. Returns `true` if the edge existed.
    pub fn disconnect(&mut self, src: SidechainNode, dst: SidechainNode) -> bool {
        let src_idx = src.index();
        let dst_idx = dst.index();
        if Self::bit_is_set(&self.adj[src_idx], dst_idx) {
            Self::clear_bit(&mut self.adj[src_idx], dst_idx);
            // compact edge_meta
            let mut i = 0usize;
            let last = self.edges.min(self.edge_meta.len());
            while i < last {
                if self.edge_meta[i].src == src && self.edge_meta[i].dst == dst {
                    if last > 0 {
                        self.edge_meta[i] = self.edge_meta[last - 1];
                        self.edge_meta[last - 1] = SidechainEdge {
                            src: SidechainNode::Master,
                            dst: SidechainNode::Master,
                            tap: SidechainTapPoint::PostFader,
                        };
                    }
                    break;
                }
                i += 1;
            }
            self.edges = self.edges.saturating_sub(1);
            true
        } else {
            false
        }
    }

    /// Returns `true` if directed edge `src -> dst` is present.
    #[inline]
    pub fn has_edge(&self, src: SidechainNode, dst: SidechainNode) -> bool {
        Self::bit_is_set(&self.adj[src.index()], dst.index())
    }

    /// Remove all incoming sidechain routes targeting `dst`.
    pub fn clear_destination(&mut self, dst: SidechainNode) {
        let old_len = self.edges.min(self.edge_meta.len());
        let dst_idx = dst.index();
        for row in &mut self.adj {
            if Self::bit_is_set(row, dst_idx) {
                Self::clear_bit(row, dst_idx);
                self.edges = self.edges.saturating_sub(1);
            }
        }
        let mut write = 0usize;
        for read in 0..old_len {
            if self.edge_meta[read].dst != dst {
                if write != read {
                    self.edge_meta[write] = self.edge_meta[read];
                }
                write += 1;
            }
        }
        let empty = SidechainEdge {
            src: SidechainNode::Master,
            dst: SidechainNode::Master,
            tap: SidechainTapPoint::PostFader,
        };
        for slot in &mut self.edge_meta[write..old_len] {
            *slot = empty;
        }
    }

    /// Remove all sidechain edges from the graph.
    pub fn clear(&mut self) {
        self.adj.fill([0u64; SIDECHAIN_WORDS]);
        self.edge_meta = [SidechainEdge {
            src: SidechainNode::Master,
            dst: SidechainNode::Master,
            tap: SidechainTapPoint::PostFader,
        }; 256];
        self.edges = 0;
    }

    /// Total number of directed sidechain edges currently active.
    #[inline]
    pub const fn edge_count(&self) -> usize {
        self.edges
    }

    /// Collect all sidechain sources currently feeding `dst` into `out`, returning the count written.
    pub fn sources_for(&self, dst: SidechainNode, out: &mut [SidechainNode]) -> usize {
        let dst_idx = dst.index();
        let mut written = 0usize;
        for (src_idx, row) in self.adj.iter().enumerate() {
            if written >= out.len() {
                break;
            }
            if Self::bit_is_set(row, dst_idx) {
                if let Some(node) = SidechainNode::from_index(src_idx) {
                    out[written] = node;
                    written += 1;
                }
            }
        }
        written
    }

    /// Return tap point for edge `src -> dst` (defaults to [`SidechainTapPoint::PostFader`]).
    #[inline]
    pub fn tap_for(&self, src: SidechainNode, dst: SidechainNode) -> SidechainTapPoint {
        let n = self.edges.min(self.edge_meta.len());
        for e in self.edge_meta.iter().take(n) {
            if e.src == src && e.dst == dst {
                return e.tap;
            }
        }
        SidechainTapPoint::PostFader
    }

    /// Verify global acyclicity across all 277 nodes using Kahn's in-degree algorithm.
    pub fn is_acyclic(&self) -> bool {
        let mut in_deg = [0u16; SIDECHAIN_NODE_COUNT];
        for row in &self.adj {
            for (word_idx, &word_val) in row.iter().enumerate() {
                let mut w = word_val;
                while w != 0 {
                    let tz = w.trailing_zeros() as usize;
                    w &= w - 1;
                    let dst = (word_idx << 6) + tz;
                    if dst < SIDECHAIN_NODE_COUNT {
                        in_deg[dst] = in_deg[dst].saturating_add(1);
                    }
                }
            }
        }

        let mut queue = [0u16; SIDECHAIN_NODE_COUNT];
        let mut head = 0usize;
        let mut tail = 0usize;
        for (i, &deg) in in_deg.iter().enumerate() {
            if deg == 0 {
                queue[tail] = i as u16;
                tail += 1;
            }
        }

        let mut visited = 0usize;
        while head < tail {
            let u = queue[head] as usize;
            head += 1;
            visited += 1;
            for (word_idx, &word_val) in self.adj[u].iter().enumerate() {
                let mut w = word_val;
                while w != 0 {
                    let tz = w.trailing_zeros() as usize;
                    w &= w - 1;
                    let v = (word_idx << 6) + tz;
                    if v < SIDECHAIN_NODE_COUNT && in_deg[v] > 0 {
                        in_deg[v] -= 1;
                        if in_deg[v] == 0 && tail < SIDECHAIN_NODE_COUNT {
                            queue[tail] = v as u16;
                            tail += 1;
                        }
                    }
                }
            }
        }

        visited == SIDECHAIN_NODE_COUNT
    }
}

impl Default for SidechainGraph {
    fn default() -> Self {
        Self::new()
    }
}

// ============================================================================
// 4. StudioDuckerFx (Beat-Synced or External Sidechain Envelope Ducker)
// ============================================================================

/// Trigger mode for [`StudioDuckerFx`].
#[repr(u8)]
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum DuckerMode {
    #[default]
    BeatSync = 0,
    Sidechain = 1,
}

/// Studio stereo envelope ducker supporting tempo-locked beat ducking and external sidechain keying.
///
/// `FxParams`: `K1` Depth (`0..1`), `K2` Release/Recovery (`0..1`), `K3` Attack/Curve (`0..1`),
/// `K4` Sidechain Threshold (`-48..0 dB`), `K5` Mode (`<0.5` BeatSync, `>=0.5` Sidechain),
/// `K6` Wet Mix (`0..1`).
#[derive(Copy, Clone, Debug)]
pub struct StudioDuckerFx {
    sample_rate: f32,
    params: FxParams,
    mode: DuckerMode,
    bpm: f32,
    beats_per_cycle: f32,
    beat_phase: f32,
    depth: f32,
    curve_shape: f32,
    threshold_lin: f32,
    attack_coeff: f32,
    release_coeff: f32,
    mix: f32,
    sc_env: f32,
    duck_env: f32,
    current_gain: f32,
    gain_reduction_db: f32,
    tail_state: TailState,
}

impl StudioDuckerFx {
    pub fn new(sample_rate: f32) -> Self {
        let sr = sanitize_sample_rate(sample_rate);
        let mut fx = Self {
            sample_rate: sr,
            params: FxParams([0.75, 0.35, 0.1, 0.4, 0.0, 1.0]),
            mode: DuckerMode::BeatSync,
            bpm: 120.0,
            beats_per_cycle: 1.0,
            beat_phase: 0.0,
            depth: 0.75,
            curve_shape: 0.5,
            threshold_lin: db_to_linear(-24.0),
            attack_coeff: time_const_coeff(2.0, sr),
            release_coeff: time_const_coeff(140.0, sr),
            mix: 1.0,
            sc_env: 0.0,
            duck_env: 0.0,
            current_gain: 1.0,
            gain_reduction_db: 0.0,
            tail_state: TailState::Sleeping,
        };
        fx.apply_params();
        fx
    }

    pub fn new_44k1() -> Self {
        Self::new(SAMPLE_RATE_F32)
    }

    pub fn set_mode(&mut self, mode: DuckerMode) {
        self.mode = mode;
    }

    pub fn set_bpm(&mut self, bpm: f32) {
        self.bpm = clamp_f32(bpm, 20.0, 300.0);
    }

    /// Set cycle length in quarter-note beats (e.g., `1.0` = 1/4 pumping, `0.5` = 1/8).
    pub fn set_division(&mut self, beats_per_cycle: f32) {
        self.beats_per_cycle = clamp_f32(beats_per_cycle, 0.125, 8.0);
    }

    /// Lock beat phase cleanly to `[0.0, 1.0)` (e.g., `0.0` on bar/beat downbeat).
    pub fn sync_beat_phase(&mut self, phase: f32) {
        let p = scrub_f32(phase);
        self.beat_phase = clamp_unit(p - floor_f32(p));
    }

    pub fn set_depth(&mut self, depth: f32) {
        self.depth = clamp_unit(depth);
    }

    pub fn set_threshold_db(&mut self, threshold_db: f32) {
        self.threshold_lin = db_to_linear(clamp_f32(threshold_db, -60.0, 0.0));
    }

    pub fn set_attack_ms(&mut self, attack_ms: f32) {
        self.attack_coeff = time_const_coeff(clamp_f32(attack_ms, 0.1, 100.0), self.sample_rate);
    }

    pub fn set_release_ms(&mut self, release_ms: f32) {
        self.release_coeff =
            time_const_coeff(clamp_f32(release_ms, 5.0, 2_000.0), self.sample_rate);
    }

    #[inline]
    pub const fn mode(&self) -> DuckerMode {
        self.mode
    }

    #[inline]
    pub const fn current_gain(&self) -> f32 {
        self.current_gain
    }

    #[inline]
    pub const fn gain_reduction_db(&self) -> f32 {
        self.gain_reduction_db
    }

    fn apply_params(&mut self) {
        self.depth = self.params.get(0);
        let rel_ms = 20.0 + self.params.get(1) * 480.0;
        let atk_ms = 0.5 + self.params.get(2) * 19.5;
        self.attack_coeff = time_const_coeff(atk_ms, self.sample_rate);
        self.release_coeff = time_const_coeff(rel_ms, self.sample_rate);
        self.curve_shape = clamp_f32(0.25 + self.params.get(2) * 0.60, 0.25, 0.85);
        let thresh_db = -48.0 + self.params.get(3) * 48.0;
        self.threshold_lin = db_to_linear(thresh_db);
        self.mode = if self.params.get(4) < 0.5 {
            DuckerMode::BeatSync
        } else {
            DuckerMode::Sidechain
        };
        self.mix = self.params.get(5);
    }

    /// Process stereo block with external sidechain input `(sc_left, sc_right)` in Sidechain mode
    /// (or beat-synced curve if currently configured in `DuckerMode::BeatSync`).
    pub fn process_block_sidechain(
        &mut self,
        left: &mut [f32; BLOCK_FRAMES],
        right: &mut [f32; BLOCK_FRAMES],
        sc_left: &[f32; BLOCK_FRAMES],
        sc_right: &[f32; BLOCK_FRAMES],
    ) {
        let in_peak = stereo_peak(left, right);
        let sc_peak = stereo_peak(sc_left, sc_right);
        let active_peak = if in_peak >= sc_peak { in_peak } else { sc_peak };

        if active_peak < SILENCE_THRESHOLD_LINEAR && self.tail_state.is_sleeping() {
            let _ = scrub_stereo_block(left, right);
            self.current_gain = 1.0;
            self.gain_reduction_db = 0.0;
            return;
        }

        let phase_inc = (self.bpm / (60.0 * self.beats_per_cycle)) / self.sample_rate;
        let depth = self.depth;
        let wet = self.mix;
        let dry = 1.0 - wet;
        let mut min_gain = 1.0_f32;

        for i in 0..BLOCK_FRAMES {
            let dl = scrub_f32(left[i]);
            let dr = scrub_f32(right[i]);

            let target_duck = match self.mode {
                DuckerMode::BeatSync => {
                    // Immediate dip at beat_phase == 0.0 recovering smoothly across recovery span.
                    let p = self.beat_phase;
                    self.beat_phase += phase_inc;
                    if self.beat_phase >= 1.0 {
                        self.beat_phase -= floor_f32(self.beat_phase);
                    }
                    let span = self.curve_shape.max(0.05);
                    if p < 0.02 {
                        // 2% fast downbeat attack ramp to full duck depth
                        clamp_unit(p / 0.02)
                    } else if p < span {
                        let rec = clamp_unit((p - 0.02) / (span - 0.02).max(0.01));
                        // Smooth quadratic release back toward 0 ducking
                        let rem = 1.0 - rec;
                        rem * rem
                    } else {
                        0.0
                    }
                }
                DuckerMode::Sidechain => {
                    let al = abs_f32(sc_left[i]);
                    let ar = abs_f32(sc_right[i]);
                    let key = if al >= ar { al } else { ar };
                    if key > self.sc_env {
                        self.sc_env = key;
                    } else {
                        self.sc_env =
                            scrub_f32(self.sc_env + self.release_coeff * (key - self.sc_env));
                    }
                    if self.sc_env > self.threshold_lin {
                        let denom = (1.0 - self.threshold_lin).max(0.05);
                        clamp_unit((self.sc_env - self.threshold_lin) / denom)
                    } else {
                        0.0
                    }
                }
            };

            let smooth_c = if target_duck > self.duck_env {
                self.attack_coeff
            } else {
                self.release_coeff
            };
            self.duck_env = clamp_unit(self.duck_env + smooth_c * (target_duck - self.duck_env));

            let gain = clamp_unit(1.0 - self.duck_env * depth);
            if gain < min_gain {
                min_gain = gain;
            }
            self.current_gain = gain;

            left[i] = dl * dry + (dl * gain) * wet;
            right[i] = dr * dry + (dr * gain) * wet;
        }

        let _ = scrub_stereo_block(left, right);
        self.gain_reduction_db = clamp_f32(-linear_to_db(min_gain.max(1.0e-5)), 0.0, 96.0);

        if active_peak >= SILENCE_THRESHOLD_LINEAR {
            self.tail_state = TailState::Active;
        } else if self.duck_env < 1.0e-4 && self.sc_env < SILENCE_THRESHOLD_LINEAR {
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
}

impl Default for StudioDuckerFx {
    fn default() -> Self {
        Self::new_44k1()
    }
}

impl FxProcessor for StudioDuckerFx {
    fn process_block(&mut self, left: &mut [f32; BLOCK_FRAMES], right: &mut [f32; BLOCK_FRAMES]) {
        let key_l = *left;
        let key_r = *right;
        self.process_block_sidechain(left, right, &key_l, &key_r);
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
        self.beat_phase = 0.0;
        self.sc_env = 0.0;
        self.duck_env = 0.0;
        self.current_gain = 1.0;
        self.gain_reduction_db = 0.0;
        self.tail_state = TailState::Sleeping;
    }
}

impl StudioDuckerFx {
    pub fn visual_snapshot(&self) -> FxVisualSnapshot {
        let mut snap = FxVisualSnapshot::empty();
        snap.comp_gr_db = self.gain_reduction_db;
        snap.lfo_phase = self.beat_phase;
        snap.lfo_value = 1.0 - self.duck_env;
        snap
    }
}

// ============================================================================
// 5. StudioMultiDelayFx (Up to 4,000 ms via DelayBuffer + Tempo Sync + Digital 16 ms Xfade + Tape)
// ============================================================================

/// Studio stereo ping-pong multi-tap delay with up to `4,000 ms` external [`DelayBuffer`]
/// support, tempo sync (`1/16..8 beats`), Digital 16 ms clickless crossfade, Tape moving-head
/// pitch glide + saturation, and feedback LP + HP filtering.
///
/// `FxParams`: `K1` Time, `K2` Feedback, `K3` Ping-Pong Cross-Mix, `K4` Feedback LP,
/// `K5` Feedback HP, `K6` Wet Mix.
#[derive(Clone, Debug)]
pub struct StudioMultiDelayFx {
    sample_rate: f32,
    buf_l: [f32; STUDIO_DELAY_RING_LEN],
    buf_r: [f32; STUDIO_DELAY_RING_LEN],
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
    target_sub_tap: f32,
    cur_delay_l: f32,
    cur_delay_r: f32,
    cur_sub_tap: f32,
    xfade_from_l: f32,
    xfade_from_r: f32,
    xfade_from_sub: f32,
    xfade_rem: u16,
    tape_glide_coeff: f32,
    tape_wow_phase: f32,
    feedback: f32,
    ping_pong: f32,
    lp_coeff: f32,
    hp_coeff: f32,
    mix: f32,
    tail_state: TailState,
    tail_budget_samples: u32,
}

impl StudioMultiDelayFx {
    pub fn new(sample_rate: f32) -> Self {
        let sr = sanitize_sample_rate(sample_rate);
        let mut fx = Self {
            sample_rate: sr,
            buf_l: [0.0; STUDIO_DELAY_RING_LEN],
            buf_r: [0.0; STUDIO_DELAY_RING_LEN],
            write_idx: 0,
            lp_l: 0.0,
            lp_r: 0.0,
            hp_l: 0.0,
            hp_r: 0.0,
            params: FxParams([0.35, 0.45, 0.65, 0.70, 0.15, 0.35]),
            mode: DelayMode::Digital,
            tempo_sync: false,
            use_external_buffer_range: false,
            bpm: 120.0,
            division: TempoDivision::EighthDotted,
            explicit_delay_ms: None,
            target_delay_l: 4_410.0,
            target_delay_r: 3_307.5,
            target_sub_tap: 2_205.0,
            cur_delay_l: 4_410.0,
            cur_delay_r: 3_307.5,
            cur_sub_tap: 2_205.0,
            xfade_from_l: 4_410.0,
            xfade_from_r: 3_307.5,
            xfade_from_sub: 2_205.0,
            xfade_rem: 0,
            tape_glide_coeff: one_pole_coeff(6.0, sr),
            tape_wow_phase: 0.0,
            feedback: 0.45,
            ping_pong: 0.65,
            lp_coeff: 0.5,
            hp_coeff: 0.02,
            mix: 0.35,
            tail_state: TailState::Sleeping,
            tail_budget_samples: 44_100,
        };
        fx.apply_params();
        fx.cur_delay_l = fx.target_delay_l;
        fx.cur_delay_r = fx.target_delay_r;
        fx.cur_sub_tap = fx.target_sub_tap;
        fx
    }

    pub fn new_44k1() -> Self {
        Self::new(SAMPLE_RATE_F32)
    }

    pub fn set_delay_mode(&mut self, mode: DelayMode) {
        if mode == self.mode {
            return;
        }
        if mode == DelayMode::Digital && self.mode == DelayMode::Tape {
            let mid_l = abs_f32(self.cur_delay_l - self.target_delay_l) > 0.5;
            let mid_r = abs_f32(self.cur_delay_r - self.target_delay_r) > 0.5;
            let mid_s = abs_f32(self.cur_sub_tap - self.target_sub_tap) > 0.5;
            if mid_l || mid_r || mid_s {
                if self.tail_state.is_sleeping() {
                    self.cur_delay_l = self.target_delay_l;
                    self.cur_delay_r = self.target_delay_r;
                    self.cur_sub_tap = self.target_sub_tap;
                    self.xfade_rem = 0;
                } else {
                    self.xfade_from_l = self.cur_delay_l;
                    self.xfade_from_r = self.cur_delay_r;
                    self.xfade_from_sub = self.cur_sub_tap;
                    self.cur_delay_l = self.target_delay_l;
                    self.cur_delay_r = self.target_delay_r;
                    self.cur_sub_tap = self.target_sub_tap;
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

    pub fn set_delay_ms(&mut self, ms: f32) {
        self.tempo_sync = false;
        self.explicit_delay_ms = Some(clamp_f32(ms, 2.0, DELAY_MAX_MS));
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
        let ms_sub = (self.cur_sub_tap * 1_000.0) / self.sample_rate;
        snap.delay_tap_ms = [ms_sub, ms_r, ms_l, ms_l + ms_r];
        snap.delay_tap_gain = [0.25, 0.75, 0.75, self.feedback];
        snap.delay_feedback = self.feedback;
        snap.delay_is_tape = self.mode == DelayMode::Tape;
        snap
    }

    fn apply_params(&mut self) {
        let max_4s = (DELAY_4S_LEN - 4) as f32;
        let min_delay = (self.sample_rate * 0.002).clamp(2.0, max_4s);
        let base = if let Some(ms) = self.explicit_delay_ms {
            (ms * 0.001 * self.sample_rate).clamp(min_delay, max_4s)
        } else if self.tempo_sync {
            self.division
                .to_samples(self.bpm, self.sample_rate)
                .clamp(min_delay, max_4s)
        } else {
            let max_knob = if self.use_external_buffer_range {
                max_4s
            } else {
                (STUDIO_DELAY_RING_LEN - 4) as f32
            };
            min_delay + self.params.get(0) * (max_knob - min_delay)
        };

        let pp = self.params.get(2);
        self.ping_pong = pp;
        let r_scale = 1.0 - (0.25 * pp);
        let new_l = clamp_f32(base, 2.0, max_4s);
        let new_r = clamp_f32(base * r_scale, 2.0, max_4s);
        let new_sub = clamp_f32(base * 0.5, 1.0, max_4s);

        let changed = abs_f32(new_l - self.cur_delay_l) > 0.5
            || abs_f32(new_r - self.cur_delay_r) > 0.5
            || abs_f32(new_sub - self.cur_sub_tap) > 0.5;
        if self.tail_state.is_sleeping() {
            self.cur_delay_l = new_l;
            self.cur_delay_r = new_r;
            self.cur_sub_tap = new_sub;
            self.xfade_rem = 0;
        } else if changed && self.mode == DelayMode::Digital {
            self.xfade_from_l = self.cur_delay_l;
            self.xfade_from_r = self.cur_delay_r;
            self.xfade_from_sub = self.cur_sub_tap;
            self.cur_delay_l = new_l;
            self.cur_delay_r = new_r;
            self.cur_sub_tap = new_sub;
            self.xfade_rem = DELAY_DIGITAL_XFADE_SAMPLES;
        }
        self.target_delay_l = new_l;
        self.target_delay_r = new_r;
        self.target_sub_tap = new_sub;

        self.feedback = clamp_f32(self.params.get(1) * 0.90, 0.0, 0.90);
        let lp_hz = map_exp_freq(self.params.get(3), 500.0, 18_000.0);
        self.lp_coeff = one_pole_coeff(lp_hz, self.sample_rate);
        let hp_hz = map_exp_freq(self.params.get(4), 20.0, 2_000.0);
        self.hp_coeff = one_pole_coeff(hp_hz, self.sample_rate);
        self.mix = self.params.get(5);

        let max_tap = self.target_delay_l.max(self.target_delay_r);
        let repeats = if self.feedback <= 0.01 {
            1.0
        } else {
            (11.5 / (1.0 - self.feedback)).clamp(1.0, 120.0)
        };
        self.tail_budget_samples = ((max_tap * repeats) as u32)
            .saturating_add(BLOCK_FRAMES as u32 * 2)
            .clamp(BLOCK_FRAMES as u32 * 2, 705_600);
    }

    #[inline]
    fn read_frac(buf: &[f32; STUDIO_DELAY_RING_LEN], write_idx: usize, delay: f32) -> f32 {
        let clamped = clamp_f32(delay, 1.0, (STUDIO_DELAY_RING_LEN - 3) as f32);
        let whole = floor_f32(clamped) as usize;
        let frac = clamped - (whole as f32);
        let idx0 = write_idx.wrapping_sub(whole) & STUDIO_DELAY_RING_MASK;
        let idx1 = write_idx.wrapping_sub(whole + 1) & STUDIO_DELAY_RING_MASK;
        let s0 = scrub_f32(buf[idx0]);
        let s1 = scrub_f32(buf[idx1]);
        scrub_f32(s0 + (s1 - s0) * frac)
    }

    /// Process a stereo block using an external 4,000 ms [`DelayBuffer`] (`176,640` stereo frames).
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
        let lp_c = self.lp_coeff;
        let hp_c = self.hp_coeff;
        let wet = self.mix;
        let dry = 1.0 - wet;
        let is_tape = self.mode == DelayMode::Tape;
        let glide = self.tape_glide_coeff;
        let wow_inc = 0.65 / self.sample_rate;
        let max_d = (cap - 4) as f32;

        for i in 0..BLOCK_FRAMES {
            let in_l = scrub_f32(left[i]);
            let in_r = scrub_f32(right[i]);

            let (tap_l, tap_r, sub_l, sub_r) = if is_tape {
                self.cur_delay_l =
                    scrub_f32(self.cur_delay_l + glide * (self.target_delay_l - self.cur_delay_l));
                self.cur_delay_r =
                    scrub_f32(self.cur_delay_r + glide * (self.target_delay_r - self.cur_delay_r));
                self.cur_sub_tap =
                    scrub_f32(self.cur_sub_tap + glide * (self.target_sub_tap - self.cur_sub_tap));
                self.tape_wow_phase += wow_inc;
                if self.tape_wow_phase >= 1.0 {
                    self.tape_wow_phase -= 1.0;
                }
                let wow = sin_f32(TAU * self.tape_wow_phase) * 3.5;
                (
                    read_ring_frac(
                        &buf_l[..cap],
                        *write_idx,
                        clamp_f32(self.cur_delay_l + wow, 1.0, max_d),
                    ),
                    read_ring_frac(
                        &buf_r[..cap],
                        *write_idx,
                        clamp_f32(self.cur_delay_r - wow, 1.0, max_d),
                    ),
                    read_ring_frac(
                        &buf_r[..cap],
                        *write_idx,
                        clamp_f32(self.cur_sub_tap + wow * 0.5, 1.0, max_d),
                    ),
                    read_ring_frac(
                        &buf_l[..cap],
                        *write_idx,
                        clamp_f32(self.cur_sub_tap - wow * 0.5, 1.0, max_d),
                    ),
                )
            } else if self.xfade_rem > 0 {
                let done = DELAY_DIGITAL_XFADE_SAMPLES.saturating_sub(self.xfade_rem);
                let t = ((done as f32) + 1.0) / (DELAY_DIGITAL_XFADE_SAMPLES as f32);
                let (g_old, g_new) = equal_power_gains(t);
                let ol = read_ring_frac(
                    &buf_l[..cap],
                    *write_idx,
                    clamp_f32(self.xfade_from_l, 1.0, max_d),
                );
                let or = read_ring_frac(
                    &buf_r[..cap],
                    *write_idx,
                    clamp_f32(self.xfade_from_r, 1.0, max_d),
                );
                let osl = read_ring_frac(
                    &buf_r[..cap],
                    *write_idx,
                    clamp_f32(self.xfade_from_sub, 1.0, max_d),
                );
                let osr = read_ring_frac(
                    &buf_l[..cap],
                    *write_idx,
                    clamp_f32(self.xfade_from_sub, 1.0, max_d),
                );
                let nl = read_ring_frac(
                    &buf_l[..cap],
                    *write_idx,
                    clamp_f32(self.cur_delay_l, 1.0, max_d),
                );
                let nr = read_ring_frac(
                    &buf_r[..cap],
                    *write_idx,
                    clamp_f32(self.cur_delay_r, 1.0, max_d),
                );
                let nsl = read_ring_frac(
                    &buf_r[..cap],
                    *write_idx,
                    clamp_f32(self.cur_sub_tap, 1.0, max_d),
                );
                let nsr = read_ring_frac(
                    &buf_l[..cap],
                    *write_idx,
                    clamp_f32(self.cur_sub_tap, 1.0, max_d),
                );
                self.xfade_rem -= 1;
                (
                    scrub_f32(ol * g_old + nl * g_new),
                    scrub_f32(or * g_old + nr * g_new),
                    scrub_f32(osl * g_old + nsl * g_new),
                    scrub_f32(osr * g_old + nsr * g_new),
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
                    read_ring_frac(
                        &buf_r[..cap],
                        *write_idx,
                        clamp_f32(self.cur_sub_tap, 1.0, max_d),
                    ),
                    read_ring_frac(
                        &buf_l[..cap],
                        *write_idx,
                        clamp_f32(self.cur_sub_tap, 1.0, max_d),
                    ),
                )
            };

            self.lp_l = scrub_f32(self.lp_l + lp_c * (tap_l - self.lp_l));
            self.lp_r = scrub_f32(self.lp_r + lp_c * (tap_r - self.lp_r));
            self.hp_l = scrub_f32(self.hp_l + hp_c * (self.lp_l - self.hp_l));
            self.hp_r = scrub_f32(self.hp_r + hp_c * (self.lp_r - self.hp_r));

            let filt_l = self.lp_l - self.hp_l;
            let filt_r = self.lp_r - self.hp_r;
            let sat_drive = if is_tape { 1.3 } else { 1.0 };
            let fb_l = tanh_approx_f32((filt_l * straight + filt_r * pp) * fb * sat_drive);
            let fb_r = tanh_approx_f32((filt_r * straight + filt_l * pp) * fb * sat_drive);

            buf_l[*write_idx] = scrub_f32(in_l + fb_l);
            buf_r[*write_idx] = scrub_f32(in_r + fb_r);
            *write_idx += 1;
            if *write_idx >= cap {
                *write_idx = 0;
            }
            let wet_l = tap_l * 0.75 + sub_l * 0.25;
            let wet_r = tap_r * 0.75 + sub_r * 0.25;
            left[i] = in_l * dry + wet_l * wet;
            right[i] = in_r * dry + wet_r * wet;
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

impl Default for StudioMultiDelayFx {
    fn default() -> Self {
        Self::new_44k1()
    }
}

impl FxProcessor for StudioMultiDelayFx {
    fn process_block(&mut self, left: &mut [f32; BLOCK_FRAMES], right: &mut [f32; BLOCK_FRAMES]) {
        let in_peak = stereo_peak(left, right);
        if in_peak < SILENCE_THRESHOLD_LINEAR && self.tail_state.is_sleeping() {
            let _ = scrub_stereo_block(left, right);
            return;
        }

        let fb = self.feedback;
        let pp = self.ping_pong;
        let straight = 1.0 - pp;
        let lp_c = self.lp_coeff;
        let hp_c = self.hp_coeff;
        let wet = self.mix;
        let dry = 1.0 - wet;
        let is_tape = self.mode == DelayMode::Tape;
        let glide = self.tape_glide_coeff;
        let wow_inc = 0.65 / self.sample_rate;
        let max_inline = (STUDIO_DELAY_RING_LEN - 4) as f32;

        for i in 0..BLOCK_FRAMES {
            let in_l = scrub_f32(left[i]);
            let in_r = scrub_f32(right[i]);

            let (tap_l, tap_r, sub_l, sub_r) = if is_tape {
                let tl = self.target_delay_l.min(max_inline);
                let tr = self.target_delay_r.min(max_inline);
                let ts = self.target_sub_tap.min(max_inline);
                self.cur_delay_l = scrub_f32(self.cur_delay_l + glide * (tl - self.cur_delay_l));
                self.cur_delay_r = scrub_f32(self.cur_delay_r + glide * (tr - self.cur_delay_r));
                self.cur_sub_tap = scrub_f32(self.cur_sub_tap + glide * (ts - self.cur_sub_tap));
                self.tape_wow_phase += wow_inc;
                if self.tape_wow_phase >= 1.0 {
                    self.tape_wow_phase -= 1.0;
                }
                let wow = sin_f32(TAU * self.tape_wow_phase) * 3.5;
                (
                    Self::read_frac(&self.buf_l, self.write_idx, self.cur_delay_l + wow),
                    Self::read_frac(&self.buf_r, self.write_idx, self.cur_delay_r - wow),
                    Self::read_frac(&self.buf_r, self.write_idx, self.cur_sub_tap + wow * 0.5),
                    Self::read_frac(&self.buf_l, self.write_idx, self.cur_sub_tap - wow * 0.5),
                )
            } else if self.xfade_rem > 0 {
                let done = DELAY_DIGITAL_XFADE_SAMPLES.saturating_sub(self.xfade_rem);
                let t = ((done as f32) + 1.0) / (DELAY_DIGITAL_XFADE_SAMPLES as f32);
                let (g_old, g_new) = equal_power_gains(t);
                let ol = Self::read_frac(&self.buf_l, self.write_idx, self.xfade_from_l);
                let or = Self::read_frac(&self.buf_r, self.write_idx, self.xfade_from_r);
                let osl = Self::read_frac(&self.buf_r, self.write_idx, self.xfade_from_sub);
                let osr = Self::read_frac(&self.buf_l, self.write_idx, self.xfade_from_sub);
                let nl = Self::read_frac(&self.buf_l, self.write_idx, self.cur_delay_l);
                let nr = Self::read_frac(&self.buf_r, self.write_idx, self.cur_delay_r);
                let nsl = Self::read_frac(&self.buf_r, self.write_idx, self.cur_sub_tap);
                let nsr = Self::read_frac(&self.buf_l, self.write_idx, self.cur_sub_tap);
                self.xfade_rem -= 1;
                (
                    scrub_f32(ol * g_old + nl * g_new),
                    scrub_f32(or * g_old + nr * g_new),
                    scrub_f32(osl * g_old + nsl * g_new),
                    scrub_f32(osr * g_old + nsr * g_new),
                )
            } else {
                (
                    Self::read_frac(&self.buf_l, self.write_idx, self.cur_delay_l),
                    Self::read_frac(&self.buf_r, self.write_idx, self.cur_delay_r),
                    Self::read_frac(&self.buf_r, self.write_idx, self.cur_sub_tap),
                    Self::read_frac(&self.buf_l, self.write_idx, self.cur_sub_tap),
                )
            };

            self.lp_l = scrub_f32(self.lp_l + lp_c * (tap_l - self.lp_l));
            self.lp_r = scrub_f32(self.lp_r + lp_c * (tap_r - self.lp_r));
            self.hp_l = scrub_f32(self.hp_l + hp_c * (self.lp_l - self.hp_l));
            self.hp_r = scrub_f32(self.hp_r + hp_c * (self.lp_r - self.hp_r));

            let filt_l = self.lp_l - self.hp_l;
            let filt_r = self.lp_r - self.hp_r;
            let sat_drive = if is_tape { 1.3 } else { 1.0 };
            let fb_l = tanh_approx_f32((filt_l * straight + filt_r * pp) * fb * sat_drive);
            let fb_r = tanh_approx_f32((filt_r * straight + filt_l * pp) * fb * sat_drive);

            self.buf_l[self.write_idx] = scrub_f32(in_l + fb_l);
            self.buf_r[self.write_idx] = scrub_f32(in_r + fb_r);
            self.write_idx = (self.write_idx + 1) & STUDIO_DELAY_RING_MASK;

            let wet_l = tap_l * 0.75 + sub_l * 0.25;
            let wet_r = tap_r * 0.75 + sub_r * 0.25;
            left[i] = in_l * dry + wet_l * wet;
            right[i] = in_r * dry + wet_r * wet;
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
        self.cur_delay_l = self.target_delay_l;
        self.cur_delay_r = self.target_delay_r;
        self.cur_sub_tap = self.target_sub_tap;
        self.xfade_from_l = self.target_delay_l;
        self.xfade_from_r = self.target_delay_r;
        self.xfade_from_sub = self.target_sub_tap;
        self.tail_state = TailState::Sleeping;
    }
}

// ============================================================================
// 6. StudioMultiReverbFx (8-Line Walsh-Hadamard FDN + 4 Stereo Allpass + Jot T60 + 4-LFO + Pre-Delay)
// ============================================================================

/// Acoustic space algorithm for [`StudioMultiReverbFx`].
#[repr(u8)]
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum ReverbAlgo {
    Room = 0,
    #[default]
    Plate = 1,
    Hall = 2,
}

/// Studio stereo multi-algorithm reverb (`Room`, `Plate`, `Hall`) built on an **8-line
/// Walsh-Hadamard FDN**, **4 stereo allpass diffusers**, **Jot per-line T60 absorbent damping**,
/// **4-line LFO modulation**, smooth interpolated room-size glide, and `0..100 ms` pre-delay.
///
/// `FxParams`: `K1` Decay, `K2` Pre-Delay (`0..100 ms`), `K3` Damping, `K4` Size,
/// `K5` Algorithm (`Room`/`Plate`/`Hall`), `K6` Wet Mix.
#[derive(Clone, Debug)]
pub struct StudioMultiReverbFx {
    sample_rate: f32,
    algo: ReverbAlgo,
    pre_l: [f32; STUDIO_REVERB_PREDELAY_LEN],
    pre_r: [f32; STUDIO_REVERB_PREDELAY_LEN],
    pre_idx: usize,
    ap1_l: [f32; MREV_AP1_LEN],
    ap1_r: [f32; MREV_AP1_LEN],
    ap2_l: [f32; MREV_AP2_LEN],
    ap2_r: [f32; MREV_AP2_LEN],
    ap3_l: [f32; MREV_AP3_LEN],
    ap3_r: [f32; MREV_AP3_LEN],
    ap4_l: [f32; MREV_AP4_LEN],
    ap4_r: [f32; MREV_AP4_LEN],
    ap_idx: [usize; 4],
    fdn0: [f32; MREV_FDN_LEN[0]],
    fdn1: [f32; MREV_FDN_LEN[1]],
    fdn2: [f32; MREV_FDN_LEN[2]],
    fdn3: [f32; MREV_FDN_LEN[3]],
    fdn4: [f32; MREV_FDN_LEN[4]],
    fdn5: [f32; MREV_FDN_LEN[5]],
    fdn6: [f32; MREV_FDN_LEN[6]],
    fdn7: [f32; MREV_FDN_LEN[7]],
    fdn_idx: [usize; 8],
    lp_state: [f32; 8],
    hp_state: [f32; 8],
    jot_g_dc: [f32; 8],
    jot_b: [f32; 8],
    lfo_phase: [f32; 4],
    lfo_inc: [f32; 4],
    lfo_depth: f32,
    params: FxParams,
    pre_delay_samples: usize,
    rt60_dc_s: f32,
    rt60_nyq_s: f32,
    hp_coeff: f32,
    target_size_scale: f32,
    cur_size_scale: f32,
    size_glide_coeff: f32,
    diffusion: f32,
    mix: f32,
    tail_state: TailState,
    tail_budget_samples: u32,
}

impl StudioMultiReverbFx {
    pub fn new(sample_rate: f32) -> Self {
        let sr = sanitize_sample_rate(sample_rate);
        let mut fx = Self {
            sample_rate: sr,
            algo: ReverbAlgo::Plate,
            pre_l: [0.0; STUDIO_REVERB_PREDELAY_LEN],
            pre_r: [0.0; STUDIO_REVERB_PREDELAY_LEN],
            pre_idx: 0,
            ap1_l: [0.0; MREV_AP1_LEN],
            ap1_r: [0.0; MREV_AP1_LEN],
            ap2_l: [0.0; MREV_AP2_LEN],
            ap2_r: [0.0; MREV_AP2_LEN],
            ap3_l: [0.0; MREV_AP3_LEN],
            ap3_r: [0.0; MREV_AP3_LEN],
            ap4_l: [0.0; MREV_AP4_LEN],
            ap4_r: [0.0; MREV_AP4_LEN],
            ap_idx: [0; 4],
            fdn0: [0.0; MREV_FDN_LEN[0]],
            fdn1: [0.0; MREV_FDN_LEN[1]],
            fdn2: [0.0; MREV_FDN_LEN[2]],
            fdn3: [0.0; MREV_FDN_LEN[3]],
            fdn4: [0.0; MREV_FDN_LEN[4]],
            fdn5: [0.0; MREV_FDN_LEN[5]],
            fdn6: [0.0; MREV_FDN_LEN[6]],
            fdn7: [0.0; MREV_FDN_LEN[7]],
            fdn_idx: [0; 8],
            lp_state: [0.0; 8],
            hp_state: [0.0; 8],
            jot_g_dc: [0.75; 8],
            jot_b: [0.25; 8],
            lfo_phase: [0.0, 0.25, 0.5, 0.75],
            lfo_inc: [0.29 / sr, 0.43 / sr, 0.61 / sr, 0.83 / sr],
            lfo_depth: 7.0,
            params: FxParams([0.55, 0.15, 0.65, 0.70, 0.50, 0.30]),
            pre_delay_samples: 660,
            rt60_dc_s: 2.2,
            rt60_nyq_s: 1.1,
            hp_coeff: one_pole_coeff(45.0, sr),
            target_size_scale: 0.75,
            cur_size_scale: 0.75,
            size_glide_coeff: one_pole_coeff(8.0, sr),
            diffusion: 0.58,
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

    pub fn set_algorithm(&mut self, algo: ReverbAlgo) {
        self.algo = algo;
        let k5 = match algo {
            ReverbAlgo::Room => 0.15,
            ReverbAlgo::Plate => 0.50,
            ReverbAlgo::Hall => 0.85,
        };
        self.params.set(4, k5);
        self.apply_params();
    }

    #[inline]
    pub const fn algorithm(&self) -> ReverbAlgo {
        self.algo
    }

    pub fn visual_snapshot(&self) -> FxVisualSnapshot {
        let mut snap = FxVisualSnapshot::empty();
        let pre_ms = (self.pre_delay_samples as f32 * 1_000.0) / self.sample_rate;
        snap.reverb_predelay_ms = pre_ms;
        snap.reverb_rt60_s = self.rt60_dc_s;
        snap.reverb_decay_env = eval_reverb_decay_32(self.rt60_dc_s, pre_ms);
        snap
    }

    fn update_jot_coeffs(&mut self, size_scale: f32) {
        let sr = self.sample_rate;
        let t60_dc = self.rt60_dc_s.max(0.15);
        let t60_nyq = self.rt60_nyq_s.clamp(0.08, t60_dc);
        for k in 0..8 {
            let eff_len = ((MREV_FDN_LEN[k] as f32) * size_scale).max(64.0);
            let g_dc = clamp_f32(exp2_f32(-9.965_784 * eff_len / (sr * t60_dc)), 0.05, 0.993);
            let g_nyq = clamp_f32(exp2_f32(-9.965_784 * eff_len / (sr * t60_nyq)), 0.02, g_dc);
            let r = (g_nyq / g_dc).clamp(0.05, 1.0);
            let b = clamp_f32((1.0 - r) / (1.0 + r), 0.0, 0.92);
            self.jot_g_dc[k] = g_dc;
            self.jot_b[k] = b;
        }
    }

    fn apply_params(&mut self) {
        let algo_val = self.params.get(4);
        self.algo = if algo_val < (1.0 / 3.0) {
            ReverbAlgo::Room
        } else if algo_val < (2.0 / 3.0) {
            ReverbAlgo::Plate
        } else {
            ReverbAlgo::Hall
        };

        let (size_min, size_max, diff_base, rt60_min, rt60_max, mod_depth) = match self.algo {
            ReverbAlgo::Room => (0.28, 0.62, 0.45, 0.20, 2.4, 3.5),
            ReverbAlgo::Plate => (0.45, 0.85, 0.65, 0.30, 5.0, 6.5),
            ReverbAlgo::Hall => (0.62, 0.97, 0.58, 0.40, 8.0, 9.5),
        };

        let k0 = self.params.get(0);
        self.rt60_dc_s = rt60_min + (rt60_max - rt60_min) * (k0 * k0 * 0.65 + k0 * 0.35);
        let hf_ratio = 0.15 + self.params.get(2) * 0.80;
        self.rt60_nyq_s = (self.rt60_dc_s * hf_ratio).max(0.08);
        let pre_ms = self.params.get(1) * 100.0;
        self.pre_delay_samples =
            ((pre_ms * 0.001 * self.sample_rate) as usize).clamp(0, STUDIO_REVERB_PREDELAY_LEN - 1);
        self.hp_coeff = one_pole_coeff(45.0, self.sample_rate);
        self.target_size_scale = clamp_f32(
            size_min + self.params.get(3) * (size_max - size_min),
            0.25,
            0.97,
        );
        self.diffusion = diff_base;
        self.lfo_depth = mod_depth;
        self.mix = self.params.get(5);

        if self.tail_state.is_sleeping() {
            self.cur_size_scale = self.target_size_scale;
        }
        self.update_jot_coeffs(self.cur_size_scale);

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
    fn read_fdn_frac<const N: usize>(buf: &[f32; N], write_idx: usize, delay: f32) -> f32 {
        read_ring_frac(buf, write_idx, delay)
    }
}

impl Default for StudioMultiReverbFx {
    fn default() -> Self {
        Self::new_44k1()
    }
}

impl FxProcessor for StudioMultiReverbFx {
    fn process_block(&mut self, left: &mut [f32; BLOCK_FRAMES], right: &mut [f32; BLOCK_FRAMES]) {
        let in_peak = stereo_peak(left, right);
        if in_peak < SILENCE_THRESHOLD_LINEAR && self.tail_state.is_sleeping() {
            let _ = scrub_stereo_block(left, right);
            return;
        }

        let pre_d = self.pre_delay_samples;
        let hp_c = self.hp_coeff;
        let diff = self.diffusion;
        let mod_depth = self.lfo_depth;
        let glide = self.size_glide_coeff;
        let wet = self.mix;
        let dry = 1.0 - wet;

        for i in 0..BLOCK_FRAMES {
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

            // Pre-delay stage (0..100 ms); ring always advances to avoid stale replay.
            let r_idx = if self.pre_idx >= pre_d {
                self.pre_idx - pre_d
            } else {
                self.pre_idx + STUDIO_REVERB_PREDELAY_LEN - pre_d
            };
            let (p_l, p_r) = if pre_d == 0 {
                (in_l, in_r)
            } else {
                (scrub_f32(self.pre_l[r_idx]), scrub_f32(self.pre_r[r_idx]))
            };
            self.pre_l[self.pre_idx] = in_l;
            self.pre_r[self.pre_idx] = in_r;
            self.pre_idx += 1;
            if self.pre_idx >= STUDIO_REVERB_PREDELAY_LEN {
                self.pre_idx = 0;
            }

            // 4-stage stereo input allpass diffusion.
            let d1_l = Self::process_allpass(&mut self.ap1_l, self.ap_idx[0], p_l, diff);
            let d1_r = Self::process_allpass(&mut self.ap1_r, self.ap_idx[0], p_r, diff);
            self.ap_idx[0] += 1;
            if self.ap_idx[0] >= MREV_AP1_LEN {
                self.ap_idx[0] = 0;
            }

            let d2_l = Self::process_allpass(&mut self.ap2_l, self.ap_idx[1], d1_l, diff * 0.90);
            let d2_r = Self::process_allpass(&mut self.ap2_r, self.ap_idx[1], d1_r, diff * 0.90);
            self.ap_idx[1] += 1;
            if self.ap_idx[1] >= MREV_AP2_LEN {
                self.ap_idx[1] = 0;
            }

            let d3_l = Self::process_allpass(&mut self.ap3_l, self.ap_idx[2], d2_l, diff * 0.80);
            let d3_r = Self::process_allpass(&mut self.ap3_r, self.ap_idx[2], d2_r, diff * 0.80);
            self.ap_idx[2] += 1;
            if self.ap_idx[2] >= MREV_AP3_LEN {
                self.ap_idx[2] = 0;
            }

            let d4_l = Self::process_allpass(&mut self.ap4_l, self.ap_idx[3], d3_l, diff * 0.70);
            let d4_r = Self::process_allpass(&mut self.ap4_r, self.ap_idx[3], d3_r, diff * 0.70);
            self.ap_idx[3] += 1;
            if self.ap_idx[3] >= MREV_AP4_LEN {
                self.ap_idx[3] = 0;
            }

            // 4-line LFO shimmer modulation
            let mut m = [0.0_f32; 4];
            for ch in 0..4 {
                m[ch] = sin_f32(TAU * self.lfo_phase[ch]) * mod_depth;
                self.lfo_phase[ch] += self.lfo_inc[ch];
                if self.lfo_phase[ch] >= 1.0 {
                    self.lfo_phase[ch] -= 1.0;
                }
            }

            // Read 8 mutually prime FDN lines
            let taps = [
                Self::read_fdn_frac(
                    &self.fdn0,
                    self.fdn_idx[0],
                    (MREV_FDN_LEN[0] as f32) * size + m[0],
                ),
                Self::read_fdn_frac(
                    &self.fdn1,
                    self.fdn_idx[1],
                    (MREV_FDN_LEN[1] as f32) * size + m[1],
                ),
                Self::read_fdn_frac(
                    &self.fdn2,
                    self.fdn_idx[2],
                    (MREV_FDN_LEN[2] as f32) * size + m[2],
                ),
                Self::read_fdn_frac(
                    &self.fdn3,
                    self.fdn_idx[3],
                    (MREV_FDN_LEN[3] as f32) * size + m[3],
                ),
                Self::read_fdn_frac(&self.fdn4, self.fdn_idx[4], (MREV_FDN_LEN[4] as f32) * size),
                Self::read_fdn_frac(&self.fdn5, self.fdn_idx[5], (MREV_FDN_LEN[5] as f32) * size),
                Self::read_fdn_frac(&self.fdn6, self.fdn_idx[6], (MREV_FDN_LEN[6] as f32) * size),
                Self::read_fdn_frac(&self.fdn7, self.fdn_idx[7], (MREV_FDN_LEN[7] as f32) * size),
            ];

            // Jot per-line T60 absorbent LP + 45 Hz HP DC blocker
            let mut fb_vec = [0.0_f32; 8];
            for k in 0..8 {
                let b = self.jot_b[k];
                let lp = scrub_f32((1.0 - b) * taps[k] + b * self.lp_state[k]);
                self.lp_state[k] = lp;
                self.hp_state[k] = scrub_f32(self.hp_state[k] + hp_c * (lp - self.hp_state[k]));
                fb_vec[k] = scrub_f32((lp - self.hp_state[k]) * self.jot_g_dc[k]);
            }

            // Orthogonal 8-line Walsh-Hadamard mixing matrix (H_8 / sqrt(8))
            walsh_hadamard_8(&mut fb_vec);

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
                if self.fdn_idx[k] >= MREV_FDN_LEN[k] {
                    self.fdn_idx[k] = 0;
                }
            }

            let wet_l = (taps[0] + taps[2] - taps[4] + taps[6]) * 0.35;
            let wet_r = (taps[1] - taps[3] + taps[5] - taps[7]) * 0.35;
            left[i] = in_l * dry + wet_l * wet;
            right[i] = in_r * dry + wet_r * wet;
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
        self.hp_state = [0.0; 8];
        self.lfo_phase = [0.0, 0.25, 0.5, 0.75];
        self.cur_size_scale = self.target_size_scale;
        self.update_jot_coeffs(self.cur_size_scale);
        self.tail_state = TailState::Sleeping;
    }
}

// ============================================================================
// 7. StudioSaturatorFx (Tape / Tube / Foldback Soft Waveshaper)
// ============================================================================

/// Waveshaper transfer mode for [`StudioSaturatorFx`].
#[repr(u8)]
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum SaturatorMode {
    #[default]
    Tape = 0,
    Tube = 1,
    Foldback = 2,
}

/// Studio stereo harmonic saturator (`Tape`, `Tube`, `Foldback`) with DC-blocking and tone LP.
///
/// `FxParams`: `K1` Drive (`1x..16x`), `K2` Mode (`Tape`/`Tube`/`Foldback`), `K3` Tone LP,
/// `K4` Bias/Symmetry, `K5` Output Level, `K6` Wet Mix.
#[derive(Copy, Clone, Debug)]
pub struct StudioSaturatorFx {
    sample_rate: f32,
    params: FxParams,
    mode: SaturatorMode,
    drive: f32,
    tone_coeff: f32,
    dc_coeff: f32,
    bias: f32,
    output_gain: f32,
    mix: f32,
    dc_l: f32,
    dc_r: f32,
    tone_l: f32,
    tone_r: f32,
    tail_state: TailState,
}

impl StudioSaturatorFx {
    pub fn new(sample_rate: f32) -> Self {
        let sr = sanitize_sample_rate(sample_rate);
        let mut fx = Self {
            sample_rate: sr,
            params: FxParams([0.35, 0.0, 0.8, 0.0, 0.67, 1.0]),
            mode: SaturatorMode::Tape,
            drive: 4.0,
            tone_coeff: 0.75,
            dc_coeff: one_pole_coeff(15.0, sr),
            bias: 0.0,
            output_gain: 1.0,
            mix: 1.0,
            dc_l: 0.0,
            dc_r: 0.0,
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

    pub fn set_mode(&mut self, mode: SaturatorMode) {
        self.mode = mode;
        let k2 = match mode {
            SaturatorMode::Tape => 0.15,
            SaturatorMode::Tube => 0.50,
            SaturatorMode::Foldback => 0.85,
        };
        self.params.set(1, k2);
    }

    #[inline]
    pub const fn mode(&self) -> SaturatorMode {
        self.mode
    }

    fn apply_params(&mut self) {
        self.drive = 1.0 + self.params.get(0) * 15.0;
        let m = self.params.get(1);
        self.mode = if m < (1.0 / 3.0) {
            SaturatorMode::Tape
        } else if m < (2.0 / 3.0) {
            SaturatorMode::Tube
        } else {
            SaturatorMode::Foldback
        };
        let tone_hz = map_exp_freq(self.params.get(2), 800.0, 20_000.0);
        self.tone_coeff = one_pole_coeff(tone_hz, self.sample_rate);
        self.dc_coeff = one_pole_coeff(15.0, self.sample_rate);
        self.bias = self.params.get(3) * 0.35;
        self.output_gain = self.params.get(4) * 1.5;
        self.mix = self.params.get(5);
    }

    /// Bounded continuous triangle wavefolder guaranteed within `[-1.0, 1.0]` for any finite input.
    #[inline]
    fn foldback(x: f32) -> f32 {
        let clamped = clamp_f32(x, -64.0, 64.0);
        // Shift into [0, 4) periodic triangle wave with exact range [-1.0, 1.0].
        let shifted = clamped + 1.0;
        let period = shifted - 4.0 * floor_f32(shifted * 0.25);
        let tri = if period <= 2.0 {
            period - 1.0
        } else {
            3.0 - period
        };
        clamp_f32(tri, -1.0, 1.0)
    }

    #[inline]
    fn shape(x: f32, mode: SaturatorMode, bias: f32) -> f32 {
        let driven = scrub_f32(x + bias);
        match mode {
            SaturatorMode::Tape => tanh_approx_f32(driven),
            SaturatorMode::Tube => {
                if driven >= 0.0 {
                    tanh_approx_f32(driven * 1.25)
                } else {
                    tanh_approx_f32(driven * 0.80)
                }
            }
            SaturatorMode::Foldback => Self::foldback(driven),
        }
    }
}

impl Default for StudioSaturatorFx {
    fn default() -> Self {
        Self::new_44k1()
    }
}

impl FxProcessor for StudioSaturatorFx {
    fn process_block(&mut self, left: &mut [f32; BLOCK_FRAMES], right: &mut [f32; BLOCK_FRAMES]) {
        let in_peak = stereo_peak(left, right);
        if in_peak < SILENCE_THRESHOLD_LINEAR && self.tail_state.is_sleeping() {
            let _ = scrub_stereo_block(left, right);
            return;
        }

        let drive = self.drive;
        let mode = self.mode;
        let bias = self.bias;
        let dc_c = self.dc_coeff;
        let tone_c = self.tone_coeff;
        let out_g = self.output_gain;
        let wet = self.mix;
        let dry = 1.0 - wet;

        for i in 0..BLOCK_FRAMES {
            let dl = scrub_f32(left[i]);
            let dr = scrub_f32(right[i]);

            let sl = Self::shape(dl * drive, mode, bias);
            let sr = Self::shape(dr * drive, mode, bias);

            // Remove DC offset produced by asymmetric Tube saturation or user bias.
            self.dc_l = scrub_f32(self.dc_l + dc_c * (sl - self.dc_l));
            self.dc_r = scrub_f32(self.dc_r + dc_c * (sr - self.dc_r));
            let ac_l = sl - self.dc_l;
            let ac_r = sr - self.dc_r;

            self.tone_l = scrub_f32(self.tone_l + tone_c * (ac_l - self.tone_l));
            self.tone_r = scrub_f32(self.tone_r + tone_c * (ac_r - self.tone_r));

            left[i] = dl * dry + (self.tone_l * out_g) * wet;
            right[i] = dr * dry + (self.tone_r * out_g) * wet;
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
        self.dc_l = 0.0;
        self.dc_r = 0.0;
        self.tone_l = 0.0;
        self.tone_r = 0.0;
        self.tail_state = TailState::Sleeping;
    }
}

impl StudioSaturatorFx {
    pub fn visual_snapshot(&self) -> FxVisualSnapshot {
        let mut snap = FxVisualSnapshot::empty();
        let denom = (FX_VISUAL_BINS - 1) as f32;
        for (i, slot) in snap.comp_transfer.iter_mut().enumerate() {
            let x = -1.0 + 2.0 * ((i as f32) / denom);
            *slot = Self::shape(x * self.drive, self.mode, self.bias);
        }
        snap
    }
}

// ============================================================================
// Unified StudioFxKind & StudioFxInstance
// ============================================================================

/// Canonical M2 Studio FX catalog (`FxPickerSheet [STUDIO]`).
#[repr(u8)]
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum StudioFxKind {
    Eq = 0,
    Compressor = 1,
    Ducker = 2,
    MultiDelay = 3,
    MultiReverb = 4,
    Saturator = 5,
}

impl StudioFxKind {
    /// All 6 M2 Studio FX kinds in catalog order.
    pub const ALL: [Self; 6] = [
        Self::Eq,
        Self::Compressor,
        Self::Ducker,
        Self::MultiDelay,
        Self::MultiReverb,
        Self::Saturator,
    ];
}

/// Zero-allocation inline enum wrapper over all 6 M2 Studio FX processors.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug)]
pub enum StudioFxInstance {
    Eq(StudioEqFx),
    Compressor(StudioCompFx),
    Ducker(StudioDuckerFx),
    MultiDelay(StudioMultiDelayFx),
    MultiReverb(StudioMultiReverbFx),
    Saturator(StudioSaturatorFx),
}

impl StudioFxInstance {
    /// Instantiate a Studio FX processor at the canonical `44,100 Hz` SP-16 sample rate.
    pub fn new(kind: StudioFxKind) -> Self {
        Self::with_sample_rate(kind, SAMPLE_RATE_F32)
    }

    /// Instantiate a Studio FX processor at an explicit sample rate.
    pub fn with_sample_rate(kind: StudioFxKind, sample_rate: f32) -> Self {
        match kind {
            StudioFxKind::Eq => Self::Eq(StudioEqFx::new(sample_rate)),
            StudioFxKind::Compressor => Self::Compressor(StudioCompFx::new(sample_rate)),
            StudioFxKind::Ducker => Self::Ducker(StudioDuckerFx::new(sample_rate)),
            StudioFxKind::MultiDelay => Self::MultiDelay(StudioMultiDelayFx::new(sample_rate)),
            StudioFxKind::MultiReverb => Self::MultiReverb(StudioMultiReverbFx::new(sample_rate)),
            StudioFxKind::Saturator => Self::Saturator(StudioSaturatorFx::new(sample_rate)),
        }
    }

    #[inline]
    pub const fn kind(&self) -> StudioFxKind {
        match self {
            Self::Eq(_) => StudioFxKind::Eq,
            Self::Compressor(_) => StudioFxKind::Compressor,
            Self::Ducker(_) => StudioFxKind::Ducker,
            Self::MultiDelay(_) => StudioFxKind::MultiDelay,
            Self::MultiReverb(_) => StudioFxKind::MultiReverb,
            Self::Saturator(_) => StudioFxKind::Saturator,
        }
    }

    /// Capture real-time DSP telemetry snapshot for UI visualizers.
    pub fn visual_snapshot(&self) -> FxVisualSnapshot {
        match self {
            Self::Eq(fx) => fx.visual_snapshot(),
            Self::Compressor(fx) => fx.visual_snapshot(),
            Self::Ducker(fx) => fx.visual_snapshot(),
            Self::MultiDelay(fx) => fx.visual_snapshot(),
            Self::MultiReverb(fx) => fx.visual_snapshot(),
            Self::Saturator(fx) => fx.visual_snapshot(),
        }
    }

    /// Process a stereo block with external sidechain key `(sc_left, sc_right)` when the
    /// active processor supports sidechain keying (`Compressor` or `Ducker`), falling back
    /// to standard `process_block` for non-sidechain Studio FX.
    pub fn process_block_sidechain(
        &mut self,
        left: &mut [f32; BLOCK_FRAMES],
        right: &mut [f32; BLOCK_FRAMES],
        sc_left: &[f32; BLOCK_FRAMES],
        sc_right: &[f32; BLOCK_FRAMES],
    ) {
        match self {
            Self::Compressor(fx) => fx.process_block_sidechain(left, right, sc_left, sc_right),
            Self::Ducker(fx) => fx.process_block_sidechain(left, right, sc_left, sc_right),
            other => other.process_block(left, right),
        }
    }
}

impl FxProcessor for StudioFxInstance {
    fn process_block(&mut self, left: &mut [f32; BLOCK_FRAMES], right: &mut [f32; BLOCK_FRAMES]) {
        match self {
            Self::Eq(fx) => fx.process_block(left, right),
            Self::Compressor(fx) => fx.process_block(left, right),
            Self::Ducker(fx) => fx.process_block(left, right),
            Self::MultiDelay(fx) => fx.process_block(left, right),
            Self::MultiReverb(fx) => fx.process_block(left, right),
            Self::Saturator(fx) => fx.process_block(left, right),
        }
    }

    #[inline]
    fn tail_state(&self) -> TailState {
        match self {
            Self::Eq(fx) => fx.tail_state(),
            Self::Compressor(fx) => fx.tail_state(),
            Self::Ducker(fx) => fx.tail_state(),
            Self::MultiDelay(fx) => fx.tail_state(),
            Self::MultiReverb(fx) => fx.tail_state(),
            Self::Saturator(fx) => fx.tail_state(),
        }
    }

    fn set_params(&mut self, p: FxParams) {
        match self {
            Self::Eq(fx) => fx.set_params(p),
            Self::Compressor(fx) => fx.set_params(p),
            Self::Ducker(fx) => fx.set_params(p),
            Self::MultiDelay(fx) => fx.set_params(p),
            Self::MultiReverb(fx) => fx.set_params(p),
            Self::Saturator(fx) => fx.set_params(p),
        }
    }

    fn reset(&mut self) {
        match self {
            Self::Eq(fx) => fx.reset(),
            Self::Compressor(fx) => fx.reset(),
            Self::Ducker(fx) => fx.reset(),
            Self::MultiDelay(fx) => fx.reset(),
            Self::MultiReverb(fx) => fx.reset(),
            Self::Saturator(fx) => fx.reset(),
        }
    }
}

#[cfg(test)]
mod sidechain_capacity_tests {
    use super::{SidechainCycleError, SidechainGraph, SidechainNode};
    use sp16_core::{RackId, TrackId};

    #[test]
    fn connect_tap_rejects_edge_257_without_corrupting_metadata() {
        let mut graph = SidechainGraph::new();
        let src_rack = RackId::from_const(0);
        let dst_rack = RackId::from_const(1);

        for src_track in 0..16u8 {
            let src = SidechainNode::Track {
                rack: src_rack,
                track: TrackId::from_const(src_track),
            };
            for dst_track in 0..16u8 {
                let dst = SidechainNode::Track {
                    rack: dst_rack,
                    track: TrackId::from_const(dst_track),
                };
                assert_eq!(graph.connect(src, dst), Ok(()));
            }
        }
        assert_eq!(graph.edge_count(), 256);

        let saved_tail = graph.edge_meta[255];
        let saved_edges = graph.edge_count();
        let overflow_src = SidechainNode::Track {
            rack: src_rack,
            track: TrackId::from_const(0),
        };
        let overflow_dst = SidechainNode::Rack(RackId::from_const(0));

        assert_eq!(
            graph.connect(overflow_src, overflow_dst),
            Err(SidechainCycleError::CapacityExceeded)
        );
        assert_eq!(graph.edge_count(), saved_edges);
        assert_eq!(graph.edge_meta[255], saved_tail);
        assert!(!graph.has_edge(overflow_src, overflow_dst));
        assert!(graph.is_acyclic());
    }
}

#[cfg(test)]
mod convergence_c37_studio_delay_tests {
    use super::*;

    #[test]
    fn active_studio_delay_accumulates_small_steps_and_sub_tap() {
        let mut fx = StudioMultiDelayFx::new_44k1();
        fx.tail_state = TailState::Active;
        let initial_l = fx.cur_delay_l;
        let initial_sub = fx.cur_sub_tap;
        let mut params = FxParams::new([0.35, 0.45, 0.65, 0.70, 0.15, 0.35]);
        let mut advanced_l = false;
        let mut advanced_sub = false;
        for _ in 0..200 {
            let next = params.get(0) + 0.00002;
            params.set(0, next);
            fx.set_params(params);
            if abs_f32(fx.cur_delay_l - initial_l) > 1.0e-6 {
                advanced_l = true;
            }
            if abs_f32(fx.cur_sub_tap - initial_sub) > 1.0e-6 {
                advanced_sub = true;
            }
        }
        assert!(advanced_l, "studio cur_delay_l never advanced");
        assert!(advanced_sub, "studio cur_sub_tap never advanced");
        assert!(fx.target_delay_l > initial_l);
        assert!(abs_f32(fx.target_sub_tap - fx.cur_sub_tap) <= 0.5 + 1.0e-3);
    }
}

#[cfg(test)]
mod convergence_c38_studio_delay_tiny_cap_tests {
    use super::*;

    #[test]
    fn tiny_cap_path_scrubs_non_finite_and_subnormal_inputs() {
        let mut fx = StudioMultiDelayFx::new_44k1();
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
mod convergence_c39_studio_comp_defaults_tests {
    use super::*;

    #[test]
    fn studio_comp_default_params_match_initial_fields_and_set_params() {
        let mut fx = StudioCompFx::new_44k1();
        assert!(abs_f32(fx.threshold_db + 18.0) < 1.0e-6);
        assert!(abs_f32(fx.ratio - 4.0) < 1.0e-6);
        assert!(abs_f32(fx.attack_ms - 10.0) < 1.0e-6);
        assert!(abs_f32(fx.release_ms - 120.0) < 1.0e-6);
        assert!(abs_f32(fx.makeup_db) < 1.0e-6);
        assert_eq!(fx.mix, 1.0);

        let threshold = fx.threshold_db;
        let ratio = fx.ratio;
        let attack_ms = fx.attack_ms;
        let release_ms = fx.release_ms;
        let attack_coeff = fx.attack_coeff;
        let release_coeff = fx.release_coeff;
        fx.set_params(fx.params);
        assert_eq!(fx.threshold_db, threshold);
        assert_eq!(fx.ratio, ratio);
        assert_eq!(fx.attack_ms, attack_ms);
        assert_eq!(fx.release_ms, release_ms);
        assert_eq!(fx.attack_coeff, attack_coeff);
        assert_eq!(fx.release_coeff, release_coeff);
    }
}
