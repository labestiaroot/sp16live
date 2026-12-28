//! Real-time DSP Budget Governor (`PRD §3.2`, Chaos Domain 1).
//!
//! Tracks EMA DSP load (`0.0..=1.0`) against the `64`-frame @ `44,100 Hz`
//! period deadline (`1,451.25 us`) with deterministic state transitions:
//! - `< 80%`: `Nominal`
//! - `>= 80%`: `Warn`
//! - `>= 85%`: `Guard` (graceful tail/voice shedding + heavy FX allocation block)
//! - Hysteresis back to `Nominal` strictly below `75%`.

use sp16_dsp::{BLOCK_FRAMES, SAMPLE_RATE_F32};

/// Exact DSP block deadline in microseconds (`64 / 44_100 s = 1,451.2472 us`).
pub const BLOCK_BUDGET_US: f32 = (BLOCK_FRAMES as f32) * 1_000_000.0 / SAMPLE_RATE_F32;

/// EMA warning threshold (`80%` of period budget).
pub const GOVERNOR_WARN_THRESHOLD: f32 = 0.80;

/// EMA guard / shedding threshold (`85%` of period budget).
pub const GOVERNOR_GUARD_THRESHOLD: f32 = 0.85;

// B4P1-11 centralized DSP thresholds.
/// DSP warn threshold (`85%` of period budget).
pub const DSP_WARN_THRESHOLD: f32 = 0.85;
/// Idle sleep DBFS floor (`-90.0 dBFS`).
pub const IDLE_SLEEP_DBFS: f32 = -90.0;
/// Idle hard silence DBFS floor (`-120.0 dBFS`).
pub const IDLE_HARD_SILENCE_DBFS: f32 = -120.0;
/// Idle sleep hold blocks (`64` blocks @ 64-frame / 44.1kHz).
pub const IDLE_SLEEP_HOLD_BLOCKS: u32 = 64;
/// Denormal flush epsilon (`1.0e-20`).
pub const DENORMAL_FLUSH_EPS: f32 = 1.0e-20;

/// Hysteresis recovery threshold back to `Nominal` (`< 75%`).
pub const GOVERNOR_NOMINAL_RECOVERY_THRESHOLD: f32 = 0.75;

/// Default EMA smoothing factor (`alpha = 0.20`, ~5-block response).
pub const DEFAULT_EMA_ALPHA: f32 = 0.20;

/// Operating state of [`DspBudgetGovernor`].
#[repr(u8)]
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum BudgetGovernorState {
    #[default]
    Nominal = 0,
    Warn = 1,
    Guard = 2,
}

impl BudgetGovernorState {
    #[inline]
    pub const fn is_guard(self) -> bool {
        matches!(self, Self::Guard)
    }

    #[inline]
    pub const fn is_warn_or_above(self) -> bool {
        matches!(self, Self::Warn | Self::Guard)
    }
}

/// Deterministic real-time DSP utilization tracker and graceful load-shedding governor.
#[derive(Copy, Clone, Debug)]
pub struct DspBudgetGovernor {
    budget_us: f32,
    alpha: f32,
    ema_load: f32,
    peak_load: f32,
    state: BudgetGovernorState,
    xrun_count: u32,
    shed_events: u64,
    samples_observed: u64,
}

impl DspBudgetGovernor {
    /// Construct a governor for the canonical `64 / 44,100 Hz` (`1,451.25 us`) block deadline.
    pub const fn new() -> Self {
        Self {
            budget_us: BLOCK_BUDGET_US,
            alpha: DEFAULT_EMA_ALPHA,
            ema_load: 0.0,
            peak_load: 0.0,
            state: BudgetGovernorState::Nominal,
            xrun_count: 0,
            shed_events: 0,
            samples_observed: 0,
        }
    }

    /// Construct with an explicit EMA smoothing coefficient `alpha` clamped into `(0.0, 1.0]`.
    pub fn with_alpha(alpha: f32) -> Self {
        let clean_alpha = if alpha.is_finite() && alpha > 0.0 {
            alpha.min(1.0)
        } else {
            DEFAULT_EMA_ALPHA
        };
        Self {
            alpha: clean_alpha,
            ..Self::new()
        }
    }

    /// Reset EMA load, state, peak load, and counters back to idle `Nominal`.
    pub fn reset(&mut self) {
        self.ema_load = 0.0;
        self.peak_load = 0.0;
        self.state = BudgetGovernorState::Nominal;
        self.xrun_count = 0;
        self.shed_events = 0;
        self.samples_observed = 0;
    }

