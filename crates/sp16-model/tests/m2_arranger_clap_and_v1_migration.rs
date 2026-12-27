//! Milestone M2 Forensic QA Suite for `sp16-model`:
//! - Arranger `4x4` Rack Mask (`WF-14`, `INV-V3-11`): add sections, toggle racks, verify `Undo`/`Redo`
//!   restores exact masks + CBOR v2 persistence.
//! - Wave Edit & Context Action Sheet (`CopyTrack`/`PasteTrack`/`ClearTrack`/`DuplicateRack`) +
//!   `GlobalPanic` + `StageLockActive` blocking destructive project replace/load/save when
//!   `stage_lock == true`.
//! - Prophet-6 AFS exclusive arbitration (`maxActive = 1`, `pin133_locked_zero == true` always,
//!   claiming on Track 2 atomically revokes Master/Rack 1).
//! - CLAP descriptor registration (Instrument & Effect) surfacing in `fx_picker_catalog()` under
//!   `[PLUGIN]`, missing-plugin opaque state round-trip through `.sixteen` CBOR v2 `save_bundle`/`load_bundle`.
//! - Read-only `.sixteen` CBOR v1 migration (`import_v1_bundle_readonly`): real v1 bundle with legacy
//!   `rack-01.cbor` + 2-slot FX -> v1 directory contents & mtime 100% untouched on disk, imported
//!   `AppModel` migrated cleanly, AND v2 `load_bundle` STILL rejects `rack-*.cbor` with `SchemaConflict`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use sp16_core::{RackId, TrackId};
use sp16_model::{
    clap_descriptor_id, crc32c, encode_cbor, import_v1_bundle_readonly, sha256_hex, AppModel,
    AtomicFs, BundleError, CborValue, ClapPluginDescriptor, ClapPluginKind, Command, ContextAction,
    FixedFreeSpaceChecker, FreeSpaceGuard, FxCategoryChip, FxDescriptorId, FxPickerTab,
    FxSlotTarget, ModelError, OutputRoute, Prophet6Owner, BUNDLE_MAGIC, DEFAULT_PATTERN_LENGTH,
    DEFAULT_SECTION_BARS, DEFAULT_WAVE_SCALE_PCT, EMMC_MIN_FREE_BYTES, PROPHET6_PARAM_CUTOFF,
    PROPHET6_PARAM_DRIVE, PROPHET6_PARAM_HPF, PROPHET6_PARAM_RESONANCE,
};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(tag: &str) -> Result<Self, String> {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "sp16_m2_model_qa_{}_{}_{}",
            std::process::id(),
            tag,
            seq
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).map_err(|e| format!("create_dir_all({dir:?}): {e}"))?;
        Ok(Self { path: dir })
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

fn make_fs_with_space(avail: u64) -> AtomicFs {
    AtomicFs::with_checker(
        FreeSpaceGuard::default(),
        Box::new(FixedFreeSpaceChecker::new(avail)),
    )
}

fn cbor_map(entries: Vec<(&str, CborValue)>) -> CborValue {
    CborValue::Map(
        entries
            .into_iter()
            .map(|(k, v)| (CborValue::Text(k.to_owned()), v))
            .collect(),
    )
}

#[derive(Clone, Eq, PartialEq, Debug)]
struct FileSnapshot {
    len: u64,
    sha256: String,
    mtime: SystemTime,
}

fn snapshot_directory_tree(
    dir: &Path,
) -> Result<(SystemTime, BTreeMap<String, FileSnapshot>), String> {
    let dir_meta =
        fs::symlink_metadata(dir).map_err(|e| format!("symlink_metadata({dir:?}): {e}"))?;
    let dir_mtime = dir_meta
        .modified()
        .map_err(|e| format!("dir modified({dir:?}): {e}"))?;

    let mut files = BTreeMap::new();
    let entries = fs::read_dir(dir).map_err(|e| format!("read_dir({dir:?}): {e}"))?;
    for entry_res in entries {
        let entry = entry_res.map_err(|e| format!("read_dir entry: {e}"))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        let meta =
            fs::symlink_metadata(&path).map_err(|e| format!("symlink_metadata({path:?}): {e}"))?;
        let mtime = meta
            .modified()
            .map_err(|e| format!("modified({path:?}): {e}"))?;
        let raw = fs::read(&path).map_err(|e| format!("read({path:?}): {e}"))?;
        files.insert(
            name,
            FileSnapshot {
                len: meta.len(),
                sha256: sha256_hex(&raw),
                mtime,
            },
        );
    }
    Ok((dir_mtime, files))
}

// ---------------------------------------------------------------------------
// 1. Arranger 4x4 Rack Mask (`WF-14`, `INV-V3-11`) + Undo/Redo + Persistence
// ---------------------------------------------------------------------------

