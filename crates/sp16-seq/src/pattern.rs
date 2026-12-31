use sp16_core::{LockSlot, StepIdx, PPQ_PER_QUARTER, STEP_COUNT};

pub const PPQ: u32 = PPQ_PER_QUARTER as u32;
pub const STEP_TICKS: u32 = PPQ / 4;
pub const DEFAULT_PATTERN_STEPS: u8 = 16;
pub const MIN_PATTERN_STEPS: u8 = 1;
pub const MAX_PATTERN_STEPS: u8 = 64;
pub const DEFAULT_STEP_DIV_PPQ: i64 = PPQ_PER_QUARTER / 4;
pub const MAX_STEP_LOCKS: usize = 64;

#[repr(u8)]
#[derive(Copy, Clone, Eq, PartialEq, Debug, Default)]
pub enum LockChange {
    #[default]
    Revert = 0,
    Hold = 1,
    Glide = 2,
    Ring = 3,
}

impl LockChange {
    #[inline]
    pub const fn from_u8(value: u8) -> Self {
        match value {
            1 => Self::Hold,
            2 => Self::Glide,
            3 => Self::Ring,
            _ => Self::Revert,
        }
    }
}

#[repr(u8)]
#[derive(Copy, Clone, Eq, PartialEq, Debug, Default)]
pub enum RetriggerSpeed {
    #[default]
    Step1 = 0,
    Half = 1,
    Third = 2,
    Quarter = 3,
    Sixth = 4,
    Eighth = 5,
}

impl RetriggerSpeed {
    #[inline]
    pub const fn from_u8(value: u8) -> Self {
        match value {
            1 => Self::Half,
            2 => Self::Third,
            3 => Self::Quarter,
            4 => Self::Sixth,
            5 => Self::Eighth,
            _ => Self::Step1,
        }
    }

    #[inline]
    pub const fn window_denominator(self) -> u8 {
        match self {
            Self::Step1 => 1,
            Self::Half => 2,
            Self::Third => 3,
            Self::Quarter => 4,
            Self::Sixth => 6,
            Self::Eighth => 8,
        }
    }

    /// Spacing in PPQ ticks between ratchet sub-triggers for a step of `step_div_ppq`.
    /// Default (`Step1`) preserves legacy behavior: ratchets spread across one full step.
    #[inline]
    pub const fn spacing_ticks(self, step_div_ppq: u64, ratchet_count: u8) -> u64 {
        let ratchet = if ratchet_count == 0 {
            1
        } else {
            ratchet_count as u64
        };
        let denom = self.window_denominator() as u64;
        let window = step_div_ppq / denom;
        let spacing = window / ratchet;
        if spacing == 0 {
            1
        } else {
            spacing
        }
    }
}

#[derive(Copy, Clone, PartialEq, Debug)]
pub struct StepLock {
    pub step: u8,
    pub slot: LockSlot,
    pub value: f32,
    pub change: LockChange,
}

impl StepLock {
    #[inline]
    pub const fn new(step: u8, slot: LockSlot, value: f32, change: LockChange) -> Self {
        Self {
            step,
            slot,
            value,
            change,
        }
    }
}

#[inline]
const fn step_lock_key(step: u8, slot: LockSlot) -> u16 {
    ((step as u16) << 8) | (slot as u16)
}

#[derive(Copy, Clone, PartialEq, Debug)]
pub struct StepLockBank {
    entries: [StepLock; MAX_STEP_LOCKS],
    len: u8,
}

impl StepLockBank {
    #[inline]
    pub const fn new() -> Self {
        Self {
            entries: [StepLock {
                step: 0,
                slot: LockSlot::TrackVolume,
                value: 0.0,
                change: LockChange::Revert,
            }; MAX_STEP_LOCKS],
            len: 0,
        }
    }

    #[inline]
    pub const fn len(&self) -> usize {
        self.len as usize
    }

    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    #[inline]
    pub fn clear(&mut self) {
        self.len = 0;
    }

