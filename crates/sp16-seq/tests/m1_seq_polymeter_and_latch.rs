//! Milestone M1 Forensic QA & Chaos Suite for `sp16-seq`.
//!
//! Strictly executable, zero-mock, zero-unwrap/expect/panic verification of:
//! - Polymeter (`WF-08`): 16 racks x 16 tracks with prime & mixed lengths (`5,7,12,13,16,24,32,64`)
//!   over `10,000` blocks (`640,000` samples @ `44.1 kHz`) with zero rational clock drift.
//! - 3-Scope Pattern Launch (`All | Rack | Track`) on exact bar boundaries.
//! - Arm Mute Latch (`INV-V3-14`, `WF-11`): multi-rack + multi-track staging, zero premature flips,
//!   exact single-tick bar-boundary atomic commit, and clean `cancel()`.
//! - Muted-Rack Phase-Lock (`WF-10`): 16 bars muted vs audible -> 0 tick drift & exact trigger sync.
//! - Probability (`0%`, `50%` seeded determinism, `100%`), ratchets (`1..=8`), micro-timing
//!   (`-120..=+119`), swing (`50..=75`), and P-locks + motion lanes.

use sp16_core::{PatternId, RackId, StepIdx, TrackId, RACK_COUNT, TRACK_COUNT};
use sp16_seq::{
    swing_offset_ticks, ArmMuteLatch, CommitReport, LaunchQuantize, PatternData,
    PatternLaunchScope, SeqTrigger, SequencerGrid, StepEvent, DEFAULT_BAR_LENGTH_TICKS,
    DEFAULT_STEP_DIV_PPQ, MAX_MICRO_OFFSET_TICKS, MAX_RATCHET, MAX_SWING_PCT,
    MIN_MICRO_OFFSET_TICKS, MIN_RATCHET, MIN_SWING_PCT, PPQ,
};

const SAMPLE_RATE_HZ: u32 = 44_100;
const BLOCK_FRAMES: u32 = 64;

#[test]
fn m1_polymeter_16x16_mixed_prime_lengths_10000_blocks_zero_rational_drift() {
    let lengths: [u8; 8] = [5, 7, 12, 13, 16, 24, 32, 64];
    let mut grid = SequencerGrid::new();
    let bpm_x100: u32 = 12_345; // Non-integer BPM (123.45 BPM) to stress rational accumulator!
    grid.set_bpm_x100(bpm_x100);

    for r in 0..RACK_COUNT {
        let rack = RackId::clamped(r as u8);
        for t in 0..TRACK_COUNT {
            let track = TrackId::clamped(t as u8);
            let len = lengths[(r * 3 + t) % lengths.len()];
            let st = grid.track_mut(rack, track);
            st.set_length_steps(len);
            st.toggle_step(StepIdx::from_const(0));
            if len > 2 {
                st.toggle_step(StepIdx::clamped(len - 1));
            }
        }
    }

    grid.play();
    let mut out = [SeqTrigger::empty(); 64];
    let mut total_triggers = 0usize;

    for _ in 0..10_000u32 {
        let n = grid.advance_block(BLOCK_FRAMES, SAMPLE_RATE_HZ, &mut out);
        total_triggers += n;
        for ev in &out[..n] {
            assert!(u32::from(ev.sample_offset) < BLOCK_FRAMES);
            assert!(ev.audible);
        }
    }

    // Exact rational tick oracle: floor(total_frames * bpm_x100 * PPQ / (6000 * sample_rate))
    let total_frames: u128 = 10_000u128 * u128::from(BLOCK_FRAMES); // 640,000 samples
    let expected_tick: u64 = ((total_frames * u128::from(bpm_x100) * u128::from(PPQ))
        / (6_000u128 * u128::from(SAMPLE_RATE_HZ))) as u64;

    assert_eq!(grid.global_tick, expected_tick);
    assert!(total_triggers > 1_000);

    // Every single cell of the 16x16 grid must match closed-form polymetric phase with 0 drift!
    let step_div = DEFAULT_STEP_DIV_PPQ as u64;
    for r in 0..RACK_COUNT {
        let rack = RackId::clamped(r as u8);
        for t in 0..TRACK_COUNT {
            let track = TrackId::clamped(t as u8);
            let len = lengths[(r * 3 + t) % lengths.len()];
            let st = grid.track(rack, track);
            let expected_step = ((expected_tick / step_div) % u64::from(len)) as u8;
            let expected_tick_in_step = (expected_tick % step_div) as u16;

            assert_eq!(st.length_steps, len);
            assert_eq!(st.total_ticks, expected_tick);
            assert_eq!(st.step_cursor, expected_step);
            assert_eq!(st.tick_in_step, expected_tick_in_step);
            assert_eq!(
                grid.step_at(rack, track, expected_tick as i64).get(),
                expected_step
            );
        }
    }
}

