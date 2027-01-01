use sp16_core::StepIdx;

use crate::pattern::{
    clamp_micro_offset, clamp_pitch_semitones, clamp_steps, clamp_velocity, PatternData, StepEvent,
    StepKind, TrigCondition, DEFAULT_STEP_DIV_PPQ, DEFAULT_VELOCITY, MAX_PROBABILITY, MIN_RATCHET,
    PPQ, STEP_TICKS,
};

const fn gcd_u128(mut a: u128, mut b: u128) -> u128 {
    while b != 0 {
        let rem = a % b;
        a = b;
        b = rem;
    }
    if a == 0 {
        1
    } else {
        a
    }
}

pub const MAX_PRE_COUNT_BARS: u8 = 2;

#[inline]
pub const fn clamp_pre_count_bars(bars: u8) -> u8 {
    if bars > MAX_PRE_COUNT_BARS {
        MAX_PRE_COUNT_BARS
    } else {
        bars
    }
}

/// Real-time recording step quantization grid.
#[derive(Copy, Clone, Eq, PartialEq, Debug, Default)]
#[repr(u8)]
pub enum RecordQuantize {
    /// Unquantized micro-timed recording (captures exact `micro_offset_ticks` in `-120..=119`).
    Off = 0,
    /// Quantize to `1/4` notes (`960` ticks).
    Quarter = 1,
    /// Quantize to `1/8` notes (`480` ticks).
    Eighth = 2,
    /// Quantize to `1/16` notes (`240` ticks).
    #[default]
    Sixteenth = 3,
    /// Quantize to `1/32` notes (`120` ticks; odd subdivisions stored via micro-offset on 1/16 grids).
    ThirtySecond = 4,
}

impl RecordQuantize {
    /// Returns quantization grid spacing in PPQ ticks, or `None` for unquantized (`Off`).
    #[inline]
    pub const fn grid_ticks(self) -> Option<i64> {
        match self {
            Self::Off => None,
            Self::Quarter => Some(PPQ as i64),
            Self::Eighth => Some((PPQ / 2) as i64),
            Self::Sixteenth => Some((PPQ / 4) as i64),
            Self::ThirtySecond => Some((PPQ / 8) as i64),
        }
    }

    #[inline]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Off => "OFF",
            Self::Quarter => "1/4",
            Self::Eighth => "1/8",
            Self::Sixteenth => "1/16",
            Self::ThirtySecond => "1/32",
        }
    }
}

/// Live recording transport phase.
#[derive(Copy, Clone, Eq, PartialEq, Debug, Default)]
#[repr(u8)]
pub enum RecPhase {
    #[default]
    Idle = 0,
    PreCount = 1,
    Recording = 2,
}

/// Quantized step placement returned by [`quantize_tick_to_step`].
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct QuantizedStepPos {
    pub step: StepIdx,
    pub micro_offset_ticks: i16,
}

#[inline]
const fn clamp_micro_from_i128(raw: i128) -> i16 {
    if raw > (i16::MAX as i128) {
        clamp_micro_offset(i16::MAX)
    } else if raw < (i16::MIN as i128) {
        clamp_micro_offset(i16::MIN)
    } else {
        clamp_micro_offset(raw as i16)
    }
}

#[inline]
const fn clamp_i16_from_i128(raw: i128) -> i16 {
    if raw > (i16::MAX as i128) {
        i16::MAX
    } else if raw < (i16::MIN as i128) {
        i16::MIN
    } else {
        raw as i16
    }
}