    #[inline]
    pub fn get(&self, step: u8, slot: LockSlot) -> Option<StepLock> {
        let key = step_lock_key(step, slot);
        let mut i = 0usize;
        while i < self.len() {
            let e = self.entries[i];
            let ek = step_lock_key(e.step, e.slot);
            if ek == key {
                return Some(e);
            }
            if ek > key {
                return None;
            }
            i += 1;
        }
        None
    }

    /// Inserts or replaces a lock, keeping entries sorted by (step, slot) with no duplicates.
    /// Returns false when full and inserting a new key.
    pub fn insert(&mut self, lock: StepLock) -> bool {
        let value = if lock.value.is_finite() {
            lock.value
        } else {
            0.0
        };
        let lock = StepLock { value, ..lock };
        let key = step_lock_key(lock.step, lock.slot);
        let mut i = 0usize;
        while i < self.len() {
            let ek = step_lock_key(self.entries[i].step, self.entries[i].slot);
            if ek == key {
                self.entries[i] = lock;
                return true;
            }
            if ek > key {
                break;
            }
            i += 1;
        }
        if self.len() >= MAX_STEP_LOCKS {
            return false;
        }
        let mut j = self.len();
        while j > i {
            self.entries[j] = self.entries[j - 1];
            j -= 1;
        }
        self.entries[i] = lock;
        self.len += 1;
        true
    }

    #[inline]
    pub fn remove(&mut self, step: u8, slot: LockSlot) -> bool {
        let key = step_lock_key(step, slot);
        let mut i = 0usize;
        while i < self.len() {
            let ek = step_lock_key(self.entries[i].step, self.entries[i].slot);
            if ek == key {
                let mut j = i;
                while j + 1 < self.len() {
                    self.entries[j] = self.entries[j + 1];
                    j += 1;
                }
                self.len -= 1;
                return true;
            }
            if ek > key {
                return false;
            }
            i += 1;
        }
        false
    }

    #[inline]
    pub fn clear_step(&mut self, step: u8) {
        let mut i = 0usize;
        while i < self.len() {
            if self.entries[i].step == step {
                let mut j = i;
                while j + 1 < self.len() {
                    self.entries[j] = self.entries[j + 1];
                    j += 1;
                }
                self.len -= 1;
            } else {
                i += 1;
            }
        }
    }

    #[inline]
    pub fn iter(&self) -> StepLockIter<'_> {
        StepLockIter { bank: self, idx: 0 }
    }
}

impl Default for StepLockBank {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

pub struct StepLockIter<'a> {
    bank: &'a StepLockBank,
    idx: usize,
}

impl<'a> Iterator for StepLockIter<'a> {
    type Item = StepLock;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        if self.idx >= self.bank.len() {
            return None;
        }
        let item = self.bank.entries[self.idx];
        self.idx += 1;
        Some(item)
    }
}

#[derive(Copy, Clone, PartialEq, Debug)]
pub enum LockRenderValue {
    Base,
    Value(f32),
    Glide { from: f32, to: f32 },
}

#[derive(Copy, Clone, PartialEq, Debug)]
pub struct LockRuntimeState {
    held: [Option<f32>; LockSlot::COUNT],
    active: [bool; LockSlot::COUNT],
}

impl LockRuntimeState {
    #[inline]
    pub const fn new() -> Self {
        Self {
            held: [None; LockSlot::COUNT],
            active: [false; LockSlot::COUNT],
        }
    }

    #[inline]
    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Evaluates one slot for a step boundary.
    /// `lock` is the lock present on current step for this slot (if any).
    /// `base_value` is the track/base parameter value.
    pub fn evaluate(
        &mut self,
        slot: LockSlot,
        lock: Option<StepLock>,
        base_value: f32,
    ) -> LockRenderValue {
        let idx = slot.index();
        match lock {
            Some(l) => {
                self.active[idx] = true;
                match l.change {
                    LockChange::Revert | LockChange::Ring => {
                        self.held[idx] = None;
                        LockRenderValue::Value(l.value)
                    }
                    LockChange::Hold => {
                        self.held[idx] = Some(l.value);
                        LockRenderValue::Value(l.value)
                    }
                    LockChange::Glide => {
                        let from = self.held[idx].unwrap_or(base_value);
                        self.held[idx] = Some(l.value);
                        LockRenderValue::Glide { from, to: l.value }
                    }
                }
            }
            None => {
                if let Some(v) = self.held[idx] {
                    // Hold persists until next lock or stop/reset.
                    LockRenderValue::Value(v)
                } else if self.active[idx] {
                    // Revert/Ring active lock no longer present: return to base.
                    self.active[idx] = false;
                    LockRenderValue::Base
                } else {
                    LockRenderValue::Base
                }
            }
        }
    }
}