#[test]
fn m1_three_scope_pattern_launch_track_rack_all_atomic_on_bar_boundary() {
    let mut grid = SequencerGrid::new();
    grid.set_bpm_x100(12_000); // 1 bar (3840 ticks) = 2.0 s = 88,200 samples
    grid.play();

    let r0 = RackId::from_const(0);
    let r1 = RackId::from_const(1);
    let r2 = RackId::from_const(2);
    let t3 = TrackId::from_const(3);
    let t4 = TrackId::from_const(4);

    let mut buf = [SeqTrigger::empty(); 64];
    let bar_ticks = u64::from(DEFAULT_BAR_LENGTH_TICKS);

    // --- Phase 1: Track scope (R01, T04) -> P05 on Bar 1 (tick 3840) ---
    grid.queue_pattern_launch(
        PatternLaunchScope::Track(r0, t3),
        PatternId::from_const(4),
        LaunchQuantize::Bar,
    );

    let mut switched_bar1 = false;
    while grid.global_tick < bar_ticks + 128 {
        let rep = grid.advance_block_with_patterns(
            BLOCK_FRAMES,
            SAMPLE_RATE_HZ,
            |_, _, _| None,
            &mut buf,
        );
        if rep.end_tick < bar_ticks {
            assert_eq!(rep.patterns_switched, 0);
            assert_eq!(grid.track(r0, t3).pattern_index, 0);
            assert_eq!(grid.track(r0, t3).queued_pattern, Some(4));
        } else if !switched_bar1 {
            switched_bar1 = true;
            assert_eq!(rep.patterns_switched, 1);
            assert_eq!(grid.track(r0, t3).pattern_index, 4);
            assert_eq!(grid.track(r0, t3).pattern_start_ppq, bar_ticks as i64);
            assert_eq!(grid.track(r0, t3).queued_pattern, None);
            // Sibling track and sibling racks MUST stay untouched at P01.
            assert_eq!(grid.track(r0, t4).pattern_index, 0);
            assert_eq!(grid.track(r1, t3).pattern_index, 0);
        }
    }
    assert!(switched_bar1);

    // --- Phase 2: Rack scope (R02) -> P07 on Bar 2 (tick 7680) ---
    grid.queue_pattern_launch(
        PatternLaunchScope::Rack(r1),
        PatternId::from_const(6),
        LaunchQuantize::Bar,
    );

    let bar2 = bar_ticks * 2;
    let mut switched_bar2 = false;
    while grid.global_tick < bar2 + 128 {
        let rep = grid.advance_block_with_patterns(
            BLOCK_FRAMES,
            SAMPLE_RATE_HZ,
            |_, _, _| None,
            &mut buf,
        );
        if rep.end_tick < bar2 {
            assert_eq!(rep.patterns_switched, 0);
            assert_eq!(grid.track(r1, t3).pattern_index, 0);
        } else if !switched_bar2 {
            switched_bar2 = true;
            assert_eq!(rep.patterns_switched, 16);
            for t in 0..TRACK_COUNT {
                let st = grid.track(r1, TrackId::clamped(t as u8));
                assert_eq!(st.pattern_index, 6);
                assert_eq!(st.pattern_start_ppq, bar2 as i64);
                assert_eq!(st.queued_pattern, None);
            }
            // Sibling racks R01 and R03 remain unaffected.
            assert_eq!(grid.track(r0, t3).pattern_index, 4);
            assert_eq!(grid.track(r0, t4).pattern_index, 0);
            assert_eq!(grid.track(r2, t3).pattern_index, 0);
        }
    }
    assert!(switched_bar2);

    // --- Phase 3: All scope -> P10 across all 16x16 = 256 tracks on Bar 3 (tick 11520) ---
    grid.queue_pattern_launch(
        PatternLaunchScope::All,
        PatternId::from_const(9),
        LaunchQuantize::Bar,
    );

    let bar3 = bar_ticks * 3;
    let mut switched_bar3 = false;
    while grid.global_tick < bar3 + 128 {
        let rep = grid.advance_block_with_patterns(
            BLOCK_FRAMES,
            SAMPLE_RATE_HZ,
            |_, _, _| None,
            &mut buf,
        );
        if rep.end_tick < bar3 {
            assert_eq!(rep.patterns_switched, 0);
        } else if !switched_bar3 {
            switched_bar3 = true;
            assert_eq!(rep.patterns_switched, 256);
            for r in 0..RACK_COUNT {
                for t in 0..TRACK_COUNT {
                    let st = grid.track(RackId::clamped(r as u8), TrackId::clamped(t as u8));
                    assert_eq!(st.pattern_index, 9);
                    assert_eq!(st.pattern_start_ppq, bar3 as i64);
                    assert_eq!(st.queued_pattern, None);
                }
            }
        }
    }
    assert!(switched_bar3);
}

