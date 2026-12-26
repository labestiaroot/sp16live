use sp16_core::{PatternId, RackId, StepIdx, TrackId, PPQ_PER_QUARTER, RACK_COUNT, TRACK_COUNT};
use sp16_seq::{
    SequencerGrid, TrackSeqState, DEFAULT_PATTERN_STEPS, DEFAULT_STEP_DIV_PPQ, MAX_PATTERN_STEPS,
    MIN_PATTERN_STEPS,
};

#[test]
fn track_seq_state_clamping_pattern_len_and_step_div_guards() {
    assert_eq!(DEFAULT_PATTERN_STEPS, 16);
    assert_eq!(MIN_PATTERN_STEPS, 1);
    assert_eq!(MAX_PATTERN_STEPS, 64);
    assert_eq!(DEFAULT_STEP_DIV_PPQ, PPQ_PER_QUARTER / 4);
    assert_eq!(DEFAULT_STEP_DIV_PPQ, 240);

    let mut state = TrackSeqState::default();
    assert_eq!(state, TrackSeqState::new());
    assert_eq!(state.pattern, PatternId::ZERO);
    assert_eq!(state.length_steps, 16);
    assert_eq!(state.step_div_ppq, 240);
    assert_eq!(state.pattern_start_ppq, 0);
    assert!(!state.muted);
    assert_eq!(state.steps_mask, 0);
    assert_eq!(state.pattern_len_ppq(), 16 * 240);

    // Clamp boundaries: 0 -> 1, 1 -> 1, 64 -> 64, 65 -> 64, 255 -> 64.
    state.set_length_steps(0);
    assert_eq!(state.length_steps, 1);
    assert_eq!(state.pattern_len_ppq(), 240);

    state.set_length_steps(1);
    assert_eq!(state.length_steps, 1);

    state.set_length_steps(64);
    assert_eq!(state.length_steps, 64);
    assert_eq!(state.pattern_len_ppq(), 64 * 240);

    state.set_length_steps(65);
    assert_eq!(state.length_steps, 64);

    state.set_length_steps(255);
    assert_eq!(state.length_steps, 64);

    // Direct out-of-range length_steps and non-positive step_div_ppq still behave safely.
    state.length_steps = 0;
    state.step_div_ppq = 100;
    assert_eq!(state.pattern_len_ppq(), 100);

    state.length_steps = 99;
    assert_eq!(state.pattern_len_ppq(), 6400);

    state.length_steps = 12;
    state.step_div_ppq = 0;
    assert_eq!(state.pattern_len_ppq(), 12);
    assert_eq!(state.current_step_at(5).get(), 5);
    assert_eq!(state.current_step_at(12).get(), 0);

    state.step_div_ppq = -240;
    assert_eq!(state.pattern_len_ppq(), 12);
    assert_eq!(state.current_step_at(13).get(), 1);
    assert_eq!(state.current_step_at(-1).get(), 11);
}

#[test]
fn track_seq_state_switch_pattern_negative_and_polymeter_wrap() {
    let mut state = TrackSeqState::new();

    // switch_pattern clamps 0 -> 1 and 70 -> 64.
    state.switch_pattern(PatternId::from_const(5), 0, 960);
    assert_eq!(state.pattern.get(), 5);
    assert_eq!(state.length_steps, 1);
    assert_eq!(state.pattern_start_ppq, 960);
    assert_eq!(state.current_step_at(960).get(), 0);
    assert_eq!(state.current_step_at(1200).get(), 0);

    state.switch_pattern(PatternId::from_const(15), 70, 480);
    assert_eq!(state.pattern.get(), 15);
    assert_eq!(state.length_steps, 64);
    assert_eq!(state.pattern_start_ppq, 480);
    assert_eq!(state.current_step_at(480 + 63 * 240).get(), 63);
    assert_eq!(state.current_step_at(480 + 64 * 240).get(), 0);

    // Polymetric length 7 starting at 1000 PPQ with step_div = 240.
    state.switch_pattern(PatternId::from_const(2), 7, 1000);
    assert_eq!(state.current_step_at(1000).get(), 0);
    assert_eq!(state.current_step_at(1239).get(), 0);
    assert_eq!(state.current_step_at(1240).get(), 1);
    assert_eq!(state.current_step_at(1000 + 6 * 240).get(), 6);
    assert_eq!(state.current_step_at(1000 + 7 * 240).get(), 0);
    assert_eq!(state.current_step_at(1000 + 16 * 240).get(), 2);

    // Pre-start / negative elapsed PPQ wraps cleanly via Euclidean division.
    assert_eq!(state.current_step_at(999).get(), 6); // elapsed = -1 -> step -1 -> rem_euclid(7) = 6
    assert_eq!(state.current_step_at(760).get(), 6); // elapsed = -240 -> step -1 -> 6
    assert_eq!(state.current_step_at(759).get(), 5); // elapsed = -241 -> step -2 -> 5
    assert_eq!(state.current_step_at(1000 - 7 * 240).get(), 0);

    // Extreme i64 boundaries never panic.
    assert!(state.current_step_at(i64::MIN).get() < 7);
    assert!(state.current_step_at(i64::MAX).get() < 7);
}

