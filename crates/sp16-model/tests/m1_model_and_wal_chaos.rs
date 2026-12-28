//! Milestone M1 Forensic QA & Chaos Suite for `sp16-model` (+ `sp16-core` concurrency).
//!
//! Strictly executable, zero-mock, zero-unwrap/expect/panic verification of:
//! - `FxPickerSheet` (`INV-V3-08`, `WF-06`): independent `FX2`/`FX3` assignment across Racks 1..16
//!   without ever overwriting `FX1`, plus `SwapTrackFxSlots` + `UndoLog` undo/redo exact restore.
//! - Live Kit-Build `SampleBrowser` (`INV-V3-09`, `INV-V3-10`, `WF-04`): stays open across Pads 1..16
//!   and Racks 1..4 with exact per-cell sample binding.
//! - Chaos Domain 7 (`AtomicFs` 6-Phase `B.commit` WAL Power-Cut Matrix): full save/reload with
//!   CRC-32C + SHA-256 + `samples/` carry-over, ALL 5 `FaultHook` power cuts + torn-rename recovery,
//!   `B.orphan-*` preservation, `rack-01.cbor` `SchemaConflict`, 1-byte tamper detection, and
//!   `>= 256 MiB` `FreeSpaceGuard` refusal/acceptance.
//! - Chaos Domain 8 (`MemoryBudget` 16-thread concurrent saturation <= `832 MiB`, clean return to `0`).
//! - Chaos Domain 9 (`RtFocusWord` 16-thread concurrent store/epoch/load with zero torn states).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;

use sp16_core::{
    BudgetPool, FocusContext, MemoryBudget, PadMode, PatternId, RackId, RackLayer, RtFocusSnapshot,
    RtFocusWord, ScreenId, TrackId, APP_MAX_BYTES, MIB, RACK_COUNT, TRACK_COUNT,
};
use sp16_model::{
    AppModel, AtomicFs, BrowserEntry, BundleError, Command, FaultHook, FixedFreeSpaceChecker,
    FreeSpaceGuard, FxDescriptorId, FxSlotTarget, OutputRoute, PatternLaunchScope, RecoveryOutcome,
    EMMC_MIN_FREE_BYTES,
};

fn unique_temp_root(tag: &str) -> Result<PathBuf, String> {
    let dir = std::env::temp_dir().join(format!("sp16_m1_qa_{}_{}", std::process::id(), tag));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).map_err(|e| format!("create_dir_all({dir:?}) failed: {e}"))?;
    Ok(dir)
}

fn build_populated_project(name: &str, bpm_x100: u16) -> AppModel {
    let mut model = AppModel::new();
    model.dispatch(Command::SetProjectName(name.to_owned()));
    model.dispatch(Command::SetBpmX100(bpm_x100));
    model.dispatch(Command::SetPatternLaunchScope(PatternLaunchScope::Rack));

    let poly_lens: [u8; 8] = [5, 7, 12, 13, 16, 24, 32, 64];
    for r in 0..RACK_COUNT {
        let rack = RackId::clamped(r as u8);
        model.dispatch(Command::SetRackName {
            rack,
            name: format!("KIT_{:02}", r + 1),
        });
        model.dispatch(Command::RackVolume {
            rack,
            volume: 0.75 + (r as f32) * 0.05,
        });
        model.dispatch(Command::SetRackActivePattern {
            rack,
            pattern: (r as u8) % 16,
        });
        model.dispatch(Command::AssignFxSlot {
            target: FxSlotTarget::Rack { rack, slot: 1 },
            descriptor: FxDescriptorId::STOCK_CHORUS,
        });

        for t in 0..4u8 {
            let track = TrackId::clamped(t);
            model.dispatch(Command::SetTrackSample {
                rack,
                track,
                sample_id: Some(format!("samples/r{:02}_t{:02}.wav", r + 1, t + 1)),
            });
            model.dispatch(Command::SetTrackPatternLength {
                rack,
                track,
                len: poly_lens[(r + usize::from(t)) % poly_lens.len()],
            });
            model.dispatch(Command::TrackOutputRoute {
                rack,
                track,
                route: OutputRoute::ALL[(r + usize::from(t)) % OutputRoute::ALL.len()],
            });
            model.dispatch(Command::AssignFxSlot {
                target: FxSlotTarget::Track {
                    rack,
                    track,
                    slot: 0,
                },
                descriptor: FxDescriptorId::STOCK_FILTER,
            });
            model.dispatch(Command::AssignFxSlot {
                target: FxSlotTarget::Track {
                    rack,
                    track,
                    slot: 1,
                },
                descriptor: FxDescriptorId::STOCK_DELAY,
            });
            model.dispatch(Command::AssignFxSlot {
                target: FxSlotTarget::Track {
                    rack,
                    track,
                    slot: 2,
                },
                descriptor: FxDescriptorId::STOCK_REVERB,
            });
        }
    }

    model.dispatch(Command::AssignFxSlot {
        target: FxSlotTarget::SendA { slot: 0 },
        descriptor: FxDescriptorId::STOCK_DELAY,
    });
    model.dispatch(Command::AssignFxSlot {
        target: FxSlotTarget::Master { slot: 2 },
        descriptor: FxDescriptorId::STUDIO_LIMITER,
    });
    model
}

