#![no_std]
#![forbid(unsafe_code)]

pub mod arranger_rt;
pub mod grid;
pub mod latch;
pub mod live_rec;
pub mod note_off;
pub mod pattern;
pub mod rng;
pub mod scale;

pub use arranger_rt::{
    clamp_bpm_override, clamp_section_bars, clamp_section_repeats, ArrangerAdvanceEvent,
    ArrangerRtSection, ArrangerRtState, ArrangerStopRestore, DEFAULT_SECTION_BARS,
    DEFAULT_SECTION_REPEATS, MAX_ARRANGER_RT_SECTIONS, MAX_SECTION_BARS, MAX_SECTION_REPEATS,
    MIN_SECTION_BARS, MIN_SECTION_REPEATS,
};
pub use grid::{
    clamp_bpm_x100, BlockAdvanceReport, SeqTrigger, SequencerGrid, TrackSeqState,
    DEFAULT_BAR_LENGTH_TICKS, DEFAULT_BPM_X100, MAX_BPM_X100, MIN_BPM_X100,
};
pub use latch::{ArmMuteLatch, CommitReport, LaunchQuantize, PatternLaunchScope};
pub use live_rec::{
    clamp_pre_count_bars, quantize_tick_to_step, LiveRecState, PreCountTickResult,
    QuantizedStepPos, RecPhase, RecordHitInput, RecordHitOutcome, RecordQuantize,
    MAX_PRE_COUNT_BARS,
};
pub use note_off::{gate_ticks_to_samples, NoteOffEvent, NoteOffScheduler, MAX_PENDING_NOTE_OFFS};
pub use pattern::{
    clamp_choke_group, clamp_micro_offset, clamp_pitch_semitones, clamp_probability, clamp_ratchet,
    clamp_steps, clamp_swing_pct, clamp_velocity, euclidean_mask, rotate_step_mask,
    swing_offset_ticks, BarClipboard, LockChange, LockRenderValue, LockRuntimeState, PatternData,
    RetriggerSpeed, StepClipboard, StepEvent, StepKind, StepLock, StepLockBank, StepLockIter,
    TrigCondition, BAR_STEPS, DEFAULT_PATTERN_STEPS, DEFAULT_STEP_DIV_PPQ, DEFAULT_VELOCITY,
    MAX_BAR_INDEX, MAX_CHOKE_GROUP, MAX_MICRO_OFFSET_TICKS, MAX_PATTERN_STEPS, MAX_PITCH_SEMITONES,
    MAX_PROBABILITY, MAX_RATCHET, MAX_RATIO_DENOM, MAX_STEP_LOCKS, MAX_SWING_PCT, MAX_VELOCITY,
    MIN_MICRO_OFFSET_TICKS, MIN_PATTERN_STEPS, MIN_PITCH_SEMITONES, MIN_RATCHET, MIN_RATIO_DENOM,
    MIN_SWING_PCT, MIN_VELOCITY, MOTION_LANE_COUNT, PLOCK_PARAM_COUNT, PLOCK_VALID_MASK, PPQ,
    STEP_TICKS,
};
pub use rng::{SeqRng, DEFAULT_RNG_SEED};
pub use scale::{
    clamp_octave_shift, normalize_root, note_name, ChordType, ChordVoicing, ScaleEngine, ScaleKind,
    ScaleType, ALL_SCALES, DEFAULT_BASE_MIDI_NOTE, MAX_CHORD_INVERSION, MAX_CHORD_VOICES,
    MAX_MIDI_NOTE, MAX_OCTAVE_SHIFT, MIN_OCTAVE_SHIFT, SCALE_COUNT,
};

#[cfg(test)]
mod tests {
    use sp16_core::{PatternId, RackId, StepIdx, TrackId};

    use super::*;

    const SR: u32 = 44_100;
    const BLOCK: u32 = 64;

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

    #[test]
    fn step_event_and_pattern_data_clamping_and_plocks() {
        let mut ev = StepEvent::trigger(0);
        assert!(ev.active);
        assert_eq!(ev.velocity, MIN_VELOCITY);

        ev.set_velocity(200);
        assert_eq!(ev.velocity, MAX_VELOCITY);

        ev.set_probability(150);
        assert_eq!(ev.probability, MAX_PROBABILITY);

        ev.set_micro_offset(-500);
        assert_eq!(ev.micro_offset_ticks, MIN_MICRO_OFFSET_TICKS);
        ev.set_micro_offset(500);
        assert_eq!(ev.micro_offset_ticks, MAX_MICRO_OFFSET_TICKS);

        ev.set_ratchet(0);
        assert_eq!(ev.ratchet, MIN_RATCHET);
        ev.set_ratchet(20);
        assert_eq!(ev.ratchet, MAX_RATCHET);

        ev.set_pitch_semitones(-100);
        assert_eq!(ev.pitch_semitones, MIN_PITCH_SEMITONES);
        ev.set_pitch_semitones(100);
        assert_eq!(ev.pitch_semitones, MAX_PITCH_SEMITONES);

        assert!(ev.set_plock(0, 0.75));
        assert!(ev.set_plock(5, -12.5));
        assert!(!ev.set_plock(6, 1.0));
        assert!(!ev.set_plock(2, f32::NAN));
        assert!(!ev.set_plock(2, f32::INFINITY));
        assert!(ev.has_plock(0));
        assert!(ev.has_plock(5));
        assert!(!ev.has_plock(2));
        assert_eq!(ev.plock_mask, 0b10_0001);

        ev.plock_values[1] = f32::NAN;
        ev.plock_mask = 0xFF;
        let clean = ev.sanitized();
        assert_eq!(clean.plock_mask, PLOCK_VALID_MASK);
        assert_eq!(clean.plock_values[1], 0.0);

        ev.clear_all_plocks();
        assert!(ev.active);
        assert_eq!(ev.plock_mask, 0);
        assert_eq!(ev.plock_values, [0.0; PLOCK_PARAM_COUNT]);

        let mut pat = PatternData::new();
        pat.set_length_steps(0);
        assert_eq!(pat.length_steps, 1);
        pat.set_length_steps(100);
        assert_eq!(pat.length_steps, 64);

        pat.set_swing_pct(20);
        assert_eq!(pat.swing_pct, 50);
        pat.set_swing_pct(95);
        assert_eq!(pat.swing_pct, 75);

        assert_eq!(swing_offset_ticks(0, 75, 240), 0);
        assert_eq!(swing_offset_ticks(1, 50, 240), 0);
        assert_eq!(swing_offset_ticks(1, 66, 240), 76);
        assert_eq!(swing_offset_ticks(1, 75, 240), 120);

        let s3 = StepIdx::from_const(3);
        assert!(pat.set_motion(2, s3, 199));
        assert!(!pat.set_motion(6, s3, 10));
        assert_eq!(pat.motion_at(2, s3), 199);
        assert_eq!(pat.motion_at(6, s3), 0);
        assert_eq!(pat.motion_snapshot(s3), [0, 0, 199, 0, 0, 0]);
    }

