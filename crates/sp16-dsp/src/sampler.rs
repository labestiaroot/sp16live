//! High-quality zero-allocation `#![no_std]` sampler voice (`HermiteSamplerVoice`)
//! supporting:
//! - Unity fast-copy path (`ratio == 1.0`, integer phase)
//! - Block-level ARMv7 NEON 4-point cubic Hermite (`Hermite4`) and 16-tap Kaiser
//!   windowed sinc (`Sinc16`) resampling (eliminating per-sample FFI crossings)
//! - Independent `loop_start` + **64-frame equal-power loop-seam crossfade**
//! - `OneShot`, `Loop`, `Reverse`, `ReverseLoop`, and `PingPong` playback modes
//! - `trigger_region(start, end, loop_start, mode, pitch, vel)` for 64-slice playback
//! - 16-sample anti-click voice-steal ramp (`fade_out_16`).

use sp16_core::{RackId, TrackId};

use crate::math::{
    abs_f32, clamp_f32, equal_power_gains, floor_f64, scrub_f32, scrub_non_finite_block,
    semitones_to_ratio,
};
use crate::neon_ffi;
use crate::BLOCK_FRAMES;

/// Voice-steal anti-click linear ramp duration (`16` samples).
pub const VOICE_STEAL_FADE_SAMPLES: usize = 16;

/// Equal-power loop-seam crossfade span (`64` frames).
pub const LOOP_SEAM_XFADE_FRAMES: usize = 64;

/// Playback direction and loop wrap mode for [`HermiteSamplerVoice`].
#[repr(u8)]
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum PlaybackMode {
    #[default]
    OneShot = 0,
    Loop = 1,
    Reverse = 2,
    ReverseLoop = 3,
    PingPong = 4,
}

/// Resampling interpolation quality mode for [`HermiteSamplerVoice`].
#[repr(u8)]
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum SamplerQuality {
    #[default]
    Hermite4 = 0,
    Sinc16 = 1,
}

/// Ownership metadata binding a voice to its `16x16` grid `(RackId, TrackId)` cell.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub struct VoiceOwner {
    pub rack: RackId,
    pub track: TrackId,
}

impl VoiceOwner {
    #[inline]
    pub const fn new(rack: RackId, track: TrackId) -> Self {
        Self { rack, track }
    }
}

/// Zero-allocation `#![no_std]` sample playback voice with unity fast-copy,
/// block-level NEON Hermite4 & 16-tap Kaiser Sinc16 resampling, independent
/// `loop_start`, 64-frame equal-power loop-seam crossfade, `ReverseLoop`, and `PingPong`.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct HermiteSamplerVoice {
    owner: VoiceOwner,
    active: bool,
    mode: PlaybackMode,
    quality: SamplerQuality,
    phase: f64,
    start_frame: usize,
    end_frame: usize,
    loop_start: usize,
    ping_pong_forward: bool,
    pitch_semitones: f32,
    fine_cents: f32,
    ratio: f64,
    gain: f32,
    fade_out_16_rem: u8,
}

impl HermiteSamplerVoice {
    /// Create an inactive voice bound to `(RackId::ZERO, TrackId::ZERO)`.
    pub const fn new() -> Self {
        Self {
            owner: VoiceOwner {
                rack: RackId::ZERO,
                track: TrackId::ZERO,
            },
            active: false,
            mode: PlaybackMode::OneShot,
            quality: SamplerQuality::Hermite4,
            phase: 0.0,
            start_frame: 0,
            end_frame: 0,
            loop_start: 0,
            ping_pong_forward: true,
            pitch_semitones: 0.0,
            fine_cents: 0.0,
            ratio: 1.0,
            gain: 1.0,
            fade_out_16_rem: 0,
        }
    }

    #[inline]
    pub const fn owner(&self) -> VoiceOwner {
        self.owner
    }

    #[inline]
    pub fn set_owner(&mut self, rack: RackId, track: TrackId) {
        self.owner = VoiceOwner::new(rack, track);
    }

    #[inline]
    pub const fn is_active(&self) -> bool {
        self.active
    }

    #[inline]
    pub const fn is_fading_out(&self) -> bool {
        self.fade_out_16_rem > 0
    }

    #[inline]
    pub const fn mode(&self) -> PlaybackMode {
        self.mode
    }

    #[inline]
    pub const fn quality(&self) -> SamplerQuality {
        self.quality
    }

    #[inline]
    pub fn set_quality(&mut self, quality: SamplerQuality) {
        self.quality = quality;
    }

    #[inline]
    pub const fn phase(&self) -> f64 {
        self.phase
    }

    #[inline]
    pub const fn pitch_ratio(&self) -> f64 {
        self.ratio
    }