#[test]
fn track_seq_state_toggle_and_query_all_64_steps_independently() {
    let mut state = TrackSeqState::new();
    for step_idx in [0u8, 1, 15, 31, 32, 47, 62, 63] {
        let step = StepIdx::clamped(step_idx);
        assert!(!state.is_step_active(step));
        state.toggle_step(step);
        assert!(state.is_step_active(step));
        assert_eq!(state.steps_mask, 1u64 << step_idx);

        // Verify all other 63 steps remain inactive.
        for other in 0..64u8 {
            if other != step_idx {
                assert!(!state.is_step_active(StepIdx::clamped(other)));
            }
        }

        state.toggle_step(step);
        assert!(!state.is_step_active(step));
        assert_eq!(state.steps_mask, 0);
    }

    // Toggle all 64 steps on, verify u64::MAX, then toggle all off.
    for s in 0..64u8 {
        state.toggle_step(StepIdx::clamped(s));
    }
    assert_eq!(state.steps_mask, u64::MAX);
    for s in 0..64u8 {
        assert!(state.is_step_active(StepIdx::clamped(s)));
        state.toggle_step(StepIdx::clamped(s));
    }
    assert_eq!(state.steps_mask, 0);
}

#[test]
fn sequencer_grid_isolates_all_16x16_cells_with_independent_polymeters() {
    let mut grid = SequencerGrid::default();
    assert_eq!(grid, SequencerGrid::new());

    for r in 0..RACK_COUNT {
        for t in 0..TRACK_COUNT {
            let rack = RackId::clamped(r as u8);
            let track = TrackId::clamped(t as u8);
            let cell_id = r * TRACK_COUNT + t;
            let len = ((cell_id % 64) + 1) as u8;
            let pat = PatternId::clamped((cell_id % 16) as u8);
            let start_ppq = (cell_id as i64) * 60;

            let st = grid.track_mut(rack, track);
            st.switch_pattern(pat, len, start_ppq);
            st.toggle_step(StepIdx::clamped((cell_id % 64) as u8));
            st.muted = cell_id % 2 == 1;
        }
    }

    let query_ppq = 100_000i64;
    for r in 0..RACK_COUNT {
        for t in 0..TRACK_COUNT {
            let rack = RackId::clamped(r as u8);
            let track = TrackId::clamped(t as u8);
            let cell_id = r * TRACK_COUNT + t;
            let len = ((cell_id % 64) + 1) as u8;
            let pat = PatternId::clamped((cell_id % 16) as u8);
            let start_ppq = (cell_id as i64) * 60;

            let st = grid.track(rack, track);
            assert_eq!(st.pattern, pat);
            assert_eq!(st.length_steps, len);
            assert_eq!(st.pattern_start_ppq, start_ppq);
            assert_eq!(st.muted, cell_id % 2 == 1);
            assert!(st.is_step_active(StepIdx::clamped((cell_id % 64) as u8)));

            let expected_step = ((query_ppq - start_ppq).div_euclid(DEFAULT_STEP_DIV_PPQ))
                .rem_euclid(i64::from(len)) as u8;
            assert_eq!(grid.step_at(rack, track, query_ppq).get(), expected_step);
            assert_eq!(
                grid.step_at(rack, track, query_ppq),
                st.current_step_at(query_ppq)
            );
        }
    }
}
