//! Milestone M3 Forensic QA Suite for `sp16-model`:
//! - Pioneer stock `.prj` bidirectional import/export (`WF-18`, `TM-V3-03`/`TM-V3-08`):
//!   - Rich v3 `AppModel` export (`Concurrent`, `FX3`, `StudioEq`, CLAP plugin, polymeter `len=12`,
//!     Arranger multi-rack mask) -> exact `PrjCompatReport` warnings and on-disk `project.prj`,
//!     `scene_01..16.scn`, `pattern_01..16.pat`, `compat_report.txt`.
//!   - Re-import -> `LaunchMode::Exclusive`, `pin133_locked_zero == true`, tracks/patterns/tempo
//!     restored cleanly.
//!   - Adversarial `> 64 MiB` (`PRJ_MAX_INFLATE_BYTES`) sparse & multi-file payloads ->
//!     `Err(PrjError::InflateCapExceeded { .. })`.
//!   - Path traversal (`..`, `/dev/*`, symlink, in-file sample traversal) ->
//!     `Err(PrjError::PathTraversal)`.
//!   - `StageLockActive` blocking both `export_pioneer_prj` and `import_pioneer_prj_into`.
//! - Fail-closed `StorageLease` FSM (`TM-V3-07`, `ZERO-FLASH`):
//!   - Full legal cycle `LiveMounted -> Quiescing -> Synced -> Unmounted -> UsbExported -> Reclaiming -> LiveMounted`.
//!   - `force_detach_mnt_detach: true` -> `Err(StorageLeaseError::ForbiddenMntDetach)`.
//!   - Raw flash/block/memory/watchdog/traversal targets -> `Err(StorageLeaseError::ForbiddenRawDevice)`.
//!   - `wal_in_flight`, `stage_lock`, `host_configured`, and `fail_closed()` -> `Faulted` until `recover_from_fault()`.
//! - `Prophet6CalState` & `Command::RecordProphet6Calibration`:
//!   - Strictly signed negative inverted correlation (`-0.95`, lag `36`) accepted; positive, zero,
//!     `NaN`, and `Inf` correlations rejected cleanly while holding `pin133_locked_zero == true`.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use sp16_core::{RackId, TrackId, RACK_COUNT};
use sp16_model::{
    clap_descriptor_id, export_pioneer_prj, import_pioneer_prj, import_pioneer_prj_into,
    import_pioneer_prj_with_limit, is_safe_partition_device_path, AppModel, Command,
    FxDescriptorId, FxSlotTarget, LaunchMode, ModelError, OutputRoute, PrjError, Prophet6CalState,
    Prophet6Owner, StorageExportTarget, StorageLease, StorageLeaseError, StorageLeasePhase,
    StorageUnmountFlags, DEFAULT_PROPHET6_LAG_SAMPLES, MAX_PROPHET6_LAG_SAMPLES, PAT_HEADER_MAGIC,
    PRJ_HEADER_MAGIC, PRJ_MAX_INFLATE_BYTES, SCN_HEADER_MAGIC,
};

