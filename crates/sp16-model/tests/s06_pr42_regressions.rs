use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use sp16_core::{RackId, TrackId};
use sp16_model::{
    decode_pioneer_binary_prj, decode_value_tree, encode_pioneer_binary_prj, encode_value_tree,
    import_pioneer_prj, read_zip, register_statvfs_hook, zlib_compress_vltrgzip,
    zlib_decompress_vltrgzip, AtomicFs, BundleError, Command, FixedFreeSpaceChecker,
    FreeSpaceChecker, FreeSpaceGuard as Guard, FxSlotTarget, ResumeDecision, ResumeGuard,
    SampleBrowserState, SystemFreeSpaceChecker, ValueTreeNode, VtVar, WaveEditState, ZipLimits,
    MAX_CHUNK_BYTES, PAT_HEADER_MAGIC, PRJ_HEADER_MAGIC, PRJ_MAX_INFLATE_BYTES,
};

const R0: RackId = RackId::from_const(0);
const R1: RackId = RackId::from_const(1);
const T0: TrackId = TrackId::from_const(0);

static DIR_SEQ: AtomicU64 = AtomicU64::new(1);

fn temp_dir(tag: &str) -> Result<PathBuf, String> {
    let seq = DIR_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("sp16_s06_pr42_{tag}_{}_{seq}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).map_err(|err| format!("create temp dir: {err}"))?;
    Ok(dir)
}

#[test]
fn non_active_pattern_metadata_never_overwrites_track_pattern_length() -> Result<(), String> {
    let mut root = ValueTreeNode::new("ProjectData");
    root.set_prop("versionNo", VtVar::Int(3));
    root.set_prop("name", VtVar::String("PatternLenGuard".to_owned()));

    let mut scene = ValueTreeNode::new("SceneData0");
    scene.set_prop("patternIndex", VtVar::Int(0));
    let mut track = ValueTreeNode::new("TrackData0");
    track.set_prop("name", VtVar::String("T1".to_owned()));
    scene.add_child(track);

    let mut p0 = ValueTreeNode::new("PatternData0");
    p0.set_prop("Length", VtVar::Int(16));
    p0.set_prop(
        "TrackMutes",
        VtVar::Array(vec![VtVar::Bool(true), VtVar::Bool(false)]),
    );
    scene.add_child(p0);

    let mut p1 = ValueTreeNode::new("PatternData1");
    p1.set_prop("Length", VtVar::Int(64));
    scene.add_child(p1);

    root.add_child(scene);
    let raw_vt = encode_value_tree(&root).map_err(|err| format!("encode tree: {err:?}"))?;
    let prj = zlib_compress_vltrgzip(&raw_vt);
    let model = decode_pioneer_binary_prj(&prj, PRJ_MAX_INFLATE_BYTES)
        .map_err(|err| format!("decode prj: {err:?}"))?;

    let trk = model.track(R0, T0);
    assert_eq!(trk.pattern_length, 16);
    assert!(trk.mute);
    assert_eq!(trk.pattern_or_default(1).length, 64);
    Ok(())
}

#[test]
fn active_pattern_pattern_data_is_emitted_outside_pattern_zero() -> Result<(), String> {
    let mut model = sp16_model::AppModel::new();
    model.dispatch(Command::SetRackActivePattern {
        rack: R0,
        pattern: 1,
    });
    model.dispatch(Command::TrackMute {
        rack: R0,
        track: T0,
        muted: true,
    });
    model.dispatch(Command::TrackSolo {
        rack: R0,
        track: T0,
        solo: true,
    });

    let (prj_bytes, _) =
        encode_pioneer_binary_prj(&model).map_err(|err| format!("encode prj: {err:?}"))?;
    let raw_vt = zlib_decompress_vltrgzip(&prj_bytes, PRJ_MAX_INFLATE_BYTES)
        .map_err(|err| format!("decompress prj: {err:?}"))?;
    let root = decode_value_tree(&raw_vt, sp16_model::ValueTreeLimits::default())
        .map_err(|err| format!("decode tree: {err:?}"))?;
    let scene = root
        .child("SceneData0")
        .ok_or_else(|| "missing SceneData0".to_owned())?;
    assert!(scene.child("PatternData0").is_some());
    let active_pat = scene
        .child("PatternData1")
        .ok_or_else(|| "active PatternData1 missing".to_owned())?;
    assert!(scene.child("PatternData2").is_none());
    let mutes = active_pat
        .prop("TrackMutes")
        .and_then(VtVar::as_array)
        .ok_or_else(|| "TrackMutes missing".to_owned())?;
    let solos = active_pat
        .prop("TrackSolos")
        .and_then(VtVar::as_array)
        .ok_or_else(|| "TrackSolos missing".to_owned())?;
    assert_eq!(mutes.first().and_then(VtVar::as_bool), Some(true));
    assert_eq!(solos.first().and_then(VtVar::as_bool), Some(true));
    Ok(())
}

#[test]
fn large_clap_opaque_state_spills_to_plugins_and_roundtrips_losslessly() -> Result<(), String> {
    let root = temp_dir("clap_spill")?;
    let bundle_path = root.join("clap.sixteen");
    let afs = AtomicFs::with_checker(
        Guard::default(),
        Box::new(FixedFreeSpaceChecker::new(1024 * 1024 * 1024)),
    );

    let state_len = 2 * 1024 * 1024;
    let state: Vec<u8> = (0..state_len)
        .map(|idx| ((idx * 37 + 11) % 251) as u8)
        .collect();
    let target = FxSlotTarget::Track {
        rack: R0,
        track: T0,
        slot: 0,
    };

    let mut model = sp16_model::AppModel::new();
    model.dispatch(Command::SetClapSlotOpaqueState {
        target,
        plugin_id: "org.sp16.fx.bigstate".to_owned(),
        state: state.clone(),
        missing: true,
    });
    afs.save_bundle(&model, &bundle_path)
        .map_err(|err| format!("save_bundle: {err:?}"))?;

    let project_raw = fs::read(bundle_path.join("project.cbor"))
        .map_err(|err| format!("read project.cbor: {err}"))?;
    assert!(
        project_raw.len() <= MAX_CHUNK_BYTES,
        "project.cbor must stay under 1 MiB cap, got {}",
        project_raw.len()
    );
    assert!(project_raw.len() < 64 * 1024);
    let plugin_dir = bundle_path.join("plugins");
    let mut state_files = Vec::new();
    for entry in fs::read_dir(&plugin_dir).map_err(|err| format!("read plugins dir: {err}"))? {
        let entry = entry.map_err(|err| format!("plugin entry: {err}"))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.ends_with(".clapstate") {
            state_files.push(entry.path());
        }
    }
    assert_eq!(state_files.len(), 1);
    assert_eq!(
        fs::read(&state_files[0])
            .map_err(|err| format!("read clapstate: {err}"))?
            .len(),
        state.len()
    );

    let loaded =
        AtomicFs::load_bundle(&bundle_path).map_err(|err| format!("load_bundle: {err:?}"))?;
    let rec = loaded
        .model
        .clap_slot(target)
        .ok_or_else(|| "clap slot missing after load".to_owned())?;
    assert_eq!(rec.opaque_state, state);
    assert_eq!(rec.plugin_id, "org.sp16.fx.bigstate");
    let _ = fs::remove_dir_all(&root);
    Ok(())
}

#[test]
fn sample_browser_rejects_symlinks_at_root_and_intermediate_components() -> Result<(), String> {
    let root = temp_dir("sample_symlink")?;
    let real = root.join("real");
    let sub = real.join("sub");
    fs::create_dir_all(&sub).map_err(|err| format!("mkdir sub: {err}"))?;
    fs::write(root.join("inner.wav"), b"RIFF").map_err(|err| format!("write inner: {err}"))?;
    fs::write(sub.join("nested.wav"), b"RIFF").map_err(|err| format!("write nested: {err}"))?;

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&real, root.join("link_dir"))
            .map_err(|err| format!("symlink dir: {err}"))?;
        std::os::unix::fs::symlink(&sub, real.join("sub_link"))
            .map_err(|err| format!("symlink sub: {err}"))?;

        assert!(SampleBrowserState::scan_directory(&root, "link_dir").is_empty());
        assert!(SampleBrowserState::scan_directory(&root, "real/sub_link").is_empty());
        assert!(SampleBrowserState::scan_directory(&root.join("link_dir"), "").is_empty());
        assert!(SampleBrowserState::scan_directory(&root.join("link_dir"), "sub").is_empty());
    }

    let normal = SampleBrowserState::scan_directory(&root, "real/sub");
    assert_eq!(normal.len(), 1);
    assert_eq!(normal[0].name, "nested.wav");
    let root_entries = SampleBrowserState::scan_directory(&root, "");
    assert!(root_entries.iter().any(|entry| entry.name == "inner.wav"));
    let _ = fs::remove_dir_all(&root);
    Ok(())
}

