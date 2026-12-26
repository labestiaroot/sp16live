#![no_std]
#![forbid(unsafe_code)]

use sp16_core::{PatternId, RackId, StepIdx, TrackId, PPQ_PER_QUARTER, RACK_COUNT, TRACK_COUNT};

pub const DEFAULT_PATTERN_STEPS: u8 = 16;
pub const MIN_PATTERN_STEPS: u8 = 1;
pub const MAX_PATTERN_STEPS: u8 = 64;
pub const DEFAULT_STEP_DIV_PPQ: i64 = PPQ_PER_QUARTER / 4;

const fn clamp_steps(steps: u8) -> u8 {
    if steps < MIN_PATTERN_STEPS {
        MIN_PATTERN_STEPS
    } else if steps > MAX_PATTERN_STEPS {
        MAX_PATTERN_STEPS
    } else {
        steps
    }
}

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct TrackSeqState {
    pub pattern: PatternId,
    pub length_steps: u8,
    pub step_div_ppq: i64,
    pub pattern_start_ppq: i64,
    pub muted: bool,
    pub steps_mask: u64,
}

impl TrackSeqState {
    #[inline]
    pub const fn new() -> Self {
        Self {
            pattern: PatternId::ZERO,
            length_steps: DEFAULT_PATTERN_STEPS,
            step_div_ppq: DEFAULT_STEP_DIV_PPQ,
            pattern_start_ppq: 0,
            muted: false,
            steps_mask: 0,
        }
    }

    #[inline]
    pub const fn set_length_steps(&mut self, steps: u8) {
        self.length_steps = clamp_steps(steps);
    }

    #[inline]
    pub const fn pattern_len_ppq(&self) -> i64 {
        let len = clamp_steps(self.length_steps) as i64;
        let div = if self.step_div_ppq > 0 {
            self.step_div_ppq
        } else {
            1
        };
        len * div
    }

    #[inline]
    pub const fn switch_pattern(&mut self, pattern: PatternId, length_steps: u8, now_ppq: i64) {
        self.pattern = pattern;
        self.length_steps = clamp_steps(length_steps);
        self.pattern_start_ppq = now_ppq;
    }

    #[inline]
    pub const fn current_step_at(&self, transport_ppq: i64) -> StepIdx {
        let elapsed = transport_ppq.saturating_sub(self.pattern_start_ppq);
        let div = if self.step_div_ppq > 0 {
            self.step_div_ppq
        } else {
            1
        };
        let total_steps = elapsed.div_euclid(div);
        let len = clamp_steps(self.length_steps) as i64;
        let wrapped = total_steps.rem_euclid(len) as u8;
        StepIdx::clamped(wrapped)
    }

    #[inline]
    pub const fn toggle_step(&mut self, step: StepIdx) {
        self.steps_mask ^= 1u64 << step.get();
    }

    #[inline]
    pub const fn is_step_active(&self, step: StepIdx) -> bool {
        ((self.steps_mask >> step.get()) & 1) != 0
    }
}

impl Default for TrackSeqState {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Eq, PartialEq, Debug)]
pub struct SequencerGrid {
    tracks: [[TrackSeqState; TRACK_COUNT]; RACK_COUNT],
}

impl SequencerGrid {
    #[inline]
    pub const fn new() -> Self {
        Self {
            tracks: [[TrackSeqState::new(); TRACK_COUNT]; RACK_COUNT],
        }
    }

    #[inline]
    pub fn track(&self, rack: RackId, track: TrackId) -> &TrackSeqState {
        &self.tracks[rack.index()][track.index()]
    }

    #[inline]
    pub fn track_mut(&mut self, rack: RackId, track: TrackId) -> &mut TrackSeqState {
        &mut self.tracks[rack.index()][track.index()]
    }

    #[inline]
    pub fn step_at(&self, rack: RackId, track: TrackId, transport_ppq: i64) -> StepIdx {
        self.track(rack, track).current_step_at(transport_ppq)
    }
}

impl Default for SequencerGrid {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn independent_polymetric_lengths_never_truncate_across_racks() {
        let mut grid = SequencerGrid::new();
        let r0 = RackId::from_const(0);
        let r1 = RackId::from_const(1);
        let t0 = TrackId::from_const(0);
        let t1 = TrackId::from_const(1);

        grid.track_mut(r0, t0).set_length_steps(16);
        grid.track_mut(r0, t1).set_length_steps(7);
        grid.track_mut(r1, t0).set_length_steps(24);

        // At step 16 (16 * 240 = 3840 PPQ), rack 0 track 0 wraps to 0,
        // while rack 0 track 1 is at 16 % 7 = 2 and rack 1 track 0 continues at 16.
        let ppq_step_16 = 16 * DEFAULT_STEP_DIV_PPQ;
        assert_eq!(grid.step_at(r0, t0, ppq_step_16).get(), 0);
        assert_eq!(grid.step_at(r0, t1, ppq_step_16).get(), 2);
        assert_eq!(grid.step_at(r1, t0, ppq_step_16).get(), 16);

        // Switching pattern on rack 0 track 0 resets ONLY its pattern_start_ppq.
        grid.track_mut(r0, t0)
            .switch_pattern(PatternId::from_const(3), 12, ppq_step_16);
        let ppq_step_20 = 20 * DEFAULT_STEP_DIV_PPQ;
        assert_eq!(grid.step_at(r0, t0, ppq_step_20).get(), 4);
        assert_eq!(grid.step_at(r0, t1, ppq_step_20).get(), 6);
        assert_eq!(grid.step_at(r1, t0, ppq_step_20).get(), 20);
    }

    #[test]
    fn step_mask_toggle_works_for_all_64_steps() {
        let mut state = TrackSeqState::new();
        let last = StepIdx::from_const(63);
        assert!(!state.is_step_active(last));
        state.toggle_step(last);
        assert!(state.is_step_active(last));
        state.toggle_step(last);
        assert!(!state.is_step_active(last));
    }
}
