//! Real-Time `#![no_std]` Zero-Allocation Time-Stretching & Touch-Strip Scratch Suite:
//! - [`WsolaStretcher`]: Waveform Similarity Overlap-Add (`0.25x..=4.0x` time stretch +
//!   independent `0.25x..=4.0x` pitch ratio, stereo, coarse+fine cross-correlation).
//! - [`PvocStretcher`]: 1024-pt Radix-2 FFT Phase Vocoder with **Laroche-Dolson Identity
//!   Phase-Locking (IPL)** for artifact-free polyphonic Master Tempo loops.
//! - [`ScratchScrubber`]: Bidirectional Touch Strip scratch scrubber with platter inertia
//!   and clickless equal-power direction-reversal crossfade.

use crate::math::{
    abs_f32, atan2_f32, clamp_f32, cos_f32, equal_power_gains, floor_f64, one_pole_coeff,
    scrub_f32, scrub_non_finite_block, scrub_stereo_block, semitones_to_ratio, sin_f32, sqrt_f32,
    wrap_pi_f32, TAU,
};
use crate::neon_ffi;
use crate::{BLOCK_FRAMES, SAMPLE_RATE_F32};

/// Minimum allowed time-stretch / pitch multiplier (`0.25x`).
pub const STRETCH_MIN_RATIO: f32 = 0.25;
/// Maximum allowed time-stretch / pitch multiplier (`4.0x`).
pub const STRETCH_MAX_RATIO: f32 = 4.0;

/// WSOLA grain window size (`1024` samples ~= `23.2 ms` @ `44.1 kHz`).
pub const WSOLA_WIN_SIZE: usize = 1_024;
/// WSOLA synthesis hop (`512` samples, 50% overlap -> exact Hann COLA unity gain).
pub const WSOLA_SYNTH_HOP: usize = 512;
/// WSOLA cross-correlation search half-width (`192` samples ~= `4.35 ms`).
pub const WSOLA_SEARCH_DELTA: usize = 192;

/// Phase Vocoder FFT length (`1024` points).
pub const PVOC_FFT_SIZE: usize = 1_024;
/// Phase Vocoder unique nonnegative frequency bins (`N/2 + 1 = 513`).
pub const PVOC_BINS: usize = (PVOC_FFT_SIZE / 2) + 1;
/// Phase Vocoder synthesis hop (`256` samples, 75% overlap -> Hann^2 COLA = 1.5).
pub const PVOC_SYNTH_HOP: usize = 256;

/// Clickless direction-reversal crossfade span in [`ScratchScrubber`] (`16` frames).
pub const SCRATCH_DIR_XFADE_FRAMES: usize = 16;

#[inline]
fn sample_at_region(src: &[f32], start: usize, end: usize, idx: isize, loop_mode: bool) -> f32 {
    let len = (end - start) as isize;
    if len <= 0 {
        return 0.0;
    }
    if loop_mode {
        let rel = (idx - (start as isize)).rem_euclid(len);
        scrub_f32(src[start + (rel as usize)])
    } else if idx < (start as isize) {
        scrub_f32(src[start])
    } else if idx >= (end as isize) {
        scrub_f32(src[end - 1])
    } else {
        scrub_f32(src[idx as usize])
    }
}

#[inline]
fn hermite_at_region(src: &[f32], start: usize, end: usize, pos: f64, loop_mode: bool) -> f32 {
    let base = floor_f64(pos);
    let i1 = base as isize;
    let frac = (pos - base) as f32;
    let y0 = sample_at_region(src, start, end, i1 - 1, loop_mode);
    let y1 = sample_at_region(src, start, end, i1, loop_mode);
    let y2 = sample_at_region(src, start, end, i1 + 1, loop_mode);
    let y3 = sample_at_region(src, start, end, i1 + 2, loop_mode);
    neon_ffi::hermite_interp_f32(y0, y1, y2, y3, frac)
}

#[inline]
fn hann_weight(n: usize, size: usize) -> f32 {
    0.5 * (1.0 - cos_f32(TAU * (n as f32) / (size as f32)))
}

// ============================================================================
// 1. WsolaStretcher (Waveform Similarity Overlap-Add, 0.25x..4.0x + Pitch)
// ============================================================================

/// Clean-room `#![no_std]` stereo WSOLA real-time time-stretcher with independent pitch shift.
///
/// - `time_stretch` (`0.25..=4.0`): duration scale (`2.0` = 2x longer / half playback speed,
///   `0.5` = half duration / 2x speed, `1.0` = unity).
/// - `pitch_ratio` (`0.25..=4.0`): independent pitch multiplier (`2.0` = +1 octave, `0.5` = -1 octave).
#[derive(Clone, Debug)]
pub struct WsolaStretcher {
    time_stretch: f32,
    pitch_ratio: f32,
    loop_mode: bool,
    active: bool,
    start_frame: usize,
    end_frame: usize,
    analysis_pos: f64,
    ola_l: [f32; WSOLA_WIN_SIZE],
    ola_r: [f32; WSOLA_WIN_SIZE],
    ref_l: [f32; WSOLA_SYNTH_HOP],
    ref_r: [f32; WSOLA_SYNTH_HOP],
    have_ref: bool,
    out_read_idx: usize,
    out_avail: usize,
}

impl WsolaStretcher {
    pub fn new() -> Self {
        Self {
            time_stretch: 1.0,
            pitch_ratio: 1.0,
            loop_mode: true,
            active: false,
            start_frame: 0,
            end_frame: 0,
            analysis_pos: 0.0,
            ola_l: [0.0; WSOLA_WIN_SIZE],
            ola_r: [0.0; WSOLA_WIN_SIZE],
            ref_l: [0.0; WSOLA_SYNTH_HOP],
            ref_r: [0.0; WSOLA_SYNTH_HOP],
            have_ref: false,
            out_read_idx: 0,
            out_avail: 0,
        }
    }

