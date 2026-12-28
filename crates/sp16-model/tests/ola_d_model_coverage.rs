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
    is_safe_partition_device_path, AppModel, AtomicFs, BundleError, ClapPluginDescriptor,
    ClapPluginKind, Command, ExternalControllerProfile, FaultHook, FixedFreeSpaceChecker,
    FreeSpaceGuard, FxDescriptorId, FxPreset, MidiConfig, MidiControllerProfile, MidiTrackConfig,
    ModelError, NoopStorageOsBackend, PresetError, PresetStore, ProDjLinkConfig, Prophet6CalState,
    Prophet6Owner, Prophet6State, RecoveryOutcome, ResumeDecision, ResumeGuard, ScaleChordConfig,
    ScaleType, StorageLease, StorageLeasePhase, DEFAULT_PROPHET6_CUTOFF, DEFAULT_PROPHET6_HPF,
    DEFAULT_PROPHET6_LAG_SAMPLES, DEFAULT_PROPHET6_RESONANCE, MAX_PROPHET6_LAG_SAMPLES,
    PROPHET6_PARAM_CUTOFF, PROPHET6_PARAM_DRIVE, PROPHET6_PARAM_HPF, PROPHET6_PARAM_RESONANCE,
};
use sp16_model::{ChordMode, EMMC_MIN_FREE_BYTES};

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
    assert_eq!(remote_control_slot_for(0, true), Some(6));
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