/// Maps an elapsed pattern-relative tick position to `(StepIdx, micro_offset_ticks)` under `quantize`.
pub const fn quantize_tick_to_step(
    rel_ticks: i64,
    length_steps: u8,
    step_div_ppq: i64,
    quantize: RecordQuantize,
) -> QuantizedStepPos {
    let len = clamp_steps(length_steps) as i128;
    let step_div = if step_div_ppq > 0 {
        step_div_ppq as i128
    } else {
        DEFAULT_STEP_DIV_PPQ as i128
    };
    let pat_len = len * step_div;
    let pos = (rel_ticks as i128).rem_euclid(pat_len);

    match quantize.grid_ticks() {
        None => {
            // Unquantized: snap to nearest step and preserve exact signed micro-timing offset.
            let nearest_unwrapped = (pos + (step_div / 2)) / step_div;
            let nominal = nearest_unwrapped * step_div;
            let raw_micro = pos - nominal;
            let wrapped_step = nearest_unwrapped.rem_euclid(len) as u8;
            QuantizedStepPos {
                step: StepIdx::clamped(wrapped_step),
                micro_offset_ticks: clamp_micro_from_i128(raw_micro),
            }
        }
        Some(q) => {
            let q128 = q as i128;
            let mut snapped = (((rel_ticks as i128) + (q128 / 2)).div_euclid(q128)) * q128;
            if snapped >= pat_len || snapped < 0 {
                snapped = snapped.rem_euclid(pat_len);
            }
            let mut step_i = (snapped / step_div).rem_euclid(len);
            let mut rem = snapped - step_i * step_div;
            let half_step_pos = step_div.saturating_sub(1) / 2;
            if rem > half_step_pos {
                step_i = (step_i + 1).rem_euclid(len);
                rem -= step_div;
            }
            let neg_limit = -(step_div / 2);
            let clamped_rem = if rem < neg_limit {
                neg_limit
            } else if rem > half_step_pos {
                half_step_pos
            } else {
                rem
            };
            QuantizedStepPos {
                step: StepIdx::clamped(step_i as u8),
                micro_offset_ticks: clamp_i16_from_i128(clamped_rem),
            }
        }
    }
}

/// Input hit parameters captured from a live pad press or MIDI note-on.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct RecordHitInput {
    pub velocity: u8,
    pub pitch_semitones: i8,
    pub gate_ticks: u16,
}

impl RecordHitInput {
    #[inline]
    pub const fn new(velocity: u8) -> Self {
        Self {
            velocity: clamp_velocity(velocity),
            pitch_semitones: 0,
            gate_ticks: STEP_TICKS as u16,
        }
    }

    #[inline]
    pub const fn with_pitch_and_gate(velocity: u8, pitch_semitones: i8, gate_ticks: u16) -> Self {
        Self {
            velocity: clamp_velocity(velocity),
            pitch_semitones: clamp_pitch_semitones(pitch_semitones),
            gate_ticks: if gate_ticks == 0 {
                STEP_TICKS as u16
            } else {
                gate_ticks
            },
        }
    }
}

impl Default for RecordHitInput {
    #[inline]
    fn default() -> Self {
        Self::new(DEFAULT_VELOCITY)
    }
}

/// Outcome of processing a live pad press through `LiveRecState` / `SequencerGrid`.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct RecordHitOutcome {
    pub wrote_step: Option<StepIdx>,
    pub erased_step: Option<StepIdx>,
    pub started_sequencer: bool,
    pub micro_offset_ticks: i16,
}

impl RecordHitOutcome {
    #[inline]
    pub const fn noop() -> Self {
        Self {
            wrote_step: None,
            erased_step: None,
            started_sequencer: false,
            micro_offset_ticks: 0,
        }
    }
}

/// Pre-count countdown progress returned by [`LiveRecState::advance_precount`].
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct PreCountTickResult {
    pub pre_count_active: bool,
    pub beat_fired: bool,
    pub is_downbeat: bool,
    pub beat_in_bar: u8,
    pub bars_remaining: u8,
    pub recording_started: bool,
}

impl PreCountTickResult {
    #[inline]
    pub const fn idle() -> Self {
        Self {
            pre_count_active: false,
            beat_fired: false,
            is_downbeat: false,
            beat_in_bar: 0,
            bars_remaining: 0,
            recording_started: false,
        }
    }
}