#[test]
fn system_free_space_checker_fails_closed_when_hook_reports_unsupported() -> Result<(), String> {
    let root = temp_dir("free_space_fail_closed")?;
    let registered =
        register_statvfs_hook(|_| Err(BundleError::Io(std::io::ErrorKind::Unsupported)));
    assert!(registered, "hook should register once");
    let err = SystemFreeSpaceChecker.available_bytes(&root).err();
    assert_eq!(err, Some(BundleError::Io(std::io::ErrorKind::Unsupported)));
    let guard_err = Guard::default()
        .check(&root, 0, &SystemFreeSpaceChecker)
        .err();
    assert_eq!(
        guard_err,
        Some(BundleError::Io(std::io::ErrorKind::Unsupported))
    );
    let _ = fs::remove_dir_all(&root);
    Ok(())
}

#[cfg(unix)]
#[test]
fn resume_guard_rejects_symlink_tmp_and_replaces_stale_regular_tmp() -> Result<(), String> {
    let root = temp_dir("resume_symlink")?;
    let state_root = root.join("state");
    let resuming = state_root.join("resuming");
    fs::create_dir_all(&resuming).map_err(|err| format!("mkdir resuming: {err}"))?;
    let project = root.join("project.sixteen");
    let victim = root.join("victim.bin");
    fs::write(&victim, b"KEEP").map_err(|err| format!("write victim: {err}"))?;
    let tmp = resuming.join("resume.cbor.tmp");
    std::os::unix::fs::symlink(&victim, &tmp).map_err(|err| format!("symlink tmp: {err}"))?;

    let res = ResumeGuard::begin_session(&state_root, &project, 1_000);
    assert_eq!(res.err(), Some(BundleError::SymlinkNotAllowed));
    assert_eq!(
        fs::read(&victim).map_err(|err| format!("read victim: {err}"))?,
        b"KEEP"
    );

    fs::remove_file(&tmp).map_err(|err| format!("remove symlink: {err}"))?;
    fs::write(&tmp, b"STALE").map_err(|err| format!("write stale tmp: {err}"))?;
    let decision = ResumeGuard::begin_session(&state_root, &project, 2_000)
        .map_err(|err| format!("begin_session: {err:?}"))?;
    assert_eq!(decision, ResumeDecision::CleanStart);
    assert!(resuming.join("resume.cbor").is_file());
    assert!(!tmp.exists());
    let _ = fs::remove_dir_all(&root);
    Ok(())
}

