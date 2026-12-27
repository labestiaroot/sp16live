//! PR #24 Wave 8 deep executable coverage for `.sixteen` CBOR v1/v2 bundles,
//! incremental dirty-scene saves, 6-phase `B.commit` WAL recovery, and free-space guards.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use sp16_core::{RackId, TrackId, RACK_COUNT};
use sp16_model::{
    check_no_legacy_rack_files, check_not_readonly_mount, decode_cbor, encode_cbor,
    import_v1_bundle_readonly, is_safe_rel_asset_path, scene_filename, validate_bundle_path,
    AppModel, AtomicFs, BundleError, CborValue, Command, FaultHook, FixedFreeSpaceChecker,
    FreeSpaceGuard, RecoveryOutcome, BUNDLE_FORMAT_VERSION, BUNDLE_MAGIC, EMMC_MIN_FREE_BYTES,
};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

trait TestUnwrap<T> {
    fn test(self, ctx: &str) -> Result<T, String>;
}

impl<T> TestUnwrap<T> for Option<T> {
    fn test(self, ctx: &str) -> Result<T, String> {
        match self {
            Some(v) => Ok(v),
            None => Err(format!("expected Some: {ctx}")),
        }
    }
}

impl<T, E: std::fmt::Debug> TestUnwrap<T> for Result<T, E> {
    fn test(self, ctx: &str) -> Result<T, String> {
        match self {
            Ok(v) => Ok(v),
            Err(e) => Err(format!("expected Ok: {ctx}: {e:?}")),
        }
    }
}

fn must_err<T, E: std::fmt::Debug>(value: Result<T, E>, ctx: &str) -> Result<E, String> {
    match value {
        Ok(_) => Err(format!("expected Err: {ctx}")),
        Err(e) => Ok(e),
    }
}

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(label: &str) -> Result<Self, String> {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "sp16_pr24_model_{label}_{}_{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).map_err(|e| format!("mkdir {path:?}: {e}"))?;
        Ok(Self { path })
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

fn free_fs(avail: u64) -> AtomicFs {
    AtomicFs::with_checker(
        FreeSpaceGuard::default(),
        Box::new(FixedFreeSpaceChecker::new(avail)),
    )
}

fn free_1g() -> AtomicFs {
    free_fs(1_024 * 1024 * 1024)
}

fn cbor_map(entries: Vec<(&str, CborValue)>) -> CborValue {
    CborValue::Map(
        entries
            .into_iter()
            .map(|(k, v)| (CborValue::Text(k.to_owned()), v))
            .collect(),
    )
}

fn cbor_u64(v: u64) -> CborValue {
    CborValue::Unsigned(v)
}

fn cbor_text(s: &str) -> CborValue {
    CborValue::Text(s.to_owned())
}

fn encode_val(v: &CborValue) -> Result<Vec<u8>, String> {
    encode_cbor(v).map_err(|e| format!("encode cbor: {e:?}"))
}

fn write_bytes(dir: &Path, name: &str, bytes: &[u8]) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| format!("mkdir {dir:?}: {e}"))?;
    fs::write(dir.join(name), bytes).map_err(|e| format!("write {name}: {e}"))
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|e| format!("mkdir {dst:?}: {e}"))?;
    let entries = fs::read_dir(src).map_err(|e| format!("read_dir {src:?}: {e}"))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("entry: {e}"))?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if entry
            .file_type()
            .map_err(|e| format!("file_type: {e}"))?
            .is_dir()
        {
            copy_dir_recursive(&from, &to)?;
        } else {
            fs::copy(&from, &to).map_err(|e| format!("copy {from:?}: {e}"))?;
        }
    }
    Ok(())
}

fn snapshot_tree(dir: &Path) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut out = Vec::new();
    fn walk(base: &Path, cur: &Path, out: &mut Vec<(String, Vec<u8>)>) -> Result<(), String> {
        let entries = fs::read_dir(cur).map_err(|e| format!("read_dir {cur:?}: {e}"))?;
        for entry in entries {
            let entry = entry.map_err(|e| format!("entry: {e}"))?;
            let p = entry.path();
            let rel = p
                .strip_prefix(base)
                .map_err(|e| format!("strip: {e}"))?
                .to_string_lossy()
                .into_owned();
            if entry.file_type().map_err(|e| format!("ft: {e}"))?.is_dir() {
                out.push((format!("{rel}/"), Vec::new()));
                walk(base, &p, out)?;
            } else {
                let bytes = fs::read(&p).map_err(|e| format!("read {p:?}: {e}"))?;
                out.push((rel, bytes));
            }
        }
        Ok(())
    }
    walk(dir, dir, &mut out)?;
    out.sort();
    Ok(out)
}

fn v1_project_value() -> CborValue {
    cbor_map(vec![
        ("schema_version", cbor_u64(1)),
        ("bpm_x100", cbor_u64(12_345)),
        ("swing_pct", cbor_u64(17)),
        ("focused_rack", cbor_u64(2)),
        ("selected_track", cbor_u64(1)),
        ("pattern_launch_scope", cbor_text("rack")),
        ("mixer_mode", cbor_text("rack_tracks")),
        ("master_volume", CborValue::Float64(0.9)),
        ("send_a_return", CborValue::Float64(0.8)),
        ("send_b_return", CborValue::Float64(0.7)),
        ("future_v1_field", cbor_u64(99)),
    ])
}

fn v1_scene_value(rack_idx: usize, schema: u64, extra_key: &str) -> CborValue {
    let track0 = cbor_map(vec![
        ("track_index", cbor_u64(0)),
        ("name", cbor_text("V1_TRACK")),
        ("sample_id", cbor_text("samples/v1_kick.wav")),
        ("volume", CborValue::Float64(0.9)),
        ("pan", CborValue::Float64(0.0)),
        ("send_a", CborValue::Float64(0.2)),
        ("send_b", CborValue::Float64(0.1)),
        ("output_route", cbor_text("main")),
        ("mute", CborValue::Bool(false)),
        ("solo", CborValue::Bool(false)),
        ("choke_group", cbor_u64(2)),
        ("pattern_length", cbor_u64(12)),
        ("selected_fx_slot", cbor_u64(1)),
        (
            "fx_slots",
            CborValue::Array(vec![
                cbor_map(vec![
                    ("descriptor", cbor_u64(2)),
                    ("bypassed", CborValue::Bool(false)),
                    ("params", CborValue::Array(vec![CborValue::Float64(0.4)])),
                ]),
                cbor_map(vec![("descriptor", CborValue::Null)]),
            ]),
        ),
    ]);
    cbor_map(vec![
        ("schema_version", cbor_u64(schema)),
        ("rack_index", cbor_u64(rack_idx as u64)),
        ("name", cbor_text("V1_RACK")),
        ("volume", CborValue::Float64(1.0)),
        ("mute", CborValue::Bool(false)),
        ("solo", CborValue::Bool(false)),
        ("active_pattern", cbor_u64(2)),
        ("queued_pattern", CborValue::Null),
        ("tracks", CborValue::Array(vec![track0])),
        (extra_key, cbor_u64(1)),
    ])
}

fn v1_digest(path: &str, data: &[u8], mode: u8) -> CborValue {
    let mut fields = vec![("path", cbor_text(path))];
    match mode {
        0 => {
            fields.push(("bytes", cbor_u64(data.len() as u64)));
            fields.push(("crc32c", cbor_u64(u64::from(sp16_model::crc32c(data)))));
            fields.push(("sha256", cbor_text(&sp16_model::sha256_hex(data))));
        }
        1 => {
            fields.push(("bytes", cbor_u64(data.len() as u64)));
        }
        2 => {
            fields.push(("crc32c", cbor_u64(u64::from(sp16_model::crc32c(data)))));
        }
        3 => {
            fields.push(("sha256", cbor_text(&sp16_model::sha256_hex(data))));
        }
        _ => {}
    }
    cbor_map(fields)
}

