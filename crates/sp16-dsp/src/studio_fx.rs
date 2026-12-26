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

use crate::fx::{FxParams, FxProcessor, TailState, SILENCE_THRESHOLD_LINEAR};
use crate::math::{
    abs_f32, clamp_f32, clamp_unit, cos_f32, db_to_linear, exp2_f32, floor_f32, linear_to_db,
    map_exp_freq, one_pole_coeff, scrub_f32, scrub_non_finite_block, scrub_stereo_block, sin_f32,
    sqrt_f32, tanh_approx_f32, time_const_coeff, TAU,
};
use crate::{biquad_process, peak_abs, NeonBiquad, BLOCK_FRAMES, SAMPLE_RATE_F32};

/// Fixed ring buffer size for [`StudioMultiDelayFx`] (`16,384` samples ~= `371.5 ms` @ `44.1 kHz`).
pub const STUDIO_DELAY_RING_LEN: usize = 16_384;
const STUDIO_DELAY_RING_MASK: usize = STUDIO_DELAY_RING_LEN - 1;

/// Maximum pre-delay ring length for [`StudioMultiReverbFx`] (`4,410` samples = `100 ms` @ `44.1 kHz`).
pub const STUDIO_REVERB_PREDELAY_LEN: usize = 4_410;

// Mutually prime lengths for StudioMultiReverbFx (2 input diffusers + 4-line Householder FDN).
const MREV_AP1_LEN: usize = 179;
const MREV_AP2_LEN: usize = 313;
const MREV_FDN0_LEN: usize = 1_553;
const MREV_FDN1_LEN: usize = 2_087;
const MREV_FDN2_LEN: usize = 2_791;
const MREV_FDN3_LEN: usize = 3_677;

/// Total addressable nodes in [`SidechainGraph`]:
/// `256` Tracks (`16 x 16`) + `16` Racks + `4` Send Buses + `1` Master Bus = `277`.
pub const SIDECHAIN_NODE_COUNT: usize =
    (RACK_COUNT * TRACK_COUNT) + RACK_COUNT + SEND_BUS_COUNT + 1;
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

/// Compute a zero-allocation 32-bin Hann-windowed FFT magnitude spectrum from a 64-sample block.
///
/// Each bin represents magnitude in dB normalized strictly into `[0.0, 1.0]` over a
/// `[-96 dBFS, 0 dBFS]` dynamic range, with every input and output sample scrubbed of
/// `NaN`, `+/-Inf`, and subnormals via the `0x7F80_0000` exponent mask.
pub fn compute_spectrum_32(input: &[f32; 64]) -> [f32; 32] {
    let mut re = [0.0_f32; 64];
    let mut im = [0.0_f32; 64];

    // Apply 64-point periodic Hann window and bit-reversed permutation in one pass.
    for (n, &raw) in input.iter().enumerate() {
        let s = scrub_f32(raw);
        let w = 0.5 * (1.0 - cos_f32(TAU * (n as f32) * (1.0 / 64.0)));
        let rev = ((n as u8).reverse_bits() >> 2) as usize;
        re[rev] = scrub_f32(s * w);
    }

    // 6-stage in-place radix-2 Cooley-Tukey decimation-in-time FFT.
    let mut m = 2usize;
    while m <= 64 {
        let half = m >> 1;
        let inv_m = 1.0 / (m as f32);
        for j in 0..half {
            let angle = -TAU * (j as f32) * inv_m;
            let wr = cos_f32(angle);
            let wi = sin_f32(angle);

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
            last_spectrum: [0.0; 32],
            tail_state: TailState::Sleeping,
        };
        fx.rebuild_all_coeffs();
        fx
    }

    pub fn new_44k1() -> Self {
        Self::new(SAMPLE_RATE_F32)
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
            self.last_spectrum.fill(0.0);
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
                biquad_process(&mut self.left_bq[band], &mut wet_l);
                biquad_process(&mut self.right_bq[band], &mut wet_r);
            }
        }

        let wet = self.mix;
        let dry = 1.0 - wet;
        let mut mono = [0.0_f32; BLOCK_FRAMES];
        for i in 0..BLOCK_FRAMES {
            let dl = scrub_f32(left[i]);
            let dr = scrub_f32(right[i]);
            let ol = dl * dry + wet_l[i] * wet;
            let or = dr * dry + wet_r[i] * wet;
            left[i] = ol;
            right[i] = or;
            mono[i] = (ol + or) * 0.5;
        }

        let _ = scrub_stereo_block(left, right);
        self.last_spectrum = compute_spectrum_32(&mono);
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
// 2. StudioCompFx (RMS/Peak Envelope Follower + Soft Knee + Sidechain Input)
// ============================================================================

