//! Zero-delay-feedback (Cytomic trapezoidal) State Variable Filter (`SvfFilter`).
//!
//! Unconditionally stable across `[20..=20000 Hz]` and resonance `[0.0..=0.98]`,
//! with IEEE-754 NaN/Inf/subnormal scrubbing on inputs, internal integrator state,
//! and outputs.

use crate::math::{clamp_f32, scrub_f32, scrub_non_finite_block, tan_f32, PI};
use crate::SAMPLE_RATE_F32;

/// Minimum clamped SVF cutoff frequency (`20 Hz`).
pub const SVF_MIN_FREQ_HZ: f32 = 20.0;
/// Maximum clamped SVF cutoff frequency (`20 kHz`).
pub const SVF_MAX_FREQ_HZ: f32 = 20_000.0;
/// Minimum clamped SVF resonance (`0.0`).
pub const SVF_MIN_RES: f32 = 0.0;
/// Maximum clamped SVF resonance (`0.98`, prevents unstable self-oscillation blowup).
pub const SVF_MAX_RES: f32 = 0.98;

/// Filter response topology for [`SvfFilter`].
#[repr(u8)]
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum SvfMode {
    #[default]
    LowPass = 0,
    HighPass = 1,
    BandPass = 2,
    Notch = 3,
}

/// Zero-delay-feedback Cytomic trapezoidal State Variable Filter.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct SvfFilter {
    sample_rate: f32,
    mode: SvfMode,
    cutoff_hz: f32,
    resonance: f32,
    g: f32,
    k: f32,
    a1: f32,
    a2: f32,
    a3: f32,
    ic1eq: f32,
    ic2eq: f32,
}

impl SvfFilter {
    /// Construct a new low-pass SVF at `sample_rate` Hz (default `1000 Hz`, resonance `0.0`).
    pub fn new(sample_rate: f32) -> Self {
        let sr = if sample_rate >= 1000.0 && sample_rate.is_finite() {
            sample_rate
        } else {
            SAMPLE_RATE_F32
        };
        let mut f = Self {
            sample_rate: sr,
            mode: SvfMode::LowPass,
            cutoff_hz: 1_000.0,
            resonance: 0.0,
            g: 0.0,
            k: 2.0,
            a1: 1.0,
            a2: 0.0,
            a3: 0.0,
            ic1eq: 0.0,
            ic2eq: 0.0,
        };
        f.update_coeffs();
        f
    }

    /// Construct with the canonical SP-16 sample rate (`44100 Hz`).
    pub fn new_44k1() -> Self {
        Self::new(SAMPLE_RATE_F32)
    }

    /// Update filter mode, cutoff (`20..=20000 Hz`), and resonance (`0.0..=0.98`) atomically.
    #[inline]
    pub fn set_params(&mut self, mode: SvfMode, freq_hz: f32, resonance: f32) {
        self.mode = mode;
        let max_nyq = (self.sample_rate * 0.49).min(SVF_MAX_FREQ_HZ);
        self.cutoff_hz = clamp_f32(freq_hz, SVF_MIN_FREQ_HZ, max_nyq);
        self.resonance = clamp_f32(resonance, SVF_MIN_RES, SVF_MAX_RES);
        self.update_coeffs();
    }

    /// Set the filter response mode without altering cutoff or resonance.
    #[inline]
    pub fn set_mode(&mut self, mode: SvfMode) {
        self.mode = mode;
    }

    /// Set cutoff frequency in Hz, strictly clamped to `[20.0, min(20000.0, 0.49 * sr)]`.
    #[inline]
    pub fn set_cutoff_hz(&mut self, freq_hz: f32) {
        let max_nyq = (self.sample_rate * 0.49).min(SVF_MAX_FREQ_HZ);
        self.cutoff_hz = clamp_f32(freq_hz, SVF_MIN_FREQ_HZ, max_nyq);
        self.update_coeffs();
    }

    /// Set resonance in `[0.0, 0.98]`.
    #[inline]
    pub fn set_resonance(&mut self, resonance: f32) {
        self.resonance = clamp_f32(resonance, SVF_MIN_RES, SVF_MAX_RES);
        self.update_coeffs();
    }

    #[inline]
    pub const fn mode(&self) -> SvfMode {
        self.mode
    }

    #[inline]
    pub const fn cutoff_hz(&self) -> f32 {
        self.cutoff_hz
    }

    #[inline]
    pub const fn resonance(&self) -> f32 {
        self.resonance
    }

    #[inline]
    pub const fn sample_rate(&self) -> f32 {
        self.sample_rate
    }

    /// Update the filter sample rate and recompute coefficients when it changes.
    pub fn set_sample_rate(&mut self, sample_rate: f32) {
        let sr = if sample_rate >= 1000.0 && sample_rate.is_finite() {
            sample_rate
        } else {
            SAMPLE_RATE_F32
        };
        if sr != self.sample_rate {
            self.sample_rate = sr;
            let max_nyq = (self.sample_rate * 0.49).min(SVF_MAX_FREQ_HZ);
            self.cutoff_hz = clamp_f32(self.cutoff_hz, SVF_MIN_FREQ_HZ, max_nyq);
            self.update_coeffs();
        }
    }

    /// Clear internal integrator states (`ic1eq`, `ic2eq`) to `+0.0`.
    #[inline]
    pub fn reset(&mut self) {
        self.ic1eq = 0.0;
        self.ic2eq = 0.0;
    }

    #[inline]
    fn update_coeffs(&mut self) {
        let g = tan_f32(PI * self.cutoff_hz / self.sample_rate);
        let k = clamp_f32(2.0 - (2.0 * self.resonance), 0.04, 2.0);
        let denom = 1.0 + g * (g + k);
        let a1 = if denom > 1e-12 { 1.0 / denom } else { 0.0 };
        let a2 = g * a1;
        let a3 = g * a2;
        self.g = scrub_f32(g);
        self.k = k;
        self.a1 = scrub_f32(a1);
        self.a2 = scrub_f32(a2);
        self.a3 = scrub_f32(a3);
    }

    /// Process a single sample through the ZDF SVF with NaN/Inf/subnormal scrubbing.
    #[inline]
    pub fn process_sample(&mut self, input: f32) -> f32 {
        let v0 = scrub_f32(input);
        let ic1 = scrub_f32(self.ic1eq);
        let ic2 = scrub_f32(self.ic2eq);

        let v3 = v0 - ic2;
        let v1 = self.a1 * ic1 + self.a2 * v3;
        let v2 = ic2 + self.a2 * ic1 + self.a3 * v3;

        self.ic1eq = scrub_f32(2.0 * v1 - ic1);
        self.ic2eq = scrub_f32(2.0 * v2 - ic2);

        let out = match self.mode {
            SvfMode::LowPass => v2,
            SvfMode::BandPass => v1,
            SvfMode::HighPass => v0 - (self.k * v1) - v2,
            SvfMode::Notch => v0 - (self.k * v1),
        };
        scrub_f32(out)
    }

    /// Process a slice in-place and scrub the output block via `scrub_non_finite_block`.
    pub fn process_block(&mut self, buf: &mut [f32]) {
        for sample in buf.iter_mut() {
            *sample = self.process_sample(*sample);
        }
        let _ = scrub_non_finite_block(buf);
    }
}

impl Default for SvfFilter {
    fn default() -> Self {
        Self::new_44k1()
    }
}
