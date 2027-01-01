use sp16_core::{PatternId, RackId, StepIdx, TrackId};
use sp16_seq::{
    clamp_octave_shift, clamp_pre_count_bars, normalize_root, note_name, quantize_tick_to_step,
    ChordType, LiveRecState, PatternData, PreCountTickResult, RecPhase, RecordHitInput,
    RecordQuantize, ScaleEngine, ScaleKind, ScaleType, SequencerGrid, StepEvent, TrackSeqState,
    TrigCondition, ALL_SCALES, DEFAULT_BAR_LENGTH_TICKS, DEFAULT_BASE_MIDI_NOTE,
    MAX_CHORD_INVERSION, MAX_CHORD_VOICES, MAX_MIDI_NOTE, MAX_OCTAVE_SHIFT, MAX_PRE_COUNT_BARS,
    MAX_PROBABILITY, MIN_MICRO_OFFSET_TICKS, MIN_OCTAVE_SHIFT, MIN_RATCHET, PPQ, SCALE_COUNT,
    STEP_TICKS,
};

const CHORD_TYPES: [ChordType; 8] = [
    ChordType::Off,
    ChordType::Triad,
    ChordType::Seventh,
    ChordType::Ninth,
    ChordType::Sus2,
    ChordType::Sus4,
    ChordType::Power,
    ChordType::Octave,
];