/// Envelope detector topology for [`StudioCompFx`].
#[repr(u8)]
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum CompDetectorMode {
    Peak = 0,
    #[default]
    Rms = 1,
}

/// Studio stereo dynamics compressor with RMS/Peak detection, soft knee, makeup gain,
/// gain-reduction metering, and zero-latency external sidechain input.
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
    knee_db: f32,
    makeup_db: f32,
    makeup_lin: f32,
    mix: f32,
    attack_coeff: f32,
    release_coeff: f32,
    rms_coeff: f32,
    env_state: f32,
    rms_sq_state: f32,
    gain_reduction_db: f32,
    tail_state: TailState,
}

impl StudioCompFx {
    pub fn new(sample_rate: f32) -> Self {
        let sr = sanitize_sample_rate(sample_rate);
        let mut fx = Self {
            sample_rate: sr,
            params: FxParams([0.625, 0.16, 0.1, 0.15, 0.0, 1.0]),
            detector_mode: CompDetectorMode::Rms,
            threshold_db: -18.0,
            ratio: 4.0,
            attack_ms: 10.0,
            release_ms: 120.0,
            knee_db: 6.0,
            makeup_db: 0.0,
            makeup_lin: 1.0,
            mix: 1.0,
            attack_coeff: 0.01,
            release_coeff: 0.001,
            rms_coeff: 0.01,
            env_state: 0.0,
            rms_sq_state: 0.0,
            gain_reduction_db: 0.0,
            tail_state: TailState::Sleeping,
        };
        fx.update_coeffs();
        fx
    }

    pub fn new_44k1() -> Self {
        Self::new(SAMPLE_RATE_F32)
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

    fn update_coeffs(&mut self) {
        self.attack_coeff = time_const_coeff(self.attack_ms, self.sample_rate);
        self.release_coeff = time_const_coeff(self.release_ms, self.sample_rate);
        self.rms_coeff = time_const_coeff(5.0, self.sample_rate);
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
            self.gain_reduction_db = 0.0;
            return;
        }

        let atk = self.attack_coeff;
        let rel = self.release_coeff;
        let rms_c = self.rms_coeff;
        let makeup = self.makeup_lin;
        let wet = self.mix;
        let dry = 1.0 - wet;
        let mut max_gr_db = 0.0_f32;

        for i in 0..BLOCK_FRAMES {
            let dl = scrub_f32(left[i]);
            let dr = scrub_f32(right[i]);
            let kl = scrub_f32(sc_left[i]);
            let kr = scrub_f32(sc_right[i]);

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
                    let sq = 0.5 * (kl * kl + kr * kr);
                    self.rms_sq_state =
                        scrub_f32(self.rms_sq_state + rms_c * (sq - self.rms_sq_state));
                    sqrt_f32(self.rms_sq_state)
                }
            };

            let coeff = if det_in > self.env_state { atk } else { rel };
            self.env_state = scrub_f32(self.env_state + coeff * (det_in - self.env_state));

            let env_db = linear_to_db(self.env_state);
            let gr_db = self.compute_gr_db(env_db);
            if gr_db > max_gr_db {
                max_gr_db = gr_db;
            }

