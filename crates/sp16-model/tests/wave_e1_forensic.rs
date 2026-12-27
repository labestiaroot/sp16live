//! Phase E Wave E1 forensic QA (T2.6 + T7.1):
//! - Real binary `"vltrgzip"` `.prj` import (synthesized zlib-compressed payload).
//! - Cross-bundle `save_bundle` origin protection (saving bundle B never corrupts bundle A).

#![allow(clippy::expect_used)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use sp16_core::{RackId, TrackId};
use sp16_model::{
    decode_pioneer_binary_prj, encode_pioneer_binary_prj, import_pioneer_prj,
    zlib_compress_vltrgzip, AppModel, AtomicFs, Command, PRJ_MAX_INFLATE_BYTES,
};

static SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(label: &str) -> Self {
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "sp16_e1_model_{label}_{}_{seq}",
            std::process::id()
        ));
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

fn sample_model(name: &str, bpm_x100: u16, sample_id: &str) -> AppModel {
    let mut model = AppModel::new();
    model.dispatch(Command::SetProjectName(name.to_owned()));
    model.dispatch(Command::SetBpmX100(bpm_x100));
    model.dispatch(Command::SetTrackSample {
        rack: RackId::ZERO,
        track: TrackId::ZERO,
        sample_id: Some(sample_id.to_owned()),
    });
    model.dispatch(Command::SetTrackName {
        rack: RackId::ZERO,
        track: TrackId::ZERO,
        name: "Kick".to_owned(),
    });
    model
}

#[test]
fn e1_real_vltrgzip_binary_prj_import_roundtrip() {
    let dir = TempDirGuard::new("vltrgzip");
    let src = sample_model("E1Vltr", 13_200, "samples/kick.wav");

    let (encoded, _report) = encode_pioneer_binary_prj(&src).expect("encode binary prj");
    assert!(
        encoded.starts_with(b"vltrgzip"),
        "encoded Pioneer binary .prj must start with vltrgzip magic"
    );

    // Synthesize a real vltrgzip payload by re-wrapping the inner zlib stream through
    // the public vltrgzip compressor (real zlib-compressed container path).
    let inner = encoded[8..].to_vec();
    let raw_vt =
        sp16_model::zlib_decompress(&inner, PRJ_MAX_INFLATE_BYTES).expect("decompress inner zlib");
    let synthesized = zlib_compress_vltrgzip(&raw_vt);
    assert!(synthesized.starts_with(b"vltrgzip"));
    assert_ne!(synthesized.len(), 8, "payload must contain compressed body");

    fs::create_dir_all(dir.path()).expect("create temp dir");
    let prj_path = dir.path().join("E1Vltr.prj");
    fs::write(&prj_path, &synthesized).expect("write synthesized vltrgzip prj");

    let imported = import_pioneer_prj(&prj_path).expect("import synthesized vltrgzip prj");
    assert_eq!(imported.project_name(), "E1Vltr");
    assert_eq!(imported.bpm_x100(), 13_200);
    assert_eq!(
        imported
            .track(RackId::ZERO, TrackId::ZERO)
            .sample_id
            .as_deref(),
        Some("samples/kick.wav")
    );
    assert_eq!(
        imported.track(RackId::ZERO, TrackId::ZERO).name.as_str(),
        "Kick"
    );

    // Also verify direct bytes decode path accepts the same real vltrgzip payload.
    let decoded = decode_pioneer_binary_prj(&synthesized, PRJ_MAX_INFLATE_BYTES)
        .expect("decode synthesized vltrgzip bytes");
    assert_eq!(decoded.project_name(), "E1Vltr");
    assert_eq!(decoded.bpm_x100(), 13_200);
}

#[test]
fn e1_save_bundle_origin_protection_never_overwrites_other_bundle() {
    let dir = TempDirGuard::new("origin");
    let bundle_a = dir.path().join("ProjectA.sixteen");
    let bundle_b = dir.path().join("ProjectB.sixteen");
    let afs = AtomicFs::new();

    let mut model_a = sample_model("ProjectA", 12_000, "samples/a.wav");
    let _manifest_a = afs
        .save_bundle_and_mark(&mut model_a, &bundle_a)
        .expect("save bundle A");
    let a_project = fs::read(bundle_a.join("project.cbor")).expect("read A project");
    let a_scene0 = fs::read(bundle_a.join("scene-01.cbor")).expect("read A scene-01");
    let a_manifest = fs::read(bundle_a.join("manifest.cbor")).expect("read A manifest");

    // Mutate model and save as bundle B while model still carries A's origin.
    model_a.dispatch(Command::SetProjectName("ProjectB".to_owned()));
    model_a.dispatch(Command::SetBpmX100(14_500));
    model_a.dispatch(Command::SetTrackSample {
        rack: RackId::ZERO,
        track: TrackId::ZERO,
        sample_id: Some("samples/b.wav".to_owned()),
    });
    let _manifest_b = afs
        .save_bundle_and_mark(&mut model_a, &bundle_b)
        .expect("save bundle B");
    // Simulate a stale/foreign origin pointing at A: saving B must still write B fully
    // and must never mutate A's committed files.
    let mut model_b = sample_model("ProjectB2", 15_000, "samples/b2.wav");
    model_b.set_loaded_bundle_origin(
        model_a
            .loaded_bundle_origin()
            .map(|(p, sha)| (p.to_path_buf(), sha)),
    );
    let _manifest_b2 = afs
        .save_bundle_and_mark(&mut model_b, &bundle_b)
        .expect("save bundle B2 with foreign origin");

    // Bundle A must remain byte-identical.
    assert_eq!(
        a_project,
        fs::read(bundle_a.join("project.cbor")).expect("read A project after B")
    );
    assert_eq!(
        a_scene0,
        fs::read(bundle_a.join("scene-01.cbor")).expect("read A scene after B")
    );
    assert_eq!(
        a_manifest,
        fs::read(bundle_a.join("manifest.cbor")).expect("read A manifest after B")
    );

    // Bundle B must contain B's data, not A's.
    let loaded_b = AtomicFs::load_bundle(&bundle_b).expect("load bundle B");
    assert_eq!(loaded_b.model.project_name(), "ProjectB2");
    assert_eq!(loaded_b.model.bpm_x100(), 15_000);
    assert_eq!(
        loaded_b
            .model
            .track(RackId::ZERO, TrackId::ZERO)
            .sample_id
            .as_deref(),
        Some("samples/b2.wav")
    );

    // Bundle A still loads as original.
    let loaded_a = AtomicFs::load_bundle(&bundle_a).expect("load bundle A");
    assert_eq!(loaded_a.model.project_name(), "ProjectA");
    assert_eq!(loaded_a.model.bpm_x100(), 12_000);
    assert_eq!(
        loaded_a
            .model
            .track(RackId::ZERO, TrackId::ZERO)
            .sample_id
            .as_deref(),
        Some("samples/a.wav")
    );
}