fn v1_manifest_value(
    project_name: Option<&str>,
    chunks: Vec<CborValue>,
    version_key: &str,
    version: u64,
    timestamps: bool,
) -> CborValue {
    let mut fields = vec![
        ("magic", cbor_text(BUNDLE_MAGIC)),
        (version_key, cbor_u64(version)),
        ("chunks", CborValue::Array(chunks)),
        ("future_manifest_field", CborValue::Bool(true)),
    ];
    if let Some(name) = project_name {
        fields.push(("project_name", cbor_text(name)));
    }
    if timestamps {
        fields.push(("created_unix_ms", cbor_u64(1_700_000_000_000)));
        fields.push(("saved_unix_ms", cbor_u64(1_700_000_123_456)));
    }
    cbor_map(fields)
}

fn write_v1_scene_bundle(
    dir: &Path,
    manifest_val: &CborValue,
    project_bytes: &[u8],
    scene_bytes: &[u8],
    scene_idx: usize,
    include_rack: bool,
) -> Result<(), String> {
    write_bytes(dir, "manifest.cbor", &encode_val(manifest_val)?)?;
    write_bytes(dir, "project.cbor", project_bytes)?;
    write_bytes(dir, &scene_filename(scene_idx), scene_bytes)?;
    if include_rack {
        write_bytes(dir, "rack-01.cbor", scene_bytes)?;
    }
    Ok(())
}

fn default_v1_valid(dir: &Path) -> Result<(Vec<u8>, Vec<u8>), String> {
    let project = encode_val(&v1_project_value())?;
    let scene = encode_val(&v1_scene_value(0, 1, "extra_scene"))?;
    let manifest = v1_manifest_value(
        Some("LegacyV1"),
        vec![
            v1_digest("project.cbor", &project, 0),
            v1_digest("scene-01.cbor", &scene, 0),
        ],
        "format_version",
        1,
        true,
    );
    write_bytes(dir, "manifest.cbor", &encode_val(&manifest)?)?;
    write_bytes(dir, "project.cbor", &project)?;
    write_bytes(dir, "scene-01.cbor", &scene)?;
    Ok((project, scene))
}

