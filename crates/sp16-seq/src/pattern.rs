use sp16_core::{StepIdx, PPQ_PER_QUARTER, STEP_COUNT};

pub const PPQ: u32 = PPQ_PER_QUARTER as u32;
pub const STEP_TICKS: u32 = PPQ / 4;
pub const DEFAULT_PATTERN_STEPS: u8 = 16;
pub const MIN_PATTERN_STEPS: u8 = 1;
pub const MAX_PATTERN_STEPS: u8 = 64;
pub const DEFAULT_STEP_DIV_PPQ: i64 = PPQ_PER_QUARTER / 4;

pub const PLOCK_PARAM_COUNT: usize = 6;
pub const PLOCK_VALID_MASK: u8 = (1u8 << PLOCK_PARAM_COUNT) - 1;
pub const MOTION_LANE_COUNT: usize = 6;

pub const MIN_VELOCITY: u8 = 1;
pub const MAX_VELOCITY: u8 = 127;
pub const DEFAULT_VELOCITY: u8 = 100;
pub const MAX_PROBABILITY: u8 = 100;
pub const MIN_MICRO_OFFSET_TICKS: i16 = -120;
pub const MAX_MICRO_OFFSET_TICKS: i16 = 119;
pub const MIN_RATCHET: u8 = 1;
pub const MAX_RATCHET: u8 = 8;
pub const MIN_PITCH_SEMITONES: i8 = -24;
pub const MAX_PITCH_SEMITONES: i8 = 24;
pub const MIN_SWING_PCT: u8 = 50;
pub const MAX_SWING_PCT: u8 = 75;
pub const MAX_CHOKE_GROUP: u8 = 8;

#[inline]
pub const fn clamp_steps(steps: u8) -> u8 {
    if steps < MIN_PATTERN_STEPS {
        MIN_PATTERN_STEPS
    } else if steps > MAX_PATTERN_STEPS {
        MAX_PATTERN_STEPS
    } else {
        steps
    }
}

#[inline]
pub const fn clamp_velocity(velocity: u8) -> u8 {
    if velocity < MIN_VELOCITY {
        MIN_VELOCITY
    } else if velocity > MAX_VELOCITY {
        MAX_VELOCITY
    } else {
        velocity
    }
}

#[inline]
pub const fn clamp_probability(probability: u8) -> u8 {
    if probability > MAX_PROBABILITY {
        MAX_PROBABILITY
    } else {
        probability
    }
}

#[inline]
pub const fn clamp_micro_offset(ticks: i16) -> i16 {
    if ticks < MIN_MICRO_OFFSET_TICKS {
        MIN_MICRO_OFFSET_TICKS
    } else if ticks > MAX_MICRO_OFFSET_TICKS {
        MAX_MICRO_OFFSET_TICKS
    } else {
        ticks
    }
}

#[inline]
pub const fn clamp_ratchet(ratchet: u8) -> u8 {
    if ratchet < MIN_RATCHET {
        MIN_RATCHET
    } else if ratchet > MAX_RATCHET {
        MAX_RATCHET
    } else {
        ratchet
    }
}

#[inline]
pub const fn clamp_pitch_semitones(semitones: i8) -> i8 {
    if semitones < MIN_PITCH_SEMITONES {
        MIN_PITCH_SEMITONES
    } else if semitones > MAX_PITCH_SEMITONES {
        MAX_PITCH_SEMITONES
    } else {
        semitones
    }
}

#[inline]
pub const fn clamp_swing_pct(swing_pct: u8) -> u8 {
    if swing_pct < MIN_SWING_PCT {
        MIN_SWING_PCT
    } else if swing_pct > MAX_SWING_PCT {
        MAX_SWING_PCT
    } else {
        swing_pct
    }
}

#[inline]
pub const fn clamp_choke_group(group: u8) -> u8 {
    if group > MAX_CHOKE_GROUP {
        MAX_CHOKE_GROUP
    } else {
        group
    }
}