    #[inline]
    pub const fn gain(&self) -> f32 {
        self.gain
    }

    #[inline]
    pub const fn start_frame(&self) -> usize {
        self.start_frame
    }

    #[inline]
    pub const fn end_frame(&self) -> usize {
        self.end_frame
    }

    #[inline]
    pub const fn loop_start(&self) -> usize {
        self.loop_start
    }

    /// Set independent loop-start frame, clamped into `[start_frame, end_frame - 1]`.
    #[inline]
    pub fn set_loop_start(&mut self, loop_start: usize) {
        let max_ls = self.end_frame.saturating_sub(1).max(self.start_frame);
        self.loop_start = loop_start.clamp(self.start_frame, max_ls);
    }

    /// Trigger full-sample playback from `0..sample_len` in `mode` with `gain`,
    /// preserving any previously configured pitch/ratio.
    pub fn trigger(&mut self, sample_len: usize, mode: PlaybackMode, gain: f32) {
        if sample_len == 0 {
            self.stop();
            return;
        }
        self.start_frame = 0;
        self.end_frame = sample_len;
        self.loop_start = 0;
        self.mode = mode;
        self.gain = clamp_f32(gain, 0.0, 2.0);
        self.fade_out_16_rem = 0;
        self.active = true;
        self.ping_pong_forward = true;
        self.phase = match mode {
            PlaybackMode::OneShot | PlaybackMode::Loop | PlaybackMode::PingPong => 0.0,
            PlaybackMode::Reverse | PlaybackMode::ReverseLoop => (sample_len - 1) as f64,
        };
    }

    /// Trigger 64-slice / region playback over `[start, end)` with independent `loop_start`,
    /// `mode`, `pitch` (semitones `-48..=+48`), and velocity gain `vel` (`0.0..=2.0`).
    pub fn trigger_region(
        &mut self,
        start: usize,
        end: usize,
        loop_start: usize,
        mode: PlaybackMode,
        pitch: f32,
        vel: f32,
    ) {
        if end == 0 || start >= end {
            self.stop();
            return;
        }
        let s = start;
        let e = end;
        let ls = loop_start.clamp(s, e - 1);
        self.start_frame = s;
        self.end_frame = e;
        self.loop_start = ls;
        self.mode = mode;
        self.set_pitch(pitch, 0.0);
        self.gain = clamp_f32(vel, 0.0, 2.0);
        self.fade_out_16_rem = 0;
        self.active = true;
        self.ping_pong_forward = true;
        self.phase = match mode {
            PlaybackMode::OneShot | PlaybackMode::Loop | PlaybackMode::PingPong => s as f64,
            PlaybackMode::Reverse | PlaybackMode::ReverseLoop => (e - 1) as f64,
        };
    }

    /// Set pitch shift in semitones (`-48..=+48`) and fine cents (`-100..=+100`).
    #[inline]
    pub fn set_pitch(&mut self, semitones: f32, fine_cents: f32) {
        self.pitch_semitones = clamp_f32(semitones, -48.0, 48.0);
        self.fine_cents = clamp_f32(fine_cents, -100.0, 100.0);
        self.ratio = semitones_to_ratio(self.pitch_semitones, self.fine_cents);
    }

    /// Set playback phase increment ratio directly, clamped to `[0.01, 16.0]`.
    #[inline]
    pub fn set_ratio(&mut self, ratio: f64) {
        if ratio.is_finite() {
            self.ratio = ratio.clamp(0.01, 16.0);
        } else {
            self.ratio = 1.0;
        }
    }

    /// Set voice amplitude gain in `[0.0, 2.0]`.
    #[inline]
    pub fn set_gain(&mut self, gain: f32) {
        self.gain = clamp_f32(gain, 0.0, 2.0);
    }

    /// Arm the 16-sample anti-click voice-steal ramp down to `0.0` and deactivate.
    #[inline]
    pub fn fade_out_16(&mut self) {
        if self.active && self.fade_out_16_rem == 0 {
            self.fade_out_16_rem = VOICE_STEAL_FADE_SAMPLES as u8;
        }
    }

    /// Immediately silence and deactivate the voice.
    #[inline]
    pub fn stop(&mut self) {
        self.active = false;
        self.fade_out_16_rem = 0;
    }

    #[inline]
    fn effective_bounds(&self, sample_len: usize) -> (usize, usize, usize) {
        let start = self.start_frame.min(sample_len - 1);
        let end = self.end_frame.clamp(start + 1, sample_len);
        let loop_start = self.loop_start.clamp(start, end - 1);
        (start, end, loop_start)
    }