    /// Configure playback over `[start, end)` and arm the stretcher.
    pub fn trigger(&mut self, start: usize, end: usize, loop_mode: bool) {
        self.reset();
        if end <= start {
            return;
        }
        self.start_frame = start;
        self.end_frame = end;
        self.loop_mode = loop_mode;
        self.analysis_pos = start as f64;
        self.active = true;
    }

    /// Set time-stretch duration factor (`0.25..=4.0`; `2.0` = twice as long / slower).
    #[inline]
    pub fn set_time_stretch(&mut self, ratio: f32) {
        self.time_stretch = clamp_f32(ratio, STRETCH_MIN_RATIO, STRETCH_MAX_RATIO);
    }

    /// Set independent pitch ratio (`0.25..=4.0`).
    #[inline]
    pub fn set_pitch_ratio(&mut self, ratio: f32) {
        self.pitch_ratio = clamp_f32(ratio, STRETCH_MIN_RATIO, STRETCH_MAX_RATIO);
    }

    /// Set independent pitch in semitones (`-24.0..=+24.0`).
    #[inline]
    pub fn set_pitch_semitones(&mut self, semitones: f32) {
        let r = semitones_to_ratio(clamp_f32(semitones, -24.0, 24.0), 0.0) as f32;
        self.set_pitch_ratio(r);
    }

    #[inline]
    pub const fn time_stretch(&self) -> f32 {
        self.time_stretch
    }

    #[inline]
    pub const fn pitch_ratio(&self) -> f32 {
        self.pitch_ratio
    }

    #[inline]
    pub const fn is_active(&self) -> bool {
        self.active
    }

    #[inline]
    pub const fn analysis_pos(&self) -> f64 {
        self.analysis_pos
    }

    pub fn reset(&mut self) {
        self.ola_l.fill(0.0);
        self.ola_r.fill(0.0);
        self.ref_l.fill(0.0);
        self.ref_r.fill(0.0);
        self.have_ref = false;
        self.out_read_idx = 0;
        self.out_avail = 0;
        self.analysis_pos = self.start_frame as f64;
        self.active = false;
    }

    /// Coarse-to-fine normalized cross-correlation search around `nominal_pos` returning the
    /// optimal source offset `delta` in `[-WSOLA_SEARCH_DELTA, +WSOLA_SEARCH_DELTA]`.
    fn find_best_delta(
        &self,
        src_l: &[f32],
        src_r: &[f32],
        start: usize,
        end: usize,
        nominal_pos: f64,
    ) -> isize {
        if !self.have_ref {
            return 0;
        }
        let pitch = self.pitch_ratio as f64;
        let loop_mode = self.loop_mode;
        let unity_pitch = abs_f32(self.pitch_ratio - 1.0) < 1.0e-5;
        let analysis_hop = (WSOLA_SYNTH_HOP as f64) / (self.time_stretch as f64);
        let overlap_offset = (WSOLA_SYNTH_HOP as f64) * pitch - analysis_hop;
        let center_pos = nominal_pos + overlap_offset;

        let score_delta = |delta: isize, stride: usize| -> f32 {
            let base_pos = center_pos + (delta as f64);
            let mut dot = 0.0_f32;
            let mut e_ref = 0.0_f32;
            let mut e_cand = 0.0_f32;
            let mut k = 0usize;
            while k < WSOLA_SYNTH_HOP {
                let p = base_pos + (k as f64) * pitch;
                let (cl, cr) = if unity_pitch {
                    let idx = floor_f64(p + 0.5) as isize;
                    (
                        sample_at_region(src_l, start, end, idx, loop_mode),
                        sample_at_region(src_r, start, end, idx, loop_mode),
                    )
                } else {
                    (
                        hermite_at_region(src_l, start, end, p, loop_mode),
                        hermite_at_region(src_r, start, end, p, loop_mode),
                    )
                };
                let cand = 0.5 * (cl + cr);
                let r = 0.5 * (self.ref_l[k] + self.ref_r[k]);
                dot += r * cand;
                e_ref += r * r;
                e_cand += cand * cand;
                k += stride;
            }
            let denom = sqrt_f32(e_ref * e_cand);
            if denom <= 1.0e-6 {
                0.0
            } else {
                scrub_f32(dot / denom)
            }
        };

        let max_d = WSOLA_SEARCH_DELTA as isize;
        let mut best_coarse = 0isize;
        let mut best_score = -2.0_f32;
        let mut d = -max_d;
        while d <= max_d {
            let s = score_delta(d, 8);
            if s > best_score {
                best_score = s;
                best_coarse = d;
            }
            d += 4;
        }

        let fine_lo = (best_coarse - 4).max(-max_d);
        let fine_hi = (best_coarse + 4).min(max_d);
        let mut best_fine = best_coarse;
        best_score = -2.0_f32;
        for fd in fine_lo..=fine_hi {
            let s = score_delta(fd, 4);
            if s > best_score {
                best_score = s;
                best_fine = fd;
            }
        }
        best_fine
    }