/// Computes swing delay in ticks for `step_in_pattern` (`0..64`) at `swing_pct` (`50..=75`).
///
/// Even steps (`0, 2, 4, ...`) receive `0` ticks; odd steps (`1, 3, 5, ...`) are delayed
/// by `((swing_pct - 50) * 2 * step_div) / 100` ticks (`0..=120` at `step_div = 240`).
#[inline]
pub const fn swing_offset_ticks(step_in_pattern: u8, swing_pct: u8, step_div_ppq: i64) -> i64 {
    if step_in_pattern & 1 == 0 || step_div_ppq <= 0 {
        return 0;
    }
    let swing = clamp_swing_pct(swing_pct) as i64;
    let delta = swing - (MIN_SWING_PCT as i64);
    (delta * 2 * step_div_ppq) / 100
}

#[inline]
fn sanitize_plock_value(v: f32) -> f32 {
    if v.is_finite() {
        v
    } else {
        0.0
    }
}

/// Per-step sequencer trigger, micro-timing, probability, ratchet, and K1..K6 P-lock record.
#[derive(Copy, Clone, PartialEq, Debug)]
pub struct StepEvent {
    pub active: bool,
    pub velocity: u8,
    pub probability: u8,
    pub micro_offset_ticks: i16,
    pub ratchet: u8,
    pub pitch_semitones: i8,
    pub plock_mask: u8,
    pub plock_values: [f32; PLOCK_PARAM_COUNT],
    pub gate_ticks: u16,
}

impl StepEvent {
    #[inline]
    pub const fn empty() -> Self {
        Self {
            active: false,
            velocity: DEFAULT_VELOCITY,
            probability: MAX_PROBABILITY,
            micro_offset_ticks: 0,
            ratchet: MIN_RATCHET,
            pitch_semitones: 0,
            plock_mask: 0,
            plock_values: [0.0; PLOCK_PARAM_COUNT],
            gate_ticks: STEP_TICKS as u16,
        }
    }

    #[inline]
    pub const fn trigger(velocity: u8) -> Self {
        let mut ev = Self::empty();
        ev.active = true;
        ev.velocity = clamp_velocity(velocity);
        ev
    }

    #[inline]
    pub const fn clamped_velocity(&self) -> u8 {
        clamp_velocity(self.velocity)
    }

    #[inline]
    pub const fn clamped_probability(&self) -> u8 {
        clamp_probability(self.probability)
    }

    #[inline]
    pub const fn clamped_micro_offset(&self) -> i16 {
        clamp_micro_offset(self.micro_offset_ticks)
    }

    #[inline]
    pub const fn clamped_ratchet(&self) -> u8 {
        clamp_ratchet(self.ratchet)
    }

    #[inline]
    pub const fn clamped_pitch(&self) -> i8 {
        clamp_pitch_semitones(self.pitch_semitones)
    }

    #[inline]
    pub const fn set_velocity(&mut self, velocity: u8) {
        self.velocity = clamp_velocity(velocity);
    }

    #[inline]
    pub const fn set_probability(&mut self, probability: u8) {
        self.probability = clamp_probability(probability);
    }

    #[inline]
    pub const fn set_micro_offset(&mut self, ticks: i16) {
        self.micro_offset_ticks = clamp_micro_offset(ticks);
    }

    #[inline]
    pub const fn set_ratchet(&mut self, ratchet: u8) {
        self.ratchet = clamp_ratchet(ratchet);
    }

    #[inline]
    pub const fn set_pitch_semitones(&mut self, semitones: i8) {
        self.pitch_semitones = clamp_pitch_semitones(semitones);
    }

    #[inline]
    pub fn set_plock(&mut self, knob_index: usize, value: f32) -> bool {
        if knob_index >= PLOCK_PARAM_COUNT || !value.is_finite() {
            return false;
        }
        self.plock_mask |= 1u8 << knob_index;
        self.plock_values[knob_index] = value;
        true
    }

    #[inline]
    pub const fn clear_plock(&mut self, knob_index: usize) {
        if knob_index < PLOCK_PARAM_COUNT {
            self.plock_mask &= !(1u8 << knob_index);
            self.plock_values[knob_index] = 0.0;
        }
    }

    /// Clears all K1..K6 P-locks on this step while preserving the trigger (`SHIFT + STEP S`).
    #[inline]
    pub const fn clear_all_plocks(&mut self) {
        self.plock_mask = 0;
        self.plock_values = [0.0; PLOCK_PARAM_COUNT];
    }