    #[inline]
    fn sample_region_clamped(sample: &[f32], start: usize, end: usize, idx: isize) -> f32 {
        let lo = start as isize;
        let hi = (end - 1) as isize;
        let clamped = if idx < lo {
            lo
        } else if idx > hi {
            hi
        } else {
            idx
        };
        scrub_f32(sample[clamped as usize])
    }

    #[inline]
    fn sample_region_wrapped(sample: &[f32], start: usize, end: usize, idx: isize) -> f32 {
        let len = (end - start) as isize;
        if len <= 1 {
            return scrub_f32(sample[start]);
        }
        let rel = (idx - (start as isize)).rem_euclid(len);
        scrub_f32(sample[start + (rel as usize)])
    }

    /// Evaluate a single interpolated sample at `pos` inside `[lo, hi)` using the active quality.
    #[inline]
    fn eval_at(&self, sample: &[f32], lo: usize, hi: usize, pos: f64, wrap: bool) -> f32 {
        let base = floor_f64(pos);
        let i1 = base as isize;
        let frac = (pos - base) as f32;

        // Fast path for exact integer phase.
        if abs_f32(frac) < 1.0e-7 {
            return if wrap {
                Self::sample_region_wrapped(sample, lo, hi, i1)
            } else {
                Self::sample_region_clamped(sample, lo, hi, i1)
            };
        }

        match self.quality {
            SamplerQuality::Hermite4 => {
                let (y0, y1, y2, y3) = if wrap {
                    (
                        Self::sample_region_wrapped(sample, lo, hi, i1 - 1),
                        Self::sample_region_wrapped(sample, lo, hi, i1),
                        Self::sample_region_wrapped(sample, lo, hi, i1 + 1),
                        Self::sample_region_wrapped(sample, lo, hi, i1 + 2),
                    )
                } else {
                    (
                        Self::sample_region_clamped(sample, lo, hi, i1 - 1),
                        Self::sample_region_clamped(sample, lo, hi, i1),
                        Self::sample_region_clamped(sample, lo, hi, i1 + 1),
                        Self::sample_region_clamped(sample, lo, hi, i1 + 2),
                    )
                };
                neon_ffi::hermite_interp_f32(y0, y1, y2, y3, frac)
            }
            SamplerQuality::Sinc16 => {
                if hi <= lo {
                    return 0.0;
                }
                let mut single = [0.0_f32; 1];
                if wrap {
                    // Gather the 16-tap window with loop-periodic indexing so sinc16
                    // crosses the loop boundary exactly like Hermite4.
                    let mut tap_buf = [0.0_f32; 16];
                    for (k, slot) in tap_buf.iter_mut().enumerate() {
                        *slot = Self::sample_region_wrapped(sample, lo, hi, i1 - 7 + (k as isize));
                    }
                    let rel_pos = 7.0 + (frac as f64);
                    let _ =
                        neon_ffi::resample_sinc16_block_f32(&tap_buf, &mut single, rel_pos, 0.0);
                } else {
                    let slice = &sample[lo..hi];
                    let rel_pos =
                        (pos - (lo as f64)).clamp(0.0, (slice.len().saturating_sub(1)) as f64);
                    let _ = neon_ffi::resample_sinc16_block_f32(slice, &mut single, rel_pos, 0.0);
                }
                scrub_f32(single[0])
            }
        }
    }

    #[inline]
    fn is_unity_aligned(&self) -> bool {
        let ratio_err = self.ratio - 1.0;
        if ratio_err > 1.0e-9 || ratio_err < -1.0e-9 {
            return false;
        }
        let frac = self.phase - floor_f64(self.phase);
        frac < 1.0e-7 || frac > (1.0 - 1.0e-7)
    }