#[test]
fn v1_migration_readonly_preserves_dir_and_rejects_corrupt_or_mixed_bundles() -> Result<(), String>
{
    let tmp = TempDirGuard::new("v1_edges")?;
    let root = tmp.path();

    // Valid v1 scene-01 bundle + sample asset; optional digest subsets + alternate keys.
    let dir = root.join("legacy_fallback.sixteen");
    let project = encode_val(&v1_project_value())?;
    let scene = encode_val(&v1_scene_value(0, 1, "scene_extra"))?;
    let sample = b"RIFFfake-sample-payload".to_vec();
    let asset_crc = b"crc-only-asset".to_vec();
    let asset_sha = b"sha-only-asset".to_vec();
    let manifest = v1_manifest_value(
        None,
        vec![
            v1_digest("project.cbor", &project, 0),
            v1_digest("scene-01.cbor", &scene, 0),
            v1_digest("asset_crc.bin", &asset_crc, 0),
            v1_digest("asset_sha.bin", &asset_sha, 0),
        ],
        "format_version",
        1,
        false,
    );
    write_v1_scene_bundle(&dir, &manifest, &project, &scene, 0, false)?;
    write_bytes(&dir.join("samples"), "kick.wav", &sample)?;
    write_bytes(&dir.join("samples"), "only_sha.wav", b"other")?;
    write_bytes(&dir, "asset_crc.bin", &asset_crc)?;
    write_bytes(&dir, "asset_sha.bin", &asset_sha)?;
    let before = snapshot_tree(&dir)?;

    let migrated = import_v1_bundle_readonly(&dir).test("import v1 scene bundle")?;
    assert_eq!(migrated.project_name(), "legacy_fallback");
    assert_eq!(migrated.bpm_x100(), 12_345);
    assert_eq!(migrated.rack(RackId::from_const(0)).name, "V1_RACK");
    assert_eq!(
        migrated
            .track(RackId::from_const(0), TrackId::from_const(0))
            .sample_id
            .as_deref(),
        Some("samples/v1_kick.wav")
    );
    assert_eq!(migrated.rack(RackId::from_const(15)).name, "R16");
    assert_eq!(snapshot_tree(&dir)?, before);

    // AtomicFs::load_bundle detects format_version=1 and migrates read-only as well.
    let loaded = AtomicFs::load_bundle(&dir).test("load v1 bundle")?;
    assert_eq!(loaded.manifest.format_version, 1);
    assert_eq!(loaded.model.dirty_scenes_mask(), u16::MAX);
    assert_eq!(loaded.recovery.outcome, RecoveryOutcome::NoAction);
    assert_eq!(snapshot_tree(&dir)?, before);

    // Optional v1 digest fields (bytes-only / crc-only / sha-only) verified by direct import.
    let opt_dir = root.join("optional_digests.sixteen");
    let opt_manifest = v1_manifest_value(
        Some("OptDigest"),
        vec![
            v1_digest("project.cbor", &project, 1),
            v1_digest("scene-01.cbor", &scene, 2),
            v1_digest("asset_sha.bin", &asset_sha, 3),
        ],
        "format_version",
        1,
        true,
    );
    write_v1_scene_bundle(&opt_dir, &opt_manifest, &project, &scene, 0, false)?;
    write_bytes(&opt_dir, "asset_sha.bin", &asset_sha)?;
    let opt_model = import_v1_bundle_readonly(&opt_dir).test("import optional digest v1")?;
    assert_eq!(opt_model.project_name(), "OptDigest");
    assert!(AtomicFs::load_bundle(&opt_dir).is_err());

    // Alternate "bundleSchema" key works for direct v1 import, but load_bundle requires
    // format_version for v1 detection and therefore rejects it as MissingField.
    let alt_dir = root.join("alt_schema.sixteen");
    let alt_manifest = v1_manifest_value(
        Some("AltSchema"),
        vec![v1_digest("project.cbor", &project, 0)],
        "bundleSchema",
        1,
        true,
    );
    write_bytes(&alt_dir, "manifest.cbor", &encode_val(&alt_manifest)?)?;
    write_bytes(&alt_dir, "project.cbor", &project)?;
    write_bytes(&alt_dir, "scene-01.cbor", &scene)?;
    let alt_model = import_v1_bundle_readonly(&alt_dir).test("import bundleSchema")?;
    assert_eq!(alt_model.project_name(), "AltSchema");
    assert_eq!(
        AtomicFs::load_bundle(&alt_dir).err(),
        Some(BundleError::MissingField("format_version"))
    );

    // Missing manifest / corrupt manifest / wrong versions / missing fields.
    let missing_manifest = root.join("missing_manifest.sixteen");
    write_bytes(&missing_manifest, "project.cbor", &project)?;
    write_bytes(&missing_manifest, "scene-01.cbor", &scene)?;
    assert_eq!(
        import_v1_bundle_readonly(&missing_manifest).err(),
        Some(BundleError::MissingFile("manifest.cbor".to_owned()))
    );
    assert_eq!(
        AtomicFs::load_bundle(&missing_manifest).err(),
        Some(BundleError::MissingFile("manifest.cbor".to_owned()))
    );

    let corrupt_manifest = root.join("corrupt_manifest.sixteen");
    write_bytes(&corrupt_manifest, "manifest.cbor", b"\xff\x00not-cbor")?;
    assert!(import_v1_bundle_readonly(&corrupt_manifest).is_err());
    assert!(AtomicFs::load_bundle(&corrupt_manifest).is_err());

    let wrong_version = root.join("wrong_version.sixteen");
    let bad_manifest = v1_manifest_value(
        Some("WrongVersion"),
        vec![v1_digest("project.cbor", &project, 0)],
        "format_version",
        3,
        true,
    );
    write_v1_scene_bundle(&wrong_version, &bad_manifest, &project, &scene, 0, false)?;
    assert_eq!(
        import_v1_bundle_readonly(&wrong_version).err(),
        Some(BundleError::UnsupportedFormatVersion(3))
    );
    assert_eq!(
        AtomicFs::load_bundle(&wrong_version).err(),
        Some(BundleError::UnsupportedFormatVersion(3))
    );

    let no_version = root.join("no_version.sixteen");
    let no_version_manifest = cbor_map(vec![
        ("magic", cbor_text("V1")),
        ("project_name", cbor_text("NoVersion")),
        ("chunks", CborValue::Array(vec![])),
    ]);
    write_v1_scene_bundle(
        &no_version,
        &no_version_manifest,
        &project,
        &scene,
        0,
        false,
    )?;
    assert_eq!(
        import_v1_bundle_readonly(&no_version).err(),
        Some(BundleError::MissingField("format_version"))
    );

    // Mixed scene-* + rack-* files: SchemaConflict names the offending rack file.
    let mixed = root.join("mixed.sixteen");
    let good_manifest = v1_manifest_value(
        Some("Mixed"),
        vec![v1_digest("project.cbor", &project, 0)],
        "format_version",
        1,
        true,
    );
    write_v1_scene_bundle(&mixed, &good_manifest, &project, &scene, 0, true)?;
    assert_eq!(
        import_v1_bundle_readonly(&mixed).err(),
        Some(BundleError::SchemaConflict("rack-01.cbor".to_owned()))
    );

    // Neither scene-* nor rack-* files: MissingFile("scene-01.cbor").
    let no_scenes = root.join("no_scenes.sixteen");
    write_bytes(&no_scenes, "manifest.cbor", &encode_val(&good_manifest)?)?;
    write_bytes(&no_scenes, "project.cbor", &project)?;
    assert_eq!(
        import_v1_bundle_readonly(&no_scenes).err(),
        Some(BundleError::MissingFile("scene-01.cbor".to_owned()))
    );

    // v1 rack-* migration path (all scenes absent become default racks).
    let rack_bundle = root.join("rack_legacy.sixteen");
    let rack_manifest = v1_manifest_value(
        Some("RackLegacy"),
        vec![v1_digest("rack-01.cbor", &scene, 0)],
        "format_version",
        1,
        true,
    );
    write_bytes(&rack_bundle, "manifest.cbor", &encode_val(&rack_manifest)?)?;
    write_bytes(&rack_bundle, "project.cbor", &project)?;
    write_bytes(&rack_bundle, "rack-01.cbor", &scene)?;
    let rack_model = import_v1_bundle_readonly(&rack_bundle).test("import v1 rack files")?;
    assert_eq!(rack_model.rack(RackId::from_const(0)).name, "V1_RACK");
    assert_eq!(rack_model.rack(RackId::from_const(1)).name, "R02");

    // Digest mismatches: wrong byte count, wrong CRC, wrong SHA-256.
    for mode in 0..3u8 {
        let d = root.join(format!("digest_bad_{mode}.sixteen"));
        let bad_chunk = match mode {
            0 => {
                let mut m = v1_digest("project.cbor", &project, 0);
                if let CborValue::Map(entries) = &mut m {
                    for (k, v) in entries {
                        if k.as_text() == Some("bytes") {
                            *v = cbor_u64(project.len() as u64 + 1);
                        }
                    }
                }
                m
            }
            1 => {
                let mut m = v1_digest("project.cbor", &project, 0);
                if let CborValue::Map(entries) = &mut m {
                    for (k, v) in entries {
                        if k.as_text() == Some("crc32c") {
                            *v = cbor_u64(u64::from(sp16_model::crc32c(&project)) ^ 1);
                        }
                    }
                }
                m
            }
            _ => {
                let mut m = v1_digest("project.cbor", &project, 0);
                if let CborValue::Map(entries) = &mut m {
                    for (k, v) in entries {
                        if k.as_text() == Some("sha256") {
                            *v = cbor_text(&"0".repeat(64));
                        }
                    }
                }
                m
            }
        };
        let mf = v1_manifest_value(
            Some("BadDigest"),
            vec![bad_chunk],
            "format_version",
            1,
            true,
        );
        write_v1_scene_bundle(&d, &mf, &project, &scene, 0, false)?;
        assert_eq!(
            import_v1_bundle_readonly(&d).err(),
            Some(BundleError::ChecksumMismatch {
                path: "project.cbor".to_owned()
            })
        );
        assert!(snapshot_tree(&d).is_ok());
    }

    // Manifest chunk path missing on disk.
    let missing_chunk = root.join("missing_chunk.sixteen");
    let mf = v1_manifest_value(
        Some("MissingChunk"),
        vec![v1_digest("ghost.cbor", b"x", 0)],
        "format_version",
        1,
        true,
    );
    write_v1_scene_bundle(&missing_chunk, &mf, &project, &scene, 0, false)?;
    assert_eq!(
        import_v1_bundle_readonly(&missing_chunk).err(),
        Some(BundleError::MissingFile("ghost.cbor".to_owned()))
    );

    // Corrupt project / corrupt scene with matching digests fail decoding cleanly.
    let corrupt_project = root.join("corrupt_project.sixteen");
    let bad_project = b"\xff\xfe\xfd".to_vec();
    let mf = v1_manifest_value(
        Some("CorruptProject"),
        vec![v1_digest("project.cbor", &bad_project, 0)],
        "format_version",
        1,
        true,
    );
    write_v1_scene_bundle(&corrupt_project, &mf, &bad_project, &scene, 0, false)?;
    assert!(import_v1_bundle_readonly(&corrupt_project).is_err());

    let corrupt_scene = root.join("corrupt_scene.sixteen");
    let bad_scene = b"\x00\x01".to_vec();
    let mf = v1_manifest_value(
        Some("CorruptScene"),
        vec![
            v1_digest("project.cbor", &project, 0),
            v1_digest("scene-01.cbor", &bad_scene, 0),
        ],
        "format_version",
        1,
        true,
    );
    write_v1_scene_bundle(&corrupt_scene, &mf, &project, &bad_scene, 0, false)?;
    assert!(import_v1_bundle_readonly(&corrupt_scene).is_err());

    // Nested schema versions rejected inside project and scene chunks.
    let project_v2 = encode_val(&cbor_map(vec![("schema_version", cbor_u64(2))]))?;
    let d = root.join("project_v2.sixteen");
    let mf = v1_manifest_value(
        Some("ProjV2"),
        vec![v1_digest("project.cbor", &project_v2, 0)],
        "format_version",
        1,
        true,
    );
    write_v1_scene_bundle(&d, &mf, &project_v2, &scene, 0, false)?;
    assert_eq!(
        import_v1_bundle_readonly(&d).err(),
        Some(BundleError::UnsupportedFormatVersion(2))
    );

    let scene_v2 = encode_val(&v1_scene_value(0, 2, "extra"))?;
    let d = root.join("scene_v2.sixteen");
    let mf = v1_manifest_value(
        Some("SceneV2"),
        vec![
            v1_digest("project.cbor", &project, 0),
            v1_digest("scene-01.cbor", &scene_v2, 0),
        ],
        "format_version",
        1,
        true,
    );
    write_v1_scene_bundle(&d, &mf, &project, &scene_v2, 0, false)?;
    assert_eq!(
        import_v1_bundle_readonly(&d).err(),
        Some(BundleError::UnsupportedFormatVersion(2))
    );

    // Path / symlink / regular file validation.
    let real_dir = root.join("symlink_target.sixteen");
    let _ = default_v1_valid(&real_dir)?;
    let link = root.join("symlink_bundle.sixteen");
    std::os::unix::fs::symlink(&real_dir, &link).map_err(|e| format!("symlink: {e}"))?;
    assert_eq!(
        import_v1_bundle_readonly(&link).err(),
        Some(BundleError::SymlinkNotAllowed)
    );
    assert_eq!(
        AtomicFs::load_bundle(&link).err(),
        Some(BundleError::SymlinkNotAllowed)
    );

    let regular_file = root.join("regular.txt");
    write_bytes(root, "regular.txt", b"not a bundle")?;
    assert_eq!(
        import_v1_bundle_readonly(&regular_file).err(),
        Some(BundleError::NotADirectory)
    );
    assert_eq!(
        AtomicFs::load_bundle(&regular_file).err(),
        Some(BundleError::NotADirectory)
    );

    let nonexistent = root.join("does_not_exist.sixteen");
    assert!(matches!(
        import_v1_bundle_readonly(&nonexistent),
        Err(BundleError::Io(std::io::ErrorKind::NotFound))
    ));
    assert!(matches!(
        AtomicFs::load_bundle(&nonexistent),
        Err(BundleError::Io(std::io::ErrorKind::NotFound))
    ));

    assert!(matches!(
        import_v1_bundle_readonly(Path::new("..")),
        Err(BundleError::InvalidPath)
    ));
    Ok(())
}

