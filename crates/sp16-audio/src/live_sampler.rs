//! Real-time `LiveSampler` (Line In / Master Resample / Overdub / Retro / Live BPM Detection).
//!
//! Zero heap allocations on Core 3 RT ticks (`process_block`):
//! - Pre-allocated stereo capture buffer + continuous retrospective capture ring.
//! - Threshold trigger with pre-roll (copies pre-trigger transient frames from retro ring).
//! - Quantized start & quantized capture length (synced to sequencer bar/beat boundaries).
//! - Overdub mode with clickless cosine seam blend (`OVERDUB_SEAM_FRAMES = 64`).
//! - Sample start nudge (`nudge_frames`).
//! - Live `sp16_dsp::BpmDetector` audio-in tempo estimation over a pre-allocated mono window.

use core::f32::consts::PI;

use sp16_core::MemoryBudget;
use sp16_dsp::math::sqrt_f32;
use sp16_dsp::{
    peak_abs, scrub_f32, BpmDetector, BpmEstimate, OnsetEnvelope, BLOCK_FRAMES, SAMPLE_RATE_HZ,
};
use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use crate::voice::{SampleBuffer, DEFAULT_OVERVIEW_BINS};

#[cfg(all(target_os = "linux", any(target_arch = "arm", target_arch = "aarch64")))]
const LIVE_O_NOFOLLOW: i32 = 0o100000;
#[cfg(all(
    target_os = "linux",
    not(any(target_arch = "arm", target_arch = "aarch64"))
))]
const LIVE_O_NOFOLLOW: i32 = 0o400000;
#[cfg(all(unix, not(target_os = "linux")))]
const LIVE_O_NOFOLLOW: i32 = 0o400000;
#[cfg(target_os = "linux")]
const LIVE_O_NONBLOCK: i32 = 0x800;
#[cfg(all(unix, not(target_os = "linux")))]
const LIVE_O_NONBLOCK: i32 = 0x0004;

static LIVE_SAMPLER_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Default stereo capture capacity (`4 s` @ `44.1 kHz` = `176,400` frames; resizable off-RT).
pub const DEFAULT_SAMPLER_CAPACITY_FRAMES: usize = (SAMPLE_RATE_HZ as usize) * 4;

/// Default retrospective ring capacity (`2 s` @ `44.1 kHz` = `88,200` frames).
pub const DEFAULT_RETRO_CAPACITY_FRAMES: usize = (SAMPLE_RATE_HZ as usize) * 2;

/// Default pre-roll copied from retro ring on threshold trigger (`256` frames ~= `5.8 ms`).
pub const DEFAULT_PRE_ROLL_FRAMES: usize = 256;

/// Cosine seam crossfade span for clickless Overdub punch-in / punch-out (`64` frames).
pub const OVERDUB_SEAM_FRAMES: usize = 64;

/// Mono analysis ring window for live `BpmDetector` (`4 s` @ `44.1 kHz` = `176,400` samples).
pub const BPM_ANALYSIS_WINDOW_FRAMES: usize = (SAMPLE_RATE_HZ as usize) * 4;

/// Downsample ratio pushed from Core 3 to the off-RT BPM analyzer (`44,100 / 4 = 11,025 Hz`).
pub const BPM_DOWNSAMPLE_FACTOR: usize = 4;

/// Sample rate of the lock-free off-RT BPM analysis stream (`11,025 Hz`).
pub const BPM_ANALYSIS_SAMPLE_RATE_HZ: u32 = SAMPLE_RATE_HZ / (BPM_DOWNSAMPLE_FACTOR as u32);

/// Downsampled mono samples emitted per 64-frame RT block (`16` samples).
pub const BPM_BLOCK_DOWNSAMPLED_SAMPLES: usize = BLOCK_FRAMES / BPM_DOWNSAMPLE_FACTOR;

/// Audio source routed into [`LiveSampler`].
#[repr(u8)]
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum LiveSamplerSource {
    /// Hardware Line In (`hw:ak4452audio,0c`).
    #[default]
    LineIn = 0,
    /// Internal Master Resample bus.
    MasterResample = 1,
}

/// Real-time recording / capture state of [`LiveSampler`].
#[repr(u8)]
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum LiveSamplerState {
    #[default]
    Idle = 0,
    /// Armed waiting for input peak `>= threshold_linear` (with pre-roll).
    ArmedThreshold = 1,
    /// Armed waiting for next quantized bar/beat boundary from `SequencerGrid`.
    ArmedQuantized = 2,
    /// Actively recording stereo PCM into the capture buffer.
    Recording = 3,
    /// Actively overdubbing onto existing capture buffer with cosine seam blend.
    Overdubbing = 4,
}

/// Zero-RT-allocation live audio sampler with threshold+pre-roll, quantized start/length,
/// retrospective capture ring, cosine-seam Overdub, nudge, and off-RT `BpmDetector`.
pub struct LiveSampler {
    source: LiveSamplerSource,
    state: LiveSamplerState,
    cap_l: Box<[f32]>,
    cap_r: Box<[f32]>,
    captured_len: usize,
    write_pos: usize,
    target_len_frames: Option<usize>,

    retro_l: Box<[f32]>,
    retro_r: Box<[f32]>,
    retro_write: usize,
    retro_filled: usize,

    threshold_linear: f32,
    pre_roll_frames: usize,
    overdub_cursor: usize,
    overdub_samples_written: usize,
    overdub_mix: f32,
    // Pre-overdub tail snapshot of the last `OVERDUB_SEAM_FRAMES` positions so `stop()` applies
    // a clickless raised-cosine fade-out seam back to the underlying loop with zero allocs.
    overdub_hist_idx: [usize; OVERDUB_SEAM_FRAMES],
    overdub_hist_orig_l: [f32; OVERDUB_SEAM_FRAMES],
    overdub_hist_orig_r: [f32; OVERDUB_SEAM_FRAMES],
    overdub_hist_add_l: [f32; OVERDUB_SEAM_FRAMES],
    overdub_hist_add_r: [f32; OVERDUB_SEAM_FRAMES],
    overdub_hist_write: usize,
    overdub_hist_count: usize,
    nudge_frames: isize,

    // Pre-allocated mono buffer for explicit off-RT `analyze_live_bpm` (0 RT heap allocs).
    bpm_ring: Box<[f32]>,
    bpm_linear_scratch: Box<[f32]>,
    bpm_write: usize,
    bpm_filled: usize,
    bpm_detector: Box<BpmDetector>,
    last_bpm: Option<BpmEstimate>,
    input_peak: f32,
    committed_sample: Option<SampleBuffer>,
    budget: Arc<MemoryBudget>,
}

impl LiveSampler {
    /// Construct with default 4 s capture + 2 s retro capacities (allocated once off-RT).
    pub fn new() -> Self {
        Self::with_capacities(
            DEFAULT_SAMPLER_CAPACITY_FRAMES,
            DEFAULT_RETRO_CAPACITY_FRAMES,
        )
    }