    #[test]
    fn muted_racks_stay_phase_locked_with_zero_drift_and_emit_no_triggers() {
        let mut grid = SequencerGrid::new();
        let r0 = RackId::from_const(0);
        let r1 = RackId::from_const(1);
        let t0 = TrackId::from_const(0);

        // Both racks have identical 12-step polymeter patterns on step 0 and step 6.
        for r in [r0, r1] {
            let st = grid.track_mut(r, t0);
            st.set_length_steps(12);
            st.toggle_step(StepIdx::from_const(0));
            st.toggle_step(StepIdx::from_const(6));
        }

        // Mute Rack 1 before starting playback.
        grid.set_rack_muted(r1, true);
        grid.set_bpm_x100(12_000);
        grid.play();

        let mut buf = [SeqTrigger::empty(); 64];
        let mut r0_hits = 0usize;
        let mut r1_hits_while_muted = 0usize;

        // Advance 2 full seconds (4 beats = 3840 ticks = 16 steps = 1 full 12-step loop + 4 steps)
        // in 64-frame RT blocks.
        let mut total_samples = 0u32;
        while total_samples < SR * 2 {
            let n = grid.advance_block(BLOCK, SR, &mut buf);
            for ev in &buf[..n] {
                assert!(ev.audible);
                assert!(u32::from(ev.sample_offset) < BLOCK);
                if ev.rack == r0 {
                    r0_hits += 1;
                } else if ev.rack == r1 {
                    r1_hits_while_muted += 1;
                }
            }
            total_samples += BLOCK;
        }

        assert!(r0_hits >= 3);
        assert_eq!(r1_hits_while_muted, 0);

        // Phase-lock invariant: muted Rack 1 has EXACT same cursor, tick_in_step, and total_ticks!
        assert_eq!(
            grid.track(r1, t0).step_cursor,
            grid.track(r0, t0).step_cursor
        );
        assert_eq!(
            grid.track(r1, t0).tick_in_step,
            grid.track(r0, t0).tick_in_step
        );
        assert_eq!(
            grid.track(r1, t0).total_ticks,
            grid.track(r0, t0).total_ticks
        );
        assert_eq!(grid.track(r1, t0).total_ticks, grid.global_tick);

        // Unmute Rack 1 and verify both racks emit identical synchronized triggers going forward.
        grid.set_rack_muted(r1, false);
        let mut r0_after = 0usize;
        let mut r1_after = 0usize;
        for _ in 0..1_400 {
            let n = grid.advance_block(BLOCK, SR, &mut buf);
            for ev in &buf[..n] {
                if ev.rack == r0 {
                    r0_after += 1;
                } else if ev.rack == r1 {
                    r1_after += 1;
                }
            }
        }
        assert!(r0_after >= 2);
        assert_eq!(r0_after, r1_after);
    }

    #[test]
    fn three_scope_quantized_pattern_launch_and_polymeter_wf10() {
        let mut grid = SequencerGrid::new();
        let r0 = RackId::from_const(0);
        let r1 = RackId::from_const(1);
        let t0 = TrackId::from_const(0);
        let t3 = TrackId::from_const(3);

        // T04 (index 3) in R02 uses 12-step polymeter against 16-step peers.
        grid.track_mut(r1, t3).set_length_steps(12);
        grid.track_mut(r1, t3).toggle_step(StepIdx::from_const(0));
        grid.track_mut(r0, t0).toggle_step(StepIdx::from_const(0));
        grid.track_mut(r1, t0).toggle_step(StepIdx::from_const(0));

        grid.set_bpm_x100(12_000);
        grid.play();

        // Queue Rack(R02) -> P03 (index 2) on Bar boundary, and Track(R01, T04) -> P05 on Beat.
        grid.queue_pattern_launch(
            PatternLaunchScope::Rack(r1),
            PatternId::from_const(2),
            LaunchQuantize::Bar,
        );
        grid.queue_pattern_launch(
            PatternLaunchScope::Track(r0, t3),
            PatternId::from_const(4),
            LaunchQuantize::Beat,
        );

        let mut buf = [SeqTrigger::empty(); 64];
        let mut t3_r1_ticks = [0u64; 8];
        let mut t3_r1_count = 0usize;
        let mut switched_beat_checked = false;
        let mut switched_bar_checked = false;

        // Advance slightly over 1 bar (3840 ticks = 2.0 s at 120 BPM).
        for _ in 0..1_500 {
            let rep = grid.advance_block_with_patterns(BLOCK, SR, |_, _, _| None, &mut buf);
            for ev in &buf[..rep.triggers_emitted] {
                if ev.rack == r1 && ev.track == t3 && t3_r1_count < t3_r1_ticks.len() {
                    t3_r1_ticks[t3_r1_count] = ev.tick;
                    t3_r1_count += 1;
                }
            }

            if rep.end_tick >= 960 && !switched_beat_checked {
                switched_beat_checked = true;
                // Beat switch applied ONLY to (R01, T04).
                assert_eq!(grid.track(r0, t3).pattern_index, 4);
                assert_eq!(grid.track(r0, t3).pattern_start_ppq, 960);
                assert_eq!(grid.track(r0, t0).pattern_index, 0);
                // R02 bar-quantized switch has NOT fired yet.
                assert_eq!(grid.track(r1, t0).pattern_index, 0);
                assert_eq!(grid.track(r1, t0).queued_pattern, Some(2));
            }

            if rep.end_tick >= 3_840 && !switched_bar_checked {
                switched_bar_checked = true;
                // ALL 16 tracks of R02 switched to P03 at tick 3840; R01 T01 stayed on P01.
                for t in 0..16u8 {
                    let st = grid.track(r1, TrackId::clamped(t));
                    assert_eq!(st.pattern_index, 2);
                    assert_eq!(st.pattern, PatternId::from_const(2));
                    assert_eq!(st.queued_pattern, None);
                    assert_eq!(st.pattern_start_ppq, 3_840);
                }
                assert_eq!(grid.track(r0, t0).pattern_index, 0);
            }
        }

        assert!(switched_beat_checked);
        assert!(switched_bar_checked);
        // R02 T04 (12-step polymeter) fired at tick 0, wrapped at tick 2880 (12*240).
        // At the bar switch 3840 the pattern lookup is None, so stale steps_mask is cleared
        // (no stale trigger from the previous pattern).
        assert_eq!(t3_r1_count, 2);
        assert_eq!(t3_r1_ticks[0], 0);
        assert_eq!(t3_r1_ticks[1], 2_880);
        assert_eq!(grid.track(r1, t3).steps_mask, 0);
        assert_eq!(grid.track(r1, t3).swing_pct, MIN_SWING_PCT);
    }