    fn synthesize_next_hop(&mut self, src_l: &[f32], src_r: &[f32]) -> bool {
        let len = src_l.len().min(src_r.len());
        if !self.active || len == 0 {
            self.active = false;
            return false;
        }
        let start = self.start_frame.min(len - 1);
        let end = self.end_frame.clamp(start + 1, len);
        let region_len_f = (end - start) as f64;
        let start_f = start as f64;
        let end_f = end as f64;

        if !self.loop_mode && self.analysis_pos >= end_f {
            self.active = false;
            return false;
        }

        // Shift second half of OLA buffer down to [0..WSOLA_SYNTH_HOP] and zero tail.
        self.ola_l.copy_within(WSOLA_SYNTH_HOP..WSOLA_WIN_SIZE, 0);
        self.ola_r.copy_within(WSOLA_SYNTH_HOP..WSOLA_WIN_SIZE, 0);
        self.ola_l[WSOLA_SYNTH_HOP..WSOLA_WIN_SIZE].fill(0.0);
        self.ola_r[WSOLA_SYNTH_HOP..WSOLA_WIN_SIZE].fill(0.0);

        let pitch = self.pitch_ratio as f64;
        let unity_pitch = abs_f32(self.pitch_ratio - 1.0) < 1.0e-5;
        let analysis_hop = (WSOLA_SYNTH_HOP as f64) / (self.time_stretch as f64);
        let overlap_offset = (WSOLA_SYNTH_HOP as f64) * pitch - analysis_hop;
        let have_ref = self.have_ref;
        let delta = self.find_best_delta(src_l, src_r, start, end, self.analysis_pos);
        let grain_start = if have_ref {
            self.analysis_pos + overlap_offset + (delta as f64)
        } else {
            self.analysis_pos
        };

        for n in 0..WSOLA_WIN_SIZE {
            let w = hann_weight(n, WSOLA_WIN_SIZE);
            let p = grain_start + (n as f64) * pitch;
            let (sl, sr) = if unity_pitch {
                let idx = floor_f64(p + 0.5) as isize;
                (
                    sample_at_region(src_l, start, end, idx, self.loop_mode),
                    sample_at_region(src_r, start, end, idx, self.loop_mode),
                )
            } else {
                (
                    hermite_at_region(src_l, start, end, p, self.loop_mode),
                    hermite_at_region(src_r, start, end, p, self.loop_mode),
                )
            };
            self.ola_l[n] = scrub_f32(self.ola_l[n] + sl * w);
            self.ola_r[n] = scrub_f32(self.ola_r[n] + sr * w);
        }

        // Capture natural continuation segment immediately following the selected grain midpoint
        // as the correlation template for the next hop.
        let cont_start = grain_start + (WSOLA_SYNTH_HOP as f64) * pitch;
        for k in 0..WSOLA_SYNTH_HOP {
            let p = cont_start + (k as f64) * pitch;
            if unity_pitch {
                let idx = floor_f64(p + 0.5) as isize;
                self.ref_l[k] = sample_at_region(src_l, start, end, idx, self.loop_mode);
                self.ref_r[k] = sample_at_region(src_r, start, end, idx, self.loop_mode);
            } else {
                self.ref_l[k] = hermite_at_region(src_l, start, end, p, self.loop_mode);
                self.ref_r[k] = hermite_at_region(src_r, start, end, p, self.loop_mode);
            }
        }
        self.have_ref = true;

        // Advance analysis cursor independently of pitch:
        // hop_a = synth_hop / time_stretch (time_stretch=2.0 advances half as fast -> 2x duration).
        let analysis_hop = (WSOLA_SYNTH_HOP as f64) / (self.time_stretch as f64);
        self.analysis_pos += analysis_hop;
        if self.loop_mode {
            if self.analysis_pos >= end_f || self.analysis_pos < start_f {
                let rel = self.analysis_pos - start_f;
                let wrapped = rel - floor_f64(rel / region_len_f) * region_len_f;
                self.analysis_pos = start_f + wrapped;
            }
        } else if self.analysis_pos >= end_f {
            self.active = false;
        }

        self.out_read_idx = 0;
        self.out_avail = WSOLA_SYNTH_HOP;
        true
    }

    /// Render `BLOCK_FRAMES` stereo frames from `(src_l, src_r)` into `(out_l, out_r)`.
    /// Returns the number of active frames rendered.
    pub fn process_block(
        &mut self,
        src_l: &[f32],
        src_r: &[f32],
        out_l: &mut [f32; BLOCK_FRAMES],
        out_r: &mut [f32; BLOCK_FRAMES],
    ) -> usize {
        out_l.fill(0.0);
        out_r.fill(0.0);
        let len = src_l.len().min(src_r.len());
        if len == 0 || (!self.active && self.out_avail == 0) {
            return 0;
        }

        let mut written = 0usize;
        while written < BLOCK_FRAMES {
            if self.out_avail == 0 && !self.synthesize_next_hop(src_l, src_r) {
                break;
            }
            let take = (BLOCK_FRAMES - written).min(self.out_avail);
            for k in 0..take {
                out_l[written + k] = scrub_f32(self.ola_l[self.out_read_idx + k]);
                out_r[written + k] = scrub_f32(self.ola_r[self.out_read_idx + k]);
            }
            self.out_read_idx += take;
            self.out_avail -= take;
            written += take;
        }

        let _ = scrub_stereo_block(out_l, out_r);
        written
    }

    /// Render `BLOCK_FRAMES` mono frames from `src` into `out`.
    pub fn process_mono_block(&mut self, src: &[f32], out: &mut [f32; BLOCK_FRAMES]) -> usize {
        let mut dummy_r = [0.0_f32; BLOCK_FRAMES];
        self.process_block(src, src, out, &mut dummy_r)
    }
}

impl Default for WsolaStretcher {
    fn default() -> Self {
        Self::new()
    }
}

// ============================================================================
// 2. PvocStretcher (1024-pt Radix-2 FFT + Laroche-Dolson Identity Phase-Locking)
// ============================================================================

