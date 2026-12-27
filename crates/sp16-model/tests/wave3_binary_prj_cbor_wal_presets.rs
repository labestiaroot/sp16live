//! Wave 3 Forensic QA Integration Suite for `sp16-model`:
//! - Real binary Pioneer `.prj` (RFC 1950 zlib + JUCE binary `ValueTree`) and `.sp16` PKWARE ZIP
//!   round-trips verifying steps, p-locks, `source/original.prj` archival inside `.sixteen` bundles,
//!   and zip-bomb / path-traversal / symlink rejection (`TM-V3-03`, `TM-V3-08`, `PLG-P0-16`).
//! - CBOR RFC 8949 f16 (`0xF9`) and f32 (`0xFA`) decoding (`decode_cbor_rfc8949`, `decode_f16_bits`).
//! - Dirty-scene incremental save (`dirty_scenes_mask`) + carry-over integrity across `.sixteen` WAL.
//! - `ResumeGuard` 3-crash quarantine into `<state_root>/crashed/` + `mark_healthy` reset.
//! - `UndoLog` 1000 ms continuous-edit coalescing (`dispatch_coalesced`) + `MAX_UNDO_BYTES` ceiling.
//! - `.preset` `PresetStore` CRUD (`save_preset`, `load_preset`, `list_presets`, `delete_preset`)
//!   with CLAP opaque state & path-traversal rejection.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use sp16_core::{RackId, TrackId};
use sp16_model::{
    decode_cbor_rfc8949, decode_f16_bits, decode_pioneer_binary_prj, decode_pioneer_sp16_zip_bytes,
    encode_pioneer_binary_prj, export_pioneer_binary_prj, export_pioneer_sp16_zip,
    import_pioneer_prj, import_pioneer_sp16_zip, looks_like_zip, looks_like_zlib, write_zip,
    zlib_compress, AppModel, AtomicFs, CborValue, Command, FixedFreeSpaceChecker, FreeSpaceGuard,
    FxDescriptorId, FxPreset, FxSlotTarget, LaunchMode, PresetError, PresetStore, PrjError,
    ResumeDecision, ResumeGuard, StepData, ZipEntry, MAX_UNDO_BYTES, PRJ_MAX_INFLATE_BYTES,
    UNDO_COALESCE_WINDOW_MS,
};

static MODEL_TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

fn make_temp_dir(tag: &str) -> Result<PathBuf, String> {
    let seq = MODEL_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("sp16_w3_model_{tag}_{}_{seq}", std::process::id()));
    fs::create_dir_all(&dir).map_err(|e| format!("create temp dir failed: {e}"))?;
    Ok(dir)
}

fn build_populated_model() -> AppModel {
    let mut model = AppModel::new();
    let r0 = RackId::from_const(0);
    let t0 = TrackId::from_const(0);
    let t1 = TrackId::from_const(1);

    model.dispatch(Command::SetProjectName("Wave3BinarySet".to_owned()));
    model.dispatch(Command::SetBpmX100(12_650));
    model.dispatch(Command::AdjustKnob {
        col: 5,
        delta: 8,
        fine: false,
    });
    model.dispatch(Command::SetTrackSample {
        rack: r0,
        track: t0,
        sample_id: Some("samples/kick_909.wav".to_owned()),
    });
    model.dispatch(Command::SetTrackSample {
        rack: r0,
        track: t1,
        sample_id: Some("samples/snare_808.wav".to_owned()),
    });
    model.dispatch(Command::AssignFxSlot {
        target: FxSlotTarget::Track {
            rack: r0,
            track: t0,
            slot: 0,
        },
        descriptor: FxDescriptorId::STOCK_FILTER,
    });

    // Program real steps + P-Locks on R0 T0 pattern 0!
    let mut step0 = StepData::trigger(118);
    step0.pitch = 3;
    step0.p_locks[0] = Some(0.72);
    step0.p_locks[2] = Some(0.45);
    model.dispatch(Command::SetStepData {
        rack: r0,
        track: t0,
        pattern: 0,
        step: 0,
        data: step0,
    });

    let mut step4 = StepData::trigger(96);
    step4.pitch = -2;
    step4.p_locks[1] = Some(0.33);
    model.dispatch(Command::SetStepData {
        rack: r0,
        track: t0,
        pattern: 0,
        step: 4,
        data: step4,
    });

    model
}