    #[test]
    fn arm_mute_latch_atomic_bar_commit_and_solo_isolation_wf11() {
        let mut grid = SequencerGrid::new();
        let r0 = RackId::from_const(0);
        let r1 = RackId::from_const(1);
        let r3 = RackId::from_const(3);
        let t0 = TrackId::from_const(0);

        // Initial state: R01 muted, R02 audible, R04 muted.
        grid.set_rack_muted(r0, true);
        grid.set_rack_muted(r1, false);
        grid.set_rack_muted(r3, true);

        for r in [r0, r1, r3] {
            grid.track_mut(r, t0).toggle_step(StepIdx::from_const(0));
        }

        // Unarmed stage calls must be no-ops.
        grid.arm_mute.stage_rack_toggle(r0);
        assert_eq!(grid.arm_mute.staged_rack_mute_mask, 0);

        // Arm Latch and stage R01 (unmute), R02 (mute), R04 (unmute) + track toggle on (R01, T01).
        grid.arm_mute.arm();
        grid.arm_mute.stage_rack_toggle(r0);
        grid.arm_mute.stage_rack_toggle(r1);
        grid.arm_mute.stage_rack_toggle(r3);
        grid.arm_mute.stage_track_toggle(r0, TrackId::from_const(1));

        // Audio mute state MUST NOT change prior to the bar boundary.
        assert!(grid.is_rack_muted(r0));
        assert!(!grid.is_rack_muted(r1));
        assert!(grid.is_rack_muted(r3));

        grid.set_bpm_x100(12_000);
        grid.play();

        let mut buf = [SeqTrigger::empty(); 64];
        let mut commit_seen: Option<CommitReport> = None;
        let mut bar_triggers_r0 = 0usize;
        let mut bar_triggers_r1 = 0usize;
        let mut bar_triggers_r3 = 0usize;

        for _ in 0..1_500 {
            let n = grid.advance_block(BLOCK, SR, &mut buf);
            if let Some(report) = grid.take_last_commit_report() {
                assert!(commit_seen.is_none());
                commit_seen = Some(report);
                // Inside the EXACT block where commit happened, new mutes apply to tick 3840!
                for ev in &buf[..n] {
                    if ev.tick == 3_840 {
                        if ev.rack == r0 {
                            bar_triggers_r0 += 1;
                        } else if ev.rack == r1 {
                            bar_triggers_r1 += 1;
                        } else if ev.rack == r3 {
                            bar_triggers_r3 += 1;
                        }
                    }
                }
            }
        }

        let expected_racks_mask = (1u16 << 0) | (1u16 << 1) | (1u16 << 3);
        assert!(commit_seen.is_some());
        if let Some(rep) = commit_seen {
            assert_eq!(rep.committed_at_tick, 3_840);
            assert_eq!(rep.racks_toggled, expected_racks_mask);
            assert_eq!(rep.tracks_toggled[0], 1u16 << 1);
            assert!(rep.any_changed());
        }

        // Latch automatically disarmed & cleared after atomic commit.
        assert!(!grid.arm_mute.armed);
        assert_eq!(grid.arm_mute.staged_rack_mute_mask, 0);

        // Post-commit state: R01 unmuted, R02 muted, R04 unmuted, R01·T02 muted.
        assert!(!grid.is_rack_muted(r0));
        assert!(grid.is_rack_muted(r1));
        assert!(!grid.is_rack_muted(r3));
        assert!(grid.track(r0, TrackId::from_const(1)).muted);

        // Bar-boundary step 0 triggers reflected the flipped state atomically inside that block!
        assert_eq!(bar_triggers_r0, 1);
        assert_eq!(bar_triggers_r1, 0);
        assert_eq!(bar_triggers_r3, 1);

        // Solo isolation (WF-11): soloing R02 isolates R02 without destroying mute state.
        grid.set_rack_solo(r1, true);
        assert!(grid.is_rack_audible(r1));
        assert!(!grid.is_rack_audible(r0));
        assert!(!grid.is_rack_audible(r3));

        // Releasing Solo restores prior mute states cleanly.
        grid.set_rack_solo(r1, false);
        assert!(!grid.is_rack_audible(r1));
        assert!(grid.is_rack_audible(r0));
        assert!(grid.is_rack_audible(r3));
    }