#[test]
fn all_sixteen_scales_scale_types_roots_and_note_mapping() -> Result<(), String> {
    assert_eq!(SCALE_COUNT, 16);
    assert_eq!(ALL_SCALES.len(), SCALE_COUNT);
    assert_eq!(ScaleType::ALL.len(), 16);

    // ScaleKind exhaustive invariants and u8 round-trip wrap.
    let mut names = Vec::new();
    for (i, &scale) in ALL_SCALES.iter().enumerate() {
        assert_eq!(ScaleKind::from_u8(i as u8), scale);
        assert_eq!(ScaleKind::from_u8((i + 16) as u8), scale);
        assert_eq!(ScaleKind::from_u8((i + 32) as u8), scale);
        let name = scale.name();
        assert!(!name.is_empty());
        assert!(!names.contains(&name));
        names.push(name);
        let iv = scale.intervals();
        assert!(!iv.is_empty());
        assert_eq!(iv[0], 0);
        assert_eq!(scale.degree_count(), iv.len());
        assert!(iv.windows(2).all(|w| w[0] < w[1]));
        assert!(iv.iter().all(|&v| v < 12));

        // Semitone degrees wrap across octaves monotonically.
        for deg in 0..24usize {
            let semi = scale.degree_semitones(deg);
            let oct = (deg / iv.len()) as i16;
            assert_eq!(semi, oct * 12 + i16::from(iv[deg % iv.len()]));
        }

        // Every root 0..11 and midi note 0..=127 membership consistency.
        for root in 0..12u8 {
            for note in 0..=MAX_MIDI_NOTE {
                let pc = ((note % 12) + 12 - root) % 12;
                let expected = iv.contains(&pc);
                assert_eq!(scale.contains_midi_note(root, note), expected);
            }
        }
    }

    // ScaleType::ALL mirrors 16 intervals; Diminished exact.
    for (i, &st) in ScaleType::ALL.iter().enumerate() {
        assert_eq!(st as u8 as usize, i);
        let iv = st.intervals();
        assert_eq!(iv[0], 0);
        assert!(iv.windows(2).all(|w| w[0] < w[1]));
        assert!(iv.iter().all(|&v| v < 12));
    }
    assert_eq!(
        ScaleType::Diminished.intervals(),
        &[0, 2, 3, 5, 6, 8, 9, 11]
    );

    // Root normalization & note names 0..=255.
    let expected_names = [
        "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
    ];
    for r in 0..=255u8 {
        assert_eq!(normalize_root(r), r % 12);
        assert_eq!(note_name(r), expected_names[(r % 12) as usize]);
    }

    // Octave shift clamping including out-of-range.
    assert_eq!(clamp_octave_shift(MIN_OCTAVE_SHIFT), -4);
    assert_eq!(clamp_octave_shift(MAX_OCTAVE_SHIFT), 4);
    assert_eq!(clamp_octave_shift(-100), -4);
    assert_eq!(clamp_octave_shift(100), 4);
    for oct in MIN_OCTAVE_SHIFT..=MAX_OCTAVE_SHIFT {
        assert_eq!(clamp_octave_shift(oct), oct);
    }

    // ScaleEngine defaults, setters, and clamping.
    let mut eng = ScaleEngine::new();
    assert_eq!(eng, ScaleEngine::default());
    assert_eq!(eng.scale, ScaleKind::Chromatic);
    assert_eq!(eng.root, 0);
    assert_eq!(eng.base_midi_note, DEFAULT_BASE_MIDI_NOTE);
    eng.set_root(255);
    assert_eq!(eng.root, 3);
    eng.set_root(13);
    assert_eq!(eng.root, 1);
    eng.set_octave_shift(-99);
    assert_eq!(eng.octave_shift, MIN_OCTAVE_SHIFT);
    eng.set_octave_shift(99);
    assert_eq!(eng.octave_shift, MAX_OCTAVE_SHIFT);
    eng.set_inversion(255);
    assert_eq!(eng.inversion, MAX_CHORD_INVERSION);
    eng.set_base_midi_note(250);
    assert_eq!(eng.base_midi_note, MAX_MIDI_NOTE);

    // Pad-to-MIDI mapping across all scales, roots, octaves, base notes.
    for &scale in &ALL_SCALES {
        for root in 0..12u8 {
            for oct in [MIN_OCTAVE_SHIFT, -1, 0, 1, MAX_OCTAVE_SHIFT] {
                let mut e = ScaleEngine::with_scale(scale, root, oct);
                assert_eq!(e.root, root);
                e.set_base_midi_note(DEFAULT_BASE_MIDI_NOTE);
                for pad in 0..16u8 {
                    let semi_off = e.pad_semitone_offset(pad);
                    assert_eq!(
                        semi_off,
                        i16::from(oct) * 12 + scale.degree_semitones(pad as usize)
                    );
                    let from_c = e.pad_semitone_from_c(pad);
                    assert_eq!(from_c, i16::from(root) + semi_off);
                    let pitch = e.pad_pitch_semitones(pad);
                    assert!((-24..=24).contains(&i16::from(pitch)));
                    let midi = e.pad_midi_note(pad);
                    assert!(midi <= MAX_MIDI_NOTE);
                    // Quantizing any MIDI note always lands inside the active scale.
                    let q = e.quantize_midi_note(midi);
                    assert!(scale.contains_midi_note(root, q));
                    assert!(q <= MAX_MIDI_NOTE);
                }
            }
        }
    }

    // Extreme base note clamps pads to 127 without overflow.
    let mut low = ScaleEngine::with_scale(ScaleKind::Chromatic, 0, 0);
    low.set_base_midi_note(0);
    let mut high = ScaleEngine::with_scale(ScaleKind::Major, 0, 4);
    high.set_base_midi_note(127);
    for pad in 0..24u8 {
        assert!(low.pad_midi_note(pad) <= MAX_MIDI_NOTE);
        assert_eq!(high.pad_midi_note(pad), MAX_MIDI_NOTE);
    }

    // Quantize every note 0..=127 in every scale/root stays in-key and non-wrapping.
    for &scale in &ALL_SCALES {
        for root in 0..12u8 {
            let e = ScaleEngine::with_scale(scale, root, 0);
            for note in 0..=MAX_MIDI_NOTE {
                let q = e.quantize_midi_note(note);
                assert!(scale.contains_midi_note(root, q));
                assert!(q <= MAX_MIDI_NOTE);
                let diff = q.abs_diff(note);
                assert!(diff <= 6);
            }
        }
    }
    Ok(())
}

