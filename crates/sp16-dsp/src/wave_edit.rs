//! Pure `#![no_std]` zero-allocation Wave Editor DSP slice kernels (`WF-16`).
//!
//! All operations operate strictly on caller-owned `&[f32]` / `&mut [f32]` slices,
//! perform IEEE-754 NaN/Inf/subnormal scrubbing, avoid division by zero on silence,
//! and contain zero `unsafe`, zero heap allocation, and zero panicking paths.

use crate::math::{
    abs_f32, clamp_f32, clamp_unit, floor_f64, scrub_f32, scrub_non_finite_block, sin_f32,
    sqrt_f32, HALF_PI,
};
use crate::{peak_abs, resample_hermite, resample_sinc16_block};

pub use crate::analysis::{
    compute_overview_peaks, compute_overview_peaks_range, snap_to_zero_crossing, WaveformPeak,
};

/// Canonical peak normalization ceiling (`0.99`, `-0.087 dBFS` headroom).
pub const WAVE_NORMALIZE_TARGET_PEAK: f32 = 0.99_f32;

/// Maximum number of auto-detected transient slice offsets (`16`, matching the 16 SP-16 pads).
pub const WAVE_MAX_AUTO_SLICES: usize = 16;

/// Silence floor below which [`wave_normalize_peak`] leaves a buffer untouched (`0.0` gain).
const SILENCE_PEAK_FLOOR: f32 = 1.0e-7_f32;

/// Fade envelope shape for [`wave_fade_in_out`].
#[repr(u8)]
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum FadeCurve {
    Linear = 0,
    #[default]
    EqualPower = 1,
}

/// Interpolation kernel quality for [`wave_resample_scale`].
#[repr(u8)]
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum ResampleQuality {
    Linear = 0,
    #[default]
    Hermite = 1,
    Sinc16 = 2,
}

/// Copy a trimmed sample range `[start..end)` from `src` into `dst`, scrubbing non-finite values.
///
/// Out-of-bounds endpoints are safely clamped to `src.len()`. Returns the exact number of
/// samples written into `dst` (`0` if `start >= end` or either slice is empty).
pub fn wave_trim_range(src: &[f32], start: usize, end: usize, dst: &mut [f32]) -> usize {
    if src.is_empty() || dst.is_empty() {
        return 0;
    }
    let clamped_start = start.min(src.len());
    let clamped_end = end.min(src.len());
    if clamped_start >= clamped_end {
        return 0;
    }
    let count = (clamped_end - clamped_start).min(dst.len());
    dst[..count].copy_from_slice(&src[clamped_start..clamped_start + count]);
    let _ = scrub_non_finite_block(&mut dst[..count]);
    count
}

/// In-place range trim shifting `buf[start..end]` down to `buf[0..len]`, zeroing the tail,
/// and scrubbing non-finite samples. Returns the trimmed length `len`.
pub fn wave_trim_in_place(buf: &mut [f32], start: usize, end: usize) -> usize {
    if buf.is_empty() {
        return 0;
    }
    let clamped_start = start.min(buf.len());
    let clamped_end = end.min(buf.len());
    if clamped_start >= clamped_end {
        buf.fill(0.0);
        return 0;
    }
    let count = clamped_end - clamped_start;
    if clamped_start > 0 {
        buf.copy_within(clamped_start..clamped_end, 0);
    }
    buf[count..].fill(0.0);
    let _ = scrub_non_finite_block(&mut buf[..count]);
    count
}

/// Normalize `buf` in-place so its maximum absolute peak hits [`WAVE_NORMALIZE_TARGET_PEAK`] (`0.99`).
///
/// Scrubs NaN/Inf/subnormals prior to peak measurement and returns `0.0` (leaving `buf`
/// clean and zeroed of dirty floats) on silent or empty buffers with zero division-by-zero risk.
pub fn wave_normalize_peak(buf: &mut [f32]) -> f32 {
    wave_normalize_peak_to(buf, WAVE_NORMALIZE_TARGET_PEAK)
}

/// Normalize `buf` in-place to a custom `target_peak` clamped to `(0.0, 1.0]`.
///
/// Returns the linear gain factor applied, or `0.0` if `buf` is empty, silent, or `target_peak <= 0.0`.
pub fn wave_normalize_peak_to(buf: &mut [f32], target_peak: f32) -> f32 {
    if buf.is_empty() {
        return 0.0;
    }
    let _ = scrub_non_finite_block(buf);
    let target = clamp_f32(target_peak, 0.0, 1.0);
    if target <= 0.0 {
        return 0.0;
    }

    let peak = peak_abs(buf);
    if peak <= SILENCE_PEAK_FLOOR {
        return 0.0;
    }

    let gain = scrub_f32(target / peak);
    if gain <= 0.0 {
        return 0.0;
    }

    for sample in buf.iter_mut() {
        *sample = scrub_f32(*sample * gain);
    }
    let _ = scrub_non_finite_block(buf);
    gain
}