#[test]
fn incremental_dirty_scene_save_all_16_and_corrupt_scene_self_heal() -> Result<(), String> {
    let tmp = TempDirGuard::new("incremental")?;
    let bundle = tmp.path().join("all_scenes.sixteen");
    let afs = free_1g();

    let mut model = AppModel::new();
    model.dispatch(Command::SetProjectName("IncrementalA".to_owned()));
    for r in 0..RACK_COUNT {
        let rack = RackId::clamped(r as u8);
        model.dispatch(Command::SetRackName {
            rack,
            name: format!("RACK_{:02}", r),
        });
    }
    let manifest = afs
        .save_bundle_and_mark(&mut model, &bundle)
        .test("initial save_and_mark")?;
    assert_eq!(manifest.format_version, BUNDLE_FORMAT_VERSION);
    assert_eq!(manifest.chunks.len(), 1 + RACK_COUNT);
    assert_eq!(manifest.project_name, "IncrementalA");
    assert_eq!(manifest.sha256_tree.len(), 64);
    assert_eq!(model.dirty_scenes_mask(), 0);
    let origin = model.loaded_bundle_origin().test("origin recorded")?;
    assert_eq!(
        origin.0,
        fs::canonicalize(&bundle).map_err(|e| format!("canon {e}"))?
    );

    let mut prev_scene_bytes: Vec<Vec<u8>> = Vec::with_capacity(RACK_COUNT);
    for r in 0..RACK_COUNT {
        prev_scene_bytes.push(
            fs::read(bundle.join(scene_filename(r))).map_err(|e| format!("scene read {r}: {e}"))?,
        );
    }

    // Dirty exactly one scene at a time across all 16 scenes and incrementally save.
    for r in 0..RACK_COUNT {
        let rack = RackId::clamped(r as u8);
        model.dispatch(Command::SetRackName {
            rack,
            name: format!("DIRTY_{:02}", r),
        });
        assert_eq!(model.dirty_scenes_mask(), 1u16 << r);
        let m = afs
            .save_bundle_and_mark(&mut model, &bundle)
            .test("incremental save")?;
        assert_eq!(m.chunks.len(), 1 + RACK_COUNT);
        assert_eq!(model.dirty_scenes_mask(), 0);

        let dirty_now =
            fs::read(bundle.join(scene_filename(r))).map_err(|e| format!("scene read: {e}"))?;
        assert_ne!(dirty_now, prev_scene_bytes[r]);
        prev_scene_bytes[r] = dirty_now;
        for (untouched, expected_bytes) in prev_scene_bytes.iter().enumerate() {
            if untouched == r {
                continue;
            }
            let bytes = fs::read(bundle.join(scene_filename(untouched)))
                .map_err(|e| format!("clean scene read: {e}"))?;
            assert_eq!(
                &bytes, expected_bytes,
                "untouched scene {untouched} changed"
            );
        }
        let loaded = AtomicFs::load_bundle(&bundle).test("reload incremental")?;
        assert_eq!(loaded.model.rack(rack).name, format!("DIRTY_{:02}", r));
        assert_eq!(
            loaded
                .model
                .rack(RackId::clamped(((r + 1) % RACK_COUNT) as u8))
                .name,
            if (r + 1) % RACK_COUNT <= r {
                format!("DIRTY_{:02}", (r + 1) % RACK_COUNT)
            } else {
                format!("RACK_{:02}", (r + 1) % RACK_COUNT)
            }
        );
    }

    // Corrupt a clean scene on disk without marking it dirty: hardlink reuse digest check fails
    // and save repairs it from the in-memory model.
    let corrupt_target = bundle.join(scene_filename(4));
    let good_scene = fs::read(&corrupt_target).map_err(|e| format!("read clean: {e}"))?;
    fs::write(&corrupt_target, b"corrupted-scene-bytes").map_err(|e| format!("tamper: {e}"))?;
    model.dispatch(Command::SetBpmX100(13_210));
    assert_eq!(model.dirty_scenes_mask(), 0);
    afs.save_bundle_and_mark(&mut model, &bundle)
        .test("save repairs corrupt clean scene")?;
    let repaired = AtomicFs::load_bundle(&bundle).test("load repaired")?;
    assert_eq!(repaired.model.bpm_x100(), 13_210);
    let healed_scene = fs::read(&corrupt_target).map_err(|e| format!("read healed: {e}"))?;
    assert!(!healed_scene.is_empty());
    assert_eq!(healed_scene.len(), good_scene.len());

    // Corrupt a dirty scene (mark_scene_dirty) then save rewrites it cleanly.
    let rack9 = RackId::from_const(9);
    model.mark_scene_dirty(rack9);
    fs::write(bundle.join(scene_filename(9)), b"bad").map_err(|e| format!("tamper 9: {e}"))?;
    afs.save_bundle_and_mark(&mut model, &bundle)
        .test("save dirty scene after corruption")?;
    let healed9 = AtomicFs::load_bundle(&bundle).test("load repaired 9")?;
    assert_eq!(healed9.model.rack(rack9).name, "DIRTY_09");
    assert_eq!(healed9.manifest.chunks.len(), 17);

    // Plain save_bundle on loaded model carries source/original.prj and source bytes.
    let mut src_model = healed9.model;
    assert_eq!(src_model.project_name(), "IncrementalA");
    src_model.set_source_prj_bytes(Some(b"PIONEER-PRJ-BYTES".to_vec()));
    src_model.dispatch(Command::SetBpmX100(12_900));
    let manifest2 = afs
        .save_bundle(&src_model, &bundle)
        .test("save with source prj")?;
    assert_eq!(manifest2.chunks.len(), 17);
    let archived = fs::read(bundle.join("source").join("original.prj"))
        .map_err(|e| format!("read original.prj: {e}"))?;
    assert_eq!(archived, b"PIONEER-PRJ-BYTES");
    let loaded_src = AtomicFs::load_bundle(&bundle).test("load with source prj")?;
    assert_eq!(
        loaded_src.model.source_prj_bytes(),
        Some(b"PIONEER-PRJ-BYTES".as_slice())
    );
    Ok(())
}