    /// Construct with explicit capture and retro buffer lengths in stereo frames (off-RT).
    #[inline(never)]
    pub fn with_capacities(capture_frames: usize, retro_frames: usize) -> Self {
        let cap = capture_frames.max(BLOCK_FRAMES * 4);
        let retro = retro_frames.max(BLOCK_FRAMES * 4);
        Self {
            source: LiveSamplerSource::LineIn,
            state: LiveSamplerState::Idle,
            cap_l: vec![0.0; cap].into_boxed_slice(),
            cap_r: vec![0.0; cap].into_boxed_slice(),
            captured_len: 0,
            write_pos: 0,
            target_len_frames: None,
            retro_l: vec![0.0; retro].into_boxed_slice(),
            retro_r: vec![0.0; retro].into_boxed_slice(),
            retro_write: 0,
            retro_filled: 0,
            threshold_linear: 0.05,
            pre_roll_frames: DEFAULT_PRE_ROLL_FRAMES.min(retro),
            overdub_cursor: 0,
            overdub_samples_written: 0,
            overdub_mix: 1.0,
            overdub_hist_idx: [0; OVERDUB_SEAM_FRAMES],
            overdub_hist_orig_l: [0.0; OVERDUB_SEAM_FRAMES],
            overdub_hist_orig_r: [0.0; OVERDUB_SEAM_FRAMES],
            overdub_hist_add_l: [0.0; OVERDUB_SEAM_FRAMES],
            overdub_hist_add_r: [0.0; OVERDUB_SEAM_FRAMES],
            overdub_hist_write: 0,
            overdub_hist_count: 0,
            nudge_frames: 0,
            bpm_ring: vec![0.0; BPM_ANALYSIS_WINDOW_FRAMES].into_boxed_slice(),
            bpm_linear_scratch: vec![0.0; BPM_ANALYSIS_WINDOW_FRAMES].into_boxed_slice(),
            bpm_write: 0,
            bpm_filled: 0,
            bpm_detector: Box::new(BpmDetector::new_44k1()),
            last_bpm: None,
            input_peak: 0.0,
            committed_sample: None,
            budget: Arc::new(MemoryBudget::new()),
        }
    }

    #[inline]
    pub const fn source(&self) -> LiveSamplerSource {
        self.source
    }

    #[inline]
    pub fn set_source(&mut self, source: LiveSamplerSource) {
        self.source = source;
    }

    #[inline]
    pub const fn state(&self) -> LiveSamplerState {
        self.state
    }

    #[inline]
    pub const fn captured_frames(&self) -> usize {
        self.captured_len
    }

    #[inline]
    pub fn capacity_frames(&self) -> usize {
        self.cap_l.len()
    }

    #[inline]
    pub fn retro_capacity_frames(&self) -> usize {
        self.retro_l.len()
    }

    #[inline]
    pub const fn input_peak(&self) -> f32 {
        self.input_peak
    }

    #[inline]
    pub const fn last_bpm_estimate(&self) -> Option<BpmEstimate> {
        self.last_bpm
    }

    #[inline]
    pub fn set_threshold(&mut self, threshold_linear: f32) {
        self.threshold_linear = scrub_f32(threshold_linear).clamp(0.0005, 0.99);
    }

    #[inline]
    pub fn set_pre_roll_frames(&mut self, frames: usize) {
        self.pre_roll_frames = frames.min(self.retro_l.len());
    }

    #[inline]
    pub fn set_overdub_mix(&mut self, mix: f32) {
        self.overdub_mix = scrub_f32(mix).clamp(0.0, 1.0);
    }

    #[inline]
    pub fn set_nudge_frames(&mut self, nudge: isize) {
        self.nudge_frames = nudge;
    }

    #[inline]
    pub const fn nudge_frames(&self) -> isize {
        self.nudge_frames
    }

    /// Arm threshold-triggered recording (with optional fixed quantized capture length).
    pub fn arm_threshold(&mut self, threshold_linear: f32, target_len_frames: Option<usize>) {
        self.set_threshold(threshold_linear);
        self.target_len_frames = target_len_frames.map(|n| n.min(self.cap_l.len()));
        self.captured_len = 0;
        self.write_pos = 0;
        self.nudge_frames = 0;
        self.state = LiveSamplerState::ArmedThreshold;
    }

    /// Arm quantized recording waiting for the next sequencer bar/beat boundary.
    pub fn arm_quantized(&mut self, target_len_frames: Option<usize>) {
        self.target_len_frames = target_len_frames.map(|n| n.min(self.cap_l.len()));
        self.captured_len = 0;
        self.write_pos = 0;
        self.nudge_frames = 0;
        self.state = LiveSamplerState::ArmedQuantized;
    }

    /// Immediately start recording (zero heap allocations).
    pub fn start_recording_now(&mut self, target_len_frames: Option<usize>) {
        self.target_len_frames = target_len_frames.map(|n| n.min(self.cap_l.len()));
        self.captured_len = 0;
        self.write_pos = 0;
        self.nudge_frames = 0;
        self.state = LiveSamplerState::Recording;
    }

    /// Start Overdub onto the existing captured loop with clickless cosine seam blend.
    pub fn start_overdub(&mut self) -> bool {
        if self.captured_len == 0 {
            return false;
        }
        self.overdub_cursor = 0;
        self.overdub_samples_written = 0;
        self.overdub_hist_write = 0;
        self.overdub_hist_count = 0;
        self.state = LiveSamplerState::Overdubbing;
        true
    }

    /// Stop recording/overdubbing cleanly, applying a clickless raised-cosine fade-out seam
    /// across the final `<= OVERDUB_SEAM_FRAMES` samples when stopping during Overdub.
    pub fn stop(&mut self) {
        if self.state == LiveSamplerState::Overdubbing
            && self.captured_len > 0
            && self.overdub_hist_count > 0
        {
            let n = self.overdub_hist_count.min(OVERDUB_SEAM_FRAMES);
            let oldest = (self.overdub_hist_write + OVERDUB_SEAM_FRAMES - n) % OVERDUB_SEAM_FRAMES;
            let denom = n as f32;
            for k in 0..n {
                let h = (oldest + k) % OVERDUB_SEAM_FRAMES;
                let idx = self.overdub_hist_idx[h];
                if idx < self.captured_len {
                    // Raised-cosine fade-out from 1.0 (oldest) -> 0.0 (exact stop seam).
                    let t = ((k + 1) as f32) / denom;
                    let fade = 0.5 * (1.0 + (PI * t).cos());
                    let orig_l = self.overdub_hist_orig_l[h];
                    let orig_r = self.overdub_hist_orig_r[h];
                    let add_l = self.overdub_hist_add_l[h];
                    let add_r = self.overdub_hist_add_r[h];
                    self.cap_l[idx] = scrub_f32(orig_l + add_l * fade).clamp(-1.0, 1.0);
                    self.cap_r[idx] = scrub_f32(orig_r + add_r * fade).clamp(-1.0, 1.0);
                }
            }
            self.overdub_hist_count = 0;
            self.overdub_hist_write = 0;
        }
        self.state = LiveSamplerState::Idle;
    }

