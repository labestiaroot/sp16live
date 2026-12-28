use sp16_core::{RackId, TrackId};
use sp16_model::{
    encode_cbor, AppModel, CborValue, Command, ContextAction, FxDescriptorId, FxPreset,
    FxSlotTarget, MidiControllerProfile, MixerLevel, OfflineRenderConfig, PresetError,
    ProDjLinkConfig, StretchMode, TouchStripMode, TouchStripTarget, XyFxTarget,
    DEFAULT_PATTERN_LENGTH, FX_PARAM_COUNT, MAX_PRESET_OPAQUE_STATE_BYTES,
    MAX_PRESET_PLUGIN_ID_LEN, PRESET_MAGIC, PRESET_SCHEMA_VERSION,
};

const R0: RackId = RackId::from_const(0);
const R1: RackId = RackId::from_const(1);
const T0: TrackId = TrackId::from_const(0);

#[test]
fn utf8_truncation_stays_on_char_boundaries() {
    let mut target = TouchStripTarget::empty(0);
    target.label = format!("{}é", "a".repeat(31));
    let clean = target.sanitized();
    assert_eq!(clean.label, "a".repeat(31));

    let mut exact = TouchStripTarget::empty(1);
    exact.label = format!("{}é", "a".repeat(30));
    assert_eq!(exact.sanitized().label, format!("{}é", "a".repeat(30)));

    let mut profile = MidiControllerProfile::new("P");
    profile.cc_assignments = vec![(1, format!("{}é", "b".repeat(63)))];
    let profile = profile.sanitized();
    let first_target = profile
        .cc_assignments
        .first()
        .map(|(_, target)| target.as_str());
    assert_eq!(first_target, Some("b".repeat(63).as_str()));

    let mut model = AppModel::new();
    model.dispatch(Command::SetBrowserSearchQuery(format!(
        "{}é",
        "q".repeat(63)
    )));
    assert_eq!(model.sample_browser().search_query, "q".repeat(63));
}

#[test]
fn project_level_non_undoable_commands_mark_dirty_and_mark_saved_clears() {
    let mut model = AppModel::new();
    model.mark_saved();
    assert!(!model.is_dirty());

    fn expect_dirty(model: &mut AppModel, mutate: impl FnOnce(&mut AppModel)) {
        model.mark_saved();
        assert!(!model.is_dirty());
        mutate(model);
        assert!(model.is_dirty());
    }

    expect_dirty(&mut model, |m| {
        m.dispatch(Command::SetMixerLevel(MixerLevel::RackTracks(R1)))
    });
    expect_dirty(&mut model, |m| {
        m.dispatch(Command::SetPatternLaunchScope(
            sp16_model::PatternLaunchScope::Rack,
        ))
    });
    expect_dirty(&mut model, |m| {
        m.dispatch(Command::SetTouchStripMode(TouchStripMode::Repeat))
    });
    expect_dirty(&mut model, |m| m.dispatch(Command::SetTouchStripHold(true)));
    expect_dirty(&mut model, |m| {
        m.dispatch(Command::SetMidiControllerProfile(
            MidiControllerProfile::new("Live"),
        ))
    });
    expect_dirty(&mut model, |m| {
        let mut cfg = OfflineRenderConfig::new();
        cfg.output_name = "Mix".to_owned();
        m.dispatch(Command::SetOfflineRenderConfig(cfg));
    });
    expect_dirty(&mut model, |m| {
        let mut cfg = ProDjLinkConfig::new();
        cfg.enabled = true;
        m.dispatch(Command::SetProDjLinkConfig(cfg));
    });
    expect_dirty(&mut model, |m| {
        m.dispatch(Command::SetProDjLinkEnabled(false))
    });
    expect_dirty(&mut model, |m| m.dispatch(Command::SetMidiClockTx(true)));
}

