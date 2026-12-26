//! 4-point cubic Hermite sampler voice (`HermiteSamplerVoice`) with `f64` phase
//! accumulator, OneShot/Loop/Reverse modes, semitone + fine-cent pitch, and
//! 16-sample anti-click voice-steal ramp (`fade_out_16`).

use sp16_core::{RackId, TrackId};

use crate::math::{clamp_f32, floor_f64, scrub_f32, scrub_non_finite_block, semitones_to_ratio};
use crate::neon_ffi;
use crate::BLOCK_FRAMES;

/// Voice-steal anti-click linear ramp duration (`16` samples).
pub const VOICE_STEAL_FADE_SAMPLES: usize = 16;

/// Playback direction and wrap mode for [`HermiteSamplerVoice`].
#[repr(u8)]
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum PlaybackMode {
    #[default]
    OneShot = 0,
    Loop = 1,
    Reverse = 2,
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

/// Zero-allocation `#![no_std]` sample playback voice using 4-point cubic Hermite
/// interpolation (`sp16_neon_hermite_interp_f32`).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct HermiteSamplerVoice {
    owner: VoiceOwner,
    active: bool,
    mode: PlaybackMode,
    phase: f64,
    start_frame: usize,
    end_frame: usize,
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
            phase: 0.0,
            start_frame: 0,
            end_frame: 0,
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

    /// Trigger full-sample playback from `0..sample_len` in `mode` with `gain`.
    pub fn trigger(&mut self, sample_len: usize, mode: PlaybackMode, gain: f32) {
        self.trigger_region(0, sample_len, sample_len, mode, gain);
    }

    /// Trigger playback over a clamped slice region `[start, end)` within `sample_len`.
    pub fn trigger_region(
        &mut self,
        start: usize,
        end: usize,
        sample_len: usize,
        mode: PlaybackMode,
        gain: f32,
    ) {
        if sample_len == 0 {
            self.stop();
            return;
        }
        let s = start.min(sample_len - 1);
        let e = end.clamp(s + 1, sample_len);
        self.start_frame = s;
        self.end_frame = e;
        self.mode = mode;
        self.gain = clamp_f32(gain, 0.0, 2.0);
        self.fade_out_16_rem = 0;
        self.active = true;
        self.phase = match mode {
            PlaybackMode::OneShot | PlaybackMode::Loop => s as f64,
            PlaybackMode::Reverse => (e - 1) as f64,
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

    /// Render a single mono sample and advance phase; returns `None` when inactive.
    #[inline]
    pub fn next_sample(&mut self, sample: &[f32]) -> Option<f32> {
        if !self.active || sample.is_empty() {
            self.active = false;
            return None;
        }

        let start = self.start_frame.min(sample.len() - 1);
        let end = self.end_frame.clamp(start + 1, sample.len());
        let region_len = end - start;
        let start_f = start as f64;
        let end_f = end as f64;

        if !self.phase.is_finite() {
            self.stop();
            return None;
        }

        // Check bounds before reading.
        match self.mode {
            PlaybackMode::OneShot => {
                if self.phase < start_f || self.phase >= end_f {
                    self.stop();
                    return None;
                }
            }
            PlaybackMode::Reverse => {
                if self.phase < start_f || self.phase >= end_f {
                    self.stop();
                    return None;
                }
            }
            PlaybackMode::Loop => {
                let len_f = region_len as f64;
                if self.phase < start_f || self.phase >= end_f {
                    let rel = self.phase - start_f;
                    let wrapped = rel - floor_f64(rel / len_f) * len_f;
                    self.phase = start_f + wrapped;
                }
            }
        }

        let base = floor_f64(self.phase);
        let i1 = base as isize;
        let frac = (self.phase - base) as f32;

        let (y0, y1, y2, y3) = if self.mode == PlaybackMode::Loop {
            (
                Self::sample_region_wrapped(sample, start, end, i1 - 1),
                Self::sample_region_wrapped(sample, start, end, i1),
                Self::sample_region_wrapped(sample, start, end, i1 + 1),
                Self::sample_region_wrapped(sample, start, end, i1 + 2),
            )
        } else {
            (
                Self::sample_region_clamped(sample, start, end, i1 - 1),
                Self::sample_region_clamped(sample, start, end, i1),
                Self::sample_region_clamped(sample, start, end, i1 + 1),
                Self::sample_region_clamped(sample, start, end, i1 + 2),
            )
        };

        let interp = neon_ffi::hermite_interp_f32(y0, y1, y2, y3, frac);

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
                    let len_f = region_len as f64;
                    let mut next = self.phase + self.ratio;
                    if next >= end_f {
                        let rel = next - start_f;
                        next = start_f + (rel - floor_f64(rel / len_f) * len_f);
                    }
                    self.phase = next;
                }
                PlaybackMode::Reverse => {
                    self.phase -= self.ratio;
                    if self.phase < start_f {
                        self.active = false;
                    }
                }
            }
        }

        Some(scrub_f32(interp * amp))
    }

    /// Render a 64-sample mono block overwriting `out` (zero-filling any post-end tail).
    /// Returns the number of active frames rendered.
    pub fn render_block(&mut self, sample: &[f32], out: &mut [f32; BLOCK_FRAMES]) -> usize {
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
        let mut rendered = 0usize;
        for slot in out.iter_mut() {
            if let Some(v) = self.next_sample(sample) {
                *slot = scrub_f32(*slot + v);
                rendered += 1;
            } else {
                break;
            }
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
        let mut rendered = 0usize;
        let len = sample_l.len().min(sample_r.len());
        if len == 0 || !self.active {
            return 0;
        }

        for i in 0..BLOCK_FRAMES {
            if !self.active {
                break;
            }
            // Snapshot state so L and R interpolate at identical fractional phase & fade step.
            let phase_before = self.phase;
            let fade_before = self.fade_out_16_rem;
            let active_before = self.active;

            let Some(vl) = self.next_sample(&sample_l[..len]) else {
                break;
            };

            let phase_after = self.phase;
            let fade_after = self.fade_out_16_rem;
            let active_after = self.active;

            self.phase = phase_before;
            self.fade_out_16_rem = fade_before;
            self.active = active_before;

            let vr = self.next_sample(&sample_r[..len]).unwrap_or(0.0);

            self.phase = phase_after;
            self.fade_out_16_rem = fade_after;
            self.active = active_after;

            out_l[i] = scrub_f32(out_l[i] + vl * gl);
            out_r[i] = scrub_f32(out_r[i] + vr * gr);
            rendered += 1;
        }
        let _ = scrub_non_finite_block(out_l);
        let _ = scrub_non_finite_block(out_r);
        rendered
    }
}

impl Default for HermiteSamplerVoice {
    fn default() -> Self {
        Self::new()
    }
}