impl Default for LockRuntimeState {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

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
pub const MIN_RATIO_DENOM: u8 = 1;
pub const MAX_RATIO_DENOM: u8 = 8;
pub const BAR_STEPS: usize = 16;
pub const MAX_BAR_INDEX: u8 = 3;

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
    let swing = clamp_swing_pct(swing_pct) as i128;
    let delta = swing - (MIN_SWING_PCT as i128);
    let raw = (delta * 2 * (step_div_ppq as i128)) / 100;
    if raw > (i64::MAX as i128) {
        i64::MAX
    } else if raw < (i64::MIN as i128) {
        i64::MIN
    } else {
        raw as i64
    }
}

/// Generates a 64-bit Euclidean rhythm bitmask using the Bjorklund algorithm.
///
/// - `steps` is clamped to `1..=64` (bits `0..steps` are used; bits `>= steps` are always `0`).
/// - `pulses` is clamped to `0..=steps`.
/// - `rotation` shifts pulses right (forward in time) modulo `steps`.
/// - Bit `i` (`1u64 << i`) is `1` when step `i` has a pulse.
pub const fn euclidean_mask(steps: u8, pulses: u8, rotation: u8) -> u64 {
    let n = clamp_steps(steps) as usize;
    let k = if (pulses as usize) > n {
        n
    } else {
        pulses as usize
    };
    if k == 0 {
        return 0;
    }
    if k == n {
        return if n == 64 { u64::MAX } else { (1u64 << n) - 1 };
    }

    // Bjorklund grouping over fixed-capacity arrays (zero heap allocation, const-safe).
    // Each group `g` stores its bit sequence in `bits[g]` (MSB-first within `lens[g]` bits).
    let mut seq_bits = [0u64; STEP_COUNT];
    let mut seq_lens = [0u8; STEP_COUNT];

    let mut i = 0usize;
    while i < k {
        seq_bits[i] = 1;
        seq_lens[i] = 1;
        i += 1;
    }
    while i < n {
        seq_bits[i] = 0;
        seq_lens[i] = 1;
        i += 1;
    }

    let mut front = k;
    let mut rem = n - k;

    while rem > 1 {
        let pairs = if front < rem { front } else { rem };
        let mut p = 0usize;
        while p < pairs {
            let src = front + p;
            let shift = seq_lens[src] as u32;
            seq_bits[p] = (seq_bits[p] << shift) | seq_bits[src];
            seq_lens[p] += seq_lens[src];
            p += 1;
        }

        if rem > front {
            // Leftover remainder items shift down right after `pairs`.
            let leftover = rem - pairs;
            let mut m = 0usize;
            while m < leftover {
                seq_bits[pairs + m] = seq_bits[front + pairs + m];
                seq_lens[pairs + m] = seq_lens[front + pairs + m];
                m += 1;
            }
            front = pairs;
            rem = leftover;
        } else {
            // Leftover front items stay in place at `pairs..front` and become the new remainder.
            let leftover = front - pairs;
            front = pairs;
            rem = leftover;
        }
    }

    // Flatten groups `0..(front + rem)` into step positions `0..n`.
    let group_count = front + rem;
    let rot = (rotation as usize) % n;
    let mut mask = 0u64;
    let mut pos = 0usize;
    let mut g = 0usize;
    while g < group_count {
        let gl = seq_lens[g] as usize;
        let gb = seq_bits[g];
        let mut b = 0usize;
        while b < gl {
            let bit = (gb >> (gl - 1 - b)) & 1;
            if bit != 0 {
                let dst = (pos + rot) % n;
                mask |= 1u64 << dst;
            }
            pos += 1;
            b += 1;
        }
        g += 1;
    }

    mask
}