#[test]
fn all_chord_modes_voicings_and_inversions() -> Result<(), String> {
    assert_eq!(MAX_CHORD_VOICES, 4);
    assert_eq!(MAX_CHORD_INVERSION, 3);
    for chord in CHORD_TYPES {
        assert!(!chord.name().is_empty());
        let expected_len = match chord {
            ChordType::Off => 1,
            ChordType::Octave => 2,
            ChordType::Triad | ChordType::Sus2 | ChordType::Sus4 | ChordType::Power => 3,
            ChordType::Seventh | ChordType::Ninth => 4,
        };
        assert_eq!(chord.voice_count(), expected_len);
    }

    // Fixed-interval chords emit exact offsets regardless of scale/root.
    let mut eng = ScaleEngine::new();
    eng.set_root(5);
    eng.set_chord(ChordType::Off);
    assert_eq!(eng.pad_chord_voicing(0).offsets_slice(), &[0]);
    eng.set_chord(ChordType::Octave);
    assert_eq!(eng.pad_chord_voicing(0).offsets_slice(), &[0, 12]);
    eng.set_chord(ChordType::Sus2);
    assert_eq!(eng.pad_chord_voicing(0).offsets_slice(), &[0, 2, 7]);
    eng.set_chord(ChordType::Sus4);
    assert_eq!(eng.pad_chord_voicing(0).offsets_slice(), &[0, 5, 7]);
    eng.set_chord(ChordType::Power);
    assert_eq!(eng.pad_chord_voicing(0).offsets_slice(), &[0, 7, 12]);

    // Exhaustive all scales x chords x inversions x pads.
    for &scale in &ALL_SCALES {
        for root in 0..12u8 {
            let mut e = ScaleEngine::with_scale(scale, root, 0);
            for chord in CHORD_TYPES {
                e.set_chord(chord);
                for inv in 0..=MAX_CHORD_INVERSION + 2 {
                    e.set_inversion(inv);
                    assert_eq!(e.inversion, inv.min(MAX_CHORD_INVERSION));
                    for pad in 0..16u8 {
                        let v = e.pad_chord_voicing(pad);
                        let len = v.len as usize;
                        assert_eq!(len, chord.voice_count() as usize);
                        assert_eq!(v.offsets_slice().len(), len);
                        assert_eq!(v.midi_notes_slice().len(), len);
                        // Voices must be strictly ascending and distinct (never unison/duplicate).
                        let offs = v.offsets_slice();
                        assert!(offs.windows(2).all(|w| w[0] < w[1]));
                        for &n in v.midi_notes_slice() {
                            assert!(n <= MAX_MIDI_NOTE);
                        }
                        for &o in offs {
                            assert!((-128..=127).contains(&i16::from(o)));
                        }
                    }
                }
            }
        }
    }

    // Chromatic Triad/Seventh/Ninth exact C major voicings and inversions.
    let mut chrom = ScaleEngine::with_scale(ScaleKind::Chromatic, 0, 0);
    chrom.set_chord(ChordType::Triad);
    assert_eq!(chrom.pad_chord_voicing(0).midi_notes_slice(), &[60, 64, 67]);
    chrom.set_inversion(1);
    assert_eq!(chrom.pad_chord_voicing(0).offsets_slice(), &[4, 7, 12]);
    chrom.set_inversion(2);
    assert_eq!(chrom.pad_chord_voicing(0).offsets_slice(), &[7, 12, 16]);
    chrom.set_inversion(3);
    assert_eq!(chrom.pad_chord_voicing(0).offsets_slice(), &[0, 4, 7]);

    chrom.set_inversion(0);
    chrom.set_chord(ChordType::Seventh);
    assert_eq!(chrom.pad_chord_voicing(0).offsets_slice(), &[0, 4, 7, 11]);
    chrom.set_chord(ChordType::Ninth);
    assert_eq!(chrom.pad_chord_voicing(0).offsets_slice(), &[0, 4, 7, 14]);

    // Diatonic triads on D Dorian (pad 1 = D) are D-F-A.
    let mut dorian = ScaleEngine::with_scale(ScaleKind::Dorian, 0, 0);
    dorian.set_chord(ChordType::Triad);
    assert_eq!(dorian.pad_chord_voicing(1).offsets_slice(), &[0, 3, 7]);
    // Diatonic 7th in C major on D (pad 1) = D-F-A-C.
    let mut major = ScaleEngine::with_scale(ScaleKind::Major, 0, 0);
    major.set_chord(ChordType::Seventh);
    assert_eq!(major.pad_chord_voicing(1).offsets_slice(), &[0, 3, 7, 10]);

    // Chord Voicing slice accessors clamp invalid len safely.
    let mut v = major.pad_chord_voicing(0);
    v.len = 255;
    assert_eq!(v.offsets_slice().len(), MAX_CHORD_VOICES);
    assert_eq!(v.midi_notes_slice().len(), MAX_CHORD_VOICES);
    v.len = 0;
    assert!(v.offsets_slice().is_empty());
    Ok(())
}

