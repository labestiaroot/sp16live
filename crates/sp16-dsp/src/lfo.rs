//! Bipolar Low-Frequency Oscillator (`Lfo`) supporting Sine, Triangle, Saw, Square,
//! and deterministic Sample-and-Hold (`#![no_std]`, zero alloc).

use crate::math::{clamp_f32, floor_f32, scrub_f32, scrub_non_finite_block, sin_f32, TAU};
use crate::{BLOCK_FRAMES, SAMPLE_RATE_F32};

/// Minimum LFO frequency (`0.05 Hz`).
pub const LFO_MIN_RATE_HZ: f32 = 0.05;
/// Maximum LFO frequency (`32.0 Hz`).
pub const LFO_MAX_RATE_HZ: f32 = 32.0;

const DEFAULT_SH_SEED: u32 = 0x5161_337D;

/// Waveform shape for [`Lfo`].
#[repr(u8)]
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum LfoShape {
    #[default]
    Sine = 0,
    Triangle = 1,
    Saw = 2,
    Square = 3,
    SampleHold = 4,
}

/// Bipolar `[-1.0, 1.0]` Low-Frequency Oscillator with phase sync and clamped rate `[0.05..=32.0 Hz]`.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Lfo {
    sample_rate: f32,
    shape: LfoShape,
    rate_hz: f32,
    phase: f32,
    phase_inc: f32,
    prng_state: u32,
    held_value: f32,
}

impl Lfo {
    /// Construct a new Sine LFO at `1.0 Hz` for `sample_rate` Hz.
    pub fn new(sample_rate: f32) -> Self {
        let sr = if sample_rate >= 1.0 && sample_rate.is_finite() {
            sample_rate
        } else {
            SAMPLE_RATE_F32
        };
        let mut lfo = Self {
            sample_rate: sr,
            shape: LfoShape::Sine,
            rate_hz: 1.0,
            phase: 0.0,
            phase_inc: 1.0 / sr,
            prng_state: DEFAULT_SH_SEED,
            held_value: 0.0,
        };
        lfo.held_value = lfo.next_prng_bipolar();
        lfo
    }

    /// Construct with the canonical SP-16 sample rate (`44100 Hz`).
    pub fn new_44k1() -> Self {
        Self::new(SAMPLE_RATE_F32)
    }

    #[inline]
    pub fn set_shape(&mut self, shape: LfoShape) {
        self.shape = shape;
    }

    /// Set LFO frequency in Hz, strictly clamped to `[0.05, 32.0]`.
    #[inline]
    pub fn set_rate_hz(&mut self, rate_hz: f32) {
        self.rate_hz = clamp_f32(rate_hz, LFO_MIN_RATE_HZ, LFO_MAX_RATE_HZ);
        self.phase_inc = scrub_f32(self.rate_hz / self.sample_rate);
    }

    #[inline]
    pub const fn shape(&self) -> LfoShape {
        self.shape
    }

    #[inline]
    pub const fn rate_hz(&self) -> f32 {
        self.rate_hz
    }

    /// Current normalized phase in `[0.0, 1.0)`.
    #[inline]
    pub const fn phase(&self) -> f32 {
        self.phase
    }

    /// Hard-sync LFO phase into `[0.0, 1.0)` (wraps out-of-range values cleanly, scrubs NaN to `0.0`).
    #[inline]
    pub fn sync_phase(&mut self, phase: f32) {
        let p = scrub_f32(phase);
        let wrapped = p - floor_f32(p);
        self.phase = if wrapped >= 1.0 || wrapped < 0.0 {
            0.0
        } else {
            wrapped
        };
    }

    /// Reset phase to `0.0` and restore deterministic Sample-and-Hold PRNG seed.
    pub fn reset(&mut self) {
        self.phase = 0.0;
        self.prng_state = DEFAULT_SH_SEED;
        self.held_value = self.next_prng_bipolar();
    }

    /// Seed the deterministic Sample-and-Hold generator (zero seeds map to default seed).
    #[inline]
    pub fn set_seed(&mut self, seed: u32) {
        self.prng_state = if seed == 0 { DEFAULT_SH_SEED } else { seed };
        self.held_value = self.next_prng_bipolar();
    }

    #[inline]
    fn next_prng_bipolar(&mut self) -> f32 {
        let mut x = self.prng_state;
        if x == 0 {
            x = DEFAULT_SH_SEED;
        }
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.prng_state = x;
        // Map top 24 bits uniformly to [-1.0, 1.0]
        let unit = ((x >> 8) as f32) * (1.0 / 16_777_215.0);
        clamp_f32((unit * 2.0) - 1.0, -1.0, 1.0)
    }

    /// Advance one sample and return the bipolar value in `[-1.0, 1.0]`.
    #[inline]
    pub fn next_sample(&mut self) -> f32 {
        let p = self.phase;
        let out = match self.shape {
            LfoShape::Sine => sin_f32(TAU * p),
            LfoShape::Triangle => {
                if p < 0.25 {
                    4.0 * p
                } else if p < 0.75 {
                    2.0 - (4.0 * p)
                } else {
                    (4.0 * p) - 4.0
                }
            }
            LfoShape::Saw => (2.0 * p) - 1.0,
            LfoShape::Square => {
                if p < 0.5 {
                    1.0
                } else {
                    -1.0
                }
            }
            LfoShape::SampleHold => self.held_value,
        };

        let mut next_p = p + self.phase_inc;
        if next_p >= 1.0 {
            next_p -= floor_f32(next_p);
            self.held_value = self.next_prng_bipolar();
        }
        self.phase = if next_p < 0.0 || next_p >= 1.0 {
            0.0
        } else {
            next_p
        };

        clamp_f32(out, -1.0, 1.0)
    }

    /// Fill a 64-sample block with consecutive LFO values.
    pub fn fill_block(&mut self, out: &mut [f32; BLOCK_FRAMES]) {
        for sample in out.iter_mut() {
            *sample = self.next_sample();
        }
        let _ = scrub_non_finite_block(out);
    }
}

impl Default for Lfo {
    fn default() -> Self {
        Self::new_44k1()
    }
}