    /// Clear captured buffer and return to `Idle`.
    pub fn clear(&mut self) {
        self.state = LiveSamplerState::Idle;
        self.captured_len = 0;
        self.write_pos = 0;
        self.overdub_cursor = 0;
        self.overdub_samples_written = 0;
        self.overdub_hist_write = 0;
        self.overdub_hist_count = 0;
        self.nudge_frames = 0;
    }

    /// Copy the most recent `pre_roll` samples from the continuous retro ring into `cap_l/r`.
    fn copy_pre_roll_into_capture(&mut self) {
        let target_cap = self
            .target_len_frames
            .unwrap_or(self.cap_l.len())
            .min(self.cap_l.len());
        let count = self
            .pre_roll_frames
            .min(target_cap)
            .min(self.retro_filled)
            .min(self.cap_l.len());
        if count == 0 {
            return;
        }
        let rlen = self.retro_l.len();
        let start = (self.retro_write + rlen - count) % rlen;
        for i in 0..count {
            let idx = (start + i) % rlen;
            self.cap_l[i] = self.retro_l[idx];
            self.cap_r[i] = self.retro_r[idx];
        }
        self.write_pos = count;
        self.captured_len = count;
    }

    /// Process one 64-frame stereo audio block on Core 3 (strictly ZERO heap allocations).
    ///
    /// `quantized_boundary_hit`: `true` when the sequencer crossed a bar/beat launch boundary
    /// inside this block (triggers `ArmedQuantized -> Recording`).
    pub fn process_block(
        &mut self,
        line_in_l: &[f32; BLOCK_FRAMES],
        line_in_r: &[f32; BLOCK_FRAMES],
        master_l: &[f32; BLOCK_FRAMES],
        master_r: &[f32; BLOCK_FRAMES],
        quantized_boundary_hit: bool,
    ) {
        let (in_l, in_r) = match self.source {
            LiveSamplerSource::LineIn => (line_in_l, line_in_r),
            LiveSamplerSource::MasterResample => (master_l, master_r),
        };

        let pk = peak_abs(in_l).max(peak_abs(in_r));
        self.input_peak = scrub_f32(pk);

        // 1. Feed live BPM detection mono ring continuously (0 RT allocs).
        let blen = self.bpm_ring.len();
        for i in 0..BLOCK_FRAMES {
            let mono = scrub_f32(0.5 * (scrub_f32(in_l[i]) + scrub_f32(in_r[i])));
            self.bpm_ring[self.bpm_write] = mono;
            self.bpm_write += 1;
            if self.bpm_write >= blen {
                self.bpm_write = 0;
            }
            if self.bpm_filled < blen {
                self.bpm_filled += 1;
            }
        }

        // 2. Check armed transitions BEFORE pushing current block into retro ring so pre-roll
        //    holds strictly prior frames without duplicating the trigger block!
        match self.state {
            LiveSamplerState::ArmedThreshold => {
                if self.input_peak >= self.threshold_linear {
                    self.copy_pre_roll_into_capture();
                    self.state = LiveSamplerState::Recording;
                }
            }
            LiveSamplerState::ArmedQuantized if quantized_boundary_hit => {
                self.write_pos = 0;
                self.captured_len = 0;
                self.state = LiveSamplerState::Recording;
            }
            _ => {}
        }

        // 3. Push current block into retrospective capture ring continuously.
        let rlen = self.retro_l.len();
        for i in 0..BLOCK_FRAMES {
            self.retro_l[self.retro_write] = scrub_f32(in_l[i]);
            self.retro_r[self.retro_write] = scrub_f32(in_r[i]);
            self.retro_write += 1;
            if self.retro_write >= rlen {
                self.retro_write = 0;
            }
            if self.retro_filled < rlen {
                self.retro_filled += 1;
            }
        }

        // 4. Execute active Recording or Overdubbing.
        match self.state {
            LiveSamplerState::Recording => {
                let limit = self
                    .target_len_frames
                    .unwrap_or(self.cap_l.len())
                    .min(self.cap_l.len());
                for i in 0..BLOCK_FRAMES {
                    if self.write_pos >= limit {
                        self.state = LiveSamplerState::Idle;
                        break;
                    }
                    self.cap_l[self.write_pos] = scrub_f32(in_l[i]);
                    self.cap_r[self.write_pos] = scrub_f32(in_r[i]);
                    self.write_pos += 1;
                    if self.write_pos > self.captured_len {
                        self.captured_len = self.write_pos;
                    }
                }
                if self.write_pos >= limit {
                    self.state = LiveSamplerState::Idle;
                }
            }
            LiveSamplerState::Overdubbing => {
                let len = self.captured_len;
                if len == 0 {
                    self.state = LiveSamplerState::Idle;
                    return;
                }
                let seam = OVERDUB_SEAM_FRAMES.min(len / 2).max(1);
                for i in 0..BLOCK_FRAMES {
                    // Raised-cosine fade-in at every pass start and smooth seam wrap at loop boundary.
                    let in_ramp = if self.overdub_cursor < seam {
                        let t = (self.overdub_cursor as f32) / (seam as f32);
                        0.5 - 0.5 * (PI * t).cos()
                    } else {
                        1.0
                    };
                    let loop_tail_rem = len.saturating_sub(1).saturating_sub(self.overdub_cursor);
                    let tail_ramp = if loop_tail_rem < seam {
                        let t = (loop_tail_rem as f32) / (seam as f32);
                        0.5 - 0.5 * (PI * t).cos()
                    } else {
                        1.0
                    };
                    let w = scrub_f32(self.overdub_mix * in_ramp * tail_ramp);
                    let idx = self.overdub_cursor;
                    let orig_l = self.cap_l[idx];
                    let orig_r = self.cap_r[idx];
                    let add_l = scrub_f32(scrub_f32(in_l[i]) * w);
                    let add_r = scrub_f32(scrub_f32(in_r[i]) * w);
                    let hw = self.overdub_hist_write;
                    self.overdub_hist_idx[hw] = idx;
                    self.overdub_hist_orig_l[hw] = orig_l;
                    self.overdub_hist_orig_r[hw] = orig_r;
                    self.overdub_hist_add_l[hw] = add_l;
                    self.overdub_hist_add_r[hw] = add_r;
                    self.overdub_hist_write = (hw + 1) % OVERDUB_SEAM_FRAMES;
                    if self.overdub_hist_count < OVERDUB_SEAM_FRAMES {
                        self.overdub_hist_count += 1;
                    }
                    self.cap_l[idx] = scrub_f32(orig_l + add_l).clamp(-1.0, 1.0);
                    self.cap_r[idx] = scrub_f32(orig_r + add_r).clamp(-1.0, 1.0);
                    self.overdub_cursor += 1;
                    if self.overdub_cursor >= len {
                        self.overdub_cursor = 0;
                    }
                    self.overdub_samples_written = self.overdub_samples_written.saturating_add(1);
                }
            }
            _ => {}
        }
    }