    /// Render a single mono sample and advance phase; returns `None` when inactive.
    #[inline]
    pub fn next_sample(&mut self, sample: &[f32]) -> Option<f32> {
        if !self.active || sample.is_empty() {
            self.active = false;
            return None;
        }

        let (start, end, loop_start) = self.effective_bounds(sample.len());
        let loop_len = end - loop_start;
        let xfade_len = if loop_len >= 4 {
            LOOP_SEAM_XFADE_FRAMES.min(loop_len / 2)
        } else {
            0
        };

        let start_f = start as f64;
        let end_f = end as f64;
        let loop_start_f = loop_start as f64;
        let loop_len_f = loop_len as f64;
        let xfade_f = xfade_len as f64;

        if !self.phase.is_finite() {
            self.stop();
            return None;
        }

        // Normalize / validate phase bounds before reading.
        match self.mode {
            PlaybackMode::OneShot | PlaybackMode::Reverse => {
                if self.phase < start_f || self.phase >= end_f {
                    self.stop();
                    return None;
                }
            }
            PlaybackMode::Loop => {
                if self.phase < start_f {
                    self.phase = start_f;
                } else if self.phase >= end_f {
                    let rel = self.phase - loop_start_f;
                    let wrapped = rel - floor_f64(rel / loop_len_f) * loop_len_f;
                    self.phase = loop_start_f + wrapped;
                }
            }
            PlaybackMode::ReverseLoop => {
                if self.phase >= end_f {
                    self.phase = (end - 1) as f64;
                } else if self.phase < loop_start_f {
                    let under = loop_start_f - self.phase;
                    let wrapped = under - floor_f64(under / loop_len_f) * loop_len_f;
                    self.phase = (end_f - wrapped).clamp(loop_start_f, (end - 1) as f64);
                }
            }
            PlaybackMode::PingPong => {
                if loop_len <= 1 {
                    self.phase = loop_start_f;
                } else if self.phase < start_f {
                    self.phase = start_f;
                    self.ping_pong_forward = true;
                } else if self.phase >= end_f {
                    self.phase = (end - 1) as f64;
                    self.ping_pong_forward = false;
                }
            }
        }

        // Interpolate sample with 64-frame equal-power loop-seam crossfade when looping.
        let interp = match self.mode {
            PlaybackMode::Loop if xfade_len > 0 && self.phase >= (end_f - xfade_f) => {
                let offset = self.phase - (end_f - xfade_f);
                let t = clamp_f32((offset / xfade_f) as f32, 0.0, 1.0);
                let (g_out, g_in) = equal_power_gains(t);
                let tail = self.eval_at(sample, start, end, self.phase, false);
                let head_pos = if loop_start >= start.saturating_add(xfade_len) {
                    ((loop_start - xfade_len) as f64) + offset
                } else {
                    loop_start_f + offset
                };
                let head = self.eval_at(sample, start, end, head_pos, false);
                scrub_f32(tail * g_out + head * g_in)
            }
            PlaybackMode::ReverseLoop if xfade_len > 0 && self.phase < (loop_start_f + xfade_f) => {
                let offset = (loop_start_f + xfade_f) - self.phase;
                let t = clamp_f32((offset / xfade_f) as f32, 0.0, 1.0);
                let (g_out, g_in) = equal_power_gains(t);
                let tail = self.eval_at(sample, loop_start, end, self.phase, false);
                let head_pos = (end_f - offset).clamp(loop_start_f, (end - 1) as f64);
                let head = self.eval_at(sample, loop_start, end, head_pos, false);
                scrub_f32(tail * g_out + head * g_in)
            }
            PlaybackMode::Loop if self.phase < loop_start_f => {
                self.eval_at(sample, start, end, self.phase, false)
            }
            PlaybackMode::Loop | PlaybackMode::ReverseLoop => {
                self.eval_at(sample, loop_start, end, self.phase, true)
            }
            PlaybackMode::OneShot | PlaybackMode::Reverse | PlaybackMode::PingPong => {
                self.eval_at(sample, start, end, self.phase, false)
            }
        };

        // Apply voice gain and optional 16-sample anti-click voice-steal ramp.
        let mut amp = self.gain;
        if self.fade_out_16_rem > 0 {
            let step_level =
                ((self.fade_out_16_rem - 1) as f32) / (VOICE_STEAL_FADE_SAMPLES as f32);
            amp *= step_level;
            self.fade_out_16_rem -= 1;
            if self.fade_out_16_rem == 0 {
                self.active = false;
            }
        }

        // Advance phase according to playback mode.
        if self.active {
            match self.mode {
                PlaybackMode::OneShot => {
                    self.phase += self.ratio;
                    if self.phase >= end_f {
                        self.active = false;
                    }
                }
                PlaybackMode::Loop => {
                    let mut next = self.phase + self.ratio;
                    if next >= end_f {
                        let overshoot = next - end_f;
                        let wrap_base =
                            if xfade_len > 0 && loop_start < start.saturating_add(xfade_len) {
                                loop_start_f + xfade_f
                            } else {
                                loop_start_f
                            };
                        let wrap_span = (end_f - wrap_base).max(1.0);
                        next =
                            wrap_base + (overshoot - floor_f64(overshoot / wrap_span) * wrap_span);
                    }
                    self.phase = next;
                }
                PlaybackMode::Reverse => {
                    self.phase -= self.ratio;
                    if self.phase < start_f {
                        self.active = false;
                    }
                }
                PlaybackMode::ReverseLoop => {
                    let mut next = self.phase - self.ratio;
                    if next < loop_start_f {
                        let overshoot = loop_start_f - next;
                        let wrap_top = if xfade_len > 0 {
                            end_f - xfade_f
                        } else {
                            end_f
                        };
                        let wrap_span = (wrap_top - loop_start_f).max(1.0);
                        let rem = overshoot - floor_f64(overshoot / wrap_span) * wrap_span;
                        next = (wrap_top - rem).clamp(loop_start_f, (end - 1) as f64);
                    }
                    self.phase = next;
                }
                PlaybackMode::PingPong => {
                    if loop_len <= 1 {
                        self.phase = loop_start_f;
                    } else if self.ping_pong_forward {
                        let next = self.phase + self.ratio;
                        let max_f = (end - 1) as f64;
                        if next >= max_f {
                            let over = next - max_f;
                            self.ping_pong_forward = false;
                            self.phase = (max_f - over).max(loop_start_f);
                        } else {
                            self.phase = next;
                        }
                    } else {
                        let next = self.phase - self.ratio;
                        if next <= loop_start_f {
                            let over = loop_start_f - next;
                            self.ping_pong_forward = true;
                            self.phase = (loop_start_f + over).min((end - 1) as f64);
                        } else {
                            self.phase = next;
                        }
                    }
                }
            }
        }

        Some(scrub_f32(interp * amp))
    }

