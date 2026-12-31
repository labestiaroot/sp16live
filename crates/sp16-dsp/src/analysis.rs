//! Pure `#![no_std]` zero-allocation Audio Analysis & Waveform Pyramid Kernels:
//! - [`OnsetEnvelope`]: half-wave rectified energy-flux onset strength envelope
//! - [`BpmDetector`]: `70..=180 BPM` autocorrelation tempo estimator with parabolic peak refinement
//! - [`snap_to_zero_crossing`]: click-free slice/loop zero-crossing snap
//! - [`compute_overview_peaks`] & [`compute_overview_peaks_range`]: downsampled min/max/RMS
//!   waveform overview pyramid for `sp16-ui`.

use crate::math::{abs_f32, clamp_f32, clamp_unit, scrub_f32, sqrt_f32};
use crate::SAMPLE_RATE_F32;

/// Minimum detected BPM in [`BpmDetector`] (`70.0 BPM`).
pub const BPM_DETECT_MIN: f32 = 70.0;
/// Maximum detected BPM in [`BpmDetector`] (`180.0 BPM`).
pub const BPM_DETECT_MAX: f32 = 180.0;
/// Analysis window length for [`OnsetEnvelope`] (`512` samples ~= `11.6 ms` @ `44.1 kHz`).
pub const ONSET_WIN_SAMPLES: usize = 512;
/// Analysis hop length for [`OnsetEnvelope`] (`256` samples ~= `5.8 ms` @ `44.1 kHz`).
pub const ONSET_HOP_SAMPLES: usize = 256;
/// Maximum onset frames buffered inline by [`BpmDetector`] (`1,024` frames ~= `5.94 s` @ `44.1 kHz`).
pub const BPM_MAX_ONSET_FRAMES: usize = 1_024;

/// Single bin of a downsampled waveform overview pyramid (`min`, `max`, `rms`).
#[derive(Copy, Clone, PartialEq, Debug, Default)]
pub struct WaveformPeak {
    pub min: f32,
    pub max: f32,
    pub rms: f32,
}

/// Tempo estimation result produced by [`BpmDetector`].
#[derive(Copy, Clone, PartialEq, Debug)]
pub struct BpmEstimate {
    /// Estimated tempo strictly within `[70.0, 180.0]` BPM.
    pub bpm: f32,
    /// Normalized autocorrelation confidence in `[0.0, 1.0]`.
    pub confidence: f32,
    /// Estimated first beat anchor offset in audio frames.
    pub beat_offset_frames: usize,
}

/// Zero-allocation `#![no_std]` onset strength envelope extractor.
#[derive(Copy, Clone, Debug)]
pub struct OnsetEnvelope {
    sample_rate: f32,
    win_samples: usize,
    hop_samples: usize,
}

impl OnsetEnvelope {
    pub fn new(sample_rate: f32) -> Self {
        let sr = if sample_rate >= 1_000.0 && sample_rate.is_finite() {
            sample_rate
        } else {
            SAMPLE_RATE_F32
        };
        let (win_samples, hop_samples) = if sr < 22_050.0 {
            let scaled_hop = (((ONSET_HOP_SAMPLES as f32) * (sr / SAMPLE_RATE_F32)) + 0.5) as usize;
            let hop = scaled_hop.clamp(16, ONSET_HOP_SAMPLES);
            (hop * 2, hop)
        } else {
            (ONSET_WIN_SAMPLES, ONSET_HOP_SAMPLES)
        };
        Self {
            sample_rate: sr,
            win_samples,
            hop_samples,
        }
    }

    pub fn new_44k1() -> Self {
        Self::new(SAMPLE_RATE_F32)
    }

    #[inline]
    pub const fn sample_rate(&self) -> f32 {
        self.sample_rate
    }

    #[inline]
    pub const fn hop_samples(&self) -> usize {
        self.hop_samples
    }

    #[inline]
    pub const fn win_samples(&self) -> usize {
        self.win_samples
    }