    /// Run `sp16_dsp::BpmDetector` on the current sliding audio-in analysis window.
    ///
    /// Strictly intended for **off-RT** callers (Core 0 / Core 1 worker or tests) —
    /// `AudioEngine::process_block_io` NEVER invokes this on Core 3!
    pub fn analyze_live_bpm(&mut self) -> Option<BpmEstimate> {
        let n = self.bpm_filled;
        if n < (SAMPLE_RATE_HZ as usize) {
            return self.last_bpm;
        }
        let ring_len = self.bpm_ring.len();
        let start = (self.bpm_write + ring_len - n) % ring_len;
        for i in 0..n {
            self.bpm_linear_scratch[i] = self.bpm_ring[(start + i) % ring_len];
        }
        if let Some(est) = self.bpm_detector.detect(&self.bpm_linear_scratch[..n]) {
            self.last_bpm = Some(est);
        }
        self.last_bpm
    }

    /// Extract the captured stereo buffer applying `nudge_frames` into an immutable [`SampleBuffer`] (off-RT).
    pub fn extract_sample_buffer(&self) -> Option<SampleBuffer> {
        let len = self.captured_len;
        if len == 0 {
            return None;
        }
        let mut out_l = vec![0.0f32; len];
        let mut out_r = vec![0.0f32; len];
        let shift = self.nudge_frames.rem_euclid(len as isize) as usize;
        for i in 0..len {
            let src_idx = (i + shift) % len;
            out_l[i] = self.cap_l[src_idx];
            out_r[i] = self.cap_r[src_idx];
        }
        Some(SampleBuffer::from_stereo(&out_l, &out_r).with_overview_peaks(DEFAULT_OVERVIEW_BINS))
    }

    /// Commit the currently captured take to a 24-bit PCM WAV file at `path` (atomic write),
    /// load it back into a [`SampleBuffer`] charged against an internal [`MemoryBudget`], store it
    /// as the committed sample, and return it for lock-free swap into the target track.
    pub fn commit_to_wav(
        &mut self,
        path: &std::path::Path,
    ) -> Result<SampleBuffer, crate::sample_io::SampleIoError> {
        let sample = self
            .extract_sample_buffer()
            .ok_or(crate::sample_io::SampleIoError::UnsupportedFormat)?;
        // 24-bit PCM WAV payload (atomic: temp file + rename).
        let bytes = crate::sample_io::encode_wav_stereo_bytes(
            sample.left(),
            sample.right(),
            sp16_dsp::SAMPLE_RATE_HZ,
            crate::sample_io::WavBitDepth::Pcm24,
        );
        let parent = match path.parent() {
            Some(p) if !p.as_os_str().is_empty() => p,
            _ => std::path::Path::new("."),
        };
        let _ = std::fs::create_dir_all(parent);
        let base_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("sample.wav");
        let pid = std::process::id();
        let seq = LIVE_SAMPLER_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = parent.join(format!(".{base_name}.{pid}.{seq}.tmp"));
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.custom_flags(LIVE_O_NOFOLLOW | LIVE_O_NONBLOCK);
        }
        let mut tmp_file = opts.open(&tmp)?;
        let write_res = tmp_file.write_all(&bytes).and_then(|_| tmp_file.sync_all());
        drop(tmp_file);
        if let Err(err) = write_res {
            let _ = std::fs::remove_file(&tmp);
            return Err(err.into());
        }
        let budgeted = match sample.clone().try_with_arc_budget(self.budget.clone()) {
            Ok(budgeted) => budgeted,
            Err(_) => {
                let _ = std::fs::remove_file(&tmp);
                return Err(crate::sample_io::SampleIoError::LimitExceeded(
                    "sample budget",
                ));
            }
        };
        if let Err(err) = std::fs::rename(&tmp, path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(err.into());
        }
        self.committed_sample = Some(budgeted.clone());
        Ok(budgeted)
    }

    /// Take the most recently committed sample (if any), clearing the stored slot.
    pub fn take_committed_sample(&mut self) -> Option<SampleBuffer> {
        self.committed_sample.take()
    }

    /// Capture the most recent `frames` (clamped to available retro ring) as a [`SampleBuffer`] (off-RT).
    pub fn capture_retro_buffer(&self, requested_frames: usize) -> Option<SampleBuffer> {
        let count = requested_frames.min(self.retro_filled);
        if count == 0 {
            return None;
        }
        let rlen = self.retro_l.len();
        let start = (self.retro_write + rlen - count) % rlen;
        let mut out_l = Vec::with_capacity(count);
        let mut out_r = Vec::with_capacity(count);
        for i in 0..count {
            let idx = (start + i) % rlen;
            out_l.push(self.retro_l[idx]);
            out_r.push(self.retro_r[idx]);
        }
        Some(SampleBuffer::from_stereo(&out_l, &out_r).with_overview_peaks(DEFAULT_OVERVIEW_BINS))
    }
}

impl Default for LiveSampler {
    fn default() -> Self {
        Self::new()
    }
}

/// Off-RT `11,025 Hz` sliding-window BPM analyzer consuming downsampled mono samples drained from
/// `AudioEngine::pop_bpm_analysis_samples()` on Core 0/1 with zero Core 3 XRUN impact.
pub struct OffRtBpmAnalyzer {
    sample_rate: u32,
    ring: Box<[f32]>,
    scratch: Box<[f32]>,
    write_pos: usize,
    filled: usize,
    detector: Box<BpmDetector>,
    last_estimate: Option<BpmEstimate>,
}

impl OffRtBpmAnalyzer {
    /// Construct a `4 s` sliding-window analyzer at [`BPM_ANALYSIS_SAMPLE_RATE_HZ`] (`11,025 Hz`).
    pub fn new() -> Self {
        Self::with_sample_rate(BPM_ANALYSIS_SAMPLE_RATE_HZ)
    }

    /// Construct a `4 s` sliding-window analyzer at an explicit sample rate.
    pub fn with_sample_rate(sample_rate: u32) -> Self {
        let sr = sample_rate.max(4_000);
        let window_len = (sr as usize) * 4;
        Self {
            sample_rate: sr,
            ring: vec![0.0; window_len].into_boxed_slice(),
            scratch: vec![0.0; window_len].into_boxed_slice(),
            write_pos: 0,
            filled: 0,
            detector: Box::new(BpmDetector::new(sr as f32)),
            last_estimate: None,
        }
    }

    #[inline]
    pub const fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    #[inline]
    pub const fn buffered_samples(&self) -> usize {
        self.filled
    }