#[inline]
fn fade_gain(t: f32, curve: FadeCurve) -> f32 {
    let u = clamp_unit(t);
    match curve {
        FadeCurve::Linear => u,
        FadeCurve::EqualPower => clamp_unit(sin_f32(u * HALF_PI)),
    }
}

/// Apply click-free fade-in and fade-out ramps in-place over `buf` using [`FadeCurve::Linear`]
/// or [`FadeCurve::EqualPower`] shaping.
///
/// Overlapping fade-in and fade-out regions compose multiplicatively without out-of-bounds access.
pub fn wave_fade_in_out(
    buf: &mut [f32],
    fade_in_frames: usize,
    fade_out_frames: usize,
    curve: FadeCurve,
) {
    let len = buf.len();
    if len == 0 {
        return;
    }
    let _ = scrub_non_finite_block(buf);

    let fin = fade_in_frames.min(len);
    if fin > 0 {
        let inv_fin = 1.0 / (fin as f32);
        for (i, sample) in buf.iter_mut().enumerate().take(fin) {
            let g = fade_gain((i as f32) * inv_fin, curve);
            *sample = scrub_f32(*sample * g);
        }
    }

    let fout = fade_out_frames.min(len);
    if fout > 0 {
        let inv_fout = 1.0 / (fout as f32);
        for i in 0..fout {
            let idx = len - 1 - i;
            let g = fade_gain((i as f32) * inv_fout, curve);
            buf[idx] = scrub_f32(buf[idx] * g);
        }
    }

    let _ = scrub_non_finite_block(buf);
}

/// Reverse `buf` strictly in-place and scrub any non-finite or subnormal samples.
pub fn wave_reverse_in_place(buf: &mut [f32]) {
    buf.reverse();
    let _ = scrub_non_finite_block(buf);
}

/// Compute local RMS over `samples[start..end]`, scrubbing every sample.
#[inline]
fn window_rms(samples: &[f32], start: usize, end: usize) -> f32 {
    if start >= end || start >= samples.len() {
        return 0.0;
    }
    let hi = end.min(samples.len());
    let n = hi - start;
    if n == 0 {
        return 0.0;
    }
    let mut sum_sq = 0.0_f32;
    for &raw in &samples[start..hi] {
        let s = scrub_f32(raw);
        sum_sq += s * s;
    }
    sqrt_f32(sum_sq / (n as f32))
}

/// Refine a detected transient hop back to the exact onset frame where amplitude first
/// crosses 20% of the local peak inside the hop window.
#[inline]
fn refine_onset(samples: &[f32], search_start: usize, search_end: usize) -> usize {
    let lo = search_start.min(samples.len());
    let hi = search_end.min(samples.len());
    if lo >= hi {
        return lo;
    }
    let mut local_peak = 0.0_f32;
    for &raw in &samples[lo..hi] {
        let a = abs_f32(raw);
        if a > local_peak {
            local_peak = a;
        }
    }
    let threshold = local_peak * 0.20;
    for (rel, &raw) in samples[lo..hi].iter().enumerate() {
        if abs_f32(raw) >= threshold {
            return lo + rel;
        }
    }
    lo
}

