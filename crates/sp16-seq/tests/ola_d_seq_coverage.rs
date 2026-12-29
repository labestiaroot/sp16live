#![forbid(unsafe_code)]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use sp16_core::{PatternId, RackId, StepIdx, TrackId};
use sp16_seq::{
    rotate_step_mask, ArrangerRtSection, ArrangerRtState, LaunchQuantize, LockChange, NoteOffEvent,
    NoteOffScheduler, PatternData, PatternLaunchScope, RetriggerSpeed, SeqRng, SequencerGrid,
    StepClipboard, StepEvent,
};

fn ev(due: u64, rack: u8, track: u8, tag: u32, choke: u8) -> NoteOffEvent {
    NoteOffEvent {
        due_sample: due,
        rack: RackId::new(rack).unwrap(),
        track: TrackId::new(track).unwrap(),
        voice_tag: tag,
        note: 60,
        choke_group: choke,
    }
}

#[test]
fn note_off_queue_replace_cancel_extend_tiebreak_and_inclusive_pop() {
    let mut q = NoteOffScheduler::new();

    // Insert events with identical due_sample to cover tie-breaking across rack, track, voice_tag.
    assert!(q.schedule(ev(100, 2, 1, 10, 1)).is_none());
    assert!(q.schedule(ev(100, 1, 2, 20, 1)).is_none());
    assert!(q.schedule(ev(100, 1, 1, 30, 2)).is_none());
    assert!(q.schedule(ev(100, 1, 1, 5, 2)).is_none());
    assert!(q.schedule(ev(200, 0, 0, 1, 3)).is_none());
    assert!(q.schedule(ev(300, 0, 1, 2, 3)).is_none());
    assert!(q.schedule(ev(400, 0, 2, 3, 0)).is_none());

    // schedule_or_replace_voice: earlier due (sift_up) and later due (sift_down) and brand-new insert.
    assert!(q.schedule_or_replace_voice(ev(50, 1, 1, 30, 2)).is_none());
    assert!(q.schedule_or_replace_voice(ev(350, 1, 1, 30, 2)).is_none());
    assert!(q.schedule_or_replace_voice(ev(150, 3, 3, 99, 4)).is_none());

    // extend_track_due on (0, 0) pushes due_sample 200 -> 250; second call with smaller min changes 0.
    let changed = q.extend_track_due(RackId::ZERO, TrackId::ZERO, 250);
    assert_eq!(changed, 1);
    assert_eq!(q.extend_track_due(RackId::ZERO, TrackId::ZERO, 100), 0);

    // cancel_voice: hit (triggers remove_at) and miss.
    let cancelled = q.cancel_voice(RackId::new(3).unwrap(), TrackId::new(3).unwrap(), 99);
    assert!(cancelled.is_some());
    assert!(q
        .cancel_voice(RackId::new(3).unwrap(), TrackId::new(3).unwrap(), 99)
        .is_none());

    // cancel_choke_group: group 0 -> 0, group 3 on rack 0 excluding track 0 cancels track 1.
    let mut buf = [NoteOffEvent::empty(); 16];
    assert_eq!(
        q.cancel_choke_group(RackId::ZERO, TrackId::ZERO, 0, &mut buf),
        0
    );
    let choke_n = q.cancel_choke_group(RackId::ZERO, TrackId::ZERO, 3, &mut buf);
    assert_eq!(choke_n, 1);
    assert_eq!(buf[0].track, TrackId::new(1).unwrap());

    // cancel_track removes (0, 2).
    let trk_n = q.cancel_track(RackId::ZERO, TrackId::new(2).unwrap(), &mut buf);
    assert_eq!(trk_n, 1);

    // pop_due_inclusive pops everything with due_sample <= 100 in deterministic rack/track/tag order.
    let popped = q.pop_due_inclusive(100, &mut buf);
    assert_eq!(popped, 3);
    assert_eq!(buf[0].rack, RackId::new(1).unwrap());
    assert_eq!(buf[0].track, TrackId::new(1).unwrap());
    assert_eq!(buf[0].voice_tag, 5);
    assert_eq!(buf[1].rack, RackId::new(1).unwrap());
    assert_eq!(buf[1].track, TrackId::new(2).unwrap());
    assert_eq!(buf[2].rack, RackId::new(2).unwrap());

    // Drain remaining events cleanly.
    let rem = q.drain_all(&mut buf);
    assert_eq!(rem, 2);
    assert_eq!(q.pop_earliest(), None);
}

#[test]
fn pattern_helpers_lock_change_retrig_rotate_tie_plock_and_motion_clipboard() {
    // LockChange::from_u8 exhaustive.
    assert_eq!(LockChange::from_u8(0), LockChange::Revert);
    assert_eq!(LockChange::from_u8(1), LockChange::Hold);
    assert_eq!(LockChange::from_u8(2), LockChange::Glide);
    assert_eq!(LockChange::from_u8(3), LockChange::Ring);
    assert_eq!(LockChange::from_u8(99), LockChange::Revert);

    // RetriggerSpeed::from_u8 and window_denominator exhaustive.
    let speeds = [
        (0u8, RetriggerSpeed::Step1, 1u8),
        (1, RetriggerSpeed::Half, 2),
        (2, RetriggerSpeed::Third, 3),
        (3, RetriggerSpeed::Quarter, 4),
        (4, RetriggerSpeed::Sixth, 6),
        (5, RetriggerSpeed::Eighth, 8),
        (99, RetriggerSpeed::Step1, 1),
    ];
    for (raw, expected, denom) in speeds {
        let s = RetriggerSpeed::from_u8(raw);
        assert_eq!(s, expected);
        assert_eq!(s.window_denominator(), denom);
    }

    // rotate_step_mask: positive, negative, zero delta, full wrap, zero/clamped length.
    assert_eq!(rotate_step_mask(0b0001, 4, 1), 0b0010);
    assert_eq!(rotate_step_mask(0b0001, 4, -1), 0b1000);
    assert_eq!(rotate_step_mask(0b0101, 4, 0), 0b0101);
    assert_eq!(rotate_step_mask(0b0101, 4, 4), 0b0101);
    assert_eq!(rotate_step_mask(0b1111, 0, 1), 0b1111);

    // StepEvent::tie, set_plock, clear_plock, and StepClipboard copy/paste with motion.
    let mut tie = StepEvent::tie();
    assert!(tie.active);
    assert!(tie.set_plock(0, 0.75));
    assert!(tie.set_plock(5, -0.5));
    tie.clear_plock(0);
    tie.clear_plock(99); // OOB no-op

    let mut pat = PatternData::new();
    let s0 = StepIdx::new(0).unwrap();
    let s3 = StepIdx::new(3).unwrap();
    pat.paste_step(s0, tie);
    assert!(pat.set_motion(0, s0, 64));
    assert!(pat.set_motion(2, s0, 200));

    let empty_clip = StepClipboard::empty();
    assert!(!empty_clip.event.active);

    let clip = pat.copy_step_with_motion(s0);
    pat.paste_step_with_motion(s3, &clip);
    assert!(pat.copy_step(s3).active);
    assert_eq!(pat.motion_snapshot(s3)[0], 64);
    assert_eq!(pat.motion_snapshot(s3)[2], 200);

    // copy_bar & paste_bar including OOB bar index clamping.
    let bar = pat.copy_bar(99);
    pat.paste_bar(1, &bar);
}