/// Rotates the lower `length_steps` bits of a 64-bit step mask by `delta` (`+` right, `-` left).
#[inline]
pub const fn rotate_step_mask(mask: u64, length_steps: u8, delta: i8) -> u64 {
    let len = clamp_steps(length_steps) as usize;
    if len <= 1 || delta == 0 {
        return mask;
    }
    let shift = (delta as isize).rem_euclid(len as isize) as usize;
    if shift == 0 {
        return mask;
    }
    let active_domain = if len == 64 {
        u64::MAX
    } else {
        (1u64 << len) - 1
    };
    let preserved_high = mask & !active_domain;
    let low = mask & active_domain;
    let rotated = ((low << shift) | (low >> (len - shift))) & active_domain;
    preserved_high | rotated
}

/// Per-step trigger classification.
#[derive(Copy, Clone, Eq, PartialEq, Debug, Default)]
#[repr(u8)]
pub enum StepKind {
    /// Inactive step (no trigger, no P-lock emission).
    #[default]
    Off = 0,
    /// Full-velocity sample/MIDI trigger plus P-locks and motion lanes.
    Full = 1,
    /// Half-velocity ghost/accent trigger plus P-locks and motion lanes.
    Half = 2,
    /// Parameter-lock-only step: applies P-locks and motion lanes WITHOUT retriggering the voice.
    ParamOnly = 3,
    /// Tie step: applies P-locks/motion lanes and sustains the previous note's scheduled NoteOff.
    Tie = 4,
}

impl StepKind {
    #[inline]
    pub const fn is_active(self) -> bool {
        !matches!(self, Self::Off)
    }

    #[inline]
    pub const fn retriggers_voice(self) -> bool {
        matches!(self, Self::Full | Self::Half)
    }

    #[inline]
    pub const fn is_tie(self) -> bool {
        matches!(self, Self::Tie)
    }
}

/// Conditional trigger evaluation rule (Elektron-grade conditional trigs).
#[derive(Copy, Clone, Eq, PartialEq, Debug, Default)]
pub enum TrigCondition {
    /// Fires on every loop iteration.
    #[default]
    Always,
    /// Fires only while Fill mode is held/active.
    Fill,
    /// Fires only while Fill mode is NOT active.
    NotFill,
    /// Fires only on the first pattern pass (`loop_iteration == 0`).
    First,
    /// Fires only if the most recently evaluated conditional step on this track fired.
    Pre,
    /// Fires only if the most recently evaluated conditional step on this track did NOT fire.
    NotPre,
    /// `A:B` cycle ratio (`1 <= A <= B <= 8`): fires on loop `A` of every `B` loops.
    Ratio(u8, u8),
}

impl TrigCondition {
    #[inline]
    pub const fn sanitized(self) -> Self {
        match self {
            Self::Ratio(a, b) => {
                let denom = if b < MIN_RATIO_DENOM {
                    MIN_RATIO_DENOM
                } else if b > MAX_RATIO_DENOM {
                    MAX_RATIO_DENOM
                } else {
                    b
                };
                let num = if a < 1 {
                    1
                } else if a > denom {
                    denom
                } else {
                    a
                };
                Self::Ratio(num, denom)
            }
            other => other,
        }
    }

    #[inline]
    pub const fn is_conditional(self) -> bool {
        !matches!(self, Self::Always)
    }

    #[inline]
    pub const fn depends_on_prev(self) -> bool {
        matches!(self, Self::Pre | Self::NotPre)
    }

    /// Evaluates non-`Pre`/`NotPre` conditions directly; for `Pre`/`NotPre`, uses `prev_passed`.
    #[inline]
    pub const fn evaluate(self, loop_iteration: u64, fill_active: bool, prev_passed: bool) -> bool {
        match self.sanitized() {
            Self::Always => true,
            Self::Fill => fill_active,
            Self::NotFill => !fill_active,
            Self::First => loop_iteration == 0,
            Self::Pre => prev_passed,
            Self::NotPre => !prev_passed,
            Self::Ratio(a, b) => ((loop_iteration % (b as u64)) + 1) == (a as u64),
        }
    }
}