/// Zero-allocation `#![no_std]` live recording, quantize, overdub, hold-ERASE, pre-count,
/// and PAD-STARTS-SEQ controller.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct LiveRecState {
    pub armed: bool,
    pub overdub: bool,
    pub erase_held: bool,
    pub quantize: RecordQuantize,
    pub pre_count_bars: u8,
    pub pad_starts_seq: bool,
    pub phase: RecPhase,
    pub pre_count_elapsed_ticks: u64,
    pub pre_count_total_ticks: u64,
    pub last_erased_step: Option<StepIdx>,
    pre_count_frac_num: u128,
    pre_count_frac_den: u128,
    last_emitted_beat: Option<u64>,
}

impl LiveRecState {
    #[inline]
    pub const fn new() -> Self {
        Self {
            armed: false,
            overdub: true,
            erase_held: false,
            quantize: RecordQuantize::Sixteenth,
            pre_count_bars: 0,
            pad_starts_seq: false,
            phase: RecPhase::Idle,
            pre_count_elapsed_ticks: 0,
            pre_count_total_ticks: 0,
            last_erased_step: None,
            pre_count_frac_num: 0,
            pre_count_frac_den: 1,
            last_emitted_beat: None,
        }
    }

    #[inline]
    pub const fn set_quantize(&mut self, quantize: RecordQuantize) {
        self.quantize = quantize;
    }

    #[inline]
    pub const fn set_overdub(&mut self, overdub: bool) {
        self.overdub = overdub;
    }

    #[inline]
    pub const fn set_erase_held(&mut self, erase_held: bool) {
        self.erase_held = erase_held;
        if !erase_held {
            self.last_erased_step = None;
        }
    }

    #[inline]
    pub const fn set_pre_count_bars(&mut self, bars: u8) {
        self.pre_count_bars = clamp_pre_count_bars(bars);
    }

    #[inline]
    pub const fn set_pad_starts_seq(&mut self, enabled: bool) {
        self.pad_starts_seq = enabled;
    }

    #[inline]
    pub const fn arm(&mut self) {
        self.armed = true;
    }

    #[inline]
    pub const fn disarm(&mut self) {
        self.armed = false;
        self.phase = RecPhase::Idle;
        self.pre_count_elapsed_ticks = 0;
        self.pre_count_total_ticks = 0;
        self.pre_count_frac_num = 0;
        self.pre_count_frac_den = 1;
        self.last_emitted_beat = None;
    }

    /// Starts a live recording session with `0`, `1`, or `2` bars of pre-count countdown.
    pub const fn begin_session(&mut self, bar_length_ticks: u64) {
        self.armed = true;
        let bars = clamp_pre_count_bars(self.pre_count_bars);
        let safe_bar = if bar_length_ticks == 0 {
            (PPQ as u64) * 4
        } else {
            bar_length_ticks
        };
        self.pre_count_frac_num = 0;
        self.pre_count_frac_den = 1;
        self.last_emitted_beat = None;
        if bars == 0 {
            self.phase = RecPhase::Recording;
            self.pre_count_elapsed_ticks = 0;
            self.pre_count_total_ticks = 0;
        } else {
            self.phase = RecPhase::PreCount;
            self.pre_count_elapsed_ticks = 0;
            self.pre_count_total_ticks = (bars as u64).saturating_mul(safe_bar);
        }
    }

    #[inline]
    pub const fn stop_session(&mut self) {
        self.phase = RecPhase::Idle;
        self.pre_count_elapsed_ticks = 0;
        self.pre_count_total_ticks = 0;
        self.pre_count_frac_num = 0;
        self.pre_count_frac_den = 1;
        self.last_emitted_beat = None;
        self.last_erased_step = None;
    }

    #[inline]
    pub const fn is_pre_counting(&self) -> bool {
        matches!(self.phase, RecPhase::PreCount)
            && self.pre_count_elapsed_ticks < self.pre_count_total_ticks
    }

    #[inline]
    pub const fn is_recording_now(&self) -> bool {
        self.armed && matches!(self.phase, RecPhase::Recording)
    }

    #[inline]
    pub const fn pre_count_remaining_ticks(&self) -> u64 {
        if self.is_pre_counting() {
            self.pre_count_total_ticks
                .saturating_sub(self.pre_count_elapsed_ticks)
        } else {
            0
        }
    }