#[test]
fn m1_arm_mute_latch_staging_atomic_bar_commit_and_cancel_inv_v3_14() {
    let mut grid = SequencerGrid::new();
    grid.set_bpm_x100(12_000);
    let r0 = RackId::from_const(0);
    let r2 = RackId::from_const(2);
    let r5 = RackId::from_const(5);
    let t0 = TrackId::from_const(0);
    let t1 = TrackId::from_const(1);
    let t7 = TrackId::from_const(7);

    // Initial mute state: R0 muted, R2 audible, R5 muted; R2·T1 audible, R0·T7 muted.
    grid.set_rack_muted(r0, true);
    grid.set_rack_muted(r2, false);
    grid.set_rack_muted(r5, true);
    grid.set_track_muted(r2, t1, false);
    grid.set_track_muted(r0, t7, true);

    for r in [r0, r2, r5] {
        grid.track_mut(r, t0).toggle_step(StepIdx::from_const(0));
    }

    // Arm and stage multi-rack + multi-track toggles.
    grid.arm_mute.arm();
    grid.press_rack_mute(r0);
    grid.press_rack_mute(r2);
    grid.press_rack_mute(r5);
    grid.press_track_mute(r2, t1);
    grid.press_track_mute(r0, t7);

    assert!(grid.arm_mute.armed);
    assert!(grid.arm_mute.has_staged_changes());
    assert!(grid.arm_mute.is_rack_staged(r0));
    assert!(grid.arm_mute.is_rack_staged(r2));
    assert!(grid.arm_mute.is_rack_staged(r5));
    assert!(grid.arm_mute.is_track_staged(r2, t1));
    assert!(grid.arm_mute.is_track_staged(r0, t7));

    grid.play();
    let mut buf = [SeqTrigger::empty(); 64];
    let bar_ticks = u64::from(DEFAULT_BAR_LENGTH_TICKS);
    let mut commit_report: Option<CommitReport> = None;
    let mut bar_r0_hits = 0usize;
    let mut bar_r2_hits = 0usize;
    let mut bar_r5_hits = 0usize;

    while grid.global_tick < bar_ticks + 128 {
        let rep = grid.advance_block_with_patterns(
            BLOCK_FRAMES,
            SAMPLE_RATE_HZ,
            |_, _, _| None,
            &mut buf,
        );
        if rep.end_tick < bar_ticks {
            // Strictly ZERO mute changes before bar boundary!
            assert!(rep.commit_report.is_none());
            assert!(grid.is_rack_muted(r0));
            assert!(!grid.is_rack_muted(r2));
            assert!(grid.is_rack_muted(r5));
            assert!(!grid.track(r2, t1).muted);
            assert!(grid.track(r0, t7).muted);
        }
        if let Some(cr) = rep.commit_report {
            assert!(commit_report.is_none(), "commit fired more than once");
            commit_report = Some(cr);
            for ev in &buf[..rep.triggers_emitted] {
                if ev.tick == bar_ticks {
                    if ev.rack == r0 {
                        bar_r0_hits += 1;
                    } else if ev.rack == r2 {
                        bar_r2_hits += 1;
                    } else if ev.rack == r5 {
                        bar_r5_hits += 1;
                    }
                }
            }
        }
    }

    let expected_rack_mask = (1u16 << 0) | (1u16 << 2) | (1u16 << 5);
    assert!(commit_report.is_some());
    if let Some(cr) = commit_report {
        assert_eq!(cr.committed_at_tick, bar_ticks);
        assert_eq!(cr.racks_toggled, expected_rack_mask);
        assert_eq!(cr.tracks_toggled[2], 1u16 << 1);
        assert_eq!(cr.tracks_toggled[0], 1u16 << 7);
        assert!(cr.any_changed());
    }

    // All toggles committed atomically at exact bar boundary; latch disarmed.
    assert!(!grid.arm_mute.armed);
    assert!(!grid.arm_mute.has_staged_changes());
    assert!(!grid.is_rack_muted(r0));
    assert!(grid.is_rack_muted(r2));
    assert!(!grid.is_rack_muted(r5));
    assert!(grid.track(r2, t1).muted);
    assert!(!grid.track(r0, t7).muted);
    assert_eq!(bar_r0_hits, 1);
    assert_eq!(bar_r2_hits, 0);
    assert_eq!(bar_r5_hits, 1);

    // Now test cancel(): stage changes, cancel before bar 2, verify zero changes at bar 2!
    grid.arm_mute.arm();
    grid.press_rack_mute(r0);
    grid.press_track_mute(r0, t0);
    assert!(grid.arm_mute.has_staged_changes());
    grid.arm_mute.cancel();
    assert!(!grid.arm_mute.armed);
    assert!(!grid.arm_mute.has_staged_changes());
    assert_eq!(grid.arm_mute.staged_rack_mute_mask, 0);
    assert_eq!(grid.arm_mute.staged_track_mute_mask, [0; RACK_COUNT]);

    let rack_mask_before = grid.rack_muted_mask;
    let bar2 = bar_ticks * 2;
    while grid.global_tick < bar2 + 128 {
        let rep = grid.advance_block_with_patterns(
            BLOCK_FRAMES,
            SAMPLE_RATE_HZ,
            |_, _, _| None,
            &mut buf,
        );
        assert!(rep.commit_report.is_none());
    }
    assert_eq!(grid.rack_muted_mask, rack_mask_before);
    assert!(!grid.track(r0, t0).muted);
}