    #[inline]
    pub const fn last_estimate(&self) -> Option<BpmEstimate> {
        self.last_estimate
    }

    /// Append downsampled mono samples popped from `AudioEngine::pop_bpm_analysis_samples()`.
    pub fn push_samples(&mut self, samples: &[f32]) {
        let rlen = self.ring.len();
        if rlen == 0 {
            return;
        }
        for &s in samples {
            self.ring[self.write_pos] = scrub_f32(s);
            self.write_pos += 1;
            if self.write_pos >= rlen {
                self.write_pos = 0;
            }
            if self.filled < rlen {
                self.filled += 1;
            }
        }
    }

    /// Run `OnsetEnvelope` + `BpmDetector` strictly off-RT once `>= 1.5 s` of audio is buffered.
    pub fn analyze(&mut self) -> Option<BpmEstimate> {
        let min_needed = ((self.sample_rate as usize) * 3) / 2;
        if self.filled < min_needed {
            return self.last_estimate;
        }
        let n = self.filled;
        let rlen = self.ring.len();
        let start = (self.write_pos + rlen - n) % rlen;
        for i in 0..n {
            self.scratch[i] = self.ring[(start + i) % rlen];
        }
        if let Some(est) = self.detector.detect(&self.scratch[..n]) {
            self.last_estimate = Some(est);
        }
        self.last_estimate
    }

    /// Clear buffered analysis history.
    pub fn reset(&mut self) {
        self.ring.fill(0.0);
        self.write_pos = 0;
        self.filled = 0;
        self.last_estimate = None;
    }
}

impl Default for OffRtBpmAnalyzer {
    fn default() -> Self {
        Self::new()
    }
}

/// Beat-sync tracker (off-RT) with onset-flux + comb-bank BPM + phase confidence.
#[derive(Copy, Clone, PartialEq, Debug)]
pub struct AudioBeatSyncEstimate {
    pub bpm: f32,
    pub confidence: f32,
    pub phase_error: f32,
    pub locked: bool,
}

pub type BeatSyncEstimate = AudioBeatSyncEstimate;

#[derive(Copy, Clone, Eq, PartialEq, Debug, Default)]
pub enum BeatGridState {
    #[default]
    Searching,
    Holding,
}

#[derive(Copy, Clone, PartialEq, Debug, Default)]
pub struct BeatGrid {
    pub valid: bool,
    pub bpm: f32,
    pub holding: bool,
    pub beat_frame: u64,
    pub beat_in_bar: u8,
    pub generation: u32,
}

pub struct AudioBeatSync {
    sample_rate: u32,
    ring: Vec<f32>,
    write_pos: usize,
    filled: usize,
    smoothed_bpm: f32,
    phase_error: f32,
    confidence: f32,
    locked: bool,
    lock_count: u32,
    last_estimate: Option<AudioBeatSyncEstimate>,
    afs_latency_frames: u32,
    lead_frames: u32,
    period_frames: u32,
    offset_ms: f32,
    tap_base_frame: u64,
    tap_origin_frame: u64,
    last_tap_frame: u64,
    has_tap: bool,
    beat_frame_anchor: u64,
    beat_in_bar: u8,
    generation: u32,
    grid_state: BeatGridState,
}

impl AudioBeatSync {
    pub fn new() -> Self {
        Self::with_sample_rate(SAMPLE_RATE_HZ)
    }

    pub fn with_sample_rate(sample_rate: u32) -> Self {
        let sr = sample_rate.max(4_000);
        let cap = (sr as usize) * 4;
        Self {
            sample_rate: sr,
            ring: vec![0.0; cap],
            write_pos: 0,
            filled: 0,
            smoothed_bpm: 120.0,
            phase_error: 0.0,
            confidence: 0.0,
            locked: false,
            lock_count: 0,
            last_estimate: None,
            afs_latency_frames: 0,
            lead_frames: 0,
            period_frames: 0,
            offset_ms: 0.0,
            tap_base_frame: 0,
            tap_origin_frame: 0,
            last_tap_frame: 0,
            has_tap: false,
            beat_frame_anchor: 0,
            beat_in_bar: 0,
            generation: 0,
            grid_state: BeatGridState::Searching,
        }
    }

    #[inline]
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    #[inline]
    pub fn buffered_samples(&self) -> usize {
        self.filled
    }

    #[inline]
    pub fn last_estimate(&self) -> Option<AudioBeatSyncEstimate> {
        self.last_estimate
    }

    #[inline]
    pub fn locked_bpm(&self) -> Option<f32> {
        if self.locked {
            Some(self.smoothed_bpm)
        } else {
            self.last_estimate.map(|e| e.bpm)
        }
    }

    #[inline]
    pub fn phase_error(&self) -> f32 {
        self.phase_error
    }

    #[inline]
    pub fn confidence(&self) -> f32 {
        self.confidence
    }

    #[inline]
    pub fn is_locked(&self) -> bool {
        self.locked
    }

    pub fn push_samples(&mut self, samples: &[f32]) {
        let cap = self.ring.len();
        if cap == 0 {
            return;
        }
        for &s in samples {
            self.ring[self.write_pos] = scrub_f32(s);
            self.write_pos += 1;
            if self.write_pos >= cap {
                self.write_pos = 0;
            }
            if self.filled < cap {
                self.filled += 1;
            }
        }
    }

    pub fn feed(&mut self, samples: &[f32]) {
        self.push_samples(samples);
    }

    pub fn reset(&mut self) {
        self.ring.fill(0.0);
        self.write_pos = 0;
        self.filled = 0;
        self.smoothed_bpm = 120.0;
        self.phase_error = 0.0;
        self.confidence = 0.0;
        self.locked = false;
        self.lock_count = 0;
        self.last_estimate = None;
        self.afs_latency_frames = 0;
        self.lead_frames = 0;
        self.period_frames = 0;
        self.offset_ms = 0.0;
        self.tap_base_frame = 0;
        self.tap_origin_frame = 0;
        self.last_tap_frame = 0;
        self.has_tap = false;
        self.beat_frame_anchor = 0;
        self.beat_in_bar = 0;
        self.generation = 0;
        self.grid_state = BeatGridState::Searching;
    }

