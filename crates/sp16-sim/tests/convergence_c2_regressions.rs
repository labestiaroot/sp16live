#![forbid(unsafe_code)]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

//! Convergence C2 hardening regression tests (executable, zero static source-string checks).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command as ProcessCommand;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

use sp16_audio::{ClapPluginKind, ClapProcessor, ClapQuarantineLedger, ClapQuarantineReason};
use sp16_core::{BudgetError, BudgetPool, MemoryBudget};
use sp16_dsp::{ModSource, ModSourcesInput, WsolaStretcher, BLOCK_FRAMES};
use sp16_model::{
    export_pioneer_binary_prj, export_pioneer_sp16_zip, AppModel, AtomicFs, BundleError, Command,
    PrjError,
};

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("sp16live_c2_reg_{tag}_{}_{id}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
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

#[test]
fn c2_b01_wsola_stretcher_shortened_slice_no_oob_panic() {
    let mut src_l = [0.0_f32; 512];
    let mut src_r = [0.0_f32; 512];
    for i in 0..512 {
        let phase = (i as f32) * 0.08;
        src_l[i] = phase.sin() * 0.7;
        src_r[i] = (phase * 1.25).cos() * 0.6;
    }

    // Unity pitch (sample_at_region path in find_best_delta).
    let mut stretcher = WsolaStretcher::new();
    stretcher.trigger(0, 4096, true);
    stretcher.set_time_stretch(1.5);

    let mut out_l = [0.0_f32; BLOCK_FRAMES];
    let mut out_r = [0.0_f32; BLOCK_FRAMES];
    let mut non_zero_samples = 0usize;
    for _ in 0..20 {
        let rendered = stretcher.process_block(&src_l, &src_r, &mut out_l, &mut out_r);
        assert_eq!(rendered, BLOCK_FRAMES);
        for (&l, &r) in out_l.iter().zip(out_r.iter()) {
            assert!(l.is_finite(), "non-finite left sample: {l}");
            assert!(r.is_finite(), "non-finite right sample: {r}");
            if l.abs() > 1.0e-5 || r.abs() > 1.0e-5 {
                non_zero_samples += 1;
            }
        }
    }
    assert!(
        non_zero_samples > 0,
        "WSOLA should produce non-silent finite audio"
    );

    // Non-unity pitch (hermite_at_region path in find_best_delta).
    let mut pitched = WsolaStretcher::new();
    pitched.trigger(0, 4096, true);
    pitched.set_time_stretch(1.25);
    pitched.set_pitch_ratio(1.35);
    for _ in 0..20 {
        let rendered = pitched.process_block(&src_l, &src_r, &mut out_l, &mut out_r);
        assert_eq!(rendered, BLOCK_FRAMES);
        for (&l, &r) in out_l.iter().zip(out_r.iter()) {
            assert!(l.is_finite(), "non-finite pitched left sample: {l}");
            assert!(r.is_finite(), "non-finite pitched right sample: {r}");
        }
    }
}

struct DropTrackingClapProcessor {
    quarantined_called: Arc<AtomicBool>,
    dropped: Arc<AtomicBool>,
}

impl ClapProcessor for DropTrackingClapProcessor {
    fn plugin_id(&self) -> &str {
        "org.sp16live.test.c2_b02_mock"
    }

    fn kind(&self) -> ClapPluginKind {
        ClapPluginKind::Effect
    }

    fn process(
        &mut self,
        _left: &mut [f32; BLOCK_FRAMES],
        _right: &mut [f32; BLOCK_FRAMES],
        _remote_controls: &[f32; 6],
    ) {
    }

    fn on_quarantined(&mut self) {
        self.quarantined_called.store(true, Ordering::SeqCst);
    }
}

impl Drop for DropTrackingClapProcessor {
    fn drop(&mut self) {
        self.dropped.store(true, Ordering::SeqCst);
    }
}

#[test]
fn c2_b02_clap_quarantine_processor_never_drops_on_full_pool() {
    let budget = MemoryBudget::new();
    let _full_clap_guard = budget
        .try_reserve(BudgetPool::Clap, BudgetPool::Clap.ceiling_bytes())
        .expect("reserve full 128 MiB CLAP pool ceiling");

    let quarantined_called = Arc::new(AtomicBool::new(false));
    let dropped = Arc::new(AtomicBool::new(false));
    let proc = Box::new(DropTrackingClapProcessor {
        quarantined_called: Arc::clone(&quarantined_called),
        dropped: Arc::clone(&dropped),
    });

    let mut ledger = ClapQuarantineLedger::new();
    let res = ledger.quarantine_processor(
        &budget,
        "org.sp16live.test.c2_b02_mock",
        ClapQuarantineReason::ProbeCrash,
        4096,
        proc,
    );

    assert!(
        matches!(
            res,
            Err(BudgetError::PoolCeilingExceeded {
                pool: BudgetPool::Clap,
                ..
            })
        ),
        "expected PoolCeilingExceeded for BudgetPool::Clap, got {res:?}"
    );
    assert!(
        quarantined_called.load(Ordering::SeqCst),
        "on_quarantined() must be invoked before budget reservation"
    );
    assert!(
        !dropped.load(Ordering::SeqCst),
        "quarantined processor must never be dropped even when CLAP pool is full"
    );
    assert_eq!(ledger.immortal_handle_count(), 1);

    // Dropping the ledger must still never drop the ManuallyDrop handle.
    drop(ledger);
    assert!(
        !dropped.load(Ordering::SeqCst),
        "ManuallyDrop handle must remain immortal even after ledger drop"
    );
}

#[test]
fn c2_b03_mod_sources_from_array_maps_pitch_bend_motion_ribbon() {
    let input = ModSourcesInput::from_array([0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8, 0.9, 1.0]);
    assert!((input.lfo1 - 0.1).abs() < f32::EPSILON);
    assert!((input.lfo2 - 0.2).abs() < f32::EPSILON);
    assert!((input.ahdsr - 0.3).abs() < f32::EPSILON);
    assert!((input.velocity - 0.4).abs() < f32::EPSILON);
    assert!((input.touch_strip - 0.5).abs() < f32::EPSILON);
    assert!((input.macro1 - 0.6).abs() < f32::EPSILON);
    assert!((input.macro2 - 0.7).abs() < f32::EPSILON);
    assert!((input.pitch_bend - 0.8).abs() < f32::EPSILON);
    assert!((input.motion - 0.9).abs() < f32::EPSILON);
    assert!((input.ribbon - 1.0).abs() < f32::EPSILON);

    assert!((input.get(ModSource::PitchBend) - 0.8).abs() < f32::EPSILON);
    assert!((input.get(ModSource::Motion) - 0.9).abs() < f32::EPSILON);
    assert!((input.get(ModSource::Ribbon) - 1.0).abs() < f32::EPSILON);
}

#[test]
fn c2_c01_bundle_rejects_pioneer_and_ancestor_symlink() {
    let tmp = TempDirGuard::new("c2_c01");
    let afs = AtomicFs::new();
    let model = AppModel::new();

    let pioneer_dir = tmp
        .path()
        .join("PIONEER DJ SAMPLER")
        .join("blocked.sixteen");
    let err_pioneer = afs
        .save_bundle(&model, &pioneer_dir)
        .expect_err("PIONEER DJ SAMPLER must be rejected");
    assert_eq!(err_pioneer, BundleError::ForbiddenPath);

    let pioneer_short = tmp.path().join("PIONE~1").join("blocked.sixteen");
    let err_short = afs
        .save_bundle(&model, &pioneer_short)
        .expect_err("PIONE~1 must be rejected");
    assert_eq!(err_short, BundleError::ForbiddenPath);

    #[cfg(unix)]
    {
        let real_parent = tmp.path().join("real_parent");
        fs::create_dir_all(&real_parent).expect("create real_parent");
        let link_parent = tmp.path().join("link_parent");
        std::os::unix::fs::symlink(&real_parent, &link_parent).expect("create parent symlink");

        let err_symlink = afs
            .save_bundle(&model, &link_parent.join("via_link.sixteen"))
            .expect_err("symlinked parent directory must be rejected");
        assert!(
            matches!(
                err_symlink,
                BundleError::SymlinkNotAllowed | BundleError::ForbiddenPath
            ),
            "expected SymlinkNotAllowed or ForbiddenPath, got {err_symlink:?}"
        );
    }
}

#[test]
fn c2_c02_pioneer_exports_enforce_stage_lock_and_reject_symlink_and_pioneer_dir() {
    let tmp = TempDirGuard::new("c2_c02");

    // 1. Stage-lock enforcement.
    let mut locked = AppModel::new();
    locked.dispatch(Command::SetStageLock(true));
    assert_eq!(
        export_pioneer_binary_prj(&locked, &tmp.path().join("locked.prj")),
        Err(PrjError::StageLockActive)
    );
    assert_eq!(
        export_pioneer_sp16_zip(&locked, &tmp.path().join("locked.sp16"), None),
        Err(PrjError::StageLockActive)
    );

    // 2. Forbidden Pioneer directories and symlinked parent directory.
    let model = AppModel::new();
    let pioneer_long = tmp.path().join("PIONEER DJ SAMPLER");
    assert_eq!(
        export_pioneer_binary_prj(&model, &pioneer_long.join("out.prj")),
        Err(PrjError::PathTraversal)
    );
    assert_eq!(
        export_pioneer_sp16_zip(&model, &pioneer_long.join("out.sp16"), None),
        Err(PrjError::PathTraversal)
    );

    let pioneer_short = tmp.path().join("PIONE~1");
    assert_eq!(
        export_pioneer_binary_prj(&model, &pioneer_short.join("out.prj")),
        Err(PrjError::PathTraversal)
    );
    assert_eq!(
        export_pioneer_sp16_zip(&model, &pioneer_short.join("out.sp16"), None),
        Err(PrjError::PathTraversal)
    );

    #[cfg(unix)]
    {
        let real_parent = tmp.path().join("real_export_dir");
        fs::create_dir_all(&real_parent).expect("create real_export_dir");
        let link_parent = tmp.path().join("link_export_dir");
        std::os::unix::fs::symlink(&real_parent, &link_parent).expect("create export symlink");

        assert_eq!(
            export_pioneer_binary_prj(&model, &link_parent.join("out.prj")),
            Err(PrjError::PathTraversal)
        );
        assert_eq!(
            export_pioneer_sp16_zip(&model, &link_parent.join("out.sp16"), None),
            Err(PrjError::PathTraversal)
        );
    }
}

fn write_valid_telemetry_baseline(dir: &Path) {
    fs::write(
        dir.join("evidence.jsonl"),
        concat!(
            "{\"phase\":\"P0\",\"status\":\"PASS\",\"grade\":\"H\",\"duration_ms\":1,\"metrics\":{},\"notes\":\"ok\"}\n",
            "{\"summary\":true,\"grade\":\"H\",\"total_fail\":0,\"rt_latency_us\":[100,120,140]}\n"
        ),
    )
    .expect("write evidence.jsonl");
    fs::write(dir.join("sp16-app-status.json"), "{\"status\":\"ok\"}\n")
        .expect("write sp16-app-status.json");
    fs::write(dir.join("dmesg.txt"), "Linux version 6.12\n").expect("write dmesg.txt");
    fs::write(dir.join("pstore.txt"), "").expect("write pstore.txt");
}

#[test]
fn c2_d01_and_c2_d02_analyze_telemetry_rejects_pstore_oops_corrupt_evidence_and_audio_snapshot_faults(
) {
    let script = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../scripts/analyze-telemetry.py")
        .canonicalize()
        .expect("resolve scripts/analyze-telemetry.py");

    // (a) Non-empty pstore.txt -> non-zero exit + "pstore_oops_present".
    let dir_a = TempDirGuard::new("telemetry_pstore");
    write_valid_telemetry_baseline(dir_a.path());
    fs::write(
        dir_a.path().join("pstore.txt"),
        "Oops: kernel panic in test\n",
    )
    .expect("write non-empty pstore.txt");
    let out_a = ProcessCommand::new("python3")
        .arg(&script)
        .arg(dir_a.path())
        .arg("--json")
        .output()
        .expect("run analyze-telemetry.py for pstore case");
    assert!(
        !out_a.status.success(),
        "non-empty pstore.txt must fail with non-zero exit"
    );
    let stdout_a = String::from_utf8_lossy(&out_a.stdout);
    assert!(
        stdout_a.contains("\"pstore_oops_present\""),
        "expected pstore_oops_present in JSON output, got:\n{stdout_a}"
    );

    // (b) Corrupt evidence.jsonl -> non-zero exit + "evidence_parse_errors".
    let dir_b = TempDirGuard::new("telemetry_corrupt");
    write_valid_telemetry_baseline(dir_b.path());
    fs::write(dir_b.path().join("evidence.jsonl"), "{corrupt json line\n")
        .expect("write corrupt evidence.jsonl");
    let out_b = ProcessCommand::new("python3")
        .arg(&script)
        .arg(dir_b.path())
        .arg("--json")
        .output()
        .expect("run analyze-telemetry.py for corrupt evidence case");
    assert!(
        !out_b.status.success(),
        "corrupt evidence.jsonl must fail with non-zero exit"
    );
    let stdout_b = String::from_utf8_lossy(&out_b.stdout);
    assert!(
        stdout_b.contains("\"evidence_parse_errors\""),
        "expected evidence_parse_errors in JSON output, got:\n{stdout_b}"
    );

    // (c) sp16-audio-snapshot with errors 2 and 2028000.tue0 3 -> non-zero exit + exact counts.
    let dir_c = TempDirGuard::new("telemetry_audio_snapshot");
    write_valid_telemetry_baseline(dir_c.path());
    fs::write(
        dir_c.path().join("sp16-audio-snapshot"),
        "errors 2\n2028000.tue0 3\n",
    )
    .expect("write sp16-audio-snapshot");
    let out_c = ProcessCommand::new("python3")
        .arg(&script)
        .arg(dir_c.path())
        .arg("--json")
        .output()
        .expect("run analyze-telemetry.py for audio snapshot case");
    assert!(
        !out_c.status.success(),
        "audio snapshot faults must fail with non-zero exit"
    );
    let stdout_c = String::from_utf8_lossy(&out_c.stdout);
    assert!(
        stdout_c.contains("\"cyclic_errors\": 2"),
        "expected cyclic_errors == 2 in JSON output, got:\n{stdout_c}"
    );
    assert!(
        stdout_c.contains("\"ssi_fifo_errors\": 3"),
        "expected ssi_fifo_errors == 3 in JSON output, got:\n{stdout_c}"
    );
}
