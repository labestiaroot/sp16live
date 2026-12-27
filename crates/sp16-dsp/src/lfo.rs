//! Upgraded 8-shape Bipolar Low-Frequency Oscillator (`Lfo`) supporting:
//! - 8 waveforms: `Sine`, `Triangle` (`TRI`), `Saw` (`SAW_UP`), `SawDown`, `Square`,
//!   `SampleHold` (`RANDOM_SH`), `Pulse25`, and `Pulse12_5`
//! - Tempo sync (`beats_per_cycle` @ `bpm` in `20..=300 BPM`)
//! - `Free`, `Trigger`, and `OneShot` playback modes
//! - `50 Hz` one-pole anti-zipper output smoothing
//! - Strictly `#![no_std]`, zero heap allocation, IEEE-754 NaN/Inf/subnormal scrubbed.

use crate::math::{
    clamp_f32, floor_f32, one_pole_coeff, scrub_f32, scrub_non_finite_block, sin_f32, TAU,
};
use crate::{BLOCK_FRAMES, SAMPLE_RATE_F32};

/// Minimum LFO frequency (`0.05 Hz`).
pub const LFO_MIN_RATE_HZ: f32 = 0.05;
/// Maximum LFO frequency (`32.0 Hz`).
pub const LFO_MAX_RATE_HZ: f32 = 32.0;
/// Default LFO anti-zipper output smoothing cutoff (`50.0 Hz`).
pub const LFO_DEFAULT_SMOOTH_HZ: f32 = 50.0;

const DEFAULT_SH_SEED: u32 = 0x5161_337D;

/// 8 waveform shapes for [`Lfo`].
#[repr(u8)]
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum LfoShape {
    #[default]
    Sine = 0,
    Triangle = 1,
    /// Rising sawtooth (`-1.0 -> +1.0`, alias `LfoShape::SAW_UP`).
    Saw = 2,
    Square = 3,
    /// Deterministic PRNG Sample-and-Hold (alias `LfoShape::RANDOM_SH`).
    SampleHold = 4,
    /// Falling sawtooth (`+1.0 -> -1.0`).
    SawDown = 5,
    /// 25% duty cycle pulse (`+1.0` for `phase < 0.25`, `-1.0` otherwise).
    Pulse25 = 6,
    /// 12.5% duty cycle pulse (`+1.0` for `phase < 0.125`, `-1.0` otherwise).
    Pulse12_5 = 7,
}

impl LfoShape {
    /// Canonical shorthand alias for [`LfoShape::Triangle`].
    pub const TRI: Self = Self::Triangle;
    /// Canonical shorthand alias for rising sawtooth ([`LfoShape::Saw`]).
    pub const SAW_UP: Self = Self::Saw;
    /// Canonical shorthand alias for deterministic Sample-and-Hold ([`LfoShape::SampleHold`]).
    pub const RANDOM_SH: Self = Self::SampleHold;

    /// All 8 LFO waveform shapes in canonical order.
    pub const ALL: [Self; 8] = [
        Self::Sine,
        Self::Triangle,
        Self::Saw,
        Self::SawDown,
        Self::Square,
        Self::SampleHold,
        Self::Pulse25,
        Self::Pulse12_5,
    ];
}

/// Trigger and lifecycle mode for [`Lfo`].
#[repr(u8)]
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum LfoMode {
    /// Free-running continuous oscillation.
    #[default]
    Free = 0,
    /// Resets phase to `0.0` on [`Lfo::trigger`], then oscillates continuously.
    Trigger = 1,
    /// Resets phase to `0.0` on [`Lfo::trigger`], runs one cycle, then holds final sample.
    OneShot = 2,
}