    pub fn analyze(&mut self) -> Option<AudioBeatSyncEstimate> {
        let min_needed = ((self.sample_rate as usize) * 3) / 2;
        if self.filled < min_needed {
            return self.last_estimate;
        }
        let n = self.filled;
        let cap = self.ring.len();
        let start = (self.write_pos + cap - n) % cap;
        let mut buf = vec![0.0f32; n];
        for i in 0..n {
            buf[i] = self.ring[(start + i) % cap];
        }

        let onset = OnsetEnvelope::new(self.sample_rate as f32);
        let mut env = vec![0.0f32; (n / 256) + 8];
        let frames = onset.compute(&buf, &mut env);
        if frames < 8 {
            return self.last_estimate;
        }
        let sr = onset.sample_rate();
        let hop = onset.hop_samples() as f32;
        let env_rate = sr / hop;
        let env = &env[..frames];

        // zero energy check
        let mut zero_energy = 0.0f32;
        for &v in env {
            zero_energy += v * v;
        }
        if zero_energy <= 1.0e-6 {
            return self.last_estimate;
        }

        let mut best_bpm = 120.0f32;
        let mut best_score = -1.0f32;
        let mut best_lag = 1usize;
        for bpm_i in 60..=200 {
            let bpm = bpm_i as f32;
            let lag = ((60.0 * env_rate) / bpm) as usize;
            if lag == 0 || lag >= frames / 2 {
                continue;
            }
            // autocorr at lag + harmonic
            let mut num = 0.0f32;
            let mut ea = 0.0f32;
            let mut eb = 0.0f32;
            let m = frames - lag;
            for i in 0..m {
                let a = env[i];
                let b = env[i + lag];
                num += a * b;
                ea += a * a;
                eb += b * b;
            }
            let denom = sqrt_f32(ea * eb);
            let r1 = if denom <= 1.0e-6 {
                0.0
            } else {
                (num / denom).clamp(0.0, 1.0)
            };
            let mut r2 = 0.0f32;
            if lag * 2 < frames {
                let mut num2 = 0.0f32;
                let mut ea2 = 0.0f32;
                let mut eb2 = 0.0f32;
                let m2 = frames - lag * 2;
                for i in 0..m2 {
                    let a = env[i];
                    let b = env[i + lag * 2];
                    num2 += a * b;
                    ea2 += a * a;
                    eb2 += b * b;
                }
                let denom2 = sqrt_f32(ea2 * eb2);
                r2 = if denom2 <= 1.0e-6 {
                    0.0
                } else {
                    (num2 / denom2).clamp(0.0, 1.0)
                };
            }
            let score = r1 + 0.35 * r2;
            if score > best_score {
                best_score = score;
                best_bpm = bpm;
                best_lag = lag;
            }
        }

        // Fine local search around coarse best for sub-BPM accuracy.
        let mut fine_best_score = best_score;
        let mut b = (best_bpm - 2.0).max(60.0);
        while b <= (best_bpm + 2.0).min(200.0) {
            let bpm = b;
            let lag = ((60.0 * env_rate) / bpm) as usize;
            if lag > 0 && lag < frames / 2 {
                let mut num = 0.0f32;
                let mut ea = 0.0f32;
                let mut eb = 0.0f32;
                let m = frames - lag;
                for i in 0..m {
                    let a = env[i];
                    let bb = env[i + lag];
                    num += a * bb;
                    ea += a * a;
                    eb += bb * bb;
                }
                let denom = sqrt_f32(ea * eb);
                let r1 = if denom <= 1.0e-6 {
                    0.0
                } else {
                    (num / denom).clamp(0.0, 1.0)
                };
                let mut r2 = 0.0f32;
                if lag * 2 < frames {
                    let mut num2 = 0.0f32;
                    let mut ea2 = 0.0f32;
                    let mut eb2 = 0.0f32;
                    let m2 = frames - lag * 2;
                    for i in 0..m2 {
                        let a = env[i];
                        let bb = env[i + lag * 2];
                        num2 += a * bb;
                        ea2 += a * a;
                        eb2 += bb * bb;
                    }
                    let denom2 = sqrt_f32(ea2 * eb2);
                    r2 = if denom2 <= 1.0e-6 {
                        0.0
                    } else {
                        (num2 / denom2).clamp(0.0, 1.0)
                    };
                }
                let score = r1 + 0.35 * r2;
                if score > fine_best_score {
                    fine_best_score = score;
                    best_lag = lag;
                }
            }
            b += 0.1;
        }
        best_bpm = (60.0 * env_rate) / (best_lag as f32);
        best_score = fine_best_score;

        if best_score < 0.05 {
            return self.last_estimate;
        }

        // phase: best onset in first lag
        let first = best_lag.min(frames);
        let mut best_idx = 0usize;
        let mut best_val = -1.0f32;
        for (i, &v) in env.iter().enumerate().take(first) {
            if v > best_val {
                best_val = v;
                best_idx = i;
            }
        }
        let phase = if best_lag > 0 {
            (best_idx as f32) / (best_lag as f32)
        } else {
            0.0
        };
        let phase_error = (phase - 0.0).clamp(-0.5, 0.5);
        // smooth
        if self.locked {
            self.smoothed_bpm = self.smoothed_bpm * 0.9 + best_bpm * 0.1;
        } else {
            self.smoothed_bpm = best_bpm;
        }
        self.phase_error = phase_error;
        self.confidence = best_score.clamp(0.0, 1.0);

        // lock hysteresis
        if !self.locked {
            if self.confidence > 0.35 {
                self.lock_count = self.lock_count.saturating_add(1);
                if self.lock_count >= 2 {
                    self.locked = true;
                }
            } else {
                self.lock_count = 0;
            }
        } else if self.confidence < 0.2 {
            self.locked = false;
            self.lock_count = 0;
        }

        let est = AudioBeatSyncEstimate {
            bpm: self.smoothed_bpm.clamp(60.0, 200.0),
            confidence: self.confidence,
            phase_error: self.phase_error.clamp(-0.5, 0.5),
            locked: self.locked,
        };
        self.last_estimate = Some(est);
        Some(est)
    }

    pub fn estimate(&mut self) -> Option<AudioBeatSyncEstimate> {
        self.analyze()
    }

    pub fn process(&mut self, samples: &[f32]) -> Option<AudioBeatSyncEstimate> {
        self.push_samples(samples);
        self.analyze()
    }

    pub fn update(&mut self, samples: &[f32]) -> Option<AudioBeatSyncEstimate> {
        self.process(samples)
    }

    pub fn set_latency_compensation(
        &mut self,
        afs_latency_frames: u32,
        lead_frames: u32,
        period_frames: u32,
        offset_ms: f32,
    ) {
        self.afs_latency_frames = afs_latency_frames;
        self.lead_frames = lead_frames;
        self.period_frames = period_frames;
        self.offset_ms = if offset_ms.is_finite() {
            offset_ms
        } else {
            0.0
        };
    }

    pub fn record_tap_frame(&mut self, tap_base_frame: u64, tap_origin_frame: u64) {
        let tap_frame = tap_base_frame.wrapping_add(tap_origin_frame);
        let gap_limit = self.sample_rate as u64;
        if self.has_tap {
            let gap = tap_frame.saturating_sub(self.last_tap_frame);
            if gap > gap_limit {
                self.smoothed_bpm = 120.0;
                self.phase_error = 0.0;
                self.confidence = 0.0;
                self.locked = false;
                self.lock_count = 0;
                self.last_estimate = None;
                self.beat_frame_anchor = 0;
                self.beat_in_bar = 0;
                self.generation = 0;
                self.grid_state = BeatGridState::Searching;
            }
        }
        self.tap_base_frame = tap_base_frame;
        self.tap_origin_frame = tap_origin_frame;
        self.last_tap_frame = tap_frame;
        self.has_tap = true;
    }