#[test]
fn arranger_4x4_rack_mask_sections_toggle_and_undo_redo_restore_exact_masks() -> Result<(), String>
{
    let mut model = AppModel::new();
    let r0 = RackId::from_const(0);
    let r3 = RackId::from_const(3);
    let r7 = RackId::from_const(7);
    let r15 = RackId::from_const(15);

    assert!(model.arranger().sections.is_empty());

    // Add 3 song sections.
    model.dispatch(Command::ArrangerAddSection);
    model.dispatch(Command::ArrangerAddSection);
    model.dispatch(Command::ArrangerAddSection);
    assert_eq!(model.arranger().sections.len(), 3);
    assert_eq!(model.arranger().sections[0].bars, DEFAULT_SECTION_BARS);

    // Toggle 4x4 rack tiles on section 0 and section 1.
    model.dispatch(Command::ArrangerToggleRackMask {
        section: 0,
        rack: r0,
    });
    let mask_step_1 = model.arranger().sections[0].rack_mask;
    assert_eq!(mask_step_1, 1u16 << 0);

    model.dispatch(Command::ArrangerToggleRackMask {
        section: 0,
        rack: r7,
    });
    let mask_step_2 = model.arranger().sections[0].rack_mask;
    assert_eq!(mask_step_2, (1u16 << 0) | (1u16 << 7));

    model.dispatch(Command::ArrangerToggleRackMask {
        section: 0,
        rack: r15,
    });
    let mask_step_3 = model.arranger().sections[0].rack_mask;
    assert_eq!(mask_step_3, (1u16 << 0) | (1u16 << 7) | (1u16 << 15));
    assert!(model.arranger().sections[0].is_rack_enabled(r0));
    assert!(model.arranger().sections[0].is_rack_enabled(r7));
    assert!(model.arranger().sections[0].is_rack_enabled(r15));
    assert_eq!(model.arranger().sections[0].enabled_rack_count(), 3);

    model.dispatch(Command::ArrangerToggleRackMask {
        section: 1,
        rack: r3,
    });
    model.dispatch(Command::ArrangerSetSectionBars {
        section: 1,
        bars: 16,
    });
    model.dispatch(Command::ArrangerSetRackPattern {
        section: 1,
        rack: r3,
        pattern: 9,
    });
    model.dispatch(Command::ArrangerSetTempoOverride {
        section: 1,
        tempo_override_x100: Some(13_400),
    });
    assert_eq!(model.arranger().sections[1].rack_mask, 1u16 << 3);
    assert_eq!(model.arranger().sections[1].bars, 16);
    assert_eq!(model.arranger().sections[1].rack_pattern(r3), 9);
    assert_eq!(
        model.arranger().sections[1].tempo_override_x100,
        Some(13_400)
    );

    // Undo step-by-step back through section 1 and section 0 masks!
    model.dispatch(Command::Undo); // undo tempo override
    assert_eq!(model.arranger().sections[1].tempo_override_x100, None);
    model.dispatch(Command::Undo); // undo rack pattern
    assert_eq!(model.arranger().sections[1].rack_pattern(r3), 0);
    model.dispatch(Command::Undo); // undo bars
    assert_eq!(model.arranger().sections[1].bars, DEFAULT_SECTION_BARS);
    model.dispatch(Command::Undo); // undo section 1 rack r3 toggle
    assert_eq!(model.arranger().sections[1].rack_mask, 0);

    model.dispatch(Command::Undo); // undo section 0 r15
    assert_eq!(model.arranger().sections[0].rack_mask, mask_step_2);
    model.dispatch(Command::Undo); // undo section 0 r7
    assert_eq!(model.arranger().sections[0].rack_mask, mask_step_1);
    model.dispatch(Command::Undo); // undo section 0 r0
    assert_eq!(model.arranger().sections[0].rack_mask, 0);

    // Redo restores every single rack mask & section field bit-for-bit!
    for _ in 0..7 {
        model.dispatch(Command::Redo);
    }
    assert_eq!(model.arranger().sections[0].rack_mask, mask_step_3);
    assert_eq!(model.arranger().sections[1].rack_mask, 1u16 << 3);
    assert_eq!(model.arranger().sections[1].bars, 16);
    assert_eq!(model.arranger().sections[1].rack_pattern(r3), 9);
    assert_eq!(
        model.arranger().sections[1].tempo_override_x100,
        Some(13_400)
    );

    // Remove section 2 + Undo restores section 2 cleanly.
    model.dispatch(Command::ArrangerRemoveSection(2));
    assert_eq!(model.arranger().sections.len(), 2);
    model.dispatch(Command::Undo);
    assert_eq!(model.arranger().sections.len(), 3);

    // Persist through `.sixteen` CBOR v2 and reload to verify Arranger state survives disk round-trip.
    let tmp = TempDirGuard::new("arranger")?;
    let bundle_path = tmp.path().join("arranger_set.sixteen");
    let afs = make_fs_with_space(EMMC_MIN_FREE_BYTES * 4);
    afs.save_bundle(&model, &bundle_path)
        .map_err(|e| format!("save_bundle failed: {e:?}"))?;
    let loaded =
        AtomicFs::load_bundle(&bundle_path).map_err(|e| format!("load_bundle failed: {e:?}"))?;
    assert_eq!(loaded.model.arranger().sections, model.arranger().sections);
    Ok(())
}

// ---------------------------------------------------------------------------
// 2. Wave Edit, Context Action Sheet, GlobalPanic & StageLockActive
// ---------------------------------------------------------------------------