fn find_orphans(parent: &Path, bundle_name: &str) -> Result<Vec<PathBuf>, String> {
    let prefix = format!("{bundle_name}.B.orphan-");
    let mut found = Vec::new();
    let entries = fs::read_dir(parent).map_err(|e| format!("read_dir({parent:?}) failed: {e}"))?;
    for entry_res in entries {
        let entry = entry_res.map_err(|e| format!("dir entry error: {e}"))?;
        let fname = entry.file_name().to_string_lossy().into_owned();
        if fname.starts_with(&prefix) {
            found.push(entry.path());
        }
    }
    Ok(found)
}

#[test]
fn m1_fx_picker_independent_fx2_fx3_never_overwrites_fx1_and_swap_undo_redo() {
    let mut model = AppModel::new();

    // Across ALL 16 Racks, populate FX1 (slot 0), then open FxPickerSheet on FX2 (slot 1)
    // and FX3 (slot 2) and assign distinct FX; assert FX1 is NEVER touched.
    for r in 0..RACK_COUNT {
        let rack = RackId::clamped(r as u8);
        let track = TrackId::clamped((r % TRACK_COUNT) as u8);

        let t_fx1 = FxSlotTarget::Track {
            rack,
            track,
            slot: 0,
        };
        let t_fx2 = FxSlotTarget::Track {
            rack,
            track,
            slot: 1,
        };
        let t_fx3 = FxSlotTarget::Track {
            rack,
            track,
            slot: 2,
        };

        model.dispatch(Command::AssignFxSlot {
            target: t_fx1,
            descriptor: FxDescriptorId::STOCK_FILTER,
        });
        model.dispatch(Command::SetFxSlotParam {
            target: t_fx1,
            param_idx: 0,
            value: 0.25,
        });

        // Open FxPickerSheet strictly bound to FX2 (slot = 1)
        model.dispatch(Command::OpenFxPicker(t_fx2));
        assert!(model.fx_picker().open);
        assert_eq!(model.fx_picker().target, t_fx2);
        model.dispatch(Command::AssignFxFromPicker(FxDescriptorId::STOCK_DELAY));
        assert!(!model.fx_picker().open);

        // Open FxPickerSheet strictly bound to FX3 (slot = 2)
        model.dispatch(Command::OpenFxPicker(t_fx3));
        assert!(model.fx_picker().open);
        assert_eq!(model.fx_picker().target, t_fx3);
        model.dispatch(Command::AssignFxFromPicker(FxDescriptorId::STOCK_REVERB));
        assert!(!model.fx_picker().open);

        // Assert FX1 is 100% untouched while FX2 and FX3 hold their exact assigned descriptors.
        let trk = model.track(rack, track);
        assert_eq!(
            trk.fx_slots[0].descriptor,
            Some(FxDescriptorId::STOCK_FILTER)
        );
        assert!((trk.fx_slots[0].params[0] - 0.25).abs() < 1e-6);
        assert_eq!(
            trk.fx_slots[1].descriptor,
            Some(FxDescriptorId::STOCK_DELAY)
        );
        assert_eq!(
            trk.fx_slots[2].descriptor,
            Some(FxDescriptorId::STOCK_REVERB)
        );
    }

    // Exercise SwapTrackFxSlots + UndoLog undo/redo exact restoration (including bypass & params).
    let r3 = RackId::from_const(3);
    let t3 = TrackId::from_const(3);
    let fx2_target = FxSlotTarget::Track {
        rack: r3,
        track: t3,
        slot: 1,
    };
    let fx3_target = FxSlotTarget::Track {
        rack: r3,
        track: t3,
        slot: 2,
    };

    model.dispatch(Command::SetFxSlotBypass {
        target: fx2_target,
        bypassed: true,
    });
    model.dispatch(Command::SetFxSlotParam {
        target: fx2_target,
        param_idx: 2,
        value: 0.88,
    });
    model.dispatch(Command::SetFxSlotParam {
        target: fx3_target,
        param_idx: 4,
        value: 0.12,
    });

    let before_slots = model.track(r3, t3).fx_slots;
    model.dispatch(Command::SwapTrackFxSlots {
        rack: r3,
        track: t3,
        slot_a: 1,
        slot_b: 2,
    });
    let after_slots = model.track(r3, t3).fx_slots;

    assert_eq!(after_slots[0], before_slots[0]); // FX1 untouched
    assert_eq!(after_slots[1], before_slots[2]); // FX2 <- old FX3
    assert_eq!(after_slots[2], before_slots[1]); // FX3 <- old FX2
    assert!(after_slots[2].bypassed);
    assert!((after_slots[2].params[2] - 0.88).abs() < 1e-6);
    assert!((after_slots[1].params[4] - 0.12).abs() < 1e-6);

    // Undo restores exact pre-swap slot state.
    model.dispatch(Command::Undo);
    assert_eq!(model.track(r3, t3).fx_slots, before_slots);

    // Redo re-applies exact swapped slot state.
    model.dispatch(Command::Redo);
    assert_eq!(model.track(r3, t3).fx_slots, after_slots);
}