    /// Check if an entire `BLOCK_FRAMES` chunk can run via the zero-FFI-overhead
    /// contiguous fast path (unity copy or block NEON Hermite4/Sinc16).
    /// Returns `Some(signed_ratio)` if safe without boundary wrap/seam/fade crossings.
    #[inline]
    fn block_fast_path_ratio(&self, sample_len: usize) -> Option<(usize, usize, f64)> {
        if !self.active || self.fade_out_16_rem > 0 || sample_len == 0 || !self.phase.is_finite() {
            return None;
        }
        let (start, end, loop_start) = self.effective_bounds(sample_len);
        let loop_len = end - loop_start;
        let xfade_len = if loop_len >= 4 {
            LOOP_SEAM_XFADE_FRAMES.min(loop_len / 2)
        } else {
            0
        };
        let signed_ratio = match self.mode {
            PlaybackMode::OneShot | PlaybackMode::Loop => self.ratio,
            PlaybackMode::Reverse | PlaybackMode::ReverseLoop => -self.ratio,
            PlaybackMode::PingPong => {
                if self.ping_pong_forward {
                    self.ratio
                } else {
                    -self.ratio
                }
            }
        };

        let last_pos = self.phase + signed_ratio * ((BLOCK_FRAMES - 1) as f64);
        let next_pos = self.phase + signed_ratio * (BLOCK_FRAMES as f64);

        let (safe_lo, safe_hi) = match self.mode {
            PlaybackMode::OneShot => (start as f64, (end as f64) - 1.0e-6),
            PlaybackMode::Reverse => (start as f64, (end as f64) - 1.0e-6),
            PlaybackMode::Loop => (start as f64, ((end - xfade_len) as f64) - 1.0e-6),
            PlaybackMode::ReverseLoop => ((loop_start + xfade_len) as f64, (end as f64) - 1.0e-6),
            PlaybackMode::PingPong => (
                if self.ping_pong_forward {
                    start
                } else {
                    loop_start
                } as f64,
                ((end - 1) as f64) - 1.0e-6,
            ),
        };

        if self.phase >= safe_lo
            && self.phase <= safe_hi
            && last_pos >= safe_lo
            && last_pos <= safe_hi
            && next_pos >= safe_lo
            && next_pos <= safe_hi
        {
            Some((start, end, signed_ratio))
        } else {
            None
        }
    }

    /// Render a 64-sample mono block overwriting `out` (zero-filling any post-end tail).
    /// Returns the number of active frames rendered.
    pub fn render_block(&mut self, sample: &[f32], out: &mut [f32; BLOCK_FRAMES]) -> usize {
        if !self.active || sample.is_empty() {
            self.active = false;
            out.fill(0.0);
            return 0;
        }

        // Contiguous block fast paths: unity fast-copy OR single block NEON Hermite4/Sinc16 FFI!
        if let Some((start, end, signed_ratio)) = self.block_fast_path_ratio(sample.len()) {
            let gain = self.gain;
            if signed_ratio > 0.0 && self.is_unity_aligned() {
                let idx0 = (floor_f64(self.phase + 0.5) as usize).clamp(start, end - 1);
                if idx0 + BLOCK_FRAMES <= end {
                    let src_win = &sample[idx0..idx0 + BLOCK_FRAMES];
                    for (dst, &s) in out.iter_mut().zip(src_win.iter()) {
                        *dst = scrub_f32(scrub_f32(s) * gain);
                    }
                    self.phase += signed_ratio * (BLOCK_FRAMES as f64);
                    let _ = scrub_non_finite_block(out);
                    return BLOCK_FRAMES;
                }
            }

            let region = &sample[start..end];
            let rel_start = self.phase - (start as f64);
            let (written, rel_end) = match self.quality {
                SamplerQuality::Hermite4 => {
                    neon_ffi::resample_hermite_block_f32(region, out, rel_start, signed_ratio)
                }
                SamplerQuality::Sinc16 => {
                    neon_ffi::resample_sinc16_block_f32(region, out, rel_start, signed_ratio)
                }
            };
            if written == BLOCK_FRAMES {
                if abs_f32(gain - 1.0) > 1.0e-7 {
                    for s in out.iter_mut() {
                        *s = scrub_f32(*s * gain);
                    }
                }
                self.phase = (start as f64) + rel_end;
                let _ = scrub_non_finite_block(out);
                return BLOCK_FRAMES;
            }
        }

        // Sample-accurate fallback for boundaries, loop-seam 64-frame crossfade, and fade_out_16.
        let mut rendered = 0usize;
        for slot in out.iter_mut() {
            if let Some(v) = self.next_sample(sample) {
                *slot = v;
                rendered += 1;
            } else {
                *slot = 0.0;
            }
        }
        let _ = scrub_non_finite_block(out);
        rendered
    }