fn save_bpm_bundle(afs: &AtomicFs, path: &Path, name: &str, bpm: u16) -> Result<(), String> {
    let mut model = AppModel::new();
    model.dispatch(Command::SetProjectName(name.to_owned()));
    model.dispatch(Command::SetBpmX100(bpm));
    afs.save_bundle(&model, path).test("save bpm bundle")?;
    Ok(())
}

#[test]
fn wal_commit_marker_mismatch_valid_old_missing_old_and_all_recovery_branches() -> Result<(), String>
{
    let tmp = TempDirGuard::new("wal")?;
    let root = tmp.path();
    let afs = free_1g();
    let base_bpm: u16 = 12_100;
    let new_bpm: u16 = 13_100;

    // 1. Phase-5 cut: marker mismatches live, valid `.old` exists -> restore `.old`.
    let p = root.join("mismatch_old.sixteen");
    save_bpm_bundle(&afs, &p, "MismatchOld", base_bpm)?;
    let mut v2 = AppModel::new();
    v2.dispatch(Command::SetBpmX100(new_bpm));
    assert_eq!(
        afs.save_bundle_with_fault(&v2, &p, FaultHook::FailAfterPhase5RenameNew)
            .err(),
        Some(BundleError::InjectedFault(
            FaultHook::FailAfterPhase5RenameNew
        ))
    );
    assert!(fs::read(p.join("manifest.cbor")).is_ok());
    fs::write(p.join("manifest.cbor"), b"corrupt-live").map_err(|e| format!("tamper: {e}"))?;
    let rec = AtomicFs::recover(&p).test("recover mismatch with old")?;
    assert_eq!(rec.outcome, RecoveryOutcome::RestoredFromOld);
    assert!(rec.needs_disk_check);
    assert_eq!(rec.orphan_paths.len(), 1);
    assert!(rec.orphan_paths[0].exists());
    assert_eq!(
        AtomicFs::load_bundle(&p)
            .test("load restored old")?
            .model
            .bpm_x100(),
        base_bpm
    );

    // 2. Same state, but `.old` missing -> quarantine corrupt live.
    let p = root.join("mismatch_no_old.sixteen");
    save_bpm_bundle(&afs, &p, "MismatchNoOld", base_bpm)?;
    assert_eq!(
        afs.save_bundle_with_fault(&v2, &p, FaultHook::FailAfterPhase5RenameNew)
            .err(),
        Some(BundleError::InjectedFault(
            FaultHook::FailAfterPhase5RenameNew
        ))
    );
    fs::remove_dir_all(root.join("mismatch_no_old.sixteen.old"))
        .map_err(|e| format!("rm old: {e}"))?;
    fs::write(p.join("manifest.cbor"), b"corrupt-live").map_err(|e| format!("tamper: {e}"))?;
    let rec = AtomicFs::recover(&p).test("recover mismatch no old")?;
    assert_eq!(rec.outcome, RecoveryOutcome::QuarantinedStaging);
    assert_eq!(rec.orphan_paths.len(), 1);
    assert!(rec.orphan_paths[0].exists());
    assert!(!p.exists());
    assert!(!root.join("mismatch_no_old.sixteen.B.commit").exists());

    // 3. Phase-3 cut: marker + staging, live missing -> roll forward staging.
    let p = root.join("roll_forward.sixteen");
    save_bpm_bundle(&afs, &p, "RollFwd", base_bpm)?;
    assert_eq!(
        afs.save_bundle_with_fault(&v2, &p, FaultHook::FailAfterPhase3CommitMarker)
            .err(),
        Some(BundleError::InjectedFault(
            FaultHook::FailAfterPhase3CommitMarker
        ))
    );
    fs::remove_dir_all(&p).map_err(|e| format!("rm live: {e}"))?;
    let rec = AtomicFs::recover(&p).test("recover staging-only roll forward")?;
    assert_eq!(rec.outcome, RecoveryOutcome::RolledForward);
    assert!(rec.orphan_paths.is_empty());
    assert_eq!(
        AtomicFs::load_bundle(&p)
            .test("load rolled forward")?
            .model
            .bpm_x100(),
        new_bpm
    );

    // 4. Phase-3 cut + stray `.old`: staging matches marker, live+old exist -> torn rename.
    let p = root.join("torn_phase4.sixteen");
    save_bpm_bundle(&afs, &p, "Torn4", base_bpm)?;
    assert_eq!(
        afs.save_bundle_with_fault(&v2, &p, FaultHook::FailAfterPhase3CommitMarker)
            .err(),
        Some(BundleError::InjectedFault(
            FaultHook::FailAfterPhase3CommitMarker
        ))
    );
    copy_dir_recursive(&p, &root.join("torn_phase4.sixteen.old"))?;
    let rec = AtomicFs::recover(&p).test("recover torn phase4")?;
    assert_eq!(rec.outcome, RecoveryOutcome::TornRenameQuarantined);
    assert!(rec.needs_disk_check);
    assert_eq!(rec.orphan_paths.len(), 2);
    for orphan in &rec.orphan_paths {
        assert!(orphan.exists());
    }
    assert_eq!(
        AtomicFs::load_bundle(&p)
            .test("load torn phase4")?
            .model
            .bpm_x100(),
        new_bpm
    );

    // 5. Phase-5 cut + duplicate staging matching live marker: torn rename quarantine.
    let p = root.join("torn_phase5.sixteen");
    save_bpm_bundle(&afs, &p, "Torn5", base_bpm)?;
    assert_eq!(
        afs.save_bundle_with_fault(&v2, &p, FaultHook::FailAfterPhase5RenameNew)
            .err(),
        Some(BundleError::InjectedFault(
            FaultHook::FailAfterPhase5RenameNew
        ))
    );
    copy_dir_recursive(&p, &root.join("torn_phase5.sixteen.staging"))?;
    let rec = AtomicFs::recover(&p).test("recover torn phase5")?;
    assert_eq!(rec.outcome, RecoveryOutcome::TornRenameQuarantined);
    assert_eq!(rec.orphan_paths.len(), 2);
    assert_eq!(
        AtomicFs::load_bundle(&p)
            .test("load torn phase5")?
            .model
            .bpm_x100(),
        new_bpm
    );

    // 6. Phase-3 cut, staging corrupted, live old valid -> quarantine staging, preserve live.
    let p = root.join("quarantine_staging_keep_live.sixteen");
    save_bpm_bundle(&afs, &p, "KeepLive", base_bpm)?;
    assert_eq!(
        afs.save_bundle_with_fault(&v2, &p, FaultHook::FailAfterPhase3CommitMarker)
            .err(),
        Some(BundleError::InjectedFault(
            FaultHook::FailAfterPhase3CommitMarker
        ))
    );
    fs::write(
        root.join("quarantine_staging_keep_live.sixteen.staging")
            .join("manifest.cbor"),
        b"corrupt-staging",
    )
    .map_err(|e| format!("tamper staging: {e}"))?;
    let rec = AtomicFs::recover(&p).test("recover staging corrupt preserve live")?;
    assert_eq!(rec.outcome, RecoveryOutcome::QuarantinedStaging);
    assert_eq!(rec.orphan_paths.len(), 1);
    assert_eq!(
        AtomicFs::load_bundle(&p)
            .test("load preserved live")?
            .model
            .bpm_x100(),
        base_bpm
    );

    // 7. Phase-5 cut: live matches marker, `.old` present -> cleaned after commit.
    let p = root.join("cleaned_after_commit.sixteen");
    save_bpm_bundle(&afs, &p, "CleanAfter", base_bpm)?;
    assert_eq!(
        afs.save_bundle_with_fault(&v2, &p, FaultHook::FailAfterPhase5RenameNew)
            .err(),
        Some(BundleError::InjectedFault(
            FaultHook::FailAfterPhase5RenameNew
        ))
    );
    let rec = AtomicFs::recover(&p).test("recover cleaned after commit")?;
    assert_eq!(rec.outcome, RecoveryOutcome::CleanedAfterCommit);
    assert!(!root.join("cleaned_after_commit.sixteen.old").exists());
    assert_eq!(
        AtomicFs::load_bundle(&p)
            .test("load cleaned after commit")?
            .model
            .bpm_x100(),
        new_bpm
    );

    // 8. Commit marker with old only (live/staging missing) -> restore old.
    let p = root.join("restore_old_only.sixteen");
    save_bpm_bundle(
        &afs,
        &root.join("restore_old_only.sixteen.old"),
        "RestoreOld",
        base_bpm,
    )?;
    write_bytes(root, "restore_old_only.sixteen.B.commit", b"garbage-marker")?;
    let rec = AtomicFs::recover(&p).test("recover old-only with marker")?;
    assert_eq!(rec.outcome, RecoveryOutcome::RestoredFromOld);
    assert!(!root.join("restore_old_only.sixteen.B.commit").exists());
    assert_eq!(
        AtomicFs::load_bundle(&p)
            .test("load restored old-only")?
            .model
            .bpm_x100(),
        base_bpm
    );

    // 9. Commit marker alone (no live/staging/old) -> cleaned after commit.
    let p = root.join("marker_only.sixteen");
    write_bytes(root, "marker_only.sixteen.B.commit", b"v1\nstep=commit\n")?;
    let rec = AtomicFs::recover(&p).test("recover marker only")?;
    assert_eq!(rec.outcome, RecoveryOutcome::CleanedAfterCommit);
    assert!(!root.join("marker_only.sixteen.B.commit").exists());

    // 10. No commit marker: staging + live + old -> quarantine both, preserve live.
    let p = root.join("no_commit_orphans.sixteen");
    save_bpm_bundle(&afs, &p, "NoCommit", base_bpm)?;
    copy_dir_recursive(&p, &root.join("no_commit_orphans.sixteen.old"))?;
    write_bytes(
        &root.join("no_commit_orphans.sixteen.staging"),
        "partial.txt",
        b"x",
    )?;
    let rec = AtomicFs::recover(&p).test("recover no-commit staging+old")?;
    assert_eq!(rec.outcome, RecoveryOutcome::QuarantinedStaging);
    assert_eq!(rec.orphan_paths.len(), 2);
    assert!(!root.join("no_commit_orphans.sixteen.staging").exists());
    assert!(!root.join("no_commit_orphans.sixteen.old").exists());
    assert!(p.exists());

    // 11. No commit marker: old exists, live missing -> restore old.
    let p = root.join("no_commit_restore.sixteen");
    save_bpm_bundle(
        &afs,
        &root.join("no_commit_restore.sixteen.old"),
        "NoCommitRestore",
        base_bpm,
    )?;
    let rec = AtomicFs::recover(&p).test("recover no-commit old-only")?;
    assert_eq!(rec.outcome, RecoveryOutcome::RestoredFromOld);
    assert!(p.exists());

    // 12. No commit marker: only old+live+staging? already; only staging -> quarantined.
    let p = root.join("no_commit_staging_only.sixteen");
    write_bytes(
        &root.join("no_commit_staging_only.sixteen.staging"),
        "x",
        b"y",
    )?;
    let rec = AtomicFs::recover(&p).test("recover no-commit staging-only")?;
    assert_eq!(rec.outcome, RecoveryOutcome::QuarantinedStaging);
    assert_eq!(rec.orphan_paths.len(), 1);

    // 13. No commit marker and nothing present -> NoAction.
    let p = root.join("clean_none.sixteen");
    let rec = AtomicFs::recover(&p).test("recover clean none")?;
    assert_eq!(rec.outcome, RecoveryOutcome::NoAction);
    assert!(rec.orphan_paths.is_empty());

    // 14. Malformed commit marker variants with staging + live => invalid marker isolates staging.
    let bad_markers: [&[u8]; 12] = [
        b"v2\nstep=commit\nmanifest_crc32c=00000000\nmanifest_sha256=0000000000000000000000000000000000000000000000000000000000000000\n",
        b"v1\nstep=rollback\nmanifest_crc32c=00000000\nmanifest_sha256=0000000000000000000000000000000000000000000000000000000000000000\n",
        b"v1\nstep=commit\nmanifest_crc32c=0000000\nmanifest_sha256=0000000000000000000000000000000000000000000000000000000000000000\n",
        b"v1\nstep=commit\nmanifest_crc32c=zzzzzzzz\nmanifest_sha256=0000000000000000000000000000000000000000000000000000000000000000\n",
        b"v1\nstep=commit\nmanifest_crc32c=00000000\nmanifest_sha256=0000\n",
        b"v1\nstep=commit\nmanifest_crc32c=00000000\nmanifest_sha256=gggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggg\n",
        b"v1\nstep=commit\nunknown=1\n",
        b"v1\nno_equals_sign\n",
        b"v1\nstep=commit\nmanifest_crc32c=00000000\n",
        b"v1\r\nstep=commit\nmanifest_crc32c=00000000\nmanifest_sha256=0000000000000000000000000000000000000000000000000000000000000000\n",
        b"v1\nstep=commit\nmanifest_crc32c=00000000\nmanifest_sha256=0000000000000000000000000000000000000000000000000000000000000000\nextra\n",
        b"v1\nstep=commit\nmanifest_crc32c=00000000\nmanifest_sha256=0000000000000000000000000000000000000000000000000000000000000000\n../evil\n",
    ];
    for (idx, marker) in bad_markers.iter().enumerate() {
        let name = format!("bad_marker_{idx}.sixteen");
        let p = root.join(&name);
        save_bpm_bundle(&afs, &p, "BadMarker", base_bpm)?;
        write_bytes(
            &root.join(format!("{name}.staging")),
            "manifest.cbor",
            b"staging",
        )?;
        write_bytes(root, &format!("{name}.B.commit"), marker)?;
        let rec = AtomicFs::recover(&p).test("recover bad marker")?;
        assert_eq!(rec.outcome, RecoveryOutcome::QuarantinedStaging);
        assert_eq!(rec.orphan_paths.len(), 1);
        assert!(!root.join(format!("{name}.B.commit")).exists());
        let loaded = AtomicFs::load_bundle(&p).test("load live after bad marker")?;
        assert_eq!(loaded.model.bpm_x100(), base_bpm);
    }

    // Invalid marker bytes: NUL, invalid UTF-8, and slash/path traversal.
    for (idx, marker) in [
        b"v1\n\0\n".as_slice(),
        b"\xff\xfe".as_slice(),
        b"v1/../../etc\n".as_slice(),
        b"v1\\evil\n".as_slice(),
    ]
    .iter()
    .enumerate()
    {
        let name = format!("bad_marker_bytes_{idx}.sixteen");
        let p = root.join(&name);
        write_bytes(&root.join(format!("{name}.staging")), "x", b"y")?;
        write_bytes(root, &format!("{name}.B.commit"), marker)?;
        let rec = AtomicFs::recover(&p).test("recover bad marker bytes")?;
        assert_eq!(rec.outcome, RecoveryOutcome::QuarantinedStaging);
        assert!(!root.join(format!("{name}.B.commit")).exists());
    }

    Ok(())
}