#[test]
fn clear_pattern_clears_active_pattern_and_undo_restores_everything() {
    let mut model = AppModel::new();
    model.dispatch(Command::ToggleStep {
        rack: R0,
        track: T0,
        pattern: 0,
        step: 2,
    });
    model.dispatch(Command::SetStepPLock {
        rack: R0,
        track: T0,
        pattern: 0,
        step: 2,
        param_idx: 0,
        value: Some(0.7),
    });
    model.dispatch(Command::SetMotionLaneStep {
        rack: R0,
        track: T0,
        pattern: 0,
        lane: 0,
        step: 1,
        value: 100,
    });
    model.dispatch(Command::SetPatternSwing {
        rack: R0,
        track: T0,
        pattern: 0,
        swing_pct: Some(55),
    });
    model.dispatch(Command::SetTrackPatternLength {
        rack: R0,
        track: T0,
        len: 12,
    });
    model.dispatch(Command::QueuePattern {
        rack: R0,
        pattern: 5,
    });
    let epoch_before = model.pattern_clear_epoch();

    model.dispatch(Command::ExecuteContextAction(ContextAction::ClearPattern));
    {
        let trk = model.track(R0, T0);
        let pat = trk.pattern_or_default(0);
        assert!(pat.steps.iter().all(|s| !s.active && s.is_default_empty()));
        assert!(pat.motion_enabled.iter().all(|&e| !e));
        assert!(pat
            .motion_lanes
            .iter()
            .all(|lane| lane.iter().all(|&v| v == 0)));
        assert_eq!(pat.swing_pct, None);
        assert_eq!(pat.length, DEFAULT_PATTERN_LENGTH);
        assert_eq!(trk.pattern_length, DEFAULT_PATTERN_LENGTH);
        assert!(pat.is_default_empty());
    }
    assert_eq!(model.rack(R0).queued_pattern, None);
    assert_eq!(model.pattern_clear_epoch(), epoch_before + 1);

    model.dispatch(Command::Undo);
    {
        let trk = model.track(R0, T0);
        let pat = trk.pattern_or_default(0);
        assert!(pat.steps[2].active);
        assert_eq!(
            pat.steps[2].p_locks[0].map(|v| (v - 0.7).abs() < 1e-6),
            Some(true)
        );
        assert_eq!(pat.motion_lanes[0][1], 100);
        assert!(pat.motion_enabled[0]);
        assert_eq!(pat.swing_pct, Some(55));
        assert_eq!(pat.length, 12);
        assert_eq!(trk.pattern_length, 12);
    }
    assert_eq!(model.rack(R0).queued_pattern, Some(5));
    assert_eq!(model.pattern_clear_epoch(), epoch_before);

    model.dispatch(Command::Redo);
    assert_eq!(model.track(R0, T0).pattern_length, DEFAULT_PATTERN_LENGTH);
    assert_eq!(model.rack(R0).queued_pattern, None);
    assert!(model.track(R0, T0).pattern_or_default(0).is_default_empty());
}

#[test]
fn unsafe_sample_ids_are_rejected_and_never_mutate_model() {
    let mut model = AppModel::new();
    model.dispatch(Command::SetTrackSample {
        rack: R0,
        track: T0,
        sample_id: Some("samples/kick.wav".to_owned()),
    });
    assert_eq!(
        model.track(R0, T0).sample_id.as_deref(),
        Some("samples/kick.wav")
    );

    for bad in [
        "",
        "..",
        "../escape.wav",
        "/abs.wav",
        "bad\\path.wav",
        "bad\0name.wav",
        "samples/../x.wav",
    ] {
        model.dispatch(Command::SetTrackSample {
            rack: R0,
            track: T0,
            sample_id: Some(bad.to_owned()),
        });
        assert_eq!(
            model.track(R0, T0).sample_id.as_deref(),
            Some("samples/kick.wav")
        );
        model.set_track_sample_id(R0, T0, Some(bad.to_owned()));
        assert_eq!(
            model.track(R0, T0).sample_id.as_deref(),
            Some("samples/kick.wav")
        );
    }
    model.set_track_sample_id(R0, T0, None);
    assert_eq!(model.track(R0, T0).sample_id, None);
}

#[test]
fn xy_fx_commands_clamp_finite_fields_and_reject_oob_targets() {
    let mut model = AppModel::new();
    model.dispatch(Command::SetXyFxPosition {
        x: f32::NAN,
        y: 9.0,
        touch: true,
    });
    assert_eq!(model.xy_fx().x, 0.5);
    assert_eq!(model.xy_fx().y, 1.0);
    assert!(model.xy_fx().touch);

    model.dispatch(Command::SetXyFxMix(f32::NAN));
    assert_eq!(model.xy_fx().mix, 1.0);
    model.dispatch(Command::SetXyFxMix(-3.0));
    assert_eq!(model.xy_fx().mix, 0.0);

    model.dispatch(Command::SetXyFxReleaseMs(f32::INFINITY));
    assert_eq!(model.xy_fx().release_ms, 120.0);
    model.dispatch(Command::SetXyFxReleaseMs(9_999.0));
    assert_eq!(model.xy_fx().release_ms, 2000.0);

    model.dispatch(Command::SetXyFxTarget(XyFxTarget::Master));
    model.dispatch(Command::SetXyFxTarget(XyFxTarget::Rack(16)));
    assert_eq!(model.xy_fx().target, XyFxTarget::Master);
    model.dispatch(Command::SetXyFxTarget(XyFxTarget::Track {
        rack: 0,
        track: 16,
    }));
    assert_eq!(model.xy_fx().target, XyFxTarget::Master);
    model.dispatch(Command::SetXyFxTarget(XyFxTarget::Track {
        rack: 15,
        track: 15,
    }));
    assert_eq!(
        model.xy_fx().target,
        XyFxTarget::Track {
            rack: 15,
            track: 15
        }
    );
}