/// In-place 1024-point radix-2 Cooley-Tukey FFT (`inverse == false`) or IFFT (`inverse == true`).
/// Strictly `#![no_std]`, zero heap allocations, IEEE-754 scrubbed.
pub fn fft_1024_in_place(
    re: &mut [f32; PVOC_FFT_SIZE],
    im: &mut [f32; PVOC_FFT_SIZE],
    inverse: bool,
) {
    // Bit-reversal permutation for N = 1024 (10 bits).
    for i in 0..PVOC_FFT_SIZE {
        let rev = ((i as u16).reverse_bits() >> 6) as usize;
        if i < rev {
            re.swap(i, rev);
            im.swap(i, rev);
        }
    }

    let sign = if inverse { 1.0_f32 } else { -1.0_f32 };
    let mut m = 2usize;
    while m <= PVOC_FFT_SIZE {
        let half = m >> 1;
        let theta = sign * TAU / (m as f32);
        let w_step_r = cos_f32(theta);
        let w_step_i = sin_f32(theta);

        let mut k = 0usize;
        while k < PVOC_FFT_SIZE {
            let mut wr = 1.0_f32;
            let mut wi = 0.0_f32;
            for j in 0..half {
                let even = k + j;
                let odd = even + half;

                let ur = scrub_f32(re[even]);
                let ui = scrub_f32(im[even]);
                let vr = scrub_f32(re[odd]);
                let vi = scrub_f32(im[odd]);

                let tr = wr * vr - wi * vi;
                let ti = wr * vi + wi * vr;

                re[even] = scrub_f32(ur + tr);
                im[even] = scrub_f32(ui + ti);
                re[odd] = scrub_f32(ur - tr);
                im[odd] = scrub_f32(ui - ti);

                let next_wr = wr * w_step_r - wi * w_step_i;
                let next_wi = wr * w_step_i + wi * w_step_r;
                wr = scrub_f32(next_wr);
                wi = scrub_f32(next_wi);
            }
            k += m;
        }
        m <<= 1;
    }

    if inverse {
        let inv_n = 1.0 / (PVOC_FFT_SIZE as f32);
        for i in 0..PVOC_FFT_SIZE {
            re[i] = scrub_f32(re[i] * inv_n);
            im[i] = scrub_f32(im[i] * inv_n);
        }
    }
}

/// Clean-room `#![no_std]` 1024-pt Phase Vocoder with **Laroche-Dolson Identity Phase-Locking**
/// designed for Master Tempo and polyphonic loops (`0.25x..=4.0x` time stretch + independent pitch).
#[derive(Clone, Debug)]
pub struct PvocStretcher {
    time_stretch: f32,
    pitch_ratio: f32,
    loop_mode: bool,
    active: bool,
    start_frame: usize,
    end_frame: usize,
    analysis_pos: f64,
    prev_ana_phase_l: [f32; PVOC_BINS],
    prev_syn_phase_l: [f32; PVOC_BINS],
    prev_ana_phase_r: [f32; PVOC_BINS],
    prev_syn_phase_r: [f32; PVOC_BINS],
    ola_l: [f32; PVOC_FFT_SIZE],
    ola_r: [f32; PVOC_FFT_SIZE],
    fft_re: [f32; PVOC_FFT_SIZE],
    fft_im: [f32; PVOC_FFT_SIZE],
    mag_buf: [f32; PVOC_BINS],
    ana_phase_buf: [f32; PVOC_BINS],
    syn_phase_buf: [f32; PVOC_BINS],
    peak_indices: [u16; PVOC_BINS],
    first_frame: bool,
    out_read_idx: usize,
    out_avail: usize,
}

impl PvocStretcher {
    pub fn new() -> Self {
        Self {
            time_stretch: 1.0,
            pitch_ratio: 1.0,
            loop_mode: true,
            active: false,
            start_frame: 0,
            end_frame: 0,
            analysis_pos: 0.0,
            prev_ana_phase_l: [0.0; PVOC_BINS],
            prev_syn_phase_l: [0.0; PVOC_BINS],
            prev_ana_phase_r: [0.0; PVOC_BINS],
            prev_syn_phase_r: [0.0; PVOC_BINS],
            ola_l: [0.0; PVOC_FFT_SIZE],
            ola_r: [0.0; PVOC_FFT_SIZE],
            fft_re: [0.0; PVOC_FFT_SIZE],
            fft_im: [0.0; PVOC_FFT_SIZE],
            mag_buf: [0.0; PVOC_BINS],
            ana_phase_buf: [0.0; PVOC_BINS],
            syn_phase_buf: [0.0; PVOC_BINS],
            peak_indices: [0; PVOC_BINS],
            first_frame: true,
            out_read_idx: 0,
            out_avail: 0,
        }
    }

    pub fn trigger(&mut self, start: usize, end: usize, loop_mode: bool) {
        self.reset();
        if end <= start {
            return;
        }
        self.start_frame = start;
        self.end_frame = end;
        self.loop_mode = loop_mode;
        self.analysis_pos = start as f64;
        self.active = true;
    }

    #[inline]
    pub fn set_time_stretch(&mut self, ratio: f32) {
        self.time_stretch = clamp_f32(ratio, STRETCH_MIN_RATIO, STRETCH_MAX_RATIO);
    }

    #[inline]
    pub fn set_pitch_ratio(&mut self, ratio: f32) {
        self.pitch_ratio = clamp_f32(ratio, STRETCH_MIN_RATIO, STRETCH_MAX_RATIO);
    }

    #[inline]
    pub fn set_pitch_semitones(&mut self, semitones: f32) {
        let r = semitones_to_ratio(clamp_f32(semitones, -24.0, 24.0), 0.0) as f32;
        self.set_pitch_ratio(r);
    }