    /// Compute normalized `[0.0..=1.0]` onset strength frames from `samples` into `out_env`.
    ///
    /// Uses half-wave rectified log-compressed RMS flux minus a local moving baseline so
    /// percussive transients stand out cleanly over sustained pads. Returns frames written.
    pub fn compute(&self, samples: &[f32], out_env: &mut [f32]) -> usize {
        out_env.fill(0.0);
        if samples.len() < self.hop_samples || out_env.is_empty() {
            return 0;
        }

        let max_frames = ((samples.len() - 1) / self.hop_samples + 1).min(out_env.len());
        let mut prev_log_e = 0.0_f32;
        let mut max_flux = 0.0_f32;

        for (frame_idx, slot) in out_env.iter_mut().enumerate().take(max_frames) {
            let start = frame_idx * self.hop_samples;
            let end = (start + self.win_samples).min(samples.len());
            let n = end.saturating_sub(start);
            if n == 0 {
                *slot = 0.0;
                continue;
            }
            let mut sum_sq = 0.0_f32;
            let mut high_flux = 0.0_f32;
            let mut prev_s = 0.0_f32;
            for &raw in &samples[start..end] {
                let s = scrub_f32(raw);
                sum_sq += s * s;
                let diff = s - prev_s;
                high_flux += diff * diff;
                prev_s = s;
            }
            // Combine wideband RMS and high-frequency derivative energy for crisp drum onsets.
            let rms = sqrt_f32((sum_sq + 0.5 * high_flux) / (n as f32));
            let comp_e = sqrt_f32(rms);
            let flux = if comp_e > prev_log_e {
                comp_e - prev_log_e
            } else {
                0.0
            };
            prev_log_e = comp_e;
            *slot = scrub_f32(flux);
            if *slot > max_flux {
                max_flux = *slot;
            }
        }

        if max_flux <= 1.0e-6 {
            out_env[..max_frames].fill(0.0);
            return max_frames;
        }

        // Subtract local 9-frame moving mean and normalize to [0.0, 1.0].
        let inv_max = 1.0 / max_flux;
        for slot in out_env.iter_mut().take(max_frames) {
            *slot = clamp_unit(*slot * inv_max);
        }

        // Half-wave local baseline removal (in-place using 5-frame causal moving average).
        let mut running_mean = 0.0_f32;
        let mut peak_after = 0.0_f32;
        for slot in out_env.iter_mut().take(max_frames) {
            let v = *slot;
            running_mean = scrub_f32(running_mean * 0.80 + v * 0.20);
            let clean = if v > running_mean {
                v - running_mean
            } else {
                0.0
            };
            *slot = scrub_f32(clean);
            if clean > peak_after {
                peak_after = clean;
            }
        }

        if peak_after > 1.0e-6 {
            let norm = 1.0 / peak_after;
            for slot in out_env.iter_mut().take(max_frames) {
                *slot = clamp_unit(*slot * norm);
            }
        }

        max_frames
    }
}

impl Default for OnsetEnvelope {
    fn default() -> Self {
        Self::new_44k1()
    }
}

/// Zero-allocation `#![no_std]` autocorrelation BPM detector over `[70.0..=180.0 BPM]`.
#[derive(Clone, Debug)]
pub struct BpmDetector {
    onset: OnsetEnvelope,
    env_buf: [f32; BPM_MAX_ONSET_FRAMES],
}

impl BpmDetector {
    pub fn new(sample_rate: f32) -> Self {
        Self {
            onset: OnsetEnvelope::new(sample_rate),
            env_buf: [0.0; BPM_MAX_ONSET_FRAMES],
        }
    }

    pub fn new_44k1() -> Self {
        Self::new(SAMPLE_RATE_F32)
    }