    /// Render a 64-sample mono block and accumulate (`+=`) into `out`.
    pub fn render_block_add(&mut self, sample: &[f32], out: &mut [f32; BLOCK_FRAMES]) -> usize {
        if !self.active || sample.is_empty() {
            self.active = false;
            return 0;
        }

        let mut tmp = [0.0_f32; BLOCK_FRAMES];
        let rendered = self.render_block(sample, &mut tmp);
        if rendered > 0 {
            neon_ffi::mix_add_gain_f32(&mut out[..rendered], &tmp[..rendered], 1.0);
        }
        let _ = scrub_non_finite_block(out);
        rendered
    }

    /// Render stereo sample slices and accumulate into `(out_l, out_r)` with `(pan_l, pan_r)` gains.
    pub fn render_block_stereo_add(
        &mut self,
        sample_l: &[f32],
        sample_r: &[f32],
        out_l: &mut [f32; BLOCK_FRAMES],
        out_r: &mut [f32; BLOCK_FRAMES],
        pan_l: f32,
        pan_r: f32,
    ) -> usize {
        let gl = clamp_f32(pan_l, 0.0, 2.0);
        let gr = clamp_f32(pan_r, 0.0, 2.0);
        let len = sample_l.len().min(sample_r.len());
        if len == 0 || !self.active {
            return 0;
        }

        // Snapshot voice state so L and R render at identical phase, direction, and fade state.
        let saved = *self;
        let mut tmp_l = [0.0_f32; BLOCK_FRAMES];
        let mut tmp_r = [0.0_f32; BLOCK_FRAMES];

        let rendered_l = self.render_block(&sample_l[..len], &mut tmp_l);
        let after = *self;

        *self = saved;
        let _ = self.render_block(&sample_r[..len], &mut tmp_r);
        *self = after;

        if rendered_l > 0 {
            neon_ffi::mix_add_gain_f32(&mut out_l[..rendered_l], &tmp_l[..rendered_l], gl);
            neon_ffi::mix_add_gain_f32(&mut out_r[..rendered_l], &tmp_r[..rendered_l], gr);
        }
        let _ = scrub_non_finite_block(out_l);
        let _ = scrub_non_finite_block(out_r);
        rendered_l
    }
}

impl Default for HermiteSamplerVoice {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ping_pong_block_fast_path_matches_scalar_and_bounces_at_loop_start() {
        let mut sample = [0.0_f32; 2000];
        for (i, s) in sample.iter_mut().enumerate() {
            let tri = ((i % 257) as f32 / 128.5) - 1.0;
            *s = (tri * 0.7) + ((i as f32) / 2000.0) * 0.25;
        }