#[test]
fn m1_live_kit_build_sample_browser_stays_open_across_16_pads_and_4_racks() {
    let mut model = AppModel::new();
    let entries: Vec<BrowserEntry> = (0..16u8)
        .map(|i| {
            BrowserEntry::sample(
                format!("samples/kit_pad_{:02}.wav", i + 1),
                format!("KIT_PAD_{:02}.WAV", i + 1),
                250 + u32::from(i) * 10,
                44_100,
                2,
            )
        })
        .collect();
    model.dispatch(Command::SetBrowserEntries(entries));

    let r0 = RackId::from_const(0);
    let t0 = TrackId::from_const(0);
    model.dispatch(Command::OpenSampleBrowser {
        rack: r0,
        track: t0,
    });
    assert_eq!(model.active_screen(), ScreenId::SampleBrowser);

    // Load all 16 Pads across Racks 1..4 without closing SampleBrowser ONCE!
    for r in 0..4u8 {
        let rack = RackId::clamped(r);
        for p in 0..16u8 {
            let track = TrackId::clamped(p);
            let cursor = ((usize::from(r) * 3) + usize::from(p)) % 16;
            model.dispatch(Command::SelectBrowserSoundTarget { rack, track });
            model.dispatch(Command::SetBrowserCursor(cursor));
            model.dispatch(Command::BrowserLoadSelected);

            // INV-V3-09/10: SampleBrowser MUST remain open throughout live kit-build!
            assert_eq!(model.active_screen(), ScreenId::SampleBrowser);
            assert_eq!(model.sample_browser().target.rack, rack);
            assert_eq!(model.sample_browser().target.track, track);
        }
    }

    // Verify all 64 loaded cells hold their exact sample and Racks 5..16 remain clean.
    for r in 0..4u8 {
        let rack = RackId::clamped(r);
        for p in 0..16u8 {
            let track = TrackId::clamped(p);
            let cursor = ((usize::from(r) * 3) + usize::from(p)) % 16;
            let expected = format!("samples/kit_pad_{:02}.wav", cursor + 1);
            assert_eq!(
                model.track(rack, track).sample_id.as_deref(),
                Some(expected.as_str())
            );
        }
    }
    for r in 4..16u8 {
        let rack = RackId::clamped(r);
        for p in 0..16u8 {
            assert_eq!(model.track(rack, TrackId::clamped(p)).sample_id, None);
        }
    }
}