    /// Estimate BPM in `[70.0..=180.0]` via normalized onset-envelope autocorrelation
    /// with harmonic reinforcement and parabolic peak refinement.
    ///
    /// Returns `None` if `samples` is silent or too short (`< 1.2 s` of audio).
    pub fn detect(&mut self, samples: &[f32]) -> Option<BpmEstimate> {
        let frames = self.onset.compute(samples, &mut self.env_buf);
        let sr = self.onset.sample_rate();
        let hop = self.onset.hop_samples() as f32;
        let env_rate = sr / hop; // frames per second (~172.265625 Hz @ 44.1 kHz)

        let min_lag = ((60.0 * env_rate) / BPM_DETECT_MAX) as usize;
        let max_lag =
            (((60.0 * env_rate) / BPM_DETECT_MIN) as usize + 1).min(BPM_MAX_ONSET_FRAMES / 2);

        if frames <= max_lag + 4 || min_lag >= max_lag {
            return None;
        }

        // Compute zero-lag energy to reject silence.
        let mut zero_energy = 0.0_f32;
        for &v in &self.env_buf[..frames] {
            zero_energy += v * v;
        }
        if zero_energy <= 1.0e-5 {
            return None;
        }

        // Autocorrelation helper normalized by overlapping energy.
        let autocorr_at = |env: &[f32], len: usize, lag: usize| -> f32 {
            if lag == 0 || lag >= len {
                return 0.0;
            }
            let n = len - lag;
            let mut num = 0.0_f32;
            let mut ea = 0.0_f32;
            let mut eb = 0.0_f32;
            for i in 0..n {
                let a = env[i];
                let b = env[i + lag];
                num += a * b;
                ea += a * a;
                eb += b * b;
            }
            let denom = sqrt_f32(ea * eb);
            if denom <= 1.0e-6 {
                0.0
            } else {
                clamp_unit(num / denom)
            }
        };

        let mut best_lag = min_lag;
        let mut best_score = -1.0_f32;
        let mut best_raw = 0.0_f32;

        for lag in min_lag..=max_lag {
            let r1 = autocorr_at(&self.env_buf, frames, lag);
            // Reinforce with 2x lag (2-beat bar periodicity) if in range.
            let r2 = if lag * 2 < frames {
                autocorr_at(&self.env_buf, frames, lag * 2)
            } else {
                0.0
            };
            // Gentle tempo prior centered near 120 BPM avoids octave-doubling bias on flat pulses.
            let cand_bpm = (60.0 * env_rate) / (lag as f32);
            let dist = (cand_bpm - 120.0) / 90.0;
            let prior = 1.0 - 0.04 * (dist * dist);
            let score = (r1 + 0.35 * r2) * prior;
            if score > best_score {
                best_score = score;
                best_lag = lag;
                best_raw = r1;
            }
        }

        if best_raw <= 0.05 {
            return None;
        }

        // Parabolic interpolation around best_lag using raw autocorrelation neighbors.
        let refined_lag = if best_lag > min_lag && best_lag < max_lag {
            let y_m = autocorr_at(&self.env_buf, frames, best_lag - 1);
            let y_0 = autocorr_at(&self.env_buf, frames, best_lag);
            let y_p = autocorr_at(&self.env_buf, frames, best_lag + 1);
            let denom = y_m - 2.0 * y_0 + y_p;
            let delta = if abs_f32(denom) > 1.0e-6 {
                clamp_f32(0.5 * (y_m - y_p) / denom, -0.5, 0.5)
            } else {
                0.0
            };
            (best_lag as f32) + delta
        } else {
            best_lag as f32
        };

        let bpm = clamp_f32(
            (60.0 * env_rate) / refined_lag.max(1.0),
            BPM_DETECT_MIN,
            BPM_DETECT_MAX,
        );

        // Estimate beat phase offset by finding strongest onset frame in the first beat period.
        let first_beat_frames = best_lag.min(frames);
        let mut best_onset_idx = 0usize;
        let mut best_onset_val = -1.0_f32;
        for (idx, &v) in self.env_buf.iter().enumerate().take(first_beat_frames) {
            if v > best_onset_val {
                best_onset_val = v;
                best_onset_idx = idx;
            }
        }

        Some(BpmEstimate {
            bpm,
            confidence: clamp_unit(best_raw),
            beat_offset_frames: best_onset_idx * self.onset.hop_samples(),
        })
    }
}

impl Default for BpmDetector {
    fn default() -> Self {
        Self::new_44k1()
    }
}