#[test]
fn live_rec_quantize_erase_precount_and_overdub_edge_cases() -> Result<(), String> {
    // Quantization grid ticks and names for every mode.
    for (mode, expected_grid, expected_name) in [
        (RecordQuantize::Off, None, "OFF"),
        (RecordQuantize::Quarter, Some(960), "1/4"),
        (RecordQuantize::Eighth, Some(480), "1/8"),
        (RecordQuantize::Sixteenth, Some(240), "1/16"),
        (RecordQuantize::ThirtySecond, Some(120), "1/32"),
    ] {
        assert_eq!(mode.grid_ticks(), expected_grid);
        assert_eq!(mode.name(), expected_name);
    }

    // Quantize behavior across all modes, negative ticks, zero/negative step div, wraps.
    for mode in [
        RecordQuantize::Off,
        RecordQuantize::Quarter,
        RecordQuantize::Eighth,
        RecordQuantize::Sixteenth,
        RecordQuantize::ThirtySecond,
    ] {
        for ticks in [
            -4000i64, -240, -1, 0, 1, 119, 120, 239, 240, 959, 960, 3839, 3840, 9999,
        ] {
            let q = quantize_tick_to_step(ticks, 16, 240, mode);
            assert!(q.step.get() < 16);
            assert!(
                (sp16_seq::MIN_MICRO_OFFSET_TICKS..=sp16_seq::MAX_MICRO_OFFSET_TICKS)
                    .contains(&q.micro_offset_ticks)
            );
        }
        // Invalid length/step division fall back safely.
        let q = quantize_tick_to_step(10, 0, 0, mode);
        assert!(q.step.get() < 64);
        let q2 = quantize_tick_to_step(10, 200, -5, mode);
        assert!(q2.step.get() < 64);
    }
    let q_off = quantize_tick_to_step(255, 16, 240, RecordQuantize::Off);
    assert_eq!((q_off.step.get(), q_off.micro_offset_ticks), (1, 15));
    let q_wrap = quantize_tick_to_step(3820, 16, 240, RecordQuantize::Off);
    assert_eq!((q_wrap.step.get(), q_wrap.micro_offset_ticks), (0, -20));
    let q_16 = quantize_tick_to_step(255, 16, 240, RecordQuantize::Sixteenth);
    assert_eq!((q_16.step.get(), q_16.micro_offset_ticks), (1, 0));
    let q_8 = quantize_tick_to_step(350, 16, 240, RecordQuantize::Eighth);
    assert_eq!((q_8.step.get(), q_8.micro_offset_ticks), (2, 0));
    let q_4 = quantize_tick_to_step(700, 16, 240, RecordQuantize::Quarter);
    assert_eq!((q_4.step.get(), q_4.micro_offset_ticks), (4, 0));
    let q_32 = quantize_tick_to_step(118, 16, 240, RecordQuantize::ThirtySecond);
    assert_eq!(
        (q_32.step.get(), q_32.micro_offset_ticks),
        (1, MIN_MICRO_OFFSET_TICKS)
    );

    // RecordHitInput clamping and defaults.
    assert_eq!(clamp_pre_count_bars(0), 0);
    assert_eq!(clamp_pre_count_bars(MAX_PRE_COUNT_BARS), 2);
    assert_eq!(clamp_pre_count_bars(255), 2);
    let h0 = RecordHitInput::new(0);
    assert_eq!(h0.velocity, 1);
    assert_eq!(h0.gate_ticks, STEP_TICKS as u16);
    let h1 = RecordHitInput::with_pitch_and_gate(255, 99, 0);
    assert_eq!(h1.velocity, 127);
    assert_eq!(h1.pitch_semitones, 24);
    assert_eq!(h1.gate_ticks, STEP_TICKS as u16);
    let h2 = RecordHitInput::with_pitch_and_gate(100, -99, 500);
    assert_eq!(h2.pitch_semitones, -24);
    assert_eq!(h2.gate_ticks, 500);
    assert_eq!(RecordHitInput::default(), RecordHitInput::new(100));

    // LiveRecState default/setters/phase transitions.
    let mut rec = LiveRecState::new();
    assert_eq!(rec, LiveRecState::default());
    assert_eq!(rec.phase, RecPhase::Idle);
    assert!(!rec.is_recording_now());
    assert!(!rec.is_pre_counting());
    assert_eq!(rec.pre_count_remaining_ticks(), 0);
    assert_eq!(
        rec.advance_precount(100, 3840, 960),
        PreCountTickResult::idle()
    );
    assert_eq!(
        rec.advance_precount_frames(64, 0, 12000, 3840),
        PreCountTickResult::idle()
    );
    assert_eq!(
        rec.advance_precount_frames(0, 44100, 12000, 3840),
        PreCountTickResult::idle()
    );
    rec.set_quantize(RecordQuantize::Off);
    assert_eq!(rec.quantize, RecordQuantize::Off);
    rec.set_overdub(false);
    assert!(!rec.overdub);
    rec.set_erase_held(true);
    rec.set_erase_held(false);
    assert_eq!(rec.last_erased_step, None);
    rec.set_pad_starts_seq(true);
    assert!(rec.pad_starts_seq);
    rec.set_pre_count_bars(99);
    assert_eq!(rec.pre_count_bars, MAX_PRE_COUNT_BARS);

    // Zero pre-count bars enters Recording immediately; zero bar length falls back.
    rec.set_pre_count_bars(0);
    rec.begin_session(0);
    assert_eq!(rec.phase, RecPhase::Recording);
    assert!(rec.is_recording_now());
    assert!(!rec.is_pre_counting());
    rec.disarm();
    assert!(!rec.armed);
    assert_eq!(rec.phase, RecPhase::Idle);
    rec.stop_session();
    assert_eq!(rec.phase, RecPhase::Idle);

    // 2-bar pre-count: beat ticks, downbeats, transition, remaining countdown.
    rec.set_pre_count_bars(2);
    rec.begin_session(u64::from(DEFAULT_BAR_LENGTH_TICKS));
    assert!(rec.is_pre_counting());
    assert_eq!(rec.pre_count_remaining_ticks(), 7680);
    let mut beats = 0u32;
    let mut downbeats = 0u32;
    let mut started_at = None;
    for i in 0..8u32 {
        let r = rec.advance_precount(
            u64::from(PPQ),
            u64::from(DEFAULT_BAR_LENGTH_TICKS),
            u64::from(PPQ),
        );
        if r.beat_fired {
            beats += 1;
        }
        if r.is_downbeat {
            downbeats += 1;
        }
        if r.recording_started {
            started_at = Some(i);
        }
    }
    assert_eq!(beats, 8);
    assert!(downbeats >= 2);
    assert_eq!(started_at, Some(7));
    assert!(!rec.is_pre_counting());
    assert!(rec.is_recording_now());
    let after = rec.advance_precount(100, 3840, 960);
    assert!(!after.pre_count_active && !after.beat_fired && !after.recording_started);

    // Overshoot delta transitions cleanly; zero beat_ticks falls back to PPQ.
    rec.set_pre_count_bars(1);
    rec.begin_session(3840);
    let r = rec.advance_precount(5000, 0, 0);
    assert!(r.recording_started && !r.pre_count_active);
    assert!(rec.is_recording_now());

    // Frame-based pre-count countdown with sane sample rate / bpm.
    rec.set_pre_count_bars(1);
    rec.begin_session(3840);
    let mut frames = 0u32;
    let mut started = false;
    while frames < 10_000 {
        let r = rec.advance_precount_frames(512, 44_100, 12_000, 3840);
        frames += 1;
        if r.recording_started {
            started = true;
            break;
        }
    }
    assert!(started, "pre-count over frames must finish");
    assert!(rec.is_recording_now());

    // write_step overwrite vs overdub preserves P-locks, and erase_step clears both.
    let mut pat = PatternData::new();
    let step0 = StepIdx::from_const(0);
    pat.step_mut(step0).set_plock(0, 0.42);
    pat.step_mut(step0).set_plock(2, 0.75);
    pat.step_mut(step0).set_ratchet(6);
    pat.step_mut(step0)
        .set_condition(TrigCondition::Ratio(1, 3));
    pat.step_mut(step0).set_probability(17);
    let mut mask = 0u64;
    let hit = RecordHitInput::with_pitch_and_gate(118, 5, 360);
    LiveRecState::write_step(Some(&mut pat), &mut mask, step0, -20, hit, true);
    assert_eq!(mask & 1, 1);
    assert!(pat.step(step0).has_plock(0));
    assert!(pat.step(step0).has_plock(2));
    assert_eq!(pat.step(step0).velocity, 118);
    assert_eq!(pat.step(step0).pitch_semitones, 5);
    assert_eq!(pat.step(step0).micro_offset_ticks, -20);
    assert_eq!(pat.step(step0).gate_ticks, 360);
    assert_eq!(pat.step(step0).ratchet, MIN_RATCHET);
    assert_eq!(pat.step(step0).condition, TrigCondition::Always);
    assert_eq!(pat.step(step0).probability, MAX_PROBABILITY);

    // overdub = false resets step (clearing P-locks), gate 0 becomes default STEP_TICKS.
    let hit_zero_gate = RecordHitInput {
        velocity: 90,
        pitch_semitones: -3,
        gate_ticks: 0,
    };
    LiveRecState::write_step(Some(&mut pat), &mut mask, step0, 119, hit_zero_gate, false);
    assert!(!pat.step(step0).has_plock(0));
    assert_eq!(pat.step(step0).gate_ticks, STEP_TICKS as u16);
    assert_eq!(pat.step(step0).velocity, 90);
    assert_eq!(pat.step(step0).micro_offset_ticks, 119);

    // write_step without pattern still updates mask.
    let mut mask_only = 0u64;
    LiveRecState::write_step(None, &mut mask_only, StepIdx::from_const(7), 0, hit, true);
    assert_eq!(mask_only, 1 << 7);

    // erase_step clears pattern + mask; None pattern still clears mask.
    LiveRecState::erase_step(Some(&mut pat), &mut mask, step0);
    assert_eq!(mask & 1, 0);
    assert_eq!(*pat.step(step0), StepEvent::empty());
    LiveRecState::erase_step(None, &mut mask_only, StepIdx::from_const(7));
    assert_eq!(mask_only, 0);

    // SequencerGrid integration: pad-starts-seq, no-op without recording, erase, overwrite.
    let mut grid = SequencerGrid::new();
    let r0 = RackId::from_const(0);
    let t0 = TrackId::from_const(0);
    let noop = grid.record_pad_hit(r0, t0, hit, None);
    assert_eq!(noop, sp16_seq::RecordHitOutcome::noop());
    assert!(!grid.playing);

    grid.live_rec.set_pad_starts_seq(true);
    grid.live_rec.set_quantize(RecordQuantize::Off);
    grid.live_rec.set_overdub(true);
    grid.live_rec.arm();
    let mut pat2 = PatternData::new();
    pat2.step_mut(StepIdx::from_const(0)).set_plock(0, 0.42);
    let out = grid.record_pad_hit(r0, t0, hit, Some(&mut pat2));
    assert!(out.started_sequencer);
    assert!(grid.playing);
    assert_eq!(out.wrote_step, Some(StepIdx::from_const(0)));
    assert_eq!(out.micro_offset_ticks, 0);
    assert!(pat2.step(StepIdx::from_const(0)).has_plock(0));
    assert!(grid.track(r0, t0).is_step_active(StepIdx::from_const(0)));

    // erase_playhead_step returns None unless ERASE held.
    grid.live_rec.set_erase_held(false);
    assert_eq!(grid.erase_playhead_step(r0, t0, Some(&mut pat2)), None);
    grid.live_rec.set_erase_held(true);
    assert_eq!(
        grid.erase_playhead_step(r0, t0, Some(&mut pat2)),
        Some(StepIdx::from_const(0))
    );
    assert!(!pat2.step(StepIdx::from_const(0)).active);
    assert!(!grid.track(r0, t0).is_step_active(StepIdx::from_const(0)));
    assert_eq!(grid.live_rec.last_erased_step, Some(StepIdx::from_const(0)));

    // erase_held inside record_pad_hit erases and sets outcome.
    let out_erase = grid.record_pad_hit(r0, t0, hit, None);
    assert!(out_erase.erased_step.is_some());
    assert_eq!(out_erase.wrote_step, None);

    // Non-overdub write replaces existing event; pattern length & step_div controls placement.
    let mut pat3 = PatternData::new();
    pat3.set_length_steps(4);
    let mut custom_hit = RecordHitInput::with_pitch_and_gate(80, -4, 120);
    custom_hit.velocity = 80;
    let mut mask3 = 0u64;
    LiveRecState::write_step(
        Some(&mut pat3),
        &mut mask3,
        StepIdx::from_const(3),
        10,
        custom_hit,
        false,
    );
    assert!(pat3.step(StepIdx::from_const(3)).active);
    assert_eq!(pat3.step(StepIdx::from_const(3)).micro_offset_ticks, 10);

    // TrackSeqState pattern switch used by sequencer placement.
    let mut st = TrackSeqState::new();
    st.switch_pattern(PatternId::from_const(2), 4, 0);
    assert_eq!(st.length_steps, 4);
    assert_eq!(st.pattern.get(), 2);
    Ok(())
}