#[test]
fn arranger_rt_set_clear_remove_bpm_override_and_grid_helpers() {
    let mut arr = ArrangerRtState::new();
    assert!(arr.is_empty());
    assert_eq!(arr.effective_bpm_x100(), 12000);

    let mut s0 = ArrangerRtSection::new();
    s0.bars = 2;
    s0.repeat_count = 1;
    s0.bpm_override = Some(13200);
    s0.set_rack_active(RackId::ZERO, true);
    s0.set_rack_active(RackId::new(1).unwrap(), true);
    s0.set_rack_active(RackId::new(1).unwrap(), false);
    assert_eq!(s0.active_racks_mask & 0b11, 0b01);

    assert_eq!(arr.push_section(s0), Some(0));
    let mut s1 = s0;
    s1.bpm_override = None;
    assert_eq!(arr.push_section(s1), Some(1));
    assert!(arr.set_section(1, s1));
    assert!(!arr.set_section(99, s1));

    // Start song mode -> effective_bpm_x100 returns override while playing, restored BPM when stopped.
    assert!(arr.start_from_section(0, 0xFFFF, 12000).is_some());
    assert_eq!(arr.effective_bpm_x100(), 13200);
    let restored = arr.stop().expect("saved pre-song state");
    assert_eq!(restored.pre_song_racks_mask, 0xFFFF);
    assert_eq!(restored.restore_bpm_x100, 12000);
    assert_eq!(arr.effective_bpm_x100(), 12000);

    // remove_section shifting and removing down to empty.
    assert!(arr.start_from_section(0, 0x000F, 12500).is_some());
    assert!(arr.remove_section(0));
    assert!(arr.remove_section(0));
    assert!(!arr.remove_section(0));
    assert!(arr.is_empty());

    // clear_sections resets everything cleanly.
    assert_eq!(arr.push_section(s0), Some(0));
    arr.clear_sections();
    assert!(arr.is_empty());

    // SequencerGrid helpers: apply_pattern_meta, apply_euclidean, toggle_track_solo, queue_pattern_launch, reapply_current_arranger_section.
    let mut grid = SequencerGrid::new();
    let pat = PatternData::new();
    grid.track_mut(RackId::ZERO, TrackId::ZERO)
        .apply_pattern_meta(&pat);
    let euc = grid
        .track_mut(RackId::ZERO, TrackId::ZERO)
        .apply_euclidean(5, 1);
    assert_eq!(euc.count_ones(), 5);

    grid.toggle_track_solo(RackId::ZERO, TrackId::ZERO);
    assert!(grid.track(RackId::ZERO, TrackId::ZERO).solo);
    grid.toggle_track_solo(RackId::ZERO, TrackId::ZERO);
    assert!(!grid.track(RackId::ZERO, TrackId::ZERO).solo);

    grid.queue_pattern_launch(
        PatternLaunchScope::Track(RackId::ZERO, TrackId::ZERO),
        PatternId::new(2).unwrap(),
        LaunchQuantize::Bar,
    );
    grid.arranger.push_section(s0);
    assert!(grid.arranger.start_from_section(0, 0x0001, 12000).is_some());
    grid.reapply_current_arranger_section(|_, _, _| None);
}

#[test]
fn seq_rng_next_u64_and_roll_percent_boundaries() {
    use sp16_seq::DEFAULT_RNG_SEED;

    let mut rng = SeqRng::new(0);
    assert_eq!(rng.state(), DEFAULT_RNG_SEED);
    let a = rng.next_u64();
    assert_eq!(a, 0xc445_0e56_ea2f_c66e);
    assert_eq!(rng.state(), a);
    let b = rng.next_u64();
    assert_eq!(b, 0xfc2e_a53a_b003_c262);
    assert_eq!(rng.state(), b);

    // Exact roll_percent boundary at next_u64() % 100 == 74 (kills < vs <=, % vs / or +).
    let mut r_lo = SeqRng::new(DEFAULT_RNG_SEED);
    assert!(!r_lo.roll_percent(74));
    let mut r_hi = SeqRng::new(DEFAULT_RNG_SEED);
    assert!(r_hi.roll_percent(75));

    // Exact step_probability_pass golden thresholds across varying rack/track/pat/step/ppq.
    let base = SeqRng::default();
    let cases = [
        (1u8, 2u8, 3u8, 7u64, 96i64, 58u8),
        (3, 5, 7, 11, 192, 94),
        (0, 1, 2, 0, 0, 61),
        (2, 0, 1, 5, 48, 84),
        (4, 9, 12, 31, 384, 46),
    ];
    for (r, t, pat, gstep, ppq, thresh) in cases {
        let rack = RackId::new(r).unwrap();
        let track = TrackId::new(t).unwrap();
        assert!(!base.step_probability_pass(rack, track, pat, gstep, ppq, 0));
        assert!(!base.step_probability_pass(rack, track, pat, gstep, ppq, 1));
        assert!(base.step_probability_pass(rack, track, pat, gstep, ppq, 100));
        assert!(!base.step_probability_pass(rack, track, pat, gstep, ppq, thresh));
        assert!(base.step_probability_pass(rack, track, pat, gstep, ppq, thresh + 1));
    }
    // Distinct pattern_index with rack=0, track=0 kills `|` -> `&` on pattern_index.
    let mut diff_found = false;
    for p in 1..=99u8 {
        if base.step_probability_pass(RackId::ZERO, TrackId::ZERO, 3, 7, 96, p)
            != base.step_probability_pass(RackId::ZERO, TrackId::ZERO, 0, 7, 96, p)
        {
            diff_found = true;
            break;
        }
    }
    assert!(
        diff_found,
        "pattern_index must affect step_probability_pass"
    );

    for _ in 0..32 {
        assert!(!rng.roll_percent(0));
        assert!(rng.roll_percent(100));
    }
    let hits = (0..256).filter(|_| rng.roll_percent(50)).count();
    assert!(hits > 64 && hits < 192, "unexpected 50% hits={hits}");
}

#[test]
fn ola_f_live_rec_and_scale_mutant_killers() {
    use sp16_seq::{ChordType, LiveRecState, RecPhase, ScaleEngine, ScaleKind, PPQ};

    // 1. LiveRecState: erase toggle, begin_session(0) default bar = PPQ*4, stop_session, precount beats, advance_precount_frames zero guards.
    let mut rec = LiveRecState::new();
    rec.set_pre_count_bars(2);
    rec.set_erase_held(true);
    assert!(rec.erase_held);
    rec.set_erase_held(false);
    assert!(!rec.erase_held);

    // bar_length_ticks == 0 falls back to PPQ * 4 (= 192), total = 2 * 192 = 384.
    rec.begin_session(0);
    assert!(rec.is_pre_counting());
    assert_eq!(rec.pre_count_remaining_ticks(), (PPQ as u64) * 4 * 2);

    // Advance partial beat (24 ticks), then full beats to transition cleanly to Recording.
    let r1 = rec.advance_precount(24, 0, 0);
    assert!(!r1.recording_started);
    let r2 = rec.advance_precount(48, 0, 0);
    assert!(!r2.recording_started);
    let r3 = rec.advance_precount((PPQ as u64) * 4 * 2, 0, 0);
    assert!(r3.recording_started);
    assert!(!rec.is_pre_counting());
    assert!(rec.is_recording_now());

    // stop_session resets phase to Idle.
    rec.stop_session();
    assert_eq!(rec.phase, RecPhase::Idle);
    assert!(!rec.is_pre_counting());
    assert!(!rec.is_recording_now());

    // advance_precount_frames zero guards (frames=0, sr=0, bpm=0).
    rec.begin_session(192);
    assert!(
        !rec.advance_precount_frames(0, 44_100, 12_000, 192)
            .recording_started
    );
    assert!(
        !rec.advance_precount_frames(64, 0, 12_000, 192)
            .recording_started
    );
    assert!(
        !rec.advance_precount_frames(64, 44_100, 0, 192)
            .recording_started
    );

    // 2. ScaleKind::contains_midi_note, ChordType::name, ScaleEngine bounds & clamping.
    assert!(ScaleKind::Major.contains_midi_note(0, 60));
    assert!(!ScaleKind::Major.contains_midi_note(0, 61));
    assert!(ScaleKind::Major.contains_midi_note(2, 62));
    assert!(!ScaleKind::Major.contains_midi_note(2, 63));
    assert_ne!(ChordType::Triad.name(), "xyzzy");
    assert_ne!(ChordType::Seventh.name(), "xyzzy");
    assert_ne!(ChordType::Sus2.name(), "xyzzy");

    let mut eng = ScaleEngine::new();
    eng.set_base_midi_note(120);
    eng.set_octave_shift(3);
    assert_eq!(eng.pad_midi_note(0), 127);
    assert_eq!(eng.pad_midi_note(20), eng.pad_midi_note(15));
    eng.set_inversion(3);
    let v_oob = eng.pad_chord_voicing(20);
    let v_15 = eng.pad_chord_voicing(15);
    assert_eq!(v_oob, v_15);
    for &n in &v_15.midi_notes[..usize::from(v_15.len)] {
        assert!(n <= 127);
    }
    eng.set_base_midi_note(0);
    eng.set_octave_shift(-4);
    assert_eq!(eng.pad_midi_note(0), 0);
}