#[test]
fn pattern_text_without_valid_scene_never_corrupts_rack_zero() -> Result<(), String> {
    let root = temp_dir("pattern_scene")?;
    fs::write(
        root.join("project.prj"),
        format!("{PRJ_HEADER_MAGIC}\nname=SceneGuard\nbpm_x100=12000\n"),
    )
    .map_err(|err| format!("write project.prj: {err}"))?;
    fs::write(
        root.join("pattern_01.pat"),
        format!("{PAT_HEADER_MAGIC}\npattern=5\ntrack.01.length=12\n"),
    )
    .map_err(|err| format!("write pattern_01.pat: {err}"))?;
    fs::write(
        root.join("pattern_02.pat"),
        format!("{PAT_HEADER_MAGIC}\nscene=99\npattern=6\ntrack.01.length=24\n"),
    )
    .map_err(|err| format!("write pattern_02.pat: {err}"))?;
    fs::write(
        root.join("pattern_03.pat"),
        format!("{PAT_HEADER_MAGIC}\nscene=2\npattern=5\ntrack.01.length=12\n"),
    )
    .map_err(|err| format!("write pattern_03.pat: {err}"))?;

    let model = import_pioneer_prj(&root).map_err(|err| format!("import prj: {err:?}"))?;
    let r0 = model.rack(R0);
    assert_eq!(r0.active_pattern, 0);
    assert_eq!(model.track(R0, T0).pattern_length, 16);
    let r1 = model.rack(R1);
    assert_eq!(r1.active_pattern, 5);
    assert_eq!(model.track(R1, T0).pattern_length, 12);
    let _ = fs::remove_dir_all(&root);
    Ok(())
}

#[test]
fn wave_peaks_and_zip_parsing_remain_safe_under_extreme_inputs() -> Result<(), String> {
    let pcm: Vec<f32> = (0..2048).map(|idx| ((idx as f32) / 1024.0) - 1.0).collect();
    let peaks = WaveEditState::compute_waveform_peaks(&pcm, 256);
    assert_eq!(peaks.len(), 256);
    for (lo, hi) in &peaks {
        assert!(*lo <= *hi);
        assert!(i16::from(*lo) >= -127 && i16::from(*hi) <= 127);
    }
    assert!(read_zip(&[0u8; 22], ZipLimits::default()).is_err());
    Ok(())
}
