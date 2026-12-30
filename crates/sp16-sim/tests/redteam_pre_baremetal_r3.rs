#![forbid(unsafe_code)]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

//! Regression & red-team integration tests for `fix/redteam-pre-baremetal-r3`:
//! - `RT-02`: `sp16_audio::clap_abi::scan_clap_directory` symlink loop safety & `MAX_SCANNED_CLAP_BINARIES` cap.
//! - `RT-04`: `sp16_model::bundle::SystemFreeSpaceChecker` leading-dash directory safety & broken symlink handling.
//! - `RT-05`: `sp16_dsp::svf::SvfFilter` clamped damping (`k = 0.04`) and finite stability under extreme inputs.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use sp16_audio::clap_abi::{scan_clap_directory, MAX_SCANNED_CLAP_BINARIES};
use sp16_dsp::svf::{SvfFilter, SvfMode, SVF_MAX_RES};
use sp16_model::bundle::{FreeSpaceChecker, SystemFreeSpaceChecker};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        let id = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("sp16_rt_r3_{}_{}_{}", tag, std::process::id(), id));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp test dir");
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

// ============================================================================
// RT-02: CLAP Directory Scanner Symlink Safety & Binary Cap
// ============================================================================

#[test]
fn rt02_clap_scan_ignores_symlink_loops_and_external_symlinks() {
    let scan_root = TempDirGuard::new("rt02_root");
    let outside_dir = TempDirGuard::new("rt02_outside");

    let real_clap = scan_root.path().join("legit_synth.clap");
    let payload = b"ELF_DUMMY_CLAP_PAYLOAD";
    fs::write(&real_clap, payload).expect("write real .clap file");

    let external_clap = outside_dir.path().join("external_plugin.clap");
    fs::write(&external_clap, b"OUTSIDE_CLAP_PAYLOAD").expect("write external .clap file");

    // Self-referential directory symlink loop (`loop_dir -> .`).
    symlink(".", scan_root.path().join("loop_dir")).expect("create loop_dir symlink");

    // Symlinked `.clap` file pointing outside the scan directory.
    symlink(&external_clap, scan_root.path().join("linked_outside.clap"))
        .expect("create external .clap symlink");

    // Symlinked directory pointing outside the scan directory.
    symlink(outside_dir.path(), scan_root.path().join("outside_link"))
        .expect("create outside_link dir symlink");

    let found = scan_clap_directory(scan_root.path());

    assert_eq!(
        found.len(),
        1,
        "scan_clap_directory must return ONLY the real .clap file, got: {found:?}"
    );
    assert_eq!(found[0].path, real_clap);
    assert_eq!(found[0].file_size, payload.len() as u64);
}

#[test]
fn rt02_clap_scan_caps_results_at_max_scanned_clap_binaries() {
    assert_eq!(MAX_SCANNED_CLAP_BINARIES, 512);

    let scan_root = TempDirGuard::new("rt02_cap");
    let total_files = MAX_SCANNED_CLAP_BINARIES + 20;

    for idx in 0..total_files {
        let p = scan_root.path().join(format!("plugin_{idx:04}.clap"));
        fs::write(&p, b"CLAP").expect("write .clap file");
    }

    let found = scan_clap_directory(scan_root.path());

    assert_eq!(
        found.len(),
        MAX_SCANNED_CLAP_BINARIES,
        "scan_clap_directory must cap results at MAX_SCANNED_CLAP_BINARIES ({MAX_SCANNED_CLAP_BINARIES})"
    );
    assert!(found.len() <= 512);
    for item in &found {
        assert!(item.path.starts_with(scan_root.path()));
        assert_eq!(item.path.extension().and_then(|e| e.to_str()), Some("clap"));
    }
}

// ============================================================================
// RT-04: SystemFreeSpaceChecker Dash-Prefixed Dir & Broken Symlink Safety
// ============================================================================

#[test]
fn rt04_free_space_checker_handles_leading_dash_directory() {
    let base = TempDirGuard::new("rt04_dash");
    let dash_dir = base.path().join("-dash-project");
    fs::create_dir_all(&dash_dir).expect("create -dash-project directory");

    let checker = SystemFreeSpaceChecker;
    let available = checker.available_bytes(&dash_dir).expect(
        "available_bytes must succeed on leading-dash directory without stat flag injection",
    );

    assert!(
        available > 0,
        "expected positive available bytes for {dash_dir:?}, got {available}"
    );

    // Non-existent child inside a dash-prefixed directory must also resolve safely to `-dash-project`.
    let nested_bundle = dash_dir.join("-unsaved.sixteen");
    let nested_available = checker
        .available_bytes(&nested_bundle)
        .expect("available_bytes must resolve ancestor for non-existent child in dash dir");
    assert!(nested_available > 0);
}

