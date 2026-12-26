#![no_std]
#![forbid(unsafe_code)]

pub mod grid;
pub mod latch;
pub mod pattern;
pub mod rng;

pub use grid::{
    clamp_bpm_x100, BlockAdvanceReport, SeqTrigger, SequencerGrid, TrackSeqState,
    DEFAULT_BAR_LENGTH_TICKS, DEFAULT_BPM_X100, MAX_BPM_X100, MIN_BPM_X100,
};
pub use latch::{ArmMuteLatch, CommitReport, LaunchQuantize, PatternLaunchScope};
pub use pattern::{
    clamp_choke_group, clamp_micro_offset, clamp_pitch_semitones, clamp_probability, clamp_ratchet,
    clamp_steps, clamp_swing_pct, clamp_velocity, swing_offset_ticks, PatternData, StepEvent,
    DEFAULT_PATTERN_STEPS, DEFAULT_STEP_DIV_PPQ, DEFAULT_VELOCITY, MAX_CHOKE_GROUP,
    MAX_MICRO_OFFSET_TICKS, MAX_PATTERN_STEPS, MAX_PITCH_SEMITONES, MAX_PROBABILITY, MAX_RATCHET,
    MAX_SWING_PCT, MAX_VELOCITY, MIN_MICRO_OFFSET_TICKS, MIN_PATTERN_STEPS, MIN_PITCH_SEMITONES,
    MIN_RATCHET, MIN_SWING_PCT, MIN_VELOCITY, MOTION_LANE_COUNT, PLOCK_PARAM_COUNT,
    PLOCK_VALID_MASK, PPQ, STEP_TICKS,
};
pub use rng::{SeqRng, DEFAULT_RNG_SEED};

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
        // R02 T04 (12-step polymeter) fired at tick 0, wrapped at tick 2880 (12*240), then reset at bar switch 3840!
        assert_eq!(t3_r1_count, 3);
        assert_eq!(t3_r1_ticks[0], 0);
        assert_eq!(t3_r1_ticks[1], 2_880);
        assert_eq!(t3_r1_ticks[2], 3_840);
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
}