    #[inline]
    pub const fn time_stretch(&self) -> f32 {
        self.time_stretch
    }

    #[inline]
    pub const fn pitch_ratio(&self) -> f32 {
        self.pitch_ratio
    }

    #[inline]
    pub const fn is_active(&self) -> bool {
        self.active
    }

    pub fn reset(&mut self) {
        self.prev_ana_phase_l.fill(0.0);
        self.prev_syn_phase_l.fill(0.0);
        self.prev_ana_phase_r.fill(0.0);
        self.prev_syn_phase_r.fill(0.0);
        self.ola_l.fill(0.0);
        self.ola_r.fill(0.0);
        self.fft_re.fill(0.0);
        self.fft_im.fill(0.0);
        self.mag_buf.fill(0.0);
        self.ana_phase_buf.fill(0.0);
        self.syn_phase_buf.fill(0.0);
        self.peak_indices.fill(0);
        self.first_frame = true;
        self.out_read_idx = 0;
        self.out_avail = 0;
        self.analysis_pos = self.start_frame as f64;
        self.active = false;
    }

    /// Process one channel's 1024-pt frame using Laroche-Dolson Identity Phase-Locking (IPL)
    /// and overlap-add into `ola`.
    #[allow(clippy::too_many_arguments)]
    fn process_channel_frame(
        src: &[f32],
        start: usize,
        end: usize,
        loop_mode: bool,
        analysis_pos: f64,
        analysis_hop: f32,
        pitch_ratio: f32,
        first_frame: bool,
        prev_ana: &mut [f32; PVOC_BINS],
        prev_syn: &mut [f32; PVOC_BINS],
        fft_re: &mut [f32; PVOC_FFT_SIZE],
        fft_im: &mut [f32; PVOC_FFT_SIZE],
        mag_buf: &mut [f32; PVOC_BINS],
        ana_phase: &mut [f32; PVOC_BINS],
        syn_phase: &mut [f32; PVOC_BINS],
        peak_indices: &mut [u16; PVOC_BINS],
        ola: &mut [f32; PVOC_FFT_SIZE],
    ) {
        let pitch_f64 = pitch_ratio as f64;
        let unity_pitch = abs_f32(pitch_ratio - 1.0) < 1.0e-5;

        // 1. Windowed analysis frame extraction (with optional pitch resampling).
        for n in 0..PVOC_FFT_SIZE {
            let w = hann_weight(n, PVOC_FFT_SIZE);
            let p = analysis_pos + (n as f64) * pitch_f64;
            let s = if unity_pitch {
                let idx = floor_f64(p + 0.5) as isize;
                sample_at_region(src, start, end, idx, loop_mode)
            } else {
                hermite_at_region(src, start, end, p, loop_mode)
            };
            fft_re[n] = scrub_f32(s * w);
            fft_im[n] = 0.0;
        }

        // 2. Forward 1024-pt FFT.
        fft_1024_in_place(fft_re, fft_im, false);

        // 3. Polar conversion for nonnegative bins 0..=512.
        for k in 0..PVOC_BINS {
            let re = fft_re[k];
            let im = fft_im[k];
            mag_buf[k] = sqrt_f32(re * re + im * im);
            ana_phase[k] = atan2_f32(im, re);
        }

        // 4. Laroche-Dolson Identity Phase-Locking (IPL).
        let hop_ratio = (PVOC_SYNTH_HOP as f32) / analysis_hop.max(1.0);
        let bin_omega_scale = TAU * analysis_hop / (PVOC_FFT_SIZE as f32);

        if first_frame {
            syn_phase.copy_from_slice(ana_phase);
        } else {
            // Find spectral magnitude peaks.
            let mut peak_count = 0usize;
            for k in 0..PVOC_BINS {
                let m = mag_buf[k];
                let left_ok = k == 0 || m >= mag_buf[k - 1];
                let right_ok = k + 1 >= PVOC_BINS || m >= mag_buf[k + 1];
                if left_ok && right_ok {
                    peak_indices[peak_count] = k as u16;
                    peak_count += 1;
                }
            }

            if peak_count == 0 {
                syn_phase.copy_from_slice(ana_phase);
            } else {
                // Propagate synthesis phase at each peak bin via instantaneous frequency.
                for &p_u16 in peak_indices.iter().take(peak_count) {
                    let p = p_u16 as usize;
                    let expected = bin_omega_scale * (p as f32);
                    let dev = wrap_pi_f32(ana_phase[p] - prev_ana[p] - expected);
                    let inst_inc = expected + dev;
                    syn_phase[p] = wrap_pi_f32(prev_syn[p] + inst_inc * hop_ratio);
                }

                // Lock every non-peak bin inside peak p's region of influence to peak p's rotation.
                for p_idx in 0..peak_count {
                    let p = peak_indices[p_idx] as usize;
                    let lo = if p_idx == 0 {
                        0
                    } else {
                        ((peak_indices[p_idx - 1] as usize) + p).div_ceil(2)
                    };
                    let hi = if p_idx + 1 >= peak_count {
                        PVOC_BINS
                    } else {
                        (p + (peak_indices[p_idx + 1] as usize)).div_ceil(2)
                    };
                    let rotation = wrap_pi_f32(syn_phase[p] - ana_phase[p]);
                    for k in lo..hi {
                        if k != p {
                            syn_phase[k] = wrap_pi_f32(ana_phase[k] + rotation);
                        }
                    }
                }
            }
        }

        prev_ana.copy_from_slice(ana_phase);
        prev_syn.copy_from_slice(syn_phase);

        // 5. Reconstruct conjugate-symmetric 1024-pt complex spectrum.
        fft_re[0] = scrub_f32(mag_buf[0] * cos_f32(syn_phase[0]));
        fft_im[0] = 0.0;
        let nyq = PVOC_FFT_SIZE / 2;
        fft_re[nyq] = scrub_f32(mag_buf[nyq] * cos_f32(syn_phase[nyq]));
        fft_im[nyq] = 0.0;

        for k in 1..nyq {
            let m = mag_buf[k];
            let ph = syn_phase[k];
            let re = scrub_f32(m * cos_f32(ph));
            let im = scrub_f32(m * sin_f32(ph));
            fft_re[k] = re;
            fft_im[k] = im;
            fft_re[PVOC_FFT_SIZE - k] = re;
            fft_im[PVOC_FFT_SIZE - k] = -im;
        }

        // 6. Inverse 1024-pt FFT + Hann synthesis window + COLA unity gain (2/3 for 75% Hann^2).
        fft_1024_in_place(fft_re, fft_im, true);

        const COLA_GAIN: f32 = 2.0 / 3.0;
        for n in 0..PVOC_FFT_SIZE {
            let w = hann_weight(n, PVOC_FFT_SIZE) * COLA_GAIN;
            ola[n] = scrub_f32(ola[n] + fft_re[n] * w);
        }
    }