    #[test]
    fn ratchets_micro_timing_swing_plocks_and_probability_block_size_invariance() {
        let r0 = RackId::from_const(0);
        let t0 = TrackId::from_const(0);

        let mut pat = PatternData::new();
        pat.set_length_steps(4);
        pat.set_swing_pct(75); // odd steps delayed by +120 ticks

        // Step 0: ratchet 4, velocity 110, P-lock on K1 and K3, motion lane 0 = 200.
        let mut s0 = StepEvent::trigger(110);
        s0.set_ratchet(4);
        s0.set_pitch_semitones(7);
        s0.set_plock(0, 0.5);
        s0.set_plock(2, 12.0);
        pat.set_step(StepIdx::from_const(0), s0);
        pat.set_motion(0, StepIdx::from_const(0), 200);

        // Step 1 (odd): nominal 240 + swing 120 + micro -20 = tick 340.
        let mut s1 = StepEvent::trigger(90);
        s1.set_micro_offset(-20);
        pat.set_step(StepIdx::from_const(1), s1);

        // Step 2: probability 0% (must never fire).
        let mut s2 = StepEvent::trigger(100);
        s2.set_probability(0);
        pat.set_step(StepIdx::from_const(2), s2);

        // Step 3 (odd): probability 50%, swing +120, micro +119, ratchet 2 -> extreme positive offset!
        let mut s3 = StepEvent::trigger(80);
        s3.set_probability(50);
        s3.set_micro_offset(119);
        s3.set_ratchet(2);
        pat.set_step(StepIdx::from_const(3), s3);

        // Run A: 64-frame RT blocks.
        let mut grid_a = SequencerGrid::new();
        grid_a.set_rng_seed(0x1234_5678_9ABC_DEF0);
        grid_a.set_bpm_x100(12_000);
        grid_a.play();

        let mut events_a = [SeqTrigger::empty(); 128];
        let mut count_a = 0usize;
        let mut scratch = [SeqTrigger::empty(); 32];
        let total_frames = SR; // 1.0 second = 1920 ticks = 8 steps (2 full 4-step loops)
        let mut done = 0u32;
        while done < total_frames {
            let chunk = (total_frames - done).min(BLOCK);
            let rep = grid_a.advance_block_with_patterns(
                chunk,
                SR,
                |r, t, _| if r == r0 && t == t0 { Some(&pat) } else { None },
                &mut scratch,
            );
            for ev in &scratch[..rep.triggers_emitted] {
                if count_a < events_a.len() {
                    events_a[count_a] = *ev;
                    count_a += 1;
                }
            }
            done += chunk;
        }

        // Run B: single huge block covering the exact same `total_frames`.
        let mut grid_b = SequencerGrid::new();
        grid_b.set_rng_seed(0x1234_5678_9ABC_DEF0);
        grid_b.set_bpm_x100(12_000);
        grid_b.play();

        let mut events_b = [SeqTrigger::empty(); 128];
        let rep_b = grid_b.advance_block_with_patterns(
            total_frames,
            SR,
            |r, t, _| if r == r0 && t == t0 { Some(&pat) } else { None },
            &mut events_b,
        );

        // Block-size invariance: exact same global_tick, exact same event count, exact same ticks/steps/ratchets!
        assert_eq!(grid_a.global_tick, grid_b.global_tick);
        assert_eq!(grid_a.global_tick, 1_920);
        assert_eq!(count_a, rep_b.triggers_emitted);
        for i in 0..count_a {
            assert_eq!(events_a[i].tick, events_b[i].tick);
            assert_eq!(events_a[i].step, events_b[i].step);
            assert_eq!(events_a[i].ratchet_index, events_b[i].ratchet_index);
            assert_eq!(events_a[i].velocity, events_b[i].velocity);
        }

        // Verify Step 0 4-ratchet ticks: 0, 60, 120, 180 with P-locks & motion.
        assert_eq!(events_a[0].tick, 0);
        assert_eq!(events_a[0].ratchet_index, 0);
        assert_eq!(events_a[0].ratchet_count, 4);
        assert_eq!(events_a[0].pitch_semitones, 7);
        assert_eq!(events_a[0].plock_mask, 0b00_0101);
        assert_eq!(events_a[0].plock_values[0], 0.5);
        assert_eq!(events_a[0].plock_values[2], 12.0);
        assert_eq!(events_a[0].motion_values[0], 200);
        assert_eq!(events_a[1].tick, 60);
        assert_eq!(events_a[2].tick, 120);
        assert_eq!(events_a[3].tick, 180);

        // Verify Step 1 swung + micro-offset tick = 240 + 120 - 20 = 340.
        assert_eq!(events_a[4].step.get(), 1);
        assert_eq!(events_a[4].tick, 340);

        // Verify Step 2 (0% probability) NEVER fired.
        for ev in &events_a[..count_a] {
            assert_ne!(ev.step.get(), 2);
        }
    }

    #[test]
    fn choke_groups_are_strictly_isolated_per_rack_and_exclusive_launch_mutes_peers() {
        let mut grid = SequencerGrid::new();
        let r0 = RackId::from_const(0);
        let r1 = RackId::from_const(1);
        let t0 = TrackId::from_const(0);
        let t1 = TrackId::from_const(1);
        let t2 = TrackId::from_const(2);

        grid.set_track_choke_group(r0, t0, 1);
        grid.set_track_choke_group(r0, t1, 1);
        grid.set_track_choke_group(r0, t2, 2);
        grid.set_track_choke_group(r1, t0, 1); // Same choke group #1 in DIFFERENT Rack!
        grid.set_track_choke_group(r1, t1, 99); // Clamped to 8

        assert_eq!(grid.track(r1, t1).choke_group, MAX_CHOKE_GROUP);
        assert_eq!(grid.choke_peers_in_rack(r0, t0), 1u16 << 1);
        assert_eq!(grid.choke_peers_in_rack(r0, t1), 1u16 << 0);
        assert_eq!(grid.choke_peers_in_rack(r0, t2), 0);
        assert_eq!(grid.choke_peers_in_rack(r1, t0), 0);

        // Exclusive launch of R02 -> P04 on bar boundary unmutes R02 and mutes all other racks.
        grid.play();
        grid.queue_pattern_launch(
            PatternLaunchScope::Rack(r1),
            PatternId::from_const(3),
            LaunchQuantize::Exclusive,
        );
        let mut out = [SeqTrigger::empty(); 16];
        let rep = grid.advance_block_with_patterns(SR * 2 + BLOCK, SR, |_, _, _| None, &mut out);
        assert_eq!(rep.patterns_switched, 16);
        assert_eq!(grid.rack_muted_mask, !(1u16 << 1));
        assert!(grid.is_rack_audible(r1));
        assert!(!grid.is_rack_audible(r0));
    }