#[test]
fn ola_f_note_off_and_arranger_rt_mutant_killers() {
    use sp16_core::{PatternId, RackId, TrackId};
    use sp16_seq::{ArrangerRtSection, ArrangerRtState, NoteOffEvent, NoteOffScheduler};

    // 1. NoteOffScheduler: is_empty, is_full, capacity, peek, tie-break ordering (due_sample, rack, track, note, voice_tag)
    let mut sched = NoteOffScheduler::new();
    assert!(sched.is_empty());
    assert!(!sched.is_full());
    assert_eq!(sched.capacity(), 256);
    assert!(sched.peek().is_none());

    let r0 = RackId::from_const(0);
    let r1 = RackId::from_const(1);
    let t0 = TrackId::from_const(0);
    let t1 = TrackId::from_const(1);

    // Insert out-of-order events with identical due_sample to test every tie-breaker field in order_lt
    let evs = [
        NoteOffEvent::new(100, r1, t0, 60, 5),
        NoteOffEvent::new(100, r0, t1, 60, 5),
        NoteOffEvent::new(100, r0, t0, 64, 5),
        NoteOffEvent::new(100, r0, t0, 60, 6),
        NoteOffEvent::new(100, r0, t0, 60, 5),
        NoteOffEvent::new(50, r1, t1, 72, 9),
    ];
    for ev in evs {
        assert!(sched.schedule(ev).is_none());
    }
    assert!(!sched.is_empty());
    assert!(!sched.is_full());
    assert_eq!(sched.peek().map(|e| e.due_sample), Some(50));

    // pop_due(50) is exclusive (< 50 => 0), pop_due_inclusive(50) pops due_sample == 50
    let mut popped = [NoteOffEvent::empty(); 8];
    assert_eq!(sched.pop_due(50, &mut popped), 0);
    assert_eq!(sched.pop_due_inclusive(50, &mut popped), 1);
    assert_eq!(popped[0].due_sample, 50);

    // pop_due(101) pops remaining 5 in exact deterministic tie-break order
    assert_eq!(sched.pop_due(101, &mut popped), 5);
    assert_eq!(popped[0], NoteOffEvent::new(100, r0, t0, 60, 5));
    assert_eq!(popped[1], NoteOffEvent::new(100, r0, t0, 60, 6));
    assert_eq!(popped[2], NoteOffEvent::new(100, r0, t0, 64, 5));
    assert_eq!(popped[3], NoteOffEvent::new(100, r0, t1, 60, 5));
    assert_eq!(popped[4], NoteOffEvent::new(100, r1, t0, 60, 5));
    assert!(sched.is_empty());

    // cancel_voice precision: must match rack AND track AND voice_tag, not OR
    let _ = sched.schedule(NoteOffEvent::new(200, r0, t0, 60, 1));
    let _ = sched.schedule(NoteOffEvent::new(200, r0, t1, 62, 1));
    let _ = sched.schedule(NoteOffEvent::new(200, r1, t0, 64, 1));
    assert!(sched.cancel_voice(r0, t0, 1).is_some());
    assert_eq!(sched.len(), 2);

    // 2. ArrangerRtSection: clamp_section_bars, clamp_section_repeats, with_config, is_rack_active
    let mut pats_oob = [0u8; 16];
    pats_oob[0] = 99;
    pats_oob[1] = PatternId::MAX;
    let s_zero = ArrangerRtSection::with_config(0, 0, 0b0000_0000_0000_1001, pats_oob, None);
    assert_eq!(s_zero.bars, 1);
    assert_eq!(s_zero.repeat_count, 1);
    assert_eq!(s_zero.bpm_override, None);
    assert_eq!(s_zero.rack_patterns[0], PatternId::MAX);
    assert_eq!(s_zero.rack_patterns[1], PatternId::MAX);
    assert!(s_zero.is_rack_active(RackId::from_const(0)));
    assert!(!s_zero.is_rack_active(RackId::from_const(1)));
    assert!(s_zero.is_rack_active(RackId::from_const(3)));
    assert!(!s_zero.is_rack_active(RackId::from_const(15)));

    let s_high = ArrangerRtSection::with_config(200, 200, 0x8000, [1u8; 16], Some(40_000));
    assert_eq!(s_high.bars, 99);
    assert_eq!(s_high.repeat_count, 99);
    assert!(s_high.bpm_override.unwrap_or(0) <= 30_000);
    assert!(s_high.is_rack_active(RackId::from_const(15)));
    assert!(!s_high.is_rack_active(RackId::from_const(0)));

    let s_mid = ArrangerRtSection::with_config(4, 2, 0xFFFF, [2u8; 16], Some(12_800));
    assert_eq!(s_mid.bars, 4);
    assert_eq!(s_mid.repeat_count, 2);
    assert_eq!(s_mid.bpm_override, Some(12_800));

    // 3. ArrangerRtState: len, is_empty, replace_sections, remove_section shift & bounds
    let mut arr = ArrangerRtState::new();
    assert!(arr.is_empty());
    assert_eq!(arr.len(), 0);
    arr.replace_sections(&[s_zero, s_high, s_mid]);
    assert!(!arr.is_empty());
    assert_eq!(arr.len(), 3);
    assert_eq!(arr.section(0).map(|s| s.bars), Some(1));
    assert_eq!(arr.section(1).map(|s| s.bars), Some(99));
    assert_eq!(arr.section(2).map(|s| s.bars), Some(4));

    assert!(arr.remove_section(0));
    assert_eq!(arr.len(), 2);
    assert_eq!(arr.section(0).map(|s| s.bars), Some(99));
    assert_eq!(arr.section(1).map(|s| s.bars), Some(4));
    assert!(arr.section(2).is_none());
    assert!(!arr.remove_section(99));
}