/// Snap `target_frame` to the nearest clean zero-crossing within `+/- search_radius` frames.
///
/// Prefers rising zero-crossings (`s[i-1] <= 0 && s[i] >= 0`) or falling zero-crossings
/// closest to `target_frame`; if no sign change exists in the search window, returns the
/// frame with minimum absolute amplitude so slice boundaries remain click-free.
pub fn snap_to_zero_crossing(samples: &[f32], target_frame: usize, search_radius: usize) -> usize {
    if samples.is_empty() {
        return 0;
    }
    let last = samples.len() - 1;
    let center = target_frame.min(last);
    if samples.len() == 1 || search_radius == 0 {
        return center;
    }

    let lo = center.saturating_sub(search_radius);
    let hi = center.saturating_add(search_radius).min(last);

    let mut best_zc: Option<(usize, usize)> = None; // (idx, distance)
    let mut best_min_amp_idx = center;
    let mut best_min_amp = abs_f32(samples[center]);

    for idx in lo..=hi {
        let cur = scrub_f32(samples[idx]);
        let a = abs_f32(cur);
        if a < best_min_amp {
            best_min_amp = a;
            best_min_amp_idx = idx;
        }
        if idx > lo {
            let prev = scrub_f32(samples[idx - 1]);
            let crossed = (prev <= 0.0 && cur >= 0.0) || (prev >= 0.0 && cur <= 0.0);
            if crossed {
                // Pick whichever endpoint of the crossing pair is closer to zero amplitude.
                let cand = if abs_f32(prev) <= a { idx - 1 } else { idx };
                let dist = cand.abs_diff(center);
                let replace = match best_zc {
                    None => true,
                    Some((_, best_dist)) => dist < best_dist,
                };
                if replace {
                    best_zc = Some((cand, dist));
                }
            }
        }
    }

    match best_zc {
        Some((idx, _)) => idx,
        None => best_min_amp_idx,
    }
}

/// Compute a downsampled min/max/RMS waveform overview pyramid over the full `samples` slice
/// into caller-owned `out_bins`. Returns the number of bins populated (`out_bins.len()`,
/// or `0` if either slice is empty).
pub fn compute_overview_peaks(samples: &[f32], out_bins: &mut [WaveformPeak]) -> usize {
    compute_overview_peaks_range(samples, 0, samples.len(), out_bins)
}

/// Compute a downsampled min/max/RMS waveform overview pyramid over `samples[start..end]`
/// into caller-owned `out_bins` (for zoomed Wave Editor / slice views).
pub fn compute_overview_peaks_range(
    samples: &[f32],
    start: usize,
    end: usize,
    out_bins: &mut [WaveformPeak],
) -> usize {
    if samples.is_empty() || out_bins.is_empty() {
        return 0;
    }
    let lo = start.min(samples.len());
    let hi = end.min(samples.len());
    if lo >= hi {
        out_bins.fill(WaveformPeak::default());
        return 0;
    }

    let region = &samples[lo..hi];
    let region_len = region.len();
    let num_bins = out_bins.len();

    for (bin_idx, bin_out) in out_bins.iter_mut().enumerate() {
        let s0 = ((bin_idx as u64).saturating_mul(region_len as u64) / (num_bins as u64)) as usize;
        let mut s1 =
            ((bin_idx as u64 + 1).saturating_mul(region_len as u64) / (num_bins as u64)) as usize;
        if s1 <= s0 {
            s1 = (s0 + 1).min(region_len);
        }

        let mut min_v = f32::MAX;
        let mut max_v = f32::MIN;
        let mut sum_sq = 0.0_f32;
        let count = s1 - s0;

        for &raw in &region[s0..s1] {
            let s = scrub_f32(raw);
            if s < min_v {
                min_v = s;
            }
            if s > max_v {
                max_v = s;
            }
            sum_sq += s * s;
        }

        *bin_out = if count == 0 {
            WaveformPeak::default()
        } else {
            WaveformPeak {
                min: scrub_f32(min_v),
                max: scrub_f32(max_v),
                rms: sqrt_f32(sum_sq / (count as f32)),
            }
        };
    }

    num_bins
}

/// Beat-tracking state machine (`no_std`, zero-allocation).
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum BeatTrackerState {
    #[default]
    Searching,
    Locked,
    Holding,
}

/// Snapshot of the current beat grid.
#[derive(Copy, Clone, PartialEq, Debug)]
pub struct BeatTrackerGrid {
    pub state: BeatTrackerState,
    pub bpm: f32,
    pub origin_frame: u64,
    pub period_frames: f32,
    pub confidence: f32,
    pub beat_index: u32,
    pub generation: u32,
}

impl Default for BeatTrackerGrid {
    fn default() -> Self {
        Self {
            state: BeatTrackerState::Searching,
            bpm: 120.0,
            origin_frame: 0,
            period_frames: 22_050.0,
            confidence: 0.0,
            beat_index: 0,
            generation: 0,
        }
    }
}