#[test]
fn m1_muted_rack_phase_lock_16_bars_zero_drift_wf10() {
    let mut grid = SequencerGrid::new();
    grid.set_bpm_x100(12_000);
    let r_audible = RackId::from_const(0);
    let r_muted = RackId::from_const(3);
    let t0 = TrackId::from_const(0);
    let t1 = TrackId::from_const(1);

    // Populate both racks identically: T01 = 16 steps, T02 = 13-step prime polymeter.
    for r in [r_audible, r_muted] {
        grid.track_mut(r, t0).set_length_steps(16);
        grid.track_mut(r, t0).toggle_step(StepIdx::from_const(0));
        grid.track_mut(r, t0).toggle_step(StepIdx::from_const(8));
        grid.track_mut(r, t1).set_length_steps(13);
        grid.track_mut(r, t1).toggle_step(StepIdx::from_const(0));
        grid.track_mut(r, t1).toggle_step(StepIdx::from_const(5));
    }

    grid.set_rack_muted(r_muted, true);
    grid.play();

    let bar_ticks = u64::from(DEFAULT_BAR_LENGTH_TICKS);
    let target_16_bars = bar_ticks * 16; // 61,440 ticks
    let mut buf = [SeqTrigger::empty(); 64];
    let mut audible_hits = 0usize;
    let mut muted_hits = 0usize;

    while grid.global_tick < target_16_bars {
        let n = grid.advance_block(BLOCK_FRAMES, SAMPLE_RATE_HZ, &mut buf);
        for ev in &buf[..n] {
            if ev.rack == r_audible {
                audible_hits += 1;
            } else if ev.rack == r_muted {
                muted_hits += 1;
            }
        }
    }

    assert!(audible_hits >= 60);
    assert_eq!(muted_hits, 0);

    // Verify 0 tick drift across both 16-step and 13-step polymetric tracks!
    for t in [t0, t1] {
        assert_eq!(
            grid.track(r_muted, t).step_cursor,
            grid.track(r_audible, t).step_cursor
        );
        assert_eq!(
            grid.track(r_muted, t).tick_in_step,
            grid.track(r_audible, t).tick_in_step
        );
        assert_eq!(
            grid.track(r_muted, t).total_ticks,
            grid.track(r_audible, t).total_ticks
        );
        assert_eq!(grid.track(r_muted, t).total_ticks, grid.global_tick);
    }

    // Unmute and advance 2 more bars: both racks must emit identical ticks, steps, and sample_offsets.
    grid.set_rack_muted(r_muted, false);
    let end_tick = grid.global_tick + bar_ticks * 2;
    let mut pairs_checked = 0usize;
    while grid.global_tick < end_tick {
        let n = grid.advance_block(BLOCK_FRAMES, SAMPLE_RATE_HZ, &mut buf);
        let mut aud_fields = [(0u8, 0u16, 0u8, 0u8, 0u8, 0u64); 16];
        let mut mut_fields = [(0u8, 0u16, 0u8, 0u8, 0u8, 0u64); 16];
        let mut na = 0usize;
        let mut nm = 0usize;
        for ev in &buf[..n] {
            let fields = (
                ev.step.get(),
                ev.sample_offset,
                ev.velocity,
                ev.ratchet_index,
                ev.ratchet_count,
                ev.tick,
            );
            if ev.rack == r_audible && na < aud_fields.len() {
                aud_fields[na] = fields;
                na += 1;
            } else if ev.rack == r_muted && nm < mut_fields.len() {
                mut_fields[nm] = fields;
                nm += 1;
            }
        }
        assert_eq!(na, nm);
        assert_eq!(&aud_fields[..na], &mut_fields[..nm]);
        pairs_checked += na;
    }
    assert!(pairs_checked >= 8);
}