#[test]
fn ola_f_pattern_and_grid_mutant_killers() {
    use sp16_core::{LockSlot, PatternId, RackId, StepIdx, TrackId};
    use sp16_seq::{
        clamp_choke_group, clamp_micro_offset, clamp_pitch_semitones, clamp_probability,
        clamp_ratchet, clamp_steps, clamp_swing_pct, clamp_velocity, euclidean_mask,
        rotate_step_mask, swing_offset_ticks, LockChange, LockRuntimeState, PatternData,
        RetriggerSpeed, SeqTrigger, SequencerGrid, StepClipboard, StepEvent, StepKind, StepLock,
        StepLockBank, TrackSeqState, TrigCondition, DEFAULT_STEP_DIV_PPQ,
    };

    assert_eq!(clamp_steps(0), 1);
    assert_eq!(clamp_steps(1), 1);
    assert_eq!(clamp_steps(64), 64);
    assert_eq!(clamp_steps(65), 64);
    assert_eq!(clamp_velocity(0), 1);
    assert_eq!(clamp_velocity(1), 1);
    assert_eq!(clamp_velocity(127), 127);
    assert_eq!(clamp_velocity(128), 127);
    assert_eq!(clamp_probability(0), 0);
    assert_eq!(clamp_probability(100), 100);
    assert_eq!(clamp_probability(101), 100);
    assert_eq!(clamp_probability(255), 100);
    assert_eq!(clamp_micro_offset(-121), -120);
    assert_eq!(clamp_micro_offset(-120), -120);
    assert_eq!(clamp_micro_offset(119), 119);
    assert_eq!(clamp_micro_offset(120), 119);
    assert_eq!(clamp_ratchet(0), 1);
    assert_eq!(clamp_ratchet(1), 1);
    assert_eq!(clamp_ratchet(8), 8);
    assert_eq!(clamp_ratchet(9), 8);
    assert_eq!(clamp_pitch_semitones(-25), -24);
    assert_eq!(clamp_pitch_semitones(-24), -24);
    assert_eq!(clamp_pitch_semitones(24), 24);
    assert_eq!(clamp_pitch_semitones(25), 24);
    assert_eq!(clamp_swing_pct(49), 50);
    assert_eq!(clamp_swing_pct(50), 50);
    assert_eq!(clamp_swing_pct(75), 75);
    assert_eq!(clamp_swing_pct(76), 75);
    assert_eq!(clamp_choke_group(0), 0);
    assert_eq!(clamp_choke_group(8), 8);
    assert_eq!(clamp_choke_group(9), 8);

    let mut pat = PatternData::new();
    for &i in &[0u8, 15, 63] {
        let si = StepIdx::clamped(i);
        assert!(!pat.step(si).active);
        pat.toggle_step(si);
        assert!(pat.step(si).active);
        pat.toggle_step(si);
        assert!(!pat.step(si).active);
    }
    let oob = StepIdx::clamped(64);
    assert_eq!(oob.get(), 63);
    pat.toggle_step(oob);
    assert!(pat.step(StepIdx::from_const(63)).active);

    for (inp, exp) in [(0u8, 1u8), (1, 1), (64, 64), (65, 64), (255, 64)] {
        pat.set_length_steps(inp);
        assert_eq!(pat.length_steps, exp);
        assert_eq!(pat.clamped_length(), exp);
    }

    for (inp, exp) in [
        (0u8, 50u8),
        (49, 50),
        (50, 50),
        (75, 75),
        (76, 75),
        (255, 75),
    ] {
        pat.set_swing_pct(inp);
        assert_eq!(pat.swing_pct, exp);
        assert_eq!(pat.clamped_swing_pct(), exp);
    }

    assert_eq!(swing_offset_ticks(0, 75, 240), 0);
    assert_eq!(swing_offset_ticks(2, 75, 240), 0);
    assert_eq!(swing_offset_ticks(1, 50, 240), 0);
    assert_eq!(swing_offset_ticks(1, 75, 240), 120);
    assert_eq!(swing_offset_ticks(1, 66, 240), 76);
    assert_eq!(swing_offset_ticks(1, 75, 0), 0);
    assert_eq!(swing_offset_ticks(1, 75, -10), 0);

    assert_eq!(rotate_step_mask(0b0001, 4, 1), 0b0010);
    assert_eq!(rotate_step_mask(0b0001, 4, -1), 0b1000);
    assert_eq!(rotate_step_mask(0b0101, 4, 0), 0b0101);
    assert_eq!(rotate_step_mask(0b0101, 4, 4), 0b0101);
    assert_eq!(rotate_step_mask(0b0101, 4, -4), 0b0101);
    let hm = rotate_step_mask((1u64 << 63) | 0b0001, 4, 1);
    assert_eq!(hm, (1u64 << 63) | 0b0010);
    assert_eq!(rotate_step_mask(1, 64, 63), 1u64 << 63);
    assert_eq!(rotate_step_mask(1u64 << 63, 64, 1), 1);
    assert_eq!(rotate_step_mask(0b1010, 1, 3), 0b1010);
    assert_eq!(rotate_step_mask(0b1010, 0, 3), 0b1010);

    let mut rp = PatternData::new();
    rp.set_length_steps(4);
    rp.set_step(StepIdx::from_const(0), StepEvent::trigger(10));
    rp.set_motion(1, StepIdx::from_const(0), 77);
    rp.rotate_steps(1);
    assert!(rp.step(StepIdx::from_const(1)).active);
    assert_eq!(rp.motion_at(1, StepIdx::from_const(1)), 77);
    rp.rotate_steps(-1);
    assert!(rp.step(StepIdx::from_const(0)).active);
    assert_eq!(rp.motion_at(1, StepIdx::from_const(0)), 77);

    let mut ev = StepEvent::empty();
    ev.set_velocity(0);
    assert_eq!(ev.velocity, 1);
    ev.set_velocity(1);
    assert_eq!(ev.velocity, 1);
    ev.set_velocity(127);
    assert_eq!(ev.velocity, 127);
    ev.set_velocity(128);
    assert_eq!(ev.velocity, 127);
    ev.set_probability(0);
    assert_eq!(ev.probability, 0);
    ev.set_probability(100);
    assert_eq!(ev.probability, 100);
    ev.set_probability(101);
    assert_eq!(ev.probability, 100);
    ev.set_probability(255);
    assert_eq!(ev.probability, 100);
    ev.set_micro_offset(-121);
    assert_eq!(ev.micro_offset_ticks, -120);
    ev.set_micro_offset(-120);
    assert_eq!(ev.micro_offset_ticks, -120);
    ev.set_micro_offset(119);
    assert_eq!(ev.micro_offset_ticks, 119);
    ev.set_micro_offset(120);
    assert_eq!(ev.micro_offset_ticks, 119);
    ev.set_ratchet(0);
    assert_eq!(ev.ratchet, 1);
    ev.set_ratchet(1);
    assert_eq!(ev.ratchet, 1);
    ev.set_ratchet(8);
    assert_eq!(ev.ratchet, 8);
    ev.set_ratchet(9);
    assert_eq!(ev.ratchet, 8);
    ev.set_pitch_semitones(-25);
    assert_eq!(ev.pitch_semitones, -24);
    ev.set_pitch_semitones(-24);
    assert_eq!(ev.pitch_semitones, -24);
    ev.set_pitch_semitones(24);
    assert_eq!(ev.pitch_semitones, 24);
    ev.set_pitch_semitones(25);
    assert_eq!(ev.pitch_semitones, 24);

    assert_eq!(
        TrigCondition::Ratio(0, 0).sanitized(),
        TrigCondition::Ratio(1, 1)
    );
    assert_eq!(
        TrigCondition::Ratio(9, 9).sanitized(),
        TrigCondition::Ratio(8, 8)
    );
    assert_eq!(
        TrigCondition::Ratio(2, 1).sanitized(),
        TrigCondition::Ratio(1, 1)
    );
    assert_eq!(
        TrigCondition::Ratio(3, 4).sanitized(),
        TrigCondition::Ratio(3, 4)
    );
    assert!(!TrigCondition::Always.is_conditional());
    assert!(TrigCondition::Fill.is_conditional());
    assert!(TrigCondition::Pre.depends_on_prev());
    assert!(!TrigCondition::Ratio(1, 2).depends_on_prev());
    assert!(TrigCondition::Ratio(1, 2).evaluate(0, false, false));
    assert!(!TrigCondition::Ratio(1, 2).evaluate(1, false, false));
    assert!(TrigCondition::Ratio(2, 2).evaluate(1, false, false));
    assert!(TrigCondition::Fill.evaluate(0, true, false));
    assert!(!TrigCondition::Fill.evaluate(0, false, false));
    assert!(TrigCondition::NotFill.evaluate(0, false, false));
    assert!(!TrigCondition::NotFill.evaluate(0, true, false));
    assert!(TrigCondition::First.evaluate(0, false, false));
    assert!(!TrigCondition::First.evaluate(1, false, false));
    assert!(TrigCondition::Pre.evaluate(0, false, true));
    assert!(!TrigCondition::Pre.evaluate(0, false, false));
    assert!(TrigCondition::NotPre.evaluate(0, false, false));
    assert!(!TrigCondition::NotPre.evaluate(0, false, true));

    let mut e2 = StepEvent::trigger(100);
    e2.active = false;
    assert_eq!(e2.effective_kind(), StepKind::Off);
    let mut e3 = StepEvent::empty();
    e3.active = true;
    e3.kind = StepKind::Off;
    assert_eq!(e3.effective_kind(), StepKind::Full);
    assert_eq!(StepEvent::trigger(100).effective_velocity(), 100);
    let mut half = StepEvent::half_trigger(100);
    assert_eq!(half.effective_velocity(), 50);
    half.velocity = 1;
    assert_eq!(half.effective_velocity(), 1);
    assert_eq!(StepEvent::param_only().effective_velocity(), 0);
    assert_eq!(StepEvent::tie().effective_velocity(), 0);
    let mut hp = StepEvent::trigger(100);
    assert!(!hp.has_condition_or_prob());
    hp.set_probability(50);
    assert!(hp.has_condition_or_prob());
    hp.set_probability(100);
    hp.set_condition(TrigCondition::Fill);
    assert!(hp.has_condition_or_prob());

    let mut pe = StepEvent::trigger(100);
    assert!(pe.set_plock(0, 0.5));
    assert!(pe.set_plock(5, -2.0));
    assert!(!pe.set_plock(6, 1.0));
    assert!(!pe.set_plock(2, f32::NAN));
    assert!(!pe.set_plock(2, f32::INFINITY));
    assert!(pe.has_plock(0));
    assert!(pe.has_plock(5));
    assert!(!pe.has_plock(2));
    assert_eq!(pe.plock_mask, 0b10_0001);
    pe.clear_plock(0);
    assert!(!pe.has_plock(0));
    pe.clear_plock(99);
    pe.plock_values[1] = f32::NAN;
    pe.plock_mask = 0xFF;
    let clean = pe.sanitized();
    assert_eq!(clean.plock_mask, 63);
    assert_eq!(clean.plock_values[1], 0.0);
    pe.clear_all_plocks();
    assert_eq!(pe.plock_mask, 0);
    assert_eq!(pe.plock_values, [0.0; 6]);

    let mut bank = StepLockBank::new();
    assert!(bank.is_empty());
    assert_eq!(bank.len(), 0);
    let lock = StepLock::new(0, LockSlot::TrackVolume, 0.5, LockChange::Hold);
    assert!(bank.insert(lock));
    assert!(!bank.is_empty());
    assert_eq!(bank.len(), 1);
    assert_eq!(bank.get(0, LockSlot::TrackVolume).unwrap().value, 0.5);
    assert!(bank.get(0, LockSlot::TrackPan).is_none());
    let lock2 = StepLock::new(0, LockSlot::TrackVolume, 0.75, LockChange::Glide);
    assert!(bank.insert(lock2));
    assert_eq!(bank.len(), 1);
    assert_eq!(bank.get(0, LockSlot::TrackVolume).unwrap().value, 0.75);
    assert_eq!(
        bank.get(0, LockSlot::TrackVolume).unwrap().change,
        LockChange::Glide
    );
    assert!(bank.remove(0, LockSlot::TrackVolume));
    assert!(!bank.remove(0, LockSlot::TrackVolume));
    assert!(bank.is_empty());
    bank.insert(StepLock::new(
        1,
        LockSlot::TrackVolume,
        0.1,
        LockChange::Revert,
    ));
    bank.insert(StepLock::new(
        1,
        LockSlot::TrackPan,
        0.2,
        LockChange::Revert,
    ));
    bank.insert(StepLock::new(
        2,
        LockSlot::TrackVolume,
        0.3,
        LockChange::Revert,
    ));
    bank.clear_step(1);
    assert_eq!(bank.len(), 1);
    assert!(bank.get(2, LockSlot::TrackVolume).is_some());
    bank.clear();
    assert!(bank.is_empty());
    assert_eq!(LockChange::from_u8(0), LockChange::Revert);
    assert_eq!(LockChange::from_u8(1), LockChange::Hold);
    assert_eq!(LockChange::from_u8(2), LockChange::Glide);
    assert_eq!(LockChange::from_u8(3), LockChange::Ring);
    assert_eq!(LockChange::from_u8(4), LockChange::Revert);
    assert_eq!(LockChange::from_u8(255), LockChange::Revert);

    let mut lrs = LockRuntimeState::new();
    assert_eq!(
        lrs.evaluate(LockSlot::TrackVolume, None, 0.0),
        sp16_seq::LockRenderValue::Base
    );
    let hl = StepLock::new(0, LockSlot::TrackVolume, 0.9, LockChange::Hold);
    assert_eq!(
        lrs.evaluate(LockSlot::TrackVolume, Some(hl), 0.0),
        sp16_seq::LockRenderValue::Value(0.9)
    );
    assert_eq!(
        lrs.evaluate(LockSlot::TrackVolume, None, 0.0),
        sp16_seq::LockRenderValue::Value(0.9)
    );
    let rl = StepLock::new(0, LockSlot::TrackVolume, 0.4, LockChange::Revert);
    assert_eq!(
        lrs.evaluate(LockSlot::TrackVolume, Some(rl), 0.0),
        sp16_seq::LockRenderValue::Value(0.4)
    );
    assert_eq!(
        lrs.evaluate(LockSlot::TrackVolume, None, 0.0),
        sp16_seq::LockRenderValue::Base
    );
    let mut lrs2 = LockRuntimeState::new();
    let hold = StepLock::new(0, LockSlot::TrackVolume, 0.2, LockChange::Hold);
    lrs2.evaluate(LockSlot::TrackVolume, Some(hold), 0.0);
    let gl = StepLock::new(0, LockSlot::TrackVolume, 0.8, LockChange::Glide);
    assert_eq!(
        lrs2.evaluate(LockSlot::TrackVolume, Some(gl), 0.0),
        sp16_seq::LockRenderValue::Glide { from: 0.2, to: 0.8 }
    );
    let mut lrs3 = LockRuntimeState::new();
    let gl2 = StepLock::new(0, LockSlot::TrackVolume, 0.8, LockChange::Glide);
    assert_eq!(
        lrs3.evaluate(LockSlot::TrackVolume, Some(gl2), 0.5),
        sp16_seq::LockRenderValue::Glide { from: 0.5, to: 0.8 }
    );
    let rl2 = StepLock::new(0, LockSlot::TrackVolume, 0.6, LockChange::Ring);
    let mut lrs4 = LockRuntimeState::new();
    assert_eq!(
        lrs4.evaluate(LockSlot::TrackVolume, Some(rl2), 0.0),
        sp16_seq::LockRenderValue::Value(0.6)
    );

    let mut pat2 = PatternData::new();
    let si0 = StepIdx::from_const(0);
    let si5 = StepIdx::from_const(5);
    let mut evc = StepEvent::trigger(77);
    evc.set_micro_offset(12);
    pat2.paste_step(si0, evc);
    pat2.set_motion(0, si0, 11);
    pat2.set_motion(3, si0, 99);
    let clip = pat2.copy_step_with_motion(si0);
    assert_eq!(clip.event.velocity, 77);
    assert_eq!(clip.motion[0], 11);
    assert_eq!(clip.motion[3], 99);
    pat2.paste_step_with_motion(si5, &clip);
    assert!(pat2.step(si5).active);
    assert_eq!(pat2.step(si5).micro_offset_ticks, 12);
    assert_eq!(pat2.motion_at(0, si5), 11);
    assert_eq!(pat2.motion_at(3, si5), 99);
    let ec = StepClipboard::empty();
    pat2.paste_step_with_motion(si5, &ec);
    assert!(!pat2.step(si5).active);
    pat2.paste_bar(99, &pat2.copy_bar(99));

    assert!(StepKind::Full.is_active());
    assert!(!StepKind::Off.is_active());
    assert!(StepKind::Full.retriggers_voice());
    assert!(!StepKind::ParamOnly.retriggers_voice());
    assert!(StepKind::Tie.is_tie());
    assert!(!StepKind::Full.is_tie());

    assert_eq!(euclidean_mask(1, 1, 0), 1);
    assert_eq!(euclidean_mask(1, 0, 0), 0);
    assert_eq!(euclidean_mask(2, 2, 0), 3);
    assert_eq!(euclidean_mask(64, 0, 5), 0);
    assert_eq!(euclidean_mask(64, 64, 0), u64::MAX);

    let mut grid = SequencerGrid::new();
    let r = RackId::from_const(0);
    let t = TrackId::from_const(0);
    assert_eq!(grid.track(r, t).pattern, PatternId::ZERO);
    assert_eq!(grid.track(r, t).pattern_index, 0);
    grid.track_mut(r, t).set_pattern(PatternId::from_const(7));
    assert_eq!(grid.track(r, t).pattern, PatternId::from_const(7));
    assert_eq!(grid.track(r, t).pattern_index, 7);

    grid.track_mut(r, t).set_length_steps(16);
    grid.track_mut(r, t).toggle_step(StepIdx::from_const(0));
    grid.set_bpm_x100(12_000);
    grid.play();
    let mut buf = [SeqTrigger::empty(); 16];
    let n = grid.advance_block(64, 44_100, &mut buf);
    assert!(n >= 1);
    assert_eq!(buf[0].tick, 0);
    assert_eq!(buf[0].step.get(), 0);
    assert_eq!(buf[0].sample_offset, 0);

    let mut st5 = TrackSeqState::new();
    st5.set_length_steps(5);
    st5.step_div_ppq = DEFAULT_STEP_DIV_PPQ;
    st5.pattern_start_ppq = 0;
    assert_eq!(st5.current_step_at(0).get(), 0);
    assert_eq!(st5.current_step_at(4 * DEFAULT_STEP_DIV_PPQ).get(), 4);
    assert_eq!(st5.current_step_at(5 * DEFAULT_STEP_DIV_PPQ).get(), 0);
    assert_eq!(st5.current_step_at(7 * DEFAULT_STEP_DIV_PPQ).get(), 2);
    let mut st16 = TrackSeqState::new();
    st16.set_length_steps(16);
    st16.step_div_ppq = DEFAULT_STEP_DIV_PPQ;
    st16.pattern_start_ppq = 0;
    assert_eq!(st16.current_step_at(5 * DEFAULT_STEP_DIV_PPQ).get(), 5);

    let mut cpat = PatternData::new();
    cpat.set_length_steps(2);
    let mut s0 = StepEvent::trigger(100);
    s0.set_condition(TrigCondition::Ratio(1, 2));
    cpat.set_step(StepIdx::from_const(0), s0);
    let mut s1 = StepEvent::half_trigger(80);
    s1.set_condition(TrigCondition::Pre);
    cpat.set_step(StepIdx::from_const(1), s1);
    let mut g2 = SequencerGrid::new();
    let r2 = RackId::from_const(0);
    let t2 = TrackId::from_const(0);
    g2.set_bpm_x100(12_000);
    g2.play();
    let mut evs = [SeqTrigger::empty(); 32];
    let rep = g2.advance_block_with_patterns(
        44_100,
        44_100,
        |r, t, _| {
            if r == r2 && t == t2 {
                Some(&cpat)
            } else {
                None
            }
        },
        &mut evs,
    );
    assert_eq!(rep.triggers_emitted, 4);
    assert_eq!(evs[0].step.get(), 0);
    assert_eq!(evs[1].step.get(), 1);
    assert_eq!(evs[1].velocity, 40);

    let mut fpat = PatternData::new();
    fpat.set_length_steps(1);
    let mut sf = StepEvent::trigger(120);
    sf.set_condition(TrigCondition::Fill);
    fpat.set_step(StepIdx::from_const(0), sf);
    let mut g3 = SequencerGrid::new();
    let r3 = RackId::from_const(0);
    let t3 = TrackId::from_const(0);
    g3.set_bpm_x100(12_000);
    g3.set_fill_active(true);
    g3.play();
    let mut fevs = [SeqTrigger::empty(); 32];
    let repf = g3.advance_block_with_patterns(
        44_100 / 2,
        44_100,
        |r, t, _| {
            if r == r3 && t == t3 {
                Some(&fpat)
            } else {
                None
            }
        },
        &mut fevs,
    );
    assert_eq!(repf.triggers_emitted, 4);
    assert!(fevs[..repf.triggers_emitted]
        .iter()
        .all(|e| e.velocity == 120));

    let mut rpat = PatternData::new();
    rpat.set_length_steps(2);
    let mut rs = StepEvent::trigger(100);
    rs.set_ratchet(4);
    rpat.set_step(StepIdx::from_const(0), rs);
    let mut rs2 = StepEvent::trigger(90);
    rs2.set_ratchet(2);
    rs2.retrigger_speed = RetriggerSpeed::Half;
    rpat.set_step(StepIdx::from_const(1), rs2);
    let mut gr = SequencerGrid::new();
    let rr = RackId::from_const(0);
    let tr = TrackId::from_const(0);
    gr.set_bpm_x100(12_000);
    gr.play();
    let mut rbuf = [SeqTrigger::empty(); 32];
    let repr = gr.advance_block_with_patterns(
        44_100,
        44_100,
        |r, t, _| {
            if r == rr && t == tr {
                Some(&rpat)
            } else {
                None
            }
        },
        &mut rbuf,
    );
    assert!(repr.triggers_emitted >= 6);
    assert_eq!(rbuf[0].tick, 0);
    assert_eq!(rbuf[1].tick, 60);
    assert_eq!(rbuf[2].tick, 120);
    assert_eq!(rbuf[3].tick, 180);
    assert_eq!(rbuf[4].tick, 240);
    assert_eq!(rbuf[5].tick, 300);
    assert_eq!(rbuf[0].ratchet_count, 4);
    assert_eq!(rbuf[4].ratchet_count, 2);

    let mut tpat = PatternData::new();
    tpat.set_length_steps(2);
    let mut ts0 = StepEvent::trigger(100);
    ts0.set_micro_offset(119);
    tpat.set_step(StepIdx::from_const(0), ts0);
    let mut ts1 = StepEvent::tie();
    ts1.set_micro_offset(-20);
    tpat.set_step(StepIdx::from_const(1), ts1);
    let mut gt = SequencerGrid::new();
    let rt = RackId::from_const(0);
    let tt = TrackId::from_const(0);
    gt.set_bpm_x100(12_000);
    gt.play();
    let mut tbuf = [SeqTrigger::empty(); 16];
    let rept = gt.advance_block_with_patterns(
        44_100 / 2,
        44_100,
        |r, t, _| {
            if r == rt && t == tt {
                Some(&tpat)
            } else {
                None
            }
        },
        &mut tbuf,
    );
    assert!(rept.triggers_emitted >= 2);
    assert_eq!(tbuf[0].tick, 119);
    assert_eq!(tbuf[1].tick, 220);
    assert!(tbuf[1].is_tie());
    assert_eq!(tbuf[1].velocity, 0);
    assert_eq!(tbuf[1].gate_ticks, DEFAULT_STEP_DIV_PPQ as u16);
}