/// Energy-flux transient detector writing up to `16` ascending frame offsets into `out_slices`
/// and returning the exact count written (`0..=16`).
///
/// - `sensitivity` is clamped to `[0.0, 1.0]` (higher detects softer transients).
/// - Silent or empty buffers cleanly return `0` with `out_slices` zeroed.
/// - Strictly `#![no_std]`, zero heap allocations, deterministic across x86_64 and ARMv7.
pub fn wave_auto_slice_transients(
    samples: &[f32],
    sensitivity: f32,
    out_slices: &mut [usize; WAVE_MAX_AUTO_SLICES],
) -> usize {
    out_slices.fill(0);
    let len = samples.len();
    if len == 0 {
        return 0;
    }

    let sens = clamp_unit(sensitivity);

    // Choose window/hop geometry adaptively so both short synthetic buffers and long loops work.
    let (win, hop) = if len < 256 {
        (16usize.min(len), 8usize.min(len).max(1))
    } else if len < 2_048 {
        (64, 32)
    } else {
        (128, 64)
    };

    // Pass 1: find global peak and maximum positive energy flux without heap storage.
    let mut global_peak = 0.0_f32;
    for &raw in samples {
        let a = abs_f32(raw);
        if a > global_peak {
            global_peak = a;
        }
    }
    if global_peak <= 1.0e-5 {
        return 0;
    }

    let mut max_flux = 0.0_f32;
    let mut prev_rms = 0.0_f32;
    let mut pos = 0usize;
    while pos < len {
        let rms = window_rms(samples, pos, pos.saturating_add(win));
        let flux = if rms > prev_rms { rms - prev_rms } else { 0.0 };
        if flux > max_flux {
            max_flux = flux;
        }
        prev_rms = rms;
        pos = pos.saturating_add(hop);
    }

    if max_flux <= 1.0e-6 {
        return 0;
    }

    // Higher sensitivity lowers the adaptive threshold relative to max_flux.
    let flux_thresh = max_flux * (0.08 + (1.0 - sens) * 0.42);
    let energy_floor = global_peak * 0.04;
    let min_gap = (len / 24).clamp(hop * 2, 2_205);

    // Pass 2: pick local flux peaks exceeding threshold with refractory spacing.
    let mut count = 0usize;
    let mut last_slice: Option<usize> = None;

    let mut prev_r = 0.0_f32;
    let mut prev_flux = 0.0_f32;
    let mut cur_flux = 0.0_f32;
    let mut cur_pos = 0usize;
    let mut cur_rms = 0.0_f32;
    let mut have_cur = false;

    let mut scan = 0usize;
    while scan < len && count < WAVE_MAX_AUTO_SLICES {
        let next_rms = window_rms(samples, scan, scan.saturating_add(win));
        let next_flux = if next_rms > prev_r {
            next_rms - prev_r
        } else {
            0.0
        };
        prev_r = next_rms;

        if have_cur
            && cur_flux >= flux_thresh
            && cur_flux >= prev_flux
            && cur_flux >= next_flux
            && cur_rms >= energy_floor
        {
            let onset = refine_onset(samples, cur_pos, cur_pos.saturating_add(win));
            let spaced = match last_slice {
                None => true,
                Some(prev_onset) => onset >= prev_onset.saturating_add(min_gap),
            };
            if spaced {
                out_slices[count] = onset;
                count += 1;
                last_slice = Some(onset);
            }
        }

        prev_flux = cur_flux;
        cur_flux = next_flux;
        cur_pos = scan;
        cur_rms = next_rms;
        have_cur = true;
        scan = scan.saturating_add(hop);
    }

    // Check final hop candidate if buffer ended on a rising transient.
    if have_cur
        && count < WAVE_MAX_AUTO_SLICES
        && cur_flux >= flux_thresh
        && cur_flux >= prev_flux
        && cur_rms >= energy_floor
    {
        let onset = refine_onset(samples, cur_pos, cur_pos.saturating_add(win));
        let spaced = match last_slice {
            None => true,
            Some(prev_onset) => onset >= prev_onset.saturating_add(min_gap),
        };
        if spaced {
            out_slices[count] = onset;
            count += 1;
        }
    }

    count
}

/// Resample / pitch-scale `src` into caller buffer `dst` by `ratio` (`> 0.0`, where `2.0` is
/// `+12` semitones / `2x` faster and `0.5` is `-12` semitones / `0.5x` slower).
///
/// Returns the exact number of output frames written (`<= dst.len()`). Invalid ratios (`<= 0.0`
/// or non-finite) return `0` and zero `dst`.
pub fn wave_resample_scale(
    src: &[f32],
    dst: &mut [f32],
    ratio: f64,
    quality: ResampleQuality,
) -> usize {
    if src.is_empty() || dst.is_empty() {
        return 0;
    }
    if !ratio.is_finite() || ratio <= 0.0 {
        dst.fill(0.0);
        return 0;
    }

    // Compute exact number of output frames whose source phase stays within `[0, src.len())`.
    let src_len_f = src.len() as f64;
    let raw_frames = src_len_f / ratio;
    if !raw_frames.is_finite() || raw_frames <= 0.0 {
        dst.fill(0.0);
        return 0;
    }
    let floored = floor_f64(raw_frames);
    let expected = if raw_frames > floored + 1.0e-12 {
        (floored as usize).saturating_add(1)
    } else {
        floored as usize
    };
    let out_frames = expected.min(dst.len());
    if out_frames == 0 {
        return 0;
    }

    match quality {
        ResampleQuality::Hermite => {
            let (written, _) = resample_hermite(src, &mut dst[..out_frames], 0.0, ratio);
            let _ = scrub_non_finite_block(&mut dst[..written]);
            written
        }
        ResampleQuality::Sinc16 => {
            let (written, _) = resample_sinc16_block(src, &mut dst[..out_frames], 0.0, ratio);
            let _ = scrub_non_finite_block(&mut dst[..written]);
            written
        }
        ResampleQuality::Linear => {
            let max_idx = src.len() - 1;
            let mut pos = 0.0_f64;
            for out_sample in dst.iter_mut().take(out_frames) {
                let clamped_pos = if pos < 0.0 { 0.0 } else { pos };
                let idx0 = (floor_f64(clamped_pos) as usize).min(max_idx);
                let idx1 = (idx0 + 1).min(max_idx);
                let frac = clamp_unit((clamped_pos - (idx0 as f64)) as f32);
                let s0 = scrub_f32(src[idx0]);
                let s1 = scrub_f32(src[idx1]);
                *out_sample = scrub_f32(s0 + (s1 - s0) * frac);
                pos += ratio;
            }
            let _ = scrub_non_finite_block(&mut dst[..out_frames]);
            out_frames
        }
    }
}