#[test]
fn m1_probability_ratchets_1_to_8_micro_timing_swing_and_plocks() {
    let r0 = RackId::from_const(0);
    let t0 = TrackId::from_const(0);

    // 1. Probability: 0% never fires, 100% always fires, 50% deterministic across identical seeds.
    let mut prob_pat = PatternData::new();
    prob_pat.set_length_steps(3);
    let mut s_never = StepEvent::trigger(100);
    s_never.set_probability(0);
    let mut s_always = StepEvent::trigger(100);
    s_always.set_probability(100);
    let mut s_half = StepEvent::trigger(100);
    s_half.set_probability(50);
    prob_pat.set_step(StepIdx::from_const(0), s_never);
    prob_pat.set_step(StepIdx::from_const(1), s_always);
    prob_pat.set_step(StepIdx::from_const(2), s_half);

    let run_prob = |seed: u64| -> (usize, usize, Vec<u64>) {
        let mut g = SequencerGrid::new();
        g.set_rng_seed(seed);
        g.set_bpm_x100(12_000);
        g.play();
        let mut never_hits = 0usize;
        let mut always_hits = 0usize;
        let mut half_ticks = Vec::new();
        let mut scratch = [SeqTrigger::empty(); 32];
        // Run 60 steps = 20 full 3-step cycles (14,400 ticks = 7.5 s @ 120 BPM)
        let target_ticks = 60 * (DEFAULT_STEP_DIV_PPQ as u64);
        while g.global_tick < target_ticks {
            let rep = g.advance_block_with_patterns(
                BLOCK_FRAMES,
                SAMPLE_RATE_HZ,
                |r, t, _| {
                    if r == r0 && t == t0 {
                        Some(&prob_pat)
                    } else {
                        None
                    }
                },
                &mut scratch,
            );
            for ev in &scratch[..rep.triggers_emitted] {
                match ev.step.get() {
                    0 => never_hits += 1,
                    1 => always_hits += 1,
                    2 => half_ticks.push(ev.tick),
                    _ => {}
                }
            }
        }
        (never_hits, always_hits, half_ticks)
    };

    let (never_a, always_a, half_a) = run_prob(0xCAFE_BABE_1234_5678);
    let (never_b, always_b, half_b) = run_prob(0xCAFE_BABE_1234_5678);
    assert_eq!(never_a, 0);
    assert_eq!(never_b, 0);
    assert_eq!(always_a, 20);
    assert_eq!(always_b, 20);
    assert_eq!(half_a, half_b);
    assert!(
        half_a.len() > 2 && half_a.len() < 18,
        "50% probability produced degenerate hits: {}",
        half_a.len()
    );

    // 2. Ratchets 1..=8: verify exact sub-step count and monotonic ticks within the step.
    for ratchet in MIN_RATCHET..=MAX_RATCHET {
        let mut pat = PatternData::new();
        pat.set_length_steps(4);
        let mut ev = StepEvent::trigger(115);
        ev.set_ratchet(ratchet);
        pat.set_step(StepIdx::from_const(0), ev);

        let mut g = SequencerGrid::new();
        g.set_bpm_x100(12_000);
        g.play();
        let mut ticks = Vec::new();
        let mut scratch = [SeqTrigger::empty(); 32];
        // Advance 1 step (240 ticks)
        while g.global_tick < 240 {
            let rep = g.advance_block_with_patterns(
                BLOCK_FRAMES,
                SAMPLE_RATE_HZ,
                |r, t, _| {
                    if r == r0 && t == t0 {
                        Some(&pat)
                    } else {
                        None
                    }
                },
                &mut scratch,
            );
            for trig in &scratch[..rep.triggers_emitted] {
                assert_eq!(trig.ratchet_count, ratchet);
                ticks.push((trig.ratchet_index, trig.tick));
            }
        }
        assert_eq!(
            ticks.len(),
            usize::from(ratchet),
            "ratchet={ratchet} emitted wrong trigger count"
        );
        for (idx, &(r_idx, tick)) in ticks.iter().enumerate() {
            assert_eq!(r_idx, idx as u8);
            let expected_sub_tick = (240u64 * (idx as u64)) / u64::from(ratchet);
            assert_eq!(tick, expected_sub_tick);
        }
    }

    // 3. Micro-timing (-120..=+119), swing (50..=75), P-locks, and motion lanes.
    assert_eq!(swing_offset_ticks(0, MAX_SWING_PCT, 240), 0);
    assert_eq!(swing_offset_ticks(1, MIN_SWING_PCT, 240), 0);
    assert_eq!(swing_offset_ticks(1, MAX_SWING_PCT, 240), 120);

    let mut pat = PatternData::new();
    pat.set_length_steps(4);
    pat.set_swing_pct(65); // odd step delay = (15 * 2 * 240) / 100 = 72 ticks

    // Step 1 (odd): nominal 240 + swing 72 + micro(-120) = 192
    let mut s1 = StepEvent::trigger(95);
    s1.set_micro_offset(-999); // clamps to -120
    assert_eq!(s1.micro_offset_ticks, MIN_MICRO_OFFSET_TICKS);
    assert!(s1.set_plock(0, 0.25));
    assert!(s1.set_plock(5, 0.875));
    assert!(!s1.set_plock(1, f32::NAN));
    assert!(!s1.set_plock(2, f32::INFINITY));
    pat.set_step(StepIdx::from_const(1), s1);
    assert!(pat.set_motion(3, StepIdx::from_const(1), 177));

    // Step 2 (even): nominal 480 + swing 0 + micro(+119) = 599
    let mut s2 = StepEvent::trigger(120);
    s2.set_micro_offset(999); // clamps to +119
    assert_eq!(s2.micro_offset_ticks, MAX_MICRO_OFFSET_TICKS);
    s2.set_pitch_semitones(-12);
    pat.set_step(StepIdx::from_const(2), s2);

    let mut g = SequencerGrid::new();
    g.set_bpm_x100(12_000);
    g.play();
    let mut emitted = Vec::new();
    let mut scratch = [SeqTrigger::empty(); 32];
    while g.global_tick < 960 {
        let rep = g.advance_block_with_patterns(
            BLOCK_FRAMES,
            SAMPLE_RATE_HZ,
            |r, t, _| {
                if r == r0 && t == t0 {
                    Some(&pat)
                } else {
                    None
                }
            },
            &mut scratch,
        );
        emitted.extend_from_slice(&scratch[..rep.triggers_emitted]);
    }

    assert_eq!(emitted.len(), 2);
    assert_eq!(emitted[0].step.get(), 1);
    assert_eq!(emitted[0].tick, 240 + 72 - 120);
    assert_eq!(emitted[0].plock_mask, (1 << 0) | (1 << 5));
    assert!((emitted[0].plock_values[0] - 0.25).abs() < 1e-6);
    assert!((emitted[0].plock_values[5] - 0.875).abs() < 1e-6);
    assert_eq!(emitted[0].motion_values[3], 177);

    assert_eq!(emitted[1].step.get(), 2);
    assert_eq!(emitted[1].tick, 480 + 119);
    assert_eq!(emitted[1].pitch_semitones, -12);
}