#[test]
fn rt04_free_space_checker_resolves_broken_symlink_to_parent_dir() {
    let base = TempDirGuard::new("rt04_broken_symlink");
    let broken_symlink = base.path().join("broken_bundle.sixteen");
    let nonexistent_target = base.path().join("does_not_exist_target");
    symlink(&nonexistent_target, &broken_symlink).expect("create broken symlink");

    // Sanity check: symlink exists on disk (`symlink_metadata` succeeds) while target does not.
    assert!(fs::symlink_metadata(&broken_symlink).is_ok());
    assert!(!broken_symlink.exists());

    let checker = SystemFreeSpaceChecker;
    let available = checker
        .available_bytes(&broken_symlink)
        .expect("available_bytes must resolve broken symlink to parent dir instead of NotFound");

    assert!(
        available > 0,
        "expected positive available bytes via parent directory, got {available}"
    );
}

// ============================================================================
// RT-05: SvfFilter Extreme Resonance, Cutoff & Non-Finite Input Stability
// ============================================================================

#[test]
fn rt05_svf_extreme_resonance_cutoffs_and_non_finite_inputs_stay_bounded() {
    const SAMPLE_COUNT: usize = 2_048;
    const SAMPLE_RATE: f32 = 44_100.0;
    const CUTOFFS: [f32; 3] = [20.0, 1_000.0, 20_000.0];
    const RESONANCES: [f32; 2] = [1.0, 1.5];
    const MODES: [SvfMode; 4] = [
        SvfMode::LowPass,
        SvfMode::HighPass,
        SvfMode::BandPass,
        SvfMode::Notch,
    ];

    for &mode in &MODES {
        for &cutoff in &CUTOFFS {
            for &res in &RESONANCES {
                let mut svf = SvfFilter::new(SAMPLE_RATE);
                svf.set_params(mode, cutoff, res);
                assert_eq!(
                    svf.resonance(),
                    SVF_MAX_RES,
                    "resonance {res} must clamp to SVF_MAX_RES ({SVF_MAX_RES})"
                );

                for i in 0..SAMPLE_COUNT {
                    let input = match i {
                        0 => 1.0,
                        256 => f32::NAN,
                        512 => f32::INFINITY,
                        768 => f32::NEG_INFINITY,
                        1024 => -1.0,
                        _ => (2.0 * core::f32::consts::PI * 440.0 * (i as f32) / SAMPLE_RATE).sin(),
                    };

                    let out = svf.process_sample(input);
                    assert!(
                        out.is_finite(),
                        "non-finite output {out} at mode={mode:?} cutoff={cutoff} res={res} sample={i}"
                    );
                    assert!(
                        out.abs() < 1e4,
                        "blow-up output {out} at mode={mode:?} cutoff={cutoff} res={res} sample={i}"
                    );
                }
            }
        }
    }
}

#[test]
fn rt05_svf_resonance_one_matches_clamped_damping_k_0_04() {
    const SAMPLE_RATE: f32 = 44_100.0;
    const CUTOFF_HZ: f32 = 1_000.0;
    const EXPECTED_K: f32 = 0.04;

    // Exact Cytomic ZDF analytical first-sample response for impulse `x[0] = 1.0` from zero state.
    let g = (core::f32::consts::PI * CUTOFF_HZ / SAMPLE_RATE).tan();
    let a1 = 1.0 / (1.0 + g * (g + EXPECTED_K));
    let a2 = g * a1;
    let a3 = g * a2;
    let expected_lp = a3;
    let expected_bp = a2;
    let expected_hp = 1.0 - EXPECTED_K * a2 - a3;
    let expected_notch = 1.0 - EXPECTED_K * a2;

    let cases = [
        (SvfMode::LowPass, expected_lp),
        (SvfMode::BandPass, expected_bp),
        (SvfMode::HighPass, expected_hp),
        (SvfMode::Notch, expected_notch),
    ];

    for (mode, expected_y0) in cases {
        let mut svf_ref = SvfFilter::new(SAMPLE_RATE);
        svf_ref.set_params(mode, CUTOFF_HZ, SVF_MAX_RES);

        let mut svf_res_one = SvfFilter::new(SAMPLE_RATE);
        svf_res_one.set_params(mode, CUTOFF_HZ, 1.0);

        let mut svf_res_over = SvfFilter::new(SAMPLE_RATE);
        svf_res_over.set_params(mode, CUTOFF_HZ, 1.5);

        let y_ref = svf_ref.process_sample(1.0);
        let y_one = svf_res_one.process_sample(1.0);
        let y_over = svf_res_over.process_sample(1.0);

        // Bit-for-bit parity between resonance=0.98, 1.0, and 1.5 (all clamped to k=0.04).
        assert_eq!(y_one.to_bits(), y_ref.to_bits());
        assert_eq!(y_over.to_bits(), y_ref.to_bits());

        // Analytical parity with Cytomic ZDF formula using k = 0.04.
        assert!(
            (y_one - expected_y0).abs() < 1e-4,
            "mode={mode:?}: y_one={y_one} diverged from analytical k=0.04 value {expected_y0}"
        );
    }
}