    fn synthesize_next_hop(&mut self, src_l: &[f32], src_r: &[f32]) -> bool {
        let len = src_l.len().min(src_r.len());
        if !self.active || len == 0 {
            self.active = false;
            return false;
        }
        let start = self.start_frame.min(len - 1);
        let end = self.end_frame.clamp(start + 1, len);
        let start_f = start as f64;
        let end_f = end as f64;
        let region_len_f = (end - start) as f64;

        if !self.loop_mode && self.analysis_pos >= end_f {
            self.active = false;
            return false;
        }

        // Shift OLA buffer left by PVOC_SYNTH_HOP and zero newly exposed tail.
        self.ola_l.copy_within(PVOC_SYNTH_HOP..PVOC_FFT_SIZE, 0);
        self.ola_r.copy_within(PVOC_SYNTH_HOP..PVOC_FFT_SIZE, 0);
        self.ola_l[PVOC_FFT_SIZE - PVOC_SYNTH_HOP..PVOC_FFT_SIZE].fill(0.0);
        self.ola_r[PVOC_FFT_SIZE - PVOC_SYNTH_HOP..PVOC_FFT_SIZE].fill(0.0);

        let analysis_hop = ((PVOC_SYNTH_HOP as f32) / self.time_stretch).max(1.0);
        let same_channel =
            core::ptr::eq(src_l.as_ptr(), src_r.as_ptr()) && src_l.len() == src_r.len();

        Self::process_channel_frame(
            src_l,
            start,
            end,
            self.loop_mode,
            self.analysis_pos,
            analysis_hop,
            self.pitch_ratio,
            self.first_frame,
            &mut self.prev_ana_phase_l,
            &mut self.prev_syn_phase_l,
            &mut self.fft_re,
            &mut self.fft_im,
            &mut self.mag_buf,
            &mut self.ana_phase_buf,
            &mut self.syn_phase_buf,
            &mut self.peak_indices,
            &mut self.ola_l,
        );

        if same_channel {
            self.ola_r.copy_from_slice(&self.ola_l);
            self.prev_ana_phase_r
                .copy_from_slice(&self.prev_ana_phase_l);
            self.prev_syn_phase_r
                .copy_from_slice(&self.prev_syn_phase_l);
        } else {
            Self::process_channel_frame(
                src_r,
                start,
                end,
                self.loop_mode,
                self.analysis_pos,
                analysis_hop,
                self.pitch_ratio,
                self.first_frame,
                &mut self.prev_ana_phase_r,
                &mut self.prev_syn_phase_r,
                &mut self.fft_re,
                &mut self.fft_im,
                &mut self.mag_buf,
                &mut self.ana_phase_buf,
                &mut self.syn_phase_buf,
                &mut self.peak_indices,
                &mut self.ola_r,
            );
        }

        self.first_frame = false;
        self.analysis_pos += analysis_hop as f64;
        if self.loop_mode {
            if self.analysis_pos >= end_f || self.analysis_pos < start_f {
                let rel = self.analysis_pos - start_f;
                let wrapped = rel - floor_f64(rel / region_len_f) * region_len_f;
                self.analysis_pos = start_f + wrapped;
            }
        } else if self.analysis_pos >= end_f {
            self.active = false;
        }

        self.out_read_idx = 0;
        self.out_avail = PVOC_SYNTH_HOP;
        true
    }

    /// Render `BLOCK_FRAMES` stereo frames from `(src_l, src_r)` into `(out_l, out_r)`.
    pub fn process_block(
        &mut self,
        src_l: &[f32],
        src_r: &[f32],
        out_l: &mut [f32; BLOCK_FRAMES],
        out_r: &mut [f32; BLOCK_FRAMES],
    ) -> usize {
        out_l.fill(0.0);
        out_r.fill(0.0);
        let len = src_l.len().min(src_r.len());
        if len == 0 || (!self.active && self.out_avail == 0) {
            return 0;
        }

        let mut written = 0usize;
        while written < BLOCK_FRAMES {
            if self.out_avail == 0 && !self.synthesize_next_hop(src_l, src_r) {
                break;
            }
            let take = (BLOCK_FRAMES - written).min(self.out_avail);
            for k in 0..take {
                out_l[written + k] = scrub_f32(self.ola_l[self.out_read_idx + k]);
                out_r[written + k] = scrub_f32(self.ola_r[self.out_read_idx + k]);
            }
            self.out_read_idx += take;
            self.out_avail -= take;
            written += take;
        }

        let _ = scrub_stereo_block(out_l, out_r);
        written
    }