static QA_TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(label: &str) -> Self {
        let seq = QA_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("sp16_m3_qa_{label}_{}_{seq}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

// ---------------------------------------------------------------------------
// 1. Pioneer `.prj` Rich v3 Export -> Compat Report -> Re-Import (`WF-18`)
// ---------------------------------------------------------------------------

#[test]
fn m3_pioneer_prj_rich_v3_export_warnings_files_and_reimport_exclusive() {
    let dir = TempDirGuard::new("rich_roundtrip");

    let mut model = AppModel::new();
    assert_eq!(model.launch_mode(), LaunchMode::Concurrent);
    assert!(model.prophet6().pin133_locked_zero);

    let r0 = RackId::from_const(0);
    let r1 = RackId::from_const(1);
    let r2 = RackId::from_const(2);
    let t0 = TrackId::from_const(0);
    let t1 = TrackId::from_const(1);
    let t3 = TrackId::from_const(3);

    // Project metadata & tempo/swing.
    model.dispatch(Command::SetProjectName("M3ClubLive".to_owned()));
    model.dispatch(Command::SetBpmX100(13_125));
    model.dispatch(Command::SelectRack(r1));
    model.dispatch(Command::SelectTrack(t3));
    model.dispatch(Command::SetRackName {
        rack: r0,
        name: "DrumsMain".to_owned(),
    });
    model.dispatch(Command::SetRackActivePattern {
        rack: r0,
        pattern: 5,
    });
    model.dispatch(Command::RackVolume {
        rack: r0,
        volume: 0.92,
    });

    // Rich Track settings across R0: stock FX1, StudioEq on FX2, FX3 populated, polymeter len=12, CLAP plugin.
    model.dispatch(Command::SetTrackName {
        rack: r0,
        track: t0,
        name: "Kick909".to_owned(),
    });
    model.dispatch(Command::SetTrackSample {
        rack: r0,
        track: t0,
        sample_id: Some("samples/kick_909.wav".to_owned()),
    });
    model.dispatch(Command::TrackVolume {
        rack: r0,
        track: t0,
        volume: 0.88,
    });
    model.dispatch(Command::TrackPan {
        rack: r0,
        track: t0,
        pan: -0.25,
    });
    model.dispatch(Command::TrackSendA {
        rack: r0,
        track: t0,
        send_a: 0.35,
    });
    model.dispatch(Command::TrackSendB {
        rack: r0,
        track: t0,
        send_b: 0.15,
    });
    model.dispatch(Command::SetTrackChokeGroup {
        rack: r0,
        track: t0,
        choke_group: 2,
    });
    model.dispatch(Command::TrackOutputRoute {
        rack: r0,
        track: t0,
        route: OutputRoute::Out34,
    });

    // Track FX1 = Stock Filter (preserved), FX2 = StudioEq (v3-only), FX3 = Stock Delay (v3-only slot 3).
    model.dispatch(Command::AssignFxSlot {
        target: FxSlotTarget::Track {
            rack: r0,
            track: t0,
            slot: 0,
        },
        descriptor: FxDescriptorId::STOCK_FILTER,
    });
    model.dispatch(Command::SetFxSlotParam {
        target: FxSlotTarget::Track {
            rack: r0,
            track: t0,
            slot: 0,
        },
        param_idx: 0,
        value: 0.625,
    });
    model.dispatch(Command::AssignFxSlot {
        target: FxSlotTarget::Track {
            rack: r0,
            track: t0,
            slot: 1,
        },
        descriptor: FxDescriptorId::STUDIO_EQ,
    });
    model.dispatch(Command::AssignFxSlot {
        target: FxSlotTarget::Track {
            rack: r0,
            track: t0,
            slot: 2,
        },
        descriptor: FxDescriptorId::STOCK_DELAY,
    });

    // Polymeter track length len=12 (not in stock {16, 32, 64}).
    model.dispatch(Command::SetTrackPatternLength {
        rack: r0,
        track: t3,
        len: 12,
    });
    model.dispatch(Command::SetTrackPatternLength {
        rack: r1,
        track: t1,
        len: 32,
    });

    // CLAP plugin on Track R1·T0 (descriptor) + opaque state on Master slot 0.
    let clap_desc = clap_descriptor_id("org.sp16.test.clap_synth");
    model.dispatch(Command::AssignFxSlot {
        target: FxSlotTarget::Track {
            rack: r1,
            track: t0,
            slot: 0,
        },
        descriptor: clap_desc,
    });
    model.dispatch(Command::SetClapSlotOpaqueState {
        target: FxSlotTarget::Master { slot: 0 },
        plugin_id: "org.sp16.test.master_limiter".to_owned(),
        state: vec![0xDE, 0xAD, 0xBE, 0xEF],
        missing: false,
    });

    // Arranger multi-rack mask (3 concurrent racks enabled in section 0).
    model.dispatch(Command::ArrangerAddSection);
    model.dispatch(Command::ArrangerToggleRackMask {
        section: 0,
        rack: r0,
    });
    model.dispatch(Command::ArrangerToggleRackMask {
        section: 0,
        rack: r1,
    });
    model.dispatch(Command::ArrangerToggleRackMask {
        section: 0,
        rack: r2,
    });

    // Export rich v3 AppModel to Pioneer stock .prj layout.
    let export_res = export_pioneer_prj(&model, dir.path());
    assert!(
        export_res.is_ok(),
        "export_pioneer_prj failed: {export_res:?}"
    );

    if let Ok(report) = export_res {
        assert!(!report.is_lossless());
        assert_eq!(report.exported_scenes, RACK_COUNT as u8);
        assert_eq!(report.exported_tracks, 256);
        assert_eq!(report.exported_patterns, RACK_COUNT as u16);

        // Every single v3-only warning category MUST be flagged accurately!
        assert!(
            report
                .warnings
                .iter()
                .any(|w| w.contains("LaunchMode::Concurrent")),
            "missing Concurrent launch_mode warning: {:?}",
            report.warnings
        );
        assert!(
            report.warnings.iter().any(|w| w.contains("FX3")),
            "missing FX3 warning: {:?}",
            report.warnings
        );
        assert!(
            report.warnings.iter().any(|w| w.contains("Studio FX")),
            "missing StudioEq warning: {:?}",
            report.warnings
        );
        assert!(
            report
                .warnings
                .iter()
                .any(|w| w.contains("CLAP plugin") && w.contains("R02")),
            "missing Track CLAP descriptor warning: {:?}",
            report.warnings
        );
        let master_clap_hex = format!(
            "0x{:08x}",
            clap_descriptor_id("org.sp16.test.master_limiter").raw()
        );
        assert!(
            report.warnings.iter().any(|w| w.contains("CLAP plugin")
                && w.contains("MASTER")
                && w.contains(&master_clap_hex)),
            "missing Master CLAP warning: {:?}",
            report.warnings
        );
        assert!(
            report
                .warnings
                .iter()
                .any(|w| w.contains("polymeter") && w.contains("length 12")),
            "missing polymeter len=12 warning: {:?}",
            report.warnings
        );
        assert!(
            report
                .warnings
                .iter()
                .any(|w| w.contains("Arranger") && w.contains("multi-rack mask")),
            "missing Arranger multi-rack mask warning: {:?}",
            report.warnings
        );

        // Verify all on-disk files: project.prj, scene_01..16.scn, pattern_01..16.pat, compat_report.txt.
        let prj_text = fs::read_to_string(dir.path().join("project.prj"));
        assert!(prj_text.is_ok());
        if let Ok(txt) = prj_text {
            assert!(txt.starts_with(PRJ_HEADER_MAGIC));
            assert!(txt.contains("name=M3ClubLive"));
            assert!(txt.contains("bpm_x100=13125"));
            assert!(txt.contains("launch_mode=exclusive"));
        }

        for scene_num in 1..=RACK_COUNT {
            let scn_path = dir.path().join(format!("scene_{scene_num:02}.scn"));
            assert!(scn_path.is_file(), "missing {}", scn_path.display());
            let scn_txt = fs::read_to_string(&scn_path);
            assert!(scn_txt.is_ok());
            if let Ok(txt) = scn_txt {
                assert!(txt.starts_with(SCN_HEADER_MAGIC));
            }

            let pat_path = dir.path().join(format!("pattern_{scene_num:02}.pat"));
            assert!(pat_path.is_file(), "missing {}", pat_path.display());
            let pat_txt = fs::read_to_string(&pat_path);
            assert!(pat_txt.is_ok());
            if let Ok(txt) = pat_txt {
                assert!(txt.starts_with(PAT_HEADER_MAGIC));
            }
        }

        let compat_txt = fs::read_to_string(dir.path().join("compat_report.txt"));
        assert!(compat_txt.is_ok());
        if let Ok(txt) = compat_txt {
            assert_eq!(txt, report.format_text());
            assert!(txt.contains("LaunchMode::Concurrent"));
            assert!(txt.contains("FX3"));
            assert!(txt.contains("Studio FX"));
            assert!(txt.contains("CLAP plugin"));
            assert!(txt.contains("polymeter"));
            assert!(txt.contains("multi-rack mask"));
        }

        // RecordPrjReport surfaces cleanly in AppSnapshot.
        model.dispatch(Command::RecordPrjReport(report.clone()));
        assert_eq!(model.snapshot().last_prj_report, Some(report));
    }

    // Re-import via import_pioneer_prj -> Exclusive mode, ERR-11 pin133 locked, tracks/patterns/tempo restored!
    let imported_res = import_pioneer_prj(dir.path());
    assert!(
        imported_res.is_ok(),
        "import_pioneer_prj failed: {imported_res:?}"
    );
    if let Ok(imported) = imported_res {
        assert_eq!(imported.launch_mode(), LaunchMode::Exclusive);
        assert!(imported.launch_mode().is_exclusive());
        assert!(!imported.launch_mode().is_concurrent());
        assert!(imported.prophet6().pin133_locked_zero);
        assert_eq!(imported.project_name(), "M3ClubLive");
        assert_eq!(imported.bpm_x100(), 13_125);
        assert_eq!(imported.focus().focused_rack, r1);
        assert_eq!(imported.focus().selected_track, t3);

        let r0_model = &imported.racks()[0];
        assert_eq!(r0_model.name, "DrumsMain");
        assert_eq!(r0_model.active_pattern, 5);
        assert!((r0_model.volume - 0.92).abs() < 1e-4);

        let trk0 = imported.track(r0, t0);
        assert_eq!(trk0.name, "Kick909");
        assert_eq!(trk0.sample_id.as_deref(), Some("samples/kick_909.wav"));
        assert!((trk0.volume - 0.88).abs() < 1e-4);
        assert!((trk0.pan - (-0.25)).abs() < 1e-4);
        assert!((trk0.send_a - 0.35).abs() < 1e-4);
        assert!((trk0.send_b - 0.15).abs() < 1e-4);
        assert_eq!(trk0.choke_group, 2);
        assert_eq!(trk0.output_route, OutputRoute::Out34);
        assert_eq!(
            trk0.fx_slots[0].descriptor,
            Some(FxDescriptorId::STOCK_FILTER)
        );
        assert!((trk0.fx_slots[0].params[0] - 0.625).abs() < 1e-3);
        // v3-only StudioEq (FX2) and FX3 omitted cleanly on stock export.
        assert!(trk0.fx_slots[1].is_empty());
        assert!(trk0.fx_slots[2].is_empty());

        // Polymeter len=12 mapped to stock 16; stock len=32 preserved exactly.
        assert_eq!(imported.track(r0, t3).pattern_length, 16);
        assert_eq!(imported.track(r1, t1).pattern_length, 32);
        // CLAP slot on R1·T0 was omitted on stock export.
        assert!(imported.track(r1, t0).fx_slots[0].is_empty());
    }
}

// ---------------------------------------------------------------------------
// 2. Pioneer `.prj` Adversarial `> 64 MiB` Inflate Cap, Traversal, Symlink & StageLock
// ---------------------------------------------------------------------------

#[test]
fn m3_pioneer_prj_rejects_over_64_mib_inflate_cap_traversal_symlinks_and_stage_lock() {
    assert_eq!(PRJ_MAX_INFLATE_BYTES, 64 * 1024 * 1024);

    // (a) Single sparse project.prj > 64 MiB -> InflateCapExceeded immediately without allocating 64 MiB!
    let over_single = TempDirGuard::new("over_64m_single");
    assert!(fs::create_dir_all(over_single.path()).is_ok());
    let big_prj = over_single.path().join("project.prj");
    let created = File::create(&big_prj);
    assert!(created.is_ok());
    if let Ok(file) = created {
        assert!(file.set_len((PRJ_MAX_INFLATE_BYTES + 4_096) as u64).is_ok());
    }
    let res_single = import_pioneer_prj(over_single.path());
    assert!(
        matches!(
            res_single,
            Err(PrjError::InflateCapExceeded {
                limit,
                actual,
            }) if limit == PRJ_MAX_INFLATE_BYTES && actual > PRJ_MAX_INFLATE_BYTES
        ),
        "expected InflateCapExceeded for >64 MiB project.prj, got {res_single:?}"
    );

    // (b) Multi-file payload where project.prj is tiny and valid, but scene_01.scn pushes cumulative
    //     bytes > 64 MiB -> InflateCapExceeded!
    let over_multi = TempDirGuard::new("over_64m_multi");
    assert!(fs::create_dir_all(over_multi.path()).is_ok());
    assert!(fs::write(
        over_multi.path().join("project.prj"),
        format!("{PRJ_HEADER_MAGIC}\nname=ValidHeader\nbpm_x100=12000\n")
    )
    .is_ok());
    let big_scn = over_multi.path().join("scene_01.scn");
    let created_scn = File::create(&big_scn);
    assert!(created_scn.is_ok());
    if let Ok(file) = created_scn {
        assert!(file.set_len(PRJ_MAX_INFLATE_BYTES as u64).is_ok());
    }
    let res_multi = import_pioneer_prj(over_multi.path());
    assert!(
        matches!(
            res_multi,
            Err(PrjError::InflateCapExceeded {
                limit,
                actual,
            }) if limit == PRJ_MAX_INFLATE_BYTES && actual > PRJ_MAX_INFLATE_BYTES
        ),
        "expected cumulative InflateCapExceeded across project.prj + scene_01.scn, got {res_multi:?}"
    );

    // (c) Bounded streaming multi-file cap via import_pioneer_prj_with_limit (non-sparse data).
    let small_multi = TempDirGuard::new("small_multi_cap");
    assert!(fs::create_dir_all(small_multi.path()).is_ok());
    assert!(fs::write(
        small_multi.path().join("project.prj"),
        format!("{PRJ_HEADER_MAGIC}\nname=SmallCap\n")
    )
    .is_ok());
    assert!(fs::write(
        small_multi.path().join("scene_01.scn"),
        format!("{SCN_HEADER_MAGIC}\n#{}\n", "X".repeat(600))
    )
    .is_ok());
    assert!(matches!(
        import_pioneer_prj_with_limit(small_multi.path(), 512),
        Err(PrjError::InflateCapExceeded { limit: 512, .. })
    ));

    // (d) Path traversal (`..`, `/dev/*`, `/proc/*`, `/sys/*`) rejected cleanly!
    for bad in [
        "../outside.prj",
        "subdir/../../etc/passwd",
        "/dev/mmcblk0",
        "/dev/watchdog",
        "/proc/self/cmdline",
        "/sys/class/backlight",
    ] {
        assert_eq!(
            import_pioneer_prj(Path::new(bad)).err(),
            Some(PrjError::PathTraversal),
            "expected PathTraversal for {bad}"
        );
    }

    // (e) In-file sample path traversal rejected!
    let bad_sample_dir = TempDirGuard::new("bad_sample_traversal");
    assert!(fs::create_dir_all(bad_sample_dir.path()).is_ok());
    assert!(fs::write(
        bad_sample_dir.path().join("project.prj"),
        format!("{PRJ_HEADER_MAGIC}\nname=SafePrj\n")
    )
    .is_ok());
    assert!(fs::write(
        bad_sample_dir.path().join("scene_01.scn"),
        format!("{SCN_HEADER_MAGIC}\ntrack.01.sample=../../../etc/passwd\n")
    )
    .is_ok());
    assert_eq!(
        import_pioneer_prj(bad_sample_dir.path()).err(),
        Some(PrjError::PathTraversal)
    );

    // (f) Symlink rejection (symlinked root dir, symlinked project.prj, symlinked scene_01.scn,
    //     and symlink inside samples/).
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;

        let real_dir = TempDirGuard::new("symlink_real");
        let base_model = AppModel::new();
        assert!(export_pioneer_prj(&base_model, real_dir.path()).is_ok());

        let sym_root = TempDirGuard::new("symlink_root");
        assert!(symlink(real_dir.path(), sym_root.path()).is_ok());
        assert_eq!(
            import_pioneer_prj(sym_root.path()).err(),
            Some(PrjError::PathTraversal)
        );
        assert_eq!(
            export_pioneer_prj(&base_model, sym_root.path()).err(),
            Some(PrjError::PathTraversal)
        );

        let sym_scn_dir = TempDirGuard::new("symlink_scn");
        assert!(fs::create_dir_all(sym_scn_dir.path()).is_ok());
        assert!(fs::write(
            sym_scn_dir.path().join("project.prj"),
            format!("{PRJ_HEADER_MAGIC}\nname=SymScn\n")
        )
        .is_ok());
        assert!(symlink(
            real_dir.path().join("scene_01.scn"),
            sym_scn_dir.path().join("scene_01.scn")
        )
        .is_ok());
        assert_eq!(
            import_pioneer_prj(sym_scn_dir.path()).err(),
            Some(PrjError::PathTraversal)
        );

        let sym_samples_dir = TempDirGuard::new("symlink_samples");
        assert!(fs::create_dir_all(sym_samples_dir.path().join("samples")).is_ok());
        assert!(fs::write(
            sym_samples_dir.path().join("project.prj"),
            format!("{PRJ_HEADER_MAGIC}\nname=SymSamples\n")
        )
        .is_ok());
        assert!(symlink(
            real_dir.path().join("project.prj"),
            sym_samples_dir.path().join("samples").join("escape.wav")
        )
        .is_ok());
        assert_eq!(
            import_pioneer_prj(sym_samples_dir.path()).err(),
            Some(PrjError::PathTraversal)
        );
    }

    // (g) StageLockActive blocks both export_pioneer_prj and import_pioneer_prj_into!
    let stage_dir = TempDirGuard::new("stage_lock");
    let mut seed_model = AppModel::new();
    seed_model.dispatch(Command::SetProjectName("UnlockedExport".to_owned()));
    assert!(export_pioneer_prj(&seed_model, stage_dir.path()).is_ok());

    let mut locked_model = AppModel::new();
    locked_model.dispatch(Command::SetProjectName("LiveShow".to_owned()));
    locked_model.dispatch(Command::SetStageLock(true));
    assert!(locked_model.pro_dj_link().stage_lock);

    let blocked_out = TempDirGuard::new("stage_lock_blocked_out");
    assert_eq!(
        export_pioneer_prj(&locked_model, blocked_out.path()),
        Err(PrjError::StageLockActive)
    );
    assert_eq!(
        import_pioneer_prj_into(&mut locked_model, stage_dir.path()),
        Err(PrjError::StageLockActive)
    );
    // Live model remained completely untouched.
    assert_eq!(locked_model.project_name(), "LiveShow");
    assert_eq!(locked_model.launch_mode(), LaunchMode::Concurrent);

    // Unlocking STAGE_LOCK allows import_pioneer_prj_into cleanly.
    locked_model.dispatch(Command::SetStageLock(false));
    assert_eq!(
        import_pioneer_prj_into(&mut locked_model, stage_dir.path()),
        Ok(())
    );
    assert_eq!(locked_model.project_name(), "UnlockedExport");
    assert_eq!(locked_model.launch_mode(), LaunchMode::Exclusive);
    assert!(locked_model.prophet6().pin133_locked_zero);
}

// ---------------------------------------------------------------------------
// 3. `StorageLease` Fail-Closed FSM (`TM-V3-07`, `ZERO-FLASH`)
// ---------------------------------------------------------------------------

#[test]
fn m3_storage_lease_fail_closed_fsm_forbidden_devices_mnt_detach_wal_stage_lock_and_fault() {
    let mut lease = StorageLease::new();
    assert_eq!(lease.phase(), StorageLeasePhase::LiveMounted);
    assert!(lease.phase().is_live());
    assert!(!lease.phase().is_safe_to_remove());
    assert!(!lease.phase().is_usb_exported());
    assert!(!lease.phase().is_faulted());
    assert_eq!(lease.transition_count(), 0);
    assert!(lease.exported_target().is_none());

    // Skip transitions from LiveMounted are rejected.
    assert_eq!(
        lease.mark_synced(),
        Err(StorageLeaseError::InvalidTransition {
            from: StorageLeasePhase::LiveMounted,
            to: StorageLeasePhase::Synced,
        })
    );
    assert_eq!(
        lease.unmount(StorageUnmountFlags::clean()),
        Err(StorageLeaseError::InvalidTransition {
            from: StorageLeasePhase::LiveMounted,
            to: StorageLeasePhase::Unmounted,
        })
    );
    assert_eq!(
        lease.export_usb("/dev/mmcblk0p1"),
        Err(StorageLeaseError::InvalidTransition {
            from: StorageLeasePhase::LiveMounted,
            to: StorageLeasePhase::UsbExported,
        })
    );

    // stage_lock == true blocks begin_quiesce.
    lease.set_stage_lock(true);
    assert!(lease.stage_lock());
    assert_eq!(
        lease.begin_quiesce(),
        Err(StorageLeaseError::StageLockActive)
    );
    assert_eq!(lease.phase(), StorageLeasePhase::LiveMounted);
    lease.set_stage_lock(false);

    // Step 1: LiveMounted -> Quiescing
    assert_eq!(lease.begin_quiesce(), Ok(()));
    assert_eq!(lease.phase(), StorageLeasePhase::Quiescing);
    assert_eq!(lease.transition_count(), 1);

    // Step 2: Quiescing -> Synced
    assert_eq!(lease.mark_synced(), Ok(()));
    assert_eq!(lease.phase(), StorageLeasePhase::Synced);
    assert_eq!(lease.transition_count(), 2);

    // MNT_DETACH lazy unmount MUST return Err(StorageLeaseError::ForbiddenMntDetach)!
    assert_eq!(
        lease.unmount(StorageUnmountFlags {
            force_detach_mnt_detach: true,
        }),
        Err(StorageLeaseError::ForbiddenMntDetach)
    );
    assert_eq!(lease.phase(), StorageLeasePhase::Synced);

    // stage_lock == true blocks clean unmount.
    lease.set_stage_lock(true);
    assert_eq!(
        lease.unmount(StorageUnmountFlags::clean()),
        Err(StorageLeaseError::StageLockActive)
    );
    assert_eq!(lease.phase(), StorageLeasePhase::Synced);
    lease.set_stage_lock(false);

    // Step 3: Synced -> Unmounted
    assert_eq!(lease.unmount(StorageUnmountFlags::clean()), Ok(()));
    assert_eq!(lease.phase(), StorageLeasePhase::Unmounted);
    assert!(lease.phase().is_safe_to_remove());
    assert_eq!(lease.transition_count(), 3);

    // wal_in_flight == true MUST return Err(StorageLeaseError::WalInFlight)!
    assert_eq!(
        lease.request_usb_export("/dev/mmcblk0p1", true),
        Err(StorageLeaseError::WalInFlight)
    );
    assert_eq!(lease.phase(), StorageLeasePhase::Unmounted);

    // stage_lock == true MUST return Err(StorageLeaseError::StageLockActive)!
    lease.set_stage_lock(true);
    assert_eq!(
        lease.request_usb_export("/dev/mmcblk0p1", false),
        Err(StorageLeaseError::StageLockActive)
    );
    assert_eq!(
        lease.export_usb("/dev/mmcblk0p1"),
        Err(StorageLeaseError::StageLockActive)
    );
    assert_eq!(lease.phase(), StorageLeasePhase::Unmounted);
    lease.set_stage_lock(false);

    // Every forbidden raw flash/block/memory/watchdog/traversal path MUST be rejected with ForbiddenRawDevice!
    let forbidden_devices = [
        "/dev/mmcblk0",
        "/dev/mmcblk0boot0",
        "/dev/mmcblk0boot1",
        "/dev/mmcblk0rpmb",
        "/dev/mtd0",
        "/dev/mtdblock0",
        "/dev/ubi0",
        "/dev/mem",
        "/dev/watchdog",
        "../etc/passwd",
        "/dev/kmem",
        "/dev/sda",
        "/dev/mmcblk0p0",
        "/dev/subucom_spi0.0",
        "/dev/ttymxc1",
        "/dev/spidev0.1",
        "/dev/gpiochip4",
    ];
    for dev in forbidden_devices {
        assert!(
            !is_safe_partition_device_path(dev),
            "is_safe_partition_device_path wrongly accepted {dev}"
        );
        assert_eq!(
            StorageExportTarget::validate(dev),
            Err(StorageLeaseError::ForbiddenRawDevice),
            "StorageExportTarget::validate did not reject {dev}"
        );
        assert_eq!(
            lease.request_usb_export(dev, false),
            Err(StorageLeaseError::ForbiddenRawDevice),
            "request_usb_export did not reject {dev}"
        );
        assert_eq!(
            lease.export_usb(dev),
            Err(StorageLeaseError::ForbiddenRawDevice),
            "export_usb did not reject {dev}"
        );
    }
    assert_eq!(lease.phase(), StorageLeasePhase::Unmounted);

    // Valid data partition paths accepted.
    assert!(is_safe_partition_device_path("/dev/mmcblk0p1"));
    assert!(is_safe_partition_device_path("/dev/sda1"));

    // Step 4: Unmounted -> UsbExported
    let exported = lease.export_usb("/dev/mmcblk0p1");
    assert!(exported.is_ok());
    if let Ok(target) = exported {
        assert_eq!(target.device_path(), "/dev/mmcblk0p1");
    }
    assert_eq!(lease.phase(), StorageLeasePhase::UsbExported);
    assert!(lease.phase().is_usb_exported());
    assert_eq!(
        lease
            .exported_target()
            .map(StorageExportTarget::device_path),
        Some("/dev/mmcblk0p1")
    );
    assert_eq!(lease.transition_count(), 4);

    // Host still configured blocks begin_reclaim.
    lease.set_host_configured(true);
    assert!(lease.host_configured());
    assert_eq!(
        lease.begin_reclaim(),
        Err(StorageLeaseError::HostStillConfigured)
    );
    assert_eq!(lease.phase(), StorageLeasePhase::UsbExported);
    lease.set_host_configured(false);

    // Step 5: UsbExported -> Reclaiming
    assert_eq!(lease.begin_reclaim(), Ok(()));
    assert_eq!(lease.phase(), StorageLeasePhase::Reclaiming);
    assert_eq!(lease.transition_count(), 5);

    // Step 6: Reclaiming -> LiveMounted
    assert_eq!(lease.complete_remount(), Ok(()));
    assert_eq!(lease.phase(), StorageLeasePhase::LiveMounted);
    assert!(lease.phase().is_live());
    assert!(lease.exported_target().is_none());
    assert_eq!(lease.transition_count(), 6);

    // fail_closed() -> Faulted blocks ALL operations until recover_from_fault()!
    lease.fail_closed("FAT32 umount2 EBUSY");
    assert_eq!(lease.phase(), StorageLeasePhase::Faulted);
    assert!(lease.phase().is_faulted());
    assert_eq!(lease.fault_reason(), Some("FAT32 umount2 EBUSY"));
    assert_eq!(lease.begin_quiesce(), Err(StorageLeaseError::FaultedState));
    assert_eq!(lease.mark_synced(), Err(StorageLeaseError::FaultedState));
    assert_eq!(
        lease.unmount(StorageUnmountFlags::clean()),
        Err(StorageLeaseError::FaultedState)
    );
    assert_eq!(
        lease.request_usb_export("/dev/mmcblk0p1", false),
        Err(StorageLeaseError::FaultedState)
    );
    assert_eq!(
        lease.export_usb("/dev/mmcblk0p1"),
        Err(StorageLeaseError::FaultedState)
    );
    assert_eq!(lease.begin_reclaim(), Err(StorageLeaseError::FaultedState));
    assert_eq!(
        lease.complete_remount(),
        Err(StorageLeaseError::FaultedState)
    );
    assert_eq!(lease.cancel_quiesce(), Err(StorageLeaseError::FaultedState));

    // Explicit recover_from_fault() returns cleanly to LiveMounted and re-enables lifecycle!
    assert_eq!(lease.recover_from_fault(), Ok(()));
    assert_eq!(lease.phase(), StorageLeasePhase::LiveMounted);
    assert!(lease.fault_reason().is_none());
    assert_eq!(
        lease.recover_from_fault(),
        Err(StorageLeaseError::InvalidTransition {
            from: StorageLeasePhase::LiveMounted,
            to: StorageLeasePhase::LiveMounted,
        })
    );
    assert_eq!(lease.begin_quiesce(), Ok(()));
    assert_eq!(lease.cancel_quiesce(), Ok(()));
    assert_eq!(lease.phase(), StorageLeasePhase::LiveMounted);

    // AppModel Command-level StorageLease + stage_lock integration check.
    let mut model = AppModel::new();
    model.dispatch(Command::SetStageLock(true));
    assert_eq!(
        model.try_dispatch(Command::StorageLeaseBegin),
        Err(ModelError::StageLockActive)
    );
    assert_eq!(
        model.storage_lease().phase(),
        StorageLeasePhase::LiveMounted
    );
    model.dispatch(Command::SetStageLock(false));
    assert_eq!(model.try_dispatch(Command::StorageLeaseBegin), Ok(()));
    assert_eq!(model.storage_lease().phase(), StorageLeasePhase::Quiescing);
    model.dispatch(Command::StorageLeaseAdvance);
    assert_eq!(model.storage_lease().phase(), StorageLeasePhase::Synced);
    model.dispatch(Command::StorageLeaseAdvance);
    assert_eq!(model.storage_lease().phase(), StorageLeasePhase::Unmounted);
    model.dispatch(Command::StorageLeaseAdvance);
    assert_eq!(
        model.storage_lease().phase(),
        StorageLeasePhase::UsbExported
    );
    model.dispatch(Command::StorageLeaseReturnLive);
    assert_eq!(
        model.storage_lease().phase(),
        StorageLeasePhase::LiveMounted
    );
}

// ---------------------------------------------------------------------------
// 4. `Prophet6CalState` & `Command::RecordProphet6Calibration` (`RED-01`, `ERR-11`)
// ---------------------------------------------------------------------------

#[test]
fn m3_prophet6_calibration_accepts_negative_inverted_corr_and_rejects_positive_or_nan() {
    let mut model = AppModel::new();
    assert!(model.prophet6().pin133_locked_zero);
    assert!(!model.prophet6().calibration.calibrated);
    assert_eq!(
        model.prophet6().calibration.measured_lag_samples,
        DEFAULT_PROPHET6_LAG_SAMPLES
    );
    assert_eq!(model.prophet6().calibration.last_run_epoch, 0);

    model.dispatch(Command::Prophet6Claim(Prophet6Owner::Master));
    assert_eq!(model.prophet6().owner, Prophet6Owner::Master);

    // 1. Valid negative inverted correlation (-0.95) at canonical 36-sample lag -> ACCEPTED!
    model.dispatch(Command::RecordProphet6Calibration {
        lag_samples: 36,
        signed_corr: -0.95,
        polarity_ok: true,
    });
    let cal_ok = model.prophet6().calibration;
    assert!(cal_ok.calibrated);
    assert!(cal_ok.inverted_polarity_ok);
    assert_eq!(cal_ok.measured_lag_samples, 36);
    assert!((cal_ok.signed_correlation - (-0.95)).abs() < 1e-6);
    assert_eq!(cal_ok.last_run_epoch, 1);
    assert!(model.prophet6().pin133_locked_zero);
    assert_eq!(model.snapshot().prophet6.calibration, cal_ok);
    assert_eq!(
        model.snapshot().toast.as_deref(),
        Some("PROPHET-6 CAL OK (36 SMP)")
    );

    // 2. Positive correlation (+0.95) MUST be rejected even when polarity_ok=true (no abs()!).
    model.dispatch(Command::RecordProphet6Calibration {
        lag_samples: 36,
        signed_corr: 0.95,
        polarity_ok: true,
    });
    let cal_pos = model.prophet6().calibration;
    assert!(!cal_pos.calibrated);
    assert!(!cal_pos.inverted_polarity_ok);
    assert_eq!(cal_pos.measured_lag_samples, 36);
    assert!((cal_pos.signed_correlation - 0.95).abs() < 1e-6);
    assert_eq!(cal_pos.last_run_epoch, 2);
    assert!(model.prophet6().pin133_locked_zero);
    assert_eq!(
        model.snapshot().toast.as_deref(),
        Some("PROPHET-6 CAL POLARITY FAULT")
    );

    // 3. NaN correlation MUST sanitize to 0.0 and fail closed!
    model.dispatch(Command::RecordProphet6Calibration {
        lag_samples: 36,
        signed_corr: f32::NAN,
        polarity_ok: true,
    });
    let cal_nan = model.prophet6().calibration;
    assert!(!cal_nan.calibrated);
    assert!(!cal_nan.inverted_polarity_ok);
    assert_eq!(cal_nan.signed_correlation, 0.0);
    assert_eq!(cal_nan.last_run_epoch, 3);
    assert!(model.prophet6().pin133_locked_zero);

    // 4. Direct Prophet6CalState edge cases: +Inf, -Inf, zero, polarity_ok=false, lag clamp.
    let mut direct = Prophet6CalState::new();
    direct.record(36, f32::INFINITY, true);
    assert!(!direct.calibrated);
    assert!(!direct.inverted_polarity_ok);
    assert_eq!(direct.signed_correlation, 0.0);

    direct.record(36, f32::NEG_INFINITY, true);
    assert!(!direct.calibrated);
    assert!(!direct.inverted_polarity_ok);
    assert_eq!(direct.signed_correlation, 0.0);

    direct.record(36, 0.0, true);
    assert!(!direct.calibrated);
    assert!(!direct.inverted_polarity_ok);

    direct.record(36, -0.95, false);
    assert!(!direct.calibrated);
    assert!(!direct.inverted_polarity_ok);

    direct.record(10_000, -1.75, true);
    assert!(direct.calibrated);
    assert!(direct.inverted_polarity_ok);
    assert_eq!(direct.measured_lag_samples, MAX_PROPHET6_LAG_SAMPLES);
    assert!((direct.signed_correlation - (-1.0)).abs() < 1e-6);
}