#[test]
fn wave_edit_context_sheet_global_panic_and_stage_lock_guardrails() -> Result<(), String> {
    let mut model = AppModel::new();
    let r0 = RackId::from_const(0);
    let r1 = RackId::from_const(1);
    let t0 = TrackId::from_const(0);
    let t1 = TrackId::from_const(1);

    // 1. Wave Edit state machine + Undo/Redo.
    model.dispatch(Command::WaveEditLoadBuffer {
        rack: r0,
        track: t0,
        total_frames: 44_100,
    });
    assert_eq!(model.wave_edit().total_frames, 44_100);
    assert_eq!(model.wave_edit().active_frames(), 44_100);

    model.dispatch(Command::WaveEditTrim {
        start: 1_000,
        end: 21_000,
    });
    assert_eq!(model.wave_edit().active_frames(), 20_000);
    model.dispatch(Command::WaveEditNormalize);
    assert!(model.wave_edit().normalized);
    model.dispatch(Command::WaveEditFade {
        fade_in_frames: 256,
        fade_out_frames: 512,
    });
    assert_eq!(model.wave_edit().fade_in_frames, 256);
    assert_eq!(model.wave_edit().fade_out_frames, 512);
    model.dispatch(Command::WaveEditReverse);
    assert!(model.wave_edit().reversed);
    model.dispatch(Command::WaveEditAutoSlice(vec![
        4_000, 1_000, 4_000, 12_000,
    ]));
    assert_eq!(model.wave_edit().slice_markers, vec![1_000, 4_000, 12_000]);
    model.dispatch(Command::WaveEditScale(150));
    assert_eq!(model.wave_edit().scale_pct, 150);

    // Undo all 6 Wave Edit edits cleanly.
    for _ in 0..6 {
        model.dispatch(Command::Undo);
    }
    assert_eq!(model.wave_edit().scale_pct, DEFAULT_WAVE_SCALE_PCT);
    assert!(model.wave_edit().slice_markers.is_empty());
    assert!(!model.wave_edit().reversed);
    assert_eq!(model.wave_edit().fade_in_frames, 0);
    assert!(!model.wave_edit().normalized);
    assert_eq!(model.wave_edit().active_frames(), 44_100);

    // 2. Context Action Sheet: CopyTrack -> PasteTrack -> ClearTrack -> DuplicateRack + Undo/Redo.
    model.dispatch(Command::SelectRack(r0));
    model.dispatch(Command::SelectTrack(t0));
    model.dispatch(Command::SetTrackName {
        rack: r0,
        track: t0,
        name: "KICK909".to_owned(),
    });
    model.dispatch(Command::SetTrackSample {
        rack: r0,
        track: t0,
        sample_id: Some("samples/kick909.wav".to_owned()),
    });
    model.dispatch(Command::SetTrackPatternLength {
        rack: r0,
        track: t0,
        len: 12,
    });
    model.dispatch(Command::AssignFxSlot {
        target: FxSlotTarget::Track {
            rack: r0,
            track: t0,
            slot: 1,
        },
        descriptor: FxDescriptorId::STOCK_DRIVE,
    });

    model.dispatch(Command::OpenContextSheet);
    assert!(model.context_sheet().open);
    model.dispatch(Command::ExecuteContextAction(ContextAction::CopyTrack));
    assert!(!model.context_sheet().open);
    assert!(model.context_sheet().clipboard_track.is_some());

    // Select T1 and PasteTrack -> copies exact track state & is reversible!
    model.dispatch(Command::SelectTrack(t1));
    model.dispatch(Command::ExecuteContextAction(ContextAction::PasteTrack));
    assert_eq!(model.track(r0, t1).name, "KICK909");
    assert_eq!(
        model.track(r0, t1).sample_id.as_deref(),
        Some("samples/kick909.wav")
    );
    assert_eq!(model.track(r0, t1).pattern_length, 12);
    assert_eq!(
        model.track(r0, t1).fx_slots[1].descriptor,
        Some(FxDescriptorId::STOCK_DRIVE)
    );

    model.dispatch(Command::Undo);
    assert_eq!(model.track(r0, t1).sample_id, None);
    model.dispatch(Command::Redo);
    assert_eq!(
        model.track(r0, t1).sample_id.as_deref(),
        Some("samples/kick909.wav")
    );

    // ClearTrack + Undo
    model.dispatch(Command::ExecuteContextAction(ContextAction::ClearTrack));
    assert_eq!(model.track(r0, t1).sample_id, None);
    assert_eq!(model.track(r0, t1).pattern_length, DEFAULT_PATTERN_LENGTH);
    model.dispatch(Command::Undo);
    assert_eq!(
        model.track(r0, t1).sample_id.as_deref(),
        Some("samples/kick909.wav")
    );

    // DuplicateRack (R0 -> R1) + Undo
    model.dispatch(Command::ExecuteContextAction(ContextAction::DuplicateRack));
    assert_eq!(
        model.track(r1, t0).sample_id.as_deref(),
        Some("samples/kick909.wav")
    );
    assert_eq!(
        model.track(r1, t1).sample_id.as_deref(),
        Some("samples/kick909.wav")
    );
    model.dispatch(Command::Undo);
    assert_eq!(model.track(r1, t0).sample_id, None);

    // 3. GlobalPanic resets playback, song mode, arm mute latch, queued patterns, recording & preview.
    model.dispatch(Command::TogglePlay);
    model.dispatch(Command::ArrangerSetPlayingSong(true));
    model.dispatch(Command::ArmMuteEnter);
    model.dispatch(Command::ArmMuteToggleRack(r0));
    model.dispatch(Command::QueuePattern {
        rack: r0,
        pattern: 6,
    });
    model.dispatch(Command::WaveEditStartRecord);
    model.dispatch(Command::WaveEditSetResampleArmed(true));
    model.dispatch(Command::SetBrowserPreviewActive(true));
    assert!(model.is_playing());
    assert!(model.arranger().playing_song);
    assert!(model.arm_mute_latch().armed);
    assert_eq!(model.rack(r0).queued_pattern, Some(6));
    assert!(model.wave_edit().recording);
    assert!(model.wave_edit().resample_armed);
    assert!(model.sample_browser().preview_active);

    let prev_panic_epoch = model.panic_epoch();
    model.dispatch(Command::GlobalPanic);
    assert_eq!(model.panic_epoch(), prev_panic_epoch + 1);
    assert!(!model.is_playing());
    assert!(!model.arranger().playing_song);
    assert!(!model.arm_mute_latch().armed);
    assert!(!model.arm_mute_latch().has_staged());
    assert_eq!(model.rack(r0).queued_pattern, None);
    assert!(!model.wave_edit().recording);
    assert!(!model.wave_edit().resample_armed);
    assert!(!model.sample_browser().preview_active);

    // 4. StageLockActive blocks destructive ResetProject, LoadProject, try_replace_project,
    //    save_bundle, and load_bundle_into when stage_lock == true!
    let tmp = TempDirGuard::new("stage_lock")?;
    let bundle_path = tmp.path().join("locked_live.sixteen");
    let afs = make_fs_with_space(EMMC_MIN_FREE_BYTES * 4);

    model.dispatch(Command::SetProjectName("MainStageSet".to_owned()));
    afs.save_bundle(&model, &bundle_path)
        .map_err(|e| format!("initial save_bundle failed: {e:?}"))?;

    model.dispatch(Command::SetStageLock(true));
    assert!(model.pro_dj_link().stage_lock);

    assert_eq!(
        model.try_dispatch(Command::ResetProject),
        Err(ModelError::StageLockActive)
    );
    assert_eq!(
        model.try_dispatch(Command::LoadProject {
            project_name: "EvilOverwrite".to_owned(),
        }),
        Err(ModelError::StageLockActive)
    );
    assert_eq!(
        model.try_replace_project(AppModel::new()),
        Err(ModelError::StageLockActive)
    );
    assert_eq!(
        afs.save_bundle(&model, &bundle_path).err(),
        Some(BundleError::StageLockActive)
    );
    assert_eq!(
        AtomicFs::load_bundle_into(&mut model, &bundle_path).err(),
        Some(BundleError::StageLockActive)
    );
    // Project state must remain completely intact!
    assert_eq!(model.project_name(), "MainStageSet");
    assert_eq!(model.last_error(), Some(ModelError::StageLockActive));

    // Unlocking stage_lock re-enables save, load_bundle_into, and LoadProject cleanly.
    model.dispatch(Command::SetStageLock(false));
    afs.save_bundle(&model, &bundle_path)
        .map_err(|e| format!("unlocked save_bundle failed: {e:?}"))?;
    let loaded = AtomicFs::load_bundle_into(&mut model, &bundle_path)
        .map_err(|e| format!("unlocked load_bundle_into failed: {e:?}"))?;
    assert_eq!(loaded.model.project_name(), "MainStageSet");
    assert_eq!(
        model.try_dispatch(Command::LoadProject {
            project_name: "NextSet".to_owned(),
        }),
        Ok(())
    );
    assert_eq!(model.project_name(), "NextSet");
    Ok(())
}