    #[test]
    fn edge_guards_stopped_zero_inputs_small_buffer_and_cancel_latch() {
        let mut grid = SequencerGrid::new();
        let r0 = RackId::from_const(0);
        let t0 = TrackId::from_const(0);
        let t1 = TrackId::from_const(1);
        grid.track_mut(r0, t0).toggle_step(StepIdx::from_const(0));
        grid.track_mut(r0, t1).toggle_step(StepIdx::from_const(0));

        // Stopped transport produces 0 events and 0 tick advance.
        let mut small = [SeqTrigger::empty(); 1];
        assert_eq!(grid.advance_block(BLOCK, SR, &mut small), 0);
        assert_eq!(grid.global_tick, 0);

        // Zero frames / zero sample rate never divide by zero.
        grid.play();
        assert_eq!(grid.advance_block(0, SR, &mut small), 0);
        assert_eq!(grid.advance_block(BLOCK, 0, &mut small), 0);

        // Tiny output buffer drops overflow safely without panicking.
        let rep = grid.advance_block_with_patterns(BLOCK, SR, |_, _, _| None, &mut small);
        assert_eq!(rep.triggers_emitted, 1);
        assert_eq!(rep.dropped_triggers, 1);

        // Cancel discards staged toggles.
        grid.arm_mute.arm_with_quantize(LaunchQuantize::Beat);
        grid.arm_mute.stage_rack_toggle(r0);
        assert!(grid.arm_mute.is_rack_staged(r0));
        grid.arm_mute.cancel();
        assert!(!grid.arm_mute.armed);
        assert!(!grid.arm_mute.has_staged_changes());
        assert!(grid.commit_arm_mute_now().is_none());

        // Manual commit applies immediately.
        grid.arm_mute.arm();
        grid.arm_mute.stage_rack_toggle(r0);
        let manual = grid.commit_arm_mute_now();
        assert!(manual.is_some());
        assert!(grid.is_rack_muted(r0));
        assert!(!grid.arm_mute.armed);
    }

    #[test]
    fn exact_rational_timing_has_zero_drift_across_long_run() {
        let mut grid = SequencerGrid::new();
        grid.set_bpm_x100(12_000); // 120 BPM = exactly 1920 ticks/second
        grid.play();

        let mut out = [SeqTrigger::empty(); 8];
        // Advance exactly 10 seconds = 441,000 frames in 64-frame chunks + remainder.
        let total = SR * 10;
        let mut done = 0u32;
        while done < total {
            let chunk = (total - done).min(BLOCK);
            let _ = grid.advance_block(chunk, SR, &mut out);
            done += chunk;
        }
        assert_eq!(grid.global_tick, 19_200);
        assert_eq!(
            grid.track(RackId::from_const(15), TrackId::from_const(15))
                .total_ticks,
            19_200
        );
    }

    #[test]
    fn arranger_rt_bars_repeats_loop_bpm_and_bug4_restoration() {
        let mut grid = SequencerGrid::new();
        let r0 = RackId::from_const(0);
        let r1 = RackId::from_const(1);
        let r2 = RackId::from_const(2);
        let t0 = TrackId::from_const(0);

        // Pre-song state: R01 & R03 audible, R02 muted, BPM 120.00.
        grid.set_rack_muted(r0, false);
        grid.set_rack_muted(r1, true);
        grid.set_rack_muted(r2, false);
        grid.set_bpm_x100(12_000);
        let pre_song_muted = grid.rack_muted_mask;

        // Section 0: 1 bar, 2 repeats, only R01 active on P02, BPM override 128.00.
        let mut pats0 = [0u8; 16];
        pats0[0] = 1;
        let sec0 = ArrangerRtSection::with_config(1, 2, 1u16 << 0, pats0, Some(12_800));
        // Section 1: 2 bars, 1 repeat, R01+R02 active on P03/P04, no BPM override (reverts to 120.00).
        let mut pats1 = [0u8; 16];
        pats1[0] = 2;
        pats1[1] = 3;
        let sec1 = ArrangerRtSection::with_config(2, 1, (1u16 << 0) | (1u16 << 1), pats1, None);

        assert_eq!(grid.arranger.push_section(sec0), Some(0));
        assert_eq!(grid.arranger.push_section(sec1), Some(1));
        assert_eq!(grid.arranger.total_song_bars(), 4);

        // Start from section 0; pre-song racks & BPM captured.
        assert!(grid.start_song_from(0).is_some());
        assert_eq!(grid.bpm_x100, 12_800);
        assert!(grid.is_rack_audible(r0));
        assert!(!grid.is_rack_audible(r1));
        assert!(!grid.is_rack_audible(r2));
        assert_eq!(grid.track(r0, t0).pattern_index, 1);

        // Jumping to section 1 while already in Song Mode MUST NOT overwrite pre_song_racks_mask (Bug #4).
        assert!(grid.start_song_from(1).is_some());
        assert_eq!(grid.arranger.pre_song_racks_mask, !pre_song_muted);
        assert_eq!(grid.bpm_x100, 12_000);
        assert!(grid.is_rack_audible(r0));
        assert!(grid.is_rack_audible(r1));
        assert!(!grid.is_rack_audible(r2));

        // Manual stop deterministically restores pre_song_racks_mask & BPM (Bug #4).
        let restore = grid.stop_song();
        assert!(restore.is_some());
        assert!(!grid.playing);
        assert_eq!(grid.rack_muted_mask, pre_song_muted);
        assert_eq!(grid.bpm_x100, 12_000);
        assert!(grid.is_rack_audible(r0));
        assert!(!grid.is_rack_audible(r1));
        assert!(grid.is_rack_audible(r2));

        // Now run full non-looping song through SequencerGrid bar boundaries and verify SongEnded.
        grid.reset_transport();
        grid.arranger.set_loop_song(false);
        assert!(grid.start_song_from(0).is_some());
        let mut out = [SeqTrigger::empty(); 16];
        let mut saw_repeat = false;
        let mut saw_sec1 = false;
        let mut saw_ended = false;
        for _ in 0..8_000 {
            let rep = grid.advance_block_with_patterns(BLOCK, SR, |_, _, _| None, &mut out);
            match rep.arranger_event {
                ArrangerAdvanceEvent::RepeatAdvanced {
                    section_index: 0,
                    repeat_index: 1,
                } => saw_repeat = true,
                ArrangerAdvanceEvent::SectionChanged {
                    section_index: 1, ..
                } => {
                    saw_sec1 = true;
                    assert_eq!(grid.bpm_x100, 12_000);
                    assert_eq!(grid.track(r0, t0).pattern_index, 2);
                    assert_eq!(grid.track(r1, t0).pattern_index, 3);
                }
                ArrangerAdvanceEvent::SongEnded { .. } => {
                    saw_ended = true;
                    break;
                }
                _ => {}
            }
        }
        assert!(saw_repeat);
        assert!(saw_sec1);
        assert!(saw_ended);
        assert!(!grid.playing);
        assert_eq!(grid.rack_muted_mask, pre_song_muted);
        assert_eq!(grid.bpm_x100, 12_000);

        // Verify loop_song wraps section 1 -> section 0 cleanly and fixed 64-section capacity.
        let mut arr = ArrangerRtState::new();
        arr.set_loop_song(true);
        for _ in 0..MAX_ARRANGER_RT_SECTIONS {
            assert!(arr
                .push_section(ArrangerRtSection::with_config(1, 1, 0x0001, [0; 16], None))
                .is_some());
        }
        assert!(arr.push_section(ArrangerRtSection::new()).is_none());
        assert!(arr.start_from_section(63, 0xFFFF, 12_000).is_some());
        let wrapped = arr.advance_bar();
        assert!(matches!(
            wrapped,
            ArrangerAdvanceEvent::SectionChanged {
                section_index: 0,
                ..
            }
        ));
    }

