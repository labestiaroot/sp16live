use sp16_core::{LockSlot, PatternId, RackId, TrackId};
use sp16_seq::{
    clamp_micro_offset, clamp_ratchet, LockChange, LockRenderValue, LockRuntimeState, PatternData,
    RetriggerSpeed, SeqTrigger, SequencerGrid, StepEvent, StepLock, StepLockBank, STEP_TICKS,
};

#[test]
fn sparse_step_lock_bank_insert_dedupe_clear_and_capacity() {
    let mut bank = StepLockBank::new();
    assert!(bank.is_empty());

    // >6 slots on same step (old limit was 6 P-locks per step in StepEvent mask)
    let slots = [
        LockSlot::TrackVolume,
        LockSlot::TrackPan,
        LockSlot::FilterCutoff,
        LockSlot::FilterResonance,
        LockSlot::AmpAttack,
        LockSlot::AmpRelease,
        LockSlot::LfoRate,
        LockSlot::SendDelay,
    ];
    for (i, slot) in slots.iter().copied().enumerate() {
        assert!(bank.insert(StepLock::new(0, slot, i as f32 * 0.1, LockChange::Revert)));
    }
    assert_eq!(bank.len(), 8);
    assert_eq!(bank.get(0, LockSlot::LfoRate).map(|l| l.value), Some(0.6));

    // Dedupe/replace same (step,slot)
    assert!(bank.insert(StepLock::new(0, LockSlot::LfoRate, 0.99, LockChange::Hold)));
    assert_eq!(bank.len(), 8);
    let Some(got) = bank.get(0, LockSlot::LfoRate) else {
        return;
    };
    assert_eq!(got.change, LockChange::Hold);
    assert!((got.value - 0.99).abs() < 0.0001);

    // Multiple steps stay sorted and queryable.
    assert!(bank.insert(StepLock::new(
        4,
        LockSlot::TrackVolume,
        0.25,
        LockChange::Glide
    )));
    assert!(bank.insert(StepLock::new(
        2,
        LockSlot::TrackVolume,
        0.50,
        LockChange::Ring
    )));
    let steps: Vec<u8> = bank.iter().map(|l| l.step).collect();
    assert_eq!(steps, vec![0, 0, 0, 0, 0, 0, 0, 0, 2, 4]);

    assert!(bank.remove(0, LockSlot::TrackPan));
    assert!(bank.get(0, LockSlot::TrackPan).is_none());
    assert_eq!(bank.len(), 9);

    bank.clear_step(0);
    assert!(bank.get(0, LockSlot::TrackVolume).is_none());
    assert!(bank.get(2, LockSlot::TrackVolume).is_some());
    assert_eq!(bank.len(), 2);

    bank.clear();
    assert!(bank.is_empty());
}

#[test]
fn sparse_step_lock_bank_capacity_is_bounded() {
    let mut bank = StepLockBank::new();
    for i in 0..64u8 {
        let ok = bank.insert(StepLock::new(
            i,
            LockSlot::TrackVolume,
            i as f32,
            LockChange::Revert,
        ));
        assert!(ok);
    }
    assert_eq!(bank.len(), 64);
    // New key when full must fail.
    assert!(!bank.insert(StepLock::new(10, LockSlot::TrackPan, 1.0, LockChange::Hold)));
    // Replacing existing key when full must succeed.
    assert!(bank.insert(StepLock::new(
        10,
        LockSlot::TrackVolume,
        2.0,
        LockChange::Hold
    )));
    let Some(got) = bank.get(10, LockSlot::TrackVolume) else {
        return;
    };
    assert_eq!(got.change, LockChange::Hold);
    assert!((got.value - 2.0).abs() < 0.0001);
}

