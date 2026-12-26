//! Prophet-6 Analog Filter (DSF/AFS) Conditioning, Signed Ping Calibration, and
//! Exclusive Owner 256-Sample Equal-Power Handoff (`RED-01`, `ERR-11`, `WF-16`).
//!
//! Hardware truth (`SP16-HARDWARE-TRUTH-612.md`):
//! - Send attenuation: `P6_SEND_GAIN = 0.5_f32` (`-6.02 dB` headroom into `AK4452,1` DAC).
//! - Return recovery: `P6_RETURN_GAIN = 2.1672_f32` with `180 deg` phase inversion (`-2.1672_f32`).
//! - Verified net round-trip lag metadata: `P6_LAG_SAMPLES = 36_usize` samples @ `44.1 kHz`.
//! - Exclusive AFS arbitration handoff ramp: `P6_HANDOFF_SAMPLES = 256_usize` samples equal-power.

use crate::crossfade::EqualPowerCrossfade;
use crate::math::{scrub_f32, scrub_non_finite_block, sqrt_f64};
use crate::{dsf_condition_return, dsf_condition_send, sanitize_clamp, BLOCK_FRAMES};

/// Verified Prophet-6 analog send attenuation (`0.5f`).
pub const P6_SEND_GAIN: f32 = 0.5_f32;

/// Verified Prophet-6 analog return magnitude recovery (`2.1672f`, `+6.72 dB` compensating insertion loss).
pub const P6_RETURN_GAIN: f32 = 2.1672_f32;

/// Verified Prophet-6 round-trip ADC/DAC + analog filter lag metadata (`36` samples @ `44.1 kHz`).
pub const P6_LAG_SAMPLES: usize = 36_usize;

/// Clickless equal-power handoff window (`256` samples ~= `5.8 ms` @ `44.1 kHz`) for AFS arbitration (`WF-16`).
pub const P6_HANDOFF_SAMPLES: usize = 256_usize;

/// Condition a block sent to the Prophet-6 `FilterSend` DAC (`AK4452,1` playback):
/// scales by [`P6_SEND_GAIN`] (`0.5f`), clamps to `[-1.0, 1.0]`, and scrubs NaN/Inf/subnormals.
#[inline]
pub fn prepare_send_block(input: &[f32], output: &mut [f32]) {
    let len = input.len().min(output.len());
    if len == 0 {
        return;
    }
    dsf_condition_send(&input[..len], &mut output[..len]);
    let _ = sanitize_clamp(&mut output[..len], 1.0);
}

/// In-place variant of [`prepare_send_block`].
#[inline]
pub fn prepare_send_block_in_place(buf: &mut [f32]) {
    for s in buf.iter_mut() {
        *s = scrub_f32(*s) * P6_SEND_GAIN;
    }
    let _ = sanitize_clamp(buf, 1.0);
}

/// Condition a block captured from the Prophet-6 `FilterReturn` ADC (`AK4452,1` capture):
/// applies `180 deg` phase inversion and insertion-loss recovery (`-P6_RETURN_GAIN = -2.1672f`)
/// and scrubs any NaN/Inf/subnormals.
#[inline]
pub fn recover_return_block(input: &[f32], output: &mut [f32]) {
    let len = input.len().min(output.len());
    if len == 0 {
        return;
    }
    dsf_condition_return(&input[..len], &mut output[..len]);
    let _ = scrub_non_finite_block(&mut output[..len]);
}

/// In-place variant of [`recover_return_block`].
#[inline]
pub fn recover_return_block_in_place(buf: &mut [f32]) {
    for s in buf.iter_mut() {
        *s = scrub_f32(*s) * (-P6_RETURN_GAIN);
    }
    let _ = scrub_non_finite_block(buf);
}