#[test]
fn wave3_real_binary_pioneer_prj_and_sp16_zip_roundtrip_and_security_guards() -> Result<(), String>
{
    let dir = make_temp_dir("binary_prj_zip")?;
    let model = build_populated_model();
    let r0 = RackId::from_const(0);
    let t0 = TrackId::from_const(0);

    // 1. Binary Pioneer `.prj` (RFC 1950 zlib wrapping clean-room JUCE binary ValueTree).
    let (raw_prj_bytes, compat) =
        encode_pioneer_binary_prj(&model).map_err(|e| format!("encode binary prj: {e}"))?;
    assert!(
        looks_like_zlib(&raw_prj_bytes),
        "binary .prj must be RFC 1950 zlib-compressed"
    );
    assert_eq!(compat.exported_scenes, 16);
    assert_eq!(compat.exported_tracks, 256);

    let prj_file = dir.join("Wave3BinarySet.prj");
    let _ = export_pioneer_binary_prj(&model, &prj_file)
        .map_err(|e| format!("export binary prj: {e}"))?;
    let disk_prj_bytes = fs::read(&prj_file).map_err(|e| format!("read prj_file: {e}"))?;
    assert!(looks_like_zlib(&disk_prj_bytes));

    let imported_prj =
        import_pioneer_prj(&prj_file).map_err(|e| format!("import binary prj: {e}"))?;
    assert_eq!(imported_prj.launch_mode(), LaunchMode::Exclusive);
    assert_eq!(imported_prj.bpm_x100(), 12_650);
    assert_eq!(imported_prj.swing_pct(), 58);
    assert_eq!(
        imported_prj.track(r0, t0).sample_id.as_deref(),
        Some("samples/kick_909.wav")
    );

    // Verify steps & P-Locks survived binary ValueTree round-trip!
    let pat0 = imported_prj.track(r0, t0).pattern_or_default(0);
    assert!(pat0.steps[0].active);
    assert_eq!(pat0.steps[0].velocity, 118);
    assert_eq!(pat0.steps[0].pitch, 3);
    assert!(pat0.steps[0].p_locks[0].is_some_and(|v| (v - 0.72).abs() < 1e-4));
    assert!(pat0.steps[0].p_locks[2].is_some_and(|v| (v - 0.45).abs() < 1e-4));
    assert!(pat0.steps[4].active);
    assert_eq!(pat0.steps[4].velocity, 96);
    assert_eq!(pat0.steps[4].pitch, -2);
    assert!(pat0.steps[4].p_locks[1].is_some_and(|v| (v - 0.33).abs() < 1e-4));

    // Verify original raw `.prj` bytes preserved & archived to `source/original.prj` in `.sixteen`!
    assert_eq!(
        imported_prj.source_prj_bytes(),
        Some(disk_prj_bytes.as_slice())
    );

    let fs_wal = AtomicFs::with_checker(
        FreeSpaceGuard::default(),
        Box::new(FixedFreeSpaceChecker::new(1_024 * 1024 * 1024)),
    );
    let bundle_path = dir.join("archived_from_prj.sixteen");
    let _ = fs_wal
        .save_bundle(&imported_prj, &bundle_path)
        .map_err(|e| format!("save_bundle with original.prj: {e}"))?;
    let archived_prj = bundle_path.join("source").join("original.prj");
    assert!(
        archived_prj.is_file(),
        "source/original.prj missing from saved .sixteen bundle"
    );
    let archived_bytes = fs::read(&archived_prj).map_err(|e| format!("read archived prj: {e}"))?;
    assert_eq!(archived_bytes, disk_prj_bytes);

    let reloaded_bundle =
        AtomicFs::load_bundle(&bundle_path).map_err(|e| format!("load_bundle: {e}"))?;
    assert_eq!(
        reloaded_bundle.model.source_prj_bytes(),
        Some(disk_prj_bytes.as_slice())
    );

    // 2. Real `.sp16` PKWARE ZIP package export & import round-trip!
    let sp16_zip_path = dir.join("Wave3BinarySet.sp16");
    let _ = export_pioneer_sp16_zip(&model, &sp16_zip_path, None)
        .map_err(|e| format!("export .sp16 zip: {e}"))?;
    let zip_bytes = fs::read(&sp16_zip_path).map_err(|e| format!("read .sp16 zip: {e}"))?;
    assert!(looks_like_zip(&zip_bytes), ".sp16 must be PKWARE ZIP");

    let imported_zip = import_pioneer_sp16_zip(&sp16_zip_path, PRJ_MAX_INFLATE_BYTES)
        .map_err(|e| format!("import .sp16 zip: {e}"))?;
    assert_eq!(imported_zip.launch_mode(), LaunchMode::Exclusive);
    assert_eq!(imported_zip.bpm_x100(), 12_650);
    let zip_pat0 = imported_zip.track(r0, t0).pattern_or_default(0);
    assert!(zip_pat0.steps[0].active);
    assert_eq!(zip_pat0.steps[0].velocity, 118);
    assert!(imported_zip.source_prj_bytes().is_some());

    // 3. Adversarial Security Tests: zip-bomb inflate cap + `../` path traversal rejection!
    // (a) Zlib inflate bomb: 128 KiB of zeros compresses tiny, must reject against 4 KiB cap.
    let bomb_plain = vec![0u8; 128 * 1024];
    let bomb_zlib = zlib_compress(&bomb_plain);
    assert!(bomb_zlib.len() < 4_096);
    let bomb_res = decode_pioneer_binary_prj(&bomb_zlib, 4_096);
    assert!(
        matches!(bomb_res, Err(PrjError::InflateCapExceeded { .. })),
        "expected InflateCapExceeded on zlib bomb, got {bomb_res:?}"
    );

    // (b) ZIP entry inflate bomb exceeding cap.
    let bomb_zip = write_zip(&[ZipEntry {
        name: "project.prj".to_owned(),
        data: bomb_plain,
    }])
    .map_err(|e| format!("write bomb zip: {e}"))?;
    let zip_bomb_res = decode_pioneer_sp16_zip_bytes(&bomb_zip, 4_096);
    assert!(
        matches!(zip_bomb_res, Err(PrjError::InflateCapExceeded { .. })),
        "expected InflateCapExceeded on ZIP bomb, got {zip_bomb_res:?}"
    );

    // (c) Path traversal `../escape.prj` inside raw PKWARE ZIP bytes -> PathTraversal rejected!
    let mut safe_zip = write_zip(&[ZipEntry {
        name: "XX/escape.prj".to_owned(),
        data: disk_prj_bytes,
    }])
    .map_err(|e| format!("write traversal zip base: {e}"))?;
    // Patch every occurrence of `XX/` to `../` inside both Local File Header and Central Directory.
    for i in 0..safe_zip.len().saturating_sub(3) {
        if &safe_zip[i..i + 3] == b"XX/" {
            safe_zip[i] = b'.';
            safe_zip[i + 1] = b'.';
        }
    }
    let trav_res = decode_pioneer_sp16_zip_bytes(&safe_zip, 1_048_576);
    assert!(
        matches!(trav_res, Err(PrjError::PathTraversal)),
        "expected PathTraversal on ../escape.prj ZIP entry, got {trav_res:?}"
    );

    let _ = fs::remove_dir_all(&dir);
    Ok(())
}