const BEAT_TRACKER_MIN_BPM: f32 = 60.0;
const BEAT_TRACKER_MAX_BPM: f32 = 200.0;
const BEAT_TRACKER_DEFAULT_BPM: f32 = 120.0;
const BEAT_TRACKER_MIN_CONFIDENCE: f32 = 0.0;
const BEAT_TRACKER_MAX_CONFIDENCE: f32 = 1.0;

/// Zero-allocation beat tracker driven by onset events.
///
/// Feed detected onsets via [`push_onset`](Self::push_onset) and advance time via
/// [`advance_frame`](Self::advance_frame). The tracker locks when it observes a
/// stable inter-onset interval and degrades to `Holding`/`Searching` when onsets
/// stop arriving.
#[derive(Copy, Clone, Debug)]
pub struct BeatTracker {
    sample_rate_hz: f32,
    state: BeatTrackerState,
    bpm: f32,
    period_frames: f32,
    origin_frame: u64,
    last_onset_frame: Option<u64>,
    last_interval_frames: f32,
    confidence: f32,
    beat_index: u32,
    generation: u32,
}

impl BeatTracker {
    pub fn new(sample_rate_hz: f32) -> Self {
        let sr = sanitize_sample_rate(sample_rate_hz);
        let bpm = BEAT_TRACKER_DEFAULT_BPM;
        Self {
            sample_rate_hz: sr,
            state: BeatTrackerState::Searching,
            bpm,
            period_frames: bpm_to_period_frames(bpm, sr),
            origin_frame: 0,
            last_onset_frame: None,
            last_interval_frames: 0.0,
            confidence: 0.0,
            beat_index: 0,
            generation: 0,
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new(self.sample_rate_hz);
    }

    /// Push a detected onset. `strength` is clamped to `[0.0, 1.0]`; NaN/Inf are ignored.
    pub fn push_onset(&mut self, frame: u64, strength: f32) {
        if !strength.is_finite() {
            return;
        }
        let strength = clamp_unit(strength);
        if strength <= 0.0 {
            return;
        }

        if let Some(last) = self.last_onset_frame {
            if frame <= last {
                // Non-monotonic onset: treat as a weak reinforcement only.
                self.confidence = clamp_f32(
                    self.confidence + 0.05 * strength,
                    BEAT_TRACKER_MIN_CONFIDENCE,
                    BEAT_TRACKER_MAX_CONFIDENCE,
                );
                return;
            }
            let interval = (frame - last) as f32;
            if interval.is_finite() && interval > 0.0 {
                let observed_bpm = bpm_from_period_frames(interval, self.sample_rate_hz);
                let observed_bpm =
                    clamp_f32(observed_bpm, BEAT_TRACKER_MIN_BPM, BEAT_TRACKER_MAX_BPM);
                let observed_period = bpm_to_period_frames(observed_bpm, self.sample_rate_hz);
                self.last_interval_frames = observed_period;

                match self.state {
                    BeatTrackerState::Searching => {
                        // Blend toward observed tempo and lock when confidence is sufficient.
                        let blend = 0.35;
                        self.bpm = clamp_f32(
                            scrub_f32(self.bpm * (1.0 - blend) + observed_bpm * blend),
                            BEAT_TRACKER_MIN_BPM,
                            BEAT_TRACKER_MAX_BPM,
                        );
                        self.period_frames = bpm_to_period_frames(self.bpm, self.sample_rate_hz);
                        self.origin_frame = frame;
                        self.confidence = clamp_f32(
                            self.confidence + 0.35 * strength,
                            BEAT_TRACKER_MIN_CONFIDENCE,
                            BEAT_TRACKER_MAX_CONFIDENCE,
                        );
                        if self.confidence >= 0.5 {
                            self.state = BeatTrackerState::Locked;
                            self.generation = self.generation.wrapping_add(1);
                            self.beat_index = 0;
                        }
                    }
                    BeatTrackerState::Locked | BeatTrackerState::Holding => {
                        // Gently adapt tempo while locked; stronger nudge when holding.
                        let adapt = if self.state == BeatTrackerState::Holding {
                            0.25
                        } else {
                            0.10
                        };
                        self.bpm = clamp_f32(
                            scrub_f32(self.bpm * (1.0 - adapt) + observed_bpm * adapt),
                            BEAT_TRACKER_MIN_BPM,
                            BEAT_TRACKER_MAX_BPM,
                        );
                        self.period_frames = bpm_to_period_frames(self.bpm, self.sample_rate_hz);
                        self.origin_frame = frame;
                        self.confidence = clamp_f32(
                            self.confidence + 0.15 * strength,
                            BEAT_TRACKER_MIN_CONFIDENCE,
                            BEAT_TRACKER_MAX_CONFIDENCE,
                        );
                        if self.state == BeatTrackerState::Holding {
                            self.state = BeatTrackerState::Locked;
                            self.generation = self.generation.wrapping_add(1);
                            self.beat_index = 0;
                        }
                    }
                }
            }
        } else {
            // First onset anchors the grid.
            self.origin_frame = frame;
            self.confidence = clamp_f32(
                self.confidence + 0.25 * strength,
                BEAT_TRACKER_MIN_CONFIDENCE,
                BEAT_TRACKER_MAX_CONFIDENCE,
            );
        }

        self.last_onset_frame = Some(frame);
    }

    /// Advance the tracker to `current_frame`, updating beat index and state transitions.
    pub fn advance_frame(&mut self, current_frame: u64) {
        let period = if self.period_frames.is_finite() && self.period_frames > 1.0 {
            self.period_frames
        } else {
            bpm_to_period_frames(BEAT_TRACKER_DEFAULT_BPM, self.sample_rate_hz)
        };
        self.period_frames = period;

        if current_frame >= self.origin_frame && period > 0.0 {
            let delta = (current_frame - self.origin_frame) as f32;
            let idx = (delta / period) as u32;
            self.beat_index = idx;
        }

        let Some(last_onset) = self.last_onset_frame else {
            self.state = BeatTrackerState::Searching;
            return;
        };

        let silence_frames = if current_frame >= last_onset {
            (current_frame - last_onset) as f32
        } else {
            0.0
        };

        let hold_threshold = period * 2.5;
        let search_threshold = period * 8.0;

        match self.state {
            BeatTrackerState::Locked => {
                if silence_frames > hold_threshold {
                    self.state = BeatTrackerState::Holding;
                    self.confidence = clamp_f32(
                        self.confidence * 0.85,
                        BEAT_TRACKER_MIN_CONFIDENCE,
                        BEAT_TRACKER_MAX_CONFIDENCE,
                    );
                }
            }
            BeatTrackerState::Holding => {
                if silence_frames > search_threshold {
                    self.state = BeatTrackerState::Searching;
                    self.confidence = clamp_f32(
                        self.confidence * 0.5,
                        BEAT_TRACKER_MIN_CONFIDENCE,
                        BEAT_TRACKER_MAX_CONFIDENCE,
                    );
                    self.generation = self.generation.wrapping_add(1);
                }
            }
            BeatTrackerState::Searching => {
                // Decay confidence slowly while searching with no fresh onsets.
                if silence_frames > search_threshold {
                    self.confidence = clamp_f32(
                        self.confidence * 0.9,
                        BEAT_TRACKER_MIN_CONFIDENCE,
                        BEAT_TRACKER_MAX_CONFIDENCE,
                    );
                }
            }
        }
    }

    pub fn grid(&self) -> BeatTrackerGrid {
        BeatTrackerGrid {
            state: self.state,
            bpm: clamp_f32(
                scrub_f32(self.bpm),
                BEAT_TRACKER_MIN_BPM,
                BEAT_TRACKER_MAX_BPM,
            ),
            origin_frame: self.origin_frame,
            period_frames: if self.period_frames.is_finite() && self.period_frames > 0.0 {
                self.period_frames
            } else {
                bpm_to_period_frames(
                    BEAT_TRACKER_DEFAULT_BPM,
                    sanitize_sample_rate(self.sample_rate_hz),
                )
            },
            confidence: clamp_unit(scrub_f32(self.confidence)),
            beat_index: self.beat_index,
            generation: self.generation,
        }
    }
}

#[inline]
fn sanitize_sample_rate(sample_rate_hz: f32) -> f32 {
    if sample_rate_hz.is_finite() && sample_rate_hz >= 1_000.0 {
        sample_rate_hz
    } else {
        SAMPLE_RATE_F32
    }
}

#[inline]
fn bpm_to_period_frames(bpm: f32, sample_rate_hz: f32) -> f32 {
    let safe_bpm = clamp_f32(
        if bpm.is_finite() {
            bpm
        } else {
            BEAT_TRACKER_DEFAULT_BPM
        },
        BEAT_TRACKER_MIN_BPM,
        BEAT_TRACKER_MAX_BPM,
    );
    let sr = sanitize_sample_rate(sample_rate_hz);
    let period = (60.0 * sr) / safe_bpm;
    if period.is_finite() && period > 1.0 {
        period
    } else {
        (60.0 * sr) / BEAT_TRACKER_DEFAULT_BPM
    }
}

#[inline]
fn bpm_from_period_frames(period_frames: f32, sample_rate_hz: f32) -> f32 {
    let sr = sanitize_sample_rate(sample_rate_hz);
    if !period_frames.is_finite() || period_frames <= 0.0 {
        return BEAT_TRACKER_DEFAULT_BPM;
    }
    let bpm = (60.0 * sr) / period_frames;
    if bpm.is_finite() {
        bpm
    } else {
        BEAT_TRACKER_DEFAULT_BPM
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn beat_tracker_starts_searching_and_default_grid() {
        let bt = BeatTracker::new(44_100.0);
        let g = bt.grid();
        assert_eq!(g.state, BeatTrackerState::Searching);
        assert_eq!(g.bpm, 120.0);
        assert_eq!(g.origin_frame, 0);
        assert_eq!(g.beat_index, 0);
        assert_eq!(g.confidence, 0.0);
        assert!(g.period_frames > 0.0);
    }

    #[test]
    fn beat_tracker_locks_on_regular_onsets() {
        let mut bt = BeatTracker::new(44_100.0);
        // 120 BPM at 44.1kHz => 22050 frames per beat
        let period: u64 = 22_050;
        let mut frame: u64 = 0;
        for _ in 0..8 {
            bt.push_onset(frame, 1.0);
            frame = frame.saturating_add(period);
        }
        bt.advance_frame(frame);
        let g = bt.grid();
        assert_eq!(g.state, BeatTrackerState::Locked);
        assert!(g.bpm >= 118.0 && g.bpm <= 122.0, "bpm={}", g.bpm);
        assert!(g.confidence >= 0.5);
        assert!(g.generation >= 1);
    }

    #[test]
    fn beat_tracker_holds_then_searches_when_silent() {
        let mut bt = BeatTracker::new(44_100.0);
        let period: u64 = 22_050;
        let mut frame: u64 = 0;
        for _ in 0..8 {
            bt.push_onset(frame, 1.0);
            frame = frame.saturating_add(period);
        }
        bt.advance_frame(frame);
        assert_eq!(bt.grid().state, BeatTrackerState::Locked);

        // Advance past 2.5 beats (hold threshold) but before 8 beats
        let hold_frame = frame + (period * 3);
        bt.advance_frame(hold_frame);
        assert_eq!(bt.grid().state, BeatTrackerState::Holding);

        // Advance past 8 beats -> searching
        let search_frame = frame + (period * 9);
        bt.advance_frame(search_frame);
        assert_eq!(bt.grid().state, BeatTrackerState::Searching);
    }

    #[test]
    fn beat_tracker_nan_strength_and_bad_sr_are_safe() {
        let mut bt = BeatTracker::new(f32::NAN);
        let g0 = bt.grid();
        assert!(g0.bpm.is_finite());
        assert!(g0.period_frames.is_finite());

        bt.push_onset(100, f32::NAN);
        bt.push_onset(200, f32::INFINITY);
        bt.push_onset(300, -1.0);
        bt.advance_frame(400);
        let g = bt.grid();
        assert!(g.bpm.is_finite());
        assert!(g.confidence.is_finite());
        assert!(g.confidence >= 0.0 && g.confidence <= 1.0);
    }

    #[test]
    fn beat_tracker_bpm_clamped_to_range() {
        let mut bt = BeatTracker::new(44_100.0);
        // Very fast onsets -> would imply >200 BPM; should clamp
        let mut frame: u64 = 0;
        for _ in 0..10 {
            bt.push_onset(frame, 1.0);
            frame = frame.saturating_add(5_000); // ~529 BPM raw
        }
        bt.advance_frame(frame);
        let g = bt.grid();
        assert!(g.bpm >= 60.0 && g.bpm <= 200.0, "bpm={}", g.bpm);

        // Very slow onsets -> clamp to min
        let mut bt2 = BeatTracker::new(44_100.0);
        let mut frame2: u64 = 0;
        for _ in 0..10 {
            bt2.push_onset(frame2, 1.0);
            frame2 = frame2.saturating_add(60_000); // ~44 BPM raw
        }
        bt2.advance_frame(frame2);
        let g2 = bt2.grid();
        assert!(g2.bpm >= 60.0 && g2.bpm <= 200.0, "bpm={}", g2.bpm);
    }

    #[test]
    fn beat_tracker_reset_clears_state() {
        let mut bt = BeatTracker::new(44_100.0);
        let period: u64 = 22_050;
        let mut frame: u64 = 0;
        for _ in 0..8 {
            bt.push_onset(frame, 1.0);
            frame = frame.saturating_add(period);
        }
        bt.advance_frame(frame);
        assert_eq!(bt.grid().state, BeatTrackerState::Locked);
        bt.reset();
        let g = bt.grid();
        assert_eq!(g.state, BeatTrackerState::Searching);
        assert_eq!(g.confidence, 0.0);
        assert_eq!(g.beat_index, 0);
    }

    #[test]
    fn overview_peaks_range_large_bounds_and_indices_use_wide_arithmetic() {
        extern crate alloc;
        use alloc::vec;

        let region_len = 1_000_003usize;
        let mut samples = vec![0.0_f32; region_len];
        for (i, s) in samples.iter_mut().enumerate() {
            let phase = (i % 256) as f32 / 256.0;
            *s = (phase * 2.0) - 1.0;
        }
        let num_bins = 8192usize;
        let mut bins = vec![WaveformPeak::default(); num_bins];
        let written = compute_overview_peaks_range(&samples, 0, usize::MAX, &mut bins);
        assert_eq!(written, num_bins);
        for (bin_idx, bin) in bins.iter().enumerate() {
            assert!(bin.rms.is_finite(), "bin {bin_idx} rms not finite");
            assert!(bin.min <= bin.max, "bin {bin_idx} min > max");
            assert!(bin.min >= -1.0 && bin.max <= 1.0);
        }

        let first_end = ((region_len as u64) / (num_bins as u64)) as usize;
        let last_start = (((num_bins - 1) as u64).saturating_mul(region_len as u64)
            / (num_bins as u64)) as usize;
        let mut first_min = f32::MAX;
        let mut first_max = f32::MIN;
        for &raw in &samples[..first_end] {
            let s = scrub_f32(raw);
            if s < first_min {
                first_min = s;
            }
            if s > first_max {
                first_max = s;
            }
        }
        let mut last_min = f32::MAX;
        let mut last_max = f32::MIN;
        for &raw in &samples[last_start..] {
            let s = scrub_f32(raw);
            if s < last_min {
                last_min = s;
            }
            if s > last_max {
                last_max = s;
            }
        }
        assert!((bins[0].min - first_min).abs() <= 1.0e-6);
        assert!((bins[0].max - first_max).abs() <= 1.0e-6);
        assert!((bins[num_bins - 1].min - last_min).abs() <= 1.0e-6);
        assert!((bins[num_bins - 1].max - last_max).abs() <= 1.0e-6);

        // Offset large range clamps into samples and fills finite bins.
        let mut offset_bins = [WaveformPeak::default(); 17];
        let offset = region_len - 50_000;
        let written_offset =
            compute_overview_peaks_range(&samples, offset, usize::MAX, &mut offset_bins);
        assert_eq!(written_offset, offset_bins.len());
        for bin in &offset_bins {
            assert!(bin.rms.is_finite());
            assert!(bin.min <= bin.max);
        }

        // Start beyond the sample length clears bins and returns zero.
        let written_oob =
            compute_overview_peaks_range(&samples, region_len + 1, usize::MAX, &mut offset_bins);
        assert_eq!(written_oob, 0);
        for bin in &offset_bins {
            assert_eq!(*bin, WaveformPeak::default());
        }
    }
}