        for ratio in [1.0_f64, 1.37_f64] {
            let mut v_block = HermiteSamplerVoice::new();
            let mut v_scalar = HermiteSamplerVoice::new();
            v_block.trigger_region(0, 2000, 1000, PlaybackMode::PingPong, 0.0, 1.0);
            v_scalar.trigger_region(0, 2000, 1000, PlaybackMode::PingPong, 0.0, 1.0);
            v_block.set_ratio(ratio);
            v_scalar.set_ratio(ratio);

            let mut entered_loop = false;
            let mut saw_reverse = false;
            let mut saw_bounce_back_forward = false;

            for blk in 0..90 {
                let mut block_out = [0.0_f32; BLOCK_FRAMES];
                let rendered = v_block.render_block(&sample, &mut block_out);
                assert_eq!(rendered, BLOCK_FRAMES, "ratio={ratio} blk={blk}");

                let mut scalar_out = [0.0_f32; BLOCK_FRAMES];
                for slot in &mut scalar_out {
                    let s = v_scalar.next_sample(&sample);
                    assert!(s.is_some(), "ratio={ratio} blk={blk} scalar ended early");
                    *slot = s.unwrap_or(0.0);
                }

                for i in 0..BLOCK_FRAMES {
                    let diff = (block_out[i] - scalar_out[i]).abs();
                    assert!(
                        diff <= 1.0e-5,
                        "ratio={ratio} blk={blk} frame={i}: block={} scalar={} diff={diff}",
                        block_out[i],
                        scalar_out[i]
                    );
                }

                assert!(
                    (v_block.phase() - v_scalar.phase()).abs() <= 1.0e-6,
                    "ratio={ratio} blk={blk}: phase mismatch block={} scalar={}",
                    v_block.phase(),
                    v_scalar.phase()
                );
                assert_eq!(
                    v_block.ping_pong_forward, v_scalar.ping_pong_forward,
                    "ratio={ratio} blk={blk}: direction mismatch"
                );

                if v_block.phase() >= 1000.0 {
                    entered_loop = true;
                }
                if entered_loop {
                    assert!(
                        v_block.phase() >= 1000.0 - 1.0e-6,
                        "ratio={ratio} blk={blk}: phase {} crossed below loop_start=1000",
                        v_block.phase()
                    );
                    if !v_block.ping_pong_forward {
                        saw_reverse = true;
                    } else if saw_reverse {
                        saw_bounce_back_forward = true;
                    }
                }
            }

            assert!(entered_loop, "ratio={ratio}: never entered loop");
            assert!(saw_reverse, "ratio={ratio}: never reversed at end");
            assert!(
                saw_bounce_back_forward,
                "ratio={ratio}: never bounced back forward at loop_start"
            );
        }
    }

    #[test]
    fn loop_attack_region_uses_start_region_and_wraps_to_loop_start() {
        let mut sample = [0.0_f32; 64];
        for (i, s) in sample.iter_mut().enumerate() {
            *s = (i as f32) * 0.5 + 0.25;
        }

        let mut scalar = HermiteSamplerVoice::new();
        scalar.trigger_region(0, 64, 40, PlaybackMode::Loop, 0.0, 1.0);
        for i in 0..40 {
            let out = scalar.next_sample(&sample);
            assert!(out.is_some());
            let v = out.unwrap_or(f32::NAN);
            assert!(
                (v - sample[i]).abs() <= 1.0e-5,
                "attack frame {i}: got {v}, expected {}",
                sample[i]
            );
        }

        let mut block = HermiteSamplerVoice::new();
        block.trigger_region(0, 64, 40, PlaybackMode::Loop, 0.0, 1.0);
        let mut block_out = [0.0_f32; BLOCK_FRAMES];
        let rendered = block.render_block(&sample, &mut block_out);
        assert_eq!(rendered, BLOCK_FRAMES);
        for i in 0..40 {
            assert!(
                (block_out[i] - sample[i]).abs() <= 1.0e-5,
                "block attack frame {i}: got {}, expected {}",
                block_out[i],
                sample[i]
            );
        }

        let mut wrap_scalar = HermiteSamplerVoice::new();
        wrap_scalar.trigger_region(0, 64, 40, PlaybackMode::Loop, 0.0, 1.0);
        for _ in 0..64 {
            let _ = wrap_scalar.next_sample(&sample);
        }
        let wrapped = wrap_scalar.next_sample(&sample);
        assert!(wrapped.is_some());
        let wrapped_v = wrapped.unwrap_or(f32::NAN);
        assert!(
            (wrapped_v - sample[40]).abs() <= 1.0e-5,
            "wrapped frame should be sample[40]={}, got {wrapped_v}",
            sample[40]
        );

        let mut scalar_cmp = HermiteSamplerVoice::new();
        scalar_cmp.trigger_region(0, 64, 40, PlaybackMode::Loop, 0.0, 1.0);
        let mut block_cmp = HermiteSamplerVoice::new();
        block_cmp.trigger_region(0, 64, 40, PlaybackMode::Loop, 0.0, 1.0);
        for blk in 0..6 {
            let mut bout = [0.0_f32; BLOCK_FRAMES];
            let n = block_cmp.render_block(&sample, &mut bout);
            assert_eq!(n, BLOCK_FRAMES);
            for (i, &bv) in bout.iter().enumerate() {
                let sv = scalar_cmp.next_sample(&sample);
                assert!(sv.is_some());
                let sv = sv.unwrap_or(f32::NAN);
                assert!(
                    (bv - sv).abs() <= 1.0e-5,
                    "blk {blk} frame {i}: block={bv} scalar={sv}"
                );
            }
            assert!((block_cmp.phase() - scalar_cmp.phase()).abs() <= 1.0e-6);
            if blk == 0 {
                assert!(
                    (block_cmp.phase() - 40.0).abs() <= 1.0e-6,
                    "after first block phase should wrap to loop_start=40, got {}",
                    block_cmp.phase()
                );
            }
        }
    }