    #[test]
    fn scale_and_chord_engine_covers_all_16_scales_and_4_voice_voicings() {
        assert_eq!(ALL_SCALES.len(), SCALE_COUNT);
        for (i, &scale) in ALL_SCALES.iter().enumerate() {
            assert_eq!(ScaleKind::from_u8(i as u8), scale);
            assert!(!scale.name().is_empty());
            assert!(scale.degree_count() >= 5);
            assert_eq!(scale.intervals()[0], 0);
        }

        // C Major: pad 0 = C4 (60), pad 1 = D4 (62), pad 2 = E4 (64), pad 7 = C5 (72).
        let mut eng = ScaleEngine::with_scale(ScaleKind::Major, 0, 0);
        assert_eq!(note_name(eng.root), "C");
        assert_eq!(eng.pad_midi_note(0), 60);
        assert_eq!(eng.pad_midi_note(1), 62);
        assert_eq!(eng.pad_midi_note(2), 64);
        assert_eq!(eng.pad_midi_note(7), 72);

        // D Dorian, octave -1: root = 2 (D), pad 0 = D3 (50), pad 2 = F3 (53).
        eng.set_scale(ScaleKind::Dorian);
        eng.set_root(2);
        eng.set_octave_shift(-1);
        assert_eq!(note_name(eng.root), "D");
        assert_eq!(eng.pad_midi_note(0), 50);
        assert_eq!(eng.pad_midi_note(2), 53);

        // Diatonic Seventh chords in C Major: pad 0 -> Cmaj7 [0, 4, 7, 11]; pad 1 -> Dm7 [0, 3, 7, 10].
        let mut ch = ScaleEngine::with_scale(ScaleKind::Major, 0, 0);
        ch.set_chord(ChordType::Seventh);
        let cmaj7 = ch.pad_chord_voicing(0);
        assert_eq!(cmaj7.len, 4);
        assert_eq!(cmaj7.offsets_slice(), &[0, 4, 7, 11]);
        assert_eq!(cmaj7.midi_notes_slice(), &[60, 64, 67, 71]);

        let dm7 = ch.pad_chord_voicing(1);
        assert_eq!(dm7.offsets_slice(), &[0, 3, 7, 10]);
        assert_eq!(dm7.midi_notes_slice(), &[62, 65, 69, 72]);

        // Every voice of diatonic 9th stays strictly inside the scale.
        ch.set_chord(ChordType::Ninth);
        for pad in 0..16u8 {
            let v = ch.pad_chord_voicing(pad);
            assert_eq!(v.len, 4);
            for &n in v.midi_notes_slice() {
                assert!(ScaleKind::Major.contains_midi_note(0, n));
            }
        }

        // Inversion lifts bottom voice +12 and sorts ascending.
        ch.set_chord(ChordType::Triad);
        ch.set_inversion(1);
        let c_first_inv = ch.pad_chord_voicing(0);
        assert_eq!(c_first_inv.offsets_slice(), &[4, 7, 12]);
        assert_eq!(c_first_inv.midi_notes_slice(), &[64, 67, 72]);

        // Sus2, Sus4, Power exact fixed intervals + MIDI quantization.
        ch.set_inversion(0);
        ch.set_chord(ChordType::Sus2);
        assert_eq!(ch.pad_chord_voicing(0).offsets_slice(), &[0, 2, 7]);
        ch.set_chord(ChordType::Sus4);
        assert_eq!(ch.pad_chord_voicing(0).offsets_slice(), &[0, 5, 7]);
        ch.set_chord(ChordType::Power);
        assert_eq!(ch.pad_chord_voicing(0).offsets_slice(), &[0, 7, 12]);
        assert_eq!(ch.quantize_midi_note(61), 60); // C# snaps to C in C Major
    }