#[test]
fn lock_change_revert_hold_glide_ring_state_transitions() {
    let mut rt = LockRuntimeState::new();
    let base = 0.10;

    // Revert: applies on locked step, then returns to base after step.
    let v = rt.evaluate(
        LockSlot::FilterCutoff,
        Some(StepLock::new(
            0,
            LockSlot::FilterCutoff,
            0.90,
            LockChange::Revert,
        )),
        base,
    );
    assert_eq!(v, LockRenderValue::Value(0.90));
    let v = rt.evaluate(LockSlot::FilterCutoff, None, base);
    assert_eq!(v, LockRenderValue::Base);
    let v = rt.evaluate(LockSlot::FilterCutoff, None, base);
    assert_eq!(v, LockRenderValue::Base, "revert should not keep holding");

    // Hold: value persists across unlocked steps until reset/next lock.
    let v = rt.evaluate(
        LockSlot::TrackVolume,
        Some(StepLock::new(
            0,
            LockSlot::TrackVolume,
            0.75,
            LockChange::Hold,
        )),
        base,
    );
    assert_eq!(v, LockRenderValue::Value(0.75));
    let v = rt.evaluate(LockSlot::TrackVolume, None, base);
    assert_eq!(v, LockRenderValue::Value(0.75));
    let v = rt.evaluate(LockSlot::TrackVolume, None, base);
    assert_eq!(v, LockRenderValue::Value(0.75));
    rt.reset();
    let v = rt.evaluate(LockSlot::TrackVolume, None, base);
    assert_eq!(v, LockRenderValue::Base);

    // Glide: emits interpolation target from held/base to new value.
    let v = rt.evaluate(
        LockSlot::TrackPan,
        Some(StepLock::new(0, LockSlot::TrackPan, 0.25, LockChange::Hold)),
        0.0,
    );
    assert_eq!(v, LockRenderValue::Value(0.25));
    let v = rt.evaluate(
        LockSlot::TrackPan,
        Some(StepLock::new(
            1,
            LockSlot::TrackPan,
            0.80,
            LockChange::Glide,
        )),
        0.0,
    );
    assert_eq!(
        v,
        LockRenderValue::Glide {
            from: 0.25,
            to: 0.80
        }
    );
    let v = rt.evaluate(LockSlot::TrackPan, None, 0.0);
    assert_eq!(
        v,
        LockRenderValue::Value(0.80),
        "glide target becomes held value"
    );

    // Ring: behaves like revert (tail-preserve marker) for parameter restoration.
    let mut rt2 = LockRuntimeState::new();
    let v = rt2.evaluate(
        LockSlot::SendDelay,
        Some(StepLock::new(
            0,
            LockSlot::SendDelay,
            0.60,
            LockChange::Ring,
        )),
        0.2,
    );
    assert_eq!(v, LockRenderValue::Value(0.60));
    let v = rt2.evaluate(LockSlot::SendDelay, None, 0.2);
    assert_eq!(v, LockRenderValue::Base);
}

#[test]
fn retrigger_speed_controls_ratchet_spacing_within_step() {
    let rack = RackId::from_const(0);
    let track = TrackId::from_const(0);
    let pat = PatternId::from_const(0);
    let expected = [
        (RetriggerSpeed::Step1, [0u64, 60, 120, 180]),
        (RetriggerSpeed::Half, [0u64, 30, 60, 90]),
        (RetriggerSpeed::Third, [0u64, 20, 40, 60]),
        (RetriggerSpeed::Quarter, [0u64, 15, 30, 45]),
        (RetriggerSpeed::Sixth, [0u64, 10, 20, 30]),
        (RetriggerSpeed::Eighth, [0u64, 7, 14, 21]),
    ];

    for (speed, want_ticks) in expected {
        let mut grid = SequencerGrid::new();
        grid.track_mut(rack, track).set_pattern(pat);
        grid.track_mut(rack, track).set_length_steps(16);
        grid.set_bpm_x100(12_000);
        grid.play();

        let mut pattern = PatternData::new();
        pattern.set_length_steps(16);
        let mut ev = StepEvent::trigger(100);
        ev.set_ratchet(4);
        ev.retrigger_speed = speed;
        ev.gate_ticks = 20;
        pattern.set_step(sp16_core::StepIdx::from_const(0), ev);

        let mut triggers = Vec::new();
        let mut buf = [SeqTrigger::empty(); 256];
        for _ in 0..100 {
            let report = grid.advance_block_with_patterns(
                64,
                44_100,
                |r, t, p| {
                    if r == rack && t == track && p == pat.get() {
                        Some(&pattern)
                    } else {
                        None
                    }
                },
                &mut buf,
            );
            triggers.extend_from_slice(&buf[..report.triggers_emitted]);
        }
        assert!(triggers.len() >= 4);
        let ticks: Vec<u64> = triggers.iter().map(|t| t.tick).collect();
        assert_eq!(&ticks[..4], &want_ticks, "speed {:?}", speed);
        assert!(triggers[..4].iter().all(|t| t.ratchet_count == 4));
    }
}

#[test]
fn step_event_retrigger_speed_default_preserved() {
    let ev = StepEvent::empty();
    assert_eq!(ev.retrigger_speed, RetriggerSpeed::Step1);
    assert_eq!(clamp_ratchet(99), 8);
    assert_eq!(clamp_micro_offset(999), 119);
    assert_eq!(STEP_TICKS, 240);
}
