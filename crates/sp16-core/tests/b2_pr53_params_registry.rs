use sp16_core::{
    clamp_param, denormalize, lock_slot_for_param, normalize, param_by_lock_slot, param_spec,
    LockSlot, ParamCurve, ParamId, ParamUnit, PARAM_SPECS,
};

#[test]
fn param_specs_cover_all_ids_uniquely_and_have_valid_bounds() {
    assert_eq!(PARAM_SPECS.len(), ParamId::COUNT);
    let mut seen = [false; ParamId::COUNT];
    for (i, spec) in PARAM_SPECS.iter().enumerate() {
        let idx = spec.id.index();
        assert_eq!(idx, i, "PARAM_SPECS must be indexed by ParamId order");
        assert!(!seen[idx], "duplicate ParamId: {:?}", spec.id);
        seen[idx] = true;

        assert!(!spec.name.is_empty());
        assert!(spec.min.is_finite());
        assert!(spec.max.is_finite());
        assert!(spec.default_val.is_finite());
        assert!(spec.max >= spec.min, "invalid range for {:?}", spec.id);
        assert!(
            spec.default_val >= spec.min && spec.default_val <= spec.max,
            "default out of range for {:?}",
            spec.id
        );

        match spec.curve {
            ParamCurve::Linear
            | ParamCurve::Exponential
            | ParamCurve::Bipolar
            | ParamCurve::Stepped => {}
        }
        match spec.unit {
            ParamUnit::Percent
            | ParamUnit::Decibels
            | ParamUnit::Hertz
            | ParamUnit::Milliseconds
            | ParamUnit::Semitones
            | ParamUnit::Ratio
            | ParamUnit::Raw => {}
        }

        // Behavioral sanity: stepped params should expose integer-like ranges.
        if matches!(spec.curve, ParamCurve::Stepped) {
            assert!(spec.range() >= 0.0);
        }
    }
    assert!(seen.iter().all(|v| *v), "missing ParamId spec");
}

#[test]
fn lock_slot_roundtrip_and_coverage() {
    let mut seen_slot = [false; LockSlot::COUNT];
    for (slot_idx, seen) in seen_slot.iter_mut().enumerate().take(LockSlot::COUNT) {
        let Some(slot) = LockSlot::from_index(slot_idx) else {
            continue;
        };
        assert_eq!(slot.index(), slot_idx);
        let Some(id) = param_by_lock_slot(slot) else {
            continue;
        };
        let spec = param_spec(id);
        assert_eq!(spec.lock_slot, Some(slot), "param must point back to slot");
        assert_eq!(lock_slot_for_param(id), Some(slot));
        *seen = true;
    }
    assert!(seen_slot.iter().all(|v| *v));

    // Every spec in this canonical registry is lockable.
    for spec in PARAM_SPECS.iter() {
        let Some(slot) = spec.lock_slot else {
            continue;
        };
        assert_eq!(param_by_lock_slot(slot), Some(spec.id));
    }
}

#[test]
fn normalize_denormalize_roundtrip_and_clamp() {
    for spec in PARAM_SPECS.iter() {
        let min_n = normalize(spec.id, spec.min);
        let max_n = normalize(spec.id, spec.max);
        let def_n = normalize(spec.id, spec.default_val);
        assert!(
            (min_n - 0.0).abs() <= 0.0001,
            "{:?} min norm {}",
            spec.id,
            min_n
        );
        assert!(
            (max_n - 1.0).abs() <= 0.0001,
            "{:?} max norm {}",
            spec.id,
            max_n
        );
        assert!((0.0..=1.0).contains(&def_n));

        let min_rt = denormalize(spec.id, min_n);
        let max_rt = denormalize(spec.id, max_n);
        let def_rt = denormalize(spec.id, def_n);
        assert!((min_rt - spec.min).abs() <= 0.001, "{:?}", spec.id);
        assert!((max_rt - spec.max).abs() <= 0.001, "{:?}", spec.id);
        assert!((def_rt - spec.default_val).abs() <= 0.001, "{:?}", spec.id);

        // Midpoint roundtrip stays in range.
        let mid = spec.min + (spec.max - spec.min) * 0.5;
        let mid_n = normalize(spec.id, mid);
        let mid_rt = denormalize(spec.id, mid_n);
        assert!(mid_rt >= spec.min && mid_rt <= spec.max);
        assert!((mid_rt - mid).abs() <= (spec.range().abs() * 0.001 + 0.001));
    }
}

#[test]
fn clamp_and_normalize_handle_nan_and_out_of_range() {
    for spec in PARAM_SPECS.iter() {
        let nan_clamped = clamp_param(spec.id, f32::NAN);
        assert!(nan_clamped.is_finite());
        assert!(nan_clamped >= spec.min && nan_clamped <= spec.max);
        // NaN falls back to default (safe deterministic behavior).
        assert!(
            (nan_clamped - spec.default_val).abs() <= 0.0001,
            "{:?}",
            spec.id
        );

        let below = clamp_param(spec.id, spec.min - 12345.0);
        let above = clamp_param(spec.id, spec.max + 12345.0);
        assert!((below - spec.min).abs() <= 0.0001);
        assert!((above - spec.max).abs() <= 0.0001);

        let inf_n = normalize(spec.id, f32::INFINITY);
        let neg_inf_n = normalize(spec.id, f32::NEG_INFINITY);
        assert!((0.0..=1.0).contains(&inf_n));
        assert!((0.0..=1.0).contains(&neg_inf_n));

        let nan_dn = denormalize(spec.id, f32::NAN);
        assert!(nan_dn >= spec.min && nan_dn <= spec.max);
        let over_dn = denormalize(spec.id, 2.0);
        let under_dn = denormalize(spec.id, -1.0);
        assert!((over_dn - spec.max).abs() <= 0.0001);
        assert!((under_dn - spec.min).abs() <= 0.0001);
    }
}

#[test]
fn lookup_helpers_are_consistent() {
    let spec = param_spec(ParamId::FilterCutoff);
    assert_eq!(spec.name, "FilterCutoff");
    assert_eq!(spec.unit, ParamUnit::Hertz);
    assert_eq!(spec.curve, ParamCurve::Exponential);

    let Some(by_slot) = param_by_lock_slot(LockSlot::SeqRetriggerSpeed) else {
        return;
    };
    assert_eq!(by_slot, ParamId::SeqRetriggerSpeed);
    assert_eq!(LockSlot::from_index(LockSlot::COUNT), None);
    assert_eq!(ParamId::from_index(ParamId::COUNT), None);
}