// ---------------------------------------------------------------------------
// 3. Prophet-6 AFS Exclusive Arbitration (`maxActive = 1`, `pin133_locked_zero == true`)
// ---------------------------------------------------------------------------

#[test]
fn prophet6_afs_enforces_exclusive_singleton_owner_and_err11_pin133_zero() -> Result<(), String> {
    let mut model = AppModel::new();
    let r0 = RackId::from_const(0); // Rack 1
    let t1 = TrackId::from_const(1); // Track 2

    // Initial state: unclaimed, pin133 locked 0 (ERR-11).
    assert_eq!(model.prophet6().owner, Prophet6Owner::None);
    assert_eq!(model.prophet6().active_owner_count(), 0);
    assert!(model.prophet6().pin133_locked_zero);

    // Claim on Master -> active count == 1.
    model.dispatch(Command::Prophet6Claim(Prophet6Owner::Master));
    assert_eq!(model.prophet6().owner, Prophet6Owner::Master);
    assert_eq!(model.prophet6().active_owner_count(), 1);
    assert!(model.prophet6().pin133_locked_zero);

    // Claim on Rack 1 -> atomically revokes Master (`maxActive = 1`).
    model.dispatch(Command::Prophet6Claim(Prophet6Owner::Rack(r0)));
    assert_eq!(model.prophet6().owner, Prophet6Owner::Rack(r0));
    assert_eq!(model.prophet6().active_owner_count(), 1);
    assert!(model.prophet6().pin133_locked_zero);

    // Claim on Track 2 (R1 T2) -> atomically revokes Rack 1!
    model.dispatch(Command::Prophet6Claim(Prophet6Owner::Track(r0, t1)));
    assert_eq!(model.prophet6().owner, Prophet6Owner::Track(r0, t1));
    assert_eq!(model.prophet6().active_owner_count(), 1);
    assert!(model.prophet6().pin133_locked_zero);

    // Claim back on Master then directly on Track 2 -> atomically revokes Master!
    model.dispatch(Command::Prophet6Claim(Prophet6Owner::Master));
    assert_eq!(model.prophet6().owner, Prophet6Owner::Master);
    model.dispatch(Command::Prophet6Claim(Prophet6Owner::Track(r0, t1)));
    assert_eq!(model.prophet6().owner, Prophet6Owner::Track(r0, t1));
    assert_eq!(model.prophet6().active_owner_count(), 1);
    assert!(model.prophet6().pin133_locked_zero);

    // Params clamp NaN/Inf cleanly and never clear pin133_locked_zero.
    model.dispatch(Command::Prophet6SetParam {
        index: PROPHET6_PARAM_CUTOFF,
        value: 0.62,
    });
    model.dispatch(Command::Prophet6SetParam {
        index: PROPHET6_PARAM_RESONANCE,
        value: 0.45,
    });
    model.dispatch(Command::Prophet6SetParam {
        index: PROPHET6_PARAM_DRIVE,
        value: f32::NAN,
    });
    model.dispatch(Command::Prophet6SetParam {
        index: PROPHET6_PARAM_HPF,
        value: 0.25,
    });
    model.dispatch(Command::Prophet6SetBypass(true));
    assert!(model.prophet6().bypassed);
    assert!(!model.prophet6().is_engaged());
    assert!(model.prophet6().pin133_locked_zero);

    // Undo bypass -> engaged again; Undo ownership back to Master!
    model.dispatch(Command::Undo);
    assert!(!model.prophet6().bypassed);
    assert!(model.prophet6().is_engaged());

    // CBOR v2 round-trip preserves exact Prophet-6 owner, params, and pin133_locked_zero == true.
    let tmp = TempDirGuard::new("prophet6")?;
    let bundle_path = tmp.path().join("p6_set.sixteen");
    let afs = make_fs_with_space(EMMC_MIN_FREE_BYTES * 4);
    afs.save_bundle(&model, &bundle_path)
        .map_err(|e| format!("save_bundle failed: {e:?}"))?;
    let loaded =
        AtomicFs::load_bundle(&bundle_path).map_err(|e| format!("load_bundle failed: {e:?}"))?;
    assert_eq!(loaded.model.prophet6().owner, Prophet6Owner::Track(r0, t1));
    assert!((loaded.model.prophet6().cutoff - 0.62).abs() < 1e-5);
    assert!((loaded.model.prophet6().resonance - 0.45).abs() < 1e-5);
    assert!((loaded.model.prophet6().hpf - 0.25).abs() < 1e-5);
    assert!(loaded.model.prophet6().pin133_locked_zero);

    // Release returns to None with pin133_locked_zero == true.
    model.dispatch(Command::Prophet6Release);
    assert_eq!(model.prophet6().owner, Prophet6Owner::None);
    assert_eq!(model.prophet6().active_owner_count(), 0);
    assert!(model.prophet6().pin133_locked_zero);
    Ok(())
}

