use sp16_core::{PatternId, RackId, StepIdx, TrackId, RACK_COUNT, TRACK_COUNT};

use crate::arranger_rt::{
    ArrangerAdvanceEvent, ArrangerRtSection, ArrangerRtState, ArrangerStopRestore,
};
use crate::latch::{ArmMuteLatch, CommitReport, LaunchQuantize, PatternLaunchScope};
use crate::live_rec::{
    quantize_tick_to_step, LiveRecState, RecPhase, RecordHitInput, RecordHitOutcome,
};
use crate::pattern::{
    clamp_choke_group, clamp_micro_offset, clamp_steps, clamp_swing_pct, euclidean_mask,
    rotate_step_mask, swing_offset_ticks, PatternData, StepEvent, StepKind, DEFAULT_PATTERN_STEPS,
    DEFAULT_STEP_DIV_PPQ, DEFAULT_VELOCITY, MIN_SWING_PCT, MOTION_LANE_COUNT, PLOCK_PARAM_COUNT,
    PPQ,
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

const fn reduce_frac(num: u128, den: u128) -> (u128, u128) {
    if num == 0 || den == 0 {
        return (0, 1);
    }
    let g = gcd_u128(num, den);
    (num / g, den / g)
}
use crate::rng::SeqRng;

pub const DEFAULT_BAR_LENGTH_TICKS: u32 = PPQ * 4;
pub const DEFAULT_BPM_X100: u32 = 12_000;
pub const MIN_BPM_X100: u32 = 2_000;
pub const MAX_BPM_X100: u32 = 30_000;

#[inline]
pub const fn clamp_bpm_x100(bpm_x100: u32) -> u32 {
    if bpm_x100 < MIN_BPM_X100 {
        MIN_BPM_X100
    } else if bpm_x100 > MAX_BPM_X100 {
        MAX_BPM_X100
    } else {
        bpm_x100
    }
}

/// Per-track sequencer cursor and polymetric state (`256` cells across `16×16` Racks×Tracks).
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct TrackSeqState {
    pub pattern: PatternId,
    pub pattern_index: u8,
    pub queued_pattern: Option<u8>,
    pub queued_quantize: LaunchQuantize,
    pub length_steps: u8,
    pub step_div_ppq: i64,
    pub pattern_start_ppq: i64,
    pub step_cursor: u8,
    pub tick_in_step: u16,
    pub total_ticks: u64,
    pub muted: bool,
    pub solo: bool,
    pub choke_group: u8,
    pub swing_pct: u8,
    pub steps_mask: u64,
}

impl TrackSeqState {
    #[inline]
    pub const fn new() -> Self {
        Self {
            pattern: PatternId::ZERO,
            pattern_index: 0,
            queued_pattern: None,
            queued_quantize: LaunchQuantize::Bar,
            length_steps: DEFAULT_PATTERN_STEPS,
            step_div_ppq: DEFAULT_STEP_DIV_PPQ,
            pattern_start_ppq: 0,
            step_cursor: 0,
            tick_in_step: 0,
            total_ticks: 0,
            muted: false,
            solo: false,
            choke_group: 0,
            swing_pct: MIN_SWING_PCT,
            steps_mask: 0,
        }
    }

    #[inline]
    pub const fn effective_step_div(&self) -> i64 {
        if self.step_div_ppq > 0 {
            self.step_div_ppq
        } else {
            1
        }
    }

    #[inline]
    pub const fn set_length_steps(&mut self, steps: u8) {
        self.length_steps = clamp_steps(steps);
    }

    #[inline]
    pub const fn set_choke_group(&mut self, group: u8) {
        self.choke_group = clamp_choke_group(group);
    }

    #[inline]
    pub const fn set_swing_pct(&mut self, swing_pct: u8) {
        self.swing_pct = clamp_swing_pct(swing_pct);
    }

    #[inline]
    pub const fn set_pattern(&mut self, pattern: PatternId) {
        self.pattern = pattern;
        self.pattern_index = pattern.get();
    }

    #[inline]
    pub const fn pattern_len_ppq(&self) -> i64 {
        let len = clamp_steps(self.length_steps) as i64;
        let div = self.effective_step_div();
        len.saturating_mul(div)
    }

    #[inline]
    pub const fn switch_pattern(&mut self, pattern: PatternId, length_steps: u8, now_ppq: i64) {
        self.pattern = pattern;
        self.pattern_index = pattern.get();
        self.queued_pattern = None;
        self.length_steps = clamp_steps(length_steps);
        self.pattern_start_ppq = now_ppq;
        self.step_cursor = 0;
        self.tick_in_step = 0;
        self.steps_mask = 0;
        self.swing_pct = MIN_SWING_PCT;
    }

    #[inline]
    pub const fn apply_pattern_meta(&mut self, data: &PatternData) {
        self.length_steps = data.clamped_length();
        self.swing_pct = data.clamped_swing_pct();
        self.steps_mask = data.active_steps_mask();
    }

    #[inline]
    pub const fn current_step_at(&self, transport_ppq: i64) -> StepIdx {
        let elapsed = transport_ppq.saturating_sub(self.pattern_start_ppq);
        let div = self.effective_step_div();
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

    /// Cyclically rotates `steps_mask` within `0..length_steps` by `delta` (`+` right, `-` left).
    #[inline]
    pub const fn rotate_steps(&mut self, delta: i8) {
        self.steps_mask = rotate_step_mask(self.steps_mask, self.length_steps, delta);
    }

    /// Writes a Bjorklund Euclidean rhythm into `steps_mask` for `0..length_steps`.
    #[inline]
    pub const fn apply_euclidean(&mut self, pulses: u8, rotation: u8) -> u64 {
        let mask = euclidean_mask(self.length_steps, pulses, rotation);
        self.steps_mask = mask;
        mask
    }

    #[inline]
    pub const fn clear_steps(&mut self) {
        self.steps_mask = 0;
    }

    #[inline]
    pub(crate) const fn sync_cursor_to_tick(&mut self, global_tick: u64) {
        let elapsed = (global_tick as i64).saturating_sub(self.pattern_start_ppq);
        let div = self.effective_step_div();
        let len = clamp_steps(self.length_steps) as i64;
        self.step_cursor = elapsed.div_euclid(div).rem_euclid(len) as u8;
        let in_step = elapsed.rem_euclid(div) as u64;
        self.tick_in_step = if in_step > (u16::MAX as u64) {
            u16::MAX
        } else {
            in_step as u16
        };
    }
}

impl Default for TrackSeqState {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

/// Sample-accurate trigger event emitted by `SequencerGrid::advance_block`.
#[derive(Copy, Clone, PartialEq, Debug)]
pub struct SeqTrigger {
    pub rack: RackId,
    pub track: TrackId,
    pub pattern: PatternId,
    pub step: StepIdx,
    pub step_kind: StepKind,
    pub sample_offset: u16,
    pub tick: u64,
    pub velocity: u8,
    pub pitch_semitones: i8,
    pub gate_ticks: u16,
    pub choke_group: u8,
    pub ratchet_index: u8,
    pub ratchet_count: u8,
    pub plock_mask: u8,
    pub plock_values: [f32; PLOCK_PARAM_COUNT],
    pub motion_values: [u8; MOTION_LANE_COUNT],
    pub audible: bool,
}

impl SeqTrigger {
    #[inline]
    pub const fn empty() -> Self {
        Self {
            rack: RackId::ZERO,
            track: TrackId::ZERO,
            pattern: PatternId::ZERO,
            step: StepIdx::ZERO,
            step_kind: StepKind::Full,
            sample_offset: 0,
            tick: 0,
            velocity: DEFAULT_VELOCITY,
            pitch_semitones: 0,
            gate_ticks: DEFAULT_STEP_DIV_PPQ as u16,
            choke_group: 0,
            ratchet_index: 0,
            ratchet_count: 1,
            plock_mask: 0,
            plock_values: [0.0; PLOCK_PARAM_COUNT],
            motion_values: [0; MOTION_LANE_COUNT],
            audible: true,
        }
    }

    /// Returns `true` when this event applies P-locks/motion ONLY without retriggering a voice.
    #[inline]
    pub const fn is_param_only(&self) -> bool {
        matches!(self.step_kind, StepKind::ParamOnly)
    }

    /// Returns `true` when this event sustains/extends the previous active note.
    #[inline]
    pub const fn is_tie(&self) -> bool {
        self.step_kind.is_tie()
    }

    /// Returns `true` when this event triggers/retriggers a sample or MIDI voice.
    #[inline]
    pub const fn retriggers_voice(&self) -> bool {
        self.step_kind.retriggers_voice()
    }
}

impl Default for SeqTrigger {
    #[inline]
    fn default() -> Self {
        Self::empty()
    }
}

/// Detailed result returned by `SequencerGrid::advance_block_with_patterns`.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct BlockAdvanceReport {
    pub triggers_emitted: usize,
    pub dropped_triggers: usize,
    pub commit_report: Option<CommitReport>,
    pub patterns_switched: u16,
    pub arranger_event: ArrangerAdvanceEvent,
    pub arranger_events_count: u16,
    pub start_tick: u64,
    pub end_tick: u64,
}

impl BlockAdvanceReport {
    #[inline]
    pub const fn idle(tick: u64) -> Self {
        Self {
            triggers_emitted: 0,
            dropped_triggers: 0,
            commit_report: None,
            patterns_switched: 0,
            arranger_event: ArrangerAdvanceEvent::None,
            arranger_events_count: 0,
            start_tick: tick,
            end_tick: tick,
        }
    }
}

#[inline]
fn trigger_sort_key(t: &SeqTrigger) -> (u64, u16, u8, u8, u8) {
    (
        t.tick,
        t.sample_offset,
        t.rack.get(),
        t.track.get(),
        t.ratchet_index,
    )
}

#[inline]
fn sort_triggers_in_place(events: &mut [SeqTrigger]) {
    let len = events.len();
    let mut i = 1usize;
    while i < len {
        let key_item = events[i];
        let key = trigger_sort_key(&key_item);
        let mut j = i;
        while j > 0 && trigger_sort_key(&events[j - 1]) > key {
            events[j] = events[j - 1];
            j -= 1;
        }
        events[j] = key_item;
        i += 1;
    }
}

/// Hot `16×16` polymetric 960-PPQ sequencer grid (`#![no_std]`, zero heap allocations).
#[derive(Clone, Eq, PartialEq, Debug)]
pub struct SequencerGrid {
    tracks: [[TrackSeqState; TRACK_COUNT]; RACK_COUNT],
    pub playing: bool,
    pub bpm_x100: u32,
    pub global_tick: u64,
    pub bar_length_ticks: u32,
    pub rack_muted_mask: u16,
    pub rack_solo_mask: u16,
    pub arm_mute: ArmMuteLatch,
    pub arranger: ArrangerRtState,
    pub live_rec: LiveRecState,
    pub fill_active: bool,
    pub rng: SeqRng,
    tick_frac_rem: u64,
    tick_frac_sample_rate: u32,
    pending_exclusive_rack: Option<RackId>,
    last_commit_report: Option<CommitReport>,
}

impl SequencerGrid {
    #[inline]
    pub const fn new() -> Self {
        Self {
            tracks: [[TrackSeqState::new(); TRACK_COUNT]; RACK_COUNT],
            playing: false,
            bpm_x100: DEFAULT_BPM_X100,
            global_tick: 0,
            bar_length_ticks: DEFAULT_BAR_LENGTH_TICKS,
            rack_muted_mask: 0,
            rack_solo_mask: 0,
            arm_mute: ArmMuteLatch::new(),
            arranger: ArrangerRtState::new(),
            live_rec: LiveRecState::new(),
            fill_active: false,
            rng: SeqRng::new(crate::rng::DEFAULT_RNG_SEED),
            tick_frac_rem: 0,
            tick_frac_sample_rate: 0,
            pending_exclusive_rack: None,
            last_commit_report: None,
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

    #[inline]
    pub const fn play(&mut self) {
        self.playing = true;
    }

    #[inline]
    pub const fn stop(&mut self) {
        self.playing = false;
    }

    pub const fn reset_transport(&mut self) {
        self.global_tick = 0;
        self.tick_frac_rem = 0;
        self.pending_exclusive_rack = None;
        self.last_commit_report = None;
        let mut r = 0usize;
        while r < RACK_COUNT {
            let mut t = 0usize;
            while t < TRACK_COUNT {
                self.tracks[r][t].pattern_start_ppq = 0;
                self.tracks[r][t].step_cursor = 0;
                self.tracks[r][t].tick_in_step = 0;
                self.tracks[r][t].total_ticks = 0;
                self.tracks[r][t].queued_pattern = None;
                t += 1;
            }
            r += 1;
        }
    }

    #[inline]
    pub const fn set_bpm_x100(&mut self, bpm_x100: u32) {
        self.bpm_x100 = clamp_bpm_x100(bpm_x100);
    }

    #[inline]
    pub const fn effective_bpm_x100(&self) -> u32 {
        clamp_bpm_x100(self.bpm_x100)
    }

    #[inline]
    pub const fn set_bar_length_ticks(&mut self, ticks: u32) {
        self.bar_length_ticks = if ticks == 0 {
            DEFAULT_BAR_LENGTH_TICKS
        } else {
            ticks
        };
    }

    #[inline]
    pub const fn effective_bar_length_ticks(&self) -> u64 {
        if self.bar_length_ticks == 0 {
            DEFAULT_BAR_LENGTH_TICKS as u64
        } else {
            self.bar_length_ticks as u64
        }
    }

    #[inline]
    pub const fn set_rng_seed(&mut self, seed: u64) {
        self.rng.set_seed(seed);
    }

    #[inline]
    pub const fn last_commit_report(&self) -> Option<CommitReport> {
        self.last_commit_report
    }

    #[inline]
    pub const fn take_last_commit_report(&mut self) -> Option<CommitReport> {
        let report = self.last_commit_report;
        self.last_commit_report = None;
        report
    }

    #[inline]
    pub const fn is_rack_muted(&self, rack: RackId) -> bool {
        ((self.rack_muted_mask >> rack.index()) & 1) != 0
    }

    #[inline]
    pub const fn set_rack_muted(&mut self, rack: RackId, muted: bool) {
        let bit = 1u16 << rack.index();
        if muted {
            self.rack_muted_mask |= bit;
        } else {
            self.rack_muted_mask &= !bit;
        }
    }

    #[inline]
    pub const fn toggle_rack_mute(&mut self, rack: RackId) {
        self.rack_muted_mask ^= 1u16 << rack.index();
    }

    /// Latch-aware Rack mute press: stages into `arm_mute` if armed, else toggles immediately.
    #[inline]
    pub const fn press_rack_mute(&mut self, rack: RackId) {
        if self.arm_mute.armed {
            self.arm_mute.stage_rack_toggle(rack);
        } else {
            self.toggle_rack_mute(rack);
        }
    }

    /// Latch-aware Track mute press: stages into `arm_mute` if armed, else toggles immediately.
    #[inline]
    pub const fn press_track_mute(&mut self, rack: RackId, track: TrackId) {
        if self.arm_mute.armed {
            self.arm_mute.stage_track_toggle(rack, track);
        } else {
            let st = &mut self.tracks[rack.index()][track.index()];
            st.muted = !st.muted;
        }
    }

    #[inline]
    pub const fn is_rack_solo(&self, rack: RackId) -> bool {
        ((self.rack_solo_mask >> rack.index()) & 1) != 0
    }

    #[inline]
    pub const fn set_rack_solo(&mut self, rack: RackId, solo: bool) {
        let bit = 1u16 << rack.index();
        if solo {
            self.rack_solo_mask |= bit;
        } else {
            self.rack_solo_mask &= !bit;
        }
    }

    #[inline]
    pub const fn toggle_rack_solo(&mut self, rack: RackId) {
        self.rack_solo_mask ^= 1u16 << rack.index();
    }

    #[inline]
    pub const fn is_rack_audible(&self, rack: RackId) -> bool {
        let bit = 1u16 << rack.index();
        if self.rack_solo_mask != 0 {
            (self.rack_solo_mask & bit) != 0
        } else {
            (self.rack_muted_mask & bit) == 0
        }
    }

    #[inline]
    pub const fn rack_has_track_solo(&self, rack: RackId) -> bool {
        let r = rack.index();
        let mut t = 0usize;
        while t < TRACK_COUNT {
            if self.tracks[r][t].solo {
                return true;
            }
            t += 1;
        }
        false
    }

    #[inline]
    pub const fn is_track_audible(&self, rack: RackId, track: TrackId) -> bool {
        if !self.is_rack_audible(rack) {
            return false;
        }
        let st = &self.tracks[rack.index()][track.index()];
        if self.rack_has_track_solo(rack) {
            st.solo
        } else {
            !st.muted
        }
    }

    #[inline]
    pub const fn set_track_muted(&mut self, rack: RackId, track: TrackId, muted: bool) {
        self.tracks[rack.index()][track.index()].muted = muted;
    }

    #[inline]
    pub const fn set_track_solo(&mut self, rack: RackId, track: TrackId, solo: bool) {
        self.tracks[rack.index()][track.index()].solo = solo;
    }

    #[inline]
    pub const fn toggle_track_solo(&mut self, rack: RackId, track: TrackId) {
        let st = &mut self.tracks[rack.index()][track.index()];
        st.solo = !st.solo;
    }

    #[inline]
    pub const fn set_track_choke_group(&mut self, rack: RackId, track: TrackId, group: u8) {
        self.tracks[rack.index()][track.index()].set_choke_group(group);
    }

    /// Returns a 16-bit mask of peer Tracks in the SAME Rack sharing `track`'s choke group (`1..=8`).
    ///
    /// Strictly isolated per Rack (`INV-V3-12`): Tracks in other Racks are never included.
    #[inline]
    pub const fn choke_peers_in_rack(&self, rack: RackId, track: TrackId) -> u16 {
        let r = rack.index();
        let t_idx = track.index();
        let group = clamp_choke_group(self.tracks[r][t_idx].choke_group);
        if group == 0 {
            return 0;
        }
        let mut mask = 0u16;
        let mut peer = 0usize;
        while peer < TRACK_COUNT {
            if peer != t_idx && clamp_choke_group(self.tracks[r][peer].choke_group) == group {
                mask |= 1u16 << peer;
            }
            peer += 1;
        }
        mask
    }

    /// Manually commits all staged Arm Mute Latch toggles immediately at `self.global_tick`.
    pub fn commit_arm_mute_now(&mut self) -> Option<CommitReport> {
        if !self.arm_mute.armed {
            return None;
        }
        let report = self.apply_arm_mute_commit(self.global_tick);
        self.last_commit_report = Some(report);
        Some(report)
    }

    /// Queues (or immediately applies) a 3-scope Pattern Launch (`WF-10`).
    pub fn queue_pattern_launch(
        &mut self,
        scope: PatternLaunchScope,
        pattern: PatternId,
        quantize: LaunchQuantize,
    ) {
        let pat_idx = pattern.get();
        let now_ppq = self.global_tick as i64;

        match quantize {
            LaunchQuantize::Immediate => {
                self.pending_exclusive_rack = None;
                self.for_scope_tracks_mut(scope, |st| {
                    let len = st.length_steps;
                    st.switch_pattern(pattern, len, now_ppq);
                });
            }
            LaunchQuantize::Bar | LaunchQuantize::Beat | LaunchQuantize::Exclusive => {
                self.for_scope_tracks_mut(scope, |st| {
                    st.queued_pattern = Some(pat_idx);
                    st.queued_quantize = quantize;
                });
                if quantize == LaunchQuantize::Exclusive {
                    match scope {
                        PatternLaunchScope::Rack(r) | PatternLaunchScope::Track(r, _) => {
                            self.pending_exclusive_rack = Some(r);
                        }
                        PatternLaunchScope::All => {
                            self.pending_exclusive_rack = None;
                        }
                    }
                } else {
                    self.pending_exclusive_rack = None;
                }
            }
        }
    }

    /// Enables or disables Fill mode for `TrigCondition::Fill` and `TrigCondition::NotFill`.
    #[inline]
    pub const fn set_fill_active(&mut self, active: bool) {
        self.fill_active = active;
    }

    #[inline]
    pub const fn is_fill_active(&self) -> bool {
        self.fill_active
    }

    /// Starts Song Mode playback from `section_idx`, saving pre-song racks & BPM for deterministic
    /// restoration on stop (prevents legacy Bug #4).
    pub fn start_song_from(&mut self, section_idx: usize) -> Option<ArrangerRtSection> {
        self.start_song_from_with_patterns(section_idx, |_r, _t, _p| None)
    }

    /// Starts Song Mode from `section_idx` and syncs track pattern metadata via `pattern_lookup`.
    pub fn start_song_from_with_patterns<'a, F>(
        &mut self,
        section_idx: usize,
        mut pattern_lookup: F,
    ) -> Option<ArrangerRtSection>
    where
        F: FnMut(RackId, TrackId, u8) -> Option<&'a PatternData>,
    {
        let current_active_racks_mask = !self.rack_muted_mask;
        let current_bpm = self.effective_bpm_x100();
        let sec = self.arranger.start_from_section(
            section_idx,
            current_active_racks_mask,
            current_bpm,
        )?;
        let _ = self.apply_arranger_section(
            sec.active_racks_mask,
            &sec.rack_patterns,
            sec.bpm_override,
            self.global_tick,
            &mut pattern_lookup,
        );
        self.play();
        Some(sec)
    }

    /// Reapplies the active Song Arranger section's rack mask, rack patterns and BPM override
    /// without resetting the bar/repeat counters or the saved pre-song state.
    pub fn reapply_current_arranger_section<'a, F>(&mut self, mut pattern_lookup: F) -> u16
    where
        F: FnMut(RackId, TrackId, u8) -> Option<&'a PatternData>,
    {
        let Some(sec) = self.arranger.active_section().copied() else {
            return 0;
        };
        self.apply_arranger_section(
            sec.active_racks_mask,
            &sec.rack_patterns,
            sec.bpm_override,
            self.global_tick,
            &mut pattern_lookup,
        )
    }

    /// Stops Song Mode and deterministically restores `pre_song_racks_mask` & `pre_song_bpm_x100`
    /// (prevents legacy Bug #4).
    pub fn stop_song(&mut self) -> Option<ArrangerStopRestore> {
        self.stop();
        let restore = self.arranger.stop()?;
        self.rack_muted_mask = restore.rack_muted_mask();
        self.bpm_x100 = clamp_bpm_x100(restore.restore_bpm_x100);
        Some(restore)
    }

    /// Processes a live pad press under `self.live_rec`:
    /// - Starts the sequencer automatically when `pad_starts_seq` is enabled and transport is stopped.
    /// - Clears the playhead step when `erase_held` is active.
    /// - Quantizes (1/4, 1/8, 1/16, 1/32, or OFF micro-timed) and writes step velocity, pitch,
    ///   gate, and `micro_offset_ticks` when recording is active.
    pub fn record_pad_hit(
        &mut self,
        rack: RackId,
        track: TrackId,
        hit: RecordHitInput,
        pattern: Option<&mut PatternData>,
    ) -> RecordHitOutcome {
        let mut outcome = RecordHitOutcome::noop();

        if self.live_rec.pad_starts_seq && !self.playing {
            self.play();
            outcome.started_sequencer = true;
            if self.live_rec.armed && matches!(self.live_rec.phase, RecPhase::Idle) {
                self.live_rec.phase = RecPhase::Recording;
            }
        }

        if !self.playing || !self.live_rec.is_recording_now() {
            return outcome;
        }

        if self.live_rec.erase_held {
            let len_steps = match pattern {
                Some(ref pat) => pat.clamped_length(),
                None => self.tracks[rack.index()][track.index()].length_steps,
            };
            let step = self.playhead_step_for_len(rack, track, len_steps);
            let st = &mut self.tracks[rack.index()][track.index()];
            LiveRecState::erase_step(pattern, &mut st.steps_mask, step);
            self.live_rec.last_erased_step = Some(step);
            outcome.erased_step = Some(step);
            return outcome;
        }

        let st = &mut self.tracks[rack.index()][track.index()];
        let rel_ticks = (self.global_tick as i64).saturating_sub(st.pattern_start_ppq);
        let len_steps = if let Some(ref pat) = pattern {
            pat.clamped_length()
        } else {
            st.length_steps
        };
        let q = quantize_tick_to_step(
            rel_ticks,
            len_steps,
            st.effective_step_div(),
            self.live_rec.quantize,
        );
        LiveRecState::write_step(
            pattern,
            &mut st.steps_mask,
            q.step,
            q.micro_offset_ticks,
            hit,
            self.live_rec.overdub,
        );
        outcome.wrote_step = Some(q.step);
        outcome.micro_offset_ticks = q.micro_offset_ticks;
        outcome
    }

    #[inline]
    fn playhead_step_for_len(&self, rack: RackId, track: TrackId, len_steps: u8) -> StepIdx {
        let st = &self.tracks[rack.index()][track.index()];
        let elapsed = (self.global_tick as i64).saturating_sub(st.pattern_start_ppq);
        let total_steps = elapsed.div_euclid(st.effective_step_div());
        let len = clamp_steps(len_steps) as i64;
        StepIdx::clamped(total_steps.rem_euclid(len) as u8)
    }

    /// Hold-ERASE helper: clears the step currently under the playhead for `(rack, track)`.
    pub fn erase_playhead_step(
        &mut self,
        rack: RackId,
        track: TrackId,
        pattern: Option<&mut PatternData>,
    ) -> Option<StepIdx> {
        if !self.live_rec.erase_held {
            return None;
        }
        let len_steps = match pattern {
            Some(ref pat) => pat.clamped_length(),
            None => self.tracks[rack.index()][track.index()].length_steps,
        };
        let step = self.playhead_step_for_len(rack, track, len_steps);
        let st = &mut self.tracks[rack.index()][track.index()];
        LiveRecState::erase_step(pattern, &mut st.steps_mask, step);
        self.live_rec.last_erased_step = Some(step);
        Some(step)
    }

    /// Advances the `16×16` sequencer grid by one audio block using built-in `TrackSeqState` masks.
    ///
    /// Returns the number of `SeqTrigger` events written into `out_events`.
    /// Any atomic `ArmMuteLatch` commit that occurred inside the block is accessible via
    /// [`SequencerGrid::last_commit_report`] / [`SequencerGrid::take_last_commit_report`].
    pub fn advance_block(
        &mut self,
        sample_frames: u32,
        sample_rate: u32,
        out_events: &mut [SeqTrigger],
    ) -> usize {
        self.advance_block_with_patterns(sample_frames, sample_rate, |_r, _t, _p| None, out_events)
            .triggers_emitted
    }

    /// Advances the `16×16` sequencer grid by one audio block with optional cold-bank `PatternData`.
    ///
    /// Zero heap allocations, `#![no_std]`, sample-accurate `sample_offset`, exact rational
    /// sub-tick accumulation (zero drift), polymeter `1..=64`, quantized 3-scope pattern switches,
    /// swing, micro-timing, probability, trig conditions (`Fill`, `NotFill`, `First`, `Pre`, `NotPre`,
    /// `Ratio`), `StepKind` (`Full`/`Half`/`ParamOnly`), ratchets, P-locks, motion lanes,
    /// Song Arranger RT progression, and atomic `ArmMuteLatch` commits on the exact bar/beat boundary.
    pub fn advance_block_with_patterns<'a, F>(
        &mut self,
        sample_frames: u32,
        sample_rate: u32,
        mut pattern_lookup: F,
        out_events: &mut [SeqTrigger],
    ) -> BlockAdvanceReport
    where
        F: FnMut(RackId, TrackId, u8) -> Option<&'a PatternData>,
    {
        if !self.playing || sample_frames == 0 || sample_rate == 0 {
            return BlockAdvanceReport::idle(self.global_tick);
        }

        if self.tick_frac_sample_rate != 0 && self.tick_frac_sample_rate != sample_rate {
            let scaled = (u128::from(self.tick_frac_rem) * u128::from(sample_rate))
                / u128::from(self.tick_frac_sample_rate);
            self.tick_frac_rem = scaled as u64;
        }
        self.tick_frac_sample_rate = sample_rate;

        let mut bpm = self.effective_bpm_x100();
        let denom = 6_000u128 * u128::from(sample_rate);
        let mut ticks_per_frame_num = u128::from(bpm) * u128::from(PPQ);

        let start_tick = self.global_tick;
        let start_rem = u128::from(self.tick_frac_rem).min(denom - 1);
        let start_pos = u128::from(start_tick) * denom + start_rem;
        let block_advance_num = u128::from(sample_frames) * ticks_per_frame_num;
        let mut end_pos = start_pos.saturating_add(block_advance_num);

        let mut end_tick = (end_pos / denom) as u64;
        let mut end_rem = (end_pos % denom) as u64;

        let t_first = if start_rem == 0 {
            start_tick
        } else {
            start_tick.saturating_add(1)
        };
        let mut t_last_excl = if end_rem == 0 {
            end_tick
        } else {
            end_tick.saturating_add(1)
        };

        let beat_len = u64::from(PPQ);
        let bar_len = self.effective_bar_length_ticks();

        let mut written = 0usize;
        let mut dropped = 0usize;
        let mut commit_report: Option<CommitReport> = None;
        let mut patterns_switched = 0u16;
        let mut arranger_event = ArrangerAdvanceEvent::None;
        let mut arranger_events_count = 0u16;
        let mut seg_origin_pos = start_pos;
        let mut seg_origin_frame_num: u128 = 0;
        let mut seg_origin_frame_den: u128 = 1;

        let mut cursor = t_first;
        while cursor < t_last_excl {
            let is_bar = cursor > 0 && (cursor % bar_len) == 0;
            let is_beat = cursor > 0 && (cursor % beat_len) == 0;

            if is_bar && self.arranger.playing {
                let ev = self.arranger.advance_bar();
                arranger_event = ev;
                arranger_events_count = arranger_events_count.saturating_add(1);
                match ev {
                    ArrangerAdvanceEvent::SectionChanged {
                        active_racks_mask,
                        rack_patterns,
                        bpm_override,
                        ..
                    } => {
                        patterns_switched =
                            patterns_switched.saturating_add(self.apply_arranger_section(
                                active_racks_mask,
                                &rack_patterns,
                                bpm_override,
                                cursor,
                                &mut pattern_lookup,
                            ));
                        let new_bpm = self.effective_bpm_x100();
                        if new_bpm != bpm {
                            let boundary_pos = u128::from(cursor) * denom;
                            let consumed = boundary_pos.saturating_sub(seg_origin_pos);
                            let old_tpf = ticks_per_frame_num;
                            let new_origin_num = seg_origin_frame_num
                                .saturating_mul(old_tpf)
                                .saturating_add(consumed.saturating_mul(seg_origin_frame_den));
                            let new_origin_den = seg_origin_frame_den.saturating_mul(old_tpf);
                            let (origin_num, origin_den) =
                                reduce_frac(new_origin_num, new_origin_den);
                            let new_tpf = u128::from(new_bpm) * u128::from(PPQ);
                            let remaining_num = u128::from(sample_frames)
                                .saturating_mul(origin_den)
                                .saturating_sub(origin_num);
                            let rem_new = remaining_num.saturating_mul(new_tpf) / origin_den;
                            seg_origin_frame_num = origin_num;
                            seg_origin_frame_den = origin_den;
                            seg_origin_pos = boundary_pos;
                            bpm = new_bpm;
                            ticks_per_frame_num = new_tpf;
                            end_pos = boundary_pos.saturating_add(rem_new);
                            end_tick = (end_pos / denom) as u64;
                            end_rem = (end_pos % denom) as u64;
                            t_last_excl = if end_rem == 0 {
                                end_tick
                            } else {
                                end_tick.saturating_add(1)
                            };
                        }
                    }
                    ArrangerAdvanceEvent::SongEnded {
                        restore_racks_mask,
                        restore_bpm_x100,
                    } => {
                        self.rack_muted_mask = !restore_racks_mask;
                        self.bpm_x100 = clamp_bpm_x100(restore_bpm_x100);
                        self.playing = false;
                        end_tick = cursor;
                        end_rem = 0;
                        break;
                    }
                    ArrangerAdvanceEvent::None
                    | ArrangerAdvanceEvent::BarAdvanced { .. }
                    | ArrangerAdvanceEvent::RepeatAdvanced { .. } => {}
                }
            }

            if self.should_commit_arm_mute(is_bar, is_beat) {
                let report = self.apply_arm_mute_commit(cursor);
                commit_report = Some(report);
            }

            if is_bar || is_beat {
                patterns_switched =
                    patterns_switched.saturating_add(self.apply_boundary_pattern_switches(
                        cursor,
                        is_bar,
                        is_beat,
                        &mut pattern_lookup,
                    ));
            }

            let next_beat = ((cursor / beat_len) + 1).saturating_mul(beat_len);
            let next_bar = ((cursor / bar_len) + 1).saturating_mul(bar_len);
            let seg_end = t_last_excl.min(next_beat).min(next_bar);

            for r in 0..RACK_COUNT {
                let rack = RackId::clamped(r as u8);
                let rack_audible = self.is_rack_audible(rack);

                for t in 0..TRACK_COUNT {
                    let track_id = TrackId::clamped(t as u8);
                    let pat_idx = self.tracks[r][t].pattern_index.min(PatternId::MAX);
                    let pat_opt = pattern_lookup(rack, track_id, pat_idx);

                    if let Some(pat) = pat_opt {
                        self.tracks[r][t].length_steps = pat.clamped_length();
                        self.tracks[r][t].swing_pct = pat.clamped_swing_pct();
                    }

                    if !rack_audible || !self.is_track_audible(rack, track_id) {
                        continue;
                    }

                    self.emit_track_triggers_in_window(
                        rack,
                        track_id,
                        pat_idx,
                        pat_opt,
                        cursor,
                        seg_end,
                        seg_origin_pos,
                        seg_origin_frame_num,
                        seg_origin_frame_den,
                        denom,
                        ticks_per_frame_num,
                        sample_frames,
                        out_events,
                        &mut written,
                        &mut dropped,
                    );
                }
            }

            cursor = seg_end;
        }

        self.global_tick = end_tick;
        self.tick_frac_rem = end_rem;
        let delta_ticks = end_tick.saturating_sub(start_tick);

        // Phase-lock EVERY track across ALL 16 Racks (including muted Racks — WF-10 / INV-V3-02).
        for rack_tracks in &mut self.tracks {
            for st in rack_tracks {
                st.total_ticks = st.total_ticks.saturating_add(delta_ticks);
                st.sync_cursor_to_tick(end_tick);
            }
        }

        if commit_report.is_some() {
            self.last_commit_report = commit_report;
        }

        sort_triggers_in_place(&mut out_events[..written]);

        BlockAdvanceReport {
            triggers_emitted: written,
            dropped_triggers: dropped,
            commit_report,
            patterns_switched,
            arranger_event,
            arranger_events_count,
            start_tick,
            end_tick,
        }
    }

    fn apply_arranger_section<'a, F>(
        &mut self,
        active_racks_mask: u16,
        rack_patterns: &[u8; RACK_COUNT],
        bpm_override: Option<u16>,
        now_tick: u64,
        pattern_lookup: &mut F,
    ) -> u16
    where
        F: FnMut(RackId, TrackId, u8) -> Option<&'a PatternData>,
    {
        self.rack_muted_mask = !active_racks_mask;
        self.bpm_x100 = match bpm_override {
            Some(ov) => clamp_bpm_x100(u32::from(ov)),
            None => clamp_bpm_x100(self.arranger.pre_song_bpm_x100),
        };

        let mut switched = 0u16;
        let now_ppq = now_tick as i64;
        for (r, rack_tracks) in self.tracks.iter_mut().enumerate() {
            let rack = RackId::clamped(r as u8);
            let target_pat = PatternId::clamped(rack_patterns[r]);
            for (t, st) in rack_tracks.iter_mut().enumerate() {
                let track_id = TrackId::clamped(t as u8);
                let derived = pattern_lookup(rack, track_id, target_pat.get()).map(|pat| {
                    (
                        pat.clamped_length(),
                        pat.clamped_swing_pct(),
                        pat.active_steps_mask(),
                    )
                });
                let new_len = match derived {
                    Some((len, _, _)) => len,
                    None => st.length_steps,
                };
                if st.pattern_index != target_pat.get() {
                    st.switch_pattern(target_pat, new_len, now_ppq);
                    switched = switched.saturating_add(1);
                } else {
                    st.pattern = target_pat;
                    st.set_length_steps(new_len);
                }
                if let Some((len, swing, mask)) = derived {
                    st.length_steps = len;
                    st.swing_pct = swing;
                    st.steps_mask = mask;
                }
            }
        }
        switched
    }

    #[inline]
    fn for_scope_tracks_mut<F>(&mut self, scope: PatternLaunchScope, mut f: F)
    where
        F: FnMut(&mut TrackSeqState),
    {
        match scope {
            PatternLaunchScope::All => {
                for rack_tracks in &mut self.tracks {
                    for st in rack_tracks {
                        f(st);
                    }
                }
            }
            PatternLaunchScope::Rack(rack) => {
                for st in &mut self.tracks[rack.index()] {
                    f(st);
                }
            }
            PatternLaunchScope::Track(rack, track) => {
                f(&mut self.tracks[rack.index()][track.index()]);
            }
        }
    }

    #[inline]
    const fn should_commit_arm_mute(&self, is_bar: bool, is_beat: bool) -> bool {
        if !self.arm_mute.armed || !self.arm_mute.has_staged_changes() {
            return false;
        }
        match self.arm_mute.commit_quantize {
            LaunchQuantize::Immediate => true,
            LaunchQuantize::Beat => is_beat,
            LaunchQuantize::Bar | LaunchQuantize::Exclusive => is_bar,
        }
    }

    fn apply_arm_mute_commit(&mut self, committed_at_tick: u64) -> CommitReport {
        let report = self.arm_mute.take_commit(committed_at_tick);
        self.rack_muted_mask ^= report.racks_toggled;
        for (rack_tracks, &mask) in self.tracks.iter_mut().zip(report.tracks_toggled.iter()) {
            if mask == 0 {
                continue;
            }
            for (t, st) in rack_tracks.iter_mut().enumerate() {
                if ((mask >> t) & 1) != 0 {
                    st.muted = !st.muted;
                }
            }
        }
        report
    }

    fn apply_boundary_pattern_switches<'a, F>(
        &mut self,
        boundary_tick: u64,
        is_bar: bool,
        is_beat: bool,
        pattern_lookup: &mut F,
    ) -> u16
    where
        F: FnMut(RackId, TrackId, u8) -> Option<&'a PatternData>,
    {
        let mut switched = 0u16;
        let now_ppq = boundary_tick as i64;

        for (r, rack_tracks) in self.tracks.iter_mut().enumerate() {
            let rack = RackId::clamped(r as u8);
            for (t, st) in rack_tracks.iter_mut().enumerate() {
                let Some(queued_raw) = st.queued_pattern else {
                    continue;
                };
                let due = match st.queued_quantize {
                    LaunchQuantize::Immediate => true,
                    LaunchQuantize::Beat => is_beat,
                    LaunchQuantize::Bar | LaunchQuantize::Exclusive => is_bar,
                };
                if !due {
                    continue;
                }

                let track_id = TrackId::clamped(t as u8);
                let target_pat = PatternId::clamped(queued_raw);
                let derived = pattern_lookup(rack, track_id, target_pat.get()).map(|pat| {
                    (
                        pat.clamped_length(),
                        pat.clamped_swing_pct(),
                        pat.active_steps_mask(),
                    )
                });
                let new_len = match derived {
                    Some((len, _, _)) => len,
                    None => st.length_steps,
                };

                st.switch_pattern(target_pat, new_len, now_ppq);
                if let Some((len, swing, mask)) = derived {
                    st.length_steps = len;
                    st.swing_pct = swing;
                    st.steps_mask = mask;
                }
                switched = switched.saturating_add(1);
            }
        }

        if is_bar {
            if let Some(excl_rack) = self.pending_exclusive_rack.take() {
                self.rack_muted_mask = !(1u16 << excl_rack.index());
            }
        }

        switched
    }

    /// Pure, block-size-invariant evaluation of `TrigCondition` (including `Pre`/`NotPre` chains)
    /// and deterministic xorshift64 step probability for step index `k`.
    #[allow(clippy::too_many_arguments)]
    fn step_condition_and_prob_pass(
        &self,
        rack: RackId,
        track_id: TrackId,
        pat_idx: u8,
        pat_opt: Option<&PatternData>,
        step_ev: &StepEvent,
        k: i64,
        len_steps: i64,
        pattern_start_ppq: i64,
    ) -> bool {
        let loop_iter = k.div_euclid(len_steps) as u64;
        let cond = step_ev.condition.sanitized();

        let cond_pass = if !cond.depends_on_prev() {
            cond.evaluate(loop_iter, self.fill_active, false)
        } else if let Some(pat) = pat_opt {
            // Resolve `Pre`/`NotPre` purely by scanning backwards up to `len_steps` steps for the
            // nearest active conditional/probability anchor, then walking forward through any
            // intervening `Pre`/`NotPre` chain. Zero mutable state => 100% block-size invariant.
            let lookback_start = (k - len_steps).max(0);
            let mut anchor_k: Option<i64> = None;
            let mut scan = k - 1;
            while scan >= lookback_start {
                let s_idx = StepIdx::clamped(scan.rem_euclid(len_steps) as u8);
                let prev_ev = pat.steps[s_idx.index()];
                if prev_ev.effective_kind().is_active()
                    && prev_ev.has_condition_or_prob()
                    && !prev_ev.condition.depends_on_prev()
                {
                    anchor_k = Some(scan);
                    break;
                }
                scan -= 1;
            }

            let mut prev_passed = false;
            let walk_start = match anchor_k {
                Some(a) => a,
                None => lookback_start,
            };
            let mut cur = walk_start;
            while cur < k {
                let s_idx = StepIdx::clamped(cur.rem_euclid(len_steps) as u8);
                let cur_ev = pat.steps[s_idx.index()];
                if cur_ev.effective_kind().is_active() && cur_ev.has_condition_or_prob() {
                    let cur_loop = cur.div_euclid(len_steps) as u64;
                    let cur_cond = cur_ev.condition.sanitized();
                    let c_ok = cur_cond.evaluate(cur_loop, self.fill_active, prev_passed);
                    let p_ok = if c_ok {
                        self.rng.step_probability_pass(
                            rack,
                            track_id,
                            pat_idx,
                            cur as u64,
                            pattern_start_ppq,
                            cur_ev.clamped_probability(),
                        )
                    } else {
                        false
                    };
                    prev_passed = p_ok;
                }
                cur += 1;
            }

            cond.evaluate(loop_iter, self.fill_active, prev_passed)
        } else {
            cond.evaluate(loop_iter, self.fill_active, false)
        };

        if !cond_pass {
            return false;
        }

        self.rng.step_probability_pass(
            rack,
            track_id,
            pat_idx,
            k as u64,
            pattern_start_ppq,
            step_ev.clamped_probability(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_track_triggers_in_window(
        &self,
        rack: RackId,
        track_id: TrackId,
        pat_idx: u8,
        pat_opt: Option<&PatternData>,
        seg_start: u64,
        seg_end: u64,
        start_pos: u128,
        start_frame_num: u128,
        start_frame_den: u128,
        denom: u128,
        ticks_per_frame_num: u128,
        sample_frames: u32,
        out_events: &mut [SeqTrigger],
        written: &mut usize,
        dropped: &mut usize,
    ) {
        let st = &self.tracks[rack.index()][track_id.index()];
        let step_div = st.effective_step_div();
        let len_steps = clamp_steps(st.length_steps) as i64;
        let swing_pct = clamp_swing_pct(st.swing_pct);
        let pattern_start_ppq = st.pattern_start_ppq;
        let choke_group = clamp_choke_group(st.choke_group);

        let seg_start_i64 = seg_start as i64;
        let seg_end_i64 = seg_end as i64;
        let max_pos = step_div.saturating_mul(2).saturating_add(120);

        let k_min = seg_start_i64
            .saturating_sub(pattern_start_ppq)
            .saturating_sub(max_pos)
            .div_euclid(step_div)
            .max(0);
        let k_max = seg_end_i64
            .saturating_sub(1)
            .saturating_sub(pattern_start_ppq)
            .saturating_add(120)
            .div_euclid(step_div);

        if k_max < k_min {
            return;
        }

        let half_step_neg = -(step_div / 2);
        let half_step_pos = (step_div - 1) / 2;
        let step_div_u64 = step_div as u64;
        let max_frame_u128 = u128::from(sample_frames.saturating_sub(1)).min(u128::from(u16::MAX));

        let mut k = k_min;
        while k <= k_max {
            let pat_step_u8 = k.rem_euclid(len_steps) as u8;
            let step_idx = StepIdx::clamped(pat_step_u8);

            let (step_ev, motion_values) = if let Some(pat) = pat_opt {
                let ev = pat.steps[step_idx.index()];
                if !ev.effective_kind().is_active() {
                    k += 1;
                    continue;
                }
                (ev.sanitized(), pat.motion_snapshot(step_idx))
            } else {
                if !st.is_step_active(step_idx) {
                    k += 1;
                    continue;
                }
                let mut ev = StepEvent::trigger(DEFAULT_VELOCITY);
                ev.gate_ticks = step_div_u64.min(u64::from(u16::MAX)) as u16;
                (ev, [0u8; MOTION_LANE_COUNT])
            };

            let nom_tick = pattern_start_ppq.saturating_add(k.saturating_mul(step_div));
            let swing_off = swing_offset_ticks(pat_step_u8, swing_pct, step_div);
            let raw_micro = i64::from(clamp_micro_offset(step_ev.micro_offset_ticks));
            let micro_off = if step_div < DEFAULT_STEP_DIV_PPQ {
                raw_micro.clamp(half_step_neg, half_step_pos)
            } else {
                raw_micro
            };

            let base_tick = nom_tick
                .saturating_add(swing_off)
                .saturating_add(micro_off)
                .max(pattern_start_ppq)
                .max(0) as u64;

            if base_tick >= seg_end || base_tick.saturating_add(step_div_u64) <= seg_start {
                k += 1;
                continue;
            }

            if !self.step_condition_and_prob_pass(
                rack,
                track_id,
                pat_idx,
                pat_opt,
                &step_ev,
                k,
                len_steps,
                pattern_start_ppq,
            ) {
                k += 1;
                continue;
            }

            let step_kind = step_ev.effective_kind();
            let (ratchet, sub_gate, emit_velocity) = match step_kind {
                StepKind::Off => {
                    k += 1;
                    continue;
                }
                StepKind::ParamOnly => (1u8, 0u16, 0u8),
                StepKind::Tie => (
                    1u8,
                    if step_ev.gate_ticks > 0 {
                        step_ev.gate_ticks
                    } else {
                        step_div_u64.min(u64::from(u16::MAX)) as u16
                    },
                    0u8,
                ),
                StepKind::Full | StepKind::Half => {
                    let r = step_ev.clamped_ratchet();
                    let sg = if r > 1 && step_ev.gate_ticks > 0 {
                        (step_ev.gate_ticks / u16::from(r)).max(1)
                    } else {
                        step_ev.gate_ticks
                    };
                    (r, sg, step_ev.effective_velocity())
                }
            };

            let spacing = step_ev.retrigger_speed.spacing_ticks(step_div_u64, ratchet);
            let mut j = 0u8;
            while j < ratchet {
                let sub_tick = if step_ev.retrigger_speed == crate::pattern::RetriggerSpeed::Step1 {
                    let sub_offset = ((u128::from(j) * u128::from(step_div_u64))
                        / u128::from(ratchet.max(1)))
                    .min(u128::from(u64::MAX)) as u64;
                    base_tick.saturating_add(sub_offset)
                } else {
                    base_tick.saturating_add(u64::from(j).saturating_mul(spacing))
                };
                if sub_tick >= seg_start && sub_tick < seg_end {
                    let event_pos = u128::from(sub_tick) * denom;
                    let delta_pos = event_pos.saturating_sub(start_pos);
                    let frame_num = start_frame_num
                        .saturating_mul(ticks_per_frame_num)
                        .saturating_add(delta_pos.saturating_mul(start_frame_den));
                    let frame_den = start_frame_den.saturating_mul(ticks_per_frame_num);
                    let sample_offset = (frame_num / frame_den.max(1)).min(max_frame_u128) as u16;

                    if *written < out_events.len() {
                        out_events[*written] = SeqTrigger {
                            rack,
                            track: track_id,
                            pattern: PatternId::clamped(pat_idx),
                            step: step_idx,
                            step_kind,
                            sample_offset,
                            tick: sub_tick,
                            velocity: emit_velocity,
                            pitch_semitones: step_ev.clamped_pitch(),
                            gate_ticks: sub_gate,
                            choke_group,
                            ratchet_index: j,
                            ratchet_count: ratchet,
                            plock_mask: step_ev.plock_mask,
                            plock_values: step_ev.plock_values,
                            motion_values,
                            audible: true,
                        };
                        *written += 1;
                    } else {
                        *dropped = dropped.saturating_add(1);
                    }
                }
                j += 1;
            }

            k += 1;
        }
    }
}

impl Default for SequencerGrid {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod wave3_audit_tests {
    use super::*;

    #[test]
    fn reapply_same_arranger_pattern_preserves_phase_and_updates_meta() {
        let mut grid = SequencerGrid::new();
        grid.tracks[0][0].pattern_index = 3;
        grid.tracks[0][0].pattern = PatternId::from_const(3);
        grid.tracks[0][0].pattern_start_ppq = 500;
        grid.tracks[0][0].step_cursor = 2;
        grid.tracks[0][0].tick_in_step = 77;

        let mut pat = PatternData::new();
        pat.set_length_steps(8);
        pat.set_swing_pct(55);
        for idx in [0usize, 3, 7] {
            pat.steps[idx] = StepEvent::trigger(100);
        }
        let expected_mask = pat.active_steps_mask();
        let mut patterns = [0u8; RACK_COUNT];
        patterns[0] = 3;
        let switched =
            grid.apply_arranger_section(0x0001, &patterns, Some(13_000), 99_999, &mut |_, _, _| {
                Some(&pat)
            });
        assert_eq!(switched, 15);
        let st = &grid.tracks[0][0];
        assert_eq!(st.pattern_index, 3);
        assert_eq!(st.pattern_start_ppq, 500);
        assert_eq!(st.step_cursor, 2);
        assert_eq!(st.tick_in_step, 77);
        assert_eq!(st.length_steps, 8);
        assert_eq!(st.swing_pct, 55);
        assert_eq!(st.steps_mask, expected_mask);
    }

    #[test]
    fn pattern_len_ppq_saturates_on_extreme_step_div() {
        let mut st = TrackSeqState::new();
        st.length_steps = 16;
        st.step_div_ppq = i64::MAX;
        assert_eq!(st.pattern_len_ppq(), i64::MAX);

        st.length_steps = 255;
        st.step_div_ppq = i64::MAX;
        assert_eq!(st.pattern_len_ppq(), i64::MAX);
    }

    #[test]
    fn step1_retrigger_ratchet_widens_without_overflow_at_max_step_div() {
        let mut grid = SequencerGrid::new();
        let rack = RackId::ZERO;
        let track = TrackId::ZERO;
        grid.track_mut(rack, track).step_div_ppq = i64::MAX;

        let mut pat = PatternData::new();
        pat.set_length_steps(16);
        let mut ev = StepEvent::trigger(100);
        ev.ratchet = 4;
        ev.retrigger_speed = crate::pattern::RetriggerSpeed::Step1;
        pat.set_step(StepIdx::ZERO, ev);

        let mut out = [SeqTrigger::default(); 16];
        let mut written = 0usize;
        let mut dropped = 0usize;
        grid.emit_track_triggers_in_window(
            rack,
            track,
            0,
            Some(&pat),
            0,
            i64::MAX as u64,
            0,
            0,
            1,
            1,
            1,
            100,
            &mut out,
            &mut written,
            &mut dropped,
        );

        assert_eq!(written, 4);
        assert_eq!(dropped, 0);
        for (j, ev) in out[..written].iter().enumerate() {
            assert_eq!(ev.ratchet_index, j as u8);
            assert_eq!(ev.ratchet_count, 4);
            if j > 0 {
                assert!(ev.tick > out[j - 1].tick);
            }
        }
        let step_div_u64 = i64::MAX as u64;
        for (j, ev) in out[..written].iter().enumerate() {
            let expected = ((u128::from(j as u64) * u128::from(step_div_u64)) / 4u128)
                .min(u128::from(u64::MAX)) as u64;
            assert_eq!(ev.tick, expected);
        }
    }

    #[test]
    fn nonexclusive_launch_clears_pending_exclusive_rack() {
        let mut grid = SequencerGrid::new();
        let r0 = RackId::from_const(0);
        let r1 = RackId::from_const(1);
        grid.play();

        grid.queue_pattern_launch(
            PatternLaunchScope::Rack(r1),
            PatternId::from_const(3),
            LaunchQuantize::Exclusive,
        );
        assert_eq!(grid.pending_exclusive_rack, Some(r1));

        grid.queue_pattern_launch(
            PatternLaunchScope::Rack(r1),
            PatternId::from_const(1),
            LaunchQuantize::Bar,
        );
        assert_eq!(grid.pending_exclusive_rack, None);

        let mut out = [SeqTrigger::empty(); 16];
        let _ = grid.advance_block_with_patterns(44_100 * 2 + 64, 44_100, |_, _, _| None, &mut out);
        assert_eq!(grid.rack_muted_mask, 0);
        assert!(grid.is_rack_audible(r0));
        assert!(grid.is_rack_audible(r1));

        grid.queue_pattern_launch(
            PatternLaunchScope::Rack(r1),
            PatternId::from_const(3),
            LaunchQuantize::Exclusive,
        );
        assert_eq!(grid.pending_exclusive_rack, Some(r1));
        grid.queue_pattern_launch(
            PatternLaunchScope::Rack(r1),
            PatternId::from_const(2),
            LaunchQuantize::Immediate,
        );
        assert_eq!(grid.pending_exclusive_rack, None);
    }
}