#[test]
fn m1_chaos_domain_7_atomic_fs_full_roundtrip_and_all_5_power_cut_fault_hooks() -> Result<(), String>
{
    let root = unique_temp_root("wal_matrix")?;
    let fs_ok = AtomicFs::with_checker(
        FreeSpaceGuard::default(),
        Box::new(FixedFreeSpaceChecker::new(512 * 1024 * 1024)),
    );

    // 1. Full populated bundle save + samples/ payload + reload + CRC-32C/SHA-256 verification.
    let bundle_rt = root.join("stage_set.sixteen");
    let v1 = build_populated_project("StageSet_V1", 12_400);
    let manifest_v1 = fs_ok
        .save_bundle(&v1, &bundle_rt)
        .map_err(|e| format!("save_bundle v1 failed: {e}"))?;
    assert_eq!(manifest_v1.chunks.len(), 1 + RACK_COUNT);

    // Place a real sample payload inside samples/ and verify carry_over preserves it across v2 save!
    let sample_file = bundle_rt.join("samples").join("kick_909.wav");
    let sample_payload = b"RIFF_SP16_LIVE_SAMPLE_PAYLOAD_BYTES_0123456789";
    fs::write(&sample_file, sample_payload).map_err(|e| format!("write sample failed: {e}"))?;

    let v2 = build_populated_project("StageSet_V2", 13_250);
    let manifest_v2 = fs_ok
        .save_bundle(&v2, &bundle_rt)
        .map_err(|e| format!("save_bundle v2 failed: {e}"))?;
    assert_ne!(manifest_v1.sha256_tree, manifest_v2.sha256_tree);

    let loaded = AtomicFs::load_bundle(&bundle_rt).map_err(|e| format!("load v2 failed: {e}"))?;
    assert_eq!(loaded.recovery.outcome, RecoveryOutcome::NoAction);
    assert_eq!(loaded.model.project_name(), "StageSet_V2");
    assert_eq!(loaded.model.bpm_x100(), 13_250);
    assert_eq!(
        loaded.model.pattern_launch_scope(),
        PatternLaunchScope::Rack
    );
    for r in 0..RACK_COUNT {
        let rack = RackId::clamped(r as u8);
        assert_eq!(loaded.model.rack(rack).name, v2.rack(rack).name);
        assert_eq!(
            loaded.model.rack(rack).active_pattern,
            v2.rack(rack).active_pattern
        );
        for t in 0..4u8 {
            let track = TrackId::clamped(t);
            assert_eq!(
                loaded.model.track(rack, track).pattern_length,
                v2.track(rack, track).pattern_length
            );
            assert_eq!(
                loaded.model.track(rack, track).fx_slots,
                v2.track(rack, track).fx_slots
            );
        }
    }
    let carried_sample =
        fs::read(&sample_file).map_err(|e| format!("carried sample missing: {e}"))?;
    assert_eq!(carried_sample.as_slice(), sample_payload);

    // 2. Inject ALL 5 FaultHook power-cut failures during v1 -> v2 overwrite!
    let fault_cases = [
        (
            "cut_p1",
            FaultHook::FailAfterPhase1Stage,
            "Committed_V1",
            11_800u16,
            true, // expects orphan preserved!
        ),
        (
            "cut_p2",
            FaultHook::FailAfterPhase2Sync,
            "Committed_V1",
            11_800u16,
            true, // expects orphan preserved!
        ),
        (
            "cut_p3",
            FaultHook::FailAfterPhase3CommitMarker,
            "Committed_V2",
            12_900u16,
            false, // post-B.commit rolls forward cleanly
        ),
        (
            "cut_p4",
            FaultHook::FailAfterPhase4RenameOld,
            "Committed_V2",
            12_900u16,
            false, // post-B.commit rolls forward cleanly
        ),
        (
            "cut_p5",
            FaultHook::FailAfterPhase5RenameNew,
            "Committed_V2",
            12_900u16,
            false, // post-B.commit cleans up cleanly
        ),
    ];

    for (tag, hook, expected_name, expected_bpm, expect_orphan) in fault_cases {
        let case_dir = root.join(tag);
        fs::create_dir_all(&case_dir).map_err(|e| format!("mkdir {tag}: {e}"))?;
        let bundle_name = "live.sixteen";
        let bundle_path = case_dir.join(bundle_name);

        let base_v1 = build_populated_project("Committed_V1", 11_800);
        let _ = fs_ok
            .save_bundle(&base_v1, &bundle_path)
            .map_err(|e| format!("{tag}: base save failed: {e}"))?;

        let next_v2 = build_populated_project("Committed_V2", 12_900);
        let res = fs_ok.save_bundle_with_fault(&next_v2, &bundle_path, hook);
        assert_eq!(res.err(), Some(BundleError::InjectedFault(hook)));

        // Run explicit pre-read recovery and verify outcome + orphan preservation.
        let rec =
            AtomicFs::recover(&bundle_path).map_err(|e| format!("{tag}: recover failed: {e}"))?;
        if expect_orphan {
            assert_eq!(rec.outcome, RecoveryOutcome::QuarantinedStaging);
            assert!(
                !rec.orphan_paths.is_empty(),
                "{tag}: pre-commit staging MUST be preserved as B.orphan-*"
            );
            let disk_orphans = find_orphans(&case_dir, bundle_name)?;
            assert!(
                !disk_orphans.is_empty(),
                "{tag}: B.orphan-* missing on disk"
            );
            for orphan in &rec.orphan_paths {
                assert!(
                    orphan.exists(),
                    "{tag}: orphan path does not exist: {orphan:?}"
                );
            }
        } else {
            assert!(
                matches!(
                    rec.outcome,
                    RecoveryOutcome::RolledForward | RecoveryOutcome::CleanedAfterCommit
                ),
                "{tag}: post-B.commit cut must roll forward, got {:?}",
                rec.outcome
            );
        }

        // Load recovered live bundle and assert zero corruption and exact version!
        let post = AtomicFs::load_bundle(&bundle_path)
            .map_err(|e| format!("{tag}: post-recovery load failed: {e}"))?;
        assert_eq!(post.model.project_name(), expected_name);
        assert_eq!(post.model.bpm_x100(), expected_bpm);
    }

    // 3. Schema Guard: injecting legacy rack-01.cbor -> BundleError::SchemaConflict.
    let schema_dir = root.join("schema_guard");
    fs::create_dir_all(&schema_dir).map_err(|e| format!("mkdir schema: {e}"))?;
    let schema_bundle = schema_dir.join("legacy.sixteen");
    let _ = fs_ok
        .save_bundle(&v1, &schema_bundle)
        .map_err(|e| format!("save schema bundle: {e}"))?;
    fs::write(schema_bundle.join("rack-01.cbor"), b"legacy-shadow")
        .map_err(|e| format!("write rack-01.cbor: {e}"))?;
    assert_eq!(
        AtomicFs::load_bundle(&schema_bundle).err(),
        Some(BundleError::SchemaConflict("rack-01.cbor".to_owned()))
    );

    // 4. Tamper Detection: flipping 1 byte in scene-01.cbor -> BundleError::ChecksumMismatch.
    let tamper_dir = root.join("tamper_guard");
    fs::create_dir_all(&tamper_dir).map_err(|e| format!("mkdir tamper: {e}"))?;
    let tamper_bundle = tamper_dir.join("tamper.sixteen");
    let _ = fs_ok
        .save_bundle(&v1, &tamper_bundle)
        .map_err(|e| format!("save tamper bundle: {e}"))?;
    let scene01 = tamper_bundle.join("scene-01.cbor");
    let mut raw = fs::read(&scene01).map_err(|e| format!("read scene-01.cbor: {e}"))?;
    assert!(!raw.is_empty());
    let mid = raw.len() / 2;
    raw[mid] ^= 0x01; // Flip single bit!
    fs::write(&scene01, &raw).map_err(|e| format!("write tampered scene-01.cbor: {e}"))?;
    assert_eq!(
        AtomicFs::load_bundle(&tamper_bundle).err(),
        Some(BundleError::ChecksumMismatch {
            path: "scene-01.cbor".to_owned(),
        })
    );

    // 5. Free-Space Guard (>= 256 MiB): 200 MiB refuses pre-write; 300 MiB succeeds!
    let space_dir = root.join("space_guard");
    fs::create_dir_all(&space_dir).map_err(|e| format!("mkdir space: {e}"))?;
    let low_bundle = space_dir.join("low.sixteen");
    let fs_low = AtomicFs::with_checker(
        FreeSpaceGuard::default(),
        Box::new(FixedFreeSpaceChecker::new(200 * 1024 * 1024)),
    );
    let low_err = fs_low.save_bundle(&v1, &low_bundle);
    assert!(
        matches!(
            low_err,
            Err(BundleError::InsufficientSpace { available, required })
            if available == 200 * 1024 * 1024 && required >= EMMC_MIN_FREE_BYTES
        ),
        "expected InsufficientSpace for 200 MiB, got {low_err:?}"
    );
    assert!(
        !low_bundle.exists(),
        "low-space refusal must abort strictly before creating bundle directory"
    );

    let fs_300 = AtomicFs::with_checker(
        FreeSpaceGuard::default(),
        Box::new(FixedFreeSpaceChecker::new(300 * 1024 * 1024)),
    );
    let _ = fs_300
        .save_bundle(&v1, &low_bundle)
        .map_err(|e| format!("300 MiB save unexpectedly failed: {e}"))?;
    assert!(low_bundle.exists());

    let _ = fs::remove_dir_all(&root);
    Ok(())
}