/// Bipolar `[-1.0, 1.0]` 8-shape Low-Frequency Oscillator with tempo sync,
/// `Free`/`Trigger`/`OneShot` modes, and 50 Hz anti-zipper smoothing.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Lfo {
    sample_rate: f32,
    shape: LfoShape,
    mode: LfoMode,
    rate_hz: f32,
    tempo_sync: bool,
    bpm: f32,
    beats_per_cycle: f32,
    phase: f32,
    phase_inc: f32,
    prng_state: u32,
    held_value: f32,
    smooth_enabled: bool,
    smooth_hz: f32,
    smooth_coeff: f32,
    smooth_state: f32,
    finished: bool,
    last_value: f32,
}

impl Lfo {
    /// Construct a new Sine LFO at `1.0 Hz` for `sample_rate` Hz with 50 Hz smoothing.
    pub fn new(sample_rate: f32) -> Self {
        let sr = if sample_rate >= 1.0 && sample_rate.is_finite() {
            sample_rate
        } else {
            SAMPLE_RATE_F32
        };
        let mut lfo = Self {
            sample_rate: sr,
            shape: LfoShape::Sine,
            mode: LfoMode::Free,
            rate_hz: 1.0,
            tempo_sync: false,
            bpm: 120.0,
            beats_per_cycle: 1.0,
            phase: 0.0,
            phase_inc: 1.0 / sr,
            prng_state: DEFAULT_SH_SEED,
            held_value: 0.0,
            smooth_enabled: true,
            smooth_hz: LFO_DEFAULT_SMOOTH_HZ,
            smooth_coeff: one_pole_coeff(LFO_DEFAULT_SMOOTH_HZ, sr),
            smooth_state: 0.0,
            finished: false,
            last_value: 0.0,
        };
        lfo.held_value = lfo.next_prng_bipolar();
        lfo.smooth_state = lfo.eval_raw(0.0);
        lfo.last_value = lfo.smooth_state;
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

    #[inline]
    pub fn set_mode(&mut self, mode: LfoMode) {
        self.mode = mode;
        if mode != LfoMode::OneShot {
            self.finished = false;
        }
    }

    #[inline]
    pub const fn mode(&self) -> LfoMode {
        self.mode
    }

    #[inline]
    pub const fn is_finished(&self) -> bool {
        self.finished
    }

    /// Configure `50 Hz` (or custom `1..=2000 Hz`) output smoothing filter.
    #[inline]
    pub fn set_smoothing_hz(&mut self, hz: f32) {
        self.smooth_hz = clamp_f32(hz, 1.0, 2_000.0);
        self.smooth_coeff = one_pole_coeff(self.smooth_hz, self.sample_rate);
    }

    #[inline]
    pub fn set_smoothing_enabled(&mut self, enabled: bool) {
        self.smooth_enabled = enabled;
        if enabled {
            self.smooth_state = self.eval_raw(self.phase);
        }
    }

    #[inline]
    pub const fn smoothing_hz(&self) -> f32 {
        self.smooth_hz
    }

    #[inline]
    pub const fn smoothing_enabled(&self) -> bool {
        self.smooth_enabled
    }

    /// Set LFO frequency in Hz, strictly clamped to `[0.05, 32.0]` (disables tempo sync).
    #[inline]
    pub fn set_rate_hz(&mut self, rate_hz: f32) {
        self.tempo_sync = false;
        self.rate_hz = clamp_f32(rate_hz, LFO_MIN_RATE_HZ, LFO_MAX_RATE_HZ);
        self.phase_inc = scrub_f32(self.rate_hz / self.sample_rate);
    }

    /// Configure tempo-synced oscillation (`beats_per_cycle` in `[0.0625..=32.0]`, `bpm` in `[20..=300]`).
    #[inline]
    pub fn set_tempo_sync(&mut self, enabled: bool, bpm: f32, beats_per_cycle: f32) {
        self.tempo_sync = enabled;
        self.bpm = clamp_f32(bpm, 20.0, 300.0);
        self.beats_per_cycle = clamp_f32(beats_per_cycle, 0.0625, 32.0);
        self.recompute_phase_inc();
    }

    /// Update tempo BPM when tempo sync is active.
    #[inline]
    pub fn set_bpm(&mut self, bpm: f32) {
        self.bpm = clamp_f32(bpm, 20.0, 300.0);
        if self.tempo_sync {
            self.recompute_phase_inc();
        }
    }

    #[inline]
    pub const fn tempo_sync_enabled(&self) -> bool {
        self.tempo_sync
    }

    #[inline]
    fn recompute_phase_inc(&mut self) {
        if self.tempo_sync {
            let hz = (self.bpm / 60.0) / self.beats_per_cycle;
            self.rate_hz = clamp_f32(hz, LFO_MIN_RATE_HZ, LFO_MAX_RATE_HZ);
        }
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

    /// Most recently generated LFO sample value in `[-1.0, 1.0]`.
    #[inline]
    pub const fn last_value(&self) -> f32 {
        self.last_value
    }

    /// Retrigger the LFO from phase `0.0` (used by `Trigger` and `OneShot` modes).
    ///
    /// In [`LfoMode::Free`], phase continues uninterrupted (no-op).
    #[inline]
    pub fn trigger(&mut self) {
        if self.mode == LfoMode::Free {
            return;
        }
        self.phase = 0.0;
        self.finished = false;
        self.held_value = self.next_prng_bipolar();
        self.smooth_state = self.eval_raw(0.0);
        self.last_value = self.smooth_state;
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
        self.finished = false;
        self.smooth_state = self.eval_raw(self.phase);
        self.last_value = self.smooth_state;
    }

    /// Reset phase to `0.0` and restore deterministic Sample-and-Hold PRNG seed.
    pub fn reset(&mut self) {
        self.phase = 0.0;
        self.finished = false;
        self.prng_state = DEFAULT_SH_SEED;
        self.held_value = self.next_prng_bipolar();
        self.smooth_state = self.eval_raw(0.0);
        self.last_value = self.smooth_state;
    }

    /// Seed the deterministic Sample-and-Hold generator (zero seeds map to default seed).
    #[inline]
    pub fn set_seed(&mut self, seed: u32) {
        self.prng_state = if seed == 0 { DEFAULT_SH_SEED } else { seed };
        self.held_value = self.next_prng_bipolar();
        self.smooth_state = self.eval_raw(self.phase);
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
        let unit = ((x >> 8) as f32) * (1.0 / 16_777_215.0);
        clamp_f32((unit * 2.0) - 1.0, -1.0, 1.0)
    }

    #[inline]
    fn eval_raw(&self, p: f32) -> f32 {
        match self.shape {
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
            LfoShape::SawDown => 1.0 - (2.0 * p),
            LfoShape::Square => {
                if p < 0.5 {
                    1.0
                } else {
                    -1.0
                }
            }
            LfoShape::SampleHold => self.held_value,
            LfoShape::Pulse25 => {
                if p < 0.25 {
                    1.0
                } else {
                    -1.0
                }
            }
            LfoShape::Pulse12_5 => {
                if p < 0.125 {
                    1.0
                } else {
                    -1.0
                }
            }
        }
    }

    /// Advance one sample and return the bipolar value in `[-1.0, 1.0]`.
    #[inline]
    pub fn next_sample(&mut self) -> f32 {
        let raw = self.eval_raw(self.phase);
        let out = if self.smooth_enabled {
            self.smooth_state =
                scrub_f32(self.smooth_state + self.smooth_coeff * (raw - self.smooth_state));
            clamp_f32(self.smooth_state, -1.0, 1.0)
        } else {
            clamp_f32(raw, -1.0, 1.0)
        };
        self.last_value = out;

        if !self.finished {
            let mut next_p = self.phase + self.phase_inc;
            if next_p >= 1.0 {
                if self.mode == LfoMode::OneShot {
                    self.phase = 0.999_999;
                    self.finished = true;
                } else {
                    next_p -= floor_f32(next_p);
                    self.held_value = self.next_prng_bipolar();
                    self.phase = if next_p < 0.0 || next_p >= 1.0 {
                        0.0
                    } else {
                        next_p
                    };
                }
            } else {
                self.phase = if next_p < 0.0 { 0.0 } else { next_p };
            }
        }

        out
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