#[test]
fn commit_report_any_changed_and_has_staged_changes_boundaries() {
    // 1. CommitReport::any_changed() when all masks are 0 (including non-zero tick) -> false.
    let empty_zero = CommitReport::empty(0);
    assert!(!empty_zero.any_changed());

    let empty_nonzero_tick = CommitReport::empty(u64::from(DEFAULT_BAR_LENGTH_TICKS));
    assert_eq!(empty_nonzero_tick.racks_toggled, 0);
    assert_eq!(empty_nonzero_tick.tracks_toggled, [0; RACK_COUNT]);
    assert!(!empty_nonzero_tick.any_changed());

    // 2. CommitReport::any_changed() when ONLY racks_toggled != 0 -> true (boundary bits 0 and 15).
    for bit in [0u16, 7u16, 15u16] {
        let mut only_rack = CommitReport::empty(960);
        only_rack.racks_toggled = 1u16 << bit;
        assert_eq!(only_rack.tracks_toggled, [0; RACK_COUNT]);
        assert!(only_rack.any_changed());
    }

    // 3. CommitReport::any_changed() when ONLY tracks_toggled[0] != 0 -> true.
    let mut only_track_r0 = CommitReport::empty(1_920);
    only_track_r0.tracks_toggled[0] = 1u16 << 0;
    assert_eq!(only_track_r0.racks_toggled, 0);
    assert!(only_track_r0.any_changed());

    // 4. CommitReport::any_changed() when ONLY tracks_toggled[15] != 0 -> true (catches < 16 off-by-one).
    let mut only_track_r15 = CommitReport::empty(1_920);
    only_track_r15.tracks_toggled[RACK_COUNT - 1] = 1u16 << 15;
    assert_eq!(only_track_r15.racks_toggled, 0);
    assert!(only_track_r15.any_changed());

    // Verify every single rack slot 0..16 independently reports true when only that slot is non-zero.
    for r in 0..RACK_COUNT {
        let mut rep = CommitReport::empty(3_840);
        rep.tracks_toggled[r] = 1u16 << (r % TRACK_COUNT);
        assert!(rep.any_changed());
    }

    // 5. ArmMuteLatch::has_staged_changes() when empty (new, default, armed with nothing staged) -> false.
    let mut latch = ArmMuteLatch::new();
    assert!(!latch.has_staged_changes());
    assert!(!ArmMuteLatch::default().has_staged_changes());

    // Unarmed staging must be a no-op.
    latch.stage_rack_toggle(RackId::from_const(0));
    latch.stage_track_toggle(RackId::from_const(15), TrackId::from_const(15));
    assert!(!latch.has_staged_changes());

    latch.arm();
    assert!(latch.armed);
    assert!(!latch.has_staged_changes());

    // 6. ArmMuteLatch::has_staged_changes() when ONLY rack staged -> true, and after cancel() -> false.
    latch.stage_rack_toggle(RackId::from_const(0));
    assert!(latch.is_rack_staged(RackId::from_const(0)));
    assert_eq!(latch.staged_track_mute_mask, [0; RACK_COUNT]);
    assert!(latch.has_staged_changes());
    // Double-toggling the same rack clears the bit back to empty.
    latch.stage_rack_toggle(RackId::from_const(0));
    assert!(!latch.has_staged_changes());

    latch.stage_rack_toggle(RackId::from_const(15));
    assert!(latch.is_rack_staged(RackId::from_const(15)));
    assert!(latch.has_staged_changes());
    latch.cancel();
    assert!(!latch.armed);
    assert!(!latch.has_staged_changes());
    assert_eq!(latch.staged_rack_mute_mask, 0);
    assert_eq!(latch.staged_track_mute_mask, [0; RACK_COUNT]);

    // 7. ArmMuteLatch::has_staged_changes() when ONLY track on rack 0 staged -> true, then cancel() -> false.
    latch.arm();
    latch.stage_track_toggle(RackId::from_const(0), TrackId::from_const(0));
    assert_eq!(latch.staged_rack_mute_mask, 0);
    assert!(latch.is_track_staged(RackId::from_const(0), TrackId::from_const(0)));
    assert!(latch.has_staged_changes());
    latch.cancel();
    assert!(!latch.armed);
    assert!(!latch.has_staged_changes());

    // 8. ArmMuteLatch::has_staged_changes() when ONLY track on rack 15 staged -> true, then cancel() -> false.
    latch.arm();
    latch.stage_track_toggle(RackId::from_const(15), TrackId::from_const(15));
    assert_eq!(latch.staged_rack_mute_mask, 0);
    assert!(latch.is_track_staged(RackId::from_const(15), TrackId::from_const(15)));
    assert!(latch.has_staged_changes());
    latch.cancel();
    assert!(!latch.armed);
    assert!(!latch.has_staged_changes());

    // Exhaustive rack index sweep 0..16 with only that rack's track staged, followed by cancel().
    for r in 0..RACK_COUNT {
        let rack = RackId::clamped(r as u8);
        let track = TrackId::clamped((TRACK_COUNT - 1 - r) as u8);
        latch.arm();
        latch.stage_track_toggle(rack, track);
        assert_eq!(latch.staged_rack_mute_mask, 0);
        assert!(latch.is_track_staged(rack, track));
        assert!(latch.has_staged_changes());
        latch.cancel();
        assert!(!latch.armed);
        assert!(!latch.has_staged_changes());
    }
}