#[test]
fn wave_edit_load_buffer_resets_transient_state() {
    let mut model = AppModel::new();
    model.dispatch(Command::WaveEditLoadBuffer {
        rack: R0,
        track: T0,
        total_frames: 1_000,
    });
    model.dispatch(Command::WaveEditSetLoop {
        start: 100,
        end: 200,
    });
    model.dispatch(Command::WaveEditSetWaveformPeaks(vec![(-10, 10)]));
    model.dispatch(Command::WaveEditSetStretchMode(StretchMode::Pvoc));
    model.dispatch(Command::WaveEditStartRecord);
    model.dispatch(Command::WaveEditSetResampleArmed(true));

    model.dispatch(Command::WaveEditLoadBuffer {
        rack: R1,
        track: T0,
        total_frames: 500,
    });
    let we = model.wave_edit();
    assert_eq!(we.total_frames, 500);
    assert_eq!(we.loop_start, 0);
    assert_eq!(we.loop_end, 500);
    assert!(we.waveform_peaks.is_empty());
    assert_eq!(we.stretch_mode, StretchMode::Off);
    assert!(!we.recording);
    assert!(!we.resample_armed);
}

fn preset_with_plugin_id(plugin_id: Option<&str>, opaque_state: Vec<u8>) -> FxPreset {
    let mut preset = FxPreset::new(
        "Test Preset",
        "CLAP",
        FxDescriptorId::new(0x1000_0042),
        [0.5; FX_PARAM_COUNT],
    );
    if let Some(pid) = plugin_id {
        preset = preset.with_clap_state(pid, opaque_state);
    } else if !opaque_state.is_empty() {
        preset.opaque_state = opaque_state;
    }
    preset
}

#[test]
fn malformed_fx_presets_cannot_apply_or_decode_invalid_clap_state() {
    let mut model = AppModel::new();
    let target = FxSlotTarget::Track {
        rack: R0,
        track: T0,
        slot: 0,
    };
    model.dispatch(Command::AssignFxSlot {
        target,
        descriptor: FxDescriptorId::STOCK_DELAY,
    });

    let invalid_plugins = [
        "".to_owned(),
        "p".repeat(MAX_PRESET_PLUGIN_ID_LEN + 1),
        "bad\0plugin".to_owned(),
    ];
    for pid in invalid_plugins {
        let preset = preset_with_plugin_id(Some(&pid), vec![1, 2, 3]);
        model.dispatch(Command::ApplyFxPreset { target, preset });
        assert!(model.clap_slot(target).is_none());
        assert_eq!(
            model.fx_slot(target).and_then(|s| s.descriptor),
            Some(FxDescriptorId::STOCK_DELAY)
        );
    }

    let oversized = preset_with_plugin_id(
        Some("org.sp16.valid"),
        vec![0u8; MAX_PRESET_OPAQUE_STATE_BYTES + 1],
    );
    model.dispatch(Command::ApplyFxPreset {
        target,
        preset: oversized,
    });
    assert!(model.clap_slot(target).is_none());
    assert_eq!(
        model.fx_slot(target).and_then(|s| s.descriptor),
        Some(FxDescriptorId::STOCK_DELAY)
    );

    let build_cbor = |pid: &str| {
        encode_cbor(&CborValue::Map(vec![
            (
                CborValue::Text("magic".to_owned()),
                CborValue::Text(PRESET_MAGIC.to_owned()),
            ),
            (
                CborValue::Text("version".to_owned()),
                CborValue::Unsigned(PRESET_SCHEMA_VERSION),
            ),
            (
                CborValue::Text("name".to_owned()),
                CborValue::Text("Preset".to_owned()),
            ),
            (
                CborValue::Text("descriptor".to_owned()),
                CborValue::Unsigned(0x1000_0042),
            ),
            (
                CborValue::Text("params".to_owned()),
                CborValue::Array(vec![CborValue::Float64(0.5); FX_PARAM_COUNT]),
            ),
            (
                CborValue::Text("plugin_id".to_owned()),
                CborValue::Text(pid.to_owned()),
            ),
        ]))
    };
    for pid in [
        "",
        "p".repeat(MAX_PRESET_PLUGIN_ID_LEN + 1).as_str(),
        "bad\0plugin",
    ] {
        let Ok(bytes) = build_cbor(pid) else {
            return;
        };
        assert_eq!(
            FxPreset::decode_cbor_bytes(&bytes),
            Err(PresetError::InvalidField("plugin_id"))
        );
    }
    let Ok(valid_bytes) = build_cbor("org.sp16.valid") else {
        return;
    };
    assert!(FxPreset::decode_cbor_bytes(&valid_bytes).is_ok());
}