#[test]
fn live_rec_precount_exact_rational_timing_and_beat_sequence() {
    // Exact 1-bar pre-count @ 120 BPM, 44.1 kHz = 3840 ticks = 2.0 s = 88,200 frames.
    // Feeding 1378 64-frame blocks must accumulate exactly 3839 ticks (not floor-lost 2756).
    let mut rec = LiveRecState::new();
    rec.set_pre_count_bars(1);
    rec.begin_session(3840);
    for _ in 0..1378u32 {
        let r = rec.advance_precount_frames(64, 44_100, 12_000, 3840);
        assert!(!r.recording_started);
    }
    assert!(rec.is_pre_counting());
    assert_eq!(rec.pre_count_elapsed_ticks, 3839);
    assert_eq!(rec.pre_count_remaining_ticks(), 1);
    let done = rec.advance_precount_frames(8, 44_100, 12_000, 3840);
    assert!(done.recording_started);
    assert!(!done.pre_count_active);
    assert_eq!(rec.pre_count_elapsed_ticks, 3840);
    assert!(rec.is_recording_now());

    // Same duration fed as 88200 single-frame blocks must trigger on exact frame 88200.
    let mut rec1 = LiveRecState::new();
    rec1.set_pre_count_bars(1);
    rec1.begin_session(3840);
    let mut frames = 0u32;
    loop {
        let r = rec1.advance_precount_frames(1, 44_100, 12_000, 3840);
        frames += 1;
        if r.recording_started {
            break;
        }
        assert!(frames <= 88_200);
    }
    assert_eq!(frames, 88_200);

    // Beat metadata progression must be exactly 0, 1, 2, 3 for a 1-bar 4-beat pre-count.
    let mut recb = LiveRecState::new();
    recb.set_pre_count_bars(1);
    recb.begin_session(3840);
    let mut beats = Vec::new();
    let mut downbeats = Vec::new();
    for _ in 0..4 {
        let r = recb.advance_precount(960, 3840, 960);
        beats.push(r.beat_in_bar);
        downbeats.push(r.is_downbeat);
    }
    assert_eq!(beats, vec![0, 1, 2, 3]);
    assert_eq!(downbeats, vec![true, false, false, false]);
    assert!(recb.is_recording_now());
}