#[test]
fn m3_latch_stage_track_toggle_xor_and_is_rack_and_track_staged_false_true_boundaries() {
    let mut latch = ArmMuteLatch::new();
    let r0 = RackId::from_const(0);
    let r3 = RackId::from_const(3);
    let r15 = RackId::from_const(15);
    let t0 = TrackId::from_const(0);
    let t5 = TrackId::from_const(5);
    let t15 = TrackId::from_const(15);

    // Unstaged initial state MUST report false for every rack & track!
    for r in 0..RACK_COUNT {
        let rack = RackId::clamped(r as u8);
        assert!(!latch.is_rack_staged(rack));
        for t in 0..TRACK_COUNT {
            assert!(!latch.is_track_staged(rack, TrackId::clamped(t as u8)));
        }
    }

    // arm_with_quantize and set_commit_quantize update commit_quantize and armed state.
    latch.arm_with_quantize(LaunchQuantize::Beat);
    assert!(latch.armed);
    assert_eq!(latch.commit_quantize, LaunchQuantize::Beat);
    latch.set_commit_quantize(LaunchQuantize::Immediate);
    assert_eq!(latch.commit_quantize, LaunchQuantize::Immediate);

    // Rack staging: toggling r3 ON sets ONLY r3 to true (siblings remain false), toggling OFF returns false!
    latch.stage_rack_toggle(r3);
    assert!(latch.is_rack_staged(r3));
    assert!(!latch.is_rack_staged(r0));
    assert!(!latch.is_rack_staged(r15));
    assert!(latch.has_staged_changes());

    latch.stage_rack_toggle(r3);
    assert!(!latch.is_rack_staged(r3));
    assert!(!latch.has_staged_changes());

    // Track staging: toggling (r3, t5) ON sets ONLY (r3, t5) to true; siblings remain false;
    // toggling (r3, t5) a SECOND time MUST XOR it back OFF (kills `^=` -> `|=` mutant)!
    assert!(!latch.is_track_staged(r3, t5));
    latch.stage_track_toggle(r3, t5);
    assert!(latch.is_track_staged(r3, t5));
    assert!(!latch.is_track_staged(r3, t0));
    assert!(!latch.is_track_staged(r3, t15));
    assert!(!latch.is_track_staged(r0, t5));
    assert!(!latch.is_track_staged(r15, t5));
    assert!(latch.has_staged_changes());

    // Second toggle clears (r3, t5) back to false!
    latch.stage_track_toggle(r3, t5);
    assert!(!latch.is_track_staged(r3, t5));
    assert_eq!(latch.staged_track_mute_mask[r3.index()], 0);
    assert!(!latch.has_staged_changes());

    // Boundary bits (r0, t0) and (r15, t15) toggle ON then OFF cleanly without affecting each other.
    latch.stage_track_toggle(r0, t0);
    latch.stage_track_toggle(r15, t15);
    assert!(latch.is_track_staged(r0, t0));
    assert!(latch.is_track_staged(r15, t15));
    assert!(!latch.is_track_staged(r0, t15));
    assert!(!latch.is_track_staged(r15, t0));

    latch.stage_track_toggle(r0, t0);
    assert!(!latch.is_track_staged(r0, t0));
    assert!(latch.is_track_staged(r15, t15));
    assert!(latch.has_staged_changes());

    latch.stage_track_toggle(r15, t15);
    assert!(!latch.is_track_staged(r15, t15));
    assert!(!latch.has_staged_changes());
}