    /// Render `BLOCK_FRAMES` mono frames from `src` into `out`.
    pub fn process_mono_block(&mut self, src: &[f32], out: &mut [f32; BLOCK_FRAMES]) -> usize {
        let mut dummy_r = [0.0_f32; BLOCK_FRAMES];
        self.process_block(src, src, out, &mut dummy_r)
    }
}

impl Default for PvocStretcher {
    fn default() -> Self {
        Self::new()
    }
}

// ============================================================================
// 3. ScratchScrubber (Bidirectional Touch Strip Vinyl Scrubber w/ Inertia)
// ============================================================================

/// Clean-room `#![no_std]` bidirectional Touch Strip vinyl/turntable scrubber with
/// smooth platter inertia and clickless 16-sample equal-power direction-reversal crossfade.
#[derive(Copy, Clone, Debug)]
pub struct ScratchScrubber {
    sample_rate: f32,
    start_frame: usize,
    end_frame: usize,
    loop_mode: bool,
    pos: f64,
    velocity: f64,
    target_velocity: f64,
    platter_speed: f64,
    inertia: f32,
    vel_coeff: f32,
    touch_active: bool,
    last_touch_norm: f32,
    prev_sign: i8,
    dir_xfade_rem: u8,
    xfade_hold_l: f32,
    xfade_hold_r: f32,
    last_out_l: f32,
    last_out_r: f32,
    aa_lp_l: f32,
    aa_lp_r: f32,
}

impl ScratchScrubber {
    pub fn new(sample_rate: f32) -> Self {
        let sr = if sample_rate >= 1_000.0 && sample_rate.is_finite() {
            sample_rate
        } else {
            SAMPLE_RATE_F32
        };
        let mut s = Self {
            sample_rate: sr,
            start_frame: 0,
            end_frame: 0,
            loop_mode: true,
            pos: 0.0,
            velocity: 1.0,
            target_velocity: 1.0,
            platter_speed: 1.0,
            inertia: 0.45,
            vel_coeff: 0.01,
            touch_active: false,
            last_touch_norm: 0.0,
            prev_sign: 1,
            dir_xfade_rem: 0,
            xfade_hold_l: 0.0,
            xfade_hold_r: 0.0,
            last_out_l: 0.0,
            last_out_r: 0.0,
            aa_lp_l: 0.0,
            aa_lp_r: 0.0,
        };
        s.update_inertia_coeff();
        s
    }

    pub fn new_44k1() -> Self {
        Self::new(SAMPLE_RATE_F32)
    }

    /// Bind scrubber to sample region `[start, end)` and place playhead at `start`.
    pub fn set_region(&mut self, start: usize, end: usize, loop_mode: bool) {
        self.start_frame = start;
        self.end_frame = end;
        self.loop_mode = loop_mode;
        self.pos = start as f64;
    }

    /// Set platter inertia in `[0.0..=1.0]` (`0.0` = instant response, `1.0` = heavy vinyl slipmat).
    pub fn set_inertia(&mut self, inertia: f32) {
        self.inertia = clamp_f32(inertia, 0.0, 1.0);
        self.update_inertia_coeff();
    }

    /// Set nominal playback speed restored on finger release (`-4.0..=+4.0`, default `+1.0`).
    pub fn set_platter_speed(&mut self, speed: f64) {
        self.platter_speed = if speed.is_finite() {
            speed.clamp(-4.0, 4.0)
        } else {
            1.0
        };
        if !self.touch_active {
            self.target_velocity = self.platter_speed;
        }
    }

    /// Set target scratch velocity directly (`-8.0..=+8.0`).
    pub fn set_velocity(&mut self, velocity: f64) {
        self.target_velocity = if velocity.is_finite() {
            velocity.clamp(-8.0, 8.0)
        } else {
            0.0
        };
    }

    /// Touch Strip finger down at normalized position `norm_pos` (`0.0..=1.0`): grabs platter.
    pub fn touch_down(&mut self, norm_pos: f32) {
        self.touch_active = true;
        self.last_touch_norm = clamp_f32(norm_pos, 0.0, 1.0);
        self.target_velocity = 0.0;
    }

    /// Touch Strip finger move to `norm_pos` (`0.0..=1.0`) over `dt_samples` audio samples.
    pub fn touch_move(&mut self, norm_pos: f32, dt_samples: f32) {
        let p = clamp_f32(norm_pos, 0.0, 1.0);
        let dt = clamp_f32(dt_samples, 1.0, self.sample_rate);
        if !self.touch_active {
            self.touch_down(p);
            return;
        }
        let delta_norm = p - self.last_touch_norm;
        self.last_touch_norm = p;
        let region_len = self.end_frame.saturating_sub(self.start_frame).max(1) as f32;
        // Map full strip sweep to 1 full region (or 1.5 s max scratch throw) for natural vinyl feel.
        let throw_samples = region_len.min(self.sample_rate * 1.5);
        let raw_vel = ((delta_norm * throw_samples) / dt) as f64;
        self.target_velocity = raw_vel.clamp(-8.0, 8.0);
    }

    /// Touch Strip finger release: smoothly accelerates back to `platter_speed` via inertia.
    pub fn touch_release(&mut self) {
        self.touch_active = false;
        self.target_velocity = self.platter_speed;
    }

    #[inline]
    pub const fn pos(&self) -> f64 {
        self.pos
    }

    #[inline]
    pub const fn velocity(&self) -> f64 {
        self.velocity
    }

    #[inline]
    pub const fn is_touch_active(&self) -> bool {
        self.touch_active
    }