    pub fn mark_downbeat(&mut self, render_frame: u64) {
        self.beat_frame_anchor = render_frame;
        self.beat_in_bar = 0;
        self.generation = self.generation.wrapping_add(1);
        self.grid_state = if self.locked || self.has_tap {
            BeatGridState::Holding
        } else {
            BeatGridState::Searching
        };
    }

    pub fn beat_grid(&self) -> BeatGrid {
        let bpm = if self.smoothed_bpm.is_finite() && self.smoothed_bpm > 0.0 {
            self.smoothed_bpm
        } else {
            120.0
        };
        let offset_frames = ((self.offset_ms / 1000.0) * (self.sample_rate as f32)).round() as i64;
        let round_trip = (self.afs_latency_frames as i64) + (self.lead_frames as i64);
        let base = if self.beat_frame_anchor != 0 {
            self.beat_frame_anchor as i64
        } else if self.has_tap {
            (self.tap_base_frame as i64) + (self.tap_origin_frame as i64)
        } else {
            0
        };
        let compensated = base + offset_frames - round_trip;
        let beat_frame = if compensated < 0 {
            0
        } else {
            compensated as u64
        };
        let valid = self.has_tap || self.beat_frame_anchor != 0 || self.last_estimate.is_some();
        let holding = matches!(self.grid_state, BeatGridState::Holding) || self.locked;
        BeatGrid {
            valid,
            bpm,
            holding,
            beat_frame,
            beat_in_bar: self.beat_in_bar,
            generation: self.generation,
        }
    }
}

impl Default for AudioBeatSync {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod audio_beat_sync_tests {
    use super::*;

    #[test]
    fn locks_onto_120_bpm_click_train() {
        let sr = 44_100u32;
        let mut sync = AudioBeatSync::with_sample_rate(sr);
        let mut samples = vec![0.0f32; sr as usize * 4];
        for i in 0..8 {
            let idx = i * (sr as usize / 2);
            for j in 0..200 {
                if idx + j < samples.len() {
                    samples[idx + j] = 1.0;
                }
            }
        }
        sync.push_samples(&samples);
        if let Some(est) = sync.analyze() {
            assert!((est.bpm - 120.0).abs() < 0.5, "bpm={}", est.bpm);
        } else {
            unreachable!("no estimate");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_latency_compensation_updates_grid_offset() {
        let mut sync = AudioBeatSync::with_sample_rate(44_100);
        sync.record_tap_frame(10_000, 500);
        sync.set_latency_compensation(128, 64, 0, 10.0);
        let grid = sync.beat_grid();
        // offset = 10ms * 44100 = 441 frames; round_trip = 128+64=192
        // base = 10500; compensated = 10500 + 441 - 192 = 10749
        assert!(grid.valid);
        assert_eq!(grid.beat_frame, 10_749);
    }

    #[test]
    fn record_tap_frame_resets_on_large_gap() {
        let mut sync = AudioBeatSync::with_sample_rate(44_100);
        sync.record_tap_frame(1_000, 0);
        sync.mark_downbeat(1_000);
        let g1 = sync.beat_grid();
        assert!(g1.generation >= 1);
        assert!(matches!(sync.grid_state, BeatGridState::Holding) || sync.has_tap);

        // gap larger than 1 second (44100 frames) should reset tracker state
        sync.record_tap_frame(100_000, 0);
        let g2 = sync.beat_grid();
        assert_eq!(g2.generation, 0);
        assert!(!g2.holding);
        assert_eq!(sync.smoothed_bpm, 120.0);
        assert!(!sync.is_locked());
    }

    #[test]
    fn mark_downbeat_sets_anchor_and_beat_grid_holds() {
        let mut sync = AudioBeatSync::with_sample_rate(44_100);
        sync.record_tap_frame(5_000, 0);
        sync.mark_downbeat(8_000);
        let grid = sync.beat_grid();
        assert!(grid.valid);
        assert!(grid.holding);
        assert_eq!(grid.beat_frame, 8_000);
        assert_eq!(grid.beat_in_bar, 0);
        assert_eq!(grid.generation, 1);
        assert!(grid.bpm > 0.0);
    }
}

#[cfg(test)]
mod convergence_c37_overdub_tests {
    use super::*;

    #[test]
    fn overdub_loop_wrap_reapplies_fade_in_ramp() {
        let mut sampler = LiveSampler::with_capacities(256, 256);
        sampler.captured_len = 256;
        sampler.state = LiveSamplerState::Overdubbing;
        let input = [1.0f32; BLOCK_FRAMES];
        let silent = [0.0f32; BLOCK_FRAMES];

        for _ in 0..4 {
            sampler.process_block(&input, &input, &silent, &silent, false);
        }
        assert_eq!(sampler.overdub_cursor, 0);
        assert!(sampler.cap_l[0].abs() < 1.0e-6);

        sampler.process_block(&input, &input, &silent, &silent, false);
        assert!(
            sampler.cap_l[0].abs() < 1.0e-3,
            "overdub wrap jumped to full amplitude: {}",
            sampler.cap_l[0]
        );
        assert!(
            sampler.cap_l[1].abs() < 1.0e-2,
            "overdub start of second pass lost fade-in ramp: {}",
            sampler.cap_l[1]
        );
    }

    #[test]
    fn pre_roll_copy_respects_fixed_target_len_including_zero() {
        let marker = [0.25f32; BLOCK_FRAMES];
        let trigger = [0.8f32; BLOCK_FRAMES];
        let silent = [0.0f32; BLOCK_FRAMES];

        let mut capped = LiveSampler::with_capacities(1024, 1024);
        capped.set_pre_roll_frames(200);
        for _ in 0..4 {
            capped.process_block(&marker, &marker, &silent, &silent, false);
        }
        capped.arm_threshold(0.5, Some(48));
        capped.process_block(&trigger, &trigger, &silent, &silent, false);
        assert_eq!(capped.captured_frames(), 48);
        assert_eq!(capped.state(), LiveSamplerState::Idle);

        let mut zero = LiveSampler::with_capacities(1024, 1024);
        zero.set_pre_roll_frames(128);
        for _ in 0..4 {
            zero.process_block(&marker, &marker, &silent, &silent, false);
        }
        zero.arm_threshold(0.5, Some(0));
        zero.process_block(&trigger, &trigger, &silent, &silent, false);
        assert_eq!(zero.captured_frames(), 0);
        assert_eq!(zero.state(), LiveSamplerState::Idle);
    }

    #[test]
    fn commit_to_wav_uses_unique_nofollow_temp_and_leaves_no_tmp() -> Result<(), String> {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "sp16_live_sampler_commit_{}_{}",
            std::process::id(),
            nanos
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).map_err(|e| format!("create temp dir: {e}"))?;

        let mut sampler = LiveSampler::with_capacities(64, 64);
        sampler.captured_len = 16;
        for idx in 0..16 {
            sampler.cap_l[idx] = 0.25;
            sampler.cap_r[idx] = -0.25;
        }
        let target = dir.join("take.wav");
        let result = sampler.commit_to_wav(&target).map_err(|e| format!("{e:?}"));
        let committed = match result {
            Ok(sample) => sample,
            Err(e) => {
                let _ = std::fs::remove_dir_all(&dir);
                return Err(e);
            }
        };
        if committed.total_frames() != 16 {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(format!(
                "expected 16 committed frames, got {}",
                committed.total_frames()
            ));
        }
        let header = std::fs::read(&target).map_err(|e| format!("read wav: {e}"))?;
        let mut leftovers = 0usize;
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path != target {
                    leftovers += 1;
                }
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
        if header.len() < 44 || &header[0..4] != b"RIFF" {
            return Err("commit_to_wav did not write a valid RIFF WAV".to_string());
        }
        if leftovers != 0 {
            return Err(format!("commit_to_wav left {leftovers} temp files behind"));
        }
        Ok(())
    }

    #[test]
    fn commit_to_wav_missing_uncreatable_parent_fails_without_tmp_leftovers() -> Result<(), String>
    {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "sp16_live_sampler_missing_parent_{}_{}",
            std::process::id(),
            nanos
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).map_err(|e| format!("create temp root: {e}"))?;

        let blocked = root.join("blocked");
        std::fs::write(&blocked, b"block").map_err(|e| format!("write blocked file: {e}"))?;
        let target = blocked.join("missing_parent").join("take.wav");

        let mut sampler = LiveSampler::with_capacities(64, 64);
        sampler.captured_len = 16;
        for idx in 0..16 {
            sampler.cap_l[idx] = 0.25;
            sampler.cap_r[idx] = -0.25;
        }
        let result = sampler.commit_to_wav(&target);
        let blocked_bytes = std::fs::read(&blocked).map_err(|e| format!("re-read blocked: {e}"))?;
        let missing_directory_created = blocked.join("missing_parent").exists();
        let committed_present = sampler.take_committed_sample().is_some();
        let mut tmp_leftovers = 0usize;
        if let Ok(entries) = std::fs::read_dir(&root) {
            for entry in entries.flatten() {
                if entry.file_name().to_string_lossy().contains(".tmp") {
                    tmp_leftovers += 1;
                }
            }
        }
        let _ = std::fs::remove_dir_all(&root);

        if result.is_ok() {
            return Err("commit_to_wav unexpectedly succeeded with uncreatable parent".to_string());
        }
        if blocked_bytes != b"block" {
            return Err("blocked parent file was modified".to_string());
        }
        if missing_directory_created {
            return Err("missing parent directory was unexpectedly created".to_string());
        }
        if committed_present {
            return Err("failed commit_to_wav stored a committed sample".to_string());
        }
        if tmp_leftovers != 0 {
            return Err(format!(
                "failed commit_to_wav left {tmp_leftovers} .tmp files behind"
            ));
        }
        Ok(())
    }