#[test]
fn ola_f_seq_grid_and_arranger_deep_mutant_killers() {
    use sp16_core::{RackId, StepIdx, TrackId, RACK_COUNT, TRACK_COUNT};
    use sp16_seq::{
        ArrangerAdvanceEvent, ArrangerRtSection, ArrangerRtState, PatternData, RecPhase,
        RecordHitInput, RecordQuantize, SeqTrigger, SequencerGrid, StepEvent, StepKind,
        TrackSeqState, DEFAULT_BAR_LENGTH_TICKS, DEFAULT_STEP_DIV_PPQ,
    };

    // --- ArrangerRtState: replace_sections (multiple) ---
    let mut arr = ArrangerRtState::new();
    let mut a = ArrangerRtSection::new();
    a.bars = 2;
    a.repeat_count = 2;
    a.bpm_override = Some(13_000);
    let mut b = ArrangerRtSection::new();
    b.bars = 3;
    b.repeat_count = 3;
    b.active_racks_mask = 0x00F0;
    assert_eq!(arr.push_section(a), Some(0));
    assert_eq!(arr.push_section(b), Some(1));
    assert!(arr.start_from_section(1, 0xAAAA, 12_500).is_some());
    let _ = arr.advance_bar();
    let _ = arr.advance_bar();
    let _ = arr.advance_bar();
    let mut c = ArrangerRtSection::new();
    c.bars = 4;
    let mut d = ArrangerRtSection::new();
    d.bars = 5;
    d.bpm_override = Some(14_000);
    assert!(arr.replace_sections(&[c, d]));
    assert!(arr.playing);
    assert_eq!(arr.section_count, 2);
    assert_eq!(arr.current_section, 1);
    assert_eq!(arr.current_bar, 0);
    assert_eq!(arr.current_repeat, 0);

    // --- remove_section: before / at / after cursor ---
    let mut arr = ArrangerRtState::new();
    for &bars in &[10u8, 20, 30] {
        let mut s = ArrangerRtSection::new();
        s.bars = bars;
        assert!(arr.push_section(s).is_some());
    }
    assert!(arr.start_from_section(2, 0xFFFF, 12_000).is_some());
    assert!(arr.remove_section(0));
    assert_eq!(arr.current_section, 1);
    assert_eq!(arr.section(0).unwrap().bars, 20);
    assert_eq!(arr.section(1).unwrap().bars, 30);

    let mut arr = ArrangerRtState::new();
    for &bars in &[10u8, 20, 30] {
        let mut s = ArrangerRtSection::new();
        s.bars = bars;
        assert!(arr.push_section(s).is_some());
    }
    assert!(arr.start_from_section(1, 0xFFFF, 12_000).is_some());
    let _ = arr.advance_bar();
    assert!(arr.remove_section(1));
    assert_eq!(arr.current_section, 1);
    assert_eq!(arr.current_bar, 0);
    assert_eq!(arr.current_repeat, 0);
    assert_eq!(arr.section(0).unwrap().bars, 10);
    assert_eq!(arr.section(1).unwrap().bars, 30);

    let mut arr = ArrangerRtState::new();
    for &bars in &[10u8, 20, 30] {
        let mut s = ArrangerRtSection::new();
        s.bars = bars;
        assert!(arr.push_section(s).is_some());
    }
    assert!(arr.start_from_section(0, 0xFFFF, 12_000).is_some());
    assert!(arr.remove_section(2));
    assert_eq!(arr.current_section, 0);
    assert_eq!(arr.section(0).unwrap().bars, 10);
    assert_eq!(arr.section(1).unwrap().bars, 20);
    assert!(arr.section(2).is_none());

    // remove at last section clamps cursor down
    let mut arr = ArrangerRtState::new();
    for &bars in &[10u8, 20, 30] {
        let mut s = ArrangerRtSection::new();
        s.bars = bars;
        assert!(arr.push_section(s).is_some());
    }
    assert!(arr.start_from_section(2, 0xFFFF, 12_000).is_some());
    assert!(arr.remove_section(2));
    assert_eq!(arr.current_section, 1);
    assert_eq!(arr.current_bar, 0);
    assert_eq!(arr.current_repeat, 0);

    // --- active_section Some vs None ---
    let mut arr = ArrangerRtState::new();
    assert!(arr.active_section().is_none());
    let s = ArrangerRtSection::new();
    assert!(arr.push_section(s).is_some());
    assert!(arr.active_section().is_none());
    assert!(arr.start_from_section(0, 0xFFFF, 12_000).is_some());
    assert!(arr.active_section().is_some());
    assert_eq!(arr.active_section().unwrap().bars, 4);
    arr.stop();
    assert!(arr.active_section().is_none());

    // --- start_from_section valid vs out-of-range ---
    let mut arr = ArrangerRtState::new();
    let s = ArrangerRtSection::new();
    assert!(arr.push_section(s).is_some());
    assert!(arr.start_from_section(0, 0x1234, 12_345).is_some());
    assert!(arr.playing);
    assert_eq!(arr.current_section, 0);
    assert_eq!(arr.pre_song_racks_mask, 0x1234);
    assert_eq!(arr.pre_song_bpm_x100, 12_345);
    let mut empty = ArrangerRtState::new();
    assert!(empty.start_from_section(0, 0, 12_000).is_none());
    let mut arr2 = ArrangerRtState::new();
    let s2 = ArrangerRtSection::new();
    assert!(arr2.push_section(s2).is_some());
    assert!(arr2.start_from_section(5, 0, 12_000).is_none());
    assert!(!arr2.playing);

    // --- advance_bar transitions + loop wrap ---
    let mut arr = ArrangerRtState::new();
    let mut s0 = ArrangerRtSection::new();
    s0.bars = 2;
    s0.repeat_count = 2;
    let mut s1 = ArrangerRtSection::new();
    s1.bars = 1;
    s1.repeat_count = 1;
    assert!(arr.push_section(s0).is_some());
    assert!(arr.push_section(s1).is_some());
    assert!(arr.start_from_section(0, 0xFFFF, 12_000).is_some());
    let ev = arr.advance_bar();
    assert!(matches!(
        ev,
        ArrangerAdvanceEvent::BarAdvanced {
            section_index: 0,
            repeat_index: 0,
            bar_in_section: 1
        }
    ));
    let ev = arr.advance_bar();
    assert!(matches!(
        ev,
        ArrangerAdvanceEvent::RepeatAdvanced {
            section_index: 0,
            repeat_index: 1
        }
    ));
    let ev = arr.advance_bar();
    assert!(matches!(
        ev,
        ArrangerAdvanceEvent::BarAdvanced {
            section_index: 0,
            repeat_index: 1,
            bar_in_section: 1
        }
    ));
    let ev = arr.advance_bar();
    assert!(matches!(
        ev,
        ArrangerAdvanceEvent::SectionChanged {
            section_index: 1,
            ..
        }
    ));
    assert_eq!(arr.current_section, 1);
    let ev = arr.advance_bar();
    assert!(matches!(ev, ArrangerAdvanceEvent::SongEnded { .. }));
    assert!(!arr.playing);

    let mut arr = ArrangerRtState::new();
    let mut s0 = ArrangerRtSection::new();
    s0.bars = 1;
    s0.repeat_count = 1;
    let mut s1 = ArrangerRtSection::new();
    s1.bars = 1;
    s1.repeat_count = 1;
    assert!(arr.push_section(s0).is_some());
    assert!(arr.push_section(s1).is_some());
    arr.set_loop_song(true);
    assert!(arr.start_from_section(0, 0xFFFF, 12_000).is_some());
    let ev = arr.advance_bar();
    assert!(matches!(
        ev,
        ArrangerAdvanceEvent::SectionChanged {
            section_index: 1,
            ..
        }
    ));
    let ev = arr.advance_bar();
    assert!(matches!(
        ev,
        ArrangerAdvanceEvent::SectionChanged {
            section_index: 0,
            ..
        }
    ));
    assert_eq!(arr.current_section, 0);

    // --- effective_bpm_x100 override vs fallback ---
    let mut arr = ArrangerRtState::new();
    let mut s = ArrangerRtSection::new();
    s.bpm_override = Some(13_200);
    assert!(arr.push_section(s).is_some());
    assert!(arr.start_from_section(0, 0xFFFF, 12_500).is_some());
    assert_eq!(arr.effective_bpm_x100(), 13_200);
    arr.stop();
    assert_eq!(arr.effective_bpm_x100(), 12_500);
    let mut arr = ArrangerRtState::new();
    let s = ArrangerRtSection::new();
    assert!(arr.push_section(s).is_some());
    assert!(arr.start_from_section(0, 0xFFFF, 14_000).is_some());
    assert_eq!(arr.effective_bpm_x100(), 14_000);
    arr.stop();
    assert_eq!(arr.effective_bpm_x100(), 14_000);

    // --- SequencerGrid: reset_transport ---
    let mut grid = SequencerGrid::new();
    grid.play();
    grid.global_tick = 999;
    let r5 = RackId::from_const(5);
    let t7 = TrackId::from_const(7);
    grid.track_mut(r5, t7).pattern_start_ppq = 50;
    grid.track_mut(r5, t7).step_cursor = 3;
    grid.track_mut(r5, t7).tick_in_step = 9;
    grid.track_mut(r5, t7).total_ticks = 42;
    grid.track_mut(r5, t7).queued_pattern = Some(2);
    grid.arm_mute.arm();
    grid.arm_mute.stage_rack_toggle(RackId::from_const(0));
    assert!(grid.commit_arm_mute_now().is_some());
    assert!(grid.last_commit_report().is_some());
    grid.reset_transport();
    assert_eq!(grid.global_tick, 0);
    assert!(grid.last_commit_report().is_none());
    for rr in 0..RACK_COUNT {
        for tt in 0..TRACK_COUNT {
            let st = grid.track(RackId::from_const(rr as u8), TrackId::from_const(tt as u8));
            assert_eq!(st.pattern_start_ppq, 0);
            assert_eq!(st.step_cursor, 0);
            assert_eq!(st.tick_in_step, 0);
            assert_eq!(st.total_ticks, 0);
            assert!(st.queued_pattern.is_none());
        }
    }

    // --- set_bar_length_ticks & effective ---
    let mut grid = SequencerGrid::new();
    grid.set_bar_length_ticks(0);
    assert_eq!(grid.bar_length_ticks, DEFAULT_BAR_LENGTH_TICKS);
    assert_eq!(
        grid.effective_bar_length_ticks(),
        DEFAULT_BAR_LENGTH_TICKS as u64
    );
    grid.set_bar_length_ticks(1234);
    assert_eq!(grid.bar_length_ticks, 1234);
    assert_eq!(grid.effective_bar_length_ticks(), 1234);
    grid.bar_length_ticks = 0;
    assert_eq!(
        grid.effective_bar_length_ticks(),
        DEFAULT_BAR_LENGTH_TICKS as u64
    );

    // --- last_commit_report Some after commit ---
    let mut grid = SequencerGrid::new();
    assert!(grid.last_commit_report().is_none());
    grid.arm_mute.arm();
    grid.arm_mute.stage_rack_toggle(RackId::from_const(5));
    let rep = grid.commit_arm_mute_now();
    assert!(rep.is_some());
    assert!(grid.last_commit_report().is_some());
    assert_eq!(grid.last_commit_report().unwrap().racks_toggled, 1 << 5);

    // --- toggle_rack_mute on/off (rack 5) ---
    let mut grid = SequencerGrid::new();
    let r5 = RackId::from_const(5);
    assert!(!grid.is_rack_muted(r5));
    grid.toggle_rack_mute(r5);
    assert!(grid.is_rack_muted(r5));
    grid.toggle_rack_mute(r5);
    assert!(!grid.is_rack_muted(r5));

    // --- toggle_rack_solo & is_rack_solo (rack 5), others unaffected ---
    let mut grid = SequencerGrid::new();
    let r5 = RackId::from_const(5);
    let r0 = RackId::from_const(0);
    assert!(!grid.is_rack_solo(r5));
    grid.toggle_rack_solo(r5);
    assert!(grid.is_rack_solo(r5));
    assert!(!grid.is_rack_solo(r0));
    grid.toggle_rack_solo(r5);
    assert!(!grid.is_rack_solo(r5));

    // --- rack_has_track_solo true/false (non-zero track) ---
    let mut grid = SequencerGrid::new();
    let r = RackId::from_const(3);
    let t5 = TrackId::from_const(5);
    assert!(!grid.rack_has_track_solo(r));
    grid.set_track_solo(r, t5, true);
    assert!(grid.rack_has_track_solo(r));
    grid.set_track_solo(r, t5, false);
    assert!(!grid.rack_has_track_solo(r));

    // --- is_fill_active ---
    let mut grid = SequencerGrid::new();
    assert!(!grid.is_fill_active());
    grid.set_fill_active(true);
    assert!(grid.is_fill_active());
    grid.set_fill_active(false);
    assert!(!grid.is_fill_active());

    // --- record_pad_hit: transport-stopped vs running ---
    let mut grid = SequencerGrid::new();
    let r = RackId::from_const(0);
    let t = TrackId::from_const(0);
    grid.live_rec.set_pad_starts_seq(true);
    grid.live_rec.set_quantize(RecordQuantize::Sixteenth);
    assert!(!grid.playing);
    let hit = RecordHitInput::with_pitch_and_gate(100, 0, 240);
    let out = grid.record_pad_hit(r, t, hit, None);
    assert!(out.started_sequencer);
    assert!(grid.playing);
    assert!(out.wrote_step.is_none());

    let mut grid = SequencerGrid::new();
    let r = RackId::from_const(0);
    let t = TrackId::from_const(0);
    grid.global_tick = 255;
    grid.play();
    grid.live_rec.arm();
    grid.live_rec.phase = RecPhase::Recording;
    grid.live_rec.set_quantize(RecordQuantize::Off);
    let hit = RecordHitInput::with_pitch_and_gate(100, 0, 240);
    let out = grid.record_pad_hit(r, t, hit, None);
    assert!(!out.started_sequencer);
    assert_eq!(out.wrote_step, Some(StepIdx::from_const(1)));
    assert_eq!(out.micro_offset_ticks, 15);

    // --- TrackSeqState::clear_steps & sync_cursor_to_tick ---
    let mut st = TrackSeqState::new();
    st.set_length_steps(8);
    st.toggle_step(StepIdx::from_const(2));
    st.toggle_step(StepIdx::from_const(5));
    assert!(st.is_step_active(StepIdx::from_const(2)));
    st.clear_steps();
    assert!(!st.is_step_active(StepIdx::from_const(2)));
    assert!(!st.is_step_active(StepIdx::from_const(5)));
    assert_eq!(st.steps_mask, 0);

    let mut st = TrackSeqState::new();
    st.set_length_steps(4);
    st.step_div_ppq = DEFAULT_STEP_DIV_PPQ;
    st.pattern_start_ppq = 0;
    assert_eq!(st.step_cursor, 0);
    assert_eq!(st.tick_in_step, 0);

    // --- SeqTrigger::is_param_only / is_tie ---
    let mut trig = SeqTrigger::empty();
    assert!(!trig.is_param_only());
    assert!(!trig.is_tie());
    trig.step_kind = StepKind::ParamOnly;
    assert!(trig.is_param_only());
    let mut trig = SeqTrigger::empty();
    trig.step_kind = StepKind::Tie;
    assert!(trig.is_tie());

    // --- advance_block_with_patterns exact tick/step/swing timing ---
    let mut sp = PatternData::new();
    sp.set_length_steps(2);
    sp.set_step(StepIdx::from_const(0), StepEvent::trigger(100));
    sp.set_step(StepIdx::from_const(1), StepEvent::trigger(90));
    sp.set_swing_pct(75);
    let mut g = SequencerGrid::new();
    let rr = RackId::from_const(0);
    let tt = TrackId::from_const(0);
    g.set_bpm_x100(12_000);
    g.play();
    let mut buf = [SeqTrigger::empty(); 16];
    let rep = g.advance_block_with_patterns(
        44_100 / 2,
        44_100,
        |r, t, _| {
            if r == rr && t == tt {
                Some(&sp)
            } else {
                None
            }
        },
        &mut buf,
    );
    assert!(rep.triggers_emitted >= 2);
    assert_eq!(buf[0].tick, 0);
    assert_eq!(buf[0].step.get(), 0);
    assert_eq!(buf[1].tick, 360);
    assert_eq!(buf[1].step.get(), 1);
    assert_eq!(g.track(rr, tt).step_cursor, 0);
    assert_eq!(g.track(rr, tt).tick_in_step, 0);
}