    #[inline]
    pub const fn has_plock(&self, knob_index: usize) -> bool {
        if knob_index >= PLOCK_PARAM_COUNT {
            return false;
        }
        ((self.plock_mask >> knob_index) & 1) != 0
    }

    #[inline]
    pub fn sanitized(&self) -> Self {
        let mut plock_values = [0.0; PLOCK_PARAM_COUNT];
        let mut i = 0;
        while i < PLOCK_PARAM_COUNT {
            plock_values[i] = sanitize_plock_value(self.plock_values[i]);
            i += 1;
        }
        Self {
            active: self.active,
            velocity: self.clamped_velocity(),
            probability: self.clamped_probability(),
            micro_offset_ticks: self.clamped_micro_offset(),
            ratchet: self.clamped_ratchet(),
            pitch_semitones: self.clamped_pitch(),
            plock_mask: self.plock_mask & PLOCK_VALID_MASK,
            plock_values,
            gate_ticks: self.gate_ticks,
        }
    }
}

impl Default for StepEvent {
    #[inline]
    fn default() -> Self {
        Self::empty()
    }
}

/// Fixed 64-step polymetric pattern data with swing and 6 compact 8-bit motion lanes.
#[derive(Copy, Clone, PartialEq, Debug)]
pub struct PatternData {
    pub steps: [StepEvent; STEP_COUNT],
    pub length_steps: u8,
    pub swing_pct: u8,
    pub motion_lanes: [[u8; STEP_COUNT]; MOTION_LANE_COUNT],
}

impl PatternData {
    #[inline]
    pub const fn new() -> Self {
        Self {
            steps: [StepEvent::empty(); STEP_COUNT],
            length_steps: DEFAULT_PATTERN_STEPS,
            swing_pct: MIN_SWING_PCT,
            motion_lanes: [[0; STEP_COUNT]; MOTION_LANE_COUNT],
        }
    }

    #[inline]
    pub const fn clamped_length(&self) -> u8 {
        clamp_steps(self.length_steps)
    }

    #[inline]
    pub const fn set_length_steps(&mut self, steps: u8) {
        self.length_steps = clamp_steps(steps);
    }

    #[inline]
    pub const fn clamped_swing_pct(&self) -> u8 {
        clamp_swing_pct(self.swing_pct)
    }

    #[inline]
    pub const fn set_swing_pct(&mut self, swing_pct: u8) {
        self.swing_pct = clamp_swing_pct(swing_pct);
    }

    #[inline]
    pub fn step(&self, idx: StepIdx) -> &StepEvent {
        &self.steps[idx.index()]
    }

    #[inline]
    pub fn step_mut(&mut self, idx: StepIdx) -> &mut StepEvent {
        &mut self.steps[idx.index()]
    }

    #[inline]
    pub const fn set_step(&mut self, idx: StepIdx, event: StepEvent) {
        self.steps[idx.index()] = event;
    }

    #[inline]
    pub const fn toggle_step(&mut self, idx: StepIdx) {
        let i = idx.index();
        self.steps[i].active = !self.steps[i].active;
    }

    #[inline]
    pub const fn active_steps_mask(&self) -> u64 {
        let mut mask = 0u64;
        let mut i = 0usize;
        while i < STEP_COUNT {
            if self.steps[i].active {
                mask |= 1u64 << i;
            }
            i += 1;
        }
        mask
    }

    #[inline]
    pub const fn motion_at(&self, lane: usize, idx: StepIdx) -> u8 {
        if lane >= MOTION_LANE_COUNT {
            return 0;
        }
        self.motion_lanes[lane][idx.index()]
    }

    #[inline]
    pub const fn set_motion(&mut self, lane: usize, idx: StepIdx, value: u8) -> bool {
        if lane >= MOTION_LANE_COUNT {
            return false;
        }
        self.motion_lanes[lane][idx.index()] = value;
        true
    }

    #[inline]
    pub const fn motion_snapshot(&self, idx: StepIdx) -> [u8; MOTION_LANE_COUNT] {
        let s = idx.index();
        [
            self.motion_lanes[0][s],
            self.motion_lanes[1][s],
            self.motion_lanes[2][s],
            self.motion_lanes[3][s],
            self.motion_lanes[4][s],
            self.motion_lanes[5][s],
        ]
    }
}

impl Default for PatternData {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}