    #[test]
    fn commit_to_wav_rename_failure_cleans_up_tmp_file() -> Result<(), String> {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "sp16_live_sampler_rename_fail_{}_{}",
            std::process::id(),
            nanos
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).map_err(|e| format!("create temp dir: {e}"))?;

        let target = dir.join("target.wav");
        std::fs::create_dir_all(&target).map_err(|e| format!("create target directory: {e}"))?;

        let mut sampler = LiveSampler::with_capacities(64, 64);
        sampler.captured_len = 8;
        for idx in 0..8 {
            sampler.cap_l[idx] = 0.5;
            sampler.cap_r[idx] = 0.5;
        }
        let result = sampler.commit_to_wav(&target);
        let mut tmp_leftovers = 0usize;
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                if entry.file_name().to_string_lossy().contains(".tmp") {
                    tmp_leftovers += 1;
                }
            }
        }
        let target_still_dir = target.is_dir();
        let committed_present = sampler.take_committed_sample().is_some();
        let _ = std::fs::remove_dir_all(&dir);

        if result.is_ok() {
            return Err("commit_to_wav unexpectedly renamed over a directory".to_string());
        }
        if !target_still_dir {
            return Err("target directory was replaced".to_string());
        }
        if committed_present {
            return Err("failed rename commit stored a committed sample".to_string());
        }
        if tmp_leftovers != 0 {
            return Err(format!(
                "failed rename commit left {tmp_leftovers} .tmp files behind"
            ));
        }
        Ok(())
    }

    #[test]
    fn commit_to_wav_budget_failure_keeps_existing_target_and_removes_tmp() -> Result<(), String> {
        use sp16_core::{BudgetPool, SAMPLE_POOL_MAX_BYTES};

        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "sp16_live_sampler_budget_fail_{}_{}",
            std::process::id(),
            nanos
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).map_err(|e| format!("create temp dir: {e}"))?;

        let target = dir.join("take.wav");
        let sentinel = b"EXISTING_TARGET_BYTES";
        std::fs::write(&target, sentinel).map_err(|e| format!("write target: {e}"))?;

        let mut sampler = LiveSampler::with_capacities(64, 64);
        sampler.captured_len = 16;
        for idx in 0..16 {
            sampler.cap_l[idx] = 0.25;
            sampler.cap_r[idx] = -0.25;
        }
        let budget = Arc::clone(&sampler.budget);
        let hold = match budget.try_reserve(BudgetPool::SamplePool, SAMPLE_POOL_MAX_BYTES) {
            Ok(guard) => guard,
            Err(err) => {
                let _ = std::fs::remove_dir_all(&dir);
                return Err(format!("reserve sample budget: {err:?}"));
            }
        };

        let result = sampler.commit_to_wav(&target);
        let target_after = std::fs::read(&target).ok();
        let committed_present = sampler.take_committed_sample().is_some();
        let mut tmp_leftovers = 0usize;
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                if entry.file_name().to_string_lossy().contains(".tmp") {
                    tmp_leftovers += 1;
                }
            }
        }
        drop(hold);
        let _ = std::fs::remove_dir_all(&dir);

        if !matches!(
            result,
            Err(crate::sample_io::SampleIoError::LimitExceeded(
                "sample budget"
            ))
        ) {
            return Err(format!("expected budget failure, got {result:?}"));
        }
        if target_after.as_deref() != Some(&sentinel[..]) {
            return Err("budget failure modified or removed existing target WAV".to_string());
        }
        if committed_present {
            return Err("budget failure stored a committed sample".to_string());
        }
        if tmp_leftovers != 0 {
            return Err(format!(
                "budget failure left {tmp_leftovers} .tmp files behind"
            ));
        }
        Ok(())
    }
}