#[test]
fn m1_chaos_domain_8_memory_budget_16_thread_saturation_never_exceeds_832_mib() -> Result<(), String>
{
    let budget = Arc::new(MemoryBudget::new());
    let violation = Arc::new(AtomicBool::new(false));
    let max_observed = Arc::new(AtomicUsize::new(0));
    let successful_allocs = Arc::new(AtomicUsize::new(0));

    let pools = [
        BudgetPool::SamplePool,
        BudgetPool::Clap,
        BudgetPool::Undo,
        BudgetPool::Fx,
        BudgetPool::Import,
        BudgetPool::Ui,
        BudgetPool::Core,
    ];

    let mut handles = Vec::with_capacity(16);
    for tid in 0..16usize {
        let b = Arc::clone(&budget);
        let viol = Arc::clone(&violation);
        let peak = Arc::clone(&max_observed);
        let ok_cnt = Arc::clone(&successful_allocs);

        handles.push(thread::spawn(move || {
            let mut held = Vec::with_capacity(16);
            for iter in 0..600usize {
                let pool = pools[(tid + iter) % pools.len()];
                let chunk_mib = ((tid + iter) % 16) + 1;
                let req = chunk_mib * MIB;

                if let Ok(guard) = b.try_reserve(pool, req) {
                    ok_cnt.fetch_add(1, Ordering::Relaxed);
                    let total = b.total_used();
                    let pool_u = b.used(pool);
                    if total > APP_MAX_BYTES || pool_u > pool.ceiling_bytes() {
                        viol.store(true, Ordering::Release);
                    }
                    let _ = peak.fetch_max(total, Ordering::AcqRel);
                    held.push(guard);
                }

                // Periodically release guards to create intense concurrent churn near the ceiling.
                if held.len() >= 8 || iter % 5 == 0 {
                    if let Some(g) = held.pop() {
                        drop(g);
                    }
                }
            }
            held.clear();
        }));
    }

    for h in handles {
        h.join()
            .map_err(|_| "MemoryBudget worker thread panicked".to_owned())?;
    }

    assert!(!violation.load(Ordering::Acquire));
    assert!(max_observed.load(Ordering::Acquire) <= APP_MAX_BYTES);
    assert!(successful_allocs.load(Ordering::Acquire) > 1_000);
    assert_eq!(budget.total_used(), 0);
    for pool in pools {
        assert_eq!(budget.used(pool), 0);
    }
    Ok(())
}