    /// Advances the pre-count bar countdown by `delta_ticks`.
    ///
    /// Emits metronome beat ticks and atomically transitions into `RecPhase::Recording`
    /// once all pre-count bars have elapsed.
    pub const fn advance_precount(
        &mut self,
        delta_ticks: u64,
        bar_length_ticks: u64,
        beat_ticks: u64,
    ) -> PreCountTickResult {
        if !self.is_pre_counting() {
            return PreCountTickResult::idle();
        }
        let safe_beat = if beat_ticks == 0 {
            PPQ as u64
        } else {
            beat_ticks
        };
        let safe_bar = if bar_length_ticks == 0 {
            safe_beat.saturating_mul(4)
        } else {
            bar_length_ticks
        };

        let prev = self.pre_count_elapsed_ticks;
        let next = prev.saturating_add(delta_ticks);
        let prev_beat = prev / safe_beat;
        let beats_per_bar = if safe_bar >= safe_beat {
            safe_bar / safe_beat
        } else {
            4
        };

        let recording_started = next >= self.pre_count_total_ticks;
        let interval_end = if recording_started {
            self.pre_count_total_ticks
        } else {
            next
        };

        let mut beat_fired = false;
        let mut beat_pos = prev_beat;
        if interval_end > prev {
            let first_beat = if prev % safe_beat == 0 {
                prev_beat
            } else {
                prev_beat.saturating_add(1)
            };
            let min_beat = match self.last_emitted_beat {
                Some(last) => {
                    let after_last = last.saturating_add(1);
                    if after_last > first_beat {
                        after_last
                    } else {
                        first_beat
                    }
                }
                None => first_beat,
            };
            let last_beat_in_interval = (interval_end - 1) / safe_beat;
            if min_beat <= last_beat_in_interval {
                beat_fired = true;
                beat_pos = last_beat_in_interval;
                self.last_emitted_beat = Some(last_beat_in_interval);
            }
        }

        let rem = beat_pos % beats_per_bar;
        let is_downbeat = rem == 0;
        let beat_in_bar = if rem > u8::MAX as u64 {
            u8::MAX
        } else {
            rem as u8
        };
        if recording_started {
            self.pre_count_elapsed_ticks = self.pre_count_total_ticks;
            self.phase = RecPhase::Recording;
            self.pre_count_frac_num = 0;
            self.pre_count_frac_den = 1;
            return PreCountTickResult {
                pre_count_active: false,
                beat_fired,
                is_downbeat: beat_fired && is_downbeat,
                beat_in_bar,
                bars_remaining: 0,
                recording_started: true,
            };
        }

        self.pre_count_elapsed_ticks = next;
        let remaining = self.pre_count_total_ticks.saturating_sub(next);
        let bars_remaining = remaining.div_ceil(safe_bar) as u8;

        PreCountTickResult {
            pre_count_active: true,
            beat_fired,
            is_downbeat: beat_fired && is_downbeat,
            beat_in_bar,
            bars_remaining,
            recording_started: false,
        }
    }

    /// Advances pre-count countdown by `sample_frames` at `bpm_x100` & `sample_rate`.
    pub const fn advance_precount_frames(
        &mut self,
        sample_frames: u32,
        sample_rate: u32,
        bpm_x100: u32,
        bar_length_ticks: u64,
    ) -> PreCountTickResult {
        if !self.is_pre_counting() || sample_frames == 0 || sample_rate == 0 {
            return PreCountTickResult::idle();
        }
        let clamped_bpm = crate::grid::clamp_bpm_x100(bpm_x100) as u128;
        let num = (sample_frames as u128) * clamped_bpm * (PPQ as u128);
        let den = 6_000u128 * (sample_rate as u128);
        let prev_num = self.pre_count_frac_num;
        let prev_den = if self.pre_count_frac_den == 0 {
            1
        } else {
            self.pre_count_frac_den
        };
        let total_num = prev_num
            .saturating_mul(den)
            .saturating_add(num.saturating_mul(prev_den));
        let total_den = prev_den.saturating_mul(den);
        let delta_ticks = (total_num / total_den) as u64;
        let rem_num = total_num % total_den;
        if rem_num == 0 {
            self.pre_count_frac_num = 0;
            self.pre_count_frac_den = 1;
        } else {
            let g = gcd_u128(rem_num, total_den);
            self.pre_count_frac_num = rem_num / g;
            self.pre_count_frac_den = total_den / g;
        }
        let result = self.advance_precount(delta_ticks, bar_length_ticks, PPQ as u64);
        if result.recording_started || !result.pre_count_active {
            self.pre_count_frac_num = 0;
            self.pre_count_frac_den = 1;
        }
        result
    }