#[inline]
fn sanitize_plock_value(v: f32) -> f32 {
    if v.is_finite() {
        v
    } else {
        0.0
    }
}

/// Per-step sequencer trigger, micro-timing, probability, ratchet, condition, and K1..K6 P-lock record.
#[derive(Copy, Clone, PartialEq, Debug)]
pub struct StepEvent {
    pub active: bool,
    pub kind: StepKind,
    pub condition: TrigCondition,
    pub velocity: u8,
    pub probability: u8,
    pub micro_offset_ticks: i16,
    pub ratchet: u8,
    pub pitch_semitones: i8,
    pub plock_mask: u8,
    pub plock_values: [f32; PLOCK_PARAM_COUNT],
    pub gate_ticks: u16,
    pub retrigger_speed: RetriggerSpeed,
}

impl StepEvent {
    #[inline]
    pub const fn empty() -> Self {
        Self {
            active: false,
            kind: StepKind::Off,
            condition: TrigCondition::Always,
            velocity: DEFAULT_VELOCITY,
            probability: MAX_PROBABILITY,
            micro_offset_ticks: 0,
            ratchet: MIN_RATCHET,
            pitch_semitones: 0,
            plock_mask: 0,
            plock_values: [0.0; PLOCK_PARAM_COUNT],
            gate_ticks: STEP_TICKS as u16,
            retrigger_speed: RetriggerSpeed::Step1,
        }
    }

    #[inline]
    pub const fn trigger(velocity: u8) -> Self {
        let mut ev = Self::empty();
        ev.active = true;
        ev.kind = StepKind::Full;
        ev.velocity = clamp_velocity(velocity);
        ev
    }

    /// Creates a half-velocity ghost/accent step trigger.
    #[inline]
    pub const fn half_trigger(velocity: u8) -> Self {
        let mut ev = Self::empty();
        ev.active = true;
        ev.kind = StepKind::Half;
        ev.velocity = clamp_velocity(velocity);
        ev
    }

    /// Creates a P-lock-only step that applies parameter locks without retriggering the sample.
    #[inline]
    pub const fn param_only() -> Self {
        let mut ev = Self::empty();
        ev.active = true;
        ev.kind = StepKind::ParamOnly;
        ev
    }

    /// Creates a tie step that sustains the previous active note across this step.
    #[inline]
    pub const fn tie() -> Self {
        let mut ev = Self::empty();
        ev.active = true;
        ev.kind = StepKind::Tie;
        ev
    }

    /// Resolves effective `StepKind` while keeping direct `active = true` mutations 100% compatible.
    #[inline]
    pub const fn effective_kind(&self) -> StepKind {
        if !self.active {
            StepKind::Off
        } else if matches!(self.kind, StepKind::Off) {
            StepKind::Full
        } else {
            self.kind
        }
    }

    #[inline]
    pub const fn set_kind(&mut self, kind: StepKind) {
        self.kind = kind;
        self.active = kind.is_active();
    }

    #[inline]
    pub const fn set_condition(&mut self, condition: TrigCondition) {
        self.condition = condition.sanitized();
    }

    /// Returns true if this step participates in conditional (`Pre`/`NotPre`) tracking.
    #[inline]
    pub const fn has_condition_or_prob(&self) -> bool {
        self.condition.is_conditional() || self.clamped_probability() < MAX_PROBABILITY
    }

    #[inline]
    pub const fn clamped_velocity(&self) -> u8 {
        clamp_velocity(self.velocity)
    }

    /// Returns the effective trigger velocity taking `StepKind::Half` / `ParamOnly` / `Tie` into account.
    #[inline]
    pub const fn effective_velocity(&self) -> u8 {
        match self.effective_kind() {
            StepKind::Off | StepKind::ParamOnly | StepKind::Tie => 0,
            StepKind::Full => self.clamped_velocity(),
            StepKind::Half => clamp_velocity(self.clamped_velocity() / 2),
        }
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
        let kind = self.effective_kind();
        Self {
            active: kind.is_active(),
            kind,
            condition: self.condition.sanitized(),
            velocity: self.clamped_velocity(),
            probability: self.clamped_probability(),
            micro_offset_ticks: self.clamped_micro_offset(),
            ratchet: self.clamped_ratchet(),
            pitch_semitones: self.clamped_pitch(),
            plock_mask: self.plock_mask & PLOCK_VALID_MASK,
            plock_values,
            gate_ticks: self.gate_ticks,
            retrigger_speed: self.retrigger_speed,
        }
    }
}