    #[test]
    fn live_recording_quantize_overdub_erase_precount_and_pad_starts_seq() {
        // Test all 5 quantization modes directly.
        let q_off = quantize_tick_to_step(255, 16, 240, RecordQuantize::Off);
        assert_eq!(q_off.step.get(), 1);
        assert_eq!(q_off.micro_offset_ticks, 15);

        // Wrap-around near end of pattern snaps to step 0 with negative micro-offset.
        let q_wrap = quantize_tick_to_step(3_820, 16, 240, RecordQuantize::Off);
        assert_eq!(q_wrap.step.get(), 0);
        assert_eq!(q_wrap.micro_offset_ticks, -20);

        let q_16 = quantize_tick_to_step(255, 16, 240, RecordQuantize::Sixteenth);
        assert_eq!(q_16.step.get(), 1);
        assert_eq!(q_16.micro_offset_ticks, 0);

        let q_8 = quantize_tick_to_step(350, 16, 240, RecordQuantize::Eighth);
        assert_eq!(q_8.step.get(), 2);
        assert_eq!(q_8.micro_offset_ticks, 0);

        let q_4 = quantize_tick_to_step(700, 16, 240, RecordQuantize::Quarter);
        assert_eq!(q_4.step.get(), 4);
        assert_eq!(q_4.micro_offset_ticks, 0);

        let q_32 = quantize_tick_to_step(118, 16, 240, RecordQuantize::ThirtySecond);
        assert_eq!(q_32.step.get(), 1);
        assert_eq!(q_32.micro_offset_ticks, MIN_MICRO_OFFSET_TICKS);

        // Pre-count countdown (2 bars = 7680 ticks -> 8 beats -> transitions to Recording).
        let mut rec = LiveRecState::new();
        rec.set_pre_count_bars(2);
        rec.begin_session(u64::from(DEFAULT_BAR_LENGTH_TICKS));
        assert!(rec.is_pre_counting());
        assert!(!rec.is_recording_now());
        assert_eq!(rec.pre_count_remaining_ticks(), 7_680);

        let mut beats = 0u32;
        let mut started = false;
        for _ in 0..8 {
            let res = rec.advance_precount(
                u64::from(PPQ),
                u64::from(DEFAULT_BAR_LENGTH_TICKS),
                u64::from(PPQ),
            );
            if res.beat_fired {
                beats += 1;
            }
            if res.recording_started {
                started = true;
            }
        }
        assert!(started);
        assert!(beats >= 7);
        assert!(!rec.is_pre_counting());
        assert!(rec.is_recording_now());

        // PAD-STARTS-SEQ + Overdub preserves existing P-locks + hold-ERASE clears playhead step.
        let mut grid = SequencerGrid::new();
        let r0 = RackId::from_const(0);
        let t0 = TrackId::from_const(0);
        let mut pat = PatternData::new();
        pat.step_mut(StepIdx::from_const(0)).set_plock(0, 0.42);

        grid.live_rec.set_pad_starts_seq(true);
        grid.live_rec.set_quantize(RecordQuantize::Off);
        grid.live_rec.set_overdub(true);
        grid.live_rec.arm();
        assert!(!grid.playing);

        let hit = RecordHitInput::with_pitch_and_gate(118, 5, 360);
        let out = grid.record_pad_hit(r0, t0, hit, Some(&mut pat));
        assert!(out.started_sequencer);
        assert!(grid.playing);
        assert_eq!(out.wrote_step, Some(StepIdx::from_const(0)));
        assert_eq!(pat.step(StepIdx::from_const(0)).velocity, 118);
        assert_eq!(pat.step(StepIdx::from_const(0)).pitch_semitones, 5);
        assert_eq!(pat.step(StepIdx::from_const(0)).gate_ticks, 360);
        assert!(pat.step(StepIdx::from_const(0)).has_plock(0));
        assert!(grid.track(r0, t0).is_step_active(StepIdx::from_const(0)));

        // Hold-ERASE clears step 0 cleanly in both pattern and track mask.
        grid.live_rec.set_erase_held(true);
        let erased = grid.erase_playhead_step(r0, t0, Some(&mut pat));
        assert_eq!(erased, Some(StepIdx::from_const(0)));
        assert!(!pat.step(StepIdx::from_const(0)).active);
        assert!(!grid.track(r0, t0).is_step_active(StepIdx::from_const(0)));
    }

    #[test]
    fn step_kinds_trig_conditions_euclidean_and_pattern_edit_helpers() {
        // Canonical Bjorklund Euclidean rhythms.
        assert_eq!(euclidean_mask(16, 4, 0), 0b0001_0001_0001_0001);
        assert_eq!(euclidean_mask(8, 3, 0), 0b0100_1001); // Cuban Tresillo (0, 3, 6)
        assert_eq!(euclidean_mask(8, 5, 0), 0b0110_1101); // Cuban Cinquillo (0, 2, 3, 5, 6)
        assert_eq!(
            euclidean_mask(16, 5, 0),
            (1 << 0) | (1 << 3) | (1 << 6) | (1 << 9) | (1 << 12)
        );
        assert_eq!(euclidean_mask(16, 4, 1), 0b0010_0010_0010_0010);
        assert_eq!(euclidean_mask(64, 64, 0), u64::MAX);
        assert_eq!(euclidean_mask(16, 0, 3), 0);

        // Pattern rotate, copy/paste step & bar, clear helpers.
        let mut pat = PatternData::new();
        pat.set_length_steps(8);
        let mask = pat.apply_euclidean(3, 0, 110);
        assert_eq!(mask, 0b0100_1001);
        pat.set_motion(0, StepIdx::from_const(0), 222);
        pat.rotate_steps(1);
        assert_eq!(pat.active_steps_mask() & 0xFF, 0b1001_0010);
        assert_eq!(pat.motion_at(0, StepIdx::from_const(1)), 222);
        pat.rotate_steps(-1);
        assert_eq!(pat.active_steps_mask() & 0xFF, 0b0100_1001);
        assert_eq!(pat.motion_at(0, StepIdx::from_const(0)), 222);

        let bar0 = pat.copy_bar(0);
        pat.paste_bar(1, &bar0);
        assert_eq!(pat.motion_at(0, StepIdx::from_const(16)), 222);
        assert!(pat.step(StepIdx::from_const(19)).active);

        pat.step_mut(StepIdx::from_const(0)).set_plock(1, 0.9);
        pat.clear_all_plocks();
        assert!(pat.step(StepIdx::from_const(0)).active);
        assert_eq!(pat.step(StepIdx::from_const(0)).plock_mask, 0);
        pat.clear_motion();
        assert_eq!(pat.motion_at(0, StepIdx::from_const(0)), 0);
        pat.clear_triggers();
        assert_eq!(pat.active_steps_mask(), 0);

        // StepKind::Full / Half / ParamOnly + TrigCondition::{First, Ratio, Pre, NotPre, Fill, NotFill}.
        let mut cond_pat = PatternData::new();
        cond_pat.set_length_steps(4);

        // Step 0: Ratio(1, 2) Full vel 100 -> fires on loops 0, 2 (ticks 0, 1920).
        let mut s0 = StepEvent::trigger(100);
        s0.set_condition(TrigCondition::Ratio(1, 2));
        cond_pat.set_step(StepIdx::from_const(0), s0);

        // Step 1: Pre, Half vel 100 -> fires vel 50 ONLY when Step 0 fired (loops 0, 2).
        let mut s1 = StepEvent::half_trigger(100);
        s1.set_condition(TrigCondition::Pre);
        cond_pat.set_step(StepIdx::from_const(1), s1);

        // Step 2: NotPre, ParamOnly with P-lock K0=0.75 -> fires ONLY when Step 1 did NOT fire (loop 1, 3).
        let mut s2 = StepEvent::param_only();
        s2.set_condition(TrigCondition::NotPre);
        s2.set_plock(0, 0.75);
        cond_pat.set_step(StepIdx::from_const(2), s2);

        // Step 3: Fill condition -> suppressed when fill_active == false, fires when true.
        let mut s3 = StepEvent::trigger(120);
        s3.set_condition(TrigCondition::Fill);
        cond_pat.set_step(StepIdx::from_const(3), s3);

        let r0 = RackId::from_const(0);
        let t0 = TrackId::from_const(0);
        let mut g = SequencerGrid::new();
        g.set_bpm_x100(12_000);
        g.set_fill_active(false);
        g.play();

        // Advance 2 full 4-step loops (1920 ticks = 1.0 s = SR frames).
        let mut evs = [SeqTrigger::empty(); 32];
        let rep = g.advance_block_with_patterns(
            SR,
            SR,
            |r, t, _| {
                if r == r0 && t == t0 {
                    Some(&cond_pat)
                } else {
                    None
                }
            },
            &mut evs,
        );
        // Loop 0: step 0 (Full, vel 100), step 1 (Half, vel 50); step 2 (NotPre=false), step 3 (Fill=false).
        // Loop 1: step 0 (Ratio 1:2 false), step 1 (Pre=false), step 2 (NotPre=true, ParamOnly, vel 0, P-lock 0.75), step 3 (Fill=false).
        assert_eq!(rep.triggers_emitted, 3);
        assert_eq!(evs[0].step.get(), 0);
        assert_eq!(evs[0].step_kind, StepKind::Full);
        assert_eq!(evs[0].velocity, 100);
        assert!(evs[0].retriggers_voice());

        assert_eq!(evs[1].step.get(), 1);
        assert_eq!(evs[1].step_kind, StepKind::Half);
        assert_eq!(evs[1].velocity, 50);
        assert!(evs[1].retriggers_voice());

        assert_eq!(evs[2].step.get(), 2);
        assert_eq!(evs[2].step_kind, StepKind::ParamOnly);
        assert!(evs[2].is_param_only());
        assert!(!evs[2].retriggers_voice());
        assert_eq!(evs[2].velocity, 0);
        assert_eq!(evs[2].plock_values[0], 0.75);

        // Enable Fill mode and advance 1 more loop (0.5 s = SR / 2 frames): Step 3 MUST now fire!
        g.set_fill_active(true);
        let rep2 = g.advance_block_with_patterns(
            SR / 2,
            SR,
            |r, t, _| {
                if r == r0 && t == t0 {
                    Some(&cond_pat)
                } else {
                    None
                }
            },
            &mut evs,
        );
        let fill_fired = evs[..rep2.triggers_emitted]
            .iter()
            .any(|e| e.step.get() == 3 && e.velocity == 120);
        assert!(fill_fired);
    }