    #[test]
    fn loop_xfade_never_reads_before_sliced_start() -> Result<(), &'static str> {
        let mut sample = [9.0_f32; 256];
        let start = 80usize;
        let end = 192usize;
        let loop_start = 128usize;
        let mut i = start;
        while i < end {
            sample[i] = (i as f32) * 0.001;
            i += 1;
        }

        let mut voice = HermiteSamplerVoice::new();
        voice.trigger_region(start, end, loop_start, PlaybackMode::Loop, 0.0, 1.0);

        let mut seen_xfade_window = false;
        let mut leaked = false;
        let mut stopped = false;
        let mut n = 0usize;
        while n < 512 {
            let out = match voice.next_sample(&sample) {
                Some(v) => v,
                None => {
                    stopped = true;
                    break;
                }
            };
            let phase = voice.phase();
            if (128.0..140.0).contains(&phase) {
                seen_xfade_window = true;
                if out.abs() > 0.25 {
                    leaked = true;
                }
            }
            n += 1;
        }
        if stopped || !seen_xfade_window || leaked {
            return Err("loop xfade read out of slice or missed window");
        }
        Ok(())
    }

    #[test]
    fn reverse_loop_xfade_never_reads_past_sliced_end() -> Result<(), &'static str> {
        let mut sample = [7.0_f32; 256];
        let start = 40usize;
        let end = 160usize;
        let loop_start = 80usize;
        let mut i = start;
        while i < end {
            sample[i] = -((i as f32) * 0.001);
            i += 1;
        }

        let mut voice = HermiteSamplerVoice::new();
        voice.trigger_region(start, end, loop_start, PlaybackMode::ReverseLoop, 0.0, 1.0);

        let mut seen_xfade_window = false;
        let mut leaked = false;
        let mut stopped = false;
        let mut n = 0usize;
        while n < 512 {
            let out = match voice.next_sample(&sample) {
                Some(v) => v,
                None => {
                    stopped = true;
                    break;
                }
            };
            let phase = voice.phase();
            if (80.0..92.0).contains(&phase) {
                seen_xfade_window = true;
                if out.abs() > 0.25 {
                    leaked = true;
                }
            }
            n += 1;
        }
        if stopped || !seen_xfade_window || leaked {
            return Err("reverse loop xfade read out of slice or missed window");
        }
        Ok(())
    }

    #[test]
    fn sliced_loop_wrap_skips_replayed_crossfade_preroll() {
        let sample = [0.25_f32; 4000];
        let mut voice = HermiteSamplerVoice::new();
        voice.trigger_region(1000, 2000, 1000, PlaybackMode::Loop, 0.0, 1.0);

        for _ in 0..999 {
            assert!(voice.next_sample(&sample).is_some());
        }
        assert!(
            (voice.phase() - 1999.0).abs() <= 1.0e-6,
            "pre-wrap phase={}",
            voice.phase()
        );
        assert!(voice.next_sample(&sample).is_some());
        assert!(
            (voice.phase() - 1064.0).abs() <= 1.0e-6,
            "sliced wrap replay phase={}",
            voice.phase()
        );
        assert!(voice.next_sample(&sample).is_some());
        assert!(
            (voice.phase() - 1065.0).abs() <= 1.0e-6,
            "post-wrap phase={}",
            voice.phase()
        );
    }

    #[test]
    fn sliced_reverse_loop_wrap_starts_below_crossfade_tail() {
        let sample = [0.25_f32; 4000];
        let mut voice = HermiteSamplerVoice::new();
        voice.trigger_region(1000, 2000, 1000, PlaybackMode::ReverseLoop, 0.0, 1.0);

        for _ in 0..999 {
            assert!(voice.next_sample(&sample).is_some());
        }
        assert!(
            (voice.phase() - 1000.0).abs() <= 1.0e-6,
            "pre-wrap phase={}",
            voice.phase()
        );
        assert!(voice.next_sample(&sample).is_some());
        assert!(
            (voice.phase() - 1935.0).abs() <= 1.0e-6,
            "sliced reverse wrap phase={}",
            voice.phase()
        );
        assert!(voice.next_sample(&sample).is_some());
        assert!(
            (voice.phase() - 1934.0).abs() <= 1.0e-6,
            "post-wrap phase={}",
            voice.phase()
        );
    }
}
