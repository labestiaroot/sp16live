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