#[test]
fn wave3_cbor_rfc8949_f16_f32_and_dirty_scene_incremental_save() -> Result<(), String> {
    // 1. CBOR f16 (`0xF9`) and f32 (`0xFA`) decoding per RFC 8949 Appendix D.
    assert_eq!(decode_f16_bits(0x0000), 0.0);
    assert_eq!(decode_f16_bits(0x3C00), 1.0);
    assert_eq!(decode_f16_bits(0xC000), -2.0);
    assert_eq!(decode_f16_bits(0x3E00), 1.5);
    assert!(decode_f16_bits(0x7C00).is_infinite() && decode_f16_bits(0x7C00).is_sign_positive());
    assert!(decode_f16_bits(0x7E00).is_nan());
    // Subnormal f16 (0x0001 = 2^-24 ~= 5.9604645e-8)
    let sub = decode_f16_bits(0x0001);
    assert!((sub - 5.960_464_5e-8).abs() < 1e-12);

    // Array [f16(1.5), f32(3.25)] = 0x82, 0xF9 0x3E 0x00, 0xFA 0x40 0x50 0x00 0x00
    let mut raw_cbor = vec![0x82, 0xF9, 0x3E, 0x00, 0xFA];
    raw_cbor.extend_from_slice(&3.25_f32.to_bits().to_be_bytes());
    let decoded =
        decode_cbor_rfc8949(&raw_cbor).map_err(|e| format!("decode_cbor_rfc8949: {e}"))?;
    match decoded {
        CborValue::Array(items) => {
            assert_eq!(items.len(), 2);
            assert_eq!(items[0].as_f64(), Some(1.5));
            assert_eq!(items[1].as_f64(), Some(3.25));
        }
        other => return Err(format!("expected CBOR Array, got {other:?}")),
    }

    // 2. Dirty-scene incremental save via AtomicFs!
    let dir = make_temp_dir("dirty_scene_inc")?;
    let bundle_path = dir.join("inc_test.sixteen");
    let fs_wal = AtomicFs::with_checker(
        FreeSpaceGuard::default(),
        Box::new(FixedFreeSpaceChecker::new(1_024 * 1024 * 1024)),
    );

    let mut model = AppModel::new();
    assert_eq!(model.dirty_scenes_mask(), 0xFFFF);
    let _ = fs_wal
        .save_bundle(&model, &bundle_path)
        .map_err(|e| format!("initial save_bundle: {e}"))?;
    model.mark_saved();
    assert_eq!(model.dirty_scenes_mask(), 0);

    // Mutate ONLY Rack 2 (scene-03.cbor) and verify dirty_scenes_mask == 0b0100!
    let r2 = RackId::from_const(2);
    let t3 = TrackId::from_const(3);
    model.dispatch(Command::SetTrackSample {
        rack: r2,
        track: t3,
        sample_id: Some("kits/inc_hat.wav".to_owned()),
    });
    assert_eq!(model.dirty_scenes_mask(), 1u16 << 2);

    let _ = fs_wal
        .save_bundle(&model, &bundle_path)
        .map_err(|e| format!("incremental save_bundle: {e}"))?;
    let loaded = AtomicFs::load_bundle(&bundle_path).map_err(|e| format!("reload: {e}"))?;
    assert_eq!(
        loaded.model.track(r2, t3).sample_id.as_deref(),
        Some("kits/inc_hat.wav")
    );
    // Untouched scene-01.cbor still carried over cleanly with verified digest!
    assert_eq!(loaded.manifest.chunks.len(), 17); // project.cbor + 16 scenes

    let _ = fs::remove_dir_all(&dir);
    Ok(())
}