#[test]
fn free_space_floor_carry_over_errors_orphan_uniqueness_and_stage_lock() -> Result<(), String> {
    let tmp = TempDirGuard::new("policy")?;
    let root = tmp.path();

    // Free-space floor: 200 MiB < 256 MiB minimum -> refused before any write.
    let low = free_fs(200 * 1024 * 1024);
    let mut model = AppModel::new();
    model.dispatch(Command::SetProjectName("LowSpace".to_owned()));
    let p = root.join("low_space.sixteen");
    match must_err(low.save_bundle(&model, &p), "insufficient space")? {
        BundleError::InsufficientSpace {
            available,
            required,
        } => {
            assert_eq!(available, 200 * 1024 * 1024);
            assert!(required >= EMMC_MIN_FREE_BYTES);
        }
        other => return Err(format!("unexpected error: {other:?}")),
    }
    assert!(!p.exists());

    // Exact floor still fails because staged chunk bytes are added on top.
    let exact = free_fs(EMMC_MIN_FREE_BYTES);
    assert!(matches!(
        exact.save_bundle(&model, &p),
        Err(BundleError::InsufficientSpace { .. })
    ));

    // Sufficient free space succeeds and StageLock blocks both save and load_into.
    let afs = free_1g();
    afs.save_bundle(&model, &p).test("save with headroom")?;
    let manifest = model.dirty_scenes_mask();
    assert_eq!(manifest, u16::MAX);
    model.dispatch(Command::SetStageLock(true));
    assert_eq!(
        afs.save_bundle(&model, &p).err(),
        Some(BundleError::StageLockActive)
    );
    assert_eq!(
        AtomicFs::load_bundle_into(&mut model, &p).err(),
        Some(BundleError::StageLockActive)
    );
    model.dispatch(Command::SetStageLock(false));
    afs.save_bundle(&model, &p).test("unlocked save")?;
    let loaded_into = AtomicFs::load_bundle_into(&mut model, &p).test("unlocked load into")?;
    assert_eq!(loaded_into.model.project_name(), "LowSpace");

    // Carry-over of samples/assets + source/original.prj across saves.
    let carry = root.join("carry.sixteen");
    let mut cm = AppModel::new();
    cm.set_source_prj_bytes(Some(b"PRJDATA".to_vec()));
    afs.save_bundle(&cm, &carry).test("init carry bundle")?;
    write_bytes(&carry.join("samples"), "kick.wav", b"KICKBYTES")?;
    write_bytes(&carry.join("plugins"), "fx.clap", b"CLAPBYTES")?;
    cm.dispatch(Command::SetBpmX100(14_000));
    afs.save_bundle(&cm, &carry).test("save carry bundle")?;
    assert_eq!(
        fs::read(carry.join("samples").join("kick.wav"))
            .map_err(|e| format!("read carried sample: {e}"))?,
        b"KICKBYTES"
    );
    assert_eq!(
        fs::read(carry.join("plugins").join("fx.clap"))
            .map_err(|e| format!("read carried plugin: {e}"))?,
        b"CLAPBYTES"
    );
    assert_eq!(
        fs::read(carry.join("source").join("original.prj"))
            .map_err(|e| format!("read carried prj: {e}"))?,
        b"PRJDATA"
    );

    // Carry-over structural errors: samples replaced by regular file; symlink inside subdir.
    let bad_sub = root.join("bad_sub.sixteen");
    afs.save_bundle(&cm, &bad_sub).test("init bad_sub")?;
    fs::remove_dir_all(bad_sub.join("samples")).map_err(|e| format!("rm samples: {e}"))?;
    write_bytes(&bad_sub, "samples", b"not-a-dir")?;
    assert_eq!(
        afs.save_bundle(&cm, &bad_sub).err(),
        Some(BundleError::NotADirectory)
    );
    let sym_sub = root.join("sym_sub.sixteen");
    fs::remove_dir_all(&bad_sub).map_err(|e| format!("rm bad_sub: {e}"))?;
    afs.save_bundle(&cm, &sym_sub).test("init sym_sub")?;
    std::os::unix::fs::symlink(
        Path::new("target.wav"),
        sym_sub.join("samples").join("link"),
    )
    .map_err(|e| format!("symlink sample: {e}"))?;
    assert_eq!(
        afs.save_bundle(&cm, &sym_sub).err(),
        Some(BundleError::SymlinkNotAllowed)
    );

    // Legacy rack file rejection inside live bundle on save and load.
    let legacy = root.join("legacy_live.sixteen");
    afs.save_bundle(&cm, &legacy).test("init legacy")?;
    write_bytes(&legacy, "RACK-02.CBOR", b"x")?;
    assert_eq!(
        afs.save_bundle(&cm, &legacy).err(),
        Some(BundleError::SchemaConflict("RACK-02.CBOR".to_owned()))
    );
    assert_eq!(
        AtomicFs::load_bundle(&legacy).err(),
        Some(BundleError::SchemaConflict("RACK-02.CBOR".to_owned()))
    );

    // Orphan naming uniqueness across repeated staging leftovers.
    let orphan_bundle = root.join("orphan_unique.sixteen");
    let mut seen = Vec::new();
    for i in 0..4 {
        write_bytes(
            &root.join("orphan_unique.sixteen.staging"),
            "partial.txt",
            format!("partial-{i}").as_bytes(),
        )?;
        let rec = AtomicFs::recover(&orphan_bundle).test("recover staging for orphan")?;
        assert_eq!(rec.orphan_paths.len(), 1);
        let orphan = &rec.orphan_paths[0];
        assert!(orphan.exists());
        let name = orphan
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .test("orphan file name")?;
        assert!(name.starts_with("orphan_unique.sixteen.B.orphan-"));
        assert!(!seen.contains(&name), "duplicate orphan name {name}");
        seen.push(name);
    }
    assert_eq!(seen.len(), 4);

    // validate_bundle_path and path helpers.
    assert_eq!(
        validate_bundle_path(Path::new("")).err(),
        Some(BundleError::InvalidPath)
    );
    assert_eq!(
        validate_bundle_path(Path::new("bad\0name")).err(),
        Some(BundleError::InvalidPath)
    );
    assert_eq!(
        validate_bundle_path(Path::new("/")).err(),
        Some(BundleError::InvalidPath)
    );
    assert_eq!(
        validate_bundle_path(Path::new("a/../b")).err(),
        Some(BundleError::InvalidPath)
    );
    assert_eq!(
        validate_bundle_path(Path::new("/dev/anything")).err(),
        Some(BundleError::ForbiddenPath)
    );
    assert_eq!(
        validate_bundle_path(Path::new("/sys/class/x")).err(),
        Some(BundleError::ForbiddenPath)
    );
    assert_eq!(
        validate_bundle_path(Path::new("/proc/self/x")).err(),
        Some(BundleError::ForbiddenPath)
    );
    assert!(validate_bundle_path(Path::new("relative/dev/bundle.sixteen")).is_ok());
    assert!(validate_bundle_path(Path::new("/tmp/ok.sixteen")).is_ok());

    assert!(!is_safe_rel_asset_path(""));
    assert!(!is_safe_rel_asset_path(&"a".repeat(513)));
    assert!(!is_safe_rel_asset_path("/abs/path.wav"));
    assert!(!is_safe_rel_asset_path("\\abs\\path.wav"));
    assert!(!is_safe_rel_asset_path("a\0b.wav"));
    assert!(!is_safe_rel_asset_path("a//b.wav"));
    assert!(!is_safe_rel_asset_path("a/../b.wav"));
    assert!(!is_safe_rel_asset_path("./a.wav"));
    assert!(is_safe_rel_asset_path("samples/kick.wav"));
    assert!(is_safe_rel_asset_path("a.wav"));

    let empty_dir = root.join("no_legacy");
    fs::create_dir_all(&empty_dir).map_err(|e| format!("mkdir: {e}"))?;
    check_no_legacy_rack_files(&empty_dir).test("no legacy files")?;
    assert!(check_not_readonly_mount(&empty_dir).is_ok());

    // Manifest tamper coverage on a valid v2 bundle.
    let mut tam = AppModel::new();
    tam.dispatch(Command::SetProjectName("Tamper".to_owned()));
    let tam_path = root.join("tamper.sixteen");
    afs.save_bundle(&tam, &tam_path).test("save tamper base")?;
    let manifest_raw =
        fs::read(tam_path.join("manifest.cbor")).map_err(|e| format!("read manifest: {e}"))?;
    let manifest_val = decode_cbor(&manifest_raw).map_err(|e| format!("decode manifest: {e}"))?;

    // Wrong magic -> InvalidMagic.
    let bad_magic = edit_manifest(&manifest_val, "magic", cbor_text("BADMAG"))?;
    write_bytes(&tam_path, "manifest.cbor", &encode_val(&bad_magic)?)?;
    assert_eq!(
        AtomicFs::load_bundle(&tam_path).err(),
        Some(BundleError::InvalidMagic)
    );

    // Wrong format_version -> UnsupportedFormatVersion(3).
    let bad_ver = edit_manifest(&manifest_val, "format_version", cbor_u64(3))?;
    write_bytes(&tam_path, "manifest.cbor", &encode_val(&bad_ver)?)?;
    assert_eq!(
        AtomicFs::load_bundle(&tam_path).err(),
        Some(BundleError::UnsupportedFormatVersion(3))
    );

    // Missing magic -> MissingField("magic").
    let missing_magic = remove_manifest_key(&manifest_val, "magic")?;
    write_bytes(&tam_path, "manifest.cbor", &encode_val(&missing_magic)?)?;
    assert_eq!(
        AtomicFs::load_bundle(&tam_path).err(),
        Some(BundleError::MissingField("magic"))
    );

    // Bad sha256_tree hex -> InvalidFieldValue("sha256_tree").
    let bad_tree = edit_manifest(&manifest_val, "sha256_tree", cbor_text("not-hex"))?;
    write_bytes(&tam_path, "manifest.cbor", &encode_val(&bad_tree)?)?;
    assert_eq!(
        AtomicFs::load_bundle(&tam_path).err(),
        Some(BundleError::InvalidFieldValue("sha256_tree"))
    );

    // Bad chunk digest list (missing scene-05 chunk) -> MissingFile("scene-05.cbor").
    let missing_chunk_manifest = drop_chunk_from_manifest(&manifest_val, "scene-05.cbor")?;
    write_bytes(
        &tam_path,
        "manifest.cbor",
        &encode_val(&missing_chunk_manifest)?,
    )?;
    assert_eq!(
        AtomicFs::load_bundle(&tam_path).err(),
        Some(BundleError::MissingFile("scene-05.cbor".to_owned()))
    );

    // Corrupt scene-NN.cbor -> ChecksumMismatch.
    write_bytes(&tam_path, "manifest.cbor", &manifest_raw)?;
    fs::write(tam_path.join(scene_filename(6)), b"broken-scene")
        .map_err(|e| format!("tamper scene: {e}"))?;
    assert_eq!(
        AtomicFs::load_bundle(&tam_path).err(),
        Some(BundleError::ChecksumMismatch {
            path: "scene-07.cbor".to_owned()
        })
    );

    // Missing project.cbor -> MissingFile("project.cbor").
    let missing_proj = root.join("missing_project.sixteen");
    afs.save_bundle(&tam, &missing_proj)
        .test("save missing_project")?;
    fs::remove_file(missing_proj.join("project.cbor")).map_err(|e| format!("rm project: {e}"))?;
    assert_eq!(
        AtomicFs::load_bundle(&missing_proj).err(),
        Some(BundleError::MissingFile("project.cbor".to_owned()))
    );

    // Tampered chunk hash (valid field types, wrong sha) -> ChecksumMismatch.
    let mut bad_sha_manifest = manifest_val.clone();
    if let CborValue::Map(entries) = &mut bad_sha_manifest {
        for (k, v) in entries.iter_mut() {
            if k.as_text() == Some("chunks") {
                if let CborValue::Array(items) = v {
                    for item in items.iter_mut() {
                        if let CborValue::Map(cmap) = item {
                            let is_project = cmap.iter().any(|(ck, cv)| {
                                ck.as_text() == Some("path") && cv.as_text() == Some("project.cbor")
                            });
                            if is_project {
                                for (ck, cv) in cmap.iter_mut() {
                                    if ck.as_text() == Some("sha256") {
                                        *cv = cbor_text(&"a".repeat(64));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    write_bytes(&tam_path, "manifest.cbor", &encode_val(&bad_sha_manifest)?)?;
    assert_eq!(
        AtomicFs::load_bundle(&tam_path).err(),
        Some(BundleError::ChecksumMismatch {
            path: "project.cbor".to_owned()
        })
    );

    // Restore original manifest; validate BUNDLE_MAGIC is the expected v2 identifier.
    assert_eq!(BUNDLE_MAGIC, "SP16V3");
    let _ = write_bytes(&tam_path, "manifest.cbor", &manifest_raw);

    Ok(())
}

fn edit_manifest(manifest: &CborValue, key: &str, value: CborValue) -> Result<CborValue, String> {
    let Some(entries) = manifest.as_map() else {
        return Err("manifest not a map".to_owned());
    };
    let mut out = Vec::with_capacity(entries.len());
    let mut found = false;
    for (k, v) in entries {
        if k.as_text() == Some(key) {
            out.push((k.clone(), value.clone()));
            found = true;
        } else {
            out.push((k.clone(), v.clone()));
        }
    }
    if !found {
        return Err(format!("manifest key {key} missing"));
    }
    Ok(CborValue::Map(out))
}

fn remove_manifest_key(manifest: &CborValue, key: &str) -> Result<CborValue, String> {
    let Some(entries) = manifest.as_map() else {
        return Err("manifest not a map".to_owned());
    };
    Ok(CborValue::Map(
        entries
            .iter()
            .filter(|(k, _)| k.as_text() != Some(key))
            .cloned()
            .collect(),
    ))
}

fn drop_chunk_from_manifest(manifest: &CborValue, path: &str) -> Result<CborValue, String> {
    let Some(entries) = manifest.as_map() else {
        return Err("manifest not a map".to_owned());
    };
    let mut out = Vec::with_capacity(entries.len());
    for (k, v) in entries {
        if k.as_text() == Some("chunks") {
            if let CborValue::Array(items) = v {
                let filtered: Vec<CborValue> = items
                    .iter()
                    .filter(|item| {
                        let Some(m) = item.as_map() else {
                            return true;
                        };
                        !m.iter().any(|(ck, cv)| {
                            ck.as_text() == Some("path") && cv.as_text() == Some(path)
                        })
                    })
                    .cloned()
                    .collect();
                out.push((k.clone(), CborValue::Array(filtered)));
            } else {
                out.push((k.clone(), v.clone()));
            }
        } else {
            out.push((k.clone(), v.clone()));
        }
    }
    Ok(CborValue::Map(out))
}
