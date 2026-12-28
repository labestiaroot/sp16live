#![forbid(unsafe_code)]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(tag: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "sp16_sim_cli_e2e_{}_{}_{}",
        tag,
        std::process::id(),
        n
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn sp16_sim_binary_covers_version_help_smoke_parity_and_error_exit() {
    let bin = env!("CARGO_BIN_EXE_sp16-sim");

    // --version -> exit 0
    let out = Command::new(bin)
        .arg("--version")
        .output()
        .expect("run --version");
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("sp16-sim"));

    // --help -> exit 0
    let out = Command::new(bin)
        .arg("--help")
        .output()
        .expect("run --help");
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("--headless-smoke"));

    // --headless-smoke --wf m0 -> exit 0
    let m0_dir = temp_dir("m0");
    let out = Command::new(bin)
        .args(["--headless-smoke", "--wf", "m0", "--out-dir"])
        .arg(&m0_dir)
        .output()
        .expect("run --wf m0");
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("PASS"));
    let _ = fs::remove_dir_all(&m0_dir);

    // --headless-smoke --wf m3 --soak-blocks 4 -> exit 0 (covers soak_note formatting)
    let m3_dir = temp_dir("m3");
    let out = Command::new(bin)
        .args([
            "--headless-smoke",
            "--wf",
            "m3",
            "--soak-blocks",
            "4",
            "--out-dir",
        ])
        .arg(&m3_dir)
        .output()
        .expect("run --wf m3");
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("soak=4 blks"));
    let _ = fs::remove_dir_all(&m3_dir);

    // --render-parity-suite -> exit 0
    let parity_dir = temp_dir("parity");
    let out = Command::new(bin)
        .arg("--render-parity-suite")
        .arg(&parity_dir)
        .output()
        .expect("run --render-parity-suite");
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("PASS"));
    let _ = fs::remove_dir_all(&parity_dir);

    // Invalid flag -> exit code 2
    let out = Command::new(bin)
        .arg("--unknown-flag-xyz")
        .output()
        .expect("run invalid flag");
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("sp16-sim:"));
}