    /// Observe one completed block's execution time in microseconds and return the updated state.
    pub fn observe_block_us(&mut self, elapsed_us: f32) -> BudgetGovernorState {
        let clean_us = if elapsed_us.is_finite() && elapsed_us >= 0.0 {
            elapsed_us
        } else {
            0.0
        };

        if clean_us > self.budget_us {
            self.xrun_count = self.xrun_count.saturating_add(1);
        }

        let raw_ratio = (clean_us / self.budget_us).clamp(0.0, 1.0);
        self.observe_load_ratio(raw_ratio)
    }

    /// Directly feed a normalized DSP load ratio in `[0.0, 1.0]` into the EMA and state machine.
    pub fn observe_load_ratio(&mut self, ratio: f32) -> BudgetGovernorState {
        let clamped = if ratio.is_finite() {
            ratio.clamp(0.0, 1.0)
        } else {
            0.0
        };

        self.ema_load = if self.samples_observed == 0 {
            clamped
        } else {
            (self.alpha * clamped + (1.0 - self.alpha) * self.ema_load).clamp(0.0, 1.0)
        };
        if clamped > self.peak_load {
            self.peak_load = clamped;
        }
        self.samples_observed = self.samples_observed.saturating_add(1);

        self.state = match self.state {
            BudgetGovernorState::Nominal => {
                if self.ema_load >= GOVERNOR_GUARD_THRESHOLD {
                    BudgetGovernorState::Guard
                } else if self.ema_load >= GOVERNOR_WARN_THRESHOLD {
                    BudgetGovernorState::Warn
                } else {
                    BudgetGovernorState::Nominal
                }
            }
            BudgetGovernorState::Warn => {
                if self.ema_load >= GOVERNOR_GUARD_THRESHOLD {
                    BudgetGovernorState::Guard
                } else if self.ema_load < GOVERNOR_NOMINAL_RECOVERY_THRESHOLD {
                    BudgetGovernorState::Nominal
                } else {
                    BudgetGovernorState::Warn
                }
            }
            BudgetGovernorState::Guard => {
                if self.ema_load < GOVERNOR_NOMINAL_RECOVERY_THRESHOLD {
                    BudgetGovernorState::Nominal
                } else if self.ema_load < GOVERNOR_WARN_THRESHOLD {
                    BudgetGovernorState::Warn
                } else {
                    BudgetGovernorState::Guard
                }
            }
        };

        self.state
    }

    /// Record that the audio engine shed a low-priority voice or sleeping tail while in `Guard`.
    #[inline]
    pub fn record_shed_event(&mut self) {
        self.shed_events = self.shed_events.saturating_add(1);
    }

    /// Current EMA load ratio in `0.0..=1.0`.
    #[inline]
    pub const fn ema_load(&self) -> f32 {
        self.ema_load
    }

    /// Current EMA load expressed as a percentage `0.0..=100.0`.
    #[inline]
    pub fn dsp_load_pct(&self) -> f32 {
        self.ema_load * 100.0
    }

    /// Highest single-block load ratio observed (`0.0..=1.0`).
    #[inline]
    pub const fn peak_load(&self) -> f32 {
        self.peak_load
    }

    #[inline]
    pub const fn state(&self) -> BudgetGovernorState {
        self.state
    }

    /// Returns `true` when the engine should gracefully shed a low-priority tail/voice.
    #[inline]
    pub const fn should_shed(&self) -> bool {
        matches!(self.state, BudgetGovernorState::Guard)
    }

    /// Returns `false` in `Guard` state (`>= 85%`) to block allocating new heavy FX slots.
    #[inline]
    pub const fn allows_new_heavy_fx(&self) -> bool {
        !matches!(self.state, BudgetGovernorState::Guard)
    }

    #[inline]
    pub const fn xrun_count(&self) -> u32 {
        self.xrun_count
    }

    #[inline]
    pub const fn shed_events(&self) -> u64 {
        self.shed_events
    }

    #[inline]
    pub const fn budget_us(&self) -> f32 {
        self.budget_us
    }
}

impl Default for DspBudgetGovernor {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod governor_tests {
    use super::*;

    #[test]
    fn dsp_warn_threshold_is_0_85() {
        assert_eq!(DSP_WARN_THRESHOLD, 0.85);
    }

    #[test]
    fn idle_sleep_dbfs_is_neg_90() {
        assert_eq!(IDLE_SLEEP_DBFS, -90.0);
    }

    #[test]
    fn idle_hard_silence_dbfs_is_neg_120() {
        assert_eq!(IDLE_HARD_SILENCE_DBFS, -120.0);
    }

    #[test]
    fn idle_sleep_hold_blocks_is_64() {
        assert_eq!(IDLE_SLEEP_HOLD_BLOCKS, 64);
    }

    #[test]
    fn denormal_flush_eps_is_1_e20() {
        assert_eq!(DENORMAL_FLUSH_EPS, 1.0e-20);
    }
}