    /// Writes a live-recorded step into `PatternData` & `steps_mask` with velocity, pitch,
    /// gate, and `micro_offset_ticks`. In overdub mode, existing P-locks on that step are preserved.
    pub fn write_step(
        pattern: Option<&mut PatternData>,
        track_steps_mask: &mut u64,
        step: StepIdx,
        micro_offset_ticks: i16,
        hit: RecordHitInput,
        overdub: bool,
    ) {
        *track_steps_mask |= 1u64 << step.get();
        if let Some(pat) = pattern {
            let slot = pat.step_mut(step);
            if !overdub {
                *slot = StepEvent::empty();
            }
            slot.set_kind(StepKind::Full);
            slot.set_velocity(hit.velocity);
            slot.set_pitch_semitones(hit.pitch_semitones);
            slot.set_micro_offset(micro_offset_ticks);
            slot.set_ratchet(MIN_RATCHET);
            slot.set_condition(TrigCondition::Always);
            slot.set_probability(MAX_PROBABILITY);
            slot.gate_ticks = if hit.gate_ticks == 0 {
                STEP_TICKS as u16
            } else {
                hit.gate_ticks
            };
        }
    }

    /// Clears a step under hold-ERASE in both `PatternData` and `steps_mask`.
    pub fn erase_step(
        pattern: Option<&mut PatternData>,
        track_steps_mask: &mut u64,
        step: StepIdx,
    ) {
        *track_steps_mask &= !(1u64 << step.get());
        if let Some(pat) = pattern {
            pat.set_step(step, StepEvent::empty());
        }
    }
}

impl Default for LiveRecState {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod quantize_overflow_tests {
    use super::{quantize_tick_to_step, RecordQuantize};

    #[test]
    fn quantize_tick_to_step_huge_step_div_does_not_overflow() {
        // pat_len = 16 * i64::MAX only fits in i128; must not panic/wrap.
        let q = quantize_tick_to_step(0, 16, i64::MAX, RecordQuantize::Off);
        assert_eq!(q.step.get(), 0);
        assert_eq!(q.micro_offset_ticks, 0);

        let q_max = quantize_tick_to_step(i64::MAX, 16, i64::MAX, RecordQuantize::Off);
        assert_eq!(q_max.step.get(), 1);
        assert_eq!(q_max.micro_offset_ticks, 0);

        let q16 = quantize_tick_to_step(0, 16, i64::MAX, RecordQuantize::Sixteenth);
        assert_eq!(q16.step.get(), 0);
        assert_eq!(q16.micro_offset_ticks, 0);
    }

    #[test]
    fn quantize_tick_to_step_thirty_second_uses_step_div_relative_micro_offset() {
        let q = quantize_tick_to_step(120, 16, 480, RecordQuantize::ThirtySecond);
        assert_eq!(q.step.get(), 0);
        assert_eq!(q.micro_offset_ticks, 120);
        let effective_ticks = i64::from(q.step.get()) * 480 + i64::from(q.micro_offset_ticks);
        assert_eq!(effective_ticks, 120);

        let q_default = quantize_tick_to_step(120, 16, 240, RecordQuantize::ThirtySecond);
        assert_eq!(q_default.step.get(), 1);
        assert_eq!(q_default.micro_offset_ticks, -120);
        let effective_default =
            i64::from(q_default.step.get()) * 240 + i64::from(q_default.micro_offset_ticks);
        assert_eq!(effective_default, 120);
    }