    pub fn reset(&mut self) {
        self.pos = self.start_frame as f64;
        self.velocity = self.platter_speed;
        self.target_velocity = self.platter_speed;
        self.touch_active = false;
        self.last_touch_norm = 0.0;
        self.prev_sign = if self.platter_speed >= 0.0 { 1 } else { -1 };
        self.dir_xfade_rem = 0;
        self.xfade_hold_l = 0.0;
        self.xfade_hold_r = 0.0;
        self.last_out_l = 0.0;
        self.last_out_r = 0.0;
        self.aa_lp_l = 0.0;
        self.aa_lp_r = 0.0;
    }

    fn update_inertia_coeff(&mut self) {
        // Inertia 0.0 -> 200 Hz (snappy ~0.8 ms); Inertia 1.0 -> 4 Hz (heavy ~40 ms spin-up)
        let cutoff = 200.0 - self.inertia * 196.0;
        self.vel_coeff = one_pole_coeff(cutoff, self.sample_rate);
    }

    /// Render `BLOCK_FRAMES` stereo scrubbed samples from `(src_l, src_r)` into `(out_l, out_r)`.
    pub fn process_block(
        &mut self,
        src_l: &[f32],
        src_r: &[f32],
        out_l: &mut [f32; BLOCK_FRAMES],
        out_r: &mut [f32; BLOCK_FRAMES],
    ) {
        let len = src_l.len().min(src_r.len());
        if len == 0 {
            out_l.fill(0.0);
            out_r.fill(0.0);
            return;
        }
        if self.end_frame <= self.start_frame {
            out_l.fill(0.0);
            out_r.fill(0.0);
            return;
        }
        let start = self.start_frame.min(len - 1);
        let end = self.end_frame.min(len);
        if end <= start {
            out_l.fill(0.0);
            out_r.fill(0.0);
            return;
        }
        let start_f = start as f64;
        let end_f = end as f64;
        let region_len_f = (end - start).max(1) as f64;
        let coeff = self.vel_coeff as f64;

        for i in 0..BLOCK_FRAMES {
            // Smooth platter velocity with inertia.
            self.velocity += coeff * (self.target_velocity - self.velocity);
            if !self.velocity.is_finite() {
                self.velocity = 0.0;
            }
            let speed_abs = if self.velocity < 0.0 {
                -self.velocity
            } else {
                self.velocity
            };

            // Detect direction reversal -> arm 16-sample equal-power anti-click crossfade.
            let new_sign: i8 = if self.velocity > 1.0e-4 {
                1
            } else if self.velocity < -1.0e-4 {
                -1
            } else {
                self.prev_sign
            };
            if new_sign != self.prev_sign {
                self.prev_sign = new_sign;
                self.dir_xfade_rem = SCRATCH_DIR_XFADE_FRAMES as u8;
                self.xfade_hold_l = self.last_out_l;
                self.xfade_hold_r = self.last_out_r;
            }

            // Smooth mute near zero velocity (dead silent stopped vinyl, zero DC click).
            let speed_gain = clamp_f32((speed_abs as f32) * 20.0, 0.0, 1.0);

            let raw_l = hermite_at_region(src_l, start, end, self.pos, self.loop_mode) * speed_gain;
            let raw_r = hermite_at_region(src_r, start, end, self.pos, self.loop_mode) * speed_gain;

            // Gentle velocity-proportional anti-aliasing LP when scrubbing faster than 1.2x.
            let (filt_l, filt_r) = if speed_abs > 1.2 {
                let aa_hz =
                    ((self.sample_rate * 0.45) / (speed_abs as f32)).clamp(1_200.0, 20_000.0);
                let c = one_pole_coeff(aa_hz, self.sample_rate);
                self.aa_lp_l = scrub_f32(self.aa_lp_l + c * (raw_l - self.aa_lp_l));
                self.aa_lp_r = scrub_f32(self.aa_lp_r + c * (raw_r - self.aa_lp_r));
                (self.aa_lp_l, self.aa_lp_r)
            } else {
                self.aa_lp_l = raw_l;
                self.aa_lp_r = raw_r;
                (raw_l, raw_r)
            };

            // Apply 16-sample equal-power crossfade across direction reversals.
            let (final_l, final_r) = if self.dir_xfade_rem > 0 {
                let done = (SCRATCH_DIR_XFADE_FRAMES as u8).saturating_sub(self.dir_xfade_rem);
                let t = ((done as f32) + 1.0) / (SCRATCH_DIR_XFADE_FRAMES as f32);
                let (g_old, g_new) = equal_power_gains(t);
                self.dir_xfade_rem -= 1;
                (
                    scrub_f32(self.xfade_hold_l * g_old + filt_l * g_new),
                    scrub_f32(self.xfade_hold_r * g_old + filt_r * g_new),
                )
            } else {
                (filt_l, filt_r)
            };

            self.last_out_l = final_l;
            self.last_out_r = final_r;
            out_l[i] = final_l;
            out_r[i] = final_r;

            // Advance playhead and wrap/clamp within region.
            self.pos += self.velocity;
            if self.loop_mode {
                if self.pos < start_f || self.pos >= end_f {
                    let rel = self.pos - start_f;
                    let wrapped = rel - floor_f64(rel / region_len_f) * region_len_f;
                    self.pos = start_f + wrapped;
                }
            } else if self.pos < start_f {
                self.pos = start_f;
            } else if self.pos >= end_f {
                self.pos = (end - 1) as f64;
            }
        }

        let _ = scrub_non_finite_block(out_l);
        let _ = scrub_non_finite_block(out_r);
    }
}

impl Default for ScratchScrubber {
    fn default() -> Self {
        Self::new_44k1()
    }
}
