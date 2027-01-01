#![forbid(unsafe_code)]

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct CleanupDir(PathBuf);

impl CleanupDir {
    fn new(tag: &str) -> Result<Self, String> {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "sp16_sim_cli_e2e_{}_{}_{}",
            tag,
            std::process::id(),
            n
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).map_err(|e| format!("create temp dir {}: {e}", dir.display()))?;
        Ok(Self(dir))
    }

    fn from_path(path: PathBuf) -> Self {
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for CleanupDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run_cmd(cmd: &mut Command) -> Result<Output, String> {
    cmd.output()
        .map_err(|e| format!("spawn sp16-sim command failed: {e}"))
}

fn sim_cmd() -> Command {
    Command::new(env!("CARGO_BIN_EXE_sp16-sim"))
}

fn sim_args(args: &[&str]) -> Result<Output, String> {
    run_cmd(sim_cmd().args(args))
}

fn expect_success(out: &Output, label: &str) -> Result<String, String> {
    if !out.status.success() {
        return Err(format!(
            "{label}: expected success, code={:?} stderr={}",
            out.status.code(),
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn expect_exit2(out: &Output, needle: &str) -> Result<(), String> {
    if out.status.code() != Some(2) {
        return Err(format!(
            "expected exit code 2, got {:?} stdout={} stderr={}",
            out.status.code(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    let stderr = String::from_utf8_lossy(&out.stderr);
    if !stderr.contains("sp16-sim:") || !stderr.contains(needle) {
        return Err(format!("stderr missing {needle:?}: {stderr}"));
    }
    Ok(())
}

fn expect_exit1(out: &Output, needle: &str) -> Result<(), String> {
    if out.status.code() != Some(1) {
        return Err(format!(
            "expected exit code 1, got {:?} stdout={} stderr={}",
            out.status.code(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    let stderr = String::from_utf8_lossy(&out.stderr);
    if !stderr.contains(needle) {
        return Err(format!("stderr missing {needle:?}: {stderr}"));
    }
    Ok(())
}

#[test]
fn sp16_sim_binary_covers_version_help_smoke_parity_and_error_exit() -> Result<(), String> {
    let out = sim_args(&["--version"])?;
    let stdout = expect_success(&out, "--version")?;
    if !stdout.contains("sp16-sim") {
        return Err(format!("--version stdout unexpected: {stdout}"));
    }

    let out = sim_args(&["-V"])?;
    let stdout = expect_success(&out, "-V")?;
    if !stdout.contains("sp16-sim") {
        return Err(format!("-V stdout unexpected: {stdout}"));
    }

    let out = sim_args(&["--help"])?;
    let stdout = expect_success(&out, "--help")?;
    if !stdout.contains("--headless-smoke") || !stdout.contains("Usage:") {
        return Err(format!("--help stdout unexpected: {stdout}"));
    }

    let out = sim_args(&["-h"])?;
    let stdout = expect_success(&out, "-h")?;
    if !stdout.contains("--render-parity-suite") {
        return Err(format!("-h stdout unexpected: {stdout}"));
    }

    let out = sim_args(&[])?;
    let stdout = expect_success(&out, "no args")?;
    if !stdout.contains("sp16-sim") {
        return Err(format!("no-arg help stdout unexpected: {stdout}"));
    }

    // --headless-smoke --wf m0 with default out_dir (covers default_out_dir branch).
    let default_dir = CleanupDir::from_path(std::env::temp_dir().join("sp16live-sim-m1"));
    let _ = fs::remove_dir_all(default_dir.path());
    let out = sim_args(&["--headless-smoke", "--wf", "m0"])?;
    let stdout = expect_success(&out, "default out dir")?;
    if !stdout.contains("PASS") {
        return Err(format!("default out dir stdout unexpected: {stdout}"));
    }
    if !default_dir.path().is_dir() {
        return Err("default out dir was not created".to_owned());
    }

    // --headless-smoke --wf m3 --soak-blocks 4 --out-dir <dir> -> exit 0.
    let m3_dir = CleanupDir::new("m3")?;
    let out = run_cmd(
        sim_cmd()
            .args([
                "--headless-smoke",
                "--wf",
                "m3",
                "--soak-blocks",
                "4",
                "--out-dir",
            ])
            .arg(m3_dir.path()),
    )?;
    let stdout = expect_success(&out, "--wf m3")?;
    if !stdout.contains("soak=4 blks") {
        return Err(format!("m3 stdout unexpected: {stdout}"));
    }

    // Equals-form flags: --out-dir=<dir>, --wf=m3, --soak-blocks=2.
    let eq_dir = CleanupDir::new("equals")?;
    let mut out_dir_eq = OsString::from("--out-dir=");
    out_dir_eq.push(eq_dir.path().as_os_str());
    let out = run_cmd(
        sim_cmd()
            .args(["--headless-smoke", "--wf=m3", "--soak-blocks=2"])
            .arg(out_dir_eq),
    )?;
    let stdout = expect_success(&out, "equals flags")?;
    if !stdout.contains("soak=2 blks") {
        return Err(format!("equals flags stdout unexpected: {stdout}"));
    }

    // --render-parity-suite [<out_dir>] -> exit 0.
    let parity_dir = CleanupDir::new("parity")?;
    let out = run_cmd(
        sim_cmd()
            .arg("--render-parity-suite")
            .arg(parity_dir.path()),
    )?;
    let stdout = expect_success(&out, "--render-parity-suite")?;
    if !stdout.contains("PASS") {
        return Err(format!("parity stdout unexpected: {stdout}"));
    }

    // Invalid flag -> exit code 2.
    let out = sim_args(&["--unknown-flag-xyz"])?;
    expect_exit2(&out, "unknown argument")?;

    Ok(())
}

#[test]
fn sp16_sim_binary_rejects_invalid_cli_flags_and_values() -> Result<(), String> {
    let cases: [(&[&str], &str); 28] = [
        (
            &["--headless-smoke", "--out-dir"],
            "missing value for --out-dir",
        ),
        (
            &["--headless-smoke", "--out-dir", ""],
            "--out-dir cannot be empty",
        ),
        (
            &["--headless-smoke", "--out-dir="],
            "--out-dir cannot be empty",
        ),
        (
            &["--out-dir", "/tmp/sp16-sim-no-mode"],
            "missing --headless-smoke flag",
        ),
        (&["--wf", "m0"], "missing --headless-smoke flag"),
        (&["--soak-blocks", "2"], "missing --headless-smoke flag"),
        (&["--headless-smoke", "--wf"], "missing value for --wf"),
        (
            &["--headless-smoke", "--wf", "bogus"],
            "unsupported --wf scope",
        ),
        (
            &["--headless-smoke", "--wf=bogus"],
            "unsupported --wf scope",
        ),
        (
            &["--headless-smoke", "--soak-blocks"],
            "missing value for --soak-blocks",
        ),
        (
            &["--headless-smoke", "--soak-blocks", "abc"],
            "invalid --soak-blocks value",
        ),
        (&["--headless-smoke", "--soak-blocks", "0"], "out of range"),
        (
            &["--headless-smoke", "--soak-blocks", "100001"],
            "out of range",
        ),
        (
            &["--headless-smoke", "--soak-blocks=abc"],
            "invalid --soak-blocks value",
        ),
        (&["--headless-smoke", "--soak-blocks=0"], "out of range"),
        (
            &["--headless-smoke", "--soak-blocks=100001"],
            "out of range",
        ),
        (
            &["--render-parity-suite="],
            "--render-parity-suite out_dir cannot be empty",
        ),
        (
            &["--render-parity-suite", ""],
            "--render-parity-suite out_dir cannot be empty",
        ),
        (
            &["--render-parity-suite"],
            "missing --render-parity-suite <out_dir>",
        ),
        (
            &["--render-parity-suite", "--out-dir"],
            "missing value for --out-dir",
        ),
        (
            &[
                "--headless-smoke",
                "--render-parity-suite=/tmp/sp16-sim-both",
            ],
            "use either --headless-smoke or --render-parity-suite",
        ),
        (
            &[
                "--render-parity-suite",
                "/tmp/sp16-sim-both",
                "--headless-smoke",
            ],
            "use either --headless-smoke or --render-parity-suite",
        ),
        (&["--version", "extra"], "unknown argument"),
        (&["--help", "extra"], "unknown argument"),
        (&["-V", "extra"], "unknown argument"),
        (&["-h", "extra"], "unknown argument"),
        (&["--headless-smoke", "--unknown"], "unknown argument"),
        (&["--headless-smoke", "positional"], "unknown argument"),
    ];

    for (args, needle) in cases {
        let out = sim_args(args)?;
        expect_exit2(&out, needle).map_err(|e| format!("args={args:?}: {e}"))?;
    }
    Ok(())
}

#[test]
fn sp16_sim_binary_failure_exit_paths_with_invalid_out_dir() -> Result<(), String> {
    let holder = CleanupDir::new("blocker")?;
    let blocker = holder.path().join("not-a-directory");
    fs::write(&blocker, b"not-a-directory")
        .map_err(|e| format!("write blocker {}: {e}", blocker.display()))?;

    let out = run_cmd(
        sim_cmd()
            .args(["--headless-smoke", "--wf", "m0", "--out-dir"])
            .arg(&blocker),
    )?;
    expect_exit1(&out, "--headless-smoke: FAIL")?;

    let out = run_cmd(sim_cmd().arg("--render-parity-suite").arg(&blocker))?;
    expect_exit1(&out, "--render-parity-suite: FAIL")?;

    let mut eq_arg = OsString::from("--render-parity-suite=");
    eq_arg.push(blocker.as_os_str());
    let out = run_cmd(sim_cmd().arg(eq_arg))?;
    expect_exit1(&out, "--render-parity-suite: FAIL")?;

    let out = run_cmd(
        sim_cmd()
            .args(["--render-parity-suite", "--out-dir"])
            .arg(&blocker),
    )?;
    expect_exit1(&out, "--render-parity-suite: FAIL")?;

    Ok(())
}