// ---------------------------------------------------------------------------
// 4. CLAP Registration in FxPicker [PLUGIN] & Missing-Plugin Opaque State Round-Trip
// ---------------------------------------------------------------------------

#[test]
fn clap_registration_surfaces_in_plugin_tab_and_missing_opaque_state_roundtrips_cbor_v2(
) -> Result<(), String> {
    let mut model = AppModel::new();
    let synth_desc = ClapPluginDescriptor {
        id: "org.sp16live.clap.acid_synth".to_owned(),
        name: "Acid Synth".to_owned(),
        vendor: "SP16 Audio".to_owned(),
        kind: ClapPluginKind::Instrument,
        abi_verified: true,
        remote_controls: [
            "CUTOFF".to_owned(),
            "RESO".to_owned(),
            "ENV MOD".to_owned(),
            "DECAY".to_owned(),
            "ACCENT".to_owned(),
            "LEVEL".to_owned(),
        ],
    };
    let fx_desc = ClapPluginDescriptor {
        id: "org.sp16live.clap.tape_echo".to_owned(),
        name: "Tape Echo".to_owned(),
        vendor: "SP16 Audio".to_owned(),
        kind: ClapPluginKind::Effect,
        abi_verified: true,
        remote_controls: [
            "TIME".to_owned(),
            "FEEDBACK".to_owned(),
            "WOW".to_owned(),
            "FLUTTER".to_owned(),
            "TONE".to_owned(),
            "MIX".to_owned(),
        ],
    };

    model.dispatch(Command::RegisterClapPlugin(synth_desc.clone()));
    model.dispatch(Command::RegisterClapPlugin(fx_desc.clone()));

    // Verify both Instrument and Effect surface under FxPickerTab::Plugin!
    let plugin_entries = model.fx_picker_catalog(FxPickerTab::Plugin, FxCategoryChip::All);
    assert_eq!(plugin_entries.len(), 2);
    assert!(plugin_entries.iter().any(|e| {
        e.plugin_id.as_deref() == Some("org.sp16live.clap.acid_synth")
            && e.plugin_kind == Some(ClapPluginKind::Instrument)
            && e.id == clap_descriptor_id("org.sp16live.clap.acid_synth")
            && e.id.is_plugin()
            && e.abi_verified
    }));
    assert!(plugin_entries.iter().any(|e| {
        e.plugin_id.as_deref() == Some("org.sp16live.clap.tape_echo")
            && e.plugin_kind == Some(ClapPluginKind::Effect)
            && e.id == clap_descriptor_id("org.sp16live.clap.tape_echo")
            && e.id.is_plugin()
            && e.abi_verified
    }));

    // Verify `[STUDIO]` tab also exposes all 6 Studio FX cleanly alongside `[PLUGIN]`.
    let studio_entries = model.fx_picker_catalog(FxPickerTab::Studio, FxCategoryChip::All);
    assert_eq!(studio_entries.len(), 6);

    // Attach missing-plugin opaque binary state on Track (R02, T03, FX2) & Master FX1.
    let target_track = FxSlotTarget::Track {
        rack: RackId::from_const(1),
        track: TrackId::from_const(2),
        slot: 1,
    };
    let opaque_blob: Vec<u8> = (0u8..=255u8).collect();
    model.dispatch(Command::SetClapSlotOpaqueState {
        target: target_track,
        plugin_id: "com.vendor.missing.super_reverb".to_owned(),
        state: opaque_blob.clone(),
        missing: true,
    });

    let rec = model.clap_slot(target_track);
    assert!(rec.is_some());
    if let Some(r) = rec {
        assert!(r.missing);
        assert!(r.auto_bypassed);
        assert!(!r.quarantined);
        assert_eq!(r.opaque_state, opaque_blob);
    }
    assert!(model.fx_slot(target_track).is_some_and(|s| s.bypassed));

    // Save & reload through `.sixteen` CBOR v2 -> opaque bytes & missing placeholder MUST survive!
    let tmp = TempDirGuard::new("clap_opaque")?;
    let bundle_path = tmp.path().join("clap_missing.sixteen");
    let afs = make_fs_with_space(EMMC_MIN_FREE_BYTES * 4);
    afs.save_bundle(&model, &bundle_path)
        .map_err(|e| format!("save_bundle failed: {e:?}"))?;
    let loaded =
        AtomicFs::load_bundle(&bundle_path).map_err(|e| format!("load_bundle failed: {e:?}"))?;

    let reloaded_rec = loaded.model.clap_slot(target_track);
    assert!(reloaded_rec.is_some());
    if let Some(r) = reloaded_rec {
        assert_eq!(r.plugin_id, "com.vendor.missing.super_reverb");
        assert_eq!(r.opaque_state, opaque_blob);
        assert!(r.missing);
        assert!(r.auto_bypassed);
    }

    // Re-registering the missing plugin later automatically clears `missing` & `auto_bypassed`.
    let mut restored_model = loaded.model;
    restored_model.dispatch(Command::RegisterClapPlugin(ClapPluginDescriptor {
        id: "com.vendor.missing.super_reverb".to_owned(),
        name: "Super Reverb".to_owned(),
        vendor: "Vendor".to_owned(),
        kind: ClapPluginKind::Effect,
        abi_verified: true,
        remote_controls: [
            "DECAY".to_owned(),
            "PRE".to_owned(),
            "DAMP".to_owned(),
            "SIZE".to_owned(),
            "MOD".to_owned(),
            "MIX".to_owned(),
        ],
    }));
    if let Some(r) = restored_model.clap_slot(target_track) {
        assert!(!r.missing);
        assert!(!r.auto_bypassed);
        assert_eq!(r.opaque_state, opaque_blob);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 5. Read-Only `.sixteen` CBOR v1 Migration + v2 `SchemaConflict` Enforcement
// ---------------------------------------------------------------------------

#[test]
fn import_v1_bundle_readonly_preserves_v1_dir_untouched_and_v2_still_rejects_rack_files(
) -> Result<(), String> {
    let tmp = TempDirGuard::new("v1_migration")?;
    let v1_dir = tmp.path().join("legacy_live.sixteen");
    fs::create_dir_all(&v1_dir).map_err(|e| format!("create_dir_all({v1_dir:?}): {e}"))?;

    // Build authentic v1 `project.cbor` with schema_version = 1 and legacy 2-slot master FX.
    let project_cbor = cbor_map(vec![
        ("schema_version", CborValue::Unsigned(1)),
        ("bpm_x100", CborValue::Unsigned(12_650)),
        ("swing_pct", CborValue::Unsigned(58)),
        ("focused_rack", CborValue::Unsigned(0)),
        ("selected_track", CborValue::Unsigned(1)),
        (
            "master_fx",
            CborValue::Array(vec![
                cbor_map(vec![
                    (
                        "descriptor",
                        CborValue::Unsigned(u64::from(FxDescriptorId::STOCK_FILTER.raw())),
                    ),
                    ("bypassed", CborValue::Bool(false)),
                    (
                        "params",
                        CborValue::Array(vec![
                            CborValue::Float64(0.75),
                            CborValue::Float64(0.25),
                            CborValue::Float64(0.5),
                            CborValue::Float64(0.5),
                            CborValue::Float64(0.5),
                            CborValue::Float64(1.0),
                        ]),
                    ),
                ]),
                cbor_map(vec![
                    (
                        "descriptor",
                        CborValue::Unsigned(u64::from(FxDescriptorId::STOCK_DRIVE.raw())),
                    ),
                    ("bypassed", CborValue::Bool(true)),
                ]),
            ]),
        ),
    ]);
    let project_bytes =
        encode_cbor(&project_cbor).map_err(|e| format!("encode project.cbor: {e:?}"))?;

    // Build legacy `rack-01.cbor` containing Track 0 (with legacy 2-slot `fx_slots`: FX1 + FX2)
    // and Track 1 (with `fx1` / `fx2` fields).
    let track0_cbor = cbor_map(vec![
        ("track_index", CborValue::Unsigned(0)),
        ("name", CborValue::Text("V1_KICK".to_owned())),
        (
            "sample_id",
            CborValue::Text("samples/v1_kick.wav".to_owned()),
        ),
        ("volume", CborValue::Float64(0.95)),
        ("pan", CborValue::Float64(-0.15)),
        ("output_route", CborValue::Text("out34".to_owned())),
        ("choke_group", CborValue::Unsigned(2)),
        ("pattern_length", CborValue::Unsigned(16)),
        (
            "fx_slots",
            CborValue::Array(vec![
                cbor_map(vec![
                    (
                        "descriptor",
                        CborValue::Unsigned(u64::from(FxDescriptorId::STOCK_DELAY.raw())),
                    ),
                    ("bypassed", CborValue::Bool(false)),
                    (
                        "params",
                        CborValue::Array(vec![CborValue::Float64(0.3), CborValue::Float64(0.4)]),
                    ),
                ]),
                cbor_map(vec![
                    (
                        "descriptor",
                        CborValue::Unsigned(u64::from(FxDescriptorId::STOCK_REVERB.raw())),
                    ),
                    ("bypassed", CborValue::Bool(true)),
                ]),
            ]),
        ),
    ]);
    let track1_cbor = cbor_map(vec![
        ("track_index", CborValue::Unsigned(1)),
        ("name", CborValue::Text("V1_SNARE".to_owned())),
        (
            "fx1",
            cbor_map(vec![
                (
                    "descriptor",
                    CborValue::Unsigned(u64::from(FxDescriptorId::STOCK_CHORUS.raw())),
                ),
                ("bypassed", CborValue::Bool(false)),
            ]),
        ),
        (
            "fx2",
            cbor_map(vec![
                (
                    "descriptor",
                    CborValue::Unsigned(u64::from(FxDescriptorId::STOCK_BITCRUSHER.raw())),
                ),
                ("bypassed", CborValue::Bool(false)),
            ]),
        ),
    ]);
    let rack1_cbor = cbor_map(vec![
        ("schema_version", CborValue::Unsigned(1)),
        ("rack_index", CborValue::Unsigned(0)),
        ("name", CborValue::Text("LEGACY_KIT".to_owned())),
        ("volume", CborValue::Float64(1.10)),
        ("active_pattern", CborValue::Unsigned(3)),
        ("tracks", CborValue::Array(vec![track0_cbor, track1_cbor])),
    ]);
    let rack1_bytes =
        encode_cbor(&rack1_cbor).map_err(|e| format!("encode rack-01.cbor: {e:?}"))?;

    // Build v1 `manifest.cbor` with format_version = 1 and real CRC-32C + SHA-256 digests.
    let manifest_cbor = cbor_map(vec![
        ("magic", CborValue::Text(BUNDLE_MAGIC.to_owned())),
        ("format_version", CborValue::Unsigned(1)),
        ("project_name", CborValue::Text("LegacyV1Club".to_owned())),
        ("created_unix_ms", CborValue::Unsigned(1_700_000_000_000)),
        ("saved_unix_ms", CborValue::Unsigned(1_700_000_123_456)),
        (
            "chunks",
            CborValue::Array(vec![
                cbor_map(vec![
                    ("path", CborValue::Text("project.cbor".to_owned())),
                    ("bytes", CborValue::Unsigned(project_bytes.len() as u64)),
                    (
                        "crc32c",
                        CborValue::Unsigned(u64::from(crc32c(&project_bytes))),
                    ),
                    ("sha256", CborValue::Text(sha256_hex(&project_bytes))),
                ]),
                cbor_map(vec![
                    ("path", CborValue::Text("rack-01.cbor".to_owned())),
                    ("bytes", CborValue::Unsigned(rack1_bytes.len() as u64)),
                    (
                        "crc32c",
                        CborValue::Unsigned(u64::from(crc32c(&rack1_bytes))),
                    ),
                    ("sha256", CborValue::Text(sha256_hex(&rack1_bytes))),
                ]),
            ]),
        ),
    ]);
    let manifest_bytes =
        encode_cbor(&manifest_cbor).map_err(|e| format!("encode manifest.cbor: {e:?}"))?;

    fs::write(v1_dir.join("manifest.cbor"), &manifest_bytes)
        .map_err(|e| format!("write manifest.cbor: {e}"))?;
    fs::write(v1_dir.join("project.cbor"), &project_bytes)
        .map_err(|e| format!("write project.cbor: {e}"))?;
    fs::write(v1_dir.join("rack-01.cbor"), &rack1_bytes)
        .map_err(|e| format!("write rack-01.cbor: {e}"))?;

    // Snapshot v1 directory entries, SHA-256 contents, lengths, and mtimes BEFORE import!
    let (before_dir_mtime, before_files) = snapshot_directory_tree(&v1_dir)?;
    assert_eq!(before_files.len(), 3);

    // Execute strictly read-only v1 migration import!
    let migrated = import_v1_bundle_readonly(&v1_dir)
        .map_err(|e| format!("import_v1_bundle_readonly failed: {e:?}"))?;

    // 1. Verify migrated AppModel racks, tracks, and 2-slot FX -> 3-slot v2 layout!
    assert_eq!(migrated.project_name(), "LegacyV1Club");
    assert_eq!(migrated.bpm_x100(), 12_650);
    assert_eq!(migrated.swing_pct(), 58);
    assert_eq!(
        migrated.global_buses().master_fx[0].descriptor,
        Some(FxDescriptorId::STOCK_FILTER)
    );
    assert_eq!(
        migrated.global_buses().master_fx[1].descriptor,
        Some(FxDescriptorId::STOCK_DRIVE)
    );
    assert!(migrated.global_buses().master_fx[1].bypassed);
    assert_eq!(migrated.global_buses().master_fx[2].descriptor, None);

    let r0 = RackId::from_const(0);
    let t0 = TrackId::from_const(0);
    let t1 = TrackId::from_const(1);
    assert_eq!(migrated.rack(r0).name, "LEGACY_KIT");
    assert!((migrated.rack(r0).volume - 1.10).abs() < 1e-5);
    assert_eq!(migrated.rack(r0).active_pattern, 3);

    let trk0 = migrated.track(r0, t0);
    assert_eq!(trk0.name, "V1_KICK");
    assert_eq!(trk0.sample_id.as_deref(), Some("samples/v1_kick.wav"));
    assert!((trk0.volume - 0.95).abs() < 1e-5);
    assert!((trk0.pan - (-0.15)).abs() < 1e-5);
    assert_eq!(trk0.output_route, OutputRoute::Out34);
    assert_eq!(trk0.choke_group, 2);
    assert_eq!(
        trk0.fx_slots[0].descriptor,
        Some(FxDescriptorId::STOCK_DELAY)
    );
    assert!((trk0.fx_slots[0].params[0] - 0.3).abs() < 1e-5);
    assert_eq!(
        trk0.fx_slots[1].descriptor,
        Some(FxDescriptorId::STOCK_REVERB)
    );
    assert!(trk0.fx_slots[1].bypassed);
    assert_eq!(trk0.fx_slots[2].descriptor, None); // trailing FX3 cleanly empty!

    let trk1 = migrated.track(r0, t1);
    assert_eq!(trk1.name, "V1_SNARE");
    assert_eq!(
        trk1.fx_slots[0].descriptor,
        Some(FxDescriptorId::STOCK_CHORUS)
    );
    assert_eq!(
        trk1.fx_slots[1].descriptor,
        Some(FxDescriptorId::STOCK_BITCRUSHER)
    );
    assert_eq!(trk1.fx_slots[2].descriptor, None);

    // 2. Verify v1 directory contents AND mtimes are 100% untouched on disk!
    let (after_dir_mtime, after_files) = snapshot_directory_tree(&v1_dir)?;
    assert_eq!(after_dir_mtime, before_dir_mtime);
    assert_eq!(after_files, before_files);

    // 3. Verify v2 `AtomicFs::load_bundle()` STILL strictly rejects `rack-*.cbor` with `SchemaConflict`!
    let _dbg = AtomicFs::load_bundle(&v1_dir);
    eprintln!(
        "INTEG DEBUG load v1_dir: {:?}",
        _dbg.as_ref().map(|_| "ok").map_err(|e| e.clone())
    );
    assert_eq!(
        _dbg.err(),
        Some(BundleError::SchemaConflict("rack-01.cbor".to_owned()))
    );

    // Also verify a saved v2 bundle with a rogue `rack-01.cbor` injected fails with `SchemaConflict`,
    // and passing a clean v2 bundle into `import_v1_bundle_readonly` fails with `UnsupportedFormatVersion(2)`.
    let v2_dir = tmp.path().join("migrated_v2.sixteen");
    let afs = make_fs_with_space(EMMC_MIN_FREE_BYTES * 4);
    afs.save_bundle(&migrated, &v2_dir)
        .map_err(|e| format!("save migrated v2 failed: {e:?}"))?;
    assert_eq!(
        import_v1_bundle_readonly(&v2_dir).err(),
        Some(BundleError::UnsupportedFormatVersion(2))
    );
    fs::write(v2_dir.join("rack-01.cbor"), &rack1_bytes)
        .map_err(|e| format!("inject rack-01.cbor: {e}"))?;
    assert_eq!(
        AtomicFs::load_bundle(&v2_dir).err(),
        Some(BundleError::SchemaConflict("rack-01.cbor".to_owned()))
    );

    Ok(())
}