    #[test]
    fn note_off_min_heap_ordering_overflow_eviction_and_choke_cancel() {
        assert_eq!(gate_ticks_to_samples(960, 12_000, 44_100), 22_050);
        assert_eq!(gate_ticks_to_samples(0, 12_000, 44_100), 0);

        let mut sched = NoteOffScheduler::new();
        let r0 = RackId::from_const(0);
        let r1 = RackId::from_const(1);
        let t0 = TrackId::from_const(0);
        let t1 = TrackId::from_const(1);

        // Schedule out of order and verify chronological pop_due.
        assert!(sched
            .schedule(NoteOffEvent::new(500, r0, t0, 64, 3))
            .is_none());
        assert!(sched
            .schedule(NoteOffEvent::new(100, r0, t0, 60, 1))
            .is_none());
        assert!(sched
            .schedule(NoteOffEvent::new(300, r0, t1, 62, 2).with_choke_group(1))
            .is_none());
        assert!(sched
            .schedule(NoteOffEvent::new(250, r1, t0, 67, 4).with_choke_group(1))
            .is_none());
        assert_eq!(sched.len(), 4);

        let mut due = [NoteOffEvent::empty(); 8];
        let n = sched.pop_due(260, &mut due);
        assert_eq!(n, 2);
        assert_eq!(due[0].due_sample, 100);
        assert_eq!(due[1].due_sample, 250);
        assert_eq!(sched.len(), 2);

        // Choke peer cancellation only touches peers in the SAME rack.
        assert!(sched
            .schedule(NoteOffEvent::new(400, r1, t1, 70, 5).with_choke_group(1))
            .is_none());
        let mut cancelled = [NoteOffEvent::empty(); 8];
        let c = sched.cancel_choke_peers(r0, 1u16 << 1, &mut cancelled);
        assert_eq!(c, 1);
        assert_eq!(cancelled[0].rack, r0);
        assert_eq!(cancelled[0].track, t1);
        assert_eq!(sched.len(), 2);

        // Transport stop drain_all returns all remaining in ascending order and empties heap.
        let drained = sched.drain_all(&mut cancelled);
        assert_eq!(drained, 2);
        assert_eq!(cancelled[0].due_sample, 400);
        assert_eq!(cancelled[1].due_sample, 500);
        assert!(sched.is_empty());

        // Fill to capacity (256) in reverse order; 257th schedule evicts earliest (due_sample = 1).
        for i in (1..=MAX_PENDING_NOTE_OFFS as u64).rev() {
            assert!(sched
                .schedule(NoteOffEvent::new(i * 10, r0, t0, 60, i as u32))
                .is_none());
        }
        assert!(sched.is_full());
        let evicted = sched.schedule(NoteOffEvent::new(99_999, r0, t0, 72, 999));
        assert!(evicted.is_some());
        if let Some(ev) = evicted {
            assert_eq!(ev.due_sample, 10);
        }
        assert_eq!(sched.len(), MAX_PENDING_NOTE_OFFS);

        // Pop all 256 and assert strict monotonic non-decreasing order.
        let mut prev = 0u64;
        let mut popped = 0usize;
        while let Some(ev) = sched.pop_earliest() {
            assert!(ev.due_sample >= prev);
            prev = ev.due_sample;
            popped += 1;
        }
        assert_eq!(popped, MAX_PENDING_NOTE_OFFS);
    }
}