            let gain = db_to_linear(-gr_db) * makeup;
            left[i] = dl * dry + (dl * gain) * wet;
            right[i] = dr * dry + (dr * gain) * wet;
        }

        let _ = scrub_stereo_block(left, right);
        self.gain_reduction_db = clamp_f32(max_gr_db, 0.0, 96.0);

        if active_peak >= SILENCE_THRESHOLD_LINEAR {
            self.tail_state = TailState::Active;
        } else if self.env_state < SILENCE_THRESHOLD_LINEAR {
            self.env_state = 0.0;
            self.rms_sq_state = 0.0;
            self.gain_reduction_db = 0.0;
            self.tail_state = TailState::Sleeping;
        } else {
            let budget = ((self.release_ms * 0.004 * self.sample_rate) as u32).clamp(256, 88_200);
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
        self.env_state = 0.0;
        self.rms_sq_state = 0.0;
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

/// Deterministic error returned when a sidechain route would introduce a feedback cycle (`INV-V3-15`).
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum SidechainCycleError {
    SelfLoop(SidechainNode),
    CycleDetected {
        src: SidechainNode,
        dst: SidechainNode,
    },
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
}

impl SidechainGraph {
    /// Construct an empty acyclic sidechain routing graph.
    #[inline]
    pub const fn new() -> Self {
        Self {
            adj: [[0u64; SIDECHAIN_WORDS]; SIDECHAIN_NODE_COUNT],
            edges: 0,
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

    /// Add directed sidechain route `src -> dst`.
    ///
    /// Rejects self-loops (`src == dst`) and multi-hop cycles (`dst ->* src`) deterministically
    /// with `Err(SidechainCycleError)` while leaving the existing acyclic graph 100% unchanged.
    pub fn connect(
        &mut self,
        src: SidechainNode,
        dst: SidechainNode,
    ) -> Result<(), SidechainCycleError> {
        if src == dst {
            return Err(SidechainCycleError::SelfLoop(src));
        }

        let src_idx = src.index();
        let dst_idx = dst.index();

        // Idempotent connect when edge already exists.
        if Self::bit_is_set(&self.adj[src_idx], dst_idx) {
            return Ok(());
        }

        // If `src` is reachable from `dst`, inserting `src -> dst` closes a directed cycle.
        if self.is_reachable(dst_idx, src_idx) {
            return Err(SidechainCycleError::CycleDetected { src, dst });
        }

        Self::set_bit(&mut self.adj[src_idx], dst_idx);
        self.edges += 1;
        Ok(())
    }

    /// Remove directed sidechain edge `src -> dst`. Returns `true` if the edge existed.
    pub fn disconnect(&mut self, src: SidechainNode, dst: SidechainNode) -> bool {
        let src_idx = src.index();
        let dst_idx = dst.index();
        if Self::bit_is_set(&self.adj[src_idx], dst_idx) {
            Self::clear_bit(&mut self.adj[src_idx], dst_idx);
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
        let dst_idx = dst.index();
        for row in &mut self.adj {
            if Self::bit_is_set(row, dst_idx) {
                Self::clear_bit(row, dst_idx);
                self.edges = self.edges.saturating_sub(1);
            }
        }
    }

    /// Remove all sidechain edges from the graph.
    pub fn clear(&mut self) {
        self.adj.fill([0u64; SIDECHAIN_WORDS]);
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

// ============================================================================
// 5. StudioMultiDelayFx (Stereo Ping-Pong + Feedback LP/HP Filters)
// ============================================================================

/// Studio stereo ping-pong multi-tap delay with feedback LP + HP filtering and soft-saturated feedback.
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
    delay_l_samples: f32,
    delay_r_samples: f32,
    sub_tap_samples: f32,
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
            delay_l_samples: 4_410.0,
            delay_r_samples: 3_307.5,
            sub_tap_samples: 2_205.0,
            feedback: 0.45,
            ping_pong: 0.65,
            lp_coeff: 0.5,
            hp_coeff: 0.02,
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
        let max_delay = (STUDIO_DELAY_RING_LEN - 4) as f32;
        let min_delay = (self.sample_rate * 0.002).clamp(2.0, max_delay);
        let base = min_delay + self.params.get(0) * (max_delay - min_delay);

        self.delay_l_samples = clamp_f32(base, 2.0, max_delay);
        // Dotted-eighth right offset when ping-pong is active, narrowing toward symmetric at 0.0
        let pp = self.params.get(2);
        self.ping_pong = pp;
        let r_scale = 1.0 - (0.25 * pp);
        self.delay_r_samples = clamp_f32(base * r_scale, 2.0, max_delay);
        self.sub_tap_samples = clamp_f32(base * 0.5, 1.0, max_delay);

        self.feedback = clamp_f32(self.params.get(1) * 0.90, 0.0, 0.90);

        let lp_hz = map_exp_freq(self.params.get(3), 500.0, 18_000.0);
        self.lp_coeff = one_pole_coeff(lp_hz, self.sample_rate);

        let hp_hz = map_exp_freq(self.params.get(4), 20.0, 2_000.0);
        self.hp_coeff = one_pole_coeff(hp_hz, self.sample_rate);

        self.mix = self.params.get(5);

        let max_tap = if self.delay_l_samples >= self.delay_r_samples {
            self.delay_l_samples
        } else {
            self.delay_r_samples
        };
        let repeats = if self.feedback <= 0.01 {
            1.0
        } else {
            (11.5 / (1.0 - self.feedback)).clamp(1.0, 120.0)
        };
        self.tail_budget_samples = ((max_tap * repeats) as u32)
            .saturating_add(BLOCK_FRAMES as u32 * 2)
            .clamp(BLOCK_FRAMES as u32 * 2, 264_600);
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

        for i in 0..BLOCK_FRAMES {
            let in_l = scrub_f32(left[i]);
            let in_r = scrub_f32(right[i]);

            let tap_l = Self::read_frac(&self.buf_l, self.write_idx, self.delay_l_samples);
            let tap_r = Self::read_frac(&self.buf_r, self.write_idx, self.delay_r_samples);
            let sub_l = Self::read_frac(&self.buf_r, self.write_idx, self.sub_tap_samples);
            let sub_r = Self::read_frac(&self.buf_l, self.write_idx, self.sub_tap_samples);

            // Feedback LP then HP filter per channel.
            self.lp_l = scrub_f32(self.lp_l + lp_c * (tap_l - self.lp_l));
            self.lp_r = scrub_f32(self.lp_r + lp_c * (tap_r - self.lp_r));
            self.hp_l = scrub_f32(self.hp_l + hp_c * (self.lp_l - self.hp_l));
            self.hp_r = scrub_f32(self.hp_r + hp_c * (self.lp_r - self.hp_r));

            let filt_l = self.lp_l - self.hp_l;
            let filt_r = self.lp_r - self.hp_r;

            let fb_l = tanh_approx_f32((filt_l * straight + filt_r * pp) * fb);
            let fb_r = tanh_approx_f32((filt_r * straight + filt_l * pp) * fb);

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
        self.hp_l = 0.0;
        self.hp_r = 0.0;
        self.tail_state = TailState::Sleeping;
    }
}

// ============================================================================
// 6. StudioMultiReverbFx (Room / Plate / Hall 4-Line FDN + Pre-Delay + Damping)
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

/// Studio stereo multi-algorithm reverb (`Room`, `Plate`, `Hall`) built on a 4-line
/// orthogonal Householder FDN with pre-delay, stereo input diffusion, and LP damping.
///
/// `FxParams`: `K1` Decay, `K2` Pre-Delay (`0..100 ms`), `K3` Damping LP, `K4` Size,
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
    ap1_idx: usize,
    ap2_idx: usize,
    fdn0: [f32; MREV_FDN0_LEN],
    fdn1: [f32; MREV_FDN1_LEN],
    fdn2: [f32; MREV_FDN2_LEN],
    fdn3: [f32; MREV_FDN3_LEN],
    fdn_idx: [usize; 4],
    lp_state: [f32; 4],
    hp_state: [f32; 4],
    params: FxParams,
    pre_delay_samples: usize,
    feedback: f32,
    damp_coeff: f32,
    hp_coeff: f32,
    size_scale: f32,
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
            ap1_idx: 0,
            ap2_idx: 0,
            fdn0: [0.0; MREV_FDN0_LEN],
            fdn1: [0.0; MREV_FDN1_LEN],
            fdn2: [0.0; MREV_FDN2_LEN],
            fdn3: [0.0; MREV_FDN3_LEN],
            fdn_idx: [0; 4],
            lp_state: [0.0; 4],
            hp_state: [0.0; 4],
            params: FxParams([0.55, 0.15, 0.65, 0.70, 0.50, 0.30]),
            pre_delay_samples: 660,
            feedback: 0.62,
            damp_coeff: 0.45,
            hp_coeff: one_pole_coeff(45.0, sr),
            size_scale: 0.85,
            diffusion: 0.55,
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

    fn apply_params(&mut self) {
        let algo_val = self.params.get(4);
        self.algo = if algo_val < (1.0 / 3.0) {
            ReverbAlgo::Room
        } else if algo_val < (2.0 / 3.0) {
            ReverbAlgo::Plate
        } else {
            ReverbAlgo::Hall
        };

        let (size_min, size_max, diff_base, fb_max) = match self.algo {
            ReverbAlgo::Room => (0.30, 0.65, 0.45, 0.82),
            ReverbAlgo::Plate => (0.45, 0.85, 0.65, 0.88),
            ReverbAlgo::Hall => (0.65, 1.00, 0.55, 0.92),
        };

        self.feedback = clamp_f32(0.22 + self.params.get(0) * (fb_max - 0.22), 0.22, fb_max);
        let pre_ms = self.params.get(1) * 100.0;
        self.pre_delay_samples =
            ((pre_ms * 0.001 * self.sample_rate) as usize).clamp(0, STUDIO_REVERB_PREDELAY_LEN - 1);
        let damp_hz = map_exp_freq(self.params.get(2), 700.0, 18_000.0);
        self.damp_coeff = one_pole_coeff(damp_hz, self.sample_rate);
        self.hp_coeff = one_pole_coeff(45.0, self.sample_rate);
        self.size_scale = clamp_f32(
            size_min + self.params.get(3) * (size_max - size_min),
            0.25,
            1.0,
        );
        self.diffusion = diff_base;
        self.mix = self.params.get(5);

        let max_line = (MREV_FDN3_LEN as f32) * self.size_scale;
        let repeats = (11.5 / (1.0 - self.feedback)).clamp(2.0, 140.0);
        self.tail_budget_samples = ((max_line * repeats) as u32)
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
    fn read_scaled<const N: usize>(buf: &[f32; N], write_idx: usize, scale: f32) -> f32 {
        let d = (((N - 1) as f32) * scale) as usize;
        let d_clamped = d.clamp(1, N - 1);
        let read_idx = if write_idx >= d_clamped {
            write_idx - d_clamped
        } else {
            write_idx + N - d_clamped
        };
        scrub_f32(buf[read_idx])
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
        let fb = self.feedback;
        let damp = self.damp_coeff;
        let hp_c = self.hp_coeff;
        let size = self.size_scale;
        let diff = self.diffusion;
        let wet = self.mix;
        let dry = 1.0 - wet;

        for i in 0..BLOCK_FRAMES {
            let in_l = scrub_f32(left[i]);
            let in_r = scrub_f32(right[i]);

            // Pre-delay stage.
            let (p_l, p_r) = if pre_d == 0 {
                (in_l, in_r)
            } else {
                let r_idx = if self.pre_idx >= pre_d {
                    self.pre_idx - pre_d
                } else {
                    self.pre_idx + STUDIO_REVERB_PREDELAY_LEN - pre_d
                };
                let out_l = scrub_f32(self.pre_l[r_idx]);
                let out_r = scrub_f32(self.pre_r[r_idx]);
                self.pre_l[self.pre_idx] = in_l;
                self.pre_r[self.pre_idx] = in_r;
                self.pre_idx += 1;
                if self.pre_idx >= STUDIO_REVERB_PREDELAY_LEN {
                    self.pre_idx = 0;
                }
                (out_l, out_r)
            };

            // 2-stage stereo input allpass diffusion.
            let d1_l = Self::process_allpass(&mut self.ap1_l, self.ap1_idx, p_l, diff);
            let d1_r = Self::process_allpass(&mut self.ap1_r, self.ap1_idx, p_r, diff);
            self.ap1_idx += 1;
            if self.ap1_idx >= MREV_AP1_LEN {
                self.ap1_idx = 0;
            }

            let d2_l = Self::process_allpass(&mut self.ap2_l, self.ap2_idx, d1_l, diff * 0.85);
            let d2_r = Self::process_allpass(&mut self.ap2_r, self.ap2_idx, d1_r, diff * 0.85);
            self.ap2_idx += 1;
            if self.ap2_idx >= MREV_AP2_LEN {
                self.ap2_idx = 0;
            }

            // Read 4 mutually prime FDN lines.
            let taps = [
                Self::read_scaled(&self.fdn0, self.fdn_idx[0], size),
                Self::read_scaled(&self.fdn1, self.fdn_idx[1], size),
                Self::read_scaled(&self.fdn2, self.fdn_idx[2], size),
                Self::read_scaled(&self.fdn3, self.fdn_idx[3], size),
            ];

            // Per-line LP damping + HP DC blocker.
            let mut damped = [0.0_f32; 4];
            for ch in 0..4 {
                self.lp_state[ch] =
                    scrub_f32(self.lp_state[ch] + damp * (taps[ch] - self.lp_state[ch]));
                self.hp_state[ch] =
                    scrub_f32(self.hp_state[ch] + hp_c * (self.lp_state[ch] - self.hp_state[ch]));
                damped[ch] = self.lp_state[ch] - self.hp_state[ch];
            }

            // Orthogonal Householder matrix H = I - 0.5 * 1 * 1^T.
            let half_sum = (damped[0] + damped[1] + damped[2] + damped[3]) * 0.5;
            self.fdn0[self.fdn_idx[0]] = scrub_f32((damped[0] - half_sum) * fb + d2_l * 0.5);
            self.fdn1[self.fdn_idx[1]] = scrub_f32((damped[1] - half_sum) * fb + d2_r * 0.5);
            self.fdn2[self.fdn_idx[2]] = scrub_f32((damped[2] - half_sum) * fb + d2_l * 0.5);
            self.fdn3[self.fdn_idx[3]] = scrub_f32((damped[3] - half_sum) * fb - d2_r * 0.5);

            self.fdn_idx[0] = (self.fdn_idx[0] + 1) % MREV_FDN0_LEN;
            self.fdn_idx[1] = (self.fdn_idx[1] + 1) % MREV_FDN1_LEN;
            self.fdn_idx[2] = (self.fdn_idx[2] + 1) % MREV_FDN2_LEN;
            self.fdn_idx[3] = (self.fdn_idx[3] + 1) % MREV_FDN3_LEN;

            let wet_l = (taps[0] + taps[2]) * 0.5;
            let wet_r = (taps[1] - taps[3]) * 0.5;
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
        self.ap1_idx = 0;
        self.ap2_idx = 0;
        self.fdn0.fill(0.0);
        self.fdn1.fill(0.0);
        self.fdn2.fill(0.0);
        self.fdn3.fill(0.0);
        self.fdn_idx = [0; 4];
        self.lp_state = [0.0; 4];
        self.hp_state = [0.0; 4];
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