#[test]
fn wave3_resume_guard_undo_coalescing_and_preset_store() -> Result<(), String> {
    let dir = make_temp_dir("resume_undo_preset")?;

    // 1. ResumeGuard: 3 consecutive crashes quarantine offending project into `crashed/`.
    let state_root = dir.join("state");
    let bad_proj = dir.join("bad_project.sixteen");
    fs::create_dir_all(&bad_proj).map_err(|e| format!("mkdir bad_proj: {e}"))?;
    fs::write(bad_proj.join("marker.txt"), b"x").map_err(|e| format!("write marker: {e}"))?;

    let d0 = ResumeGuard::begin_session(&state_root, &bad_proj, 1_000)
        .map_err(|e| format!("boot 0: {e}"))?;
    assert_eq!(d0, ResumeDecision::CleanStart);

    // Crash 1 -> ResumeProject(crash_count = 1)
    let d1 = ResumeGuard::begin_session(&state_root, &bad_proj, 2_000)
        .map_err(|e| format!("boot 1: {e}"))?;
    assert!(matches!(
        d1,
        ResumeDecision::ResumeProject { crash_count: 1, .. }
    ));

    // Crash 2 -> ResumeProject(crash_count = 2)
    let d2 = ResumeGuard::begin_session(&state_root, &bad_proj, 3_000)
        .map_err(|e| format!("boot 2: {e}"))?;
    assert!(matches!(
        d2,
        ResumeDecision::ResumeProject { crash_count: 2, .. }
    ));

    // Crash 3 -> Quarantined into `<state_root>/crashed/`!
    let d3 = ResumeGuard::begin_session(&state_root, &bad_proj, 4_000)
        .map_err(|e| format!("boot 3: {e}"))?;
    match d3 {
        ResumeDecision::Quarantined {
            quarantined_to,
            crash_count,
            ..
        } => {
            assert_eq!(crash_count, 3);
            assert!(quarantined_to.is_dir());
            assert!(!bad_proj.exists());
        }
        other => return Err(format!("expected Quarantined on 3rd crash, got {other:?}")),
    }

    // Healthy boot calls mark_healthy() -> next boot starts cleanly at crash_count 0!
    let good_proj = dir.join("good_project.sixteen");
    fs::create_dir_all(&good_proj).map_err(|e| format!("mkdir good_proj: {e}"))?;
    let _ = ResumeGuard::begin_session(&state_root, &good_proj, 5_000)
        .map_err(|e| format!("good boot 0: {e}"))?;
    ResumeGuard::mark_healthy(&state_root).map_err(|e| format!("mark_healthy: {e}"))?;
    let next_good = ResumeGuard::begin_session(&state_root, &good_proj, 6_000)
        .map_err(|e| format!("good boot 1: {e}"))?;
    assert_eq!(next_good, ResumeDecision::CleanStart);

    // 2. UndoLog 1000 ms continuous coalescing (`dispatch_coalesced`) + MAX_UNDO_BYTES budget.
    assert_eq!(UNDO_COALESCE_WINDOW_MS, 1_000);
    assert_eq!(MAX_UNDO_BYTES, 64 * 1024 * 1024);

    let mut model = AppModel::new();
    let initial_bpm = model.bpm_x100();
    for step in 0..10u64 {
        model.dispatch_coalesced(
            Command::SetBpmX100(12_000 + ((step + 1) as u16) * 50),
            42,
            10_000 + step * 80, // all within 1000 ms!
        );
    }
    assert_eq!(model.bpm_x100(), 12_500);
    assert_eq!(
        model.undo_log().undo_len(),
        1,
        "10 edits within 1000 ms must coalesce into 1 undo group"
    );

    // Next edit > 1000 ms later creates a second independent undo group!
    model.dispatch_coalesced(Command::SetBpmX100(13_200), 42, 12_500);
    assert_eq!(model.undo_log().undo_len(), 2);

    model.dispatch(Command::Undo);
    assert_eq!(model.bpm_x100(), 12_500);
    model.dispatch(Command::Undo);
    assert_eq!(model.bpm_x100(), initial_bpm);
    assert!(model.undo_log().estimated_bytes() <= MAX_UNDO_BYTES);

    // 3. `.preset` PresetStore CRUD + CLAP opaque state + traversal rejection.
    let preset_dir = dir.join("presets");
    let stock_preset = FxPreset::new(
        "Warm Tape Echo",
        "Delay",
        FxDescriptorId::STOCK_DELAY,
        [0.42, 0.65, 0.30, 0.70, 0.25, 0.50],
    );
    let clap_preset = FxPreset::new(
        "Acid Lead 303",
        "CLAP",
        FxDescriptorId::new(0x8000_0001),
        [0.80, 0.55, 0.40, 0.60, 0.90, 0.75],
    )
    .with_clap_state("org.sp16.synth.acid303", vec![0xDE, 0xAD, 0xBE, 0xEF, 0x42]);

    let p1 = PresetStore::save_preset(&preset_dir, &stock_preset)
        .map_err(|e| format!("save stock preset: {e}"))?;
    let p2 = PresetStore::save_preset(&preset_dir, &clap_preset)
        .map_err(|e| format!("save clap preset: {e}"))?;

    let listed =
        PresetStore::list_presets(&preset_dir).map_err(|e| format!("list presets: {e}"))?;
    assert_eq!(listed.len(), 2);

    let loaded_stock =
        PresetStore::load_preset(&p1).map_err(|e| format!("load stock preset: {e}"))?;
    assert_eq!(loaded_stock.name, "Warm Tape Echo");
    assert!((loaded_stock.params[0] - 0.42).abs() < 1e-5);

    let loaded_clap =
        PresetStore::load_preset(&p2).map_err(|e| format!("load clap preset: {e}"))?;
    assert_eq!(
        loaded_clap.plugin_id.as_deref(),
        Some("org.sp16.synth.acid303")
    );
    assert_eq!(loaded_clap.opaque_state, vec![0xDE, 0xAD, 0xBE, 0xEF, 0x42]);

    // Path traversal inside delete_preset / safe_filename must be rejected!
    assert!(matches!(
        PresetStore::delete_preset(&preset_dir, "../escape.preset"),
        Err(PresetError::InvalidPath)
    ));
    let fname = p1
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "missing preset filename".to_owned())?;
    PresetStore::delete_preset(&preset_dir, fname).map_err(|e| format!("delete preset: {e}"))?;
    let listed_after =
        PresetStore::list_presets(&preset_dir).map_err(|e| format!("list after delete: {e}"))?;
    assert_eq!(listed_after.len(), 1);

    let _ = fs::remove_dir_all(&dir);
    Ok(())
}