#[test]
fn m1_chaos_domain_9_rt_focus_word_16_thread_atomic_concurrency_zero_torn_states(
) -> Result<(), String> {
    let word = Arc::new(RtFocusWord::new(RtFocusSnapshot {
        pads_silent: true,
        ..RtFocusSnapshot::default()
    }));
    let torn_detected = Arc::new(AtomicBool::new(false));
    let loads_completed = Arc::new(AtomicUsize::new(0));

    let mut handles = Vec::with_capacity(16);

    // 8 writer threads publishing only coherent invariants:
    // rack == track (0..=15), pad_mode == PadMode::from_bits(rack & 7),
    // rack_layer == RackLayer::from_bits(rack & 3), pads_captured == (rack % 2 == 1),
    // pads_silent == (rack % 3 == 0). Any torn half-word read immediately violates coherence!
    for wid in 0..8usize {
        let w = Arc::clone(&word);
        handles.push(thread::spawn(move || {
            for step in 0..4_000usize {
                let code = ((wid * 3 + step) % 16) as u8;
                let rack = RackId::clamped(code);
                let track = TrackId::clamped(code);
                let ctx = FocusContext {
                    focused_rack: rack,
                    selected_track: track,
                    selected_pattern: PatternId::clamped(code),
                    selected_fx_slot: sp16_core::FxSlotTarget::Track {
                        rack,
                        track,
                        slot: sp16_core::FxSlotId::ZERO,
                    },
                    pad_mode: PadMode::from_bits(code & 0x07),
                    rack_layer: RackLayer::from_bits(code & 0x03),
                    pads_captured: (code & 1) != 0,
                    pads_silent: (code % 3) == 0,
                    epoch: 0,
                };
                if step % 2 == 0 {
                    let _ = w.publish_next_epoch(&ctx);
                } else {
                    w.store(&ctx);
                }
            }
        }));
    }

    // 8 reader threads hammering atomic load() and asserting 100% invariant coherence.
    for _ in 0..8usize {
        let w = Arc::clone(&word);
        let torn = Arc::clone(&torn_detected);
        let cnt = Arc::clone(&loads_completed);
        handles.push(thread::spawn(move || {
            for _ in 0..8_000usize {
                let snap = w.load();
                let r = snap.focused_rack.get();
                let t = snap.selected_track.get();
                let coherent = r < 16
                    && t < 16
                    && r == t
                    && snap.pad_mode == PadMode::from_bits(r & 0x07)
                    && snap.rack_layer == RackLayer::from_bits(r & 0x03)
                    && snap.pads_captured == ((r & 1) != 0)
                    && snap.pads_silent == ((r % 3) == 0);
                if !coherent {
                    torn.store(true, Ordering::Release);
                }
                cnt.fetch_add(1, Ordering::Relaxed);
            }
        }));
    }

    for h in handles {
        h.join()
            .map_err(|_| "RtFocusWord worker thread panicked".to_owned())?;
    }

    assert!(!torn_detected.load(Ordering::Acquire));
    assert_eq!(loads_completed.load(Ordering::Acquire), 8 * 8_000);
    Ok(())
}