impl Default for StepEvent {
    #[inline]
    fn default() -> Self {
        Self::empty()
    }
}

/// Fixed-size clipboard snapshot of a single step (trigger + P-locks + 6 motion lanes).
#[derive(Copy, Clone, PartialEq, Debug)]
pub struct StepClipboard {
    pub event: StepEvent,
    pub motion: [u8; MOTION_LANE_COUNT],
}

impl StepClipboard {
    #[inline]
    pub const fn empty() -> Self {
        Self {
            event: StepEvent::empty(),
            motion: [0; MOTION_LANE_COUNT],
        }
    }
}

impl Default for StepClipboard {
    #[inline]
    fn default() -> Self {
        Self::empty()
    }
}

/// Fixed-size clipboard snapshot of one 16-step bar (`steps[0..16]` + 6 motion lanes).
#[derive(Copy, Clone, PartialEq, Debug)]
pub struct BarClipboard {
    pub steps: [StepEvent; BAR_STEPS],
    pub motion: [[u8; BAR_STEPS]; MOTION_LANE_COUNT],
}

impl BarClipboard {
    #[inline]
    pub const fn empty() -> Self {
        Self {
            steps: [StepEvent::empty(); BAR_STEPS],
            motion: [[0; BAR_STEPS]; MOTION_LANE_COUNT],
        }
    }
}

impl Default for BarClipboard {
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
        if self.steps[i].active {
            self.steps[i].active = false;
            self.steps[i].kind = StepKind::Off;
        } else {
            self.steps[i].active = true;
            self.steps[i].kind = StepKind::Full;
        }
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

    /// Generates and writes a Euclidean rhythm across the active `0..length_steps` range.
    ///
    /// Preserves P-locks on already-active steps that remain pulsed; clears non-pulsed steps.
    pub const fn apply_euclidean(&mut self, pulses: u8, rotation: u8, velocity: u8) -> u64 {
        let len = self.clamped_length();
        let mask = euclidean_mask(len, pulses, rotation);
        let vel = clamp_velocity(velocity);
        let mut i = 0usize;
        while i < (len as usize) {
            if ((mask >> i) & 1) != 0 {
                if !self.steps[i].active
                    || matches!(
                        self.steps[i].kind,
                        StepKind::Off | StepKind::ParamOnly | StepKind::Tie
                    )
                {
                    self.steps[i].set_kind(StepKind::Full);
                    self.steps[i].velocity = vel;
                }
            } else {
                self.steps[i] = StepEvent::empty();
            }
            i += 1;
        }
        mask
    }

    /// Cyclically rotates steps and motion lanes within `0..length_steps` by `delta`.
    ///
    /// Positive `delta` shifts steps forward (right); negative `delta` shifts backward (left).
    pub const fn rotate_steps(&mut self, delta: i8) {
        let len = self.clamped_length() as usize;
        if len <= 1 || delta == 0 {
            return;
        }
        let shift = (delta as isize).rem_euclid(len as isize) as usize;
        if shift == 0 {
            return;
        }

        let mut tmp_steps = [StepEvent::empty(); STEP_COUNT];
        let mut i = 0usize;
        while i < len {
            let dst = (i + shift) % len;
            tmp_steps[dst] = self.steps[i];
            i += 1;
        }
        let mut j = 0usize;
        while j < len {
            self.steps[j] = tmp_steps[j];
            j += 1;
        }

        let mut lane = 0usize;
        while lane < MOTION_LANE_COUNT {
            let mut tmp_motion = [0u8; STEP_COUNT];
            let mut s = 0usize;
            while s < len {
                let dst = (s + shift) % len;
                tmp_motion[dst] = self.motion_lanes[lane][s];
                s += 1;
            }
            let mut w = 0usize;
            while w < len {
                self.motion_lanes[lane][w] = tmp_motion[w];
                w += 1;
            }
            lane += 1;
        }
    }