#[test]
fn quantize_polymeter_wrap_and_micro_offset_clamp_regressions() {
    // 3-step polymeter at 240 ticks/step has pat_len = 720; tick 600 snaps to 960 and
    // must wrap modulo pat_len (to 240 = step 1, micro 0) instead of collapsing to step 0.
    let q = quantize_tick_to_step(600, 3, 240, RecordQuantize::Quarter);
    assert_eq!((q.step.get(), q.micro_offset_ticks), (1, 0));

    // Tick 960 snaps to the quarter grid at 960, then wraps modulo pat_len (720) to 240.
    let q_wrap = quantize_tick_to_step(960, 3, 240, RecordQuantize::Quarter);
    assert_eq!((q_wrap.step.get(), q_wrap.micro_offset_ticks), (1, 0));

    // Quantized mode reports step_div-relative i16 micro-offsets, not the [-120, 119]
    // step-local hardware window; step_div_ppq = 480 yields offsets in [-240, 239].
    let q_pos = quantize_tick_to_step(120, 16, 480, RecordQuantize::ThirtySecond);
    assert_eq!((q_pos.step.get(), q_pos.micro_offset_ticks), (0, 120));
    let q_neg = quantize_tick_to_step(240, 16, 480, RecordQuantize::ThirtySecond);
    assert_eq!((q_neg.step.get(), q_neg.micro_offset_ticks), (1, -240));

    for ticks in -2000i64..=2000 {
        let q = quantize_tick_to_step(ticks, 16, 480, RecordQuantize::ThirtySecond);
        assert!(
            (i16::MIN..=i16::MAX).contains(&q.micro_offset_ticks)
                && (-240..=239).contains(&q.micro_offset_ticks)
        );
    }
}

#[test]
fn chord_inversions_never_duplicate_octave_or_power_voices() {
    let mut eng = ScaleEngine::new();
    for chord in [ChordType::Octave, ChordType::Power] {
        eng.set_chord(chord);
        for inv in 0..=MAX_CHORD_INVERSION {
            eng.set_inversion(inv);
            for pad in 0..16u8 {
                let v = eng.pad_chord_voicing(pad);
                let offs = v.offsets_slice();
                assert!(offs.windows(2).all(|w| w[0] < w[1]));
                let notes = v.midi_notes_slice();
                assert!(notes.windows(2).all(|w| w[0] < w[1]));
            }
        }
    }
    eng.set_chord(ChordType::Octave);
    eng.set_inversion(0);
    assert_eq!(eng.pad_chord_voicing(0).offsets_slice(), &[0, 12]);
    eng.set_inversion(1);
    assert_eq!(eng.pad_chord_voicing(0).offsets_slice(), &[12, 24]);
    eng.set_chord(ChordType::Power);
    eng.set_inversion(1);
    assert_eq!(eng.pad_chord_voicing(0).offsets_slice(), &[7, 12, 24]);
}
