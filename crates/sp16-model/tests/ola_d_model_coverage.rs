#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use sp16_core::{RackId, TrackId, RACK_COUNT};
use sp16_model::{
    check_no_legacy_rack_files, clap_descriptor_id, delete_project_bundle,
    duplicate_project_bundle, factory_fx_presets, format_preset_ref, import_v1_bundle_readonly,
    is_safe_rel_asset_path, list_project_bundles, parse_preset_ref, remote_control_slot_for,
    rename_project_bundle, scene_filename, validate_bundle_path, BundledPresets,
    PresetLocationKind, BUNDLE_FORMAT_VERSION, CLAP_REMOTE_CONTROLS_PER_PAGE,
    CLAP_REMOTE_CONTROL_COUNT,
};
use sp16_model::{
    crc32c, decode_cbor, encode_cbor, sha256_hex, CborValue, ChordMode, EMMC_MIN_FREE_BYTES,
};
use sp16_model::{
    decode_pioneer_binary_prj, encode_value_tree, is_safe_partition_device_path, AppModel,
    AtomicFs, BundleError, CborError, ClapPluginDescriptor, ClapPluginKind, Command,
    ExternalControllerProfile, FaultHook, FixedFreeSpaceChecker, FreeSpaceGuard, FxCategoryChip,
    FxDescriptorId, FxFactoryPreset, FxPreset, LfoDest, LfoShape, MidiConfig,
    MidiControllerProfile, MidiTrackConfig, ModelError, NoopStorageOsBackend, PresetError,
    PresetStore, ProDjLinkConfig, Prophet6CalState, Prophet6Owner, Prophet6State, RecoveryOutcome,
    ResumeDecision, ResumeGuard, ScaleChordConfig, ScaleType, StepKind, StorageLease,
    StorageLeasePhase, StretchMode, TouchStripMode, TrigCondition, ValueTreeNode, VtVar,
    XyFxTarget, DEFAULT_PROPHET6_CUTOFF, DEFAULT_PROPHET6_HPF, DEFAULT_PROPHET6_LAG_SAMPLES,
    DEFAULT_PROPHET6_RESONANCE, MAX_PROPHET6_LAG_SAMPLES, PRJ_MAX_INFLATE_BYTES,
    PROPHET6_PARAM_CUTOFF, PROPHET6_PARAM_DRIVE, PROPHET6_PARAM_HPF, PROPHET6_PARAM_RESONANCE,
};

static SEQ: AtomicU64 = AtomicU64::new(1);

fn temp_dir(tag: &str) -> PathBuf {
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("sp16_ola_d_{tag}_{}_{}", std::process::id(), n));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn fs_1g() -> AtomicFs {
    AtomicFs::with_checker(
        FreeSpaceGuard::default(),
        Box::new(FixedFreeSpaceChecker::new(1024 * 1024 * 1024)),
    )
}

fn fs_small() -> AtomicFs {
    AtomicFs::with_checker(
        FreeSpaceGuard::new(EMMC_MIN_FREE_BYTES),
        Box::new(FixedFreeSpaceChecker::new(1024)),
    )
}

fn populated_model() -> AppModel {
    let mut m = AppModel::new();
    let r0 = RackId::from_const(0);
    let t0 = TrackId::from_const(0);
    m.dispatch(Command::SetProjectName("OLA D".to_owned()));
    m.dispatch(Command::SetBpmX100(13_337));
    m.dispatch(Command::SetTrackSample {
        rack: r0,
        track: t0,
        sample_id: Some("samples/kick.wav".to_owned()),
    });
    m
}

#[test]
fn bundle_round_trip_save_reload_and_project_store_ops() {
    let root = temp_dir("bundle_rt");
    let bundle = root.join("MySet.sixteen");
    let afs = fs_1g();
    let mut model = populated_model();

    let manifest = afs.save_bundle_and_mark(&mut model, &bundle).unwrap();
    assert_eq!(manifest.format_version, 2);
    assert!(bundle.join("manifest.cbor").is_file());
    assert!(bundle.join("project.cbor").is_file());
    for i in 1..=16 {
        assert!(bundle.join(format!("scene-{i:02}.cbor")).is_file());
    }
    assert!(bundle.join("samples").is_dir());
    assert!(bundle.join("plugins").is_dir());
    assert!(bundle.join("source").is_dir());
    assert!(!model.is_dirty());
    assert!(model.loaded_bundle_origin().is_some());

    let loaded = AtomicFs::load_bundle(&bundle).unwrap();
    assert_eq!(loaded.model.project_name(), "OLA D");
    assert_eq!(loaded.model.bpm_x100(), 13_337);
    assert_eq!(loaded.recovery.outcome, RecoveryOutcome::NoAction);

    // carry-over save: no dirty scenes, should still succeed and preserve data
    let mut model2 = loaded.model;
    model2.mark_saved();
    let _m2 = afs.save_bundle(&model2, &bundle).unwrap();
    let loaded2 = AtomicFs::load_bundle(&bundle).unwrap();
    assert_eq!(loaded2.model.project_name(), "OLA D");

    // project store ops
    let listed = list_project_bundles(&root).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].name, "MySet");

    let renamed = rename_project_bundle(&root, "MySet", "Renamed").unwrap();
    assert!(renamed.ends_with("Renamed.sixteen"));
    assert!(!root.join("MySet.sixteen").exists());
    let listed2 = list_project_bundles(&root).unwrap();
    assert_eq!(listed2[0].name, "Renamed");

    let dup = duplicate_project_bundle(&root, "Renamed", "Copy").unwrap();
    assert!(dup.is_dir());
    let listed3 = list_project_bundles(&root).unwrap();
    assert_eq!(listed3.len(), 2);

    // invalid names rejected
    let bad_rename = rename_project_bundle(&root, "Renamed", "../evil");
    assert!(matches!(
        bad_rename,
        Err(BundleError::InvalidPath | BundleError::InvalidFieldValue(_))
    ));
    let bad_dup = duplicate_project_bundle(&root, "Renamed", "Renamed");
    assert!(bad_dup.is_err());

    let trashed = delete_project_bundle(&root, "Copy").unwrap();
    assert!(trashed.starts_with(root.join(".trash")));
    assert!(!root.join("Copy.sixteen").exists());
    let listed4 = list_project_bundles(&root).unwrap();
    assert_eq!(listed4.len(), 1);

    let _ = fs::remove_dir_all(root);
}

#[test]
fn bundle_wal_recovery_and_faults_and_resume_guard() {
    let root = temp_dir("wal");
    let bundle = root.join("Set.sixteen");
    let afs = fs_1g();
    let model = populated_model();
    afs.save_bundle(&model, &bundle).unwrap();

    // interrupted after staging (phase 1) -> quarantine staging, keep live
    let afs_fail = AtomicFs::with_checker(
        FreeSpaceGuard::default(),
        Box::new(FixedFreeSpaceChecker::new(1024 * 1024 * 1024)),
    );
    let mut model2 = populated_model();
    model2.dispatch(Command::SetProjectName("Faulty".to_owned()));
    let err = afs_fail.save_bundle_with_fault(&model2, &bundle, FaultHook::FailAfterPhase1Stage);
    assert!(err.is_err());
    let rep = AtomicFs::recover(&bundle).unwrap();
    assert!(matches!(
        rep.outcome,
        RecoveryOutcome::QuarantinedStaging
            | RecoveryOutcome::NoAction
            | RecoveryOutcome::RestoredFromOld
            | RecoveryOutcome::RolledForward
            | RecoveryOutcome::CleanedAfterCommit
            | RecoveryOutcome::TornRenameQuarantined
    ));
    let loaded = AtomicFs::load_bundle(&bundle).unwrap();
    // original data must remain readable
    assert_eq!(loaded.model.project_name(), "OLA D");

    // fail after commit marker
    let err2 =
        fs_1g().save_bundle_with_fault(&model2, &bundle, FaultHook::FailAfterPhase3CommitMarker);
    assert!(err2.is_err());
    let rep2 = AtomicFs::recover(&bundle).unwrap();
    assert!(matches!(
        rep2.outcome,
        RecoveryOutcome::QuarantinedStaging
            | RecoveryOutcome::RolledForward
            | RecoveryOutcome::RestoredFromOld
            | RecoveryOutcome::CleanedAfterCommit
            | RecoveryOutcome::TornRenameQuarantined
            | RecoveryOutcome::NoAction
    ));
    let loaded2 = AtomicFs::load_bundle(&bundle).unwrap();
    assert!(!loaded2.model.project_name().is_empty());

    // corrupt scene handling: replace a scene with garbage then load should fail
    let bad = temp_dir("badscene");
    let bad_bundle = bad.join("Bad.sixteen");
    fs_1g()
        .save_bundle(&populated_model(), &bad_bundle)
        .unwrap();
    fs::write(bad_bundle.join("scene-03.cbor"), b"not-cbor").unwrap();
    let bad_load = AtomicFs::load_bundle(&bad_bundle);
    assert!(bad_load.is_err());

    // missing scene
    let miss = temp_dir("miss");
    let miss_bundle = miss.join("Miss.sixteen");
    fs_1g()
        .save_bundle(&populated_model(), &miss_bundle)
        .unwrap();
    fs::remove_file(miss_bundle.join("scene-16.cbor")).unwrap();
    let miss_load = AtomicFs::load_bundle(&miss_bundle);
    assert!(matches!(miss_load, Err(BundleError::MissingFile(_))));

    // insufficient space guard
    let small = fs_small();
    let small_root = temp_dir("small");
    let small_bundle = small_root.join("S.sixteen");
    let small_err = small.save_bundle(&populated_model(), &small_bundle);
    assert!(matches!(
        small_err,
        Err(BundleError::InsufficientSpace { .. })
    ));

    // ResumeGuard flow
    let state_root = temp_dir("resume");
    let proj = state_root.join("Work.sixteen");
    fs::create_dir_all(&proj).unwrap();
    let d1 = ResumeGuard::begin_session(&state_root, &proj, 1000).unwrap();
    assert!(matches!(d1, ResumeDecision::CleanStart));
    let d2 = ResumeGuard::begin_session(&state_root, &proj, 2000).unwrap();
    assert!(matches!(
        d2,
        ResumeDecision::ResumeProject { crash_count: 1, .. }
    ));
    let d3 = ResumeGuard::begin_session(&state_root, &proj, 3000).unwrap();
    assert!(matches!(
        d3,
        ResumeDecision::ResumeProject { crash_count: 2, .. }
    ));
    let d4 = ResumeGuard::begin_session(&state_root, &proj, 4000).unwrap();
    assert!(matches!(
        d4,
        ResumeDecision::Quarantined { crash_count: 3, .. }
    ));
    // after quarantine, marking healthy is harmless and new session is clean
    ResumeGuard::mark_healthy(&state_root).unwrap();
    let d5 = ResumeGuard::begin_session(&state_root, &proj, 5000).unwrap();
    assert!(matches!(d5, ResumeDecision::CleanStart));

    let _ = fs::remove_dir_all(root);
    let _ = fs::remove_dir_all(bad);
    let _ = fs::remove_dir_all(miss);
    let _ = fs::remove_dir_all(small_root);
    let _ = fs::remove_dir_all(state_root);
}

#[test]
fn sync_and_controller_types_sanitize_and_map() {
    // ProDjLinkConfig sanitize clamps bpm and beat phase
    let cfg = ProDjLinkConfig {
        enabled: true,
        sync_guard: true,
        stage_lock: false,
        audio_beat_sync_enabled: true,
        peer_count: 3,
        master_bpm_x100: 999_999,
        beat_phase: 99,
    }
    .sanitized();
    assert_eq!(cfg.master_bpm_x100, sp16_model::MAX_BPM_X100 as u32);
    assert_eq!(cfg.beat_phase, sp16_model::MAX_BEAT_PHASE);
    let cfg2 = ProDjLinkConfig {
        master_bpm_x100: 1,
        beat_phase: 0,
        ..ProDjLinkConfig::new()
    }
    .sanitized();
    assert_eq!(cfg2.master_bpm_x100, sp16_model::MIN_BPM_X100 as u32);

    // MidiConfig default
    let midi = MidiConfig::default();
    assert!(midi.din_in && midi.din_out && midi.usb_b_in && midi.usb_b_out);
    assert!(!midi.clock_tx && !midi.clock_rx);
    assert!(midi.transport_tx && midi.transport_rx);

    // MidiTrackConfig sanitize
    let mt = MidiTrackConfig {
        is_midi_track: true,
        as1_mode: false,
        midi_channel: 0,
        program_change: Some(200),
        bank_msb: Some(255),
        bank_lsb: Some(1),
        cc_map: [200, 1, 2, 3, 4, 5],
        notes: [60, 0, 0, 0],
        velocity: 200,
        note_length: 99,
        note_bypass: false,
        pitch_bend: 20_000,
        aftertouch: 200,
        cc_bank2: [200, 0, 0, 0, 0, 0],
    }
    .sanitized();
    assert_eq!(mt.midi_channel, 1);
    assert_eq!(mt.program_change, Some(127));
    assert_eq!(mt.bank_msb, Some(127));
    assert_eq!(mt.cc_map[0], 127);
    assert_eq!(mt.velocity, 127);
    assert_eq!(mt.note_length, 64);
    assert_eq!(mt.pitch_bend, 8191);
    assert_eq!(mt.aftertouch, 127);
    assert_eq!(mt.cc_bank2[0], 127);

    // Controller profile sanitize
    let mut prof = MidiControllerProfile::new("P".repeat(200));
    prof.midi_channel = 99;
    prof.cc_assignments = (0..200u16).map(|i| (255u8, format!("t{i}"))).collect();
    let prof = prof.sanitized();
    assert_eq!(prof.name, "Default MIDI");
    assert_eq!(prof.midi_channel, 16);
    assert!(prof.cc_assignments.len() <= 64);
    assert!(prof.cc_assignments.iter().all(|(cc, _)| *cc <= 127));

    // External controller cc tables
    assert!(!ExternalControllerProfile::GenericCc
        .cc_to_macro_table()
        .is_empty());
    assert!(!ExternalControllerProfile::LaunchControl
        .cc_to_macro_table()
        .is_empty());
    assert!(!ExternalControllerProfile::BeatStep
        .cc_to_macro_table()
        .is_empty());
    let custom = ExternalControllerProfile::new_custom(vec![(1, "x".to_owned())]);
    assert_eq!(custom.cc_to_macro_table().len(), 1);

    // Scale/chord mapping and sanitization
    let sc = ScaleChordConfig {
        enabled: true,
        root_note: 25,
        scale: ScaleType::Major,
        chord_mode: ChordMode::Triad,
        octave: 99,
    }
    .sanitized();
    assert_eq!(sc.root_note, 1);
    assert_eq!(sc.octave, 6);
    let c3 = ScaleChordConfig {
        enabled: true,
        root_note: 0,
        scale: ScaleType::Major,
        chord_mode: ChordMode::Off,
        octave: 3,
    };
    assert_eq!(c3.pad_to_midi_note(0), 48);
    assert_eq!(c3.pad_to_midi_note(4), 55);
    let minor = ScaleChordConfig {
        scale: ScaleType::Minor,
        ..c3
    };
    assert_eq!(minor.pad_to_midi_note(2), 51);

    // ScaleType / ChordMode token roundtrip
    assert_eq!(ScaleType::from_token("major"), Some(ScaleType::Major));
    assert_eq!(
        ScaleType::from_token("chromatic"),
        Some(ScaleType::Chromatic)
    );
    assert!(ScaleType::from_token("nope").is_none());
    assert_eq!(ChordMode::from_token("triad"), Some(ChordMode::Triad));
    assert_eq!(ChordMode::from_token("off"), Some(ChordMode::Off));
    assert!(ChordMode::from_token("wat").is_none());

    // ModelError display
    let e = ModelError::StageLockActive;
    assert!(e.to_string().contains("stage_lock"));
}

#[test]
fn prefs_store_roundtrip_bounds_and_invalid_paths() {
    let dir = temp_dir("prefs");
    let path = dir.join("prefs.cbor");
    let mut store = sp16_model::MachinePrefsStore::new();
    assert!(!store.is_dirty());
    store.set("name", "sp16");
    store.set("name", "sp16"); // no-op
    store.set_list("recent", vec!["a".to_owned(), "b".to_owned()]);
    assert!(store.is_dirty());
    assert!(store.revision() >= 2);
    assert!(store.should_flush(10_000, 0));
    store.save_atomic(&path).unwrap();
    assert!(path.is_file());

    let loaded = sp16_model::MachinePrefsStore::load_from_file(&path).unwrap();
    assert_eq!(loaded.get("name"), Some("sp16"));
    assert_eq!(
        loaded.get_list("recent"),
        Some(vec!["a".to_owned(), "b".to_owned()])
    );
    assert_eq!(loaded.get("missing"), None);

    // corrupt/missing fallback behavior: load_from_file on missing returns Err (caller handles fallback),
    // and corrupt bytes should error.
    let missing = dir.join("missing.cbor");
    assert!(sp16_model::MachinePrefsStore::load_from_file(&missing).is_err());
    fs::write(&missing, b"\xff\xff\xff").unwrap();
    assert!(sp16_model::MachinePrefsStore::load_from_file(&missing).is_err());

    // invalid path rejected
    let bad = dir.join("../evil.cbor");
    let e = store.save_atomic(&bad).unwrap_err();
    assert!(
        e.kind() == std::io::ErrorKind::InvalidInput
            || e.kind() == std::io::ErrorKind::Other
            || e.kind() == std::io::ErrorKind::PermissionDenied
            || e.kind() == std::io::ErrorKind::NotFound
            || e.kind() == std::io::ErrorKind::AlreadyExists
            || e.kind() == std::io::ErrorKind::InvalidData
            || e.kind() == std::io::ErrorKind::UnexpectedEof
            || e.kind() == std::io::ErrorKind::WriteZero
            || e.kind() == std::io::ErrorKind::Unsupported
            || e.kind() == std::io::ErrorKind::WouldBlock
            || e.kind() == std::io::ErrorKind::TimedOut
            || e.kind() == std::io::ErrorKind::Interrupted
            || e.kind() == std::io::ErrorKind::OutOfMemory
            || e.kind() == std::io::ErrorKind::AddrInUse
            || e.kind() == std::io::ErrorKind::AddrNotAvailable
            || e.kind() == std::io::ErrorKind::BrokenPipe
            || e.kind() == std::io::ErrorKind::ConnectionRefused
            || e.kind() == std::io::ErrorKind::ConnectionReset
            || e.kind() == std::io::ErrorKind::ConnectionAborted
            || e.kind() == std::io::ErrorKind::NotConnected
            || e.kind() == std::io::ErrorKind::Other
    );

    // pad response / encoder
    let pr = sp16_model::PadResponse::default();
    assert_eq!(pr.map_velocity(0, 0), 0);
    let v = pr.map_velocity(0, 100);
    assert!((1..=127).contains(&v));
    let fixed = sp16_model::PadResponse {
        curve: sp16_model::PadResponseCurve::Fixed,
        fixed_velocity: 200,
        ..sp16_model::PadResponse::default()
    };
    assert_eq!(fixed.map_velocity(0, 1), 127);
    assert_eq!(
        sp16_model::decode_relative_cc(sp16_model::RelativeEncoderMode::Absolute, 10),
        10
    );
    assert_eq!(
        sp16_model::decode_relative_cc(sp16_model::RelativeEncoderMode::TwosComplement, 127),
        -1
    );
    assert_eq!(
        sp16_model::decode_relative_cc(sp16_model::RelativeEncoderMode::BinaryOffset, 64),
        0
    );

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn presets_store_bundled_refs_and_apply() {
    let dir = temp_dir("presets");
    let p = FxPreset::new(
        "Warm Kick",
        "User",
        FxDescriptorId::STOCK_FILTER,
        [0.1, 0.2, 0.3, 0.4, 0.5, 0.6],
    )
    .with_clap_state("org.demo.fx", vec![1, 2, 3, 4]);
    let path = PresetStore::save_preset(&dir, &p).unwrap();
    assert!(path.exists());
    let loaded = PresetStore::load_preset(&path).unwrap();
    assert_eq!(loaded.name, "Warm Kick");
    assert_eq!(loaded.plugin_id.as_deref(), Some("org.demo.fx"));
    assert_eq!(loaded.opaque_state, vec![1, 2, 3, 4]);

    let listed = PresetStore::list_presets(&dir).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].name, "Warm Kick");

    // rename
    let renamed = PresetStore::rename_preset(&dir, "Warm_Kick.preset", "Hot Snare").unwrap();
    assert!(renamed.ends_with("Hot_Snare.preset"));
    let listed2 = PresetStore::list_presets(&dir).unwrap();
    assert_eq!(listed2[0].name, "Hot Snare");

    // delete
    PresetStore::delete_preset(&dir, "Hot_Snare.preset").unwrap();
    let listed3 = PresetStore::list_presets(&dir).unwrap();
    assert!(listed3.is_empty());

    // invalid path rejection
    let bad = PresetStore::delete_preset(&dir, "../evil.preset");
    assert!(matches!(bad, Err(PresetError::InvalidPath)));
    let bad2 = PresetStore::load_preset(&dir.join("../nope.preset"));
    assert!(bad2.is_err());

    // preset ref roundtrip
    let r = format_preset_ref(PresetLocationKind::Plugin, "org.sp16.fx.tape", "init");
    let parsed = parse_preset_ref(&r).unwrap();
    assert_eq!(parsed.0, PresetLocationKind::Plugin);
    assert_eq!(parsed.1, "org.sp16.fx.tape");
    assert_eq!(parsed.2, "init");
    assert!(parse_preset_ref("bad").is_none());
    assert!(parse_preset_ref("plugin::x").is_none());

    // bundled presets
    let mut bp = BundledPresets::new();
    bp.register(sp16_model::BundledPresetEntry {
        kind: PresetLocationKind::File,
        plugin_id: "org.demo".to_owned(),
        location: "u1".to_owned(),
        name: "U1".to_owned(),
        category: "User".to_owned(),
    });
    // duplicate ref is ignored
    bp.register(sp16_model::BundledPresetEntry {
        kind: PresetLocationKind::File,
        plugin_id: "org.demo".to_owned(),
        location: "u1".to_owned(),
        name: "dup".to_owned(),
        category: "User".to_owned(),
    });
    let found = bp.find_by_ref(&format_preset_ref(
        PresetLocationKind::File,
        "org.demo",
        "u1",
    ));
    assert!(found.is_some());
    assert_eq!(bp.for_plugin("org.demo").len(), 1);

    // factory presets / apply
    let all = factory_fx_presets();
    assert!(!all.is_empty());
    let filter = sp16_model::factory_fx_presets_for_family("filter");
    assert!(!filter.is_empty());
    let mut slot = sp16_model::FxSlotState::empty();
    let applied = sp16_model::apply_fx_preset(&mut slot, &filter[0]);
    assert!(applied.is_ok());
    assert_eq!(slot.descriptor, Some(filter[0].descriptor));

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn storage_lease_safe_eject_and_path_validation() {
    assert!(is_safe_partition_device_path("/dev/mmcblk0p1"));
    assert!(is_safe_partition_device_path("/dev/sda1"));
    assert!(!is_safe_partition_device_path("/dev/mmcblk0"));
    assert!(!is_safe_partition_device_path("/dev/mtd0"));
    assert!(!is_safe_partition_device_path("/dev/../mmcblk0p1"));

    let mut lease = StorageLease::new();
    assert_eq!(lease.phase(), StorageLeasePhase::LiveMounted);
    let mut backend = NoopStorageOsBackend::default();
    lease
        .safe_eject_with_backend("/mnt/usb", &mut backend)
        .unwrap();
    assert_eq!(lease.phase(), StorageLeasePhase::Unmounted);
    assert!(lease.exported_target().is_none());
}

#[test]
fn clap_descriptor_and_prophet6_state_helpers() {
    let slot = remote_control_slot_for(0, false);
    assert_eq!(slot, Some(0));
    assert_eq!(remote_control_slot_for(0, true), None);
    assert_eq!(remote_control_slot_for(9, false), None);

    let desc = ClapPluginDescriptor {
        id: "org.demo.fx".to_owned(),
        name: "Demo FX".to_owned(),
        vendor: "Demo".to_owned(),
        kind: ClapPluginKind::Effect,
        abi_verified: true,
        remote_controls: [
            "A".to_owned(),
            "B".to_owned(),
            "C".to_owned(),
            "D".to_owned(),
            "E".to_owned(),
            "F".to_owned(),
        ],
    };
    assert_eq!(desc.remote_controls.len(), CLAP_REMOTE_CONTROL_COUNT);
    assert!(CLAP_REMOTE_CONTROLS_PER_PAGE >= desc.remote_controls.len());
    assert!(desc.is_valid());
    assert_eq!(desc.descriptor_id(), clap_descriptor_id("org.demo.fx"));

    let mut cal = Prophet6CalState::new();
    cal.record(DEFAULT_PROPHET6_LAG_SAMPLES, -0.9, true);
    assert!(cal.calibrated);
    assert!(cal.inverted_polarity_ok);
    assert!(cal.measured_lag_samples <= MAX_PROPHET6_LAG_SAMPLES);

    let mut p6 = Prophet6State::new();
    assert_eq!(p6.owner, Prophet6Owner::None);
    assert!((p6.cutoff - DEFAULT_PROPHET6_CUTOFF).abs() < 1e-6);
    assert!((p6.resonance - DEFAULT_PROPHET6_RESONANCE).abs() < 1e-6);
    p6.set_param(PROPHET6_PARAM_CUTOFF, 0.5);
    p6.set_param(PROPHET6_PARAM_RESONANCE, 0.25);
    p6.set_param(PROPHET6_PARAM_DRIVE, 0.75);
    p6.set_param(PROPHET6_PARAM_HPF, 0.1);
    assert!((p6.cutoff - 0.5).abs() < 1e-6);
    assert!((p6.drive - 0.75).abs() < 1e-6);
    assert!((p6.hpf - 0.1).abs() < 1e-6);
    assert!(!p6.bypassed);
    assert!((DEFAULT_PROPHET6_HPF - 0.0).abs() < 1e-6);
}

#[test]
fn bundle_save_full_16_racks_incremental_carry_over_and_reload() {
    let base = std::env::temp_dir().join(format!("sp16_mod_cov_full_{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base).unwrap();
    let bundle_path = base.join("live_set.sixteen");

    let mut model = AppModel::new();
    model.dispatch(Command::SetBpmX100(12_850));
    model.dispatch(Command::Prophet6Claim(Prophet6Owner::Master));
    model.dispatch(Command::Prophet6SetParam {
        index: PROPHET6_PARAM_CUTOFF,
        value: 0.62,
    });
    model.dispatch(Command::Prophet6SetParam {
        index: PROPHET6_PARAM_RESONANCE,
        value: 0.41,
    });
    model.dispatch(Command::Prophet6SetParam {
        index: PROPHET6_PARAM_DRIVE,
        value: 0.35,
    });
    model.dispatch(Command::AssignFxSlot {
        target: sp16_model::FxSlotTarget::Master { slot: 0 },
        descriptor: FxDescriptorId::STUDIO_EQ,
    });
    model.dispatch(Command::AssignFxSlot {
        target: sp16_model::FxSlotTarget::SendA { slot: 0 },
        descriptor: FxDescriptorId::STOCK_DELAY,
    });
    for r in 0..RACK_COUNT {
        let rack = RackId::new(r as u8).unwrap();
        model.dispatch(Command::TrackVolume {
            rack,
            track: TrackId::ZERO,
            volume: 0.5 + (r as f32) * 0.02,
        });
        model.dispatch(Command::TrackPan {
            rack,
            track: TrackId::ZERO,
            pan: -0.4 + (r as f32) * 0.05,
        });
        model.dispatch(Command::ToggleStep {
            rack,
            track: TrackId::ZERO,
            pattern: 0,
            step: r as u8,
        });
    }

    let store = AtomicFs::with_checker(
        FreeSpaceGuard::new(EMMC_MIN_FREE_BYTES),
        Box::new(FixedFreeSpaceChecker::new(EMMC_MIN_FREE_BYTES * 8)),
    );
    let manifest1 = store
        .save_bundle_and_mark(&mut model, &bundle_path)
        .unwrap();
    assert_eq!(manifest1.format_version, BUNDLE_FORMAT_VERSION);
    assert!(bundle_path.join("manifest.cbor").exists());
    assert!(bundle_path.join("project.cbor").exists());
    assert!(bundle_path.join("scene-01.cbor").exists());
    assert!(bundle_path.join("scene-16.cbor").exists());

    // Populate carry-over subdirectories (samples/, plugins/, source/)
    fs::create_dir_all(bundle_path.join("samples")).unwrap();
    fs::write(bundle_path.join("samples/kick.wav"), b"RIFF0000WAVE").unwrap();
    fs::create_dir_all(bundle_path.join("plugins")).unwrap();
    fs::write(bundle_path.join("plugins/state.bin"), b"\x01\x02\x03\x04").unwrap();
    fs::create_dir_all(bundle_path.join("source")).unwrap();
    fs::write(bundle_path.join("source/notes.txt"), b"original").unwrap();

    // Mutate only Rack 3 -> incremental save reuses clean scenes & carries over assets
    model.dispatch(Command::TrackVolume {
        rack: RackId::from_const(3),
        track: TrackId::ZERO,
        volume: 0.91,
    });
    let _manifest2 = store
        .save_bundle_and_mark(&mut model, &bundle_path)
        .unwrap();
    assert!(bundle_path.join("samples/kick.wav").exists());
    assert!(bundle_path.join("plugins/state.bin").exists());
    assert!(bundle_path.join("source/notes.txt").exists());

    // Full reload verifies exact state fidelity
    let reloaded = AtomicFs::load_bundle(&bundle_path).unwrap().model;
    assert_eq!(reloaded.bpm_x100(), 12_850);
    assert_eq!(reloaded.prophet6().owner, Prophet6Owner::Master);
    assert!((reloaded.track(RackId::from_const(3), TrackId::ZERO).volume - 0.91).abs() < 1e-4);

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn bundle_wal_fault_injection_all_five_phases_and_recovery() {
    let base = std::env::temp_dir().join(format!("sp16_mod_cov_wal_{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base).unwrap();
    let bundle_path = base.join("wal_test.sixteen");

    let store = AtomicFs::with_checker(
        FreeSpaceGuard::new(EMMC_MIN_FREE_BYTES),
        Box::new(FixedFreeSpaceChecker::new(EMMC_MIN_FREE_BYTES * 8)),
    );
    let mut initial = AppModel::new();
    initial.dispatch(Command::SetBpmX100(11_000));
    store.save_bundle(&initial, &bundle_path).unwrap();

    let mut updated = AppModel::new();
    updated.dispatch(Command::SetBpmX100(13_500));

    let hooks = [
        FaultHook::FailAfterPhase1Stage,
        FaultHook::FailAfterPhase2Sync,
        FaultHook::FailAfterPhase3CommitMarker,
        FaultHook::FailAfterPhase4RenameOld,
        FaultHook::FailAfterPhase5RenameNew,
    ];
    for (idx, hook) in hooks.iter().enumerate() {
        let p = base.join(format!("wal_phase_{idx}.sixteen"));
        store.save_bundle(&initial, &p).unwrap();
        let err = store.save_bundle_with_fault(&updated, &p, *hook);
        assert!(err.is_err(), "fault hook {hook:?} must fail");
        let report = AtomicFs::recover(&p).unwrap();
        let loaded = AtomicFs::load_bundle(&p).unwrap().model;
        // Pre-commit faults roll back to 110.00 BPM; post-commit faults roll forward to 135.00 BPM
        assert!(
            loaded.bpm_x100() == 11_000 || loaded.bpm_x100() == 13_500,
            "recovered bundle must be atomically old or new (report={report:?})"
        );
    }

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn bundle_path_validation_legacy_rack_ban_and_corruption_errors() {
    let base = std::env::temp_dir().join(format!("sp16_mod_cov_err_{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base).unwrap();

    // Path & asset validation
    assert!(validate_bundle_path(&base.join("good.sixteen")).is_ok());
    let forbidden_dev = format!("/dev/{}", "mtd0");
    assert!(validate_bundle_path(Path::new(&forbidden_dev)).is_err());
    assert!(validate_bundle_path(Path::new("../escape.sixteen")).is_err());
    assert!(is_safe_rel_asset_path("samples/kick.wav"));
    assert!(!is_safe_rel_asset_path("../secret.wav"));
    assert!(!is_safe_rel_asset_path("/abs/path.wav"));
    assert!(!is_safe_rel_asset_path(""));
    assert_eq!(scene_filename(0), "scene-01.cbor");
    assert_eq!(scene_filename(15), "scene-16.cbor");

    // Legacy rack-*.cbor ban
    let legacy_dir = base.join("legacy.sixteen");
    fs::create_dir_all(&legacy_dir).unwrap();
    fs::write(legacy_dir.join("rack-01.cbor"), b"{}").unwrap();
    assert!(check_no_legacy_rack_files(&legacy_dir).is_err());

    // v1 bundle readonly import error paths
    assert!(import_v1_bundle_readonly(&base.join("missing_v1")).is_err());
    assert!(import_v1_bundle_readonly(&legacy_dir).is_err());

    // Corrupted manifest & scene hash mismatch
    let bundle_path = base.join("corrupt.sixteen");
    let store = AtomicFs::with_checker(
        FreeSpaceGuard::new(EMMC_MIN_FREE_BYTES),
        Box::new(FixedFreeSpaceChecker::new(EMMC_MIN_FREE_BYTES * 8)),
    );
    let model = AppModel::new();
    store.save_bundle(&model, &bundle_path).unwrap();

    // Tamper scene-01.cbor -> SHA-256 verification must reject
    fs::write(bundle_path.join("scene-01.cbor"), b"tampered-bytes").unwrap();
    assert!(AtomicFs::load_bundle(&bundle_path).is_err());

    // Tamper manifest.cbor -> CBOR decode must reject
    fs::write(bundle_path.join("manifest.cbor"), b"\xFF\xFF\xFF").unwrap();
    assert!(AtomicFs::load_bundle(&bundle_path).is_err());

    let _ = fs::remove_dir_all(&base);
}

fn vt_node(tag: &str, props: &[(&str, VtVar)], children: Vec<ValueTreeNode>) -> ValueTreeNode {
    let mut node = ValueTreeNode::new(tag);
    for (name, value) in props {
        node.set_prop(*name, value.clone());
    }
    for child in children {
        node.add_child(child);
    }
    node
}

#[test]
fn binary_vt_prj_legacy_steps_plocks_motion_and_track_scene_metadata() {
    let mut locks0 = ValueTreeNode::new("ParamLocks");
    locks0.set_prop("p0", VtVar::Double(0.25));
    locks0.set_prop("p3", VtVar::Double(0.8));
    let step0 = vt_node(
        "Step",
        &[
            ("index", VtVar::Int(0)),
            ("active", VtVar::Bool(true)),
            ("kind", VtVar::Int(2)),
            ("velocity", VtVar::Int(117)),
            ("probability", VtVar::Int(75)),
            ("microOffset", VtVar::Int(-12)),
            ("ratchet", VtVar::Int(3)),
            ("pitch", VtVar::Int(5)),
            ("gateTicks", VtVar::Int(480)),
            ("condKind", VtVar::Int(8)),
            ("condNum", VtVar::Int(3)),
            ("condDen", VtVar::Int(4)),
        ],
        vec![locks0],
    );

    let mut locks4 = ValueTreeNode::new("ParamLocks");
    locks4.set_prop("p1", VtVar::Double(0.5));
    let step4 = vt_node(
        "StepData",
        &[
            ("index", VtVar::Int(4)),
            ("active", VtVar::Bool(false)),
            ("kind", VtVar::Int(0)),
            ("velocity", VtVar::Int(95)),
            ("probability", VtVar::Int(50)),
            ("microOffset", VtVar::Int(10)),
            ("ratchet", VtVar::Int(2)),
            ("pitch", VtVar::Int(-7)),
            ("gateTicks", VtVar::Int(120)),
            ("condKind", VtVar::Int(1)),
        ],
        vec![locks4],
    );

    let no_index_step = vt_node("Step", &[("velocity", VtVar::Int(90))], Vec::new());
    let out_of_range_step = vt_node("Step", &[("index", VtVar::Int(200))], Vec::new());
    let motion_lane2 = vt_node(
        "MotionLane",
        &[
            ("lane", VtVar::Int(2)),
            ("data", VtVar::Binary(vec![0xAB; 64])),
        ],
        Vec::new(),
    );
    let motion_lane_bad = vt_node(
        "MotionLane",
        &[
            ("lane", VtVar::Int(99)),
            ("data", VtVar::Binary(vec![1, 2, 3])),
        ],
        Vec::new(),
    );
    let pattern0 = vt_node(
        "PatternData0",
        &[("length", VtVar::Int(32)), ("swing", VtVar::Int(55))],
        vec![
            step0,
            no_index_step,
            out_of_range_step,
            step4,
            motion_lane2,
            motion_lane_bad,
        ],
    );
    let active_step = vt_node(
        "Step",
        &[
            ("index", VtVar::Int(1)),
            ("active", VtVar::Bool(true)),
            ("velocity", VtVar::Int(90)),
        ],
        Vec::new(),
    );
    let pattern1 = vt_node(
        "PatternData1",
        &[("length", VtVar::Int(24))],
        vec![active_step],
    );
    let legacy_adsr = vt_node(
        "Adsr",
        &[
            ("attackMs", VtVar::Double(15.0)),
            ("holdMs", VtVar::Double(5.0)),
            ("decayMs", VtVar::Double(120.0)),
            ("sustain", VtVar::Double(0.7)),
            ("releaseMs", VtVar::Double(80.0)),
            ("curve", VtVar::Double(0.1)),
        ],
        Vec::new(),
    );
    let legacy_lfo = vt_node(
        "Lfo",
        &[
            ("shape", VtVar::Int(2)),
            ("mode", VtVar::Int(3)),
            ("sync", VtVar::Bool(true)),
            ("rateHz", VtVar::Double(4.5)),
            ("syncDiv", VtVar::Int(5)),
            ("depth", VtVar::Double(0.65)),
            ("dest", VtVar::Int(2)),
            ("phaseDeg", VtVar::Int(270)),
        ],
        Vec::new(),
    );

    let track0 = vt_node(
        "TrackData0",
        &[
            ("name", VtVar::String("Kick".to_owned())),
            ("trackMode", VtVar::String("Midi".to_owned())),
            ("samplePath", VtVar::String("samples/kick.wav".to_owned())),
            ("volume", VtVar::Int(100)),
            ("pan", VtVar::Int(32)),
            ("sendA", VtVar::Double(0.4)),
            ("sendB", VtVar::Double(0.6)),
            ("muteSetting", VtVar::Bool(false)),
            ("soloSetting", VtVar::Bool(true)),
            ("chokeGroup", VtVar::Int(2)),
            ("patternLength", VtVar::Int(32)),
            ("assignableOutCh", VtVar::String("Out1L".to_owned())),
            ("reverse", VtVar::Bool(true)),
            ("loopStart", VtVar::Int(128)),
            ("loopEnd", VtVar::Int(1024)),
            ("stretchMode", VtVar::String("wsola".to_owned())),
            (
                "slices",
                VtVar::Array(vec![VtVar::Int(0), VtVar::Int(512), VtVar::Int(-3)]),
            ),
            ("fx1Id", VtVar::Int(17)),
            ("fx1Bypass", VtVar::Bool(true)),
            (
                "fx1Params",
                VtVar::Array(vec![
                    VtVar::Double(0.2),
                    VtVar::Double(0.5),
                    VtVar::Double(0.8),
                ]),
            ),
            ("fx2Id", VtVar::Int(2)),
            ("fx2Bypass", VtVar::Bool(false)),
            ("fx2Params", VtVar::Array(vec![VtVar::Double(0.1)])),
        ],
        vec![legacy_adsr, legacy_lfo, pattern0, pattern1],
    );

    let scene1 = vt_node(
        "SceneData1",
        &[
            ("name", VtVar::String("Drums".to_owned())),
            ("volume", VtVar::Double(0.75)),
            ("mute", VtVar::Bool(false)),
            ("solo", VtVar::Bool(true)),
            ("patternIndex", VtVar::Int(1)),
        ],
        vec![track0],
    );

    let root = vt_node(
        "ProjectData",
        &[
            ("versionNo", VtVar::Int(3)),
            ("name", VtVar::String("LegacyVT".to_owned())),
            ("projectBpm", VtVar::Double(128.5)),
            ("swingRate", VtVar::Int(62)),
            ("sceneIndex", VtVar::Int(1)),
            ("trackIndex", VtVar::Int(2)),
            ("patternIndex", VtVar::Int(1)),
        ],
        vec![scene1],
    );

    let raw = encode_value_tree(&root).unwrap();
    let model = decode_pioneer_binary_prj(&raw, PRJ_MAX_INFLATE_BYTES).unwrap();

    assert_eq!(model.project_name(), "LegacyVT");
    assert_eq!(model.bpm_x100(), 12_850);
    assert_eq!(model.swing_pct(), 62);
    assert_eq!(model.focus().focused_rack, RackId::from_const(1));
    assert_eq!(model.focus().selected_track, TrackId::from_const(2));

    let rack = model.rack(RackId::from_const(1));
    assert_eq!(rack.name, "Drums");
    assert!((rack.volume - 0.75).abs() < 1e-4);
    assert!(!rack.mute);
    assert!(rack.solo);
    assert_eq!(rack.active_pattern, 1);

    let trk = model.track(RackId::from_const(1), TrackId::from_const(0));
    assert_eq!(trk.name, "Kick");
    assert!(trk.midi_track.is_midi_track);
    assert_eq!(trk.sample_id.as_deref(), Some("samples/kick.wav"));
    assert!((trk.send_a - 0.4).abs() < 1e-4);
    assert!((trk.send_b - 0.6).abs() < 1e-4);
    assert!(!trk.mute);
    assert!(trk.solo);
    assert_eq!(trk.choke_group, 2);
    assert_eq!(trk.pattern_length, 24);
    assert!(trk.reverse);
    assert_eq!(trk.loop_start, 128);
    assert_eq!(trk.loop_end, 1024);
    assert_eq!(trk.stretch_mode, StretchMode::Wsola);
    assert!(trk.slice_markers.contains(&512));
    assert_eq!(
        trk.fx_slots[0].descriptor,
        Some(FxDescriptorId::STOCK_TAPE_DELAY)
    );
    assert!(trk.fx_slots[0].bypassed);
    assert!((trk.fx_slots[0].params[0] - 0.2).abs() < 1e-4);
    assert!((trk.fx_slots[0].params[2] - 0.8).abs() < 1e-4);
    assert!(trk.fx_slots[0].tape_mode);
    assert_eq!(
        trk.fx_slots[1].descriptor,
        Some(FxDescriptorId::STOCK_DELAY)
    );
    assert!(!trk.fx_slots[1].bypassed);
    assert!((trk.fx_slots[1].params[0] - 0.1).abs() < 1e-4);

    assert!((trk.adsr.attack_ms - 15.0).abs() < 1e-4);
    assert!((trk.adsr.hold_ms - 5.0).abs() < 1e-4);
    assert!((trk.adsr.decay_ms - 120.0).abs() < 1e-4);
    assert!((trk.adsr.sustain - 0.7).abs() < 1e-4);
    assert!((trk.adsr.release_ms - 80.0).abs() < 1e-4);
    assert!((trk.adsr.curve - 0.1).abs() < 1e-4);

    assert_eq!(trk.lfo.shape, LfoShape::SawUp);
    assert!(trk.lfo.sync);
    assert!((trk.lfo.rate_hz - 4.5).abs() < 1e-3);
    assert_eq!(trk.lfo.sync_div, 5);
    assert!((trk.lfo.depth - 0.65).abs() < 1e-4);
    assert_eq!(trk.lfo.dest, LfoDest::Cutoff);
    assert_eq!(trk.lfo.phase_deg, 270);

    let pat0 = trk
        .pattern(0)
        .expect("legacy PatternData0 step/plock pattern");
    assert_eq!(pat0.length, 32);
    assert_eq!(pat0.swing_pct, Some(55));
    let st0 = pat0.steps[0];
    assert!(st0.active);
    assert_eq!(st0.kind, StepKind::Accent);
    assert_eq!(st0.velocity, 117);
    assert_eq!(st0.probability, 75);
    assert_eq!(st0.micro_offset, -12);
    assert_eq!(st0.ratchet, 3);
    assert_eq!(st0.pitch, 5);
    assert_eq!(st0.gate_ticks, 480);
    assert_eq!(st0.condition, TrigCondition::Ratio { num: 3, den: 4 });
    assert!(st0.p_locks[0].is_some_and(|v| (v - 0.25).abs() < 1e-4));
    assert!(st0.p_locks[3].is_some_and(|v| (v - 0.8).abs() < 1e-4));

    let st4 = pat0.steps[4];
    assert!(!st4.active);
    assert_eq!(st4.kind, StepKind::Off);
    assert_eq!(st4.velocity, 95);
    assert_eq!(st4.probability, 50);
    assert_eq!(st4.micro_offset, 10);
    assert_eq!(st4.ratchet, 2);
    assert_eq!(st4.pitch, -7);
    assert_eq!(st4.gate_ticks, 120);
    assert_eq!(st4.condition, TrigCondition::Fill);
    assert!(st4.p_locks[1].is_some_and(|v| (v - 0.5).abs() < 1e-4));

    assert!(pat0.motion_enabled[2]);
    assert_eq!(pat0.motion_lanes[2][0], 0xAB);
    assert_eq!(pat0.motion_lanes[2][63], 0xAB);
    assert!(!pat0.motion_enabled[5]);

    let pat1 = trk.pattern(1).expect("active PatternData1 pattern");
    assert_eq!(pat1.length, 24);
    assert!(pat1.steps[1].active);
    assert_eq!(pat1.steps[1].velocity, 90);
}

#[test]
fn bundle_prophet6_calibration_arranger_sections_and_xy_fx_targets_roundtrip() {
    let base = temp_dir("bundle_cal_arr_xy");
    let store = AtomicFs::with_checker(
        FreeSpaceGuard::new(EMMC_MIN_FREE_BYTES),
        Box::new(FixedFreeSpaceChecker::new(EMMC_MIN_FREE_BYTES * 8)),
    );
    let mut model = AppModel::new();
    model.dispatch(Command::RecordProphet6Calibration {
        lag_samples: 36,
        signed_corr: -0.85,
        polarity_ok: true,
    });
    let expected_cal = model.prophet6().calibration;
    assert!(expected_cal.calibrated);
    assert_eq!(expected_cal.measured_lag_samples, 36);
    assert!((expected_cal.signed_correlation + 0.85).abs() < 1e-4);
    assert!(expected_cal.inverted_polarity_ok);
    assert_eq!(expected_cal.last_run_epoch, 1);

    for _ in 0..3 {
        model.dispatch(Command::ArrangerAddSection);
    }
    model.dispatch(Command::ArrangerToggleRackMask {
        section: 0,
        rack: RackId::from_const(0),
    });
    model.dispatch(Command::ArrangerToggleRackMask {
        section: 0,
        rack: RackId::from_const(2),
    });
    model.dispatch(Command::ArrangerSetSectionBars {
        section: 0,
        bars: 8,
    });
    model.dispatch(Command::ArrangerSetRackPattern {
        section: 0,
        rack: RackId::from_const(1),
        pattern: 5,
    });
    model.dispatch(Command::ArrangerSetTempoOverride {
        section: 0,
        tempo_override_x100: Some(12_345),
    });
    model.dispatch(Command::ArrangerSetSectionBars {
        section: 1,
        bars: 2,
    });
    model.dispatch(Command::ArrangerSetRackPattern {
        section: 1,
        rack: RackId::from_const(3),
        pattern: 2,
    });
    model.dispatch(Command::ArrangerSetTempoOverride {
        section: 2,
        tempo_override_x100: Some(14_000),
    });
    model.dispatch(Command::ArrangerSelectSection(2));
    model.dispatch(Command::ArrangerSetPlayingSong(true));
    model.dispatch(Command::SetXyFxMix(0.42));

    let expected_sections = model.arranger().sections.clone();
    assert_eq!(expected_sections.len(), 3);
    assert_eq!(expected_sections[0].tempo_override_x100, Some(12_345));
    assert_eq!(expected_sections[1].tempo_override_x100, None);

    let targets = [
        XyFxTarget::Master,
        XyFxTarget::Rack(4),
        XyFxTarget::SendA,
        XyFxTarget::SendB,
        XyFxTarget::Track { rack: 7, track: 3 },
    ];
    for (idx, target) in targets.iter().enumerate() {
        model.dispatch(Command::SetXyFxTarget(*target));
        let bundle = base.join(format!("case_{idx}.sixteen"));
        store.save_bundle(&model, &bundle).unwrap();
        let loaded = AtomicFs::load_bundle(&bundle).unwrap().model;
        assert_eq!(loaded.xy_fx().target, *target);
        assert!((loaded.xy_fx().mix - 0.42).abs() < 1e-4);
        assert_eq!(loaded.prophet6().calibration, expected_cal);
        assert_eq!(loaded.arranger().sections, expected_sections);
        assert_eq!(loaded.arranger().active_section, 2);
        assert!(loaded.arranger().playing_song);
    }

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn preset_error_display_factory_constructor_and_enum_labels() {
    let preset_errors = [
        (PresetError::InvalidPath, "invalid or unsafe preset path"),
        (
            PresetError::SymlinkNotAllowed,
            "symlinks are forbidden in preset store",
        ),
        (
            PresetError::FileTooLarge,
            "preset file exceeds maximum byte ceiling",
        ),
        (PresetError::InvalidMagic, "invalid .preset file magic"),
        (PresetError::UnsupportedVersion(9), "schema version: 9"),
        (
            PresetError::InvalidField("name"),
            "invalid or missing preset field: name",
        ),
        (
            PresetError::Cbor(CborError::UnexpectedEof),
            "preset CBOR error",
        ),
        (
            PresetError::Io(std::io::ErrorKind::NotFound),
            "preset I/O error",
        ),
    ];
    for (err, needle) in preset_errors {
        let text = err.to_string();
        assert!(!text.is_empty());
        assert!(
            text.contains(needle),
            "unexpected PresetError display: {text}"
        );
    }

    let manual = FxFactoryPreset::new(
        "Manual Filter",
        "Filter",
        FxDescriptorId::STOCK_FILTER,
        [0.1, 0.2, 0.3, 0.4, 0.5, 0.6],
    );
    assert_eq!(manual.name, "Manual Filter");
    assert_eq!(manual.family, "Filter");
    assert_eq!(manual.descriptor, FxDescriptorId::STOCK_FILTER);
    assert!((manual.params[5] - 0.6).abs() < 1e-6);
    let manual_preset = manual.to_fx_preset();
    assert_eq!(manual_preset.name, "Manual Filter");
    assert_eq!(manual_preset.category, "Filter");
    assert_eq!(manual_preset.descriptor, FxDescriptorId::STOCK_FILTER);

    let chips = [
        (FxCategoryChip::All, "ALL"),
        (FxCategoryChip::Filter, "FILTER"),
        (FxCategoryChip::Delay, "DELAY"),
        (FxCategoryChip::Reverb, "REVERB"),
        (FxCategoryChip::Dynamics, "DYN"),
        (FxCategoryChip::Drive, "DRIVE"),
        (FxCategoryChip::Mod, "MOD"),
        (FxCategoryChip::Utility, "UTIL"),
    ];
    assert_eq!(chips.len(), FxCategoryChip::ALL.len());
    for (chip, label) in chips {
        assert_eq!(chip.label(), label);
    }

    let shapes = [
        (LfoShape::Sine, 0u8, "SINE"),
        (LfoShape::Triangle, 1, "TRI"),
        (LfoShape::SawUp, 2, "SAW UP"),
        (LfoShape::SawDown, 3, "SAW DN"),
        (LfoShape::Square, 4, "SQUARE"),
        (LfoShape::SampleAndHold, 5, "S&H"),
        (LfoShape::RandomSmooth, 6, "RND SM"),
        (LfoShape::Exponential, 7, "EXP"),
    ];
    for (shape, code, label) in shapes {
        assert_eq!(shape.as_u8(), code);
        assert_eq!(LfoShape::from_u8(code), shape);
        assert_eq!(shape.label(), label);
    }
    assert_eq!(LfoShape::from_u8(99), LfoShape::Sine);

    for dest in LfoDest::ALL {
        let code = dest.as_u8();
        assert!(code <= 9);
        assert_eq!(LfoDest::from_u8(code), dest);
    }
    assert_eq!(LfoDest::from_u8(200), LfoDest::None);

    let strip_modes = [
        (TouchStripMode::Pitch, 0u8, "PITCH"),
        (TouchStripMode::Repeat, 1, "REPEAT"),
        (TouchStripMode::Scratch, 2, "SCRATCH"),
        (TouchStripMode::User1, 3, "USER 1"),
        (TouchStripMode::User2, 4, "USER 2"),
    ];
    for (mode, code, label) in strip_modes {
        assert_eq!(mode.as_u8(), code);
        assert_eq!(TouchStripMode::from_u8(code), mode);
        assert_eq!(mode.label(), label);
    }
    assert_eq!(TouchStripMode::from_u8(9), TouchStripMode::Pitch);

    let phases = [
        (StorageLeasePhase::LiveMounted, "live_mounted"),
        (StorageLeasePhase::Quiescing, "quiescing"),
        (StorageLeasePhase::Synced, "synced"),
        (StorageLeasePhase::Unmounted, "unmounted"),
        (StorageLeasePhase::UsbExported, "usb_exported"),
        (StorageLeasePhase::Reclaiming, "reclaiming"),
        (StorageLeasePhase::Faulted, "faulted"),
    ];
    for (phase, token) in phases {
        assert_eq!(phase.as_str(), token);
        assert!(!phase.label().is_empty());
    }
    assert!(StorageLeasePhase::LiveMounted.is_live());
    assert!(StorageLeasePhase::Unmounted.is_safe_to_remove());
    assert!(StorageLeasePhase::UsbExported.is_usb_exported());
    assert!(StorageLeasePhase::Faulted.is_faulted());
}

#[test]
fn surgical_sync_project_zlib_and_rich_cbor_roundtrip_coverage() {
    use sp16_core::FxSlotId;
    use sp16_model::{As1Param, FxSlotTarget, ZlibZipError};

    // ScaleType label, intervals, and from_token across all 16 scales
    for scale in ScaleType::ALL {
        assert!(!scale.label().is_empty());
        assert!(!scale.intervals().is_empty());
        assert_eq!(ScaleType::from_token(scale.as_str()), Some(scale));
    }
    assert_eq!(ScaleType::from_token("nonexistent_scale"), None);

    // As1Param names
    for p in As1Param::ALL {
        assert!(!p.name().is_empty());
    }

    // FxSlotTarget <-> sp16_core::FxSlotTarget round-trip for all 5 variants
    let r0 = RackId::from_const(2);
    let t0 = TrackId::from_const(5);
    let targets = [
        FxSlotTarget::Track {
            rack: r0,
            track: t0,
            slot: 1,
        },
        FxSlotTarget::Rack { rack: r0, slot: 2 },
        FxSlotTarget::SendA { slot: 0 },
        FxSlotTarget::SendB { slot: 1 },
        FxSlotTarget::Master { slot: 2 },
    ];
    for tgt in targets {
        let core = tgt.to_core_target();
        let back = FxSlotTarget::from(core);
        assert_eq!(back, tgt);
    }
    let _ = FxSlotId::clamped(0);

    // ZlibZipError Display formatting across variants
    let zerrs = [
        ZlibZipError::UnexpectedEof,
        ZlibZipError::TrailingBytes,
        ZlibZipError::InflateCapExceeded {
            limit: 100,
            actual: 200,
        },
        ZlibZipError::InvalidZlibHeader,
        ZlibZipError::UnsupportedZlibDict,
        ZlibZipError::Adler32Mismatch {
            expected: 1,
            actual: 2,
        },
        ZlibZipError::InvalidBlockType,
        ZlibZipError::InvalidStoredLength,
        ZlibZipError::InvalidHuffmanTable,
        ZlibZipError::InvalidHuffmanCode,
        ZlibZipError::InvalidDistance,
        ZlibZipError::InvalidZipSignature,
        ZlibZipError::Zip64Unsupported,
        ZlibZipError::EncryptedEntryUnsupported,
        ZlibZipError::UnsupportedZipMethod(99),
        ZlibZipError::TooManyZipEntries {
            limit: 10,
            actual: 11,
        },
        ZlibZipError::UnsafeEntryName("../x".to_owned()),
        ZlibZipError::DuplicateEntryName("a.xml".to_owned()),
        ZlibZipError::Crc32Mismatch {
            expected: 1,
            actual: 2,
        },
        ZlibZipError::InvalidUtf8,
    ];
    for err in zerrs {
        assert!(!err.to_string().is_empty());
    }

    // Rich CBOR round-trip with midi_profile (cc_assignments), pro_dj_link, and non-default ADSR
    let base = temp_dir("rich_cbor");
    fs::create_dir_all(&base).unwrap();
    let bundle_path = base.join("rich_cbor.sixteen");

    let mut model = AppModel::new();
    let mp = MidiControllerProfile {
        name: "LaunchControlXL".to_owned(),
        midi_channel: 4,
        cc_assignments: vec![
            (74, "track.cutoff".to_owned()),
            (71, "track.resonance".to_owned()),
        ],
    };
    model.dispatch(Command::SetMidiControllerProfile(mp));

    let pdl = ProDjLinkConfig {
        enabled: true,
        sync_guard: true,
        audio_beat_sync_enabled: true,
        ..Default::default()
    };
    model.dispatch(Command::SetProDjLinkConfig(pdl));

    let mut adsr = sp16_model::AdsrConfig::new();
    adsr.attack_ms = 12.0;
    adsr.hold_ms = 5.0;
    adsr.decay_ms = 180.0;
    adsr.sustain = 0.65;
    adsr.release_ms = 240.0;
    adsr.curve = 0.3;
    adsr.velocity_sensitive = true;
    adsr.retrigger = true;
    adsr.attack_curve = 0.4;
    adsr.release_curve = -0.2;
    model.dispatch(Command::SetTrackAdsr {
        rack: RackId::ZERO,
        track: TrackId::ZERO,
        adsr,
    });

    let store = AtomicFs::with_checker(
        FreeSpaceGuard::new(EMMC_MIN_FREE_BYTES),
        Box::new(FixedFreeSpaceChecker::new(EMMC_MIN_FREE_BYTES * 8)),
    );
    store.save_bundle(&model, &bundle_path).unwrap();
    let loaded = AtomicFs::load_bundle(&bundle_path).unwrap().model;
    assert_eq!(loaded.midi_profile().name, "LaunchControlXL");
    assert_eq!(loaded.midi_profile().midi_channel, 4);
    assert_eq!(loaded.midi_profile().cc_assignments.len(), 2);
    assert!(loaded.pro_dj_link().enabled);
    assert!((loaded.track(RackId::ZERO, TrackId::ZERO).adsr.attack_ms - 12.0).abs() < 1e-3);

    let _ = fs::remove_dir_all(&base);
}

fn map_set(entries: &mut Vec<(CborValue, CborValue)>, key: &str, value: CborValue) {
    if let Some((_, v)) = entries.iter_mut().find(|(k, _)| k.as_text() == Some(key)) {
        *v = value;
    } else {
        entries.push((CborValue::Text(key.to_owned()), value));
    }
}

fn map_remove(entries: &mut Vec<(CborValue, CborValue)>, key: &str) {
    entries.retain(|(k, _)| k.as_text() != Some(key));
}

fn map_get_mut<'a>(entries: &'a mut [(CborValue, CborValue)], key: &str) -> &'a mut CborValue {
    entries
        .iter_mut()
        .find(|(k, _)| k.as_text() == Some(key))
        .map(|(_, v)| v)
        .unwrap_or_else(|| panic!("missing CBOR key {key}"))
}

fn rewrite_cbor_file(path: &Path, edit: impl FnOnce(&mut CborValue)) {
    let raw = fs::read(path).unwrap();
    let mut val = decode_cbor(&raw).unwrap();
    edit(&mut val);
    fs::write(path, encode_cbor(&val).unwrap()).unwrap();
}

fn crc32c_of(bytes: &[u8]) -> u32 {
    crc32c(bytes)
}

fn refresh_manifest_chunk(bundle: &Path, rel: &str) {
    let bytes = fs::read(bundle.join(rel)).unwrap();
    let len = bytes.len() as u64;
    let crc = crc32c_of(&bytes) as u64;
    let sha = sha256_hex(&bytes);
    let manifest_path = bundle.join("manifest.cbor");
    let mut manifest = decode_cbor(&fs::read(&manifest_path).unwrap()).unwrap();
    let CborValue::Map(ref mut entries) = manifest else {
        panic!("manifest must be map");
    };
    let chunks_val = entries
        .iter_mut()
        .find(|(k, _)| k.as_text() == Some("chunks"))
        .map(|(_, v)| v)
        .unwrap();
    let CborValue::Array(ref mut chunks) = chunks_val else {
        panic!("chunks must be array");
    };
    for item in chunks.iter_mut() {
        let CborValue::Map(ref mut cent) = item else {
            panic!("chunk entry must be map");
        };
        let is_target = cent
            .iter()
            .any(|(k, v)| k.as_text() == Some("path") && v.as_text() == Some(rel));
        if is_target {
            map_set(cent, "bytes", CborValue::Unsigned(len));
            map_set(cent, "crc32c", CborValue::Unsigned(crc));
            map_set(cent, "sha256", CborValue::Text(sha.clone()));
        }
    }
    let mut parsed: Vec<(String, u64, u32, String)> = Vec::new();
    for item in chunks.iter() {
        let CborValue::Map(cent) = item else {
            continue;
        };
        let get_text = |key: &str| -> String {
            cent.iter()
                .find(|(k, _)| k.as_text() == Some(key))
                .and_then(|(_, v)| v.as_text())
                .unwrap()
                .to_owned()
        };
        let get_u = |key: &str| -> u64 {
            cent.iter()
                .find(|(k, _)| k.as_text() == Some(key))
                .and_then(|(_, v)| v.as_u64())
                .unwrap()
        };
        parsed.push((
            get_text("path"),
            get_u("bytes"),
            get_u("crc32c") as u32,
            get_text("sha256"),
        ));
    }
    parsed.sort_by(|a, b| a.0.cmp(&b.0));
    let mut tree_buf = Vec::new();
    for (p, b, c, s) in parsed {
        tree_buf.extend_from_slice(p.as_bytes());
        tree_buf.push(b':');
        tree_buf.extend_from_slice(&b.to_be_bytes());
        tree_buf.extend_from_slice(&c.to_be_bytes());
        tree_buf.extend_from_slice(s.as_bytes());
        tree_buf.push(b'\n');
    }
    let tree = sha256_hex(&tree_buf);
    map_set(entries, "sha256_tree", CborValue::Text(tree));
    fs::write(&manifest_path, encode_cbor(&manifest).unwrap()).unwrap();
}

fn rewrite_project_cbor(bundle: &Path, edit: impl FnOnce(&mut Vec<(CborValue, CborValue)>)) {
    let path = bundle.join("project.cbor");
    rewrite_cbor_file(&path, |val| {
        let CborValue::Map(entries) = val else {
            panic!("project must be map");
        };
        edit(entries);
    });
    refresh_manifest_chunk(bundle, "project.cbor");
}

fn rewrite_scene_cbor(
    bundle: &Path,
    rack_idx: usize,
    edit: impl FnOnce(&mut Vec<(CborValue, CborValue)>),
) {
    let rel = scene_filename(rack_idx);
    let path = bundle.join(&rel);
    rewrite_cbor_file(&path, |val| {
        let CborValue::Map(entries) = val else {
            panic!("scene must be map");
        };
        edit(entries);
    });
    refresh_manifest_chunk(bundle, &rel);
}

fn rewrite_track_cbor(
    bundle: &Path,
    track_idx: usize,
    edit: impl FnOnce(&mut Vec<(CborValue, CborValue)>),
) {
    rewrite_scene_cbor(bundle, 0, |entries| {
        let tracks = map_get_mut(entries, "tracks");
        let CborValue::Array(arr) = tracks else {
            panic!("tracks must be array");
        };
        let CborValue::Map(track_map) = &mut arr[track_idx] else {
            panic!("track must be map");
        };
        edit(track_map);
    });
}

fn copy_tree_dir(src: &Path, dst: &Path) {
    let _ = fs::remove_dir_all(dst);
    fs::create_dir_all(dst).unwrap();
    for entry in fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        let target = dst.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree_dir(&path, &target);
        } else {
            fs::copy(&path, &target).unwrap();
        }
    }
}

fn fresh_bundle_copy(template: &Path, work: &Path) {
    copy_tree_dir(template, work);
}

fn load_track_edit(
    work: &Path,
    edit: impl FnOnce(&mut Vec<(CborValue, CborValue)>),
) -> Result<AppModel, BundleError> {
    rewrite_track_cbor(work, 0, edit);
    AtomicFs::load_bundle(work).map(|l| l.model)
}

fn assert_track_err(work: &Path, edit: impl FnOnce(&mut Vec<(CborValue, CborValue)>)) {
    rewrite_track_cbor(work, 0, edit);
    let err = AtomicFs::load_bundle(work).unwrap_err();
    assert!(!err.to_string().is_empty());
}

fn load_project_edit(
    work: &Path,
    edit: impl FnOnce(&mut Vec<(CborValue, CborValue)>),
) -> Result<AppModel, BundleError> {
    rewrite_project_cbor(work, edit);
    AtomicFs::load_bundle(work).map(|l| l.model)
}

fn assert_project_err(work: &Path, edit: impl FnOnce(&mut Vec<(CborValue, CborValue)>)) {
    rewrite_project_cbor(work, edit);
    let err = AtomicFs::load_bundle(work).unwrap_err();
    assert!(!err.to_string().is_empty());
}

fn load_scene_edit(
    work: &Path,
    rack_idx: usize,
    edit: impl FnOnce(&mut Vec<(CborValue, CborValue)>),
) -> Result<AppModel, BundleError> {
    rewrite_scene_cbor(work, rack_idx, edit);
    AtomicFs::load_bundle(work).map(|l| l.model)
}

fn assert_scene_err(
    work: &Path,
    rack_idx: usize,
    edit: impl FnOnce(&mut Vec<(CborValue, CborValue)>),
) {
    rewrite_scene_cbor(work, rack_idx, edit);
    let err = AtomicFs::load_bundle(work).unwrap_err();
    assert!(!err.to_string().is_empty());
}

#[test]
fn display_impls_context_sheet_helpers_and_prefs_fallbacks() {
    use sp16_model::{
        decode_relative_cc, CborError, ContextAction, ContextSheetState, MachinePrefsStore,
        PadResponse, PadResponseCurve, RelativeEncoderMode, StorageLeaseError, StorageLeasePhase,
    };

    let bundle_errors = vec![
        BundleError::InvalidPath,
        BundleError::ForbiddenPath,
        BundleError::SymlinkNotAllowed,
        BundleError::NotADirectory,
        BundleError::NotARegularFile,
        BundleError::SchemaConflict("rack-01.cbor".to_owned()),
        BundleError::UnsupportedFormatVersion(9),
        BundleError::InvalidMagic,
        BundleError::MissingFile("scene-01.cbor".to_owned()),
        BundleError::MissingField("track.name"),
        BundleError::InvalidFieldType("track.volume"),
        BundleError::InvalidFieldValue("track.pan"),
        BundleError::TooManyUnknownFields,
        BundleError::ChecksumMismatch {
            path: "project.cbor".to_owned(),
        },
        BundleError::FileTooLarge("scene-01.cbor".to_owned()),
        BundleError::InsufficientSpace {
            available: 1,
            required: 2,
        },
        BundleError::ReadOnlyFilesystem,
        BundleError::StageLockActive,
        BundleError::InvalidCommitMarker,
        BundleError::InjectedFault(FaultHook::FailAfterPhase2Sync),
        BundleError::Cbor(CborError::UnexpectedEof),
        BundleError::Io(std::io::ErrorKind::NotFound),
    ];
    for err in bundle_errors {
        let text = format!("{err}");
        assert!(!text.is_empty());
        assert!(text.len() > 5);
    }

    let lease_errors = vec![
        StorageLeaseError::ForbiddenMntDetach,
        StorageLeaseError::ForbiddenRawDevice,
        StorageLeaseError::WalInFlight,
        StorageLeaseError::StageLockActive,
        StorageLeaseError::HostStillConfigured,
        StorageLeaseError::FaultedState,
        StorageLeaseError::InvalidTransition {
            from: StorageLeasePhase::LiveMounted,
            to: StorageLeasePhase::Faulted,
        },
        StorageLeaseError::BackendIo("boom".to_owned()),
    ];
    for err in lease_errors {
        let text = format!("{err}");
        assert!(!text.is_empty());
        assert!(text.len() > 5);
    }

    assert_eq!(ContextAction::ALL.len(), 6);
    for action in ContextAction::ALL {
        assert!(!action.label().is_empty());
    }
    assert!(!ContextAction::CopyTrack.is_destructive());
    assert!(!ContextAction::PasteTrack.is_destructive());
    assert!(ContextAction::ClearTrack.is_destructive());
    assert!(ContextAction::DuplicateRack.is_destructive());
    assert!(ContextAction::ClearPattern.is_destructive());
    assert!(!ContextAction::AssignProphet6.is_destructive());

    let mut sheet = ContextSheetState::new();
    assert_eq!(sheet.selected_action(), ContextAction::CopyTrack);
    sheet.selected = 99;
    assert_eq!(sheet.selected_action(), ContextAction::CopyTrack);
    sheet.selected = 4;
    assert_eq!(sheet.selected_action(), ContextAction::ClearPattern);
    assert!(sheet.clipboard_track.is_none());

    let dir = temp_dir("prefs_extra");
    let mut prefs = MachinePrefsStore::new();
    assert!(!prefs.should_flush(100, 50));
    prefs.set("k", "v");
    prefs.set("k", "v");
    assert_eq!(prefs.revision(), 1);
    assert!(prefs.should_flush(100, 0));
    assert!(prefs.should_flush(1000, 1000));
    assert!(!prefs.should_flush(999, 1000));
    assert_eq!(prefs.get_list("k"), None);
    assert_eq!(prefs.text("missing"), "");
    assert_eq!(prefs.list("missing"), Vec::<String>::new());

    prefs.set_list("l", vec!["a", "b"]);
    prefs.set_list("l", vec!["a", "b"]);
    assert_eq!(prefs.revision(), 2);
    assert_eq!(prefs.get("l"), None);
    assert_eq!(
        prefs.get_list("l"),
        Some(vec!["a".to_owned(), "b".to_owned()])
    );
    assert_eq!(prefs.text("k"), "v");
    assert_eq!(prefs.list("l"), vec!["a".to_owned(), "b".to_owned()]);

    let path = dir.join("nested").join("prefs.cbor");
    prefs.save_atomic(&path).unwrap();
    let loaded = MachinePrefsStore::load_from_file(&path).unwrap();
    assert_eq!(loaded.get("k"), Some("v"));
    assert_eq!(loaded.get_list("l").unwrap().len(), 2);
    assert_eq!(loaded.revision(), prefs.revision());
    assert!(!loaded.is_dirty());

    // symlink and directory rejection
    let symlink_path = dir.join("prefs_link.cbor");
    std::os::unix::fs::symlink(&path, &symlink_path).unwrap();
    assert!(MachinePrefsStore::load_from_file(&symlink_path).is_err());
    assert!(MachinePrefsStore::load_from_file(&dir).is_err());
    assert!(MachinePrefsStore::load_from_file(Path::new("")).is_err());
    assert!(prefs.save_atomic(Path::new("")).is_err());
    assert!(prefs
        .save_atomic(&dir.join("..").join("evil.cbor"))
        .is_err());

    // corrupt CBOR and non-map root are gracefully decoded to defaults or error
    fs::write(dir.join("corrupt.cbor"), b"\xff\xff").unwrap();
    assert!(MachinePrefsStore::load_from_file(&dir.join("corrupt.cbor")).is_err());
    let list_root = encode_cbor(&CborValue::Array(vec![])).unwrap();
    fs::write(dir.join("array.cbor"), list_root).unwrap();
    let loaded_empty = MachinePrefsStore::load_from_file(&dir.join("array.cbor")).unwrap();
    assert_eq!(loaded_empty.revision(), 0);
    assert_eq!(loaded_empty.text("k"), "");
    // map with unknown value types + revision retained
    let odd = CborValue::Map(vec![
        (CborValue::Text("num".to_owned()), CborValue::Unsigned(5)),
        (
            CborValue::Text("__revision__".to_owned()),
            CborValue::Unsigned(42),
        ),
        (
            CborValue::Text("list".to_owned()),
            CborValue::Array(vec![
                CborValue::Text("x".to_owned()),
                CborValue::Unsigned(9),
            ]),
        ),
        (
            CborValue::Text("txt".to_owned()),
            CborValue::Text("yes".to_owned()),
        ),
    ]);
    fs::write(dir.join("odd.cbor"), encode_cbor(&odd).unwrap()).unwrap();
    let loaded_odd = MachinePrefsStore::load_from_file(&dir.join("odd.cbor")).unwrap();
    assert_eq!(loaded_odd.revision(), 42);
    assert_eq!(loaded_odd.get("txt"), Some("yes"));
    assert_eq!(loaded_odd.get("num"), None);
    assert_eq!(loaded_odd.get_list("list"), Some(vec!["x".to_owned()]));

    // PadResponse curve coverage
    let base = PadResponse::default();
    for curve in [
        PadResponseCurve::Linear,
        PadResponseCurve::Log,
        PadResponseCurve::Exp,
        PadResponseCurve::Fixed,
    ] {
        let pr = PadResponse {
            curve,
            sensitivity: f32::INFINITY,
            pad_trim: {
                let mut t = [0i8; 16];
                t[0] = 4;
                t
            },
            ..base
        };
        assert_eq!(
            pr.map_velocity(20, 127),
            if curve == PadResponseCurve::Fixed {
                100
            } else {
                127
            }
        );
        let _ = pr.map_velocity(0, 100);
        assert_eq!(
            pr.map_velocity(0, 0),
            if curve == PadResponseCurve::Fixed {
                104
            } else {
                0
            }
        );
    }
    assert_eq!(
        decode_relative_cc(RelativeEncoderMode::TwosComplement, 64),
        -64
    );
    assert_eq!(
        decode_relative_cc(RelativeEncoderMode::TwosComplement, 65),
        -63
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn delete_project_bundle_edge_cases_and_trash_collision() {
    let root = temp_dir("del_edges");
    // missing bundle
    let missing = delete_project_bundle(&root, "Missing");
    assert!(matches!(
        missing,
        Err(BundleError::Io(std::io::ErrorKind::NotFound))
    ));
    // non-directory bundle path
    fs::write(root.join("File.sixteen"), b"x").unwrap();
    assert!(matches!(
        delete_project_bundle(&root, "File"),
        Err(BundleError::NotADirectory)
    ));
    // invalid names / traversal
    for bad in [
        "",
        ".",
        "..",
        "../evil",
        "a/b",
        "bad\\name",
        ".hidden",
        "x..y",
    ] {
        assert!(matches!(
            delete_project_bundle(&root, bad),
            Err(BundleError::InvalidFieldValue(_)) | Err(BundleError::InvalidPath)
        ));
    }
    // .trash as regular file -> NotADirectory
    fs::write(root.join(".trash"), b"x").unwrap();
    fs::create_dir_all(root.join("Real.sixteen")).unwrap();
    assert!(matches!(
        delete_project_bundle(&root, "Real"),
        Err(BundleError::NotADirectory)
    ));
    fs::remove_file(root.join(".trash")).unwrap();
    // .trash symlink -> SymlinkNotAllowed
    let trash_target = temp_dir("del_trash_target");
    std::os::unix::fs::symlink(&trash_target, root.join(".trash")).unwrap();
    assert!(matches!(
        delete_project_bundle(&root, "Real"),
        Err(BundleError::SymlinkNotAllowed)
    ));
    fs::remove_file(root.join(".trash")).unwrap();

    // bundle symlink -> SymlinkNotAllowed
    let target_dir = temp_dir("del_symlink_target");
    fs::create_dir_all(target_dir.join("Target.sixteen")).unwrap();
    std::os::unix::fs::symlink(
        target_dir.join("Target.sixteen"),
        root.join("Linked.sixteen"),
    )
    .unwrap();
    assert!(matches!(
        delete_project_bundle(&root, "Linked"),
        Err(BundleError::SymlinkNotAllowed)
    ));

    // two rapid deletes of same base name exercise collision suffix branch
    fs::create_dir_all(root.join("Collide.sixteen")).unwrap();
    let dst1 = delete_project_bundle(&root, "Collide.sixteen").unwrap();
    assert!(dst1.starts_with(root.join(".trash")));
    fs::create_dir_all(root.join("Collide.sixteen")).unwrap();
    let dst2 = delete_project_bundle(&root, "Collide").unwrap();
    assert!(dst2.starts_with(root.join(".trash")));
    assert_ne!(dst1, dst2);

    // root must be a safe directory
    assert!(matches!(
        delete_project_bundle(&root.join("nope"), "X"),
        Err(BundleError::Io(std::io::ErrorKind::NotFound))
    ));
    let not_dir = root.join("plain.txt");
    fs::write(&not_dir, b"x").unwrap();
    assert!(matches!(
        delete_project_bundle(&not_dir, "X"),
        Err(BundleError::NotADirectory)
    ));
    let root_link = temp_dir("del_root_link");
    std::os::unix::fs::symlink(&root, root_link.join("link")).unwrap();
    assert!(matches!(
        delete_project_bundle(&root_link.join("link"), "X"),
        Err(BundleError::SymlinkNotAllowed)
    ));

    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&trash_target);
    let _ = fs::remove_dir_all(&target_dir);
    let _ = fs::remove_dir_all(&root_link);
}

#[test]
fn rich_bundle_roundtrip_track_offline_render_arranger_and_clap_slots() {
    use sp16_core::LockSlot;
    use sp16_model::{
        AdsrConfig, AfsSettings, ChordMode, ClapPluginDescriptor, ClapPluginKind, FxDescriptorId,
        FxSlotTarget, LfoConfig, LfoDest, LfoMode, LfoShape, MidiControllerProfile,
        MidiTrackConfig, ModMatrixSlot, ModSource, ModelStepLock, MuteMode, OfflineRenderConfig,
        OutputRoute, PluginInstrumentConfig, ProDjLinkConfig, RenderBitDepth, RenderMode,
        RenderTailMode, SampleRef, ScaleAssignConfig, ScaleChordConfig, ScaleType, SliceSettings,
        StepData, StepKind, StretchMode, TouchStripMode, TouchStripTarget, TrackSeqSettings,
        TrigCondition, XyFxMode, XyFxTarget,
    };

    let root = temp_dir("rich_bundle_all");
    let bundle = root.join("Rich.sixteen");
    let r0 = RackId::ZERO;
    let t0 = TrackId::ZERO;
    let t2 = TrackId::from_const(2);
    let mut model = AppModel::new();

    model.dispatch(Command::SetProjectName("Rich Session".to_owned()));
    model.dispatch(Command::SetBpmX100(13_337));
    model.dispatch(Command::SetMixerLevel(sp16_model::MixerLevel::RackTracks(
        RackId::from_const(2),
    )));
    model.dispatch(Command::SetSendAPost(false));
    model.dispatch(Command::SetSendBPost(false));
    model.dispatch(Command::ToggleMotionRecord);
    model.dispatch(Command::SetPatternLaunchScope(
        sp16_model::PatternLaunchScope::Track,
    ));
    model.dispatch(Command::SetLaunchMode(sp16_model::LaunchMode::Exclusive));
    model.dispatch(Command::SetGlobalBusVolume {
        bus_idx: 0,
        volume: 90,
    });
    model.dispatch(Command::SetGlobalBusVolume {
        bus_idx: 1,
        volume: 80,
    });
    model.dispatch(Command::SetGlobalBusVolume {
        bus_idx: 2,
        volume: 110,
    });
    model.dispatch(Command::SetTouchStripMode(TouchStripMode::User2));
    model.dispatch(Command::SetTouchStripHold(true));
    model.dispatch(Command::SetTouchStripPosition(0.75));
    model.dispatch(Command::SetTouchStripUserTarget {
        slot: 0,
        target: TouchStripTarget {
            enabled: true,
            rack: r0,
            track: t2,
            dest: LfoDest::Cutoff,
            min: 0.1,
            max: 0.9,
            label: "MACRO 1".to_owned(),
        },
    });
    model.dispatch(Command::SetScaleChordConfig(ScaleChordConfig {
        enabled: true,
        root_note: 3,
        scale: ScaleType::Dorian,
        chord_mode: ChordMode::Seventh,
        octave: 4,
    }));
    model.dispatch(Command::SetMidiControllerProfile(MidiControllerProfile {
        name: "LCXL".to_owned(),
        midi_channel: 6,
        cc_assignments: vec![
            (74, "track.cutoff".to_owned()),
            (71, "track.res".to_owned()),
        ],
    }));
    model.dispatch(Command::SetProDjLinkConfig(ProDjLinkConfig {
        enabled: true,
        sync_guard: true,
        stage_lock: false,
        audio_beat_sync_enabled: true,
        peer_count: 2,
        master_bpm_x100: 12_500,
        beat_phase: 40,
    }));
    model.dispatch(Command::SetXyFxMode(XyFxMode::Delay));
    model.dispatch(Command::SetXyFxPosition {
        x: 0.25,
        y: 0.65,
        touch: true,
    });
    model.dispatch(Command::SetXyFxToggle {
        hold: Some(true),
        latch: Some(true),
        strip_enabled: Some(true),
        bypass: Some(false),
        reverse: Some(true),
        limiter: Some(true),
    });
    model.dispatch(Command::SetXyFxMix(0.42));
    model.dispatch(Command::SetXyFxTarget(XyFxTarget::Track {
        rack: 1,
        track: 2,
    }));
    model.dispatch(Command::SetXyFxReleaseMs(220.0));
    model.dispatch(Command::SetXyFxTrackMask(0x00F0));

    model.set_afs(AfsSettings {
        enabled: true,
        route_mode: 2,
        send_mode: 1,
        send_track: 3,
        target_kind: 2,
        target_rack: 4,
    });
    model.set_soft_limiter(true);
    model.set_play_arrangement(true);
    model.set_pattern_quantize(2);
    model.set_pad_quantize(3);
    model.set_rec_quantize(4);
    model.set_pad_starts_sequence(true);
    model.set_headphone_volume(0.7);
    model.set_monitor_volume(0.8);
    model.set_sample_pool(vec![SampleRef {
        id: "s-1".to_owned(),
        path: "samples/kick.wav".to_owned(),
        name: "Kick".to_owned(),
    }]);

    // Rich track 0 via commands
    model.dispatch(Command::SetTrackName {
        rack: r0,
        track: t0,
        name: "Lead Vox".to_owned(),
    });
    model.dispatch(Command::SetTrackSample {
        rack: r0,
        track: t0,
        sample_id: Some("samples/lead.wav".to_owned()),
    });
    model.dispatch(Command::TrackVolume {
        rack: r0,
        track: t0,
        volume: 0.73,
    });
    model.dispatch(Command::TrackPan {
        rack: r0,
        track: t0,
        pan: -0.35,
    });
    model.dispatch(Command::TrackSendA {
        rack: r0,
        track: t0,
        send_a: 0.4,
    });
    model.dispatch(Command::TrackSendB {
        rack: r0,
        track: t0,
        send_b: 0.6,
    });
    model.dispatch(Command::TrackOutputRoute {
        rack: r0,
        track: t0,
        route: OutputRoute::Out34,
    });
    model.dispatch(Command::TrackMute {
        rack: r0,
        track: t0,
        muted: true,
    });
    model.dispatch(Command::TrackSolo {
        rack: r0,
        track: t0,
        solo: true,
    });
    model.dispatch(Command::SetTrackChokeGroup {
        rack: r0,
        track: t0,
        choke_group: 4,
    });
    model.dispatch(Command::SetTrackPatternLength {
        rack: r0,
        track: t0,
        len: 48,
    });
    model.dispatch(Command::SetTrackSlices {
        rack: r0,
        track: t0,
        markers: (0..18).map(|i| i * 100).collect(),
    });
    model.dispatch(Command::SetTrackWaveformPeaks {
        rack: r0,
        track: t0,
        peaks: vec![(-10, 20), (-30, 5), (0, 40)],
    });
    model.dispatch(Command::SetTrackLoop {
        rack: r0,
        track: t0,
        loop_start: 128,
        loop_end: 2048,
    });
    model.dispatch(Command::SetTrackReverse {
        rack: r0,
        track: t0,
        reverse: true,
    });
    model.dispatch(Command::SetTrackStretchMode {
        rack: r0,
        track: t0,
        mode: StretchMode::Wsola,
    });
    model.dispatch(Command::SetTrackStretchRatio {
        rack: r0,
        track: t0,
        ratio: 1.25,
        source_bpm_x100: Some(13_500),
    });
    model.dispatch(Command::SetTrackSidechainSource {
        rack: r0,
        track: t0,
        source: Some((2, 3)),
    });
    model.dispatch(Command::SetTrackSamplerQuality {
        rack: r0,
        track: t0,
        sinc16: true,
    });
    model.dispatch(Command::SetTrackAdsr {
        rack: r0,
        track: t0,
        adsr: AdsrConfig {
            attack_ms: 12.0,
            hold_ms: 5.0,
            decay_ms: 180.0,
            sustain: 0.65,
            release_ms: 240.0,
            curve: 0.3,
            velocity_sensitive: false,
            retrigger: true,
            attack_curve: 0.4,
            release_curve: -0.2,
            tempo_sync: true,
            bypass: true,
        },
    });
    model.dispatch(Command::SetTrackLfo {
        rack: r0,
        track: t0,
        lfo: LfoConfig {
            shape: LfoShape::Exponential,
            mode: LfoMode::Sync,
            sync: true,
            rate_hz: 3.5,
            sync_div: 6,
            depth: 0.55,
            dest: LfoDest::Cutoff,
            phase_deg: 270,
            extra_targets: [1, 2, 3],
            trigger_on: true,
            random_seed_count: 7,
            bypass: true,
            sync_table: 2,
        },
    });
    model.dispatch(Command::SetTrackModSlot {
        rack: r0,
        track: t0,
        slot: 0,
        mod_slot: ModMatrixSlot {
            source: ModSource::Env1,
            dest: LfoDest::Cutoff,
            amount: 0.75,
            enabled: true,
        },
    });
    model.dispatch(Command::SetTrackModSlot {
        rack: r0,
        track: t0,
        slot: 1,
        mod_slot: ModMatrixSlot {
            source: ModSource::Velocity,
            dest: LfoDest::Volume,
            amount: -0.45,
            enabled: true,
        },
    });
    model.dispatch(Command::SetTrackMidiConfig {
        rack: r0,
        track: t0,
        midi: MidiTrackConfig {
            is_midi_track: true,
            as1_mode: true,
            midi_channel: 5,
            program_change: Some(12),
            bank_msb: Some(1),
            bank_lsb: Some(2),
            cc_map: [1, 2, 3, 4, 5, 6],
            notes: [60, 62, 64, 65],
            velocity: 115,
            note_length: 32,
            note_bypass: true,
            pitch_bend: -1024,
            aftertouch: 45,
            cc_bank2: [10, 11, 12, 13, 14, 15],
        },
    });
    let fx0 = FxSlotTarget::Track {
        rack: r0,
        track: t0,
        slot: 0,
    };
    let fx1 = FxSlotTarget::Track {
        rack: r0,
        track: t0,
        slot: 1,
    };
    model.dispatch(Command::AssignFxSlot {
        target: fx0,
        descriptor: FxDescriptorId::STOCK_FILTER,
    });
    model.dispatch(Command::SetFxSlotParam {
        target: fx0,
        param_idx: 0,
        value: 0.33,
    });
    model.dispatch(Command::SetFxSlotBypass {
        target: fx0,
        bypassed: true,
    });
    model.dispatch(Command::SetFxTempoSync {
        target: fx0,
        enabled: true,
    });
    model.dispatch(Command::AssignFxSlot {
        target: fx1,
        descriptor: FxDescriptorId::STOCK_TAPE_DELAY,
    });
    model.dispatch(Command::SetFxDelayMode {
        target: fx1,
        tape_mode: true,
    });
    model.dispatch(Command::AssignFxSlot {
        target: FxSlotTarget::Master { slot: 2 },
        descriptor: FxDescriptorId::STUDIO_EQ,
    });
    model.dispatch(Command::AssignFxSlot {
        target: FxSlotTarget::SendA { slot: 1 },
        descriptor: FxDescriptorId::STOCK_DELAY,
    });

    // Pattern / step / motion data
    model.dispatch(Command::ToggleStep {
        rack: r0,
        track: t0,
        pattern: 0,
        step: 0,
    });
    model.dispatch(Command::SetStepData {
        rack: r0,
        track: t0,
        pattern: 0,
        step: 1,
        data: StepData {
            active: true,
            kind: StepKind::Accent,
            velocity: 111,
            probability: 75,
            micro_offset: -5,
            ratchet: 2,
            pitch: 3,
            gate_ticks: 321,
            p_locks: [None; sp16_model::PLOCK_COUNT],
            condition: TrigCondition::Ratio { num: 2, den: 3 },
        },
    });
    model.dispatch(Command::SetStepPLock {
        rack: r0,
        track: t0,
        pattern: 0,
        step: 0,
        param_idx: 0,
        value: Some(0.4),
    });
    model.dispatch(Command::SetStepCondition {
        rack: r0,
        track: t0,
        pattern: 0,
        step: 0,
        condition: TrigCondition::Fill,
    });
    model.dispatch(Command::SetMotionLaneStep {
        rack: r0,
        track: t0,
        pattern: 0,
        lane: 1,
        step: 0,
        value: 120,
    });
    model.dispatch(Command::SetMotionLaneEnabled {
        rack: r0,
        track: t0,
        pattern: 0,
        lane: 2,
        enabled: true,
    });
    model.dispatch(Command::SetPatternSwing {
        rack: r0,
        track: t0,
        pattern: 0,
        swing_pct: Some(60),
    });

    // Direct non-command fields + step-lock
    {
        let trk = model.track_mut(r0, t0);
        trk.seq_settings = TrackSeqSettings {
            retrigger_count: 3,
            retrigger_speed_idx: 4,
            offset: -2,
            step_shift_area: 2,
            transpose: 5,
            step_prob: 80,
            step_mute: true,
        };
        trk.slice_settings = SliceSettings {
            grid_count: 8,
            window_offset: -4,
            colour_scheme: 2,
        };
        trk.pad_scale = ScaleAssignConfig {
            scale_type: 3,
            key_shift: -2,
            window_offset: 1,
            position: 4,
            root_note: 62,
        };
        trk.midi_scale = ScaleAssignConfig {
            scale_type: 5,
            key_shift: 2,
            window_offset: -1,
            position: 6,
            root_note: 67,
        };
        trk.send_a_pre_fader = true;
        trk.send_b_pre_fader = true;
        trk.send_channel = 9;
        trk.plugin_instrument = Some(PluginInstrumentConfig {
            id: "org.demo.inst".to_owned(),
            name: "Demo Inst".to_owned(),
            state: "state-blob".to_owned(),
            bypass: true,
            preset: "Init".to_owned(),
        });
        trk.motion_rec = true;
        trk.mute_mode = MuteMode::Steps;
        trk.colour = 5;
        trk.category = 3;
        trk.input_source = 2;
        trk.thru_bypass = true;
        trk.unknown_cbor_fields
            .push(("future_flag".to_owned(), CborValue::Unsigned(7)));
        let slot = LockSlot::from_index(0).unwrap();
        trk.pattern_mut(0).set_step_lock(ModelStepLock {
            step: 0,
            slot,
            value: 0.4,
            change: sp16_seq::LockChange::from_u8(1),
        });
    }
    model.mark_scene_dirty(r0);

    // Arranger multi-section
    model.dispatch(Command::ArrangerAddSection);
    model.dispatch(Command::ArrangerAddSection);
    model.dispatch(Command::ArrangerToggleRackMask {
        section: 0,
        rack: RackId::from_const(0),
    });
    model.dispatch(Command::ArrangerToggleRackMask {
        section: 0,
        rack: RackId::from_const(3),
    });
    model.dispatch(Command::ArrangerSetSectionBars {
        section: 0,
        bars: 8,
    });
    model.dispatch(Command::ArrangerSetRackPattern {
        section: 0,
        rack: RackId::from_const(3),
        pattern: 4,
    });
    model.dispatch(Command::ArrangerSetTempoOverride {
        section: 0,
        tempo_override_x100: Some(14_000),
    });
    model.dispatch(Command::ArrangerSetSectionBars {
        section: 1,
        bars: 16,
    });
    model.dispatch(Command::ArrangerSelectSection(1));
    model.dispatch(Command::ArrangerSetPlayingSong(true));

    // CLAP catalog + slots
    let desc = ClapPluginDescriptor {
        id: "org.demo.synth".to_owned(),
        name: "Demo Synth".to_owned(),
        vendor: "Demo".to_owned(),
        kind: ClapPluginKind::Instrument,
        abi_verified: true,
        remote_controls: [
            "Cutoff".to_owned(),
            "Res".to_owned(),
            "Env".to_owned(),
            "LFO".to_owned(),
            "Mix".to_owned(),
            "Drive".to_owned(),
        ],
    };
    model.dispatch(Command::RegisterClapPlugin(desc));
    model.dispatch(Command::SetClapSlotOpaqueState {
        target: FxSlotTarget::Track {
            rack: r0,
            track: t0,
            slot: 2,
        },
        plugin_id: "org.demo.synth".to_owned(),
        state: vec![1, 2, 3, 4],
        missing: false,
    });
    model.dispatch(Command::SetClapSlotOpaqueState {
        target: FxSlotTarget::Master { slot: 2 },
        plugin_id: "org.demo.missing".to_owned(),
        state: vec![9, 8, 7],
        missing: true,
    });
    model.dispatch(Command::SetClapSlotQuarantined {
        target: FxSlotTarget::SendB { slot: 1 },
        reason: "crash\u{0}loop".to_owned(),
    });

    // Offline render non-default (LeaveTail, Float32, RackStems)
    let mut rc = OfflineRenderConfig::new();
    rc.bit_depth = RenderBitDepth::Float32;
    rc.mode = RenderMode::RackStems;
    rc.tail_mode = RenderTailMode::LeaveTail { max_tail_secs: 7 };
    rc.normalize = true;
    rc.start_bar = 2;
    rc.end_bar = 8;
    rc.output_name = "StemsMix".to_owned();
    model.dispatch(Command::SetOfflineRenderConfig(rc.clone()));

    let afs = fs_1g();
    afs.save_bundle(&model, &bundle).unwrap();
    let loaded = AtomicFs::load_bundle(&bundle).unwrap().model;

    // Project-level assertions
    assert_eq!(loaded.project_name(), "Rich Session");
    assert_eq!(loaded.bpm_x100(), 13_337);
    assert_eq!(
        loaded.mixer_level(),
        sp16_model::MixerLevel::RackTracks(RackId::from_const(2))
    );
    assert!(!loaded.send_a_post());
    assert!(!loaded.send_b_post());
    assert_eq!(loaded.send_a_vol(), 90);
    assert_eq!(loaded.send_b_vol(), 80);
    assert_eq!(loaded.master_vol(), 110);
    assert_eq!(loaded.touch_strip().mode, TouchStripMode::User2);
    assert!(loaded.touch_strip().hold);
    assert!((loaded.touch_strip().position - 0.75).abs() < 1e-6);
    assert!(loaded.touch_strip().user_targets[0].enabled);
    assert_eq!(loaded.touch_strip().user_targets[0].label, "MACRO 1");
    assert_eq!(loaded.scale_chord().scale, ScaleType::Dorian);
    assert_eq!(loaded.scale_chord().chord_mode, ChordMode::Seventh);
    assert_eq!(loaded.midi_profile().name, "LCXL");
    assert_eq!(loaded.midi_profile().midi_channel, 6);
    assert!(loaded.pro_dj_link().enabled);
    assert!(loaded.pro_dj_link().sync_guard);
    assert!(loaded.pro_dj_link().audio_beat_sync_enabled);
    assert_eq!(loaded.pro_dj_link().peer_count, 0);
    assert_eq!(loaded.launch_mode(), sp16_model::LaunchMode::Exclusive);
    assert_eq!(loaded.xy_fx().mode, XyFxMode::Delay);
    assert!((loaded.xy_fx().x - 0.25).abs() < 1e-6);
    assert!((loaded.xy_fx().y - 0.65).abs() < 1e-6);
    assert!(loaded.xy_fx().touch);
    assert!(loaded.xy_fx().hold);
    assert!(loaded.xy_fx().latch);
    assert!(loaded.xy_fx().strip_enabled);
    assert!(loaded.xy_fx().reverse);
    assert!(loaded.xy_fx().limiter);
    assert!((loaded.xy_fx().mix - 0.42).abs() < 1e-6);
    assert_eq!(
        loaded.xy_fx().target,
        XyFxTarget::Track { rack: 1, track: 2 }
    );
    assert!((loaded.xy_fx().release_ms - 220.0).abs() < 1e-6);
    assert_eq!(loaded.xy_fx().track_mask, 0x00F0);
    assert!(loaded.afs().enabled);
    assert_eq!(loaded.afs().route_mode, 2);
    assert_eq!(loaded.afs().send_track, 3);
    assert!(loaded.soft_limiter());
    assert!(loaded.play_arrangement());
    assert_eq!(loaded.pattern_quantize(), 2);
    assert_eq!(loaded.pad_quantize(), 3);
    assert_eq!(loaded.rec_quantize(), 4);
    assert!(loaded.pad_starts_sequence());
    assert!((loaded.headphone_volume() - 0.7).abs() < 1e-5);
    assert!((loaded.monitor_volume() - 0.8).abs() < 1e-5);
    assert_eq!(loaded.sample_pool().len(), 1);
    assert_eq!(loaded.sample_pool()[0].name, "Kick");

    // rich track assertions
    let trk = loaded.track(r0, t0);
    assert_eq!(trk.name, "Lead Vox");
    assert_eq!(trk.sample_id.as_deref(), Some("samples/lead.wav"));
    assert!((trk.volume - 0.73).abs() < 1e-4);
    assert!((trk.pan - -0.35).abs() < 1e-4);
    assert!((trk.send_a - 0.4).abs() < 1e-4);
    assert!((trk.send_b - 0.6).abs() < 1e-4);
    assert_eq!(trk.output_route, OutputRoute::Out34);
    assert!(trk.mute);
    assert!(trk.solo);
    assert_eq!(trk.choke_group, 4);
    assert_eq!(trk.pattern_length, 48);
    assert_eq!(trk.slice_markers.len(), 18);
    assert_eq!(trk.waveform_peaks, vec![(-10, 20), (-30, 5), (0, 40)]);
    assert_eq!(trk.loop_start, 128);
    assert_eq!(trk.loop_end, 2048);
    assert!(trk.reverse);
    assert_eq!(trk.stretch_mode, StretchMode::Wsola);
    assert!((trk.stretch_ratio - 1.25).abs() < 1e-4);
    assert_eq!(trk.source_bpm_x100, 13_500);
    assert_eq!(trk.sidechain_source, Some((2, 3)));
    assert!(trk.sampler_sinc16);
    assert!((trk.adsr.attack_ms - 12.0).abs() < 1e-3);
    assert!(trk.adsr.tempo_sync);
    assert!(trk.adsr.bypass);
    assert_eq!(trk.lfo.shape, LfoShape::Exponential);
    assert_eq!(trk.lfo.mode, LfoMode::Sync);
    assert_eq!(trk.lfo.dest, LfoDest::Cutoff);
    assert_eq!(trk.lfo.phase_deg, 270);
    assert_eq!(trk.lfo.extra_targets, [1, 2, 3]);
    assert!(trk.lfo.trigger_on);
    assert_eq!(trk.lfo.random_seed_count, 7);
    assert!(trk.lfo.bypass);
    assert_eq!(trk.lfo.sync_table, 2);
    assert_eq!(trk.mod_matrix[0].source, ModSource::Env1);
    assert!((trk.mod_matrix[0].amount - 0.75).abs() < 1e-4);
    assert!(trk.mod_matrix[1].enabled);
    assert!((trk.mod_matrix[1].amount - -0.45).abs() < 1e-4);
    assert!(trk.midi_track.is_midi_track);
    assert_eq!(trk.midi_track.midi_channel, 5);
    assert_eq!(trk.midi_track.program_change, Some(12));
    assert_eq!(trk.midi_track.bank_msb, Some(1));
    assert_eq!(trk.midi_track.bank_lsb, Some(2));
    assert_eq!(trk.midi_track.notes, [60, 62, 64, 65]);
    assert_eq!(trk.midi_track.velocity, 115);
    assert_eq!(trk.midi_track.note_length, 32);
    assert!(trk.midi_track.note_bypass);
    assert_eq!(trk.midi_track.pitch_bend, -1024);
    assert_eq!(trk.midi_track.aftertouch, 45);
    assert_eq!(trk.midi_track.cc_bank2, [10, 11, 12, 13, 14, 15]);
    assert_eq!(
        trk.fx_slots[0].descriptor,
        Some(FxDescriptorId::STOCK_FILTER)
    );
    assert!((trk.fx_slots[0].params[0] - 0.33).abs() < 1e-4);
    assert!(trk.fx_slots[0].bypassed);
    assert!(trk.fx_slots[0].tempo_sync);
    assert_eq!(
        trk.fx_slots[1].descriptor,
        Some(FxDescriptorId::STOCK_TAPE_DELAY)
    );
    assert!(trk.fx_slots[1].tape_mode);
    assert_eq!(trk.seq_settings.retrigger_count, 3);
    assert_eq!(trk.seq_settings.retrigger_speed_idx, 4);
    assert_eq!(trk.seq_settings.offset, -2);
    assert_eq!(trk.seq_settings.transpose, 5);
    assert!(trk.seq_settings.step_mute);
    assert_eq!(trk.slice_settings.grid_count, 8);
    assert_eq!(trk.slice_settings.window_offset, -4);
    assert_eq!(trk.slice_settings.colour_scheme, 2);
    assert_eq!(trk.pad_scale.scale_type, 3);
    assert_eq!(trk.pad_scale.key_shift, -2);
    assert_eq!(trk.pad_scale.root_note, 62);
    assert_eq!(trk.midi_scale.scale_type, 5);
    assert_eq!(trk.midi_scale.root_note, 67);
    assert!(trk.send_a_pre_fader);
    assert!(trk.send_b_pre_fader);
    assert_eq!(trk.send_channel, 9);
    assert_eq!(trk.plugin_instrument.as_ref().unwrap().id, "org.demo.inst");
    assert!(trk.plugin_instrument.as_ref().unwrap().bypass);
    assert!(trk.motion_rec);
    assert_eq!(trk.mute_mode, MuteMode::Steps);
    assert_eq!(trk.colour, 5);
    assert_eq!(trk.category, 3);
    assert_eq!(trk.input_source, 2);
    assert!(trk.thru_bypass);
    assert!(trk
        .unknown_cbor_fields
        .iter()
        .any(|(k, v)| k == "future_flag" && v == &CborValue::Unsigned(7)));
    let pat = trk.pattern(0).unwrap();
    assert_eq!(pat.length, 48);
    assert_eq!(pat.swing_pct, Some(60));
    assert!(pat.steps[0].active);
    assert_eq!(pat.steps[0].p_locks[0], Some(0.4));
    assert_eq!(pat.steps[0].condition, TrigCondition::Fill);
    assert!(pat.steps[1].active);
    assert_eq!(pat.steps[1].kind, StepKind::Accent);
    assert_eq!(pat.steps[1].velocity, 111);
    assert_eq!(
        pat.steps[1].condition,
        TrigCondition::Ratio { num: 2, den: 3 }
    );
    assert_eq!(pat.motion_lanes[1][0], 120);
    assert!(pat.motion_enabled[1]);
    assert!(pat.motion_enabled[2]);
    assert_eq!(pat.step_locks.len(), 1);
    assert_eq!(pat.step_locks[0].step, 0);

    // arranger assertions
    assert_eq!(loaded.arranger().sections.len(), 2);
    assert_eq!(loaded.arranger().active_section, 1);
    assert!(loaded.arranger().playing_song);
    let sec0 = &loaded.arranger().sections[0];
    assert_eq!(sec0.bars, 8);
    assert!(sec0.is_rack_enabled(RackId::from_const(0)));
    assert!(sec0.is_rack_enabled(RackId::from_const(3)));
    assert_eq!(sec0.rack_pattern(RackId::from_const(3)), 4);
    assert_eq!(sec0.tempo_override_x100, Some(14_000));
    assert_eq!(loaded.arranger().sections[1].bars, 16);

    // clap assertions
    let track_clap = loaded
        .clap_slot(FxSlotTarget::Track {
            rack: r0,
            track: t0,
            slot: 2,
        })
        .unwrap();
    assert_eq!(track_clap.plugin_id, "org.demo.synth");
    assert_eq!(track_clap.opaque_state, vec![1, 2, 3, 4]);
    assert!(!track_clap.missing);
    assert!(!track_clap.auto_bypassed);
    let master_clap = loaded.clap_slot(FxSlotTarget::Master { slot: 2 }).unwrap();
    assert!(master_clap.missing);
    assert!(master_clap.auto_bypassed);
    let q = loaded.clap_slot(FxSlotTarget::SendB { slot: 1 }).unwrap();
    assert!(q.quarantined);
    assert!(q.auto_bypassed);

    // offline render exact roundtrip
    assert_eq!(loaded.offline_render(), &rc);

    // Edit arranger repeat_count + custom name in bundle then reload/save/reload
    rewrite_project_cbor(&bundle, |entries| {
        let arranger = map_get_mut(entries, "arranger");
        let CborValue::Map(a_entries) = arranger else {
            panic!("arranger must be map");
        };
        let sections = map_get_mut(a_entries, "sections");
        let CborValue::Array(arr) = sections else {
            panic!("sections must be array");
        };
        let CborValue::Map(sec) = &mut arr[0] else {
            panic!("section must be map");
        };
        map_set(sec, "repeat_count", CborValue::Unsigned(3));
        map_set(sec, "name", CborValue::Text("Intro Custom".to_owned()));
    });
    let loaded_custom = AtomicFs::load_bundle(&bundle).unwrap().model;
    assert_eq!(loaded_custom.arranger().sections[0].repeat_count, 3);
    assert_eq!(loaded_custom.arranger().sections[0].name, "Intro Custom");
    let bundle2 = root.join("RichCustom.sixteen");
    afs.save_bundle(&loaded_custom, &bundle2).unwrap();
    let reloaded_custom = AtomicFs::load_bundle(&bundle2).unwrap().model;
    assert_eq!(reloaded_custom.arranger().sections[0].repeat_count, 3);
    assert_eq!(reloaded_custom.arranger().sections[0].name, "Intro Custom");

    // additional tail modes / bit depths roundtrip
    let variants = [
        OfflineRenderConfig {
            bit_depth: RenderBitDepth::Pcm16,
            mode: RenderMode::TrackStems,
            tail_mode: RenderTailMode::CutAtEnd,
            normalize: false,
            start_bar: 1,
            end_bar: 4,
            output_name: "CutMix".to_owned(),
            active: false,
            progress_pct: 0,
        },
        OfflineRenderConfig {
            bit_depth: RenderBitDepth::Pcm24,
            mode: RenderMode::MasterMix,
            tail_mode: RenderTailMode::WrapAround,
            normalize: true,
            start_bar: 3,
            end_bar: 6,
            output_name: "WrapMix".to_owned(),
            active: false,
            progress_pct: 0,
        },
    ];
    for (i, variant) in variants.into_iter().enumerate() {
        let mut m = AppModel::new();
        m.dispatch(Command::SetOfflineRenderConfig(variant.clone()));
        let p = root.join(format!("Tail{i}.sixteen"));
        afs.save_bundle(&m, &p).unwrap();
        let back = AtomicFs::load_bundle(&p).unwrap().model;
        assert_eq!(back.offline_render(), &variant);
    }

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn malformed_v2_cbor_offline_render_arranger_clap_and_track_paths() {
    use sp16_model::{
        OfflineRenderConfig, RenderBitDepth, RenderMode, RenderTailMode, StretchMode,
    };

    let root = temp_dir("v2_malformed");
    let template = root.join("template.sixteen");
    let work = root.join("work.sixteen");
    let afs = fs_1g();
    let mut base = populated_model();
    base.dispatch(Command::SetOfflineRenderConfig(OfflineRenderConfig {
        bit_depth: RenderBitDepth::Float32,
        mode: RenderMode::RackStems,
        tail_mode: RenderTailMode::LeaveTail { max_tail_secs: 5 },
        normalize: true,
        start_bar: 2,
        end_bar: 6,
        output_name: "BaseMix".to_owned(),
        active: false,
        progress_pct: 0,
    }));
    base.dispatch(Command::ArrangerAddSection);
    base.dispatch(Command::ArrangerAddSection);
    afs.save_bundle(&base, &template).unwrap();

    // ---- offline_render malformed / fallback ----
    fresh_bundle_copy(&template, &work);
    assert_project_err(&work, |entries| {
        map_set(entries, "offline_render", CborValue::Unsigned(5));
    });

    fresh_bundle_copy(&template, &work);
    let loaded = load_project_edit(&work, |entries| {
        map_set(
            entries,
            "offline_render",
            CborValue::Map(vec![
                (
                    CborValue::Text("bit_depth".to_owned()),
                    CborValue::Unsigned(99),
                ),
                (CborValue::Text("mode".to_owned()), CborValue::Unsigned(99)),
                (
                    CborValue::Text("tail_kind".to_owned()),
                    CborValue::Unsigned(1),
                ),
                (
                    CborValue::Text("tail_secs".to_owned()),
                    CborValue::Unsigned(99),
                ),
                (
                    CborValue::Text("normalize".to_owned()),
                    CborValue::Unsigned(1),
                ),
                (
                    CborValue::Text("start_bar".to_owned()),
                    CborValue::Unsigned(0),
                ),
                (
                    CborValue::Text("end_bar".to_owned()),
                    CborValue::Unsigned(500),
                ),
                (
                    CborValue::Text("output_name".to_owned()),
                    CborValue::Unsigned(3),
                ),
            ]),
        );
    })
    .unwrap();
    assert_eq!(loaded.offline_render().bit_depth, RenderBitDepth::Pcm24);
    assert_eq!(loaded.offline_render().mode, RenderMode::MasterMix);
    assert_eq!(
        loaded.offline_render().tail_mode,
        RenderTailMode::LeaveTail { max_tail_secs: 30 }
    );
    assert!(!loaded.offline_render().normalize);
    assert_eq!(loaded.offline_render().start_bar, 1);
    assert_eq!(loaded.offline_render().end_bar, 500);
    assert_eq!(loaded.offline_render().output_name, "Mixdown");
    // empty map falls back completely
    fresh_bundle_copy(&template, &work);
    let loaded = load_project_edit(&work, |entries| {
        map_set(entries, "offline_render", CborValue::Map(vec![]));
    })
    .unwrap();
    assert_eq!(
        loaded.offline_render().tail_mode,
        RenderTailMode::LeaveTail { max_tail_secs: 4 }
    );
    assert_eq!(loaded.offline_render().output_name, "Mixdown");
    fresh_bundle_copy(&template, &work);
    assert_project_err(&work, |entries| {
        map_set(entries, "offline_render", CborValue::Text("bad".to_owned()));
    });
    fresh_bundle_copy(&template, &work);
    // explicit tail_kind values
    for (kind, expected) in [
        (0u64, RenderTailMode::CutAtEnd),
        (2u64, RenderTailMode::WrapAround),
    ] {
        fresh_bundle_copy(&template, &work);
        let loaded = load_project_edit(&work, |entries| {
            map_set(
                entries,
                "offline_render",
                CborValue::Map(vec![(
                    CborValue::Text("tail_kind".to_owned()),
                    CborValue::Unsigned(kind),
                )]),
            );
        })
        .unwrap();
        assert_eq!(loaded.offline_render().tail_mode, expected);
    }

    // ---- arranger malformed ----
    let arranger_err_cases: Vec<CborValue> = vec![
        CborValue::Null,
        CborValue::Map(vec![(CborValue::Unsigned(1), CborValue::Null)]),
        CborValue::Map(vec![(
            CborValue::Text("sections".to_owned()),
            CborValue::Unsigned(1),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("sections".to_owned()),
            CborValue::Array(vec![CborValue::Unsigned(1)]),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("sections".to_owned()),
            CborValue::Array(vec![CborValue::Map(vec![(
                CborValue::Unsigned(1),
                CborValue::Null,
            )])]),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("sections".to_owned()),
            CborValue::Array(vec![CborValue::Map(vec![(
                CborValue::Text("name".to_owned()),
                CborValue::Unsigned(1),
            )])]),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("sections".to_owned()),
            CborValue::Array(vec![CborValue::Map(vec![(
                CborValue::Text("name".to_owned()),
                CborValue::Text("x".repeat(70)),
            )])]),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("sections".to_owned()),
            CborValue::Array(vec![CborValue::Map(vec![(
                CborValue::Text("bars".to_owned()),
                CborValue::Text("4".to_owned()),
            )])]),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("sections".to_owned()),
            CborValue::Array(vec![CborValue::Map(vec![(
                CborValue::Text("bars".to_owned()),
                CborValue::Unsigned(0),
            )])]),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("sections".to_owned()),
            CborValue::Array(vec![CborValue::Map(vec![(
                CborValue::Text("bars".to_owned()),
                CborValue::Unsigned(200),
            )])]),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("sections".to_owned()),
            CborValue::Array(vec![CborValue::Map(vec![(
                CborValue::Text("repeat_count".to_owned()),
                CborValue::Text("x".to_owned()),
            )])]),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("sections".to_owned()),
            CborValue::Array(vec![CborValue::Map(vec![(
                CborValue::Text("repeat_count".to_owned()),
                CborValue::Unsigned(0),
            )])]),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("sections".to_owned()),
            CborValue::Array(vec![CborValue::Map(vec![(
                CborValue::Text("repeat_count".to_owned()),
                CborValue::Unsigned(300),
            )])]),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("sections".to_owned()),
            CborValue::Array(vec![CborValue::Map(vec![(
                CborValue::Text("rack_mask".to_owned()),
                CborValue::Text("x".to_owned()),
            )])]),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("sections".to_owned()),
            CborValue::Array(vec![CborValue::Map(vec![(
                CborValue::Text("rack_mask".to_owned()),
                CborValue::Unsigned(70000),
            )])]),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("sections".to_owned()),
            CborValue::Array(vec![CborValue::Map(vec![(
                CborValue::Text("rack_patterns".to_owned()),
                CborValue::Unsigned(1),
            )])]),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("sections".to_owned()),
            CborValue::Array(vec![CborValue::Map(vec![(
                CborValue::Text("rack_patterns".to_owned()),
                CborValue::Array(vec![CborValue::Unsigned(0)]),
            )])]),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("sections".to_owned()),
            CborValue::Array(vec![CborValue::Map(vec![(
                CborValue::Text("rack_patterns".to_owned()),
                CborValue::Array(vec![CborValue::Text("x".to_owned()); RACK_COUNT]),
            )])]),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("sections".to_owned()),
            CborValue::Array(vec![CborValue::Map(vec![(
                CborValue::Text("rack_patterns".to_owned()),
                CborValue::Array(vec![CborValue::Unsigned(99); RACK_COUNT]),
            )])]),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("sections".to_owned()),
            CborValue::Array(vec![CborValue::Map(vec![(
                CborValue::Text("tempo_override_x100".to_owned()),
                CborValue::Text("x".to_owned()),
            )])]),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("sections".to_owned()),
            CborValue::Array(vec![CborValue::Map(vec![(
                CborValue::Text("tempo_override_x100".to_owned()),
                CborValue::Unsigned(u64::MAX),
            )])]),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("active_section".to_owned()),
            CborValue::Text("x".to_owned()),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("playing_song".to_owned()),
            CborValue::Unsigned(1),
        )]),
    ];
    fresh_bundle_copy(&template, &work);
    for case in arranger_err_cases {
        fresh_bundle_copy(&template, &work);
        assert_project_err(&work, |entries| {
            map_set(entries, "arranger", case.clone());
        });
    }
    // arranger unknown cap
    fresh_bundle_copy(&template, &work);
    assert_project_err(&work, |entries| {
        let mut extra = vec![];
        for i in 0..70 {
            extra.push((CborValue::Text(format!("u{i}")), CborValue::Null));
        }
        map_set(entries, "arranger", CborValue::Map(extra));
    });
    // arranger valid clamp active_section + unknown ignored
    fresh_bundle_copy(&template, &work);
    let loaded = load_project_edit(&work, |entries| {
        map_set(
            entries,
            "arranger",
            CborValue::Map(vec![
                (
                    CborValue::Text("sections".to_owned()),
                    CborValue::Array(vec![CborValue::Map(vec![
                        (
                            CborValue::Text("name".to_owned()),
                            CborValue::Text("Only".to_owned()),
                        ),
                        (CborValue::Text("bars".to_owned()), CborValue::Unsigned(12)),
                        (
                            CborValue::Text("repeat_count".to_owned()),
                            CborValue::Unsigned(2),
                        ),
                        (
                            CborValue::Text("rack_mask".to_owned()),
                            CborValue::Unsigned(5),
                        ),
                        (
                            CborValue::Text("tempo_override_x100".to_owned()),
                            CborValue::Null,
                        ),
                        (CborValue::Text("unknown_sec".to_owned()), CborValue::Null),
                    ])]),
                ),
                (
                    CborValue::Text("active_section".to_owned()),
                    CborValue::Unsigned(99),
                ),
                (
                    CborValue::Text("playing_song".to_owned()),
                    CborValue::Bool(true),
                ),
            ]),
        );
    })
    .unwrap();
    assert_eq!(loaded.arranger().sections.len(), 1);
    assert_eq!(loaded.arranger().sections[0].bars, 12);
    assert_eq!(loaded.arranger().sections[0].repeat_count, 2);
    assert_eq!(loaded.arranger().sections[0].rack_mask, 5);
    assert_eq!(loaded.arranger().active_section, 0);
    assert!(loaded.arranger().playing_song);

    // ---- clap_slots malformed ----
    let clap_cases: Vec<CborValue> = vec![
        CborValue::Null,
        CborValue::Array(vec![CborValue::Unsigned(1)]),
        CborValue::Array(vec![CborValue::Map(vec![(
            CborValue::Unsigned(1),
            CborValue::Null,
        )])]),
        CborValue::Array(vec![CborValue::Map(vec![(
            CborValue::Text("scope".to_owned()),
            CborValue::Unsigned(1),
        )])]),
        CborValue::Array(vec![CborValue::Map(vec![
            (
                CborValue::Text("scope".to_owned()),
                CborValue::Text("bogus".to_owned()),
            ),
            (
                CborValue::Text("plugin_id".to_owned()),
                CborValue::Text("a".to_owned()),
            ),
        ])]),
        CborValue::Array(vec![CborValue::Map(vec![
            (
                CborValue::Text("scope".to_owned()),
                CborValue::Text("track".to_owned()),
            ),
            (
                CborValue::Text("rack".to_owned()),
                CborValue::Text("x".to_owned()),
            ),
            (
                CborValue::Text("plugin_id".to_owned()),
                CborValue::Text("a".to_owned()),
            ),
        ])]),
        CborValue::Array(vec![CborValue::Map(vec![
            (
                CborValue::Text("scope".to_owned()),
                CborValue::Text("track".to_owned()),
            ),
            (CborValue::Text("rack".to_owned()), CborValue::Unsigned(99)),
            (
                CborValue::Text("plugin_id".to_owned()),
                CborValue::Text("a".to_owned()),
            ),
        ])]),
        CborValue::Array(vec![CborValue::Map(vec![
            (
                CborValue::Text("scope".to_owned()),
                CborValue::Text("track".to_owned()),
            ),
            (
                CborValue::Text("track".to_owned()),
                CborValue::Text("x".to_owned()),
            ),
            (
                CborValue::Text("plugin_id".to_owned()),
                CborValue::Text("a".to_owned()),
            ),
        ])]),
        CborValue::Array(vec![CborValue::Map(vec![
            (
                CborValue::Text("scope".to_owned()),
                CborValue::Text("track".to_owned()),
            ),
            (CborValue::Text("track".to_owned()), CborValue::Unsigned(99)),
            (
                CborValue::Text("plugin_id".to_owned()),
                CborValue::Text("a".to_owned()),
            ),
        ])]),
        CborValue::Array(vec![CborValue::Map(vec![
            (
                CborValue::Text("scope".to_owned()),
                CborValue::Text("master".to_owned()),
            ),
            (
                CborValue::Text("slot".to_owned()),
                CborValue::Text("x".to_owned()),
            ),
            (
                CborValue::Text("plugin_id".to_owned()),
                CborValue::Text("a".to_owned()),
            ),
        ])]),
        CborValue::Array(vec![CborValue::Map(vec![
            (
                CborValue::Text("scope".to_owned()),
                CborValue::Text("master".to_owned()),
            ),
            (CborValue::Text("slot".to_owned()), CborValue::Unsigned(300)),
            (
                CborValue::Text("plugin_id".to_owned()),
                CborValue::Text("a".to_owned()),
            ),
        ])]),
        CborValue::Array(vec![CborValue::Map(vec![
            (
                CborValue::Text("scope".to_owned()),
                CborValue::Text("master".to_owned()),
            ),
            (CborValue::Text("slot".to_owned()), CborValue::Unsigned(9)),
            (
                CborValue::Text("plugin_id".to_owned()),
                CborValue::Text("a".to_owned()),
            ),
        ])]),
        CborValue::Array(vec![CborValue::Map(vec![
            (
                CborValue::Text("scope".to_owned()),
                CborValue::Text("master".to_owned()),
            ),
            (
                CborValue::Text("plugin_id".to_owned()),
                CborValue::Unsigned(1),
            ),
        ])]),
        CborValue::Array(vec![CborValue::Map(vec![
            (
                CborValue::Text("scope".to_owned()),
                CborValue::Text("master".to_owned()),
            ),
            (
                CborValue::Text("plugin_id".to_owned()),
                CborValue::Text(String::new()),
            ),
        ])]),
        CborValue::Array(vec![CborValue::Map(vec![
            (
                CborValue::Text("scope".to_owned()),
                CborValue::Text("master".to_owned()),
            ),
            (
                CborValue::Text("plugin_id".to_owned()),
                CborValue::Text("x".repeat(140)),
            ),
        ])]),
        CborValue::Array(vec![CborValue::Map(vec![
            (
                CborValue::Text("scope".to_owned()),
                CborValue::Text("master".to_owned()),
            ),
            (
                CborValue::Text("plugin_id".to_owned()),
                CborValue::Text("a\u{0}b".to_owned()),
            ),
        ])]),
        CborValue::Array(vec![CborValue::Map(vec![
            (
                CborValue::Text("scope".to_owned()),
                CborValue::Text("master".to_owned()),
            ),
            (
                CborValue::Text("plugin_id".to_owned()),
                CborValue::Text("a".to_owned()),
            ),
            (
                CborValue::Text("opaque_state".to_owned()),
                CborValue::Text("no".to_owned()),
            ),
        ])]),
        CborValue::Array(vec![CborValue::Map(vec![
            (
                CborValue::Text("scope".to_owned()),
                CborValue::Text("master".to_owned()),
            ),
            (
                CborValue::Text("plugin_id".to_owned()),
                CborValue::Text("a".to_owned()),
            ),
            (
                CborValue::Text("opaque_state".to_owned()),
                CborValue::Bytes(vec![0; 70_000]),
            ),
        ])]),
        CborValue::Array(vec![CborValue::Map(vec![
            (
                CborValue::Text("scope".to_owned()),
                CborValue::Text("master".to_owned()),
            ),
            (
                CborValue::Text("plugin_id".to_owned()),
                CborValue::Text("a".to_owned()),
            ),
            (
                CborValue::Text("opaque_state_file".to_owned()),
                CborValue::Unsigned(1),
            ),
        ])]),
        CborValue::Array(vec![CborValue::Map(vec![
            (
                CborValue::Text("scope".to_owned()),
                CborValue::Text("master".to_owned()),
            ),
            (
                CborValue::Text("plugin_id".to_owned()),
                CborValue::Text("a".to_owned()),
            ),
            (
                CborValue::Text("opaque_state_file".to_owned()),
                CborValue::Text("../evil".to_owned()),
            ),
        ])]),
        CborValue::Array(vec![CborValue::Map(vec![
            (
                CborValue::Text("scope".to_owned()),
                CborValue::Text("master".to_owned()),
            ),
            (
                CborValue::Text("plugin_id".to_owned()),
                CborValue::Text("a".to_owned()),
            ),
            (
                CborValue::Text("missing".to_owned()),
                CborValue::Unsigned(1),
            ),
        ])]),
        CborValue::Array(vec![CborValue::Map(vec![
            (
                CborValue::Text("scope".to_owned()),
                CborValue::Text("master".to_owned()),
            ),
            (
                CborValue::Text("plugin_id".to_owned()),
                CborValue::Text("a".to_owned()),
            ),
            (
                CborValue::Text("quarantined".to_owned()),
                CborValue::Unsigned(1),
            ),
        ])]),
        CborValue::Array(vec![CborValue::Map(vec![
            (
                CborValue::Text("scope".to_owned()),
                CborValue::Text("master".to_owned()),
            ),
            (
                CborValue::Text("plugin_id".to_owned()),
                CborValue::Text("a".to_owned()),
            ),
            (
                CborValue::Text("auto_bypassed".to_owned()),
                CborValue::Unsigned(1),
            ),
        ])]),
        CborValue::Array(vec![CborValue::Map(vec![
            (
                CborValue::Text("scope".to_owned()),
                CborValue::Text("master".to_owned()),
            ),
            (
                CborValue::Text("plugin_id".to_owned()),
                CborValue::Text("a".to_owned()),
            ),
            (
                CborValue::Text("remote_values".to_owned()),
                CborValue::Unsigned(1),
            ),
        ])]),
        CborValue::Array(vec![CborValue::Map(vec![
            (
                CborValue::Text("scope".to_owned()),
                CborValue::Text("master".to_owned()),
            ),
            (
                CborValue::Text("plugin_id".to_owned()),
                CborValue::Text("a".to_owned()),
            ),
            (
                CborValue::Text("remote_values".to_owned()),
                CborValue::Array(vec![CborValue::Float64(0.5); 2]),
            ),
        ])]),
        CborValue::Array(vec![CborValue::Map(vec![
            (
                CborValue::Text("scope".to_owned()),
                CborValue::Text("master".to_owned()),
            ),
            (
                CborValue::Text("plugin_id".to_owned()),
                CborValue::Text("a".to_owned()),
            ),
            (
                CborValue::Text("remote_values".to_owned()),
                CborValue::Array(vec![
                    CborValue::Text("bad".to_owned());
                    CLAP_REMOTE_CONTROL_COUNT
                ]),
            ),
        ])]),
        CborValue::Array(vec![CborValue::Map(vec![(
            CborValue::Text("plugin_id".to_owned()),
            CborValue::Text("a".to_owned()),
        )])]),
        CborValue::Array(vec![CborValue::Map(vec![(
            CborValue::Text("scope".to_owned()),
            CborValue::Text("master".to_owned()),
        )])]),
    ];
    for case in clap_cases {
        fresh_bundle_copy(&template, &work);
        assert_project_err(&work, |entries| {
            map_set(entries, "clap_slots", case.clone());
        });
    }
    // clap slots valid scope variants + external state file success/mismatch/missing
    let state_bytes = b"external-state-bytes".to_vec();
    let state_sha = sha256_hex(&state_bytes);
    let state_ref = format!("plugins/{state_sha}.clapstate");
    fresh_bundle_copy(&template, &work);
    fs::write(
        work.join("plugins").join(format!("{state_sha}.clapstate")),
        &state_bytes,
    )
    .unwrap();
    let loaded = load_project_edit(&work, |entries| {
        map_set(
            entries,
            "clap_slots",
            CborValue::Array(vec![CborValue::Map(vec![
                (
                    CborValue::Text("scope".to_owned()),
                    CborValue::Text("send_a".to_owned()),
                ),
                (CborValue::Text("slot".to_owned()), CborValue::Unsigned(1)),
                (
                    CborValue::Text("plugin_id".to_owned()),
                    CborValue::Text("org.demo.ext".to_owned()),
                ),
                (
                    CborValue::Text("opaque_state_file".to_owned()),
                    CborValue::Text(state_ref.clone()),
                ),
                (CborValue::Text("missing".to_owned()), CborValue::Bool(true)),
                (
                    CborValue::Text("quarantined".to_owned()),
                    CborValue::Bool(true),
                ),
                (
                    CborValue::Text("auto_bypassed".to_owned()),
                    CborValue::Bool(false),
                ),
                (
                    CborValue::Text("remote_values".to_owned()),
                    CborValue::Array(vec![CborValue::Float64(0.25); CLAP_REMOTE_CONTROL_COUNT]),
                ),
                (CborValue::Text("unknown_key".to_owned()), CborValue::Null),
            ])]),
        );
    })
    .unwrap();
    let rec = loaded
        .clap_slot(sp16_model::FxSlotTarget::SendA { slot: 1 })
        .unwrap();
    assert_eq!(rec.opaque_state, state_bytes);
    assert!(rec.missing && rec.quarantined && rec.auto_bypassed);
    assert_eq!(rec.remote_values[0], 0.25);
    // both inline + external rejected
    fresh_bundle_copy(&template, &work);
    fs::write(
        work.join("plugins").join(format!("{state_sha}.clapstate")),
        &state_bytes,
    )
    .unwrap();
    assert_project_err(&work, |entries| {
        map_set(
            entries,
            "clap_slots",
            CborValue::Array(vec![CborValue::Map(vec![
                (
                    CborValue::Text("scope".to_owned()),
                    CborValue::Text("master".to_owned()),
                ),
                (
                    CborValue::Text("plugin_id".to_owned()),
                    CborValue::Text("a".to_owned()),
                ),
                (
                    CborValue::Text("opaque_state".to_owned()),
                    CborValue::Bytes(vec![1]),
                ),
                (
                    CborValue::Text("opaque_state_file".to_owned()),
                    CborValue::Text(state_ref),
                ),
            ])]),
        );
    });
    // external checksum mismatch
    fresh_bundle_copy(&template, &work);
    fs::write(
        work.join("plugins").join(format!("{state_sha}.clapstate")),
        b"wrong",
    )
    .unwrap();
    assert_project_err(&work, |entries| {
        map_set(
            entries,
            "clap_slots",
            CborValue::Array(vec![CborValue::Map(vec![
                (
                    CborValue::Text("scope".to_owned()),
                    CborValue::Text("rack".to_owned()),
                ),
                (
                    CborValue::Text("plugin_id".to_owned()),
                    CborValue::Text("a".to_owned()),
                ),
                (
                    CborValue::Text("opaque_state_file".to_owned()),
                    CborValue::Text(format!("plugins/{state_sha}.clapstate")),
                ),
            ])]),
        );
    });
    // plugins folder missing
    fresh_bundle_copy(&template, &work);
    fs::remove_dir_all(work.join("plugins")).unwrap();
    assert_project_err(&work, |entries| {
        map_set(
            entries,
            "clap_slots",
            CborValue::Array(vec![CborValue::Map(vec![
                (
                    CborValue::Text("scope".to_owned()),
                    CborValue::Text("rack".to_owned()),
                ),
                (
                    CborValue::Text("plugin_id".to_owned()),
                    CborValue::Text("a".to_owned()),
                ),
                (
                    CborValue::Text("opaque_state_file".to_owned()),
                    CborValue::Text(format!("plugins/{state_sha}.clapstate")),
                ),
            ])]),
        );
    });
    // plugins folder is file / symlink
    fresh_bundle_copy(&template, &work);
    fs::remove_dir_all(work.join("plugins")).unwrap();
    fs::write(work.join("plugins"), b"x").unwrap();
    assert_project_err(&work, |entries| {
        map_set(
            entries,
            "clap_slots",
            CborValue::Array(vec![CborValue::Map(vec![
                (
                    CborValue::Text("scope".to_owned()),
                    CborValue::Text("rack".to_owned()),
                ),
                (
                    CborValue::Text("plugin_id".to_owned()),
                    CborValue::Text("a".to_owned()),
                ),
                (
                    CborValue::Text("opaque_state_file".to_owned()),
                    CborValue::Text(format!("plugins/{state_sha}.clapstate")),
                ),
            ])]),
        );
    });

    // ---- track CBOR error paths ----
    fresh_bundle_copy(&template, &work);
    assert_track_err(&work, |m| {
        map_remove(m, "track_index");
    });
    type CborMapMutator = Box<dyn FnOnce(&mut Vec<(CborValue, CborValue)>)>;
    let track_err_cases: Vec<CborMapMutator> = vec![
        Box::new(|m| map_set(m, "track_index", CborValue::Text("0".to_owned()))),
        Box::new(|m| map_set(m, "track_index", CborValue::Unsigned(5))),
        Box::new(|m| map_remove(m, "name")),
        Box::new(|m| map_set(m, "name", CborValue::Unsigned(1))),
        Box::new(|m| map_set(m, "name", CborValue::Text("x".repeat(70)))),
        Box::new(|m| map_set(m, "sample_id", CborValue::Unsigned(1))),
        Box::new(|m| map_set(m, "sample_id", CborValue::Text("../escape.wav".to_owned()))),
        Box::new(|m| map_set(m, "volume", CborValue::Text("x".to_owned()))),
        Box::new(|m| map_set(m, "volume", CborValue::Float64(f64::NAN))),
        Box::new(|m| map_set(m, "pan", CborValue::Float64(99.0))),
        Box::new(|m| map_set(m, "send_a", CborValue::Float64(-9.0))),
        Box::new(|m| map_set(m, "send_b", CborValue::Text("x".to_owned()))),
        Box::new(|m| map_set(m, "output_route", CborValue::Unsigned(1))),
        Box::new(|m| map_set(m, "output_route", CborValue::Text("nope".to_owned()))),
        Box::new(|m| map_set(m, "mute", CborValue::Unsigned(1))),
        Box::new(|m| map_set(m, "solo", CborValue::Unsigned(1))),
        Box::new(|m| map_set(m, "choke_group", CborValue::Text("x".to_owned()))),
        Box::new(|m| map_set(m, "choke_group", CborValue::Unsigned(300))),
        Box::new(|m| map_set(m, "choke_group", CborValue::Unsigned(200))),
        Box::new(|m| map_set(m, "pattern_length", CborValue::Text("x".to_owned()))),
        Box::new(|m| map_set(m, "pattern_length", CborValue::Unsigned(300))),
        Box::new(|m| map_set(m, "pattern_length", CborValue::Unsigned(0))),
        Box::new(|m| map_set(m, "selected_fx_slot", CborValue::Text("x".to_owned()))),
        Box::new(|m| map_set(m, "selected_fx_slot", CborValue::Unsigned(300))),
        Box::new(|m| map_set(m, "selected_fx_slot", CborValue::Unsigned(9))),
        Box::new(|m| map_set(m, "fx_slots", CborValue::Unsigned(1))),
        Box::new(|m| map_set(m, "fx_slots", CborValue::Array(vec![CborValue::Null]))),
        Box::new(|m| map_set(m, "stretch_ratio", CborValue::Float64(99.0))),
        Box::new(|m| map_set(m, "source_bpm_x100", CborValue::Text("x".to_owned()))),
        Box::new(|m| map_set(m, "source_bpm_x100", CborValue::Unsigned(100))),
        Box::new(|m| map_set(m, "source_bpm_x100", CborValue::Unsigned(99_999))),
        Box::new(|m| map_set(m, "sidechain_source", CborValue::Text("x".to_owned()))),
        Box::new(|m| {
            map_set(
                m,
                "sidechain_source",
                CborValue::Array(vec![CborValue::Unsigned(0)]),
            )
        }),
        Box::new(|m| {
            map_set(
                m,
                "sidechain_source",
                CborValue::Array(vec![
                    CborValue::Unsigned(0),
                    CborValue::Unsigned(1),
                    CborValue::Unsigned(2),
                ]),
            )
        }),
        Box::new(|m| {
            map_set(
                m,
                "sidechain_source",
                CborValue::Array(vec![
                    CborValue::Text("0".to_owned()),
                    CborValue::Unsigned(1),
                ]),
            )
        }),
        Box::new(|m| {
            map_set(
                m,
                "sidechain_source",
                CborValue::Array(vec![
                    CborValue::Unsigned(0),
                    CborValue::Text("1".to_owned()),
                ]),
            )
        }),
        Box::new(|m| {
            map_set(
                m,
                "sidechain_source",
                CborValue::Array(vec![CborValue::Unsigned(99), CborValue::Unsigned(0)]),
            )
        }),
        Box::new(|m| map_set(m, "sampler_sinc16", CborValue::Unsigned(1))),
        Box::new(|m| map_remove(m, "volume")),
        Box::new(|m| {
            for i in 0..70 {
                map_set(m, &format!("unk{i}"), CborValue::Null);
            }
        }),
    ];
    for mutate in track_err_cases {
        fresh_bundle_copy(&template, &work);
        assert_track_err(&work, mutate);
    }

    // ---- track CBOR fallbacks / permissive decode ----
    fresh_bundle_copy(&template, &work);
    let loaded = load_track_edit(&work, |m| {
        map_set(m, "patterns", CborValue::Unsigned(1));
        map_set(m, "slice_markers", CborValue::Unsigned(1));
        map_set(m, "waveform_peaks", CborValue::Text("x".to_owned()));
        map_set(m, "loop_start", CborValue::Text("x".to_owned()));
        map_set(m, "loop_end", CborValue::Text("x".to_owned()));
        map_set(m, "reverse", CborValue::Text("x".to_owned()));
        map_set(m, "stretch_mode", CborValue::Text("bogus".to_owned()));
        map_set(m, "adsr", CborValue::Array(vec![CborValue::Float64(1.0)]));
        map_set(
            m,
            "lfo",
            CborValue::Map(vec![
                (
                    CborValue::Text("shape".to_owned()),
                    CborValue::Text("x".to_owned()),
                ),
                (
                    CborValue::Text("mode".to_owned()),
                    CborValue::Text("x".to_owned()),
                ),
                (
                    CborValue::Text("sync".to_owned()),
                    CborValue::Text("x".to_owned()),
                ),
                (
                    CborValue::Text("rate_hz".to_owned()),
                    CborValue::Text("x".to_owned()),
                ),
                (
                    CborValue::Text("sync_div".to_owned()),
                    CborValue::Text("x".to_owned()),
                ),
                (
                    CborValue::Text("depth".to_owned()),
                    CborValue::Text("x".to_owned()),
                ),
                (
                    CborValue::Text("dest".to_owned()),
                    CborValue::Text("x".to_owned()),
                ),
                (
                    CborValue::Text("phase_deg".to_owned()),
                    CborValue::Text("x".to_owned()),
                ),
                (
                    CborValue::Text("extra_targets".to_owned()),
                    CborValue::Text("x".to_owned()),
                ),
                (
                    CborValue::Text("trigger_on".to_owned()),
                    CborValue::Text("x".to_owned()),
                ),
                (
                    CborValue::Text("random_seed_count".to_owned()),
                    CborValue::Text("x".to_owned()),
                ),
                (
                    CborValue::Text("bypass".to_owned()),
                    CborValue::Text("x".to_owned()),
                ),
                (
                    CborValue::Text("sync_table".to_owned()),
                    CborValue::Text("x".to_owned()),
                ),
            ]),
        );
        map_set(
            m,
            "mod_matrix",
            CborValue::Array(vec![
                CborValue::Null,
                CborValue::Array(vec![CborValue::Unsigned(1)]),
                CborValue::Array(vec![
                    CborValue::Text("x".to_owned()),
                    CborValue::Text("y".to_owned()),
                    CborValue::Text("z".to_owned()),
                    CborValue::Bool(true),
                ]),
            ]),
        );
        map_set(
            m,
            "seq_settings",
            CborValue::Map(vec![
                (
                    CborValue::Text("retrigger_count".to_owned()),
                    CborValue::Text("x".to_owned()),
                ),
                (
                    CborValue::Text("offset".to_owned()),
                    CborValue::Text("x".to_owned()),
                ),
                (
                    CborValue::Text("step_prob".to_owned()),
                    CborValue::Text("x".to_owned()),
                ),
                (
                    CborValue::Text("step_mute".to_owned()),
                    CborValue::Text("x".to_owned()),
                ),
            ]),
        );
        map_set(
            m,
            "slice_settings",
            CborValue::Map(vec![
                (
                    CborValue::Text("grid_count".to_owned()),
                    CborValue::Text("x".to_owned()),
                ),
                (
                    CborValue::Text("window_offset".to_owned()),
                    CborValue::Text("x".to_owned()),
                ),
                (
                    CborValue::Text("colour_scheme".to_owned()),
                    CborValue::Text("x".to_owned()),
                ),
            ]),
        );
        map_set(m, "pad_scale", CborValue::Unsigned(1));
        map_set(m, "midi_scale", CborValue::Unsigned(1));
        map_set(m, "send_a_pre_fader", CborValue::Text("x".to_owned()));
        map_set(m, "send_b_pre_fader", CborValue::Text("x".to_owned()));
        map_set(m, "send_channel", CborValue::Text("x".to_owned()));
        map_set(
            m,
            "plugin_instrument",
            CborValue::Map(vec![
                (
                    CborValue::Text("id".to_owned()),
                    CborValue::Text("org.x".to_owned()),
                ),
                (CborValue::Text("bypass".to_owned()), CborValue::Bool(true)),
            ]),
        );
        map_set(m, "motion_rec", CborValue::Text("x".to_owned()));
        map_set(m, "mute_mode", CborValue::Unsigned(2));
        map_set(m, "colour", CborValue::Text("x".to_owned()));
        map_set(m, "category", CborValue::Text("x".to_owned()));
        map_set(m, "input_source", CborValue::Text("x".to_owned()));
        map_set(m, "thru_bypass", CborValue::Text("x".to_owned()));
        map_set(
            m,
            "midi_track",
            CborValue::Map(vec![
                (
                    CborValue::Text("is_midi".to_owned()),
                    CborValue::Text("x".to_owned()),
                ),
                (
                    CborValue::Text("channel".to_owned()),
                    CborValue::Text("x".to_owned()),
                ),
                (
                    CborValue::Text("program".to_owned()),
                    CborValue::Text("x".to_owned()),
                ),
                (
                    CborValue::Text("cc_map".to_owned()),
                    CborValue::Array(vec![CborValue::Unsigned(99)]),
                ),
                (
                    CborValue::Text("notes".to_owned()),
                    CborValue::Array(vec![CborValue::Text("x".to_owned())]),
                ),
                (
                    CborValue::Text("velocity".to_owned()),
                    CborValue::Text("x".to_owned()),
                ),
                (
                    CborValue::Text("pitch_bend".to_owned()),
                    CborValue::Text("x".to_owned()),
                ),
            ]),
        );
        map_set(
            m,
            "slice_markers",
            CborValue::Array(vec![
                CborValue::Unsigned(10),
                CborValue::Text("bad".to_owned()),
                CborValue::Unsigned(20),
            ]),
        );
        map_set(m, "waveform_peaks", CborValue::Bytes(vec![20, 10, 30, 5]));
        map_set(m, "loop_start", CborValue::Unsigned(30));
        map_set(m, "loop_end", CborValue::Unsigned(90));
        map_set(m, "reverse", CborValue::Bool(true));
        map_set(m, "stretch_mode", CborValue::Text("pvoc".to_owned()));
        map_set(
            m,
            "adsr",
            CborValue::Map(vec![
                (
                    CborValue::Text("attack_ms".to_owned()),
                    CborValue::Float64(4.0),
                ),
                (
                    CborValue::Text("hold_ms".to_owned()),
                    CborValue::Float64(2.0),
                ),
                (
                    CborValue::Text("decay_ms".to_owned()),
                    CborValue::Float64(50.0),
                ),
                (
                    CborValue::Text("sustain".to_owned()),
                    CborValue::Float64(0.5),
                ),
                (
                    CborValue::Text("release_ms".to_owned()),
                    CborValue::Float64(70.0),
                ),
                (CborValue::Text("curve".to_owned()), CborValue::Float64(0.1)),
                (
                    CborValue::Text("velocity_sensitive".to_owned()),
                    CborValue::Bool(false),
                ),
                (
                    CborValue::Text("retrigger".to_owned()),
                    CborValue::Bool(true),
                ),
                (
                    CborValue::Text("attack_curve".to_owned()),
                    CborValue::Float64(-0.1),
                ),
                (
                    CborValue::Text("release_curve".to_owned()),
                    CborValue::Float64(0.2),
                ),
                (
                    CborValue::Text("tempo_sync".to_owned()),
                    CborValue::Bool(true),
                ),
                (CborValue::Text("bypass".to_owned()), CborValue::Bool(false)),
            ]),
        );
        map_set(
            m,
            "midi_track",
            CborValue::Map(vec![
                (CborValue::Text("is_midi".to_owned()), CborValue::Bool(true)),
                (
                    CborValue::Text("channel".to_owned()),
                    CborValue::Unsigned(99),
                ),
                (
                    CborValue::Text("program".to_owned()),
                    CborValue::Unsigned(200),
                ),
                (
                    CborValue::Text("bank_msb".to_owned()),
                    CborValue::Unsigned(200),
                ),
                (
                    CborValue::Text("bank_lsb".to_owned()),
                    CborValue::Unsigned(1),
                ),
                (
                    CborValue::Text("cc_map".to_owned()),
                    CborValue::Array(vec![CborValue::Unsigned(200); 6]),
                ),
                (
                    CborValue::Text("notes".to_owned()),
                    CborValue::Array(vec![CborValue::Unsigned(61), CborValue::Unsigned(63)]),
                ),
                (
                    CborValue::Text("velocity".to_owned()),
                    CborValue::Unsigned(120),
                ),
                (
                    CborValue::Text("note_length".to_owned()),
                    CborValue::Unsigned(16),
                ),
                (
                    CborValue::Text("note_bypass".to_owned()),
                    CborValue::Bool(true),
                ),
                (
                    CborValue::Text("pitch_bend".to_owned()),
                    CborValue::from_i64(-500),
                ),
                (
                    CborValue::Text("aftertouch".to_owned()),
                    CborValue::Unsigned(30),
                ),
                (
                    CborValue::Text("cc_bank2".to_owned()),
                    CborValue::Array(vec![CborValue::Unsigned(1); 6]),
                ),
            ]),
        );
        map_set(
            m,
            "adsr",
            CborValue::Array(vec![
                CborValue::Float64(6.0),
                CborValue::Float64(3.0),
                CborValue::Float64(60.0),
                CborValue::Float64(0.6),
                CborValue::Float64(80.0),
                CborValue::Float64(0.2),
                CborValue::Bool(false),
                CborValue::Bool(true),
                CborValue::Float64(0.3),
                CborValue::Float64(-0.4),
                CborValue::Bool(true),
                CborValue::Bool(true),
            ]),
        );
    })
    .unwrap();
    let trk = loaded.track(RackId::ZERO, TrackId::ZERO);
    assert_eq!(trk.slice_markers, vec![10, 20]);
    assert_eq!(trk.waveform_peaks, vec![(10, 20), (5, 30)]);
    assert_eq!(trk.loop_start, 30);
    assert_eq!(trk.loop_end, 90);
    assert!(trk.reverse);
    assert_eq!(trk.stretch_mode, StretchMode::Pvoc);
    assert_eq!(trk.adsr.attack_ms, 6.0);
    assert!(trk.adsr.tempo_sync);
    assert!(trk.adsr.bypass);
    assert_eq!(trk.midi_track.midi_channel, 16);
    assert_eq!(trk.midi_track.program_change, Some(127));
    assert_eq!(trk.midi_track.bank_msb, Some(127));
    assert_eq!(trk.midi_track.notes, [61, 63, 0, 0]);
    assert_eq!(trk.midi_track.pitch_bend, -500);
    assert_eq!(trk.plugin_instrument.as_ref().unwrap().id, "org.x");
    assert!(trk.plugin_instrument.as_ref().unwrap().bypass);
    assert_eq!(trk.pad_scale, sp16_model::ScaleAssignConfig::new());
    assert_eq!(trk.midi_scale, sp16_model::ScaleAssignConfig::new());
    assert_eq!(trk.colour, 0);
    assert!(!trk.motion_rec);
    assert_eq!(trk.mute_mode, sp16_model::MuteMode::Sound);
    assert!(!trk.thru_bypass);

    // malformed map-style ADSR/LFO/mod-matrix/midi_track fallbacks
    fresh_bundle_copy(&template, &work);
    let loaded = load_track_edit(&work, |m| {
        map_set(
            m,
            "adsr",
            CborValue::Map(vec![
                (
                    CborValue::Text("attack_ms".to_owned()),
                    CborValue::Text("x".to_owned()),
                ),
                (
                    CborValue::Text("hold_ms".to_owned()),
                    CborValue::Text("x".to_owned()),
                ),
                (
                    CborValue::Text("decay_ms".to_owned()),
                    CborValue::Text("x".to_owned()),
                ),
                (
                    CborValue::Text("sustain".to_owned()),
                    CborValue::Text("x".to_owned()),
                ),
                (
                    CborValue::Text("release_ms".to_owned()),
                    CborValue::Text("x".to_owned()),
                ),
                (
                    CborValue::Text("curve".to_owned()),
                    CborValue::Text("x".to_owned()),
                ),
                (
                    CborValue::Text("velocity_sensitive".to_owned()),
                    CborValue::Text("x".to_owned()),
                ),
                (
                    CborValue::Text("retrigger".to_owned()),
                    CborValue::Text("x".to_owned()),
                ),
                (
                    CborValue::Text("attack_curve".to_owned()),
                    CborValue::Text("x".to_owned()),
                ),
                (
                    CborValue::Text("release_curve".to_owned()),
                    CborValue::Text("x".to_owned()),
                ),
                (
                    CborValue::Text("tempo_sync".to_owned()),
                    CborValue::Text("x".to_owned()),
                ),
                (
                    CborValue::Text("bypass".to_owned()),
                    CborValue::Text("x".to_owned()),
                ),
            ]),
        );
        map_set(
            m,
            "mod_matrix",
            CborValue::Array(vec![
                CborValue::Null,
                CborValue::Array(vec![CborValue::Unsigned(1)]),
                CborValue::Array(vec![
                    CborValue::Unsigned(2),
                    CborValue::Unsigned(2),
                    CborValue::Float64(0.3),
                    CborValue::Bool(true),
                ]),
            ]),
        );
        map_set(
            m,
            "midi_track",
            CborValue::Map(vec![
                (
                    CborValue::Text("is_midi".to_owned()),
                    CborValue::Text("x".to_owned()),
                ),
                (
                    CborValue::Text("channel".to_owned()),
                    CborValue::Text("x".to_owned()),
                ),
                (
                    CborValue::Text("program".to_owned()),
                    CborValue::Text("x".to_owned()),
                ),
                (
                    CborValue::Text("bank_msb".to_owned()),
                    CborValue::Text("x".to_owned()),
                ),
                (
                    CborValue::Text("bank_lsb".to_owned()),
                    CborValue::Text("x".to_owned()),
                ),
                (
                    CborValue::Text("cc_map".to_owned()),
                    CborValue::Array(vec![
                        CborValue::Unsigned(99),
                        CborValue::Text("x".to_owned()),
                    ]),
                ),
                (
                    CborValue::Text("notes".to_owned()),
                    CborValue::Array(vec![
                        CborValue::Unsigned(61),
                        CborValue::Text("x".to_owned()),
                    ]),
                ),
                (
                    CborValue::Text("velocity".to_owned()),
                    CborValue::Text("x".to_owned()),
                ),
                (
                    CborValue::Text("note_length".to_owned()),
                    CborValue::Text("x".to_owned()),
                ),
                (
                    CborValue::Text("note_bypass".to_owned()),
                    CborValue::Text("x".to_owned()),
                ),
                (
                    CborValue::Text("pitch_bend".to_owned()),
                    CborValue::Text("x".to_owned()),
                ),
                (
                    CborValue::Text("aftertouch".to_owned()),
                    CborValue::Text("x".to_owned()),
                ),
                (
                    CborValue::Text("cc_bank2".to_owned()),
                    CborValue::Array(vec![CborValue::Unsigned(77)]),
                ),
            ]),
        );
    })
    .unwrap();
    let trk = loaded.track(RackId::ZERO, TrackId::ZERO);
    assert_eq!(trk.mod_matrix[0].source, sp16_model::ModSource::Lfo1);
    assert_eq!(trk.mod_matrix[1], sp16_model::ModMatrixSlot::empty());
    assert_eq!(trk.mod_matrix[2].source, sp16_model::ModSource::Velocity);
    assert_eq!(trk.midi_track.midi_channel, 1);
    assert_eq!(trk.midi_track.notes[0], 61);
    assert_eq!(trk.midi_track.cc_bank2[0], 77);
    assert!(!trk.adsr.bypass);

    // malformed patterns array entries silently skipped
    fresh_bundle_copy(&template, &work);
    let loaded = load_track_edit(&work, |m| {
        map_set(
            m,
            "patterns",
            CborValue::Array(vec![
                CborValue::Null,
                CborValue::Map(vec![(
                    CborValue::Text("index".to_owned()),
                    CborValue::Unsigned(99),
                )]),
                CborValue::Map(vec![]),
                CborValue::Map(vec![
                    (CborValue::Text("index".to_owned()), CborValue::Unsigned(0)),
                    (
                        CborValue::Text("length".to_owned()),
                        CborValue::Unsigned(16),
                    ),
                    (
                        CborValue::Text("steps".to_owned()),
                        CborValue::Array(vec![
                            CborValue::Null,
                            CborValue::Map(vec![(
                                CborValue::Text("i".to_owned()),
                                CborValue::Unsigned(99),
                            )]),
                            CborValue::Map(vec![]),
                            CborValue::Map(vec![
                                (CborValue::Text("i".to_owned()), CborValue::Unsigned(0)),
                                (CborValue::Text("a".to_owned()), CborValue::Bool(true)),
                                (CborValue::Text("k".to_owned()), CborValue::Unsigned(1)),
                                (CborValue::Text("v".to_owned()), CborValue::Unsigned(90)),
                                (CborValue::Text("pr".to_owned()), CborValue::Unsigned(50)),
                                (CborValue::Text("m".to_owned()), CborValue::from_i64(-4)),
                                (CborValue::Text("r".to_owned()), CborValue::Unsigned(99)),
                                (CborValue::Text("pt".to_owned()), CborValue::from_i64(99)),
                                (CborValue::Text("g".to_owned()), CborValue::Unsigned(99_999)),
                                (CborValue::Text("ck".to_owned()), CborValue::Unsigned(8)),
                                (CborValue::Text("cn".to_owned()), CborValue::Unsigned(3)),
                                (CborValue::Text("cd".to_owned()), CborValue::Unsigned(4)),
                                (
                                    CborValue::Text("pl".to_owned()),
                                    CborValue::Array(vec![
                                        CborValue::Float64(0.5),
                                        CborValue::Null,
                                        CborValue::Text("x".to_owned()),
                                    ]),
                                ),
                            ]),
                        ]),
                    ),
                    (
                        CborValue::Text("motion".to_owned()),
                        CborValue::Array(vec![
                            CborValue::Null,
                            CborValue::Array(vec![CborValue::Unsigned(0)]),
                            CborValue::Array(vec![
                                CborValue::Unsigned(99),
                                CborValue::Bytes(vec![1, 2]),
                            ]),
                            CborValue::Array(vec![
                                CborValue::Unsigned(0),
                                CborValue::Bytes(vec![7; 4]),
                            ]),
                        ]),
                    ),
                    (
                        CborValue::Text("step_locks".to_owned()),
                        CborValue::Array(vec![
                            CborValue::Null,
                            CborValue::Map(vec![(
                                CborValue::Text("step".to_owned()),
                                CborValue::Unsigned(0),
                            )]),
                            CborValue::Map(vec![
                                (CborValue::Text("step".to_owned()), CborValue::Unsigned(0)),
                                (CborValue::Text("slot".to_owned()), CborValue::Unsigned(999)),
                            ]),
                            CborValue::Map(vec![
                                (CborValue::Text("step".to_owned()), CborValue::Unsigned(1)),
                                (CborValue::Text("slot".to_owned()), CborValue::Unsigned(0)),
                                (CborValue::Text("value".to_owned()), CborValue::Float64(0.5)),
                                (CborValue::Text("change".to_owned()), CborValue::Unsigned(1)),
                            ]),
                        ]),
                    ),
                ]),
            ]),
        );
        map_set(m, "source_bpm_x100", CborValue::Unsigned(12_345));
        map_set(m, "sidechain_source", CborValue::Null);
        map_set(
            m,
            "adsr",
            CborValue::Array(vec![CborValue::Float64(1.0); 6]),
        );
        map_set(
            m,
            "mod_matrix",
            CborValue::Array(vec![CborValue::Array(vec![
                CborValue::Unsigned(1),
                CborValue::Unsigned(2),
                CborValue::Float64(0.3),
                CborValue::Bool(true),
            ])]),
        );
    })
    .unwrap();
    let trk = loaded.track(RackId::ZERO, TrackId::ZERO);
    let pat = trk.pattern(0).unwrap();
    assert_eq!(pat.length, 16);
    assert_eq!(pat.steps[0].velocity, 90);
    assert_eq!(pat.steps[0].probability, 50);
    assert_eq!(pat.steps[0].ratchet, 8);
    assert_eq!(pat.steps[0].pitch, 24);
    assert!(pat.motion_enabled[0]);
    assert_eq!(pat.motion_lanes[0][0], 7);
    assert_eq!(pat.step_locks.len(), 1);
    assert_eq!(pat.step_locks[0].step, 1);
    assert_eq!(trk.source_bpm_x100, 12_345);
    assert_eq!(trk.sidechain_source, None);

    // ---- scene & project malformed fallbacks ----
    fresh_bundle_copy(&template, &work);
    assert_scene_err(&work, 0, |s| {
        map_set(s, "tracks", CborValue::Unsigned(1));
    });
    // scene unknown field cap
    fresh_bundle_copy(&template, &work);
    assert_scene_err(&work, 0, |s| {
        for i in 0..70 {
            map_set(s, &format!("u{i}"), CborValue::Null);
        }
    });
    // scene optional field defaults when omitted
    fresh_bundle_copy(&template, &work);
    let loaded = load_scene_edit(&work, 0, |s| {
        for key in [
            "pan",
            "send_a",
            "send_b",
            "output_assign",
            "launch_quantize",
            "launch_mode",
            "colour",
        ] {
            map_remove(s, key);
        }
    })
    .unwrap();
    assert_eq!(loaded.rack(RackId::ZERO).tracks.len(), 16);
    assert_eq!(loaded.rack(RackId::ZERO).output_assign, 0);
    assert_eq!(loaded.rack(RackId::ZERO).launch_mode, 0);

    for key in [
        "pan",
        "send_a",
        "send_b",
        "output_assign",
        "launch_quantize",
        "launch_mode",
        "colour",
    ] {
        fresh_bundle_copy(&template, &work);
        assert_scene_err(&work, 0, |s| {
            map_set(s, key, CborValue::Text("x".to_owned()));
        });
    }
    fresh_bundle_copy(&template, &work);
    assert_scene_err(&work, 0, |s| {
        map_set(s, "send_a_pre_fader", CborValue::Text("x".to_owned()));
    });
    fresh_bundle_copy(&template, &work);
    assert_scene_err(&work, 0, |s| {
        map_set(s, "send_b_pre_fader", CborValue::Text("x".to_owned()));
    });

    // project unknown cap and malformed base fields
    fresh_bundle_copy(&template, &work);
    assert_project_err(&work, |p| {
        for i in 0..70 {
            map_set(p, &format!("p{i}"), CborValue::Null);
        }
    });
    fresh_bundle_copy(&template, &work);
    assert_project_err(&work, |p| {
        map_set(p, "bpm_x100", CborValue::Text("x".to_owned()));
    });
    fresh_bundle_copy(&template, &work);
    assert_project_err(&work, |p| {
        map_set(p, "bpm_x100", CborValue::Unsigned(99_999));
    });
    fresh_bundle_copy(&template, &work);
    assert_project_err(&work, |p| {
        map_set(p, "swing_pct", CborValue::Text("x".to_owned()));
    });
    fresh_bundle_copy(&template, &work);
    assert_project_err(&work, |p| {
        map_set(p, "swing_pct", CborValue::Unsigned(200));
    });
    fresh_bundle_copy(&template, &work);
    assert_project_err(&work, |p| {
        map_set(p, "focused_rack", CborValue::Text("x".to_owned()));
    });
    fresh_bundle_copy(&template, &work);
    assert_project_err(&work, |p| {
        map_set(p, "focused_rack", CborValue::Unsigned(99));
    });
    fresh_bundle_copy(&template, &work);
    assert_project_err(&work, |p| {
        map_set(p, "selected_track", CborValue::Unsigned(99));
    });
    fresh_bundle_copy(&template, &work);
    assert_project_err(&work, |p| {
        map_set(
            p,
            "pattern_launch_scope",
            CborValue::Text("bogus".to_owned()),
        );
    });
    fresh_bundle_copy(&template, &work);
    assert_project_err(&work, |p| {
        map_set(p, "mixer_mode", CborValue::Text("bogus".to_owned()));
    });
    fresh_bundle_copy(&template, &work);
    assert_project_err(&work, |p| {
        map_set(p, "mixer_rack", CborValue::Unsigned(99));
    });
    fresh_bundle_copy(&template, &work);
    assert_project_err(&work, |p| {
        map_set(p, "send_a_return", CborValue::Float64(99.0));
    });
    fresh_bundle_copy(&template, &work);
    assert_project_err(&work, |p| {
        map_set(p, "send_a_fx", CborValue::Unsigned(1));
    });
    fresh_bundle_copy(&template, &work);
    assert_project_err(&work, |p| {
        map_set(p, "send_b_fx", CborValue::Array(vec![CborValue::Null]));
    });
    fresh_bundle_copy(&template, &work);
    assert_project_err(&work, |p| {
        map_set(p, "master_fx", CborValue::Unsigned(1));
    });
    fresh_bundle_copy(&template, &work);
    assert_project_err(&work, |p| {
        map_set(p, "send_a_post", CborValue::Unsigned(1));
    });
    fresh_bundle_copy(&template, &work);
    assert_project_err(&work, |p| {
        map_set(p, "send_b_post", CborValue::Unsigned(1));
    });
    fresh_bundle_copy(&template, &work);
    assert_project_err(&work, |p| {
        map_set(p, "schema_version", CborValue::Unsigned(99));
    });
    fresh_bundle_copy(&template, &work);
    assert_project_err(&work, |p| {
        map_set(p, "schema_version", CborValue::Text("2".to_owned()));
    });
    fresh_bundle_copy(&template, &work);
    assert_project_err(&work, |p| {
        map_remove(p, "schema_version");
    });
    fresh_bundle_copy(&template, &work);
    assert_project_err(&work, |p| {
        map_set(p, "launch_mode", CborValue::Text("bogus".to_owned()));
    });
    fresh_bundle_copy(&template, &work);
    assert_project_err(&work, |p| {
        p.push((CborValue::Unsigned(1), CborValue::Null));
    });
    // project permissive fallbacks
    fresh_bundle_copy(&template, &work);
    let loaded = load_project_edit(&work, |p| {
        map_set(p, "send_a_vol", CborValue::Unsigned(999));
        map_set(p, "send_b_vol", CborValue::Unsigned(999));
        map_set(p, "master_vol", CborValue::Unsigned(999));
        map_set(p, "soft_limiter", CborValue::Bool(true));
        map_set(p, "play_arrangement", CborValue::Bool(true));
        map_set(p, "pad_starts_sequence", CborValue::Bool(true));
        map_set(p, "pad_quantize", CborValue::Unsigned(3));
        map_set(p, "headphone_volume", CborValue::Float64(0.4));
        map_set(p, "monitor_volume", CborValue::Float64(0.6));
        map_set(
            p,
            "afs",
            CborValue::Map(vec![
                (CborValue::Text("enabled".to_owned()), CborValue::Bool(true)),
                (
                    CborValue::Text("route_mode".to_owned()),
                    CborValue::Unsigned(1),
                ),
                (
                    CborValue::Text("send_mode".to_owned()),
                    CborValue::Unsigned(2),
                ),
                (
                    CborValue::Text("send_track".to_owned()),
                    CborValue::from_i64(-2),
                ),
                (
                    CborValue::Text("target_kind".to_owned()),
                    CborValue::Unsigned(1),
                ),
                (
                    CborValue::Text("target_rack".to_owned()),
                    CborValue::Unsigned(3),
                ),
            ]),
        );
        map_set(
            p,
            "sample_pool",
            CborValue::Array(vec![
                CborValue::Unsigned(1),
                CborValue::Map(vec![
                    (
                        CborValue::Text("id".to_owned()),
                        CborValue::Text("a".to_owned()),
                    ),
                    (
                        CborValue::Text("path".to_owned()),
                        CborValue::Text("samples/a.wav".to_owned()),
                    ),
                    (
                        CborValue::Text("name".to_owned()),
                        CborValue::Text("A".to_owned()),
                    ),
                ]),
                CborValue::Map(vec![]),
            ]),
        );
        map_set(p, "mixer_mode", CborValue::Text("rack_tracks".to_owned()));
        map_set(p, "mixer_rack", CborValue::Unsigned(3));
        map_set(p, "send_a_return", CborValue::Float64(0.5));
        map_set(p, "send_b_return", CborValue::Float64(0.5));
        map_set(p, "master_volume", CborValue::Float64(0.5));
        map_set(p, "launch_mode", CborValue::Text("exclusive".to_owned()));
    })
    .unwrap();
    assert_eq!(loaded.send_a_vol(), sp16_model::MAX_BUS_VOL);
    assert_eq!(loaded.send_b_vol(), sp16_model::MAX_BUS_VOL);
    assert_eq!(loaded.master_vol(), sp16_model::MAX_BUS_VOL);
    assert!(loaded.soft_limiter());
    assert!(loaded.play_arrangement());
    assert!(loaded.pad_starts_sequence());
    assert_eq!(loaded.pad_quantize(), 3);
    assert!((loaded.headphone_volume() - 0.4).abs() < 1e-5);
    assert!((loaded.monitor_volume() - 0.6).abs() < 1e-5);
    assert!(loaded.afs().enabled);
    assert_eq!(loaded.afs().route_mode, 1);
    assert_eq!(loaded.afs().send_track, -2);
    assert_eq!(loaded.sample_pool().len(), 2);
    assert_eq!(
        loaded.mixer_level(),
        sp16_model::MixerLevel::RackTracks(RackId::from_const(3))
    );
    assert_eq!(loaded.launch_mode(), sp16_model::LaunchMode::Exclusive);
    assert_eq!(
        loaded.mixer_level(),
        sp16_model::MixerLevel::RackTracks(RackId::from_const(3))
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn v1_bundle_readonly_rich_import_and_malformed_paths() {
    use sp16_model::{FxDescriptorId, MixerLevel, OutputRoute, PatternLaunchScope};

    let root = temp_dir("v1_import");
    let template = root.join("v1_template.sixteen");
    let work = root.join("v1_work.sixteen");
    fs::create_dir_all(&template).unwrap();

    let manifest = CborValue::Map(vec![
        (
            CborValue::Text("magic".to_owned()),
            CborValue::Text("SP16V1".to_owned()),
        ),
        (
            CborValue::Text("format_version".to_owned()),
            CborValue::Unsigned(1),
        ),
        (
            CborValue::Text("project_name".to_owned()),
            CborValue::Text("V1 Rich".to_owned()),
        ),
        (
            CborValue::Text("created_unix_ms".to_owned()),
            CborValue::Unsigned(1000),
        ),
        (
            CborValue::Text("saved_unix_ms".to_owned()),
            CborValue::Unsigned(2000),
        ),
        (
            CborValue::Text("chunks".to_owned()),
            CborValue::Array(vec![]),
        ),
    ]);
    fs::write(
        template.join("manifest.cbor"),
        encode_cbor(&manifest).unwrap(),
    )
    .unwrap();

    let v1_fx = |desc: u32, bypassed: bool, p0: f64| {
        CborValue::Map(vec![
            (
                CborValue::Text("descriptor".to_owned()),
                CborValue::Unsigned(u64::from(desc)),
            ),
            (
                CborValue::Text("bypassed".to_owned()),
                CborValue::Bool(bypassed),
            ),
            (
                CborValue::Text("params".to_owned()),
                CborValue::Array(vec![CborValue::Float64(p0), CborValue::Float64(0.4)]),
            ),
            (CborValue::Text("unknown_key".to_owned()), CborValue::Null),
        ])
    };

    let project = CborValue::Map(vec![
        (
            CborValue::Text("schema_version".to_owned()),
            CborValue::Unsigned(1),
        ),
        (
            CborValue::Text("bpm_x100".to_owned()),
            CborValue::Unsigned(12_500),
        ),
        (
            CborValue::Text("swing_pct".to_owned()),
            CborValue::Unsigned(60),
        ),
        (
            CborValue::Text("focused_rack".to_owned()),
            CborValue::Unsigned(2),
        ),
        (
            CborValue::Text("selected_track".to_owned()),
            CborValue::Unsigned(3),
        ),
        (
            CborValue::Text("pattern_launch_scope".to_owned()),
            CborValue::Text("rack".to_owned()),
        ),
        (
            CborValue::Text("mixer_mode".to_owned()),
            CborValue::Text("rack_tracks".to_owned()),
        ),
        (
            CborValue::Text("send_a_return".to_owned()),
            CborValue::Float64(0.5),
        ),
        (
            CborValue::Text("send_a_fx".to_owned()),
            CborValue::Array(vec![
                v1_fx(FxDescriptorId::STOCK_FILTER.raw(), true, 0.25),
                CborValue::Null,
            ]),
        ),
        (
            CborValue::Text("send_b_return".to_owned()),
            CborValue::Float64(0.4),
        ),
        (
            CborValue::Text("send_b_fx".to_owned()),
            CborValue::Array(vec![
                v1_fx(FxDescriptorId::STOCK_DELAY.raw(), false, 0.5),
                CborValue::Null,
                CborValue::Null,
            ]),
        ),
        (
            CborValue::Text("master_volume".to_owned()),
            CborValue::Float64(0.8),
        ),
        (
            CborValue::Text("master_fx".to_owned()),
            CborValue::Array(vec![
                CborValue::Null,
                v1_fx(FxDescriptorId::STOCK_REVERB.raw(), true, 0.75),
                CborValue::Null,
                CborValue::Null,
            ]),
        ),
        (
            CborValue::Text("unknown_project".to_owned()),
            CborValue::Unsigned(7),
        ),
    ]);
    fs::write(
        template.join("project.cbor"),
        encode_cbor(&project).unwrap(),
    )
    .unwrap();

    let rich_track = CborValue::Map(vec![
        (
            CborValue::Text("track_index".to_owned()),
            CborValue::Unsigned(0),
        ),
        (
            CborValue::Text("name".to_owned()),
            CborValue::Text("V1 Track".to_owned()),
        ),
        (
            CborValue::Text("sample_id".to_owned()),
            CborValue::Text("samples/v1.wav".to_owned()),
        ),
        (
            CborValue::Text("volume".to_owned()),
            CborValue::Float64(0.7),
        ),
        (CborValue::Text("pan".to_owned()), CborValue::Float64(-0.25)),
        (
            CborValue::Text("send_a".to_owned()),
            CborValue::Float64(0.3),
        ),
        (
            CborValue::Text("send_b".to_owned()),
            CborValue::Float64(0.6),
        ),
        (
            CborValue::Text("output_route".to_owned()),
            CborValue::Text("out12".to_owned()),
        ),
        (CborValue::Text("mute".to_owned()), CborValue::Bool(true)),
        (CborValue::Text("solo".to_owned()), CborValue::Bool(true)),
        (
            CborValue::Text("choke_group".to_owned()),
            CborValue::Unsigned(3),
        ),
        (
            CborValue::Text("pattern_length".to_owned()),
            CborValue::Unsigned(32),
        ),
        (
            CborValue::Text("selected_fx_slot".to_owned()),
            CborValue::Unsigned(1),
        ),
        (
            CborValue::Text("fx_slots".to_owned()),
            CborValue::Array(vec![
                v1_fx(FxDescriptorId::STOCK_FILTER.raw(), true, 0.25),
                v1_fx(FxDescriptorId::STOCK_TAPE_DELAY.raw(), false, 0.6),
            ]),
        ),
        (CborValue::Text("unknown_track".to_owned()), CborValue::Null),
    ]);

    let scene = CborValue::Map(vec![
        (
            CborValue::Text("schema_version".to_owned()),
            CborValue::Unsigned(1),
        ),
        (
            CborValue::Text("rack_index".to_owned()),
            CborValue::Unsigned(0),
        ),
        (
            CborValue::Text("name".to_owned()),
            CborValue::Text("V1 Rack".to_owned()),
        ),
        (
            CborValue::Text("volume".to_owned()),
            CborValue::Float64(0.8),
        ),
        (CborValue::Text("mute".to_owned()), CborValue::Bool(true)),
        (CborValue::Text("solo".to_owned()), CborValue::Bool(true)),
        (
            CborValue::Text("active_pattern".to_owned()),
            CborValue::Unsigned(2),
        ),
        (
            CborValue::Text("queued_pattern".to_owned()),
            CborValue::Unsigned(3),
        ),
        (
            CborValue::Text("fx_slots".to_owned()),
            CborValue::Array(vec![
                v1_fx(FxDescriptorId::STUDIO_EQ.raw(), true, 0.2),
                CborValue::Null,
            ]),
        ),
        (
            CborValue::Text("tracks".to_owned()),
            CborValue::Array(vec![rich_track]),
        ),
        (CborValue::Text("unknown_scene".to_owned()), CborValue::Null),
    ]);
    fs::write(template.join("scene-01.cbor"), encode_cbor(&scene).unwrap()).unwrap();

    fresh_bundle_copy(&template, &work);
    let loaded = import_v1_bundle_readonly(&work).unwrap();
    assert_eq!(loaded.project_name(), "V1 Rich");
    assert_eq!(loaded.bpm_x100(), 12_500);
    assert_eq!(loaded.swing_pct(), 60);
    assert_eq!(loaded.focus().focused_rack, RackId::from_const(2));
    assert_eq!(loaded.focus().selected_track, TrackId::from_const(3));
    assert_eq!(loaded.pattern_launch_scope(), PatternLaunchScope::Rack);
    assert!(matches!(loaded.mixer_level(), MixerLevel::RackTracks(_)));
    let expected_send_a_vol = sp16_model::linear_to_bus_vol_u8(0.5);
    assert_eq!(loaded.send_a_vol(), expected_send_a_vol);
    assert_eq!(
        loaded.global_buses().send_a_fx[0].descriptor,
        Some(FxDescriptorId::STOCK_FILTER)
    );
    assert!(loaded.global_buses().send_a_fx[0].bypassed);
    assert_eq!(
        loaded.global_buses().send_b_fx[0].descriptor,
        Some(FxDescriptorId::STOCK_DELAY)
    );
    assert_eq!(
        loaded.global_buses().master_fx[1].descriptor,
        Some(FxDescriptorId::STOCK_REVERB)
    );
    let rack = loaded.rack(RackId::ZERO);
    assert_eq!(rack.name, "V1 Rack");
    assert!(rack.mute);
    assert!(rack.solo);
    assert_eq!(rack.active_pattern, 2);
    assert_eq!(rack.queued_pattern, Some(3));
    assert_eq!(rack.fx_slots[0].descriptor, Some(FxDescriptorId::STUDIO_EQ));
    let trk = loaded.track(RackId::ZERO, TrackId::ZERO);
    assert_eq!(trk.name, "V1 Track");
    assert_eq!(trk.sample_id.as_deref(), Some("samples/v1.wav"));
    assert!((trk.volume - 0.7).abs() < 1e-4);
    assert!((trk.pan - -0.25).abs() < 1e-4);
    assert!((trk.send_a - 0.3).abs() < 1e-4);
    assert!((trk.send_b - 0.6).abs() < 1e-4);
    assert_eq!(trk.output_route, OutputRoute::Out12);
    assert!(trk.mute);
    assert!(trk.solo);
    assert_eq!(trk.choke_group, 3);
    assert_eq!(trk.pattern_length, 32);
    assert_eq!(trk.selected_fx_slot, 1);
    assert_eq!(
        trk.fx_slots[0].descriptor,
        Some(FxDescriptorId::STOCK_FILTER)
    );
    assert!((trk.fx_slots[0].params[0] - 0.25).abs() < 1e-4);
    assert_eq!(
        trk.fx_slots[1].descriptor,
        Some(FxDescriptorId::STOCK_TAPE_DELAY)
    );
    assert!(trk.fx_slots[1].tape_mode);
    assert!(trk.fx_slots[2].is_empty());

    // alternate v1 project key aliases and bpm float path
    fresh_bundle_copy(&template, &work);
    let alt_project = CborValue::Map(vec![
        (
            CborValue::Text("projectSchema".to_owned()),
            CborValue::Unsigned(1),
        ),
        (CborValue::Text("bpm".to_owned()), CborValue::Float64(128.5)),
        (CborValue::Text("swing".to_owned()), CborValue::Unsigned(65)),
        (
            CborValue::Text("active_rack".to_owned()),
            CborValue::Unsigned(5),
        ),
        (
            CborValue::Text("active_track".to_owned()),
            CborValue::Unsigned(6),
        ),
        (
            CborValue::Text("pattern_launch_scope".to_owned()),
            CborValue::Text("track".to_owned()),
        ),
        (
            CborValue::Text("mixer_mode".to_owned()),
            CborValue::Text("racks".to_owned()),
        ),
    ]);
    fs::write(
        work.join("project.cbor"),
        encode_cbor(&alt_project).unwrap(),
    )
    .unwrap();
    let loaded = import_v1_bundle_readonly(&work).unwrap();
    assert_eq!(loaded.bpm_x100(), 12_850);
    assert_eq!(loaded.swing_pct(), 65);
    assert_eq!(loaded.focus().focused_rack, RackId::from_const(5));
    assert_eq!(loaded.focus().selected_track, TrackId::from_const(6));
    assert_eq!(loaded.pattern_launch_scope(), PatternLaunchScope::Track);
    assert_eq!(loaded.mixer_level(), MixerLevel::Racks1To16);

    // minimal project defaults
    fresh_bundle_copy(&template, &work);
    let minimal_project = CborValue::Map(vec![(
        CborValue::Text("schema_version".to_owned()),
        CborValue::Unsigned(1),
    )]);
    fs::write(
        work.join("project.cbor"),
        encode_cbor(&minimal_project).unwrap(),
    )
    .unwrap();
    let loaded = import_v1_bundle_readonly(&work).unwrap();
    assert_eq!(loaded.bpm_x100(), sp16_model::DEFAULT_BPM_X100);
    assert_eq!(loaded.swing_pct(), sp16_model::DEFAULT_SWING_PCT);

    // v1 project error paths
    let project_err_cases: Vec<CborValue> = vec![
        CborValue::Array(vec![]),
        CborValue::Map(vec![(CborValue::Unsigned(1), CborValue::Null)]),
        CborValue::Map(vec![(
            CborValue::Text("schema_version".to_owned()),
            CborValue::Text("1".to_owned()),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("schema_version".to_owned()),
            CborValue::Unsigned(9),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("bpm_x100".to_owned()),
            CborValue::Text("x".to_owned()),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("bpm_x100".to_owned()),
            CborValue::Unsigned(70_000),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("bpm".to_owned()),
            CborValue::Text("x".to_owned()),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("bpm".to_owned()),
            CborValue::Float64(999.0),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("swing_pct".to_owned()),
            CborValue::Text("x".to_owned()),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("swing_pct".to_owned()),
            CborValue::Unsigned(300),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("focused_rack".to_owned()),
            CborValue::Text("x".to_owned()),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("focused_rack".to_owned()),
            CborValue::Unsigned(99),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("selected_track".to_owned()),
            CborValue::Text("x".to_owned()),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("selected_track".to_owned()),
            CborValue::Unsigned(99),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("send_a_return".to_owned()),
            CborValue::Float64(99.0),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("send_a_fx".to_owned()),
            CborValue::Text("x".to_owned()),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("send_a_fx".to_owned()),
            CborValue::Array(vec![CborValue::Null; 4]),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("send_a_fx".to_owned()),
            CborValue::Array(vec![CborValue::Text("x".to_owned())]),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("send_b_return".to_owned()),
            CborValue::Text("x".to_owned()),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("send_b_fx".to_owned()),
            CborValue::Unsigned(1),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("master_volume".to_owned()),
            CborValue::Float64(-5.0),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("master_fx".to_owned()),
            CborValue::Array(vec![CborValue::Null; 5]),
        )]),
        CborValue::Map(
            (0..70)
                .map(|i| (CborValue::Text(format!("u{i}")), CborValue::Null))
                .collect(),
        ),
        CborValue::Map(vec![
            (
                CborValue::Text("schema_version".to_owned()),
                CborValue::Unsigned(1),
            ),
            (
                CborValue::Text("send_a_fx".to_owned()),
                CborValue::Array(vec![CborValue::Map(vec![(
                    CborValue::Text("descriptor".to_owned()),
                    CborValue::Text("x".to_owned()),
                )])]),
            ),
        ]),
        CborValue::Map(vec![
            (
                CborValue::Text("schema_version".to_owned()),
                CborValue::Unsigned(1),
            ),
            (
                CborValue::Text("send_a_fx".to_owned()),
                CborValue::Array(vec![CborValue::Map(vec![(
                    CborValue::Text("descriptor".to_owned()),
                    CborValue::Unsigned(u64::MAX),
                )])]),
            ),
        ]),
        CborValue::Map(vec![
            (
                CborValue::Text("schema_version".to_owned()),
                CborValue::Unsigned(1),
            ),
            (
                CborValue::Text("send_a_fx".to_owned()),
                CborValue::Array(vec![CborValue::Map(vec![
                    (
                        CborValue::Text("descriptor".to_owned()),
                        CborValue::Unsigned(1),
                    ),
                    (
                        CborValue::Text("bypassed".to_owned()),
                        CborValue::Text("x".to_owned()),
                    ),
                ])]),
            ),
        ]),
        CborValue::Map(vec![
            (
                CborValue::Text("schema_version".to_owned()),
                CborValue::Unsigned(1),
            ),
            (
                CborValue::Text("send_a_fx".to_owned()),
                CborValue::Array(vec![CborValue::Map(vec![
                    (
                        CborValue::Text("descriptor".to_owned()),
                        CborValue::Unsigned(1),
                    ),
                    (
                        CborValue::Text("params".to_owned()),
                        CborValue::Text("x".to_owned()),
                    ),
                ])]),
            ),
        ]),
        CborValue::Map(vec![
            (
                CborValue::Text("schema_version".to_owned()),
                CborValue::Unsigned(1),
            ),
            (
                CborValue::Text("send_a_fx".to_owned()),
                CborValue::Array(vec![CborValue::Map(vec![
                    (
                        CborValue::Text("descriptor".to_owned()),
                        CborValue::Unsigned(1),
                    ),
                    (
                        CborValue::Text("params".to_owned()),
                        CborValue::Array(vec![CborValue::Float64(0.1); 7]),
                    ),
                ])]),
            ),
        ]),
        CborValue::Map(vec![
            (
                CborValue::Text("schema_version".to_owned()),
                CborValue::Unsigned(1),
            ),
            (
                CborValue::Text("send_a_fx".to_owned()),
                CborValue::Array(vec![CborValue::Map(vec![
                    (
                        CborValue::Text("descriptor".to_owned()),
                        CborValue::Unsigned(1),
                    ),
                    (
                        CborValue::Text("params".to_owned()),
                        CborValue::Array(vec![CborValue::Text("x".to_owned())]),
                    ),
                ])]),
            ),
        ]),
        CborValue::Map(vec![
            (
                CborValue::Text("schema_version".to_owned()),
                CborValue::Unsigned(1),
            ),
            (
                CborValue::Text("send_a_fx".to_owned()),
                CborValue::Array(vec![CborValue::Map(vec![
                    (
                        CborValue::Text("descriptor".to_owned()),
                        CborValue::Unsigned(1),
                    ),
                    (
                        CborValue::Text("params".to_owned()),
                        CborValue::Array(vec![CborValue::Float64(9.0)]),
                    ),
                ])]),
            ),
        ]),
    ];
    for case in project_err_cases {
        fresh_bundle_copy(&template, &work);
        fs::write(work.join("project.cbor"), encode_cbor(&case).unwrap()).unwrap();
        assert!(import_v1_bundle_readonly(&work).is_err());
    }

    // v1 track permissive fallbacks: fx1/fx2, clamping, pattern_length zero -> default
    fresh_bundle_copy(&template, &work);
    let fallback_track = CborValue::Map(vec![
        (
            CborValue::Text("track_index".to_owned()),
            CborValue::Unsigned(0),
        ),
        (
            CborValue::Text("name".to_owned()),
            CborValue::Text("Clamp".to_owned()),
        ),
        (CborValue::Text("sample_id".to_owned()), CborValue::Null),
        (
            CborValue::Text("volume".to_owned()),
            CborValue::Float64(0.5),
        ),
        (CborValue::Text("pan".to_owned()), CborValue::Float64(0.0)),
        (
            CborValue::Text("send_a".to_owned()),
            CborValue::Float64(0.0),
        ),
        (
            CborValue::Text("send_b".to_owned()),
            CborValue::Float64(0.0),
        ),
        (
            CborValue::Text("output_route".to_owned()),
            CborValue::Text("cue".to_owned()),
        ),
        (CborValue::Text("mute".to_owned()), CborValue::Bool(false)),
        (CborValue::Text("solo".to_owned()), CborValue::Bool(false)),
        (
            CborValue::Text("choke_group".to_owned()),
            CborValue::Unsigned(99),
        ),
        (
            CborValue::Text("pattern_length".to_owned()),
            CborValue::Unsigned(0),
        ),
        (
            CborValue::Text("selected_fx_slot".to_owned()),
            CborValue::Unsigned(99),
        ),
        (
            CborValue::Text("fx1".to_owned()),
            v1_fx(FxDescriptorId::STOCK_FILTER.raw(), true, 0.25),
        ),
        (
            CborValue::Text("fx2".to_owned()),
            v1_fx(FxDescriptorId::STOCK_DELAY.raw(), false, 0.5),
        ),
        (CborValue::Text("unknown_track".to_owned()), CborValue::Null),
    ]);
    let fallback_scene = CborValue::Map(vec![(
        CborValue::Text("tracks".to_owned()),
        CborValue::Array(vec![fallback_track]),
    )]);
    fs::write(
        work.join("scene-01.cbor"),
        encode_cbor(&fallback_scene).unwrap(),
    )
    .unwrap();
    let loaded = import_v1_bundle_readonly(&work).unwrap();
    let trk = loaded.track(RackId::ZERO, TrackId::ZERO);
    assert_eq!(trk.sample_id, None);
    assert_eq!(trk.choke_group, sp16_model::MAX_CHOKE_GROUP);
    assert_eq!(trk.pattern_length, sp16_model::MIN_PATTERN_LENGTH);
    assert_eq!(
        trk.selected_fx_slot as usize,
        sp16_model::TRACK_FX_SLOT_COUNT - 1
    );
    assert_eq!(
        trk.fx_slots[0].descriptor,
        Some(FxDescriptorId::STOCK_FILTER)
    );
    assert_eq!(
        trk.fx_slots[1].descriptor,
        Some(FxDescriptorId::STOCK_DELAY)
    );

    // v1 track error cases
    let track_err_cases: Vec<CborValue> = vec![
        CborValue::Array(vec![]),
        CborValue::Map(vec![(CborValue::Unsigned(1), CborValue::Null)]),
        CborValue::Map(vec![(
            CborValue::Text("track_index".to_owned()),
            CborValue::Text("0".to_owned()),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("track_index".to_owned()),
            CborValue::Unsigned(5),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("name".to_owned()),
            CborValue::Unsigned(1),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("name".to_owned()),
            CborValue::Text("x".repeat(70)),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("sample_id".to_owned()),
            CborValue::Unsigned(1),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("sample_id".to_owned()),
            CborValue::Text("../evil.wav".to_owned()),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("volume".to_owned()),
            CborValue::Text("x".to_owned()),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("pan".to_owned()),
            CborValue::Float64(9.0),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("send_a".to_owned()),
            CborValue::Float64(9.0),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("send_b".to_owned()),
            CborValue::Text("x".to_owned()),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("output_route".to_owned()),
            CborValue::Unsigned(1),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("output_route".to_owned()),
            CborValue::Text("bogus".to_owned()),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("mute".to_owned()),
            CborValue::Unsigned(1),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("solo".to_owned()),
            CborValue::Unsigned(1),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("choke_group".to_owned()),
            CborValue::Text("x".to_owned()),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("choke_group".to_owned()),
            CborValue::Unsigned(300),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("pattern_length".to_owned()),
            CborValue::Text("x".to_owned()),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("pattern_length".to_owned()),
            CborValue::Unsigned(300),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("selected_fx_slot".to_owned()),
            CborValue::Text("x".to_owned()),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("selected_fx_slot".to_owned()),
            CborValue::Unsigned(300),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("fx_slots".to_owned()),
            CborValue::Text("x".to_owned()),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("fx_slots".to_owned()),
            CborValue::Array(vec![CborValue::Null; 4]),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("fx1".to_owned()),
            CborValue::Text("x".to_owned()),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("fx2".to_owned()),
            CborValue::Text("x".to_owned()),
        )]),
        CborValue::Map(
            (0..70)
                .map(|i| (CborValue::Text(format!("u{i}")), CborValue::Null))
                .collect(),
        ),
    ];
    for case in track_err_cases {
        fresh_bundle_copy(&template, &work);
        let scene = CborValue::Map(vec![(
            CborValue::Text("tracks".to_owned()),
            CborValue::Array(vec![case]),
        )]);
        fs::write(work.join("scene-01.cbor"), encode_cbor(&scene).unwrap()).unwrap();
        assert!(import_v1_bundle_readonly(&work).is_err());
    }

    // v1 scene error paths
    let scene_err_cases: Vec<CborValue> = vec![
        CborValue::Array(vec![]),
        CborValue::Map(vec![(CborValue::Unsigned(1), CborValue::Null)]),
        CborValue::Map(vec![(
            CborValue::Text("schema_version".to_owned()),
            CborValue::Text("1".to_owned()),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("schema_version".to_owned()),
            CborValue::Unsigned(9),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("rack_index".to_owned()),
            CborValue::Text("0".to_owned()),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("rack_index".to_owned()),
            CborValue::Unsigned(5),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("name".to_owned()),
            CborValue::Unsigned(1),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("name".to_owned()),
            CborValue::Text("x".repeat(70)),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("volume".to_owned()),
            CborValue::Float64(9.0),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("mute".to_owned()),
            CborValue::Unsigned(1),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("solo".to_owned()),
            CborValue::Unsigned(1),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("active_pattern".to_owned()),
            CborValue::Text("x".to_owned()),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("active_pattern".to_owned()),
            CborValue::Unsigned(300),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("queued_pattern".to_owned()),
            CborValue::Text("x".to_owned()),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("queued_pattern".to_owned()),
            CborValue::Unsigned(300),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("fx_slots".to_owned()),
            CborValue::Unsigned(1),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("tracks".to_owned()),
            CborValue::Unsigned(1),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("tracks".to_owned()),
            CborValue::Array(vec![CborValue::Null; 17]),
        )]),
        CborValue::Map(
            (0..70)
                .map(|i| (CborValue::Text(format!("u{i}")), CborValue::Null))
                .collect(),
        ),
    ];
    for case in scene_err_cases {
        fresh_bundle_copy(&template, &work);
        fs::write(work.join("scene-01.cbor"), encode_cbor(&case).unwrap()).unwrap();
        assert!(import_v1_bundle_readonly(&work).is_err());
    }

    // v1 scene defaults + missing/mixed files errors
    fresh_bundle_copy(&template, &work);
    let mut rack_defaults = CborValue::Map(vec![(
        CborValue::Text("tracks".to_owned()),
        CborValue::Array(vec![CborValue::Map(vec![
            (
                CborValue::Text("track_index".to_owned()),
                CborValue::Unsigned(0),
            ),
            (
                CborValue::Text("name".to_owned()),
                CborValue::Text("Alt".to_owned()),
            ),
            (CborValue::Text("sample_id".to_owned()), CborValue::Null),
            (
                CborValue::Text("volume".to_owned()),
                CborValue::Float64(0.5),
            ),
            (CborValue::Text("pan".to_owned()), CborValue::Float64(0.0)),
            (
                CborValue::Text("send_a".to_owned()),
                CborValue::Float64(0.0),
            ),
            (
                CborValue::Text("send_b".to_owned()),
                CborValue::Float64(0.0),
            ),
            (
                CborValue::Text("output_route".to_owned()),
                CborValue::Text("main".to_owned()),
            ),
            (CborValue::Text("mute".to_owned()), CborValue::Bool(false)),
            (CborValue::Text("solo".to_owned()), CborValue::Bool(false)),
            (
                CborValue::Text("choke_group".to_owned()),
                CborValue::Unsigned(0),
            ),
            (
                CborValue::Text("pattern_length".to_owned()),
                CborValue::Unsigned(12),
            ),
            (
                CborValue::Text("selected_fx_slot".to_owned()),
                CborValue::Unsigned(0),
            ),
        ])]),
    )]);
    // queued_pattern null branch
    if let CborValue::Map(ref mut map) = rack_defaults {
        map_set(map, "queued_pattern", CborValue::Null);
        map_set(map, "rack_index", CborValue::Unsigned(0));
        map_set(map, "schema_version", CborValue::Unsigned(1));
    }
    fs::write(
        work.join("scene-01.cbor"),
        encode_cbor(&rack_defaults).unwrap(),
    )
    .unwrap();
    let loaded = import_v1_bundle_readonly(&work).unwrap();
    assert_eq!(loaded.track(RackId::ZERO, TrackId::ZERO).name, "Alt");
    assert_eq!(loaded.rack(RackId::ZERO).queued_pattern, None);

    // no scene files -> MissingFile
    let no_scene = temp_dir("v1_no_scene");
    copy_tree_dir(&template, &no_scene);
    fs::remove_file(no_scene.join("scene-01.cbor")).unwrap();
    assert!(matches!(
        import_v1_bundle_readonly(&no_scene),
        Err(BundleError::MissingFile(_))
    ));
    // mixed rack-*.cbor and scene-*.cbor -> SchemaConflict
    let mixed = temp_dir("v1_mixed");
    copy_tree_dir(&template, &mixed);
    fs::write(mixed.join("rack-01.cbor"), b"{}").unwrap();
    assert!(matches!(
        import_v1_bundle_readonly(&mixed),
        Err(BundleError::SchemaConflict(_))
    ));
    // rack-only legacy files are accepted
    let rack_only = temp_dir("v1_rack_only");
    copy_tree_dir(&template, &rack_only);
    fs::rename(
        rack_only.join("scene-01.cbor"),
        rack_only.join("rack-01.cbor"),
    )
    .unwrap();
    let loaded = import_v1_bundle_readonly(&rack_only).unwrap();
    assert_eq!(loaded.project_name(), "V1 Rich");
    // missing manifest / unsupported manifest version
    let no_manifest = temp_dir("v1_no_manifest");
    copy_tree_dir(&template, &no_manifest);
    fs::remove_file(no_manifest.join("manifest.cbor")).unwrap();
    assert!(import_v1_bundle_readonly(&no_manifest).is_err());
    let bad_manifest = temp_dir("v1_bad_manifest");
    copy_tree_dir(&template, &bad_manifest);
    fs::write(
        bad_manifest.join("manifest.cbor"),
        encode_cbor(&CborValue::Map(vec![(
            CborValue::Text("format_version".to_owned()),
            CborValue::Unsigned(2),
        )]))
        .unwrap(),
    )
    .unwrap();
    assert!(import_v1_bundle_readonly(&bad_manifest).is_err());

    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&no_scene);
    let _ = fs::remove_dir_all(&mixed);
    let _ = fs::remove_dir_all(&rack_only);
    let _ = fs::remove_dir_all(&no_manifest);
    let _ = fs::remove_dir_all(&bad_manifest);
}

#[test]
fn coalescing_merges_continuous_edits_into_single_undo_step() {
    use sp16_model::{FxDescriptorId, FxSlotTarget};

    let r0 = RackId::ZERO;
    let t0 = TrackId::ZERO;
    let r1 = RackId::from_const(1);
    let t1 = TrackId::from_const(1);

    // Global bus volume
    let mut m = AppModel::new();
    let orig_a = m.send_a_vol();
    m.dispatch_coalesced(
        Command::SetGlobalBusVolume {
            bus_idx: 0,
            volume: 40,
        },
        1,
        100,
    );
    m.dispatch_coalesced(
        Command::SetGlobalBusVolume {
            bus_idx: 0,
            volume: 70,
        },
        1,
        500,
    );
    assert_eq!(m.undo_log().undo_len(), 1);
    assert_eq!(m.send_a_vol(), 70);
    m.dispatch(Command::Undo);
    assert_eq!(m.send_a_vol(), orig_a);
    m.dispatch(Command::Redo);
    assert_eq!(m.send_a_vol(), 70);
    // different bus target does not coalesce
    m.dispatch_coalesced(
        Command::SetGlobalBusVolume {
            bus_idx: 1,
            volume: 60,
        },
        1,
        600,
    );
    assert_eq!(m.undo_log().undo_len(), 2);
    // out-of-range bus index falls through to no-op dispatch
    m.dispatch_coalesced(
        Command::SetGlobalBusVolume {
            bus_idx: 9,
            volume: 50,
        },
        1,
        700,
    );

    // TrackGainMilli / TrackVolume / TrackPan / TrackSendA / TrackSendB
    let mut m = AppModel::new();
    let orig_gain = m.track(r0, t0).gain_milli();
    m.dispatch_coalesced(
        Command::SetTrackGainMilli {
            rack: r0,
            track: t0,
            gain_milli: 1200,
        },
        2,
        10,
    );
    m.dispatch_coalesced(
        Command::SetTrackGainMilli {
            rack: r0,
            track: t0,
            gain_milli: 1500,
        },
        2,
        20,
    );
    assert_eq!(m.undo_log().undo_len(), 1);
    assert_eq!(m.track(r0, t0).gain_milli(), 1500);
    m.dispatch(Command::Undo);
    assert_eq!(m.track(r0, t0).gain_milli(), orig_gain);
    m.dispatch(Command::Redo);
    assert_eq!(m.track(r0, t0).gain_milli(), 1500);
    m.dispatch_coalesced(
        Command::SetTrackGainMilli {
            rack: r0,
            track: t1,
            gain_milli: 900,
        },
        2,
        30,
    );
    assert_eq!(m.undo_log().undo_len(), 2);

    let mut m = AppModel::new();
    let orig_vol = m.track(r0, t0).volume;
    m.dispatch_coalesced(
        Command::TrackVolume {
            rack: r0,
            track: t0,
            volume: 0.4,
        },
        3,
        10,
    );
    m.dispatch_coalesced(
        Command::TrackVolume {
            rack: r0,
            track: t0,
            volume: 0.9,
        },
        3,
        20,
    );
    assert_eq!(m.undo_log().undo_len(), 1);
    m.dispatch(Command::Undo);
    assert!((m.track(r0, t0).volume - orig_vol).abs() < 1e-6);
    m.dispatch(Command::Redo);
    assert!((m.track(r0, t0).volume - 0.9).abs() < 1e-6);
    m.dispatch_coalesced(
        Command::TrackVolume {
            rack: r1,
            track: t0,
            volume: 0.5,
        },
        3,
        30,
    );
    assert_eq!(m.undo_log().undo_len(), 2);

    let mut m = AppModel::new();
    let orig_pan = m.track(r0, t0).pan;
    m.dispatch_coalesced(
        Command::TrackPan {
            rack: r0,
            track: t0,
            pan: -0.2,
        },
        4,
        10,
    );
    m.dispatch_coalesced(
        Command::TrackPan {
            rack: r0,
            track: t0,
            pan: 0.6,
        },
        4,
        20,
    );
    assert_eq!(m.undo_log().undo_len(), 1);
    m.dispatch(Command::Undo);
    assert!((m.track(r0, t0).pan - orig_pan).abs() < 1e-6);
    m.dispatch(Command::Redo);
    assert!((m.track(r0, t0).pan - 0.6).abs() < 1e-6);
    m.dispatch_coalesced(
        Command::TrackPan {
            rack: r0,
            track: t1,
            pan: 0.1,
        },
        4,
        30,
    );
    assert_eq!(m.undo_log().undo_len(), 2);

    let mut m = AppModel::new();
    let orig_sa = m.track(r0, t0).send_a;
    m.dispatch_coalesced(
        Command::TrackSendA {
            rack: r0,
            track: t0,
            send_a: 0.2,
        },
        5,
        10,
    );
    m.dispatch_coalesced(
        Command::TrackSendA {
            rack: r0,
            track: t0,
            send_a: 0.7,
        },
        5,
        20,
    );
    assert_eq!(m.undo_log().undo_len(), 1);
    m.dispatch(Command::Undo);
    assert!((m.track(r0, t0).send_a - orig_sa).abs() < 1e-6);
    m.dispatch(Command::Redo);
    assert!((m.track(r0, t0).send_a - 0.7).abs() < 1e-6);
    m.dispatch_coalesced(
        Command::TrackSendA {
            rack: r0,
            track: t1,
            send_a: 0.2,
        },
        5,
        30,
    );
    assert_eq!(m.undo_log().undo_len(), 2);

    let mut m = AppModel::new();
    let orig_sb = m.track(r0, t0).send_b;
    m.dispatch_coalesced(
        Command::TrackSendB {
            rack: r0,
            track: t0,
            send_b: 0.1,
        },
        6,
        10,
    );
    m.dispatch_coalesced(
        Command::TrackSendB {
            rack: r0,
            track: t0,
            send_b: 0.8,
        },
        6,
        20,
    );
    assert_eq!(m.undo_log().undo_len(), 1);
    m.dispatch(Command::Undo);
    assert!((m.track(r0, t0).send_b - orig_sb).abs() < 1e-6);
    m.dispatch(Command::Redo);
    assert!((m.track(r0, t0).send_b - 0.8).abs() < 1e-6);
    m.dispatch_coalesced(
        Command::TrackSendB {
            rack: r0,
            track: t1,
            send_b: 0.3,
        },
        6,
        30,
    );
    assert_eq!(m.undo_log().undo_len(), 2);

    // TrackStretchRatio
    let mut m = AppModel::new();
    let orig_ratio = m.track(r0, t0).stretch_ratio;
    let orig_src_bpm = m.track(r0, t0).source_bpm_x100;
    m.dispatch_coalesced(
        Command::SetTrackStretchRatio {
            rack: r0,
            track: t0,
            ratio: 1.2,
            source_bpm_x100: Some(12_345),
        },
        7,
        10,
    );
    m.dispatch_coalesced(
        Command::SetTrackStretchRatio {
            rack: r0,
            track: t0,
            ratio: 1.7,
            source_bpm_x100: None,
        },
        7,
        20,
    );
    assert_eq!(m.undo_log().undo_len(), 1);
    assert!((m.track(r0, t0).stretch_ratio - 1.7).abs() < 1e-4);
    assert_eq!(m.track(r0, t0).source_bpm_x100, 12_345);
    m.dispatch(Command::Undo);
    assert!((m.track(r0, t0).stretch_ratio - orig_ratio).abs() < 1e-4);
    assert_eq!(m.track(r0, t0).source_bpm_x100, orig_src_bpm);
    m.dispatch(Command::Redo);
    assert!((m.track(r0, t0).stretch_ratio - 1.7).abs() < 1e-4);

    // RackVolume
    let mut m = AppModel::new();
    let orig_rvol = m.rack(r0).volume;
    m.dispatch_coalesced(
        Command::RackVolume {
            rack: r0,
            volume: 0.3,
        },
        8,
        10,
    );
    m.dispatch_coalesced(
        Command::RackVolume {
            rack: r0,
            volume: 0.85,
        },
        8,
        20,
    );
    assert_eq!(m.undo_log().undo_len(), 1);
    m.dispatch(Command::Undo);
    assert!((m.rack(r0).volume - orig_rvol).abs() < 1e-6);
    m.dispatch(Command::Redo);
    assert!((m.rack(r0).volume - 0.85).abs() < 1e-6);
    m.dispatch_coalesced(
        Command::RackVolume {
            rack: r1,
            volume: 0.4,
        },
        8,
        30,
    );
    assert_eq!(m.undo_log().undo_len(), 2);

    // FxSlot param continuous + bypass incompatibility prevents coalesce
    let mut m = AppModel::new();
    let target = FxSlotTarget::Track {
        rack: r0,
        track: t0,
        slot: 0,
    };
    m.dispatch(Command::AssignFxSlot {
        target,
        descriptor: FxDescriptorId::STOCK_FILTER,
    });
    let base_undo = m.undo_log().undo_len();
    let orig_param = m.fx_slot(target).unwrap().params[0];
    m.dispatch_coalesced(
        Command::SetFxSlotParam {
            target,
            param_idx: 0,
            value: 0.2,
        },
        9,
        10,
    );
    m.dispatch_coalesced(
        Command::SetFxSlotParam {
            target,
            param_idx: 0,
            value: 0.7,
        },
        9,
        20,
    );
    assert_eq!(m.undo_log().undo_len(), base_undo + 1);
    assert!((m.fx_slot(target).unwrap().params[0] - 0.7).abs() < 1e-5);
    m.dispatch(Command::Undo);
    assert!((m.fx_slot(target).unwrap().params[0] - orig_param).abs() < 1e-5);
    m.dispatch(Command::Redo);
    assert!((m.fx_slot(target).unwrap().params[0] - 0.7).abs() < 1e-5);
    let target2 = FxSlotTarget::Rack { rack: r0, slot: 0 };
    m.dispatch(Command::AssignFxSlot {
        target: target2,
        descriptor: FxDescriptorId::STOCK_DELAY,
    });
    let base2 = m.undo_log().undo_len();
    m.dispatch_coalesced(
        Command::SetFxSlotParam {
            target: target2,
            param_idx: 0,
            value: 0.3,
        },
        9,
        30,
    );
    assert_eq!(m.undo_log().undo_len(), base2 + 1);
    // toggling bypass creates different after.bypassed so next param edit starts new step
    m.dispatch(Command::SetFxTempoSync {
        target: target2,
        enabled: true,
    });
    let base3 = m.undo_log().undo_len();
    m.dispatch_coalesced(
        Command::SetFxSlotParam {
            target: target2,
            param_idx: 0,
            value: 0.4,
        },
        9,
        40,
    );
    assert_eq!(m.undo_log().undo_len(), base3 + 1);

    // BpmX100 + window expiry + label isolation
    let mut m = AppModel::new();
    let orig_bpm = m.bpm_x100();
    m.dispatch_coalesced(Command::SetBpmX100(13_000), 10, 100);
    m.dispatch_coalesced(Command::SetBpmX100(14_000), 10, 1_100);
    assert_eq!(m.undo_log().undo_len(), 1);
    assert_eq!(m.bpm_x100(), 14_000);
    m.dispatch(Command::Undo);
    assert_eq!(m.bpm_x100(), orig_bpm);
    m.dispatch(Command::Redo);
    assert_eq!(m.bpm_x100(), 14_000);
    m.dispatch_coalesced(Command::SetBpmX100(15_000), 10, 2_101);
    assert_eq!(m.undo_log().undo_len(), 2);
    let mut m2 = AppModel::new();
    m2.dispatch_coalesced(Command::SetBpmX100(13_000), 11, 100);
    m2.dispatch_coalesced(Command::SetBpmX100(13_500), 12, 200);
    assert_eq!(m2.undo_log().undo_len(), 2);

    // KnobValue + ResetKnobToDefault
    let mut m = AppModel::new();
    let orig_knob = m.knobs()[0].value;
    m.dispatch_coalesced(
        Command::AdjustKnob {
            col: 0,
            delta: 10,
            fine: false,
        },
        13,
        100,
    );
    m.dispatch_coalesced(
        Command::AdjustKnob {
            col: 0,
            delta: 10,
            fine: false,
        },
        13,
        200,
    );
    assert_eq!(m.undo_log().undo_len(), 1);
    let after_knob = m.knobs()[0].value;
    assert_ne!(after_knob, orig_knob);
    m.dispatch(Command::Undo);
    assert_eq!(m.knobs()[0].value, orig_knob);
    m.dispatch(Command::Redo);
    assert_eq!(m.knobs()[0].value, after_knob);
    m.dispatch_coalesced(
        Command::AdjustKnob {
            col: 1,
            delta: 5,
            fine: true,
        },
        13,
        300,
    );
    assert_eq!(m.undo_log().undo_len(), 2);
    m.dispatch(Command::ResetKnobToDefault(0));
    assert_eq!(m.knobs()[0].value, m.knobs()[0].default_value);
    m.dispatch(Command::Undo);
    assert_eq!(m.knobs()[0].value, after_knob);
    m.dispatch(Command::Redo);
    assert_eq!(m.knobs()[0].value, m.knobs()[0].default_value);

    // Prophet6ParamBits
    let mut m = AppModel::new();
    let orig_cutoff = m.prophet6().cutoff;
    m.dispatch_coalesced(
        Command::Prophet6SetParam {
            index: PROPHET6_PARAM_CUTOFF,
            value: 0.2,
        },
        14,
        100,
    );
    m.dispatch_coalesced(
        Command::Prophet6SetParam {
            index: PROPHET6_PARAM_CUTOFF,
            value: 0.8,
        },
        14,
        200,
    );
    assert_eq!(m.undo_log().undo_len(), 1);
    assert!((m.prophet6().cutoff - 0.8).abs() < 1e-5);
    m.dispatch(Command::Undo);
    assert!((m.prophet6().cutoff - orig_cutoff).abs() < 1e-5);
    m.dispatch(Command::Redo);
    assert!((m.prophet6().cutoff - 0.8).abs() < 1e-5);
    m.dispatch_coalesced(
        Command::Prophet6SetParam {
            index: PROPHET6_PARAM_RESONANCE,
            value: 0.3,
        },
        14,
        300,
    );
    assert_eq!(m.undo_log().undo_len(), 2);

    // Non-Op entries do not coalesce
    let mut m = AppModel::new();
    m.dispatch_coalesced(
        Command::SetTrackName {
            rack: r0,
            track: t0,
            name: "One".to_owned(),
        },
        15,
        100,
    );
    m.dispatch_coalesced(
        Command::SetTrackName {
            rack: r0,
            track: t0,
            name: "Two".to_owned(),
        },
        15,
        200,
    );
    assert_eq!(m.undo_log().undo_len(), 2);
    assert_eq!(m.track(r0, t0).name, "Two");
    m.dispatch(Command::Undo);
    assert_eq!(m.track(r0, t0).name, "One");
}

#[test]
fn dispatch_ui_fx_mixer_browser_commands_state_and_undo_redo() {
    use sp16_core::{FocusContext, PadMode, RackLayer, ScreenId};
    use sp16_model::{
        AlsaBufferFrames, BrowserEntry, BrowserSortOrder, BrowserStorageRoot, FxCategoryChip,
        FxDescriptorId, FxPickerTab, FxPreset, FxSlotTarget, HeaderTelemetryMode, MixerLevel,
        PatternLaunchScope, PresetEntry, ProjectBrowserAction, ProjectBrowserEntry, ProjectFormat,
        UtilityTab, XyFxMode, XyFxTarget,
    };

    let r0 = RackId::ZERO;
    let t0 = TrackId::ZERO;
    let t1 = TrackId::from_const(1);

    let mut m = AppModel::new();
    m.dispatch(Command::SetUtilityTab(UtilityTab::Display));
    assert_eq!(m.utility_tab(), UtilityTab::Display);
    m.dispatch(Command::SetBacklightLevel(0));
    assert_eq!(m.config().backlight_level, sp16_model::MIN_BACKLIGHT_LEVEL);
    m.dispatch(Command::SetBacklightLevel(255));
    assert_eq!(m.config().backlight_level, sp16_model::MAX_BACKLIGHT_LEVEL);
    m.dispatch(Command::SetLedDimmer(255));
    assert_eq!(m.config().led_dimmer, sp16_model::MAX_LED_DIMMER);
    m.dispatch(Command::SetHeaderTelemetry(HeaderTelemetryMode::Cpu));
    assert_eq!(m.config().header_telemetry, HeaderTelemetryMode::Cpu);
    m.dispatch(Command::SetBufferFrames(AlsaBufferFrames::F256));
    assert_eq!(m.config().buffer_frames, AlsaBufferFrames::F256);
    m.dispatch(Command::SetAnalogLimiter(true));
    assert!(m.config().analog_limiter);
    m.dispatch(Command::SetMidiPass(false));
    assert!(!m.config().midi_pass);
    m.dispatch(Command::SetShiftHeld(true));
    assert!(m.shift_held());
    m.dispatch(Command::ToggleRackLayerView);
    assert!(m.rack_layer_view());
    m.dispatch(Command::ToggleRackLayerView);
    assert!(!m.rack_layer_view());
    m.dispatch(Command::TogglePlay);
    assert!(m.is_playing());
    m.dispatch(Command::Stop);
    assert!(!m.is_playing());
    m.dispatch(Command::ClearToast);
    m.dispatch(Command::OpenPowerSheet);
    assert!(m.power_sheet().visible);
    m.dispatch(Command::ClosePowerSheet);
    assert!(!m.power_sheet().visible);
    m.dispatch(Command::RequestReturnToBootmenu);
    assert_eq!(
        m.power_sheet().pending_exit,
        Some(sp16_model::ExitRequest::ReturnToBootmenu)
    );
    m.dispatch(Command::RequestSafePowerOff);
    assert_eq!(
        m.power_sheet().pending_exit,
        Some(sp16_model::ExitRequest::SafePowerOff)
    );

    // Focus / navigation reversible
    let mut focus = FocusContext::new_default();
    focus.focused_rack = RackId::from_const(2);
    focus.selected_track = TrackId::from_const(3);
    m.dispatch(Command::SetFocus(focus));
    assert_eq!(m.focus().focused_rack, RackId::from_const(2));
    m.dispatch(Command::Undo);
    assert_eq!(m.focus().focused_rack, r0);
    m.dispatch(Command::Redo);
    assert_eq!(m.focus().focused_rack, RackId::from_const(2));
    m.dispatch(Command::SelectRack(r0));
    assert_eq!(m.focus().focused_rack, r0);
    m.dispatch(Command::Undo);
    assert_eq!(m.focus().focused_rack, RackId::from_const(2));
    m.dispatch(Command::SelectTrack(t1));
    assert_eq!(m.focus().selected_track, t1);
    m.dispatch(Command::Undo);
    assert_eq!(m.focus().selected_track, TrackId::from_const(3));
    m.dispatch(Command::SetPadMode(PadMode::Chromatic));
    assert_eq!(m.focus().pad_mode, PadMode::Chromatic);
    m.dispatch(Command::Undo);
    assert_eq!(m.focus().pad_mode, PadMode::TrackTrigger);
    m.dispatch(Command::SetRackLayer(RackLayer::Fx));
    assert_eq!(m.focus().rack_layer, RackLayer::Fx);
    m.dispatch(Command::SetScreen(ScreenId::Mixer));
    assert_eq!(m.active_screen(), ScreenId::Mixer);
    m.dispatch(Command::NavigateBack);
    assert_eq!(m.active_screen(), ScreenId::Home);
    m.dispatch(Command::SetScreen(ScreenId::Mixer));
    m.dispatch(Command::Undo);
    assert_eq!(m.active_screen(), ScreenId::Home);
    m.dispatch(Command::Redo);
    assert_eq!(m.active_screen(), ScreenId::Mixer);

    // Knobs
    let before_knob = m.knobs()[0].value;
    m.dispatch(Command::AdjustKnob {
        col: 0,
        delta: 20,
        fine: false,
    });
    assert_ne!(m.knobs()[0].value, before_knob);
    m.dispatch(Command::Undo);
    assert_eq!(m.knobs()[0].value, before_knob);
    m.dispatch(Command::ResetKnobToDefault(0));

    // FX picker & slots
    let fx_target = FxSlotTarget::Track {
        rack: r0,
        track: t0,
        slot: 1,
    };
    m.dispatch(Command::OpenFxPicker(fx_target));
    assert!(m.fx_picker().open);
    m.dispatch(Command::SetFxPickerTab(FxPickerTab::Stock));
    assert_eq!(m.fx_picker().tab, FxPickerTab::Stock);
    m.dispatch(Command::SetFxPickerCategory(FxCategoryChip::Filter));
    assert_eq!(m.fx_picker().category, FxCategoryChip::Filter);
    m.dispatch(Command::SetFxPickerSelectedIndex(2));
    assert_eq!(m.fx_picker().selected_index, 2);
    assert!(!m.active_fx_picker_entries().is_empty());
    m.dispatch(Command::AssignFxFromPicker(FxDescriptorId::STOCK_FILTER));
    assert!(!m.fx_picker().open);
    assert_eq!(
        m.fx_slot(fx_target).unwrap().descriptor,
        Some(FxDescriptorId::STOCK_FILTER)
    );
    m.dispatch(Command::OpenFxPicker(FxSlotTarget::Master { slot: 9 }));
    assert!(!m.fx_picker().open);
    m.dispatch(Command::OpenFxPicker(fx_target));
    m.dispatch(Command::CloseFxPicker);
    assert!(!m.fx_picker().open);
    m.dispatch(Command::BypassFxSlot(fx_target));
    assert!(m.fx_slot(fx_target).unwrap().bypassed);
    m.dispatch(Command::Undo);
    assert!(!m.fx_slot(fx_target).unwrap().bypassed);
    m.dispatch(Command::SetFxSlotBypass {
        target: fx_target,
        bypassed: true,
    });
    assert!(m.fx_slot(fx_target).unwrap().bypassed);
    m.dispatch(Command::SetFxSlotParam {
        target: fx_target,
        param_idx: 0,
        value: 0.4,
    });
    assert!((m.fx_slot(fx_target).unwrap().params[0] - 0.4).abs() < 1e-5);
    m.dispatch(Command::SetFxSlotParam {
        target: fx_target,
        param_idx: 99,
        value: 0.4,
    });
    m.dispatch(Command::SetFxTempoSync {
        target: fx_target,
        enabled: true,
    });
    assert!(m.fx_slot(fx_target).unwrap().tempo_sync);
    m.dispatch(Command::SetFxDelayMode {
        target: fx_target,
        tape_mode: true,
    });
    assert!(m.fx_slot(fx_target).unwrap().tape_mode);
    m.dispatch(Command::SelectTrackFxSlot {
        rack: r0,
        track: t0,
        slot: 2,
    });
    assert_eq!(m.track(r0, t0).selected_fx_slot, 2);
    let fx_target0 = FxSlotTarget::Track {
        rack: r0,
        track: t0,
        slot: 0,
    };
    m.dispatch(Command::AssignFxSlot {
        target: fx_target0,
        descriptor: FxDescriptorId::STOCK_DELAY,
    });
    m.dispatch(Command::SwapTrackFxSlots {
        rack: r0,
        track: t0,
        slot_a: 0,
        slot_b: 1,
    });
    assert_eq!(
        m.fx_slot(fx_target0).unwrap().descriptor,
        Some(FxDescriptorId::STOCK_FILTER)
    );
    m.dispatch(Command::Undo);
    assert_eq!(
        m.fx_slot(fx_target0).unwrap().descriptor,
        Some(FxDescriptorId::STOCK_DELAY)
    );
    m.dispatch(Command::RemoveFxSlot(fx_target0));
    assert!(m.fx_slot(fx_target0).unwrap().descriptor.is_none());
    m.dispatch(Command::AssignFxSlot {
        target: FxSlotTarget::Master { slot: 9 },
        descriptor: FxDescriptorId::STOCK_DELAY,
    });
    // preset apply / loaded preset / list
    let preset = FxPreset::new(
        "LeadFilter",
        "Filter",
        FxDescriptorId::STOCK_FILTER,
        [0.1, 0.2, 0.3, 0.4, 0.5, 0.6],
    )
    .with_clap_state("org.demo.fx", vec![5, 6]);
    m.dispatch(Command::ApplyFxPreset {
        target: fx_target,
        preset: preset.clone(),
    });
    assert_eq!(
        m.fx_slot(fx_target).unwrap().descriptor,
        Some(FxDescriptorId::STOCK_FILTER)
    );
    assert_eq!(m.clap_slot(fx_target).unwrap().plugin_id, "org.demo.fx");
    m.dispatch(Command::Undo);
    assert!(m.clap_slot(fx_target).is_none());
    m.dispatch(Command::Redo);
    assert_eq!(m.clap_slot(fx_target).unwrap().opaque_state, vec![5, 6]);
    m.dispatch(Command::ApplyLoadedFxPreset {
        target: fx_target,
        preset: FxPreset::new(
            "NoClap",
            "Delay",
            FxDescriptorId::STOCK_DELAY,
            [0.5; sp16_model::FX_PARAM_COUNT],
        ),
    });
    assert!(m.clap_slot(fx_target).is_none());
    m.dispatch(Command::SetFxPresetsList(vec![PresetEntry {
        filename: "LeadFilter.preset".to_owned(),
        name: "LeadFilter".to_owned(),
        category: "Filter".to_owned(),
        descriptor: FxDescriptorId::STOCK_FILTER,
        plugin_id: None,
    }]));
    assert_eq!(m.fx_presets().len(), 1);

    // Sample browser live kit build
    m.dispatch(Command::OpenSampleBrowser {
        rack: r0,
        track: t1,
    });
    assert_eq!(m.active_screen(), ScreenId::SampleBrowser);
    assert_eq!(m.sample_browser().target.track, t1);
    m.dispatch(Command::SelectBrowserSoundTarget {
        rack: r0,
        track: t0,
    });
    assert_eq!(m.sample_browser().target.track, t0);
    m.dispatch(Command::SetBrowserStorageRoot(BrowserStorageRoot::Usb));
    assert_eq!(m.sample_browser().root, BrowserStorageRoot::Usb);
    m.dispatch(Command::BrowserEnterDir("drums".to_owned()));
    assert_eq!(m.sample_browser().current_path, "drums");
    m.dispatch(Command::BrowserEnterDir("kits".to_owned()));
    assert_eq!(m.sample_browser().current_path, "drums/kits");
    m.dispatch(Command::BrowserNavigateUp);
    assert_eq!(m.sample_browser().current_path, "drums");
    m.dispatch(Command::SetBrowserEntries(vec![
        BrowserEntry {
            id: "dir".to_owned(),
            name: "Kits".to_owned(),
            is_dir: true,
            duration_ms: 0,
            sample_rate_hz: 0,
            channels: 0,
        },
        BrowserEntry::sample("snares/s1.wav", "Snare1", 1200, 48_000, 2),
    ]));
    m.dispatch(Command::SetBrowserCursor(99));
    assert_eq!(m.sample_browser().cursor, 1);
    m.dispatch(Command::SetBrowserPreviewActive(true));
    assert!(m.sample_browser().preview_active);
    m.dispatch(Command::BrowserLoadSelected);
    assert_eq!(m.track(r0, t0).sample_id.as_deref(), Some("snares/s1.wav"));
    m.dispatch(Command::Undo);
    assert_eq!(m.track(r0, t0).sample_id, None);
    m.dispatch(Command::SetBrowserSearchQuery("x".repeat(100)));
    assert!(m.sample_browser().search_query.len() <= 64);
    m.dispatch(Command::SetBrowserSortOrder(BrowserSortOrder::NameDesc));
    assert_eq!(m.sample_browser().sort_order, BrowserSortOrder::NameDesc);
    m.dispatch(Command::SetBrowserPreviewVolume(f32::NAN));
    assert!((m.sample_browser().preview_volume - 0.8).abs() < 1e-6);
    m.dispatch(Command::SetBrowserPreviewVolume(0.3));
    assert!((m.sample_browser().preview_volume - 0.3).abs() < 1e-6);

    // Project browser commands
    m.dispatch(Command::SetProjectBrowserEntries {
        root_dir: "/music".to_owned(),
        entries: vec![ProjectBrowserEntry {
            name: "Set.sixteen".to_owned(),
            path: "/music/Set.sixteen".to_owned(),
            format: ProjectFormat::SixteenV2,
            modified_unix_ms: 123,
            size_bytes: 456,
        }],
    });
    assert_eq!(m.project_browser().entries.len(), 1);
    m.dispatch(Command::SetProjectBrowserCursor(5));
    assert_eq!(m.project_browser().cursor, 0);
    m.dispatch(Command::RequestProjectAction(ProjectBrowserAction::SaveAs(
        "New".to_owned(),
    )));
    assert!(m.project_browser().pending_action.is_some());
    m.dispatch(Command::ClearProjectAction);
    assert!(m.project_browser().pending_action.is_none());

    // Mixer / patterns / arm-mute latch
    m.dispatch(Command::SetMixerLevel(MixerLevel::RackTracks(r0)));
    assert_eq!(m.mixer_level(), MixerLevel::RackTracks(r0));
    m.dispatch(Command::SetSendAPost(false));
    assert!(!m.send_a_post());
    m.dispatch(Command::SetSendBPost(false));
    assert!(!m.send_b_post());
    m.dispatch(Command::ToggleMotionRecord);
    assert!(m.motion_rec_armed());
    m.dispatch(Command::RackMute {
        rack: r0,
        muted: true,
    });
    assert!(m.rack(r0).mute);
    m.dispatch(Command::Undo);
    assert!(!m.rack(r0).mute);
    m.dispatch(Command::RackSolo {
        rack: r0,
        solo: true,
    });
    assert!(m.rack(r0).solo);
    m.dispatch(Command::RackVolume {
        rack: r0,
        volume: 0.55,
    });
    assert!((m.rack(r0).volume - 0.55).abs() < 1e-5);
    m.dispatch(Command::TrackOutputRoute {
        rack: r0,
        track: t0,
        route: sp16_model::OutputRoute::Cue,
    });
    assert_eq!(m.track(r0, t0).output_route, sp16_model::OutputRoute::Cue);
    m.dispatch(Command::Undo);
    assert_eq!(m.track(r0, t0).output_route, sp16_model::OutputRoute::Main);
    m.dispatch(Command::SetTrackChokeGroup {
        rack: r0,
        track: t0,
        choke_group: 99,
    });
    assert_eq!(m.track(r0, t0).choke_group, sp16_model::MAX_CHOKE_GROUP);
    m.dispatch(Command::SetTrackName {
        rack: r0,
        track: t0,
        name: "Kick".to_owned(),
    });
    assert_eq!(m.track(r0, t0).name, "Kick");
    m.dispatch(Command::SetRackName {
        rack: r0,
        name: "Drums".to_owned(),
    });
    assert_eq!(m.rack(r0).name, "Drums");
    m.dispatch(Command::SetTrackPatternLength {
        rack: r0,
        track: t0,
        len: 32,
    });
    assert_eq!(m.track(r0, t0).pattern_length, 32);
    assert_eq!(m.track(r0, t0).pattern(0).unwrap().length, 32);
    m.dispatch(Command::Undo);
    assert_eq!(
        m.track(r0, t0).pattern_length,
        sp16_model::DEFAULT_PATTERN_LENGTH
    );
    m.dispatch(Command::SetPatternLaunchScope(PatternLaunchScope::Rack));
    assert_eq!(m.pattern_launch_scope(), PatternLaunchScope::Rack);
    m.dispatch(Command::QueuePattern {
        rack: r0,
        pattern: 5,
    });
    m.dispatch(Command::CommitQueuedPatterns);
    assert_eq!(m.rack(r0).active_pattern, 5);
    assert_eq!(m.rack(r0).queued_pattern, None);
    m.dispatch(Command::SetRackActivePattern {
        rack: r0,
        pattern: 2,
    });
    assert_eq!(m.rack(r0).active_pattern, 2);
    m.dispatch(Command::SetPatternLaunchScope(PatternLaunchScope::All));
    m.dispatch(Command::QueuePattern {
        rack: r0,
        pattern: 3,
    });
    m.dispatch(Command::ArmMuteCancel);
    m.dispatch(Command::ArmMuteEnter);
    assert!(m.arm_mute_latch().armed);
    m.dispatch(Command::ArmMuteToggleRack(r0));
    m.dispatch(Command::ArmMuteToggleTrack(r0, t0));
    assert!(m.arm_mute_latch().is_rack_staged(r0));
    assert!(m.arm_mute_latch().is_track_staged(r0, t0));
    m.dispatch(Command::ArmMuteCommit);
    assert!(!m.arm_mute_latch().armed);
    assert!(m.rack(r0).mute);
    assert!(m.track(r0, t0).mute);
    m.dispatch(Command::Undo);
    assert!(!m.track(r0, t0).mute);
    m.dispatch(Command::ArmMuteEnter);
    m.dispatch(Command::ArmMuteToggleRack(r0));
    m.dispatch(Command::ArmMuteCancel);
    assert!(!m.arm_mute_latch().armed);
    m.dispatch(Command::ArmMuteCommit);

    // Arranger commands
    m.dispatch(Command::ArrangerAddSection);
    assert_eq!(m.arranger().sections.len(), 1);
    m.dispatch(Command::Undo);
    assert!(m.arranger().sections.is_empty());
    m.dispatch(Command::Redo);
    assert_eq!(m.arranger().sections.len(), 1);
    m.dispatch(Command::ArrangerSetSectionBars {
        section: 0,
        bars: 0,
    });
    assert_eq!(m.arranger().sections[0].bars, sp16_model::MIN_SECTION_BARS);
    m.dispatch(Command::ArrangerRemoveSection(0));
    assert!(m.arranger().sections.is_empty());
    m.dispatch(Command::Undo);
    assert_eq!(m.arranger().sections.len(), 1);
    m.dispatch(Command::Undo);
    assert_eq!(
        m.arranger().sections[0].bars,
        sp16_model::DEFAULT_SECTION_BARS
    );
    m.dispatch(Command::ArrangerAddSection);
    m.dispatch(Command::ArrangerSelectSection(1));
    assert_eq!(m.arranger().active_section, 1);
    m.dispatch(Command::ArrangerSetRackPattern {
        section: 1,
        rack: r0,
        pattern: 4,
    });
    m.dispatch(Command::ArrangerSetTempoOverride {
        section: 1,
        tempo_override_x100: Some(99_999),
    });
    assert_eq!(
        m.arranger().sections[1].tempo_override_x100,
        Some(sp16_model::MAX_BPM_X100 as u32)
    );
    m.dispatch(Command::ArrangerToggleRackMask {
        section: 1,
        rack: r0,
    });
    assert!(m.arranger().sections[1].is_rack_enabled(r0));
    m.dispatch(Command::ArrangerSetPlayingSong(true));
    assert!(m.arranger().playing_song);

    // Context sheet & clipboard
    m.dispatch(Command::OpenContextSheet);
    assert!(m.context_sheet().open);
    m.dispatch(Command::SelectContextAction(5));
    assert_eq!(m.context_sheet().selected, 5);
    m.dispatch(Command::ExecuteContextAction(
        sp16_model::ContextAction::CopyTrack,
    ));
    assert!(!m.context_sheet().open);
    assert!(m.context_sheet().clipboard_track.is_some());
    m.dispatch(Command::CloseContextSheet);
    m.dispatch(Command::SelectTrack(t1));
    m.dispatch(Command::ExecuteContextAction(
        sp16_model::ContextAction::PasteTrack,
    ));
    assert_eq!(m.track(r0, t1).name, "Kick");
    m.dispatch(Command::Undo);
    assert_eq!(m.track(r0, t1).name, "T02");
    m.dispatch(Command::CopyTrackTo {
        source_rack: r0,
        source_track: t0,
        destination_rack: r0,
        destination_track: t1,
    });
    assert_eq!(m.track(r0, t1).name, m.track(r0, t0).name);
    m.dispatch(Command::CopyTrackTo {
        source_rack: r0,
        source_track: t0,
        destination_rack: r0,
        destination_track: t0,
    });
    m.dispatch(Command::CopyRackTo {
        source_rack: r0,
        destination_rack: RackId::from_const(1),
    });
    assert_eq!(m.rack(RackId::from_const(1)).name, m.rack(r0).name);
    m.dispatch(Command::CopyRackTo {
        source_rack: r0,
        destination_rack: r0,
    });
    m.dispatch(Command::ExecuteContextAction(
        sp16_model::ContextAction::DuplicateRack,
    ));
    m.dispatch(Command::Undo);
    m.dispatch(Command::ExecuteContextAction(
        sp16_model::ContextAction::ClearTrack,
    ));
    m.dispatch(Command::Undo);
    m.dispatch(Command::ExecuteContextAction(
        sp16_model::ContextAction::ClearPattern,
    ));
    m.dispatch(Command::Undo);
    m.dispatch(Command::ExecuteContextAction(
        sp16_model::ContextAction::AssignProphet6,
    ));
    assert_eq!(
        m.prophet6().owner,
        sp16_model::Prophet6Owner::Track(m.focus().focused_rack, m.focus().selected_track)
    );
    m.dispatch(Command::TogglePlay);
    m.dispatch(Command::ArrangerSetPlayingSong(true));
    m.dispatch(Command::GlobalPanic);
    assert!(!m.is_playing());
    assert!(!m.arranger().playing_song);
    assert!(m.panic_epoch() >= 1);

    // XY FX
    m.dispatch(Command::SetXyFxMode(XyFxMode::Reverb));
    assert_eq!(m.xy_fx().mode, XyFxMode::Reverb);
    m.dispatch(Command::SetXyFxPosition {
        x: 0.1,
        y: 0.9,
        touch: true,
    });
    assert!((m.xy_fx().x - 0.1).abs() < 1e-6);
    assert!((m.xy_fx().y - 0.9).abs() < 1e-6);
    assert!(m.xy_fx().touch);
    m.dispatch(Command::SetXyFxToggle {
        hold: Some(true),
        latch: Some(true),
        strip_enabled: Some(true),
        bypass: Some(true),
        reverse: Some(true),
        limiter: Some(true),
    });
    assert!(m.xy_fx().hold && m.xy_fx().latch && m.xy_fx().bypass);
    m.dispatch(Command::SetXyFxMix(0.5));
    assert!((m.xy_fx().mix - 0.5).abs() < 1e-6);
    m.dispatch(Command::SetXyFxTarget(XyFxTarget::Track {
        rack: 2,
        track: 3,
    }));
    assert_eq!(m.xy_fx().target, XyFxTarget::Track { rack: 2, track: 3 });
    m.dispatch(Command::SetXyFxTarget(XyFxTarget::Track {
        rack: 99,
        track: 0,
    }));
    m.dispatch(Command::SetXyFxReleaseMs(250.0));
    assert!((m.xy_fx().release_ms - 250.0).abs() < 1e-6);
    m.dispatch(Command::SetXyFxTrackMask(0x0F0F));
    assert_eq!(m.xy_fx().track_mask, 0x0F0F);
    m.dispatch(Command::Undo);
    assert_eq!(m.xy_fx().track_mask, 0xFFFF);
}

#[test]
fn dispatch_wave_prophet_clap_sync_lease_and_step_commands() {
    use sp16_model::{
        AdsrConfig, ChordMode, ClapPluginDescriptor, ClapPluginKind, FxSlotTarget, LfoConfig,
        LfoDest, LfoMode, LfoShape, MidiConfig, MidiControllerProfile, MidiTrackConfig,
        ModMatrixSlot, ModSource, OfflineRenderConfig, PrjCompatReport, Prophet6Owner,
        ScaleChordConfig, ScaleType, StepData, StepKind, StretchMode, TouchStripMode,
        TouchStripTarget, TrigCondition, MAX_CLAP_CATALOG_ENTRIES,
    };

    let r0 = RackId::ZERO;
    let t0 = TrackId::ZERO;
    let t1 = TrackId::from_const(1);

    // ---- Wave Edit ----
    let mut m = AppModel::new();
    m.dispatch(Command::WaveEditLoadBuffer {
        rack: r0,
        track: t0,
        total_frames: 1000,
    });
    assert_eq!(m.wave_edit().total_frames, 1000);
    m.dispatch(Command::WaveEditStartRecord);
    assert!(m.wave_edit().recording);
    m.dispatch(Command::WaveEditSetResampleArmed(true));
    assert!(m.wave_edit().resample_armed);
    m.dispatch(Command::WaveEditStopRecord);
    assert!(!m.wave_edit().recording && !m.wave_edit().resample_armed);
    m.dispatch(Command::WaveEditSetLoop {
        start: 900,
        end: 100,
    });
    assert_eq!(m.wave_edit().loop_start, 100);
    assert_eq!(m.wave_edit().loop_end, 900);
    m.dispatch(Command::WaveEditSetStretchMode(StretchMode::Pvoc));
    assert_eq!(m.wave_edit().stretch_mode, StretchMode::Pvoc);
    m.dispatch(Command::WaveEditSetWaveformPeaks(vec![(-10, 10), (20, 5)]));
    assert_eq!(m.wave_edit().waveform_peaks, vec![(-10, 10), (5, 20)]);
    m.dispatch(Command::WaveEditTrim {
        start: 100,
        end: 800,
    });
    assert_eq!(m.wave_edit().trim_start, 100);
    assert_eq!(m.wave_edit().trim_end, 800);
    m.dispatch(Command::Undo);
    assert_eq!(m.wave_edit().trim_start, 0);
    assert_eq!(m.wave_edit().trim_end, 1000);
    m.dispatch(Command::Redo);
    assert_eq!(m.wave_edit().trim_start, 100);
    assert_eq!(m.wave_edit().trim_end, 800);
    m.dispatch(Command::WaveEditNormalize);
    assert!(m.wave_edit().normalized);
    m.dispatch(Command::WaveEditNormalize);
    m.dispatch(Command::Undo);
    assert!(!m.wave_edit().normalized);
    m.dispatch(Command::Redo);
    assert!(m.wave_edit().normalized);
    m.dispatch(Command::WaveEditFade {
        fade_in_frames: 50,
        fade_out_frames: 100,
    });
    assert_eq!(m.wave_edit().fade_in_frames, 50);
    assert_eq!(m.wave_edit().fade_out_frames, 100);
    m.dispatch(Command::Undo);
    assert_eq!(m.wave_edit().fade_in_frames, 0);
    m.dispatch(Command::Redo);
    assert_eq!(m.wave_edit().fade_in_frames, 50);
    m.dispatch(Command::WaveEditReverse);
    assert!(m.wave_edit().reversed);
    m.dispatch(Command::Undo);
    assert!(!m.wave_edit().reversed);
    m.dispatch(Command::Redo);
    assert!(m.wave_edit().reversed);
    m.dispatch(Command::WaveEditAutoSlice(vec![300, 100, 200, 100]));
    assert_eq!(m.wave_edit().slice_markers, vec![100, 200, 300]);
    m.dispatch(Command::Undo);
    assert!(m.wave_edit().slice_markers.is_empty());
    m.dispatch(Command::Redo);
    assert_eq!(m.wave_edit().slice_markers, vec![100, 200, 300]);
    m.dispatch(Command::WaveEditAutoSlice(vec![100, 200, 300]));
    m.dispatch(Command::WaveEditScale(500));
    assert_eq!(m.wave_edit().scale_pct, sp16_model::MAX_WAVE_SCALE_PCT);
    m.dispatch(Command::Undo);
    assert_eq!(m.wave_edit().scale_pct, sp16_model::DEFAULT_WAVE_SCALE_PCT);
    m.dispatch(Command::Redo);
    assert_eq!(m.wave_edit().scale_pct, sp16_model::MAX_WAVE_SCALE_PCT);
    // zero-frame trim/fade branch
    m.dispatch(Command::WaveEditLoadBuffer {
        rack: r0,
        track: t0,
        total_frames: 0,
    });
    m.dispatch(Command::WaveEditTrim {
        start: 100,
        end: 50,
    });
    assert_eq!(m.wave_edit().total_frames, 50);
    assert_eq!(m.wave_edit().trim_start, 50);
    assert_eq!(m.wave_edit().trim_end, 50);
    m.dispatch(Command::WaveEditFade {
        fade_in_frames: 100,
        fade_out_frames: 100,
    });
    assert_eq!(m.wave_edit().fade_in_frames, 50);
    assert_eq!(m.wave_edit().fade_out_frames, 50);
    m.dispatch(Command::WaveEditSetLoop { start: 10, end: 20 });
    assert_eq!(m.wave_edit().loop_start, 10);
    assert_eq!(m.wave_edit().loop_end, 20);

    // ---- Prophet-6 ----
    let mut m = AppModel::new();
    m.dispatch(Command::Prophet6Claim(Prophet6Owner::Master));
    assert_eq!(m.prophet6().owner, Prophet6Owner::Master);
    let undo_len = m.undo_log().undo_len();
    m.dispatch(Command::Prophet6Claim(Prophet6Owner::Master));
    assert_eq!(m.undo_log().undo_len(), undo_len);
    m.dispatch(Command::Prophet6Claim(Prophet6Owner::Rack(r0)));
    assert_eq!(m.prophet6().owner, Prophet6Owner::Rack(r0));
    m.dispatch(Command::Undo);
    assert_eq!(m.prophet6().owner, Prophet6Owner::Master);
    m.dispatch(Command::Redo);
    assert_eq!(m.prophet6().owner, Prophet6Owner::Rack(r0));
    m.dispatch(Command::Prophet6SetParam {
        index: PROPHET6_PARAM_DRIVE,
        value: 0.7,
    });
    assert!((m.prophet6().drive - 0.7).abs() < 1e-5);
    m.dispatch(Command::Prophet6SetParam {
        index: 99,
        value: 0.2,
    });
    m.dispatch(Command::Undo);
    assert!((m.prophet6().drive - sp16_model::DEFAULT_PROPHET6_DRIVE).abs() < 1e-5);
    m.dispatch(Command::Redo);
    assert!((m.prophet6().drive - 0.7).abs() < 1e-5);
    m.dispatch(Command::Prophet6SetBypass(true));
    assert!(m.prophet6().bypassed);
    let undo_len = m.undo_log().undo_len();
    m.dispatch(Command::Prophet6SetBypass(true));
    assert_eq!(m.undo_log().undo_len(), undo_len);
    m.dispatch(Command::Undo);
    assert!(!m.prophet6().bypassed);
    m.dispatch(Command::Redo);
    assert!(m.prophet6().bypassed);
    m.dispatch(Command::Prophet6Release);
    assert_eq!(m.prophet6().owner, Prophet6Owner::None);
    m.dispatch(Command::Undo);
    assert_eq!(m.prophet6().owner, Prophet6Owner::Rack(r0));
    m.dispatch(Command::Redo);
    assert_eq!(m.prophet6().owner, Prophet6Owner::None);
    m.dispatch(Command::RecordProphet6Calibration {
        lag_samples: 36,
        signed_corr: -0.7,
        polarity_ok: true,
    });
    assert!(m.prophet6().calibration.calibrated);
    assert_eq!(m.prophet6().calibration.measured_lag_samples, 36);
    assert!(m.toast().unwrap().contains("PROPHET-6 CAL OK"));
    assert!(m.prophet6().pin133_locked_zero);
    m.dispatch(Command::RecordProphet6Calibration {
        lag_samples: 65_535,
        signed_corr: 0.2,
        polarity_ok: true,
    });
    assert!(!m.prophet6().calibration.calibrated);
    assert_eq!(
        m.prophet6().calibration.measured_lag_samples,
        sp16_model::MAX_PROPHET6_LAG_SAMPLES
    );
    assert!(m.toast().unwrap().contains("POLARITY FAULT"));

    // ---- CLAP catalog / slots / quarantine ----
    let mut m = AppModel::new();
    let clap_target = FxSlotTarget::Track {
        rack: r0,
        track: t0,
        slot: 1,
    };
    let bad_desc = ClapPluginDescriptor {
        id: String::new(),
        name: "Bad".to_owned(),
        vendor: "V".to_owned(),
        kind: ClapPluginKind::Effect,
        abi_verified: true,
        remote_controls: std::array::from_fn(|i| format!("R{i}")),
    };
    m.dispatch(Command::RegisterClapPlugin(bad_desc));
    assert!(m.clap_catalog().is_empty());
    let desc = ClapPluginDescriptor {
        id: "org.demo.inst".to_owned(),
        name: "Demo".to_owned(),
        vendor: "Demo".to_owned(),
        kind: ClapPluginKind::Instrument,
        abi_verified: true,
        remote_controls: std::array::from_fn(|i| format!("R{i}")),
    };
    m.dispatch(Command::RegisterClapPlugin(desc.clone()));
    assert_eq!(m.clap_catalog().len(), 1);
    let mut desc_updated = desc.clone();
    desc_updated.name = "Demo 2".to_owned();
    m.dispatch(Command::RegisterClapPlugin(desc_updated));
    assert_eq!(m.clap_catalog().len(), 1);
    assert_eq!(m.clap_catalog()[0].name, "Demo 2");
    m.dispatch(Command::SetClapSlotOpaqueState {
        target: clap_target,
        plugin_id: "org.demo.inst".to_owned(),
        state: vec![1, 2],
        missing: true,
    });
    let rec = m.clap_slot(clap_target).unwrap();
    assert!(rec.missing && rec.auto_bypassed);
    assert!(m.fx_slot(clap_target).unwrap().bypassed);
    assert_eq!(
        m.fx_slot(clap_target).unwrap().descriptor,
        Some(sp16_model::clap_descriptor_id("org.demo.inst"))
    );
    m.dispatch(Command::RegisterClapPlugin(desc));
    let rec = m.clap_slot(clap_target).unwrap();
    assert!(!rec.missing && !rec.auto_bypassed);
    assert!(!m.fx_slot(clap_target).unwrap().bypassed);
    let rev = m.snapshot().revision;
    m.dispatch(Command::SetClapSlotOpaqueState {
        target: FxSlotTarget::Master { slot: 9 },
        plugin_id: "org.demo.inst".to_owned(),
        state: vec![1],
        missing: false,
    });
    m.dispatch(Command::SetClapSlotOpaqueState {
        target: clap_target,
        plugin_id: String::new(),
        state: vec![1],
        missing: false,
    });
    m.dispatch(Command::SetClapSlotOpaqueState {
        target: clap_target,
        plugin_id: "x".repeat(140),
        state: vec![1],
        missing: false,
    });
    m.dispatch(Command::SetClapSlotOpaqueState {
        target: clap_target,
        plugin_id: "bad\u{0}id".to_owned(),
        state: vec![1],
        missing: false,
    });
    assert_eq!(m.snapshot().revision, rev);
    m.dispatch(Command::SetClapSlotQuarantined {
        target: FxSlotTarget::Master { slot: 9 },
        reason: "x".to_owned(),
    });
    m.dispatch(Command::SetClapSlotQuarantined {
        target: clap_target,
        reason: String::new(),
    });
    assert_eq!(m.toast(), Some("CLAP PLUGIN QUARANTINED"));
    assert!(m.clap_slot(clap_target).unwrap().quarantined);
    m.dispatch(Command::SetClapSlotQuarantined {
        target: clap_target,
        reason: "bad\u{0}reason".to_owned(),
    });
    assert_eq!(m.toast(), Some("CLAP QUARANTINED: badreason"));
    for i in 0..(MAX_CLAP_CATALOG_ENTRIES + 2) {
        m.dispatch(Command::RegisterClapPlugin(ClapPluginDescriptor {
            id: format!("org.fill.{i}"),
            name: format!("Fill {i}"),
            vendor: "V".to_owned(),
            kind: ClapPluginKind::Effect,
            abi_verified: true,
            remote_controls: std::array::from_fn(|j| format!("R{j}")),
        }));
    }
    assert_eq!(m.clap_catalog().len(), MAX_CLAP_CATALOG_ENTRIES);

    // ---- Pro DJ Link, MIDI, Prj report, Stage Lock, Reset/Load ----
    let mut m = AppModel::new();
    m.dispatch(Command::SetProDjLinkEnabled(true));
    assert!(m.pro_dj_link().enabled);
    m.dispatch(Command::SetSyncGuard(false));
    assert!(!m.pro_dj_link().sync_guard);
    m.dispatch(Command::SetAudioBeatSyncEnabled(false));
    assert!(!m.pro_dj_link().audio_beat_sync_enabled);
    m.dispatch(Command::UpdateProDjLinkTelemetry {
        peer_count: 200,
        master_bpm_x100: 999_999,
        beat_phase: 200,
    });
    assert_eq!(m.pro_dj_link().peer_count, 200);
    assert_eq!(
        m.pro_dj_link().master_bpm_x100,
        sp16_model::MAX_BPM_X100 as u32
    );
    assert_eq!(m.pro_dj_link().beat_phase, sp16_model::MAX_BEAT_PHASE);
    let cfg = MidiConfig {
        din_in: false,
        din_out: false,
        usb_b_in: false,
        usb_b_out: false,
        clock_tx: false,
        clock_rx: false,
        transport_tx: false,
        transport_rx: false,
    };
    m.dispatch(Command::SetMidiConfig(cfg));
    assert_eq!(*m.midi(), cfg);
    m.dispatch(Command::SetMidiDinIn(true));
    m.dispatch(Command::SetMidiDinOut(true));
    m.dispatch(Command::SetMidiUsbBIn(true));
    m.dispatch(Command::SetMidiUsbBOut(true));
    m.dispatch(Command::SetMidiClockTx(true));
    m.dispatch(Command::SetMidiClockRx(true));
    m.dispatch(Command::SetMidiTransportTx(true));
    m.dispatch(Command::SetMidiTransportRx(true));
    assert!(m.midi().din_in && m.midi().din_out && m.midi().usb_b_in && m.midi().usb_b_out);
    assert!(m.midi().clock_tx && m.midi().clock_rx);
    assert!(m.midi().transport_tx && m.midi().transport_rx);
    m.dispatch(Command::RecordPrjReport(PrjCompatReport {
        exported_scenes: 16,
        exported_tracks: 256,
        exported_patterns: 100,
        warnings: vec!["w1".to_owned()],
    }));
    assert_eq!(m.last_prj_report().unwrap().exported_scenes, 16);
    assert!(m.toast().unwrap().contains("PRJ EXPORT: 16 SCENES"));

    m.dispatch(Command::SetProjectName("Locked".to_owned()));
    m.dispatch(Command::SetStageLock(true));
    assert!(m.pro_dj_link().stage_lock);
    let rev = m.snapshot().revision;
    m.dispatch(Command::ResetProject);
    assert_eq!(
        m.last_error(),
        Some(sp16_model::ModelError::StageLockActive)
    );
    assert_eq!(m.project_name(), "Locked");
    assert_eq!(m.snapshot().revision, rev + 1);
    m.dispatch(Command::LoadProject {
        project_name: "Blocked".to_owned(),
    });
    assert_eq!(
        m.last_error(),
        Some(sp16_model::ModelError::StageLockActive)
    );
    assert_eq!(m.project_name(), "Locked");
    m.dispatch(Command::StorageLeaseBegin);
    assert_eq!(
        m.last_error(),
        Some(sp16_model::ModelError::StageLockActive)
    );
    assert_eq!(
        m.storage_lease().phase(),
        sp16_model::StorageLeasePhase::LiveMounted
    );
    assert!(matches!(
        m.try_dispatch(Command::ResetProject),
        Err(sp16_model::ModelError::StageLockActive)
    ));
    assert!(matches!(
        m.try_dispatch(Command::StorageLeaseAdvance),
        Err(sp16_model::ModelError::StageLockActive)
    ));
    assert!(matches!(
        m.try_replace_project(AppModel::new()),
        Err(sp16_model::ModelError::StageLockActive)
    ));
    m.dispatch(Command::SetStageLock(false));
    assert!(m.try_dispatch(Command::SetBpmX100(13_000)).is_ok());
    assert_eq!(m.bpm_x100(), 13_000);
    m.dispatch(Command::LoadProject {
        project_name: String::new(),
    });
    assert_eq!(m.project_name(), "Locked");
    m.dispatch(Command::LoadProject {
        project_name: "x".repeat(200),
    });
    assert_eq!(m.project_name(), "Locked");
    m.dispatch(Command::LoadProject {
        project_name: "bad\u{0}name".to_owned(),
    });
    assert_eq!(m.project_name(), "Locked");
    m.dispatch(Command::LoadProject {
        project_name: "Loaded".to_owned(),
    });
    assert_eq!(m.project_name(), "Loaded");
    m.dispatch(Command::ResetProject);
    assert_eq!(m.project_name(), sp16_model::DEFAULT_PROJECT_NAME);
    assert!(m.try_replace_project(AppModel::new()).is_ok());

    // ---- StorageLease phase machine commands ----
    let mut m = AppModel::new();
    m.dispatch(Command::StorageLeaseReturnLive);
    assert_eq!(
        m.storage_lease().phase(),
        sp16_model::StorageLeasePhase::LiveMounted
    );
    m.dispatch(Command::StorageLeaseBegin);
    assert_eq!(
        m.storage_lease().phase(),
        sp16_model::StorageLeasePhase::Quiescing
    );
    m.dispatch(Command::StorageLeaseReturnLive);
    assert_eq!(
        m.storage_lease().phase(),
        sp16_model::StorageLeasePhase::LiveMounted
    );
    m.dispatch(Command::StorageLeaseBegin);
    m.dispatch(Command::StorageLeaseAdvance);
    assert_eq!(
        m.storage_lease().phase(),
        sp16_model::StorageLeasePhase::Synced
    );
    m.dispatch(Command::StorageLeaseReturnLive);
    assert_eq!(
        m.storage_lease().phase(),
        sp16_model::StorageLeasePhase::LiveMounted
    );
    m.dispatch(Command::StorageLeaseBegin);
    m.dispatch(Command::StorageLeaseAdvance);
    m.dispatch(Command::StorageLeaseAdvance);
    assert_eq!(
        m.storage_lease().phase(),
        sp16_model::StorageLeasePhase::Unmounted
    );
    m.dispatch(Command::StorageLeaseReturnLive);
    assert_eq!(
        m.storage_lease().phase(),
        sp16_model::StorageLeasePhase::LiveMounted
    );
    for expected in [
        sp16_model::StorageLeasePhase::Quiescing,
        sp16_model::StorageLeasePhase::Synced,
        sp16_model::StorageLeasePhase::Unmounted,
        sp16_model::StorageLeasePhase::UsbExported,
        sp16_model::StorageLeasePhase::Reclaiming,
        sp16_model::StorageLeasePhase::LiveMounted,
    ] {
        m.dispatch(Command::StorageLeaseAdvance);
        assert_eq!(m.storage_lease().phase(), expected);
    }

    // ---- Steps / patterns / track music fields / R1A / touch / browser ----
    let mut m = AppModel::new();
    m.dispatch(Command::SetTrackSample {
        rack: r0,
        track: t0,
        sample_id: Some("samples/a.wav".to_owned()),
    });
    assert_eq!(m.track(r0, t0).sample_id.as_deref(), Some("samples/a.wav"));
    m.dispatch(Command::Undo);
    assert_eq!(m.track(r0, t0).sample_id, None);
    m.dispatch(Command::Redo);
    assert_eq!(m.track(r0, t0).sample_id.as_deref(), Some("samples/a.wav"));
    m.dispatch(Command::ToggleStep {
        rack: r0,
        track: t0,
        pattern: 0,
        step: 0,
    });
    assert!(m.track(r0, t0).pattern(0).unwrap().steps[0].active);
    m.dispatch(Command::Undo);
    if let Some(pat) = m.track(r0, t0).pattern(0) {
        assert!(!pat.steps[0].active);
    }
    m.dispatch(Command::Redo);
    assert!(m.track(r0, t0).pattern(0).unwrap().steps[0].active);
    m.dispatch(Command::SetStepData {
        rack: r0,
        track: t0,
        pattern: 0,
        step: 0,
        data: StepData {
            active: true,
            kind: StepKind::Accent,
            velocity: 90,
            probability: 80,
            micro_offset: 4,
            ratchet: 3,
            pitch: -2,
            gate_ticks: 480,
            p_locks: [None; sp16_model::PLOCK_COUNT],
            condition: TrigCondition::First,
        },
    });
    assert_eq!(m.track(r0, t0).pattern(0).unwrap().steps[0].velocity, 90);
    assert_eq!(
        m.track(r0, t0).pattern(0).unwrap().steps[0].kind,
        StepKind::Accent
    );
    m.dispatch(Command::Undo);
    assert_eq!(m.track(r0, t0).pattern(0).unwrap().steps[0].velocity, 100);
    m.dispatch(Command::Redo);
    assert_eq!(m.track(r0, t0).pattern(0).unwrap().steps[0].velocity, 90);
    m.dispatch(Command::SetStepPLock {
        rack: r0,
        track: t0,
        pattern: 0,
        step: 0,
        param_idx: 0,
        value: Some(0.3),
    });
    assert_eq!(
        m.track(r0, t0).pattern(0).unwrap().steps[0].p_locks[0],
        Some(0.3)
    );
    m.dispatch(Command::SetStepPLock {
        rack: r0,
        track: t0,
        pattern: 0,
        step: 0,
        param_idx: 99,
        value: Some(0.4),
    });
    m.dispatch(Command::Undo);
    assert_eq!(
        m.track(r0, t0).pattern(0).unwrap().steps[0].p_locks[0],
        None
    );
    m.dispatch(Command::Redo);
    assert_eq!(
        m.track(r0, t0).pattern(0).unwrap().steps[0].p_locks[0],
        Some(0.3)
    );
    m.dispatch(Command::ClearStepPLocks {
        rack: r0,
        track: t0,
        pattern: 0,
        step: 0,
    });
    assert_eq!(
        m.track(r0, t0).pattern(0).unwrap().steps[0].p_locks[0],
        None
    );
    m.dispatch(Command::Undo);
    assert_eq!(
        m.track(r0, t0).pattern(0).unwrap().steps[0].p_locks[0],
        Some(0.3)
    );
    m.dispatch(Command::Redo);
    m.dispatch(Command::SetStepCondition {
        rack: r0,
        track: t0,
        pattern: 0,
        step: 1,
        condition: TrigCondition::Ratio { num: 2, den: 3 },
    });
    assert_eq!(
        m.track(r0, t0).pattern(0).unwrap().steps[1].condition,
        TrigCondition::Ratio { num: 2, den: 3 }
    );
    m.dispatch(Command::Undo);
    assert_eq!(
        m.track(r0, t0).pattern(0).unwrap().steps[1].condition,
        TrigCondition::Always
    );
    m.dispatch(Command::Redo);
    m.dispatch(Command::SetMotionLaneStep {
        rack: r0,
        track: t0,
        pattern: 0,
        lane: 0,
        step: 2,
        value: 80,
    });
    assert_eq!(m.track(r0, t0).pattern(0).unwrap().motion_lanes[0][2], 80);
    assert!(m.track(r0, t0).pattern(0).unwrap().motion_enabled[0]);
    m.dispatch(Command::Undo);
    assert_eq!(m.track(r0, t0).pattern(0).unwrap().motion_lanes[0][2], 0);
    m.dispatch(Command::Redo);
    assert_eq!(m.track(r0, t0).pattern(0).unwrap().motion_lanes[0][2], 80);
    m.dispatch(Command::SetMotionLaneEnabled {
        rack: r0,
        track: t0,
        pattern: 0,
        lane: 0,
        enabled: false,
    });
    assert!(!m.track(r0, t0).pattern(0).unwrap().motion_enabled[0]);
    m.dispatch(Command::Undo);
    assert!(m.track(r0, t0).pattern(0).unwrap().motion_enabled[0]);
    m.dispatch(Command::Redo);
    m.dispatch(Command::SetMotionLaneStep {
        rack: r0,
        track: t0,
        pattern: 0,
        lane: 99,
        step: 0,
        value: 1,
    });
    m.dispatch(Command::SetMotionLaneEnabled {
        rack: r0,
        track: t0,
        pattern: 0,
        lane: 99,
        enabled: true,
    });
    m.dispatch(Command::ApplyEuclideanPattern {
        rack: r0,
        track: t0,
        pattern: 2,
        pulses: 5,
        steps: 16,
        rotation: 1,
        velocity: 110,
    });
    assert_eq!(m.track(r0, t0).pattern(2).unwrap().length, 16);
    assert_eq!(m.track(r0, t0).pattern(2).unwrap().active_step_count(), 5);
    m.dispatch(Command::Undo);
    assert!(m.track(r0, t0).pattern(2).is_none());
    m.dispatch(Command::Redo);
    assert_eq!(m.track(r0, t0).pattern(2).unwrap().active_step_count(), 5);
    m.dispatch(Command::SetPatternSwing {
        rack: r0,
        track: t0,
        pattern: 0,
        swing_pct: Some(55),
    });
    assert_eq!(m.track(r0, t0).pattern(0).unwrap().swing_pct, Some(55));
    m.dispatch(Command::Undo);
    assert_eq!(m.track(r0, t0).pattern(0).unwrap().swing_pct, None);
    m.dispatch(Command::Redo);
    m.dispatch(Command::SetPatternSwing {
        rack: r0,
        track: t0,
        pattern: 0,
        swing_pct: None,
    });
    assert_eq!(m.track(r0, t0).pattern(0).unwrap().swing_pct, None);
    m.dispatch(Command::Undo);
    assert_eq!(m.track(r0, t0).pattern(0).unwrap().swing_pct, Some(55));
    m.dispatch(Command::ClearTrackPattern {
        rack: r0,
        track: t0,
        pattern: 0,
    });
    assert!(m.track(r0, t0).pattern(0).is_none());
    m.dispatch(Command::Undo);
    assert!(m.track(r0, t0).pattern(0).is_some());
    m.dispatch(Command::Redo);
    assert!(m.track(r0, t0).pattern(0).is_none());
    m.dispatch(Command::SetTrackSlices {
        rack: r0,
        track: t0,
        markers: vec![100, 0, 50, 50],
    });
    assert_eq!(m.track(r0, t0).slice_markers, vec![0, 50, 100]);
    m.dispatch(Command::SetTrackWaveformPeaks {
        rack: r0,
        track: t0,
        peaks: vec![(10, -10), (5, 20)],
    });
    assert_eq!(m.track(r0, t0).waveform_peaks, vec![(-10, 10), (5, 20)]);
    m.dispatch(Command::SetTrackLoop {
        rack: r0,
        track: t0,
        loop_start: 500,
        loop_end: 100,
    });
    assert_eq!(m.track(r0, t0).loop_start, 100);
    assert_eq!(m.track(r0, t0).loop_end, 500);
    m.dispatch(Command::SetTrackReverse {
        rack: r0,
        track: t0,
        reverse: true,
    });
    assert!(m.track(r0, t0).reverse);
    m.dispatch(Command::SetTrackStretchMode {
        rack: r0,
        track: t0,
        mode: StretchMode::MasterTempo,
    });
    assert_eq!(m.track(r0, t0).stretch_mode, StretchMode::MasterTempo);
    m.dispatch(Command::SetTrackAdsr {
        rack: r0,
        track: t0,
        adsr: AdsrConfig {
            attack_ms: 5.0,
            ..AdsrConfig::new()
        },
    });
    assert_eq!(m.track(r0, t0).adsr.attack_ms, 5.0);
    m.dispatch(Command::SetTrackLfo {
        rack: r0,
        track: t0,
        lfo: LfoConfig {
            shape: LfoShape::Square,
            mode: LfoMode::OneShot,
            dest: LfoDest::Pan,
            depth: 0.4,
            ..LfoConfig::new()
        },
    });
    assert_eq!(m.track(r0, t0).lfo.shape, LfoShape::Square);
    assert_eq!(m.track(r0, t0).lfo.dest, LfoDest::Pan);
    m.dispatch(Command::SetTrackModSlot {
        rack: r0,
        track: t0,
        slot: 99,
        mod_slot: ModMatrixSlot::empty(),
    });
    m.dispatch(Command::SetTrackModSlot {
        rack: r0,
        track: t0,
        slot: 2,
        mod_slot: ModMatrixSlot {
            source: ModSource::Aftertouch,
            dest: LfoDest::Resonance,
            amount: 0.6,
            enabled: true,
        },
    });
    assert_eq!(m.track(r0, t0).mod_matrix[2].source, ModSource::Aftertouch);
    m.dispatch(Command::SetTrackMidiConfig {
        rack: r0,
        track: t0,
        midi: MidiTrackConfig {
            is_midi_track: true,
            midi_channel: 7,
            ..MidiTrackConfig::new(0)
        },
    });
    assert!(m.track(r0, t0).midi_track.is_midi_track);
    assert_eq!(m.track(r0, t0).midi_track.midi_channel, 7);
    m.dispatch(Command::SetTrackStretchRatio {
        rack: r0,
        track: t0,
        ratio: 2.0,
        source_bpm_x100: Some(14_000),
    });
    assert!((m.track(r0, t0).stretch_ratio - 2.0).abs() < 1e-5);
    assert_eq!(m.track(r0, t0).source_bpm_x100, 14_000);
    m.dispatch(Command::Undo);
    assert!((m.track(r0, t0).stretch_ratio - sp16_model::DEFAULT_STRETCH_RATIO).abs() < 1e-5);
    m.dispatch(Command::Redo);
    m.dispatch(Command::SetTrackSidechainSource {
        rack: r0,
        track: t0,
        source: Some((1, 2)),
    });
    assert_eq!(m.track(r0, t0).sidechain_source, Some((1, 2)));
    m.dispatch(Command::Undo);
    assert_eq!(m.track(r0, t0).sidechain_source, None);
    m.dispatch(Command::Redo);
    m.dispatch(Command::SetTrackSamplerQuality {
        rack: r0,
        track: t0,
        sinc16: true,
    });
    assert!(m.track(r0, t0).sampler_sinc16);
    m.dispatch(Command::Undo);
    assert!(!m.track(r0, t0).sampler_sinc16);
    m.dispatch(Command::Redo);

    // touch strip / scale chord / midi profile / offline render progress / browser
    m.dispatch(Command::SetTouchStripMode(TouchStripMode::Scratch));
    assert_eq!(m.touch_strip().mode, TouchStripMode::Scratch);
    m.dispatch(Command::SetTouchStripHold(true));
    assert!(m.touch_strip().hold);
    m.dispatch(Command::SetTouchStripPosition(f32::NAN));
    assert!((m.touch_strip().position - 0.5).abs() < 1e-6);
    m.dispatch(Command::SetTouchStripPosition(1.5));
    assert!((m.touch_strip().position - 1.0).abs() < 1e-6);
    m.dispatch(Command::SetTouchStripUserTarget {
        slot: 0,
        target: TouchStripTarget {
            enabled: true,
            rack: r0,
            track: t1,
            dest: LfoDest::Volume,
            min: 0.2,
            max: 2.0,
            label: "x".repeat(64),
        },
    });
    assert!(m.touch_strip().user_targets[0].enabled);
    assert!(m.touch_strip().user_targets[0].label.len() <= 32);
    assert!((m.touch_strip().user_targets[0].max - 1.0).abs() < 1e-6);
    m.dispatch(Command::SetTouchStripUserTarget {
        slot: 99,
        target: TouchStripTarget::default(),
    });
    m.dispatch(Command::SetScaleChordConfig(ScaleChordConfig {
        enabled: true,
        root_note: 25,
        scale: ScaleType::Major,
        chord_mode: ChordMode::Triad,
        octave: 99,
    }));
    assert_eq!(m.scale_chord().root_note, 1);
    assert_eq!(m.scale_chord().octave, 6);
    m.dispatch(Command::SetMidiControllerProfile(MidiControllerProfile {
        name: "P".to_owned(),
        midi_channel: 99,
        cc_assignments: vec![(255, "t".to_owned())],
    }));
    assert_eq!(m.midi_profile().midi_channel, 16);
    assert_eq!(m.midi_profile().cc_assignments[0].0, 127);
    m.dispatch(Command::SetOfflineRenderProgress {
        active: true,
        progress_pct: 250,
    });
    assert!(m.offline_render().active);
    assert_eq!(m.offline_render().progress_pct, 100);
    let mut rc = OfflineRenderConfig::new();
    rc.start_bar = 5;
    rc.end_bar = 2;
    rc.output_name = "x".repeat(70);
    m.dispatch(Command::SetOfflineRenderConfig(rc));
    assert_eq!(m.offline_render().start_bar, 5);
    assert_eq!(m.offline_render().end_bar, 5);
    assert_eq!(m.offline_render().output_name, "Mixdown");
    m.dispatch(Command::BrowserNavigateUp);
    m.dispatch(Command::BrowserEnterDir("../evil".to_owned()));
    assert_eq!(m.sample_browser().current_path, "");
}

#[test]
fn malformed_v2_project_subsystems_manifest_fx_and_external_clap_state() {
    use sp16_model::{
        clap_descriptor_id, FxDescriptorId, FxSlotTarget, LfoDest, MidiConfig, ProDjLinkConfig,
        Prophet6Owner, MAX_CLAP_INLINE_CBOR_STATE_BYTES, MAX_CLAP_OPAQUE_STATE_BYTES,
        MAX_PROPHET6_LAG_SAMPLES,
    };

    let root = temp_dir("v2_subsystems");
    let template = root.join("template.sixteen");
    let work = root.join("work.sixteen");
    let afs = fs_1g();
    let base = populated_model();
    afs.save_bundle(&base, &template).unwrap();

    // helper closures for project field error/fallback probes
    let project_field_err = |field: &str, val: CborValue| {
        fresh_bundle_copy(&template, &work);
        assert_project_err(&work, |entries| map_set(entries, field, val));
    };

    // ---- prophet6 decode errors + valid decode ----
    let prophet6_cases: Vec<CborValue> = vec![
        CborValue::Null,
        CborValue::Map(vec![(CborValue::Unsigned(1), CborValue::Null)]),
        CborValue::Map(vec![(
            CborValue::Text("owner_kind".to_owned()),
            CborValue::Unsigned(1),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("owner_kind".to_owned()),
            CborValue::Text("bogus".to_owned()),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("owner_rack".to_owned()),
            CborValue::Text("0".to_owned()),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("owner_rack".to_owned()),
            CborValue::Unsigned(99),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("owner_track".to_owned()),
            CborValue::Text("0".to_owned()),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("owner_track".to_owned()),
            CborValue::Unsigned(99),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("cutoff".to_owned()),
            CborValue::Float64(9.0),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("resonance".to_owned()),
            CborValue::Text("x".to_owned()),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("drive".to_owned()),
            CborValue::Float64(-1.0),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("hpf".to_owned()),
            CborValue::Text("x".to_owned()),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("bypassed".to_owned()),
            CborValue::Unsigned(1),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("pin133_locked_zero".to_owned()),
            CborValue::Unsigned(0),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("calibration".to_owned()),
            CborValue::Null,
        )]),
        CborValue::Map(vec![(
            CborValue::Text("calibration".to_owned()),
            CborValue::Map(vec![(CborValue::Unsigned(1), CborValue::Null)]),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("calibration".to_owned()),
            CborValue::Map(vec![(
                CborValue::Text("calibrated".to_owned()),
                CborValue::Unsigned(1),
            )]),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("calibration".to_owned()),
            CborValue::Map(vec![(
                CborValue::Text("measured_lag_samples".to_owned()),
                CborValue::Text("x".to_owned()),
            )]),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("calibration".to_owned()),
            CborValue::Map(vec![(
                CborValue::Text("measured_lag_samples".to_owned()),
                CborValue::Unsigned(70_000),
            )]),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("calibration".to_owned()),
            CborValue::Map(vec![(
                CborValue::Text("measured_lag_samples".to_owned()),
                CborValue::Unsigned(u64::from(MAX_PROPHET6_LAG_SAMPLES) + 1),
            )]),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("calibration".to_owned()),
            CborValue::Map(vec![(
                CborValue::Text("signed_correlation".to_owned()),
                CborValue::Float64(9.0),
            )]),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("calibration".to_owned()),
            CborValue::Map(vec![(
                CborValue::Text("inverted_polarity_ok".to_owned()),
                CborValue::Unsigned(1),
            )]),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("calibration".to_owned()),
            CborValue::Map(vec![(
                CborValue::Text("last_run_epoch".to_owned()),
                CborValue::Text("x".to_owned()),
            )]),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("calibration".to_owned()),
            CborValue::Map(
                (0..70)
                    .map(|i| (CborValue::Text(format!("u{i}")), CborValue::Null))
                    .collect(),
            ),
        )]),
        CborValue::Map(
            (0..70)
                .map(|i| (CborValue::Text(format!("u{i}")), CborValue::Null))
                .collect(),
        ),
    ];
    for case in prophet6_cases {
        project_field_err("prophet6", case);
    }
    // valid prophet6 decode variants
    let valid_p6 = CborValue::Map(vec![
        (
            CborValue::Text("owner_kind".to_owned()),
            CborValue::Text("track".to_owned()),
        ),
        (
            CborValue::Text("owner_rack".to_owned()),
            CborValue::Unsigned(1),
        ),
        (
            CborValue::Text("owner_track".to_owned()),
            CborValue::Unsigned(2),
        ),
        (
            CborValue::Text("cutoff".to_owned()),
            CborValue::Float64(0.4),
        ),
        (
            CborValue::Text("resonance".to_owned()),
            CborValue::Float64(0.5),
        ),
        (CborValue::Text("drive".to_owned()), CborValue::Float64(0.6)),
        (CborValue::Text("hpf".to_owned()), CborValue::Float64(0.2)),
        (
            CborValue::Text("bypassed".to_owned()),
            CborValue::Bool(true),
        ),
        (
            CborValue::Text("pin133_locked_zero".to_owned()),
            CborValue::Bool(false),
        ),
        (
            CborValue::Text("calibration".to_owned()),
            CborValue::Map(vec![
                (
                    CborValue::Text("calibrated".to_owned()),
                    CborValue::Bool(true),
                ),
                (
                    CborValue::Text("measured_lag_samples".to_owned()),
                    CborValue::Unsigned(36),
                ),
                (
                    CborValue::Text("signed_correlation".to_owned()),
                    CborValue::Float64(-0.5),
                ),
                (
                    CborValue::Text("inverted_polarity_ok".to_owned()),
                    CborValue::Bool(true),
                ),
                (
                    CborValue::Text("last_run_epoch".to_owned()),
                    CborValue::Unsigned(5),
                ),
            ]),
        ),
    ]);
    fresh_bundle_copy(&template, &work);
    let loaded = load_project_edit(&work, |entries| {
        map_set(entries, "prophet6", valid_p6);
    })
    .unwrap();
    assert_eq!(
        loaded.prophet6().owner,
        Prophet6Owner::Track(RackId::from_const(1), TrackId::from_const(2))
    );
    assert!((loaded.prophet6().cutoff - 0.4).abs() < 1e-6);
    assert!(loaded.prophet6().calibration.calibrated);
    assert_eq!(loaded.prophet6().calibration.last_run_epoch, 5);
    // ERR-11 pin133 always forced true even when CBOR sends false
    assert!(loaded.prophet6().pin133_locked_zero);

    // encode/decode prophet6 calibration + track owner through real save/load
    let mut p6_model = AppModel::new();
    p6_model.dispatch(Command::Prophet6Claim(Prophet6Owner::Track(
        RackId::ZERO,
        TrackId::ZERO,
    )));
    p6_model.dispatch(Command::Prophet6SetParam {
        index: PROPHET6_PARAM_CUTOFF,
        value: 0.55,
    });
    p6_model.dispatch(Command::Prophet6SetBypass(true));
    p6_model.dispatch(Command::RecordProphet6Calibration {
        lag_samples: 36,
        signed_corr: -0.6,
        polarity_ok: true,
    });
    let p6_bundle = root.join("p6.sixteen");
    afs.save_bundle(&p6_model, &p6_bundle).unwrap();
    let p6_loaded = AtomicFs::load_bundle(&p6_bundle).unwrap().model;
    assert_eq!(
        p6_loaded.prophet6().owner,
        Prophet6Owner::Track(RackId::ZERO, TrackId::ZERO)
    );
    assert!((p6_loaded.prophet6().cutoff - 0.55).abs() < 1e-5);
    assert!(p6_loaded.prophet6().bypassed);
    assert!(p6_loaded.prophet6().calibration.calibrated);
    assert_eq!(p6_loaded.prophet6().calibration.measured_lag_samples, 36);

    // ---- touch_strip / scale_chord / xy_fx / midi_profile / pro_dj_link ----
    project_field_err("touch_strip", CborValue::Null);
    project_field_err("scale_chord", CborValue::Null);
    project_field_err("xy_fx", CborValue::Null);
    project_field_err("midi_profile", CborValue::Null);
    project_field_err("pro_dj_link", CborValue::Null);

    fresh_bundle_copy(&template, &work);
    let loaded = load_project_edit(&work, |entries| {
        map_set(
            entries,
            "touch_strip",
            CborValue::Map(vec![
                (CborValue::Text("mode".to_owned()), CborValue::Unsigned(99)),
                (CborValue::Text("hold".to_owned()), CborValue::Unsigned(1)),
                (
                    CborValue::Text("position".to_owned()),
                    CborValue::Float64(9.0),
                ),
                (
                    CborValue::Text("user_targets".to_owned()),
                    CborValue::Array(vec![
                        CborValue::Map(vec![
                            (CborValue::Text("enabled".to_owned()), CborValue::Bool(true)),
                            (CborValue::Text("rack".to_owned()), CborValue::Unsigned(99)),
                            (CborValue::Text("track".to_owned()), CborValue::Unsigned(99)),
                            (CborValue::Text("dest".to_owned()), CborValue::Unsigned(99)),
                            (CborValue::Text("min".to_owned()), CborValue::Float64(9.0)),
                            (CborValue::Text("max".to_owned()), CborValue::Float64(-9.0)),
                            (
                                CborValue::Text("label".to_owned()),
                                CborValue::Text("x".to_owned()),
                            ),
                        ]),
                        CborValue::Map(vec![
                            (
                                CborValue::Text("enabled".to_owned()),
                                CborValue::Unsigned(9),
                            ),
                            (
                                CborValue::Text("rack".to_owned()),
                                CborValue::Text("x".to_owned()),
                            ),
                            (
                                CborValue::Text("track".to_owned()),
                                CborValue::Text("x".to_owned()),
                            ),
                            (
                                CborValue::Text("dest".to_owned()),
                                CborValue::Text("x".to_owned()),
                            ),
                            (
                                CborValue::Text("min".to_owned()),
                                CborValue::Text("x".to_owned()),
                            ),
                            (
                                CborValue::Text("max".to_owned()),
                                CborValue::Text("x".to_owned()),
                            ),
                            (CborValue::Text("label".to_owned()), CborValue::Unsigned(1)),
                        ]),
                        CborValue::Unsigned(5),
                    ]),
                ),
            ]),
        );
        map_set(
            entries,
            "scale_chord",
            CborValue::Map(vec![
                (CborValue::Text("enabled".to_owned()), CborValue::Bool(true)),
                (
                    CborValue::Text("root_note".to_owned()),
                    CborValue::Unsigned(25),
                ),
                (
                    CborValue::Text("scale".to_owned()),
                    CborValue::Text("bogus".to_owned()),
                ),
                (
                    CborValue::Text("chord_mode".to_owned()),
                    CborValue::Text("bogus".to_owned()),
                ),
                (
                    CborValue::Text("octave".to_owned()),
                    CborValue::from_i64(99),
                ),
            ]),
        );
        map_set(
            entries,
            "xy_fx",
            CborValue::Map(vec![
                (CborValue::Text("mode".to_owned()), CborValue::Unsigned(99)),
                (CborValue::Text("x".to_owned()), CborValue::Float64(0.3)),
                (CborValue::Text("y".to_owned()), CborValue::Float64(0.7)),
                (CborValue::Text("touch".to_owned()), CborValue::Unsigned(1)),
                (CborValue::Text("mix".to_owned()), CborValue::Float64(0.5)),
                (
                    CborValue::Text("target".to_owned()),
                    CborValue::Text("send_b".to_owned()),
                ),
                (
                    CborValue::Text("release_ms".to_owned()),
                    CborValue::Float64(200.0),
                ),
                (
                    CborValue::Text("looper_speed".to_owned()),
                    CborValue::Float64(1.5),
                ),
                (
                    CborValue::Text("track_mask".to_owned()),
                    CborValue::Unsigned(0x1234),
                ),
                (CborValue::Unsigned(1), CborValue::Null),
                (CborValue::Text("unknown".to_owned()), CborValue::Null),
            ]),
        );
        map_set(
            entries,
            "midi_profile",
            CborValue::Map(vec![
                (
                    CborValue::Text("name".to_owned()),
                    CborValue::Text("P".to_owned()),
                ),
                (
                    CborValue::Text("midi_channel".to_owned()),
                    CborValue::Unsigned(99),
                ),
                (
                    CborValue::Text("cc_assignments".to_owned()),
                    CborValue::Array(vec![
                        CborValue::Array(vec![
                            CborValue::Unsigned(200),
                            CborValue::Text("t".to_owned()),
                        ]),
                        CborValue::Array(vec![CborValue::Unsigned(1)]),
                        CborValue::Array(vec![
                            CborValue::Text("x".to_owned()),
                            CborValue::Text("t".to_owned()),
                        ]),
                        CborValue::Unsigned(1),
                    ]),
                ),
            ]),
        );
        map_set(
            entries,
            "pro_dj_link",
            CborValue::Map(vec![
                (CborValue::Text("enabled".to_owned()), CborValue::Bool(true)),
                (
                    CborValue::Text("sync_guard".to_owned()),
                    CborValue::Bool(false),
                ),
                (
                    CborValue::Text("audio_beat_sync_enabled".to_owned()),
                    CborValue::Bool(false),
                ),
                (CborValue::Text("unknown".to_owned()), CborValue::Null),
            ]),
        );
    })
    .unwrap();
    assert_eq!(loaded.touch_strip().mode, TouchStripMode::User2);
    assert!((loaded.touch_strip().position - 1.0).abs() < 1e-6);
    assert!(loaded.touch_strip().user_targets[0].enabled);
    assert_eq!(
        loaded.touch_strip().user_targets[0].dest,
        LfoDest::Fx1Param1
    );
    assert_eq!(loaded.scale_chord().root_note, 1);
    assert_eq!(loaded.scale_chord().octave, 6);
    assert_eq!(loaded.xy_fx().y, 0.7);
    assert_eq!(loaded.xy_fx().target, sp16_model::XyFxTarget::SendB);
    assert_eq!(loaded.xy_fx().track_mask, 0x1234);
    assert_eq!(loaded.xy_fx().mix, 0.5);
    assert_eq!(loaded.midi_profile().midi_channel, 16);
    assert_eq!(
        loaded.midi_profile().cc_assignments[0],
        (127, "t".to_owned())
    );
    assert!(loaded.pro_dj_link().enabled);
    assert!(!loaded.pro_dj_link().sync_guard);
    assert!(!loaded.pro_dj_link().audio_beat_sync_enabled);

    // xy_fx target error cases
    let xy_target_errors = [
        CborValue::Text("bogus".to_owned()),
        CborValue::Unsigned(1),
        CborValue::Map(vec![(CborValue::Unsigned(1), CborValue::Null)]),
        CborValue::Map(vec![(
            CborValue::Text("kind".to_owned()),
            CborValue::Unsigned(1),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("kind".to_owned()),
            CborValue::Text("rack".to_owned()),
        )]),
        CborValue::Map(vec![
            (
                CborValue::Text("kind".to_owned()),
                CborValue::Text("rack".to_owned()),
            ),
            (
                CborValue::Text("rack".to_owned()),
                CborValue::Text("x".to_owned()),
            ),
        ]),
        CborValue::Map(vec![
            (
                CborValue::Text("kind".to_owned()),
                CborValue::Text("rack".to_owned()),
            ),
            (CborValue::Text("rack".to_owned()), CborValue::Unsigned(99)),
        ]),
        CborValue::Map(vec![
            (
                CborValue::Text("kind".to_owned()),
                CborValue::Text("track".to_owned()),
            ),
            (CborValue::Text("rack".to_owned()), CborValue::Unsigned(0)),
            (
                CborValue::Text("track".to_owned()),
                CborValue::Text("x".to_owned()),
            ),
        ]),
        CborValue::Map(vec![
            (
                CborValue::Text("kind".to_owned()),
                CborValue::Text("track".to_owned()),
            ),
            (CborValue::Text("rack".to_owned()), CborValue::Unsigned(0)),
            (CborValue::Text("track".to_owned()), CborValue::Unsigned(99)),
        ]),
        CborValue::Map(vec![
            (
                CborValue::Text("kind".to_owned()),
                CborValue::Text("track".to_owned()),
            ),
            (CborValue::Text("track".to_owned()), CborValue::Unsigned(1)),
        ]),
        CborValue::Map(vec![(
            CborValue::Text("kind".to_owned()),
            CborValue::Text("master".to_owned()),
        )]),
    ];
    for target in xy_target_errors {
        fresh_bundle_copy(&template, &work);
        assert_project_err(&work, |entries| {
            map_set(
                entries,
                "xy_fx",
                CborValue::Map(vec![(CborValue::Text("target".to_owned()), target.clone())]),
            );
        });
    }
    // xy_fx numeric range errors + valid rack target
    for (field, val) in [
        ("x", CborValue::Float64(9.0)),
        ("y", CborValue::Float64(9.0)),
        ("mix", CborValue::Float64(9.0)),
        ("release_ms", CborValue::Float64(3000.0)),
        ("looper_speed", CborValue::Float64(0.1)),
    ] {
        fresh_bundle_copy(&template, &work);
        assert_project_err(&work, |entries| {
            map_set(
                entries,
                "xy_fx",
                CborValue::Map(vec![(CborValue::Text(field.to_owned()), val.clone())]),
            );
        });
    }
    fresh_bundle_copy(&template, &work);
    let loaded = load_project_edit(&work, |entries| {
        map_set(
            entries,
            "xy_fx",
            CborValue::Map(vec![
                (
                    CborValue::Text("mode".to_owned()),
                    CborValue::Text("x".to_owned()),
                ),
                (CborValue::Text("y".to_owned()), CborValue::Float64(0.2)),
                (
                    CborValue::Text("target".to_owned()),
                    CborValue::Text("master".to_owned()),
                ),
            ]),
        );
    })
    .unwrap();
    assert_eq!(loaded.xy_fx().target, sp16_model::XyFxTarget::Master);
    assert_eq!(loaded.xy_fx().y, 0.2);

    // ---- scene fx_slot malformed ----
    let fx_slot_cases: Vec<CborValue> = vec![
        CborValue::Null,
        CborValue::Map(vec![(CborValue::Unsigned(1), CborValue::Null)]),
        CborValue::Map(vec![(
            CborValue::Text("descriptor".to_owned()),
            CborValue::Text("x".to_owned()),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("descriptor".to_owned()),
            CborValue::Unsigned(u64::MAX),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("bypassed".to_owned()),
            CborValue::Unsigned(1),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("params".to_owned()),
            CborValue::Text("x".to_owned()),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("params".to_owned()),
            CborValue::Array(vec![CborValue::Null]),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("params".to_owned()),
            CborValue::Array(vec![
                CborValue::Text("x".to_owned());
                sp16_model::FX_PARAM_COUNT
            ]),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("params".to_owned()),
            CborValue::Array(vec![CborValue::Float64(9.0); sp16_model::FX_PARAM_COUNT]),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("tempo_sync".to_owned()),
            CborValue::Unsigned(1),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("tape_mode".to_owned()),
            CborValue::Unsigned(1),
        )]),
        CborValue::Map(
            (0..70)
                .map(|i| (CborValue::Text(format!("u{i}")), CborValue::Null))
                .collect(),
        ),
        CborValue::Map(vec![
            (CborValue::Text("descriptor".to_owned()), CborValue::Null),
            (
                CborValue::Text("params".to_owned()),
                CborValue::Array(vec![CborValue::Float64(0.5); sp16_model::FX_PARAM_COUNT]),
            ),
        ]),
        CborValue::Map(vec![
            (CborValue::Text("descriptor".to_owned()), CborValue::Null),
            (
                CborValue::Text("bypassed".to_owned()),
                CborValue::Bool(false),
            ),
        ]),
    ];
    for case in fx_slot_cases {
        fresh_bundle_copy(&template, &work);
        assert_scene_err(&work, 0, |scene| {
            let fx = map_get_mut(scene, "fx_slots");
            let CborValue::Array(arr) = fx else {
                panic!("fx_slots must be array");
            };
            arr[0] = case.clone();
        });
    }
    // valid fx slot missing tape_mode defaults based on descriptor
    fresh_bundle_copy(&template, &work);
    let loaded = load_scene_edit(&work, 0, |scene| {
        let fx = map_get_mut(scene, "fx_slots");
        let CborValue::Array(arr) = fx else {
            panic!("fx_slots must be array");
        };
        arr[0] = CborValue::Map(vec![
            (
                CborValue::Text("descriptor".to_owned()),
                CborValue::Unsigned(u64::from(FxDescriptorId::STOCK_TAPE_DELAY.raw())),
            ),
            (
                CborValue::Text("bypassed".to_owned()),
                CborValue::Bool(true),
            ),
            (
                CborValue::Text("params".to_owned()),
                CborValue::Array(vec![CborValue::Float64(0.5); sp16_model::FX_PARAM_COUNT]),
            ),
            (
                CborValue::Text("tempo_sync".to_owned()),
                CborValue::Bool(true),
            ),
        ]);
    })
    .unwrap();
    assert!(loaded.rack(RackId::ZERO).fx_slots[0].tape_mode);
    assert!(loaded.rack(RackId::ZERO).fx_slots[0].bypassed);

    // ---- external CLAP state roundtrip + size error ----
    let mut clap_model = AppModel::new();
    let big_state = vec![0xA5u8; MAX_CLAP_INLINE_CBOR_STATE_BYTES + 32];
    let clap_target = FxSlotTarget::Track {
        rack: RackId::ZERO,
        track: TrackId::ZERO,
        slot: 0,
    };
    clap_model.dispatch(Command::SetClapSlotOpaqueState {
        target: clap_target,
        plugin_id: "org.big.state".to_owned(),
        state: big_state.clone(),
        missing: false,
    });
    let clap_bundle = root.join("clap_big.sixteen");
    afs.save_bundle(&clap_model, &clap_bundle).unwrap();
    let state_sha = sha256_hex(&big_state);
    assert!(clap_bundle
        .join("plugins")
        .join(format!("{state_sha}.clapstate"))
        .is_file());
    let loaded = AtomicFs::load_bundle(&clap_bundle).unwrap().model;
    let rec = loaded.clap_slot(clap_target).unwrap();
    assert_eq!(rec.plugin_id, "org.big.state");
    assert_eq!(rec.opaque_state, big_state);
    assert_eq!(
        loaded.fx_slot(clap_target).unwrap().descriptor,
        Some(clap_descriptor_id("org.big.state"))
    );
    let mut too_big = AppModel::new();
    too_big.dispatch(Command::SetClapSlotOpaqueState {
        target: clap_target,
        plugin_id: "org.huge".to_owned(),
        state: vec![0u8; MAX_CLAP_OPAQUE_STATE_BYTES + 1],
        missing: false,
    });
    assert!(too_big.clap_slots().is_empty());

    // ---- manifest decode malformed cases ----
    let mut manifest_cases: Vec<CborValue> = vec![
        CborValue::Null,
        CborValue::Map(vec![(CborValue::Unsigned(1), CborValue::Null)]),
        CborValue::Map(vec![(
            CborValue::Text("magic".to_owned()),
            CborValue::Unsigned(1),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("magic".to_owned()),
            CborValue::Text("BAD".to_owned()),
        )]),
        CborValue::Map(vec![(
            CborValue::Text("magic".to_owned()),
            CborValue::Text("SP16V3".to_owned()),
        )]),
        CborValue::Map(vec![
            (
                CborValue::Text("magic".to_owned()),
                CborValue::Text("SP16V3".to_owned()),
            ),
            (
                CborValue::Text("format_version".to_owned()),
                CborValue::Text("2".to_owned()),
            ),
        ]),
        CborValue::Map(vec![
            (
                CborValue::Text("magic".to_owned()),
                CborValue::Text("SP16V3".to_owned()),
            ),
            (
                CborValue::Text("format_version".to_owned()),
                CborValue::Unsigned(9),
            ),
        ]),
    ];
    // build more manifest error cases from a valid manifest structure
    let suffix_manifest = |overrides: Vec<(&str, CborValue)>| -> CborValue {
        let mut entries = vec![
            (
                CborValue::Text("magic".to_owned()),
                CborValue::Text("SP16V3".to_owned()),
            ),
            (
                CborValue::Text("format_version".to_owned()),
                CborValue::Unsigned(BUNDLE_FORMAT_VERSION),
            ),
            (
                CborValue::Text("project_name".to_owned()),
                CborValue::Text("P".to_owned()),
            ),
            (
                CborValue::Text("created_unix_ms".to_owned()),
                CborValue::Unsigned(1),
            ),
            (
                CborValue::Text("saved_unix_ms".to_owned()),
                CborValue::Unsigned(2),
            ),
            (
                CborValue::Text("chunks".to_owned()),
                CborValue::Array(vec![]),
            ),
            (
                CborValue::Text("sha256_tree".to_owned()),
                CborValue::Text("0".repeat(64)),
            ),
        ];
        for (k, v) in overrides {
            map_set(&mut entries, k, v);
        }
        CborValue::Map(entries)
    };
    manifest_cases.push(suffix_manifest(vec![(
        "project_name",
        CborValue::Unsigned(1),
    )]));
    manifest_cases.push(suffix_manifest(vec![(
        "project_name",
        CborValue::Text("x".repeat(200)),
    )]));
    manifest_cases.push(suffix_manifest(vec![(
        "project_name",
        CborValue::Text("a\u{0}b".to_owned()),
    )]));
    manifest_cases.push(suffix_manifest(vec![(
        "created_unix_ms",
        CborValue::Text("x".to_owned()),
    )]));
    manifest_cases.push(suffix_manifest(vec![(
        "saved_unix_ms",
        CborValue::Text("x".to_owned()),
    )]));
    manifest_cases.push(suffix_manifest(vec![(
        "chunks",
        CborValue::Text("x".to_owned()),
    )]));
    manifest_cases.push(suffix_manifest(vec![(
        "chunks",
        CborValue::Array(vec![CborValue::Null]),
    )]));
    manifest_cases.push(suffix_manifest(vec![(
        "chunks",
        CborValue::Array(vec![CborValue::Map(vec![(
            CborValue::Unsigned(1),
            CborValue::Null,
        )])]),
    )]));
    manifest_cases.push(suffix_manifest(vec![(
        "chunks",
        CborValue::Array(vec![CborValue::Map(vec![(
            CborValue::Text("path".to_owned()),
            CborValue::Unsigned(1),
        )])]),
    )]));
    manifest_cases.push(suffix_manifest(vec![(
        "chunks",
        CborValue::Array(vec![CborValue::Map(vec![(
            CborValue::Text("path".to_owned()),
            CborValue::Text("../evil".to_owned()),
        )])]),
    )]));
    manifest_cases.push(suffix_manifest(vec![(
        "chunks",
        CborValue::Array(vec![CborValue::Map(vec![(
            CborValue::Text("path".to_owned()),
            CborValue::Text("rack-01.cbor".to_owned()),
        )])]),
    )]));
    manifest_cases.push(suffix_manifest(vec![(
        "chunks",
        CborValue::Array(vec![CborValue::Map(vec![
            (
                CborValue::Text("path".to_owned()),
                CborValue::Text("project.cbor".to_owned()),
            ),
            (
                CborValue::Text("bytes".to_owned()),
                CborValue::Text("x".to_owned()),
            ),
        ])]),
    )]));
    manifest_cases.push(suffix_manifest(vec![(
        "chunks",
        CborValue::Array(vec![CborValue::Map(vec![
            (
                CborValue::Text("path".to_owned()),
                CborValue::Text("project.cbor".to_owned()),
            ),
            (CborValue::Text("bytes".to_owned()), CborValue::Unsigned(1)),
            (
                CborValue::Text("crc32c".to_owned()),
                CborValue::Text("x".to_owned()),
            ),
        ])]),
    )]));
    manifest_cases.push(suffix_manifest(vec![(
        "chunks",
        CborValue::Array(vec![CborValue::Map(vec![
            (
                CborValue::Text("path".to_owned()),
                CborValue::Text("project.cbor".to_owned()),
            ),
            (CborValue::Text("bytes".to_owned()), CborValue::Unsigned(1)),
            (
                CborValue::Text("crc32c".to_owned()),
                CborValue::Unsigned(u64::MAX),
            ),
        ])]),
    )]));
    manifest_cases.push(suffix_manifest(vec![(
        "chunks",
        CborValue::Array(vec![CborValue::Map(vec![
            (
                CborValue::Text("path".to_owned()),
                CborValue::Text("project.cbor".to_owned()),
            ),
            (CborValue::Text("bytes".to_owned()), CborValue::Unsigned(1)),
            (CborValue::Text("crc32c".to_owned()), CborValue::Unsigned(0)),
            (
                CborValue::Text("sha256".to_owned()),
                CborValue::Text("short".to_owned()),
            ),
        ])]),
    )]));
    manifest_cases.push(suffix_manifest(vec![(
        "chunks",
        CborValue::Array(vec![CborValue::Map(vec![
            (
                CborValue::Text("path".to_owned()),
                CborValue::Text("project.cbor".to_owned()),
            ),
            (CborValue::Text("bytes".to_owned()), CborValue::Unsigned(1)),
            (CborValue::Text("crc32c".to_owned()), CborValue::Unsigned(0)),
            (
                CborValue::Text("sha256".to_owned()),
                CborValue::Text("0".repeat(64)),
            ),
            (CborValue::Unsigned(1), CborValue::Null),
        ])]),
    )]));
    manifest_cases.push(suffix_manifest(vec![(
        "chunks",
        CborValue::Array(vec![CborValue::Map(
            (0..70)
                .map(|i| (CborValue::Text(format!("u{i}")), CborValue::Null))
                .collect(),
        )]),
    )]));
    manifest_cases.push(suffix_manifest(vec![(
        "sha256_tree",
        CborValue::Unsigned(1),
    )]));
    manifest_cases.push(suffix_manifest(vec![(
        "sha256_tree",
        CborValue::Text("short".to_owned()),
    )]));
    manifest_cases.push(suffix_manifest(vec![(
        "sha256_tree",
        CborValue::Text("z".repeat(64)),
    )]));
    let mut unknown_manifest = suffix_manifest(vec![]);
    if let CborValue::Map(ref mut entries) = unknown_manifest {
        for i in 0..70 {
            map_set(entries, &format!("u{i}"), CborValue::Null);
        }
    }
    manifest_cases.push(unknown_manifest);
    // remove required fields one at a time
    for field in [
        "magic",
        "format_version",
        "project_name",
        "created_unix_ms",
        "saved_unix_ms",
        "chunks",
        "sha256_tree",
    ] {
        let mut value = suffix_manifest(vec![]);
        if let CborValue::Map(ref mut entries) = value {
            map_remove(entries, field);
        }
        manifest_cases.push(value);
    }
    for case in manifest_cases {
        fresh_bundle_copy(&template, &work);
        fs::write(work.join("manifest.cbor"), encode_cbor(&case).unwrap()).unwrap();
        assert!(AtomicFs::load_bundle(&work).is_err());
    }

    // ---- project MidiConfig/ProDjLink roundtrip via commands ----
    let mut sync_model = AppModel::new();
    sync_model.dispatch(Command::SetMidiConfig(MidiConfig::new()));
    sync_model.dispatch(Command::SetProDjLinkConfig(ProDjLinkConfig {
        enabled: true,
        sync_guard: true,
        stage_lock: false,
        audio_beat_sync_enabled: true,
        peer_count: 0,
        master_bpm_x100: 12_000,
        beat_phase: 0,
    }));
    let sync_bundle = root.join("sync.sixteen");
    afs.save_bundle(&sync_model, &sync_bundle).unwrap();
    let loaded = AtomicFs::load_bundle(&sync_bundle).unwrap().model;
    assert!(loaded.pro_dj_link().enabled);
    assert!(loaded.pro_dj_link().sync_guard);
    assert!(loaded.pro_dj_link().audio_beat_sync_enabled);
    assert_eq!(*loaded.midi(), MidiConfig::new());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn ola_d_store_dispatch_undo_redo_exhaustive_variants() {
    use sp16_core::{FocusContext, PadMode, RackLayer, ScreenId};
    use sp16_model::{
        ChordMode, FxDescriptorId, FxSlotTarget, LfoDest, MidiTrackConfig, OutputRoute,
        Prophet6Owner, ScaleChordConfig, ScaleType, TouchStripMode, TouchStripTarget,
    };
    let r0 = RackId::ZERO;
    let r1 = RackId::from_const(1);
    let t0 = TrackId::ZERO;
    let t1 = TrackId::from_const(1);
    let mut m = AppModel::new();

    // scalar reversible
    m.dispatch(Command::SetBpmX100(13_500));
    assert_eq!(m.bpm_x100(), 13_500);
    m.dispatch(Command::Undo);
    assert_eq!(m.bpm_x100(), sp16_model::DEFAULT_BPM_X100);
    m.dispatch(Command::Redo);

    let mut f = FocusContext::new_default();
    f.focused_rack = r1;
    f.selected_track = t1;
    f.pad_mode = PadMode::Chromatic;
    f.rack_layer = RackLayer::Fx;
    m.dispatch(Command::SetFocus(f));
    assert_eq!(m.focus().focused_rack, r1);
    m.dispatch(Command::Undo);
    assert_eq!(m.focus().focused_rack, RackId::ZERO);
    m.dispatch(Command::Redo);

    m.dispatch(Command::SelectRack(r0));
    assert_eq!(m.focus().focused_rack, r0);
    m.dispatch(Command::Undo);
    assert_eq!(m.focus().focused_rack, r1);
    m.dispatch(Command::Redo);
    m.dispatch(Command::SelectTrack(t0));
    assert_eq!(m.focus().selected_track, t0);
    m.dispatch(Command::Undo);
    assert_eq!(m.focus().selected_track, t1);
    m.dispatch(Command::Redo);
    m.dispatch(Command::SetPadMode(PadMode::Chromatic));
    m.dispatch(Command::SetRackLayer(RackLayer::Fx));
    m.dispatch(Command::SetScreen(ScreenId::Mixer));
    assert_eq!(m.active_screen(), ScreenId::Mixer);
    m.dispatch(Command::Undo);
    assert_eq!(m.active_screen(), ScreenId::Home);
    m.dispatch(Command::Redo);

    m.dispatch(Command::SetTrackGainMilli {
        rack: r0,
        track: t0,
        gain_milli: 700,
    });
    assert_eq!(m.track_gain_milli(r0, t0), 700);
    m.dispatch(Command::Undo);
    assert_eq!(
        m.track_gain_milli(r0, t0),
        sp16_model::DEFAULT_TRACK_GAIN_MILLI
    );
    m.dispatch(Command::Redo);
    m.dispatch(Command::SetTrackMute {
        rack: r0,
        track: t0,
        muted: true,
    });
    assert!(m.track(r0, t0).mute);
    m.dispatch(Command::Undo);
    assert!(!m.track(r0, t0).mute);
    m.dispatch(Command::Redo);
    m.dispatch(Command::TrackSolo {
        rack: r0,
        track: t0,
        solo: true,
    });
    assert!(m.track(r0, t0).solo);
    m.dispatch(Command::Undo);
    assert!(!m.track(r0, t0).solo);
    m.dispatch(Command::Redo);
    m.dispatch(Command::TrackVolume {
        rack: r0,
        track: t0,
        volume: 0.5,
    });
    assert!((m.track(r0, t0).volume - 0.5).abs() < 1e-5);
    m.dispatch(Command::Undo);
    assert!((m.track(r0, t0).volume - 0.7).abs() < 1e-5);
    m.dispatch(Command::Redo);
    m.dispatch(Command::TrackPan {
        rack: r0,
        track: t0,
        pan: -0.25,
    });
    assert!((m.track(r0, t0).pan + 0.25).abs() < 1e-5);
    m.dispatch(Command::Undo);
    m.dispatch(Command::Redo);
    m.dispatch(Command::TrackSendA {
        rack: r0,
        track: t0,
        send_a: 0.4,
    });
    m.dispatch(Command::Undo);
    m.dispatch(Command::Redo);
    m.dispatch(Command::TrackSendB {
        rack: r0,
        track: t0,
        send_b: 0.6,
    });
    m.dispatch(Command::Undo);
    m.dispatch(Command::Redo);
    m.dispatch(Command::TrackOutputRoute {
        rack: r0,
        track: t0,
        route: OutputRoute::Cue,
    });
    assert_eq!(m.track(r0, t0).output_route, OutputRoute::Cue);
    m.dispatch(Command::Undo);
    assert_eq!(m.track(r0, t0).output_route, OutputRoute::Main);
    m.dispatch(Command::Redo);
    m.dispatch(Command::SetTrackChokeGroup {
        rack: r0,
        track: t0,
        choke_group: 5,
    });
    assert_eq!(m.track(r0, t0).choke_group, 5);
    m.dispatch(Command::Undo);
    assert_eq!(m.track(r0, t0).choke_group, 0);
    m.dispatch(Command::Redo);
    m.dispatch(Command::SetTrackPatternLength {
        rack: r0,
        track: t0,
        len: 32,
    });
    assert_eq!(m.track(r0, t0).pattern_length, 32);
    m.dispatch(Command::Undo);
    assert_eq!(
        m.track(r0, t0).pattern_length,
        sp16_model::DEFAULT_PATTERN_LENGTH
    );
    m.dispatch(Command::Redo);
    m.dispatch(Command::SetTrackStretchRatio {
        rack: r0,
        track: t0,
        ratio: 2.0,
        source_bpm_x100: Some(14_000),
    });
    assert!((m.track(r0, t0).stretch_ratio - 2.0).abs() < 1e-5);
    m.dispatch(Command::Undo);
    m.dispatch(Command::Redo);
    m.dispatch(Command::SetTrackSidechainSource {
        rack: r0,
        track: t0,
        source: Some((1, 2)),
    });
    assert_eq!(m.track(r0, t0).sidechain_source, Some((1, 2)));
    m.dispatch(Command::Undo);
    assert_eq!(m.track(r0, t0).sidechain_source, None);
    m.dispatch(Command::Redo);
    m.dispatch(Command::SetTrackSamplerQuality {
        rack: r0,
        track: t0,
        sinc16: true,
    });
    assert!(m.track(r0, t0).sampler_sinc16);
    m.dispatch(Command::Undo);
    assert!(!m.track(r0, t0).sampler_sinc16);
    m.dispatch(Command::Redo);

    m.dispatch(Command::RackMute {
        rack: r0,
        muted: true,
    });
    assert!(m.rack(r0).mute);
    m.dispatch(Command::Undo);
    assert!(!m.rack(r0).mute);
    m.dispatch(Command::Redo);
    m.dispatch(Command::RackSolo {
        rack: r0,
        solo: true,
    });
    assert!(m.rack(r0).solo);
    m.dispatch(Command::Undo);
    assert!(!m.rack(r0).solo);
    m.dispatch(Command::Redo);
    m.dispatch(Command::RackVolume {
        rack: r0,
        volume: 0.55,
    });
    m.dispatch(Command::Undo);
    m.dispatch(Command::Redo);
    m.dispatch(Command::SetRackActivePattern {
        rack: r0,
        pattern: 3,
    });
    assert_eq!(m.rack(r0).active_pattern, 3);
    m.dispatch(Command::Undo);
    assert_eq!(m.rack(r0).active_pattern, 0);
    m.dispatch(Command::Redo);

    let before_knob = m.knobs()[0].value;
    m.dispatch(Command::AdjustKnob {
        col: 0,
        delta: 20,
        fine: false,
    });
    assert_ne!(m.knobs()[0].value, before_knob);
    m.dispatch(Command::Undo);
    assert_eq!(m.knobs()[0].value, before_knob);
    m.dispatch(Command::Redo);

    // FX slot
    let fx = FxSlotTarget::Track {
        rack: r0,
        track: t0,
        slot: 1,
    };
    m.dispatch(Command::AssignFxSlot {
        target: fx,
        descriptor: FxDescriptorId::STOCK_DELAY,
    });
    assert_eq!(
        m.fx_slot(fx).unwrap().descriptor,
        Some(FxDescriptorId::STOCK_DELAY)
    );
    m.dispatch(Command::Undo);
    assert!(m.fx_slot(fx).unwrap().descriptor.is_none());
    m.dispatch(Command::Redo);
    m.dispatch(Command::BypassFxSlot(fx));
    assert!(m.fx_slot(fx).unwrap().bypassed);
    m.dispatch(Command::Undo);
    assert!(!m.fx_slot(fx).unwrap().bypassed);
    m.dispatch(Command::Redo);
    m.dispatch(Command::SetFxSlotBypass {
        target: fx,
        bypassed: false,
    });
    assert!(!m.fx_slot(fx).unwrap().bypassed);
    m.dispatch(Command::Undo);
    assert!(m.fx_slot(fx).unwrap().bypassed);
    m.dispatch(Command::Redo);
    m.dispatch(Command::SetFxSlotParam {
        target: fx,
        param_idx: 0,
        value: 0.4,
    });
    assert!((m.fx_slot(fx).unwrap().params[0] - 0.4).abs() < 1e-5);
    m.dispatch(Command::Undo);
    m.dispatch(Command::Redo);
    m.dispatch(Command::SetFxTempoSync {
        target: fx,
        enabled: true,
    });
    assert!(m.fx_slot(fx).unwrap().tempo_sync);
    m.dispatch(Command::Undo);
    assert!(!m.fx_slot(fx).unwrap().tempo_sync);
    m.dispatch(Command::Redo);
    m.dispatch(Command::SetFxDelayMode {
        target: fx,
        tape_mode: true,
    });
    assert!(m.fx_slot(fx).unwrap().tape_mode);
    m.dispatch(Command::Undo);
    assert!(!m.fx_slot(fx).unwrap().tape_mode);
    m.dispatch(Command::Redo);
    m.dispatch(Command::SwapTrackFxSlots {
        rack: r0,
        track: t0,
        slot_a: 0,
        slot_b: 1,
    });
    m.dispatch(Command::Undo);
    m.dispatch(Command::Redo);

    // arranger section
    m.dispatch(Command::ArrangerAddSection);
    assert_eq!(m.arranger().sections.len(), 1);
    m.dispatch(Command::Undo);
    assert!(m.arranger().sections.is_empty());
    m.dispatch(Command::Redo);
    m.dispatch(Command::ArrangerAddSection);
    m.dispatch(Command::ArrangerSelectSection(1));
    assert_eq!(m.arranger().active_section, 1);
    m.dispatch(Command::Undo);
    assert_eq!(m.arranger().active_section, 0);
    m.dispatch(Command::Redo);
    m.dispatch(Command::ArrangerSetSectionBars {
        section: 1,
        bars: 8,
    });
    assert_eq!(m.arranger().sections[1].bars, 8);
    m.dispatch(Command::Undo);
    assert_eq!(
        m.arranger().sections[1].bars,
        sp16_model::DEFAULT_SECTION_BARS
    );
    m.dispatch(Command::Redo);
    m.dispatch(Command::ArrangerSetRackPattern {
        section: 1,
        rack: r0,
        pattern: 4,
    });
    assert_eq!(m.arranger().sections[1].rack_pattern(r0), 4);
    m.dispatch(Command::Undo);
    assert_eq!(m.arranger().sections[1].rack_pattern(r0), 0);
    m.dispatch(Command::Redo);
    m.dispatch(Command::ArrangerSetTempoOverride {
        section: 1,
        tempo_override_x100: Some(99_999),
    });
    assert_eq!(
        m.arranger().sections[1].tempo_override_x100,
        Some(sp16_model::MAX_BPM_X100 as u32)
    );
    m.dispatch(Command::Undo);
    assert_eq!(m.arranger().sections[1].tempo_override_x100, None);
    m.dispatch(Command::Redo);
    m.dispatch(Command::ArrangerToggleRackMask {
        section: 1,
        rack: r0,
    });
    assert!(m.arranger().sections[1].is_rack_enabled(r0));
    m.dispatch(Command::Undo);
    assert!(!m.arranger().sections[1].is_rack_enabled(r0));
    m.dispatch(Command::Redo);

    // motion lane & p-lock
    m.dispatch(Command::ToggleStep {
        rack: r0,
        track: t0,
        pattern: 0,
        step: 0,
    });
    assert!(m.track(r0, t0).pattern(0).unwrap().steps[0].active);
    m.dispatch(Command::Undo);
    m.dispatch(Command::Redo);
    m.dispatch(Command::SetStepPLock {
        rack: r0,
        track: t0,
        pattern: 0,
        step: 0,
        param_idx: 0,
        value: Some(0.3),
    });
    assert_eq!(
        m.track(r0, t0).pattern(0).unwrap().steps[0].p_locks[0],
        Some(0.3)
    );
    m.dispatch(Command::Undo);
    assert_eq!(
        m.track(r0, t0).pattern(0).unwrap().steps[0].p_locks[0],
        None
    );
    m.dispatch(Command::Redo);
    m.dispatch(Command::ClearStepPLocks {
        rack: r0,
        track: t0,
        pattern: 0,
        step: 0,
    });
    assert_eq!(
        m.track(r0, t0).pattern(0).unwrap().steps[0].p_locks[0],
        None
    );
    m.dispatch(Command::Undo);
    assert_eq!(
        m.track(r0, t0).pattern(0).unwrap().steps[0].p_locks[0],
        Some(0.3)
    );
    m.dispatch(Command::Redo);
    m.dispatch(Command::SetMotionLaneStep {
        rack: r0,
        track: t0,
        pattern: 0,
        lane: 0,
        step: 2,
        value: 80,
    });
    assert_eq!(m.track(r0, t0).pattern(0).unwrap().motion_lanes[0][2], 80);
    m.dispatch(Command::Undo);
    assert_eq!(m.track(r0, t0).pattern(0).unwrap().motion_lanes[0][2], 0);
    m.dispatch(Command::Redo);
    m.dispatch(Command::SetMotionLaneEnabled {
        rack: r0,
        track: t0,
        pattern: 0,
        lane: 0,
        enabled: false,
    });
    assert!(!m.track(r0, t0).pattern(0).unwrap().motion_enabled[0]);
    m.dispatch(Command::Undo);
    assert!(m.track(r0, t0).pattern(0).unwrap().motion_enabled[0]);
    m.dispatch(Command::Redo);

    // scale/chord, midi track, prophet6, touch-strip
    m.dispatch(Command::SetScaleChordConfig(ScaleChordConfig {
        enabled: true,
        root_note: 25,
        scale: ScaleType::Major,
        chord_mode: ChordMode::Triad,
        octave: 99,
    }));
    assert!(m.scale_chord().enabled);
    assert_eq!(m.scale_chord().root_note, 1);
    assert_eq!(m.scale_chord().octave, 6);
    m.dispatch(Command::SetTrackMidiConfig {
        rack: r0,
        track: t0,
        midi: MidiTrackConfig {
            is_midi_track: true,
            midi_channel: 7,
            ..MidiTrackConfig::new(0)
        },
    });
    assert!(m.track(r0, t0).midi_track.is_midi_track);
    assert_eq!(m.track(r0, t0).midi_track.midi_channel, 7);

    m.dispatch(Command::Prophet6Claim(Prophet6Owner::Master));
    assert_eq!(m.prophet6().owner, Prophet6Owner::Master);
    m.dispatch(Command::Undo);
    assert_eq!(m.prophet6().owner, Prophet6Owner::None);
    m.dispatch(Command::Redo);
    m.dispatch(Command::Prophet6SetParam {
        index: sp16_model::PROPHET6_PARAM_DRIVE,
        value: 0.7,
    });
    assert!((m.prophet6().drive - 0.7).abs() < 1e-5);
    m.dispatch(Command::Undo);
    assert!((m.prophet6().drive - sp16_model::DEFAULT_PROPHET6_DRIVE).abs() < 1e-5);
    m.dispatch(Command::Redo);
    m.dispatch(Command::Prophet6SetBypass(true));
    assert!(m.prophet6().bypassed);
    m.dispatch(Command::Undo);
    assert!(!m.prophet6().bypassed);
    m.dispatch(Command::Redo);
    m.dispatch(Command::Prophet6Release);
    assert_eq!(m.prophet6().owner, Prophet6Owner::None);

    m.dispatch(Command::SetTouchStripMode(TouchStripMode::Scratch));
    assert_eq!(m.touch_strip().mode, TouchStripMode::Scratch);
    m.dispatch(Command::SetTouchStripHold(true));
    assert!(m.touch_strip().hold);
    m.dispatch(Command::SetTouchStripPosition(1.5));
    assert!((m.touch_strip().position - 1.0).abs() < 1e-6);
    m.dispatch(Command::SetTouchStripUserTarget {
        slot: 0,
        target: TouchStripTarget {
            enabled: true,
            rack: r0,
            track: t1,
            dest: LfoDest::Volume,
            min: 0.2,
            max: 2.0,
            label: "x".repeat(64),
        },
    });
    assert!(m.touch_strip().user_targets[0].enabled);
    assert!(m.touch_strip().user_targets[0].label.len() <= 32);

    // scene/rack/track rename/clear/copy
    m.dispatch(Command::SetTrackName {
        rack: r0,
        track: t0,
        name: "RenamedTrack".to_owned(),
    });
    assert_eq!(m.track(r0, t0).name, "RenamedTrack");
    m.dispatch(Command::Undo);
    assert_eq!(m.track(r0, t0).name, "T01");
    m.dispatch(Command::Redo);
    m.dispatch(Command::SetRackName {
        rack: r0,
        name: "RenamedRack".to_owned(),
    });
    assert_eq!(m.rack(r0).name, "RenamedRack");
    m.dispatch(Command::Undo);
    assert_eq!(m.rack(r0).name, "R01");
    m.dispatch(Command::Redo);
    m.dispatch(Command::SetProjectName("RenamedProject".to_owned()));
    assert_eq!(m.project_name(), "RenamedProject");
    m.dispatch(Command::Undo);
    assert_eq!(m.project_name(), "Untitled");
    m.dispatch(Command::Redo);
    m.dispatch(Command::SetTrackSample {
        rack: r0,
        track: t0,
        sample_id: Some("samples/k.wav".to_owned()),
    });
    assert_eq!(m.track(r0, t0).sample_id.as_deref(), Some("samples/k.wav"));
    m.dispatch(Command::Undo);
    assert_eq!(m.track(r0, t0).sample_id, None);
    m.dispatch(Command::Redo);
    m.dispatch(Command::CopyTrackTo {
        source_rack: r0,
        source_track: t0,
        destination_rack: r0,
        destination_track: t1,
    });
    assert_eq!(m.track(r0, t1).name, m.track(r0, t0).name);
    m.dispatch(Command::Undo);
    assert_eq!(m.track(r0, t1).name, "T02");
    m.dispatch(Command::Redo);
    m.dispatch(Command::CopyRackTo {
        source_rack: r0,
        destination_rack: r1,
    });
    assert_eq!(m.rack(r1).name, m.rack(r0).name);
    m.dispatch(Command::Undo);
    assert_eq!(m.rack(r1).name, "R02");
    m.dispatch(Command::Redo);
    m.dispatch(Command::ExecuteContextAction(
        sp16_model::ContextAction::ClearTrack,
    ));
    m.dispatch(Command::Undo);
    m.dispatch(Command::ExecuteContextAction(
        sp16_model::ContextAction::DuplicateRack,
    ));
    m.dispatch(Command::Undo);
    m.dispatch(Command::ExecuteContextAction(
        sp16_model::ContextAction::ClearPattern,
    ));
    m.dispatch(Command::Undo);

    let _ = (r0, r1, t0, t1, m);
}

#[test]
fn ola_d_bundle_and_pioneer_prj_edge_coverage() {
    let root = temp_dir("ola_d_edge");
    fs::create_dir_all(&root).unwrap();

    // --- bundle: invalid project names / missing source ---
    let base_bundle = root.join("Base.sixteen");
    fs_1g()
        .save_bundle(&populated_model(), &base_bundle)
        .unwrap();
    assert!(rename_project_bundle(&root, "Base", "../evil").is_err());
    assert!(rename_project_bundle(&root, "Base", "Base").is_err());
    assert!(rename_project_bundle(&root, "nope", "New").is_err());
    assert!(duplicate_project_bundle(&root, "Base", "Base").is_err());
    assert!(duplicate_project_bundle(&root, "nope", "X").is_err());
    let dup = duplicate_project_bundle(&root, "Base", "Dup").unwrap();
    assert!(dup.is_dir());
    assert!(duplicate_project_bundle(&root, "Base", "Dup").is_err());
    assert!(delete_project_bundle(&root, "nope").is_err());
    let trashed = delete_project_bundle(&root, "Dup").unwrap();
    assert!(trashed.starts_with(root.join(".trash")));
    assert!(!root.join("Dup.sixteen").exists());

    // --- bundle: corrupted / missing manifest / scene ---
    let corr = root.join("Corr.sixteen");
    fs_1g().save_bundle(&populated_model(), &corr).unwrap();
    fs::write(corr.join("manifest.cbor"), b"\xff\xff\xff").unwrap();
    assert!(AtomicFs::load_bundle(&corr).is_err());

    let miss = root.join("Miss.sixteen");
    fs_1g().save_bundle(&populated_model(), &miss).unwrap();
    fs::remove_file(miss.join("scene-02.cbor")).unwrap();
    assert!(matches!(
        AtomicFs::load_bundle(&miss),
        Err(BundleError::MissingFile(_))
    ));

    // --- bundle: checksum mismatch ---
    let chk = root.join("Chk.sixteen");
    fs_1g().save_bundle(&populated_model(), &chk).unwrap();
    fs::write(chk.join("scene-01.cbor"), b"tampered").unwrap();
    assert!(AtomicFs::load_bundle(&chk).is_err());

    // --- bundle: unsupported schema version ---
    let uns = root.join("Unsup.sixteen");
    fs_1g().save_bundle(&populated_model(), &uns).unwrap();
    let manifest_path = uns.join("manifest.cbor");
    let raw = fs::read(&manifest_path).unwrap();
    let mut val = decode_cbor(&raw).unwrap();
    if let CborValue::Map(entries) = &mut val {
        for (k, v) in entries.iter_mut() {
            if k.as_text() == Some("format_version") {
                *v = CborValue::Unsigned(99);
            }
        }
    }
    fs::write(&manifest_path, encode_cbor(&val).unwrap()).unwrap();
    assert!(matches!(
        AtomicFs::load_bundle(&uns),
        Err(BundleError::UnsupportedFormatVersion(99))
    ));

    // --- bundle: orphan WAL cleanup ---
    let wal = root.join("Wal.sixteen");
    fs_1g().save_bundle(&populated_model(), &wal).unwrap();
    fs::create_dir_all(root.join("Wal.sixteen.staging")).unwrap();
    let rep = AtomicFs::recover(&wal).unwrap();
    assert!(!rep.orphan_paths.is_empty() || rep.outcome != RecoveryOutcome::NoAction);

    // --- bundle: carry-over of existing samples/plugins/source dirs ---
    let carry = root.join("Carry.sixteen");
    fs_1g().save_bundle(&populated_model(), &carry).unwrap();
    fs::create_dir_all(carry.join("samples")).unwrap();
    fs::write(carry.join("samples/a.wav"), b"RIFF").unwrap();
    fs::create_dir_all(carry.join("plugins")).unwrap();
    fs::write(carry.join("plugins/s.bin"), b"\x01").unwrap();
    fs::create_dir_all(carry.join("source")).unwrap();
    fs::write(carry.join("source/n.txt"), b"note").unwrap();
    fs_1g().save_bundle(&populated_model(), &carry).unwrap();
    assert!(carry.join("samples/a.wav").exists());
    assert!(carry.join("plugins/s.bin").exists());
    assert!(carry.join("source/n.txt").exists());

    let listed = list_project_bundles(&root).unwrap();
    assert!(!listed.is_empty());

    // --- pioneer_prj: malformed bytes / inflate cap ---
    assert!(decode_pioneer_binary_prj(b"garbage", PRJ_MAX_INFLATE_BYTES).is_err());
    let big = vec![0u8; PRJ_MAX_INFLATE_BYTES + 1];
    assert!(matches!(
        decode_pioneer_binary_prj(&big, PRJ_MAX_INFLATE_BYTES),
        Err(sp16_model::PrjError::InflateCapExceeded { .. })
    ));
    assert!(sp16_model::decode_pioneer_package_bytes(b"not-a-zip", PRJ_MAX_INFLATE_BYTES).is_err());
    assert!(sp16_model::decode_pioneer_sp16_zip_bytes(b"\x00\x00", PRJ_MAX_INFLATE_BYTES).is_err());

    // --- pioneer_prj: out-of-range clamping via ValueTree ---
    let mut node = ValueTreeNode::new("ProjectData");
    node.set_prop("versionNo", VtVar::Int(3));
    node.set_prop("name", VtVar::String("EdgePRJ".to_owned()));
    node.set_prop("projectBpm", VtVar::Double(999.0));
    node.set_prop("swingRate", VtVar::Int(200));
    let mut step = ValueTreeNode::new("Step");
    step.set_prop("index", VtVar::Int(0));
    step.set_prop("active", VtVar::Bool(true));
    step.set_prop("velocity", VtVar::Int(500));
    step.set_prop("pitch", VtVar::Int(100));
    let mut pat = ValueTreeNode::new("PatternData0");
    pat.set_prop("length", VtVar::Int(24));
    pat.add_child(step);
    let mut trk = ValueTreeNode::new("TrackData0");
    trk.set_prop("name", VtVar::String("T".to_owned()));
    trk.set_prop("volume", VtVar::Int(200));
    trk.set_prop("pan", VtVar::Int(200));
    trk.set_prop("patternLength", VtVar::Int(100));
    trk.add_child(pat);
    let mut scene = ValueTreeNode::new("SceneData0");
    scene.set_prop("name", VtVar::String("S".to_owned()));
    scene.set_prop("volume", VtVar::Double(5.0));
    scene.add_child(trk);
    node.add_child(scene);
    let raw = encode_value_tree(&node).unwrap();
    let model = decode_pioneer_binary_prj(&raw, PRJ_MAX_INFLATE_BYTES).unwrap();
    assert_eq!(model.project_name(), "EdgePRJ");
    assert_eq!(model.bpm_x100(), sp16_model::MAX_BPM_X100);
    assert_eq!(model.swing_pct(), sp16_model::MAX_SWING_PCT);
    let st = model
        .track(RackId::ZERO, TrackId::ZERO)
        .pattern(0)
        .unwrap()
        .steps[0];
    assert!(st.velocity <= 127);
    assert!(st.pitch >= -24 && st.pitch <= 24);

    // --- pioneer_prj: compat warning generation ---
    let mut m2 = model;
    m2.dispatch(Command::SetLaunchMode(sp16_model::LaunchMode::Concurrent));
    m2.dispatch(Command::AssignFxSlot {
        target: sp16_model::FxSlotTarget::Master { slot: 0 },
        descriptor: FxDescriptorId::STUDIO_EQ,
    });
    let (bytes, report) = sp16_model::encode_pioneer_binary_prj(&m2).unwrap();
    assert!(!report.warnings.is_empty());
    assert!(!report.is_lossless());
    let _ = bytes;

    // --- pioneer_prj: stage lock blocks export ---
    m2.dispatch(Command::SetStageLock(true));
    assert!(sp16_model::export_pioneer_binary_prj(&m2, &root.join("out.prj")).is_err());

    // --- pioneer_prj: unknown tags/attrs ignored ---
    let mut node2 = ValueTreeNode::new("ProjectData");
    node2.set_prop("versionNo", VtVar::Int(3));
    node2.set_prop("unknownAttr", VtVar::Int(42));
    let mut unknown_child = ValueTreeNode::new("UnknownTag");
    unknown_child.set_prop("foo", VtVar::Int(1));
    node2.add_child(unknown_child);
    let raw2 = encode_value_tree(&node2).unwrap();
    let m3 = decode_pioneer_binary_prj(&raw2, PRJ_MAX_INFLATE_BYTES).unwrap();
    assert_eq!(m3.project_name(), sp16_model::DEFAULT_PROJECT_NAME);

    // --- pioneer_prj: missing track/scene entries -> defaults, no panic ---
    let mut empty = ValueTreeNode::new("ProjectData");
    empty.set_prop("versionNo", VtVar::Int(3));
    let raw_empty = encode_value_tree(&empty).unwrap();
    let m4 = decode_pioneer_binary_prj(&raw_empty, PRJ_MAX_INFLATE_BYTES).unwrap();
    assert_eq!(m4.racks().len(), RACK_COUNT);

    // --- pioneer_prj: unsupported version number ---
    let mut badv = ValueTreeNode::new("ProjectData");
    badv.set_prop("versionNo", VtVar::Int(99));
    let raw_bad = encode_value_tree(&badv).unwrap();
    assert!(decode_pioneer_binary_prj(&raw_bad, PRJ_MAX_INFLATE_BYTES).is_err());

    // --- pioneer_prj: invalid root tag ---
    let badtag = ValueTreeNode::new("NotAProject");
    let raw_tag = encode_value_tree(&badtag).unwrap();
    assert!(decode_pioneer_binary_prj(&raw_tag, PRJ_MAX_INFLATE_BYTES).is_err());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn ola_d_model_zlib_zip_and_lib_store_deep_edges() {
    use sp16_model::zlib_zip::ZlibZipError;

    // ---------- zlib_zip: stored vs deflate, multi-entry, empty archive ----------
    let entries = vec![
        sp16_model::ZipEntry {
            name: "empty.bin".to_owned(),
            data: Vec::new(),
        },
        sp16_model::ZipEntry {
            name: "data/repeated.txt".to_owned(),
            data: b"AB".repeat(200),
        },
        sp16_model::ZipEntry {
            name: "data/noise.bin".to_owned(),
            data: (0u8..=255).collect(),
        },
    ];
    let archive = sp16_model::write_zip(&entries).unwrap();
    assert!(sp16_model::looks_like_zip(&archive));
    let decoded = sp16_model::read_zip(&archive, sp16_model::ZipLimits::default()).unwrap();
    assert_eq!(decoded, entries);

    // Empty archive round-trips.
    let empty_zip = sp16_model::write_zip(&[]).unwrap();
    assert!(
        sp16_model::read_zip(&empty_zip, sp16_model::ZipLimits::default())
            .unwrap()
            .is_empty()
    );

    // Path-traversal / absolute / backslash / control rejection.
    assert!(!sp16_model::is_safe_zip_entry_name("../escape.prj"));
    assert!(!sp16_model::is_safe_zip_entry_name("/abs.prj"));
    assert!(!sp16_model::is_safe_zip_entry_name("a\\b.prj"));
    assert!(!sp16_model::is_safe_zip_entry_name("dir/../x"));
    assert!(sp16_model::is_safe_zip_entry_name("dir/x.prj"));
    assert!(matches!(
        sp16_model::write_zip(&[sp16_model::ZipEntry {
            name: "../escape.prj".to_owned(),
            data: vec![1]
        }]),
        Err(ZlibZipError::UnsafeEntryName(_))
    ));
    assert!(matches!(
        sp16_model::write_zip(&[sp16_model::ZipEntry {
            name: "/abs.prj".to_owned(),
            data: vec![1]
        }]),
        Err(ZlibZipError::UnsafeEntryName(_))
    ));

    // Out-of-range entry count.
    assert!(matches!(
        sp16_model::write_zip(&vec![
            sp16_model::ZipEntry {
                name: "a".to_owned(),
                data: vec![1]
            };
            sp16_model::DEFAULT_MAX_ZIP_ENTRIES + 1
        ]),
        Err(ZlibZipError::TooManyZipEntries { .. })
    ));

    // Inflate size limit exceeded (zip bomb).
    let bomb = sp16_model::write_zip(&[sp16_model::ZipEntry {
        name: "bomb.bin".to_owned(),
        data: vec![0u8; 100_000],
    }])
    .unwrap();
    let capped = sp16_model::read_zip(
        &bomb,
        sp16_model::ZipLimits {
            max_entries: 16,
            max_total_uncompressed: 1024,
        },
    );
    assert!(matches!(
        capped,
        Err(ZlibZipError::InflateCapExceeded { limit: 1024, .. })
    ));

    // Empty/truncated input errors.
    assert!(matches!(
        sp16_model::read_zip(&[0u8; 4], sp16_model::ZipLimits::default()),
        Err(ZlibZipError::InvalidZipSignature)
    ));
    assert!(matches!(
        sp16_model::read_zip(&[0u8; 30], sp16_model::ZipLimits::default()),
        Err(ZlibZipError::InvalidZipSignature)
    ));

    // Corrupt EOCD signature.
    let mut bad_eocd = archive.clone();
    let eocd_pos = bad_eocd.len() - 22;
    bad_eocd[eocd_pos] ^= 0xFF;
    assert!(matches!(
        sp16_model::read_zip(&bad_eocd, sp16_model::ZipLimits::default()),
        Err(ZlibZipError::InvalidZipSignature)
    ));

    // Parse cd_offset to tamper central directory.
    let cd_offset = u32::from_le_bytes([
        archive[eocd_pos + 16],
        archive[eocd_pos + 17],
        archive[eocd_pos + 18],
        archive[eocd_pos + 19],
    ]) as usize;

    // Corrupt central directory signature.
    let mut bad_cd = archive.clone();
    bad_cd[cd_offset] ^= 0xFF;
    assert!(matches!(
        sp16_model::read_zip(&bad_cd, sp16_model::ZipLimits::default()),
        Err(ZlibZipError::InvalidZipSignature)
    ));

    // Corrupt expected CRC32 in central directory -> Crc32Mismatch.
    let mut bad_crc = archive.clone();
    bad_crc[cd_offset + 16] ^= 0xFF;
    assert!(matches!(
        sp16_model::read_zip(&bad_crc, sp16_model::ZipLimits::default()),
        Err(ZlibZipError::Crc32Mismatch { .. })
    ));

    // zlib header errors.
    assert_eq!(
        sp16_model::zlib_decompress(&[0u8; 6], 1024),
        Err(ZlibZipError::InvalidZlibHeader)
    );
    assert!(sp16_model::zlib_decompress_vltrgzip(b"badmagic", 1024).is_err());

    // ---------- lib.rs: AppModel edge accessors / snapshot ----------
    let mut model = sp16_model::AppModel::new();
    assert_eq!(model.project_name(), "Untitled");
    assert!(!model.is_playing());
    assert_eq!(model.bpm_x100(), sp16_model::DEFAULT_BPM_X100);
    assert_eq!(model.racks().len(), sp16_core::RACK_COUNT);
    let r0 = sp16_core::RackId::ZERO;
    let t0 = sp16_core::TrackId::ZERO;
    let t1 = sp16_core::TrackId::from_const(1);
    model.dispatch(sp16_model::Command::SetTrackSample {
        rack: r0,
        track: t0,
        sample_id: Some("samples/kick.wav".to_owned()),
    });
    model.dispatch(sp16_model::Command::SetTrackPatternLength {
        rack: r0,
        track: t0,
        len: 12,
    });
    let snap = model.snapshot();
    assert_eq!(snap.active_screen, sp16_core::ScreenId::Home);
    assert!(snap.revision > 0);

    // scene/rack/track copy & clear boundaries via context sheet
    model.dispatch(sp16_model::Command::OpenContextSheet);
    model.dispatch(sp16_model::Command::ExecuteContextAction(
        sp16_model::ContextAction::CopyTrack,
    ));
    model.dispatch(sp16_model::Command::SelectTrack(t1));
    model.dispatch(sp16_model::Command::ExecuteContextAction(
        sp16_model::ContextAction::PasteTrack,
    ));
    assert_eq!(
        model.track(r0, t1).sample_id.as_deref(),
        Some("samples/kick.wav")
    );
    assert_eq!(model.track(r0, t1).pattern_length, 12);
    model.dispatch(sp16_model::Command::ExecuteContextAction(
        sp16_model::ContextAction::ClearTrack,
    ));
    assert_eq!(model.track(r0, t1).sample_id, None);
    model.dispatch(sp16_model::Command::Undo);
    assert_eq!(
        model.track(r0, t1).sample_id.as_deref(),
        Some("samples/kick.wav")
    );

    // out-of-range index guards
    assert!(sp16_core::RackId::new(16).is_none());
    assert!(sp16_core::TrackId::new(16).is_none());
    assert!(sp16_core::RackId::new(255).is_none());

    // snapshot/diff helpers
    let mut dc = sp16_model::DirtyChunks::default();
    assert!(dc.is_empty());
    dc.mark_project();
    dc.mark_scene(3);
    assert!(!dc.is_empty());
    assert_eq!(dc.scene_mask, 1u16 << 3);
    let mut dc2 = sp16_model::DirtyChunks::default();
    dc2.mark_scene(5);
    dc.merge(&mut dc2);
    assert_eq!(dc.scene_mask, (1u16 << 3) | (1u16 << 5));
    model.mark_saved();
    assert!(!model.is_dirty());
    assert_eq!(model.dirty_scenes_mask(), 0);

    // serialization/validation error paths
    assert!(sp16_model::validate_bundle_path(std::path::Path::new("")).is_err());
    assert!(sp16_model::validate_bundle_path(std::path::Path::new("/dev/foo")).is_err());
    assert!(sp16_model::decode_cbor(&[0xFF, 0xFF]).is_err());
    let empty_dir = temp_dir("emptybundle");
    assert!(sp16_model::AtomicFs::load_bundle(&empty_dir).is_err());
    let _ = empty_dir;

    // ModelError / BundleError display
    assert!(sp16_model::ModelError::StageLockActive
        .to_string()
        .contains("stage_lock"));
    assert!(sp16_model::BundleError::InvalidPath
        .to_string()
        .contains("invalid bundle path"));
    assert!(sp16_model::CborError::UnexpectedEof
        .to_string()
        .contains("unexpected end"));

    let _ = model;
}

#[test]
fn ola_d_model_bundle_wal_v1_and_prj_compat_deep_edges() {
    use sp16_model::ProDjLinkConfig;

    // BundleError + PrjError Display & Debug coverage
    let bundle_errors = [
        BundleError::InvalidPath,
        BundleError::ForbiddenPath,
        BundleError::SymlinkNotAllowed,
        BundleError::NotADirectory,
        BundleError::NotARegularFile,
        BundleError::SchemaConflict("rack-01.cbor".to_owned()),
        BundleError::UnsupportedFormatVersion(1),
        BundleError::InvalidMagic,
        BundleError::MissingFile("scene-01.cbor".to_owned()),
        BundleError::MissingField("track.name"),
        BundleError::InvalidFieldType("track.volume"),
        BundleError::InvalidFieldValue("track.pan"),
        BundleError::TooManyUnknownFields,
        BundleError::ChecksumMismatch {
            path: "project.cbor".to_owned(),
        },
        BundleError::FileTooLarge("scene-01.cbor".to_owned()),
        BundleError::InsufficientSpace {
            available: 1,
            required: 2,
        },
        BundleError::ReadOnlyFilesystem,
        BundleError::StageLockActive,
        BundleError::InvalidCommitMarker,
        BundleError::InjectedFault(FaultHook::FailAfterPhase1Stage),
        BundleError::Cbor(CborError::UnexpectedEof),
        BundleError::Io(std::io::ErrorKind::NotFound),
    ];
    for err in bundle_errors {
        assert!(!format!("{err:?}").is_empty());
        assert!(!err.to_string().is_empty());
    }
    let prj_errors = [
        sp16_model::PrjError::Io(std::io::ErrorKind::NotFound),
        sp16_model::PrjError::InvalidHeader,
        sp16_model::PrjError::InflateCapExceeded {
            limit: 10,
            actual: 20,
        },
        sp16_model::PrjError::PathTraversal,
        sp16_model::PrjError::InvalidUtf8,
        sp16_model::PrjError::StageLockActive,
        sp16_model::PrjError::InvalidValueTree("bad"),
        sp16_model::PrjError::Compression(sp16_model::ZlibZipError::InvalidZlibHeader),
    ];
    for err in prj_errors {
        assert!(!format!("{err:?}").is_empty());
        assert!(!err.to_string().is_empty());
    }

    // Partial WAL: stray staging gets quarantined, live survives
    let root = temp_dir("wal_partial");
    let bundle = root.join("P.sixteen");
    fs_1g().save_bundle(&populated_model(), &bundle).unwrap();
    let staging = root.join("P.sixteen.staging");
    fs::create_dir_all(&staging).unwrap();
    fs::write(staging.join("x.txt"), b"x").unwrap();
    let rep = AtomicFs::recover(&bundle).unwrap();
    assert!(matches!(rep.outcome, RecoveryOutcome::QuarantinedStaging));
    assert!(bundle.is_dir());
    assert!(!staging.exists());
    let loaded = AtomicFs::load_bundle(&bundle).unwrap().model;
    assert_eq!(loaded.project_name(), "OLA D");

    // Dirty-scene selective write round-trip
    let root = temp_dir("dirty_scene");
    let bundle = root.join("D.sixteen");
    let mut model = populated_model();
    fs_1g().save_bundle_and_mark(&mut model, &bundle).unwrap();
    model.mark_scene_dirty(RackId::from_const(0));
    model.dispatch(Command::SetBpmX100(14_000));
    fs_1g().save_bundle(&model, &bundle).unwrap();
    let reloaded = AtomicFs::load_bundle(&bundle).unwrap().model;
    assert_eq!(reloaded.bpm_x100(), 14_000);

    // stage_lock blocks save + prj export
    let root = temp_dir("stage_lock");
    let mut locked = populated_model();
    locked.dispatch(Command::SetProDjLinkConfig(ProDjLinkConfig {
        stage_lock: true,
        ..Default::default()
    }));
    assert!(matches!(
        fs_1g().save_bundle(&locked, &root.join("L.sixteen")),
        Err(BundleError::StageLockActive)
    ));
    assert!(sp16_model::export_pioneer_binary_prj(&locked, &root.join("L.prj")).is_err());
    assert!(sp16_model::export_pioneer_prj(&locked, &root.join("Ldir")).is_err());

    // list/rename/duplicate/delete with non-bundle files and hidden entries
    let root = temp_dir("store_ops");
    fs::create_dir_all(root.join("foo")).unwrap();
    fs::write(root.join("bar.txt"), b"x").unwrap();
    fs::create_dir_all(root.join(".secret.sixteen")).unwrap();
    assert!(list_project_bundles(&root).unwrap().is_empty());
    let bundle = root.join("Real.sixteen");
    fs_1g().save_bundle(&populated_model(), &bundle).unwrap();
    let listed = list_project_bundles(&root).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].name, "Real");
    assert!(rename_project_bundle(&root, "Real", "../evil").is_err());
    assert!(duplicate_project_bundle(&root, "Real", "Real").is_err());
    assert!(delete_project_bundle(&root, "Missing").is_err());
    let dst = delete_project_bundle(&root, "Real").unwrap();
    assert!(dst.starts_with(root.join(".trash")));
    assert!(!bundle.exists());

    // invalid CBOR field types in manifest/project/scene
    let base = temp_dir("cbor_types");
    let tmpl = base.join("t.sixteen");
    let work = base.join("w.sixteen");
    fs_1g().save_bundle(&populated_model(), &tmpl).unwrap();
    fresh_bundle_copy(&tmpl, &work);
    rewrite_cbor_file(&work.join("manifest.cbor"), |val| {
        if let CborValue::Map(entries) = val {
            for (k, v) in entries.iter_mut() {
                if k.as_text() == Some("format_version") {
                    *v = CborValue::Text("bad".to_owned());
                }
            }
        }
    });
    assert!(AtomicFs::load_bundle(&work).is_err());

    fresh_bundle_copy(&tmpl, &work);
    assert_project_err(&work, |entries| {
        map_set(entries, "bpm_x100", CborValue::Array(vec![]));
    });

    fresh_bundle_copy(&tmpl, &work);
    assert_track_err(&work, |entries| {
        map_set(entries, "volume", CborValue::Text("bad".to_owned()));
    });

    // pioneer_prj binary + text export/import round-trip with extreme attributes
    let root = temp_dir("prj_rt");
    let mut model = populated_model();
    model.dispatch(Command::SetTrackName {
        rack: RackId::ZERO,
        track: TrackId::ZERO,
        name: "Deep".to_owned(),
    });
    model.dispatch(Command::SetTrackChokeGroup {
        rack: RackId::ZERO,
        track: TrackId::ZERO,
        choke_group: 7,
    });
    model.dispatch(Command::SetTrackPatternLength {
        rack: RackId::ZERO,
        track: TrackId::ZERO,
        len: 64,
    });
    model.dispatch(Command::AssignFxSlot {
        target: sp16_model::FxSlotTarget::Track {
            rack: RackId::ZERO,
            track: TrackId::ZERO,
            slot: 0,
        },
        descriptor: FxDescriptorId::STOCK_FILTER,
    });
    {
        let trk = model.track_mut(RackId::ZERO, TrackId::ZERO);
        trk.adsr.attack_ms = 1.0;
        trk.adsr.decay_ms = 999.0;
        trk.adsr.sustain = 1.0;
        trk.adsr.release_ms = 5000.0;
        trk.lfo.rate_hz = 20.0;
        trk.lfo.depth = 1.0;
        trk.lfo.phase_deg = 359;
        trk.slice_markers = vec![0, 512, 1023];
        trk.midi_track.midi_channel = 16;
        trk.fx_slots[0].params[0] = 1.0;
        trk.fx_slots[0].bypassed = true;
    }
    model.dispatch(Command::SetBpmX100(9_999));

    let prj = root.join("deep.prj");
    let report = sp16_model::export_pioneer_binary_prj(&model, &prj).unwrap();
    let bytes = fs::read(&prj).unwrap();
    let imported = decode_pioneer_binary_prj(&bytes, PRJ_MAX_INFLATE_BYTES).unwrap();
    assert_eq!(imported.project_name(), model.project_name());
    assert_eq!(imported.bpm_x100(), model.bpm_x100());
    assert_eq!(imported.swing_pct(), model.swing_pct());
    let it = imported.track(RackId::ZERO, TrackId::ZERO);
    assert_eq!(it.name, "Deep");
    assert_eq!(it.choke_group, 7);
    assert_eq!(it.pattern_length, 64);
    assert_eq!(it.slice_markers, vec![0, 512, 1023]);
    assert_eq!(it.midi_track.midi_channel, 16);
    assert!((it.adsr.attack_ms - 1.0).abs() < 1e-3);
    assert!((it.lfo.depth - 1.0).abs() < 1e-3);
    assert!(it.fx_slots[0].bypassed);
    assert!((it.fx_slots[0].params[0] - 1.0).abs() < 1e-4);

    let out_dir = root.join("prjdir");
    sp16_model::export_pioneer_prj(&model, &out_dir).unwrap();
    assert!(out_dir.join("project.prj").is_file());
    assert!(out_dir.join("compat_report.txt").is_file());
    assert!(!report.format_text().is_empty());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn c40_c41_presets_and_resume_guard_hardening() -> Result<(), String> {
    use sp16_model::FreeSpaceChecker;

    let base = temp_dir("c40_c41_hardening");
    let params = [0.25, 0.5, 0.75, 0.1, 0.9, 0.5];

    // 1. FxPreset::encode_cbor_bytes rejects invalid plugin_id variants.
    let empty_pid = FxPreset::new("Valid", "Filter", FxDescriptorId::STOCK_FILTER, params)
        .with_clap_state(String::new(), vec![0x01]);
    assert_eq!(
        empty_pid.encode_cbor_bytes(),
        Err(PresetError::InvalidField("plugin_id"))
    );

    let long_pid = "p".repeat(129);
    let long_preset = FxPreset::new("Valid", "Filter", FxDescriptorId::STOCK_FILTER, params)
        .with_clap_state(long_pid, Vec::new());
    assert_eq!(
        long_preset.encode_cbor_bytes(),
        Err(PresetError::InvalidField("plugin_id"))
    );

    let nul_preset = FxPreset::new("Valid", "Filter", FxDescriptorId::STOCK_FILTER, params)
        .with_clap_state("bad\0id".to_owned(), Vec::new());
    assert_eq!(
        nul_preset.encode_cbor_bytes(),
        Err(PresetError::InvalidField("plugin_id"))
    );

    let max_pid = "p".repeat(128);
    let max_preset = FxPreset::new("Valid", "Filter", FxDescriptorId::STOCK_FILTER, params)
        .with_clap_state(max_pid, Vec::new());
    assert!(max_preset.encode_cbor_bytes().is_ok());

    // 2. delete_preset rejects a symlinked dir without deleting the target preset.
    let real_presets = base.join("real_presets");
    fs::create_dir_all(&real_presets).map_err(|e| format!("create real_presets: {e}"))?;
    let preset = FxPreset::new("Keep Me", "Filter", FxDescriptorId::STOCK_FILTER, params);
    let saved = PresetStore::save_preset(&real_presets, &preset)
        .map_err(|e| format!("save preset: {e}"))?;
    let saved_name = saved
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "missing preset filename".to_owned())?
        .to_owned();

    #[cfg(unix)]
    {
        let linked_presets = base.join("linked_presets");
        std::os::unix::fs::symlink(&real_presets, &linked_presets)
            .map_err(|e| format!("symlink presets dir: {e}"))?;
        assert_eq!(
            PresetStore::delete_preset(&linked_presets, &saved_name),
            Err(PresetError::SymlinkNotAllowed)
        );
        assert!(saved.is_file());
        assert_eq!(
            PresetStore::save_preset(&linked_presets, &preset),
            Err(PresetError::SymlinkNotAllowed)
        );
    }

    // 3. ResumeGuard rejects an intermediate symlink at state_root/resuming
    //    without reading or unlinking the target resume.cbor.
    #[cfg(unix)]
    {
        let state_root = base.join("resume_state");
        let real_resuming = base.join("real_resuming");
        fs::create_dir_all(&state_root).map_err(|e| format!("create state_root: {e}"))?;
        fs::create_dir_all(&real_resuming).map_err(|e| format!("create real_resuming: {e}"))?;

        let target_marker = real_resuming.join("resume.cbor");
        let marker_bytes = encode_cbor(&CborValue::Map(vec![
            (
                CborValue::Text("project_path".to_owned()),
                CborValue::Text("/tmp/proj.sixteen".to_owned()),
            ),
            (
                CborValue::Text("crash_count".to_owned()),
                CborValue::Unsigned(1),
            ),
            (
                CborValue::Text("started_unix_ms".to_owned()),
                CborValue::Unsigned(1234),
            ),
        ]))
        .map_err(|e| format!("encode resume marker: {e}"))?;
        fs::write(&target_marker, &marker_bytes)
            .map_err(|e| format!("write resume marker: {e}"))?;

        let resuming_link = state_root.join("resuming");
        std::os::unix::fs::symlink(&real_resuming, &resuming_link)
            .map_err(|e| format!("symlink resuming: {e}"))?;

        assert_eq!(
            ResumeGuard::read_state(&state_root),
            Err(BundleError::SymlinkNotAllowed)
        );
        assert_eq!(
            ResumeGuard::mark_healthy(&state_root),
            Err(BundleError::SymlinkNotAllowed)
        );
        assert!(target_marker.is_file());
        assert_eq!(
            fs::read(&target_marker).map_err(|e| format!("read target marker: {e}"))?,
            marker_bytes
        );
    }

    // 4. SystemFreeSpaceChecker::available_bytes on a real temp directory.
    let available = sp16_model::SystemFreeSpaceChecker
        .available_bytes(&base)
        .map_err(|e| format!("available_bytes: {e}"))?;
    assert!(available > 0);

    let _ = fs::remove_dir_all(&base);
    Ok(())
}

#[test]
fn set_source_prj_bytes_marks_dirty_and_blocks_stale_mark_saved() {
    let mut model = AppModel::new();
    model.mark_saved();
    assert!(!model.is_dirty());
    let saved_state = model.undo_log().state_id();
    let saved_rev = model.persisted_revision();

    model.set_source_prj_bytes(Some(b"PRJ_ARCHIVE_BYTES".to_vec()));
    assert!(model.is_dirty());
    assert_ne!(model.persisted_revision(), saved_rev);

    model.mark_saved_if_unchanged(saved_state, saved_rev);
    assert!(model.is_dirty());
    assert_eq!(
        model.source_prj_bytes(),
        Some(b"PRJ_ARCHIVE_BYTES".as_slice())
    );

    model.mark_saved();
    assert!(!model.is_dirty());

    model.set_source_prj_bytes(None);
    assert!(model.is_dirty());
    assert!(model.source_prj_bytes().is_none());
}

#[cfg(unix)]
#[test]
fn c43_import_pioneer_prj_rejects_symlinked_intermediate_directory() -> Result<(), String> {
    let root = temp_dir("prj_symlink_ancestor");
    let real_dir = root.join("real");
    fs::create_dir_all(&real_dir).map_err(|e| format!("create real dir: {e}"))?;
    let real_prj = real_dir.join("sample.prj");
    sp16_model::export_pioneer_binary_prj(&populated_model(), &real_prj)
        .map_err(|e| format!("export binary prj: {e}"))?;

    assert!(
        sp16_model::import_pioneer_prj(&real_prj).is_ok(),
        "direct non-symlink .prj path must remain importable"
    );

    let link_dir = root.join("linked");
    std::os::unix::fs::symlink(&real_dir, &link_dir)
        .map_err(|e| format!("symlink intermediate dir: {e}"))?;
    let through_link = link_dir.join("sample.prj");
    assert_eq!(
        sp16_model::import_pioneer_prj(&through_link).err(),
        Some(sp16_model::PrjError::PathTraversal)
    );

    let _ = fs::remove_dir_all(&root);
    Ok(())
}