    #[inline]
    pub const fn copy_step(&self, idx: StepIdx) -> StepEvent {
        self.steps[idx.index()]
    }

    #[inline]
    pub const fn paste_step(&mut self, idx: StepIdx, event: StepEvent) {
        self.steps[idx.index()] = event;
    }

    #[inline]
    pub const fn copy_step_with_motion(&self, idx: StepIdx) -> StepClipboard {
        StepClipboard {
            event: self.steps[idx.index()],
            motion: self.motion_snapshot(idx),
        }
    }

    #[inline]
    pub const fn paste_step_with_motion(&mut self, idx: StepIdx, clip: &StepClipboard) {
        let s = idx.index();
        self.steps[s] = clip.event;
        let mut lane = 0usize;
        while lane < MOTION_LANE_COUNT {
            self.motion_lanes[lane][s] = clip.motion[lane];
            lane += 1;
        }
    }

    /// Copies one 16-step bar (`bar_index` clamped to `0..=3`) including all 6 motion lanes.
    pub const fn copy_bar(&self, bar_index: u8) -> BarClipboard {
        let bar = if bar_index > MAX_BAR_INDEX {
            MAX_BAR_INDEX
        } else {
            bar_index
        } as usize;
        let base = bar * BAR_STEPS;
        let mut out = BarClipboard::empty();
        let mut i = 0usize;
        while i < BAR_STEPS {
            out.steps[i] = self.steps[base + i];
            let mut lane = 0usize;
            while lane < MOTION_LANE_COUNT {
                out.motion[lane][i] = self.motion_lanes[lane][base + i];
                lane += 1;
            }
            i += 1;
        }
        out
    }

    /// Pastes a 16-step bar clipboard into `bar_index` (`0..=3`) including all 6 motion lanes.
    pub const fn paste_bar(&mut self, bar_index: u8, clip: &BarClipboard) {
        let bar = if bar_index > MAX_BAR_INDEX {
            MAX_BAR_INDEX
        } else {
            bar_index
        } as usize;
        let base = bar * BAR_STEPS;
        let mut i = 0usize;
        while i < BAR_STEPS {
            self.steps[base + i] = clip.steps[i];
            let mut lane = 0usize;
            while lane < MOTION_LANE_COUNT {
                self.motion_lanes[lane][base + i] = clip.motion[lane][i];
                lane += 1;
            }
            i += 1;
        }
    }

    /// Clears all step triggers across all 64 steps (preserving motion lanes).
    pub const fn clear_triggers(&mut self) {
        let mut i = 0usize;
        while i < STEP_COUNT {
            self.steps[i] = StepEvent::empty();
            i += 1;
        }
    }

    /// Clears all K1..K6 parameter locks across all 64 steps while preserving active triggers.
    pub const fn clear_all_plocks(&mut self) {
        let mut i = 0usize;
        while i < STEP_COUNT {
            self.steps[i].clear_all_plocks();
            i += 1;
        }
    }

    /// Clears all 6 motion lanes across all 64 steps while preserving step triggers & P-locks.
    pub const fn clear_motion(&mut self) {
        self.motion_lanes = [[0; STEP_COUNT]; MOTION_LANE_COUNT];
    }

    /// Clears all triggers, P-locks, and motion lanes across all 64 steps.
    pub const fn clear_all(&mut self) {
        self.clear_triggers();
        self.clear_motion();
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

#[cfg(test)]
mod swing_offset_overflow_tests {
    use super::swing_offset_ticks;

    #[test]
    fn swing_offset_ticks_huge_step_div_does_not_overflow() {
        // (75 - 50) * 2 * i64::MAX / 100 == i64::MAX / 2, computed in i128.
        assert_eq!(swing_offset_ticks(1, 75, i64::MAX), i64::MAX / 2);
        assert_eq!(swing_offset_ticks(0, 75, i64::MAX), 0);
        assert_eq!(swing_offset_ticks(1, 50, i64::MAX), 0);
        assert_eq!(swing_offset_ticks(1, 75, 240), 120);
    }
}