/// Compute strictly **signed** normalized cross-correlation between `send` and `ret` over
/// lags `0..=max_lag`, returning `(best_lag, signed_correlation)`.
///
/// **CRITICAL (`RED-01`):** NEVER applies `abs()` to the correlation output!
/// The Prophet-6 hardware analog path inverts polarity by `180 deg`, so a healthy hardware
/// ping yields a strongly **negative** correlation (e.g. `~ -0.978` at `lag = 36`).
/// Lag selection compares squared correlation energy (`corr * corr`) while preserving the
/// exact sign of `corr` in `[-1.0, 1.0]`.
pub fn signed_ping_correlation(send: &[f32], ret: &[f32], max_lag: usize) -> (usize, f32) {
    if send.is_empty() || ret.is_empty() {
        return (0, 0.0);
    }

    let limit = max_lag.min(ret.len().saturating_sub(1));
    let mut best_lag = 0usize;
    let mut best_corr = 0.0_f64;
    let mut best_corr_sq = -1.0_f64;

    for lag in 0..=limit {
        let overlap = send.len().min(ret.len() - lag);
        if overlap == 0 {
            continue;
        }

        let mut dot = 0.0_f64;
        let mut energy_s = 0.0_f64;
        let mut energy_r = 0.0_f64;

        for i in 0..overlap {
            let s = scrub_f32(send[i]) as f64;
            let r = scrub_f32(ret[i + lag]) as f64;
            dot += s * r;
            energy_s += s * s;
            energy_r += r * r;
        }

        let denom_sq = energy_s * energy_r;
        if denom_sq <= 1.0e-24 {
            continue;
        }

        let denom = sqrt_f64(denom_sq);
        if denom <= 1.0e-12 {
            continue;
        }

        let corr = (dot / denom).clamp(-1.0, 1.0);
        let corr_sq = corr * corr;
        if corr_sq > best_corr_sq {
            best_corr_sq = corr_sq;
            best_lag = lag;
            best_corr = corr;
        }
    }

    if best_corr_sq < 0.0 {
        (0, 0.0)
    } else {
        (best_lag, scrub_f32(best_corr as f32))
    }
}

/// Returns `true` when a ping calibration result confirms the expected `180 deg` inverted
/// Prophet-6 analog return path (`corr <= -0.5`) within a plausible lag tolerance.
#[inline]
pub fn is_valid_inverted_return(lag: usize, corr: f32) -> bool {
    let clean = scrub_f32(corr);
    clean <= -0.5 && lag <= 256
}

/// `256`-sample equal-power handoff crossfade for exclusive Prophet-6 AFS owner arbitration (`WF-16`).
///
/// Ensures moving Prophet-6 ownership (e.g. `Master -> R02·T04`) transitions smoothly over
/// `256` samples (`~5.8 ms` @ `44.1 kHz`) with zero step clicks and guaranteed NaN scrubbing.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Prophet6HandoffFade {
    xfade: EqualPowerCrossfade,
}

impl Prophet6HandoffFade {
    /// Construct a settled `256`-sample handoff fader.
    #[inline]
    pub const fn new() -> Self {
        Self {
            xfade: EqualPowerCrossfade::with_length(P6_HANDOFF_SAMPLES),
        }
    }

    /// Configured handoff ramp length (`256` samples).
    #[inline]
    pub const fn length_samples(&self) -> usize {
        self.xfade.length_samples()
    }

    /// Arm a fresh `256`-sample equal-power handoff from the outgoing owner to the incoming owner.
    #[inline]
    pub fn trigger_handoff(&mut self) {
        self.xfade.start();
    }

    /// Alias for [`Self::trigger_handoff`].
    #[inline]
    pub fn start(&mut self) {
        self.xfade.start();
    }

    /// Returns `true` while the `256`-sample equal-power handoff is ramping.
    #[inline]
    pub const fn is_active(&self) -> bool {
        self.xfade.is_active()
    }

    /// Remaining handoff samples (`0` once settled on the new AFS owner).
    #[inline]
    pub const fn remaining_samples(&self) -> usize {
        self.xfade.remaining_samples()
    }

    /// Normalized handoff progress in `[0.0, 1.0]`.
    #[inline]
    pub fn progress(&self) -> f32 {
        self.xfade.progress()
    }

    /// Immediately settle on the new AFS owner.
    #[inline]
    pub fn reset(&mut self) {
        self.xfade.reset();
    }

    /// Advance one sample and return equal-power gains `(outgoing_gain, incoming_gain)`.
    #[inline]
    pub fn next_gains(&mut self) -> (f32, f32) {
        self.xfade.next_gains()
    }

    /// Process arbitrary-length mono slices crossfading from `from` (outgoing) to `to` (incoming).
    #[inline]
    pub fn process_slices(&mut self, from: &[f32], to: &[f32], out: &mut [f32]) {
        self.xfade.process_slices(from, to, out);
    }

    /// Process a 64-frame stereo block crossfading from `(from_l, from_r)` to `(to_l, to_r)`.
    #[inline]
    pub fn process_block_stereo(
        &mut self,
        from_l: &[f32; BLOCK_FRAMES],
        from_r: &[f32; BLOCK_FRAMES],
        to_l: &[f32; BLOCK_FRAMES],
        to_r: &[f32; BLOCK_FRAMES],
        out_l: &mut [f32; BLOCK_FRAMES],
        out_r: &mut [f32; BLOCK_FRAMES],
    ) {
        self.xfade
            .process_block_stereo(from_l, from_r, to_l, to_r, out_l, out_r);
    }
}

impl Default for Prophet6HandoffFade {
    fn default() -> Self {
        Self::new()
    }
}