    #[test]
    fn precount_ticks_saturate_for_extreme_bar_and_beat_lengths() {
        let mut st = super::LiveRecState::new();
        st.set_pre_count_bars(2);
        st.begin_session(u64::MAX);
        assert_eq!(st.pre_count_total_ticks, u64::MAX);
        assert_eq!(st.pre_count_remaining_ticks(), u64::MAX);

        st.set_pre_count_bars(1);
        st.begin_session(100);
        assert_eq!(st.pre_count_total_ticks, 100);
        let result = st.advance_precount(u64::MAX, 0, u64::MAX);
        assert!(result.recording_started);
        assert!(!result.pre_count_active);

        let mut tiny = super::LiveRecState::new();
        tiny.set_pre_count_bars(1);
        tiny.begin_session(100);
        let tick = tiny.advance_precount(1, 0, u64::MAX);
        assert!(!tick.recording_started);
        assert_eq!(tiny.pre_count_elapsed_ticks, 1);
    }
}

#[cfg(test)]
mod convergence_c39_precount_beat_tests {
    use super::{LiveRecState, RecPhase};

    #[test]
    fn precount_final_beat_fires_when_recording_starts() {
        let mut st = LiveRecState::new();
        st.set_pre_count_bars(2);
        st.begin_session(3840);
        let mut beat_positions = [0u8; 8];
        for (i, slot) in beat_positions.iter_mut().enumerate() {
            let res = st.advance_precount(960, 3840, 960);
            assert!(res.beat_fired, "beat {i} must fire");
            *slot = res.beat_in_bar;
        }
        assert_eq!(beat_positions, [0, 1, 2, 3, 0, 1, 2, 3]);
        assert_eq!(st.phase, RecPhase::Recording);
        assert!(st.is_recording_now());
        assert!(!st.is_pre_counting());
    }

    #[test]
    fn precount_beat_in_bar_does_not_wrap_when_beats_per_bar_exceeds_u8() {
        // beats_per_bar = 300 (> 255). Beat position 256 has rem = 256, which must
        // saturate beat_in_bar to 255 and must not be reported as a false downbeat.
        let mut st = LiveRecState::new();
        st.set_pre_count_bars(1);
        st.begin_session(300 * 960);
        let r = st.advance_precount(257 * 960, 300 * 960, 960);
        assert!(r.beat_fired);
        assert!(!r.recording_started);
        assert_eq!(r.beat_in_bar, u8::MAX);
        assert!(!r.is_downbeat);

        // True downbeat at beat position 300 (rem == 0) must still report 0 and downbeat.
        let mut st2 = LiveRecState::new();
        st2.set_pre_count_bars(2);
        st2.begin_session(300 * 960);
        let down = st2.advance_precount(301 * 960, 300 * 960, 960);
        assert!(down.beat_fired);
        assert!(!down.recording_started);
        assert_eq!(down.beat_in_bar, 0);
        assert!(down.is_downbeat);
    }

    #[test]
    fn precount_multi_beat_step_reports_latest_crossed_beat() {
        let mut st = LiveRecState::new();
        st.set_pre_count_bars(2);
        st.begin_session(3840);
        let r1 = st.advance_precount(1920, 3840, 960);
        assert!(r1.beat_fired && r1.pre_count_active && !r1.recording_started);
        assert_eq!(r1.beat_in_bar, 1);
        assert_eq!(st.pre_count_elapsed_ticks, 1920);

        let r2 = st.advance_precount(1920, 3840, 960);
        assert!(r2.beat_fired && r2.pre_count_active);
        assert_eq!(r2.beat_in_bar, 3);

        let done = st.advance_precount(3840, 3840, 960);
        assert!(done.recording_started && done.beat_fired);
        assert_eq!(done.beat_in_bar, 3);
        assert!(!done.is_downbeat);
        assert_eq!(st.phase, RecPhase::Recording);
    }
}
