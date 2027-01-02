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

const E2E_PNG_SIGNATURE: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];

const M0_PNGS: [&str; 10] = [
    "home.png",
    "track_view.png",
    "mixer.png",
    "fx_buses.png",
    "sequencer.png",
    "arranger.png",
    "sampling.png",
    "utility.png",
    "touch_cal.png",
    "power_sheet.png",
];

const M1_PNGS: [&str; 6] = [
    "wf04-browser-kit.png",
    "wf05-mixer-2level.png",
    "wf06-fx-picker.png",
    "wf07-track-fx-swap.png",
    "wf08-seq-polymeter.png",
    "wf11-arm-mute.png",
];

const M1_WAVS: [&str; 4] = [
    "wf04-browser-kit.wav",
    "wf07-fx-swap.wav",
    "wf09-multirack.wav",
    "wf10-muted-zero-cost.wav",
];

const M2_PNGS: [&str; 7] = [
    "wf13-studio-eq-fft.png",
    "wf13-clap-plugin.png",
    "wf14-arranger-mask.png",
    "wf15-wave-edit.png",
    "wf16-prophet6-afs.png",
    "wf17-context-sheet.png",
    "wf17-midi-sync.png",
];

const M2_WAVS: [&str; 3] = [
    "wf13-clap-fault.wav",
    "wf15-wave-edited.wav",
    "wf16-prophet6-handoff.wav",
];

const M3_PNGS: [&str; 2] = ["wf18-storage-prj.png", "wf18-p6-cal.png"];

const M3_WAVS: [&str; 1] = ["wf18-soak-16rack.wav"];

const W3_PNGS: [&str; 8] = [
    "wf19-mixer-split.png",
    "wf19-home-dual.png",
    "wf20-fx-eq-bode.png",
    "wf20-fx-comp-gr.png",
    "wf20-adsr-lfo.png",
    "wf21-seq-motion.png",
    "wf22-touchstrip.png",
    "wf22-browser-kb.png",
];

const W3_WAVS: [&str; 2] = ["wf20-stretch-fx.wav", "wf21-seq-arranger.wav"];

fn read_file_bytes(path: &Path, label: &str) -> Result<Vec<u8>, String> {
    fs::read(path).map_err(|err| format!("{label}: read {} failed: {err}", path.display()))
}

fn require_text(haystack: &str, label: &str, needle: &str) -> Result<(), String> {
    if !haystack.contains(needle) {
        return Err(format!("{label}: missing {needle:?}"));
    }
    Ok(())
}

fn expect_empty_stderr(out: &Output, label: &str) -> Result<(), String> {
    if out.stderr.is_empty() {
        return Ok(());
    }
    Err(format!(
        "{label}: unexpected stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    ))
}

fn verify_nonempty_file(path: &Path, label: &str) -> Result<(), String> {
    let metadata = fs::metadata(path)
        .map_err(|err| format!("{label}: metadata {} failed: {err}", path.display()))?;
    if !metadata.is_file() || metadata.len() == 0 {
        return Err(format!("{label}: {} is missing or empty", path.display()));
    }
    Ok(())
}

fn read_u16_le(bytes: &[u8], offset: usize, label: &str) -> Result<u16, String> {
    let end = offset
        .checked_add(2)
        .ok_or_else(|| format!("{label}: u16 offset overflow"))?;
    let Some(pair) = bytes.get(offset..end) else {
        return Err(format!("{label}: truncated u16 at offset {offset}"));
    };
    let [lo, hi] = pair else {
        return Err(format!("{label}: malformed u16 at offset {offset}"));
    };
    Ok(u16::from_le_bytes([*lo, *hi]))
}

fn read_u32_le(bytes: &[u8], offset: usize, label: &str) -> Result<u32, String> {
    let end = offset
        .checked_add(4)
        .ok_or_else(|| format!("{label}: u32 offset overflow"))?;
    let Some(quad) = bytes.get(offset..end) else {
        return Err(format!("{label}: truncated u32 at offset {offset}"));
    };
    let [b0, b1, b2, b3] = quad else {
        return Err(format!("{label}: malformed u32 at offset {offset}"));
    };
    Ok(u32::from_le_bytes([*b0, *b1, *b2, *b3]))
}

fn crc32_png_chunk(chunk_type: &[u8; 4], data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in chunk_type.iter().chain(data.iter()) {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320u32;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

fn verify_png_artifact(path: &Path, label: &str) -> Result<(), String> {
    let bytes = read_file_bytes(path, label)?;
    if bytes.len() < 45 {
        return Err(format!("{label}: PNG too short ({} bytes)", bytes.len()));
    }
    let Some(signature) = bytes.get(0..8) else {
        return Err(format!("{label}: missing PNG signature"));
    };
    if signature != E2E_PNG_SIGNATURE.as_slice() {
        return Err(format!("{label}: invalid PNG signature"));
    }
    let Some(chunk_type) = bytes.get(12..16) else {
        return Err(format!("{label}: missing IHDR chunk type"));
    };
    if chunk_type != b"IHDR" {
        return Err(format!("{label}: expected IHDR chunk"));
    }
    let Some(ihdr) = bytes.get(16..29) else {
        return Err(format!("{label}: truncated IHDR payload"));
    };
    let Some(crc_bytes) = bytes.get(29..33) else {
        return Err(format!("{label}: missing IHDR CRC"));
    };
    let [c0, c1, c2, c3] = crc_bytes else {
        return Err(format!("{label}: malformed IHDR CRC"));
    };
    let stored_crc = u32::from_be_bytes([*c0, *c1, *c2, *c3]);
    if crc32_png_chunk(b"IHDR", ihdr) != stored_crc {
        return Err(format!("{label}: invalid IHDR CRC-32"));
    }
    let width = u32::from_be_bytes([ihdr[0], ihdr[1], ihdr[2], ihdr[3]]);
    let height = u32::from_be_bytes([ihdr[4], ihdr[5], ihdr[6], ihdr[7]]);
    let Some(&bit_depth) = ihdr.get(8) else {
        return Err(format!("{label}: missing IHDR bit depth"));
    };
    let Some(&color_type) = ihdr.get(9) else {
        return Err(format!("{label}: missing IHDR color type"));
    };
    if width != 800 || height != 480 || bit_depth != 8 || color_type != 6 {
        return Err(format!(
            "{label}: bad PNG geometry {width}x{height} depth={bit_depth} ct={color_type}"
        ));
    }
    if bytes.get(37..41) != Some(&b"IDAT"[..]) {
        return Err(format!("{label}: missing IDAT chunk"));
    }
    let Some(iend) = bytes.get(bytes.len() - 8..bytes.len() - 4) else {
        return Err(format!("{label}: missing IEND chunk"));
    };
    if iend != b"IEND" {
        return Err(format!("{label}: invalid IEND trailer"));
    }
    Ok(())
}

fn verify_wav_artifact(path: &Path, label: &str) -> Result<(), String> {
    let bytes = read_file_bytes(path, label)?;
    if bytes.len() < 44 {
        return Err(format!("{label}: WAV too short ({} bytes)", bytes.len()));
    }
    let Some(riff) = bytes.get(0..4) else {
        return Err(format!("{label}: missing RIFF tag"));
    };
    if riff != b"RIFF" {
        return Err(format!("{label}: invalid RIFF tag"));
    }
    let Some(wave) = bytes.get(8..12) else {
        return Err(format!("{label}: missing WAVE tag"));
    };
    if wave != b"WAVE" {
        return Err(format!("{label}: invalid WAVE tag"));
    }
    let Some(fmt_tag) = bytes.get(12..16) else {
        return Err(format!("{label}: missing fmt tag"));
    };
    if fmt_tag != b"fmt " {
        return Err(format!("{label}: invalid fmt tag"));
    }
    let Some(data_tag) = bytes.get(36..40) else {
        return Err(format!("{label}: missing data tag"));
    };
    if data_tag != b"data" {
        return Err(format!("{label}: invalid data tag"));
    }
    let riff_size = read_u32_le(&bytes, 4, label)? as usize;
    let fmt_size = read_u32_le(&bytes, 16, label)?;
    let audio_fmt = read_u16_le(&bytes, 20, label)?;
    let channels = read_u16_le(&bytes, 22, label)?;
    let rate = read_u32_le(&bytes, 24, label)?;
    let byte_rate = read_u32_le(&bytes, 28, label)?;
    let block_align = read_u16_le(&bytes, 32, label)?;
    let bits = read_u16_le(&bytes, 34, label)?;
    let data_size = read_u32_le(&bytes, 40, label)? as usize;
    let valid_fmt = fmt_size == 16
        && audio_fmt == 1
        && channels == 2
        && rate == 44_100
        && byte_rate == 176_400
        && block_align == 4
        && bits == 16;
    if !valid_fmt {
        return Err(format!("{label}: unexpected WAV fmt fields"));
    }
    if riff_size != bytes.len() - 8 {
        return Err(format!("{label}: RIFF chunk size mismatch"));
    }
    if data_size == 0 || data_size != bytes.len() - 44 || data_size % 4 != 0 {
        return Err(format!("{label}: data chunk size mismatch"));
    }
    let Some(data) = bytes.get(44..) else {
        return Err(format!("{label}: missing WAV PCM payload"));
    };
    if !data.iter().any(|&byte| byte != 0) {
        return Err(format!("{label}: WAV PCM payload is silent"));
    }
    Ok(())
}

fn verify_scope_artifacts(
    dir: &Path,
    pngs: &[&str],
    wavs: &[&str],
    label: &str,
) -> Result<(), String> {
    for name in pngs {
        verify_png_artifact(&dir.join(name), &format!("{label}/{name}"))?;
    }
    for name in wavs {
        verify_wav_artifact(&dir.join(name), &format!("{label}/{name}"))?;
    }
    Ok(())
}

fn verify_report_json(
    path: &Path,
    scope: &str,
    range: &str,
    workflow_count: usize,
    id_range: std::ops::RangeInclusive<u8>,
    label: &str,
) -> Result<String, String> {
    let text = fs::read_to_string(path)
        .map_err(|err| format!("{label}: read report {} failed: {err}", path.display()))?;
    require_text(&text, label, "\"schema_version\": 1")?;
    require_text(&text, label, &format!("\"scope\": \"{scope}\""))?;
    require_text(&text, label, &format!("\"workflow_range\": \"{range}\""))?;
    require_text(&text, label, "\"status\": \"PASS\"")?;
    let passed = format!("\"passed_workflows\": {workflow_count}");
    require_text(&text, label, &passed)?;
    let total = format!("\"total_workflows\": {workflow_count}");
    require_text(&text, label, &total)?;
    for id_num in id_range {
        let id = format!("WF-{id_num:02}");
        let needle = format!("\"id\": \"{id}\"");
        require_text(&text, label, &needle)?;
    }
    Ok(text)
}

fn verify_m1_bundle(dir: &Path, label: &str) -> Result<(), String> {
    let bundle = dir.join("wf12-project.sixteen");
    if !bundle.is_dir() {
        return Err(format!("{label}: missing bundle dir {}", bundle.display()));
    }
    verify_nonempty_file(&bundle.join("manifest.cbor"), label)?;
    verify_nonempty_file(&bundle.join("project.cbor"), label)?;
    for scene in 1..=16usize {
        let name = format!("scene-{scene:02}.cbor");
        verify_nonempty_file(&bundle.join(&name), &format!("{label}/{name}"))?;
    }
    if dir.join("wf12-schema-conflict.sixteen").exists() {
        return Err(format!("{label}: schema-conflict bundle was not removed"));
    }
    Ok(())
}

fn run_m1_filter_case(dir: &Path) -> Result<(), String> {
    let out = run_cmd(
        sim_cmd()
            .args(["--headless-smoke", "--wf", "m1", "--out-dir"])
            .arg(dir),
    )?;
    let stdout = expect_success(&out, "--wf m1")?;
    expect_empty_stderr(&out, "--wf m1")?;
    require_text(&stdout, "m1", "WF-04..WF-12: 9/9 PASS")?;
    require_text(&stdout, "m1", "6 distinct 800x480 PNGs")?;
    require_text(&stdout, "m1", "4 WAVs")?;
    require_text(&stdout, "m1", "primary_wav=wf04-browser-kit.wav")?;
    require_text(&stdout, "m1", "w2g-m1-report.json")?;
    let out_note = format!("out={}", dir.display());
    require_text(&stdout, "m1", &out_note)?;
    if stdout.contains(", soak=") {
        return Err(format!("m1: unexpected soak note: {stdout}"));
    }
    verify_scope_artifacts(dir, &M1_PNGS, &M1_WAVS, "m1")?;
    verify_m1_bundle(dir, "m1")?;
    let report_path = dir.join("w2g-m1-report.json");
    let report = verify_report_json(&report_path, "m1", "WF-04..WF-12", 9, 4..=12, "m1")?;
    require_text(&report, "m1 report", "\"config_path\": null")?;
    require_text(&report, "m1 report", "\"bundle_path\": \"")?;
    require_text(&report, "m1 report", "wf12-project.sixteen")?;
    for forbidden in ["w2g-m2-report.json", "w2g-v1-report.json"] {
        if dir.join(forbidden).exists() {
            return Err(format!("m1: unexpected report {forbidden}"));
        }
    }
    Ok(())
}

fn run_m2_filter_case(dir: &Path) -> Result<(), String> {
    let mut out_dir_eq = OsString::from("--out-dir=");
    out_dir_eq.push(dir.as_os_str());
    let out = run_cmd(
        sim_cmd()
            .args(["--headless-smoke", "--wf=m2"])
            .arg(out_dir_eq),
    )?;
    let stdout = expect_success(&out, "--wf=m2")?;
    expect_empty_stderr(&out, "--wf=m2")?;
    require_text(&stdout, "m2", "WF-13..WF-17: 5/5 PASS")?;
    require_text(&stdout, "m2", "7 distinct 800x480 PNGs")?;
    require_text(&stdout, "m2", "3 WAVs")?;
    require_text(&stdout, "m2", "primary_wav=wf13-clap-fault.wav")?;
    require_text(&stdout, "m2", "w2g-m2-report.json")?;
    let out_note = format!("out={}", dir.display());
    require_text(&stdout, "m2", &out_note)?;
    if stdout.contains(", soak=") {
        return Err(format!("m2: unexpected soak note: {stdout}"));
    }
    verify_scope_artifacts(dir, &M2_PNGS, &M2_WAVS, "m2")?;
    for name in ["w2g-m1-report.json", "w2g-m2-report.json"] {
        let report_path = dir.join(name);
        let report = verify_report_json(&report_path, "m2", "WF-13..WF-17", 5, 13..=17, name)?;
        require_text(&report, name, "\"config_path\": null")?;
        require_text(&report, name, "\"bundle_path\": null")?;
    }
    if dir.join("w2g-v1-report.json").exists() {
        return Err("m2: unexpected w2g-v1-report.json".to_owned());
    }
    Ok(())
}

fn run_w3_filter_case(dir: &Path) -> Result<(), String> {
    let out = run_cmd(
        sim_cmd()
            .args(["--headless-smoke", "--wf", "w3", "--out-dir"])
            .arg(dir),
    )?;
    let stdout = expect_success(&out, "--wf w3")?;
    expect_empty_stderr(&out, "--wf w3")?;
    require_text(&stdout, "w3", "WF-19..WF-22: 4/4 PASS")?;
    require_text(&stdout, "w3", "8 distinct 800x480 PNGs")?;
    require_text(&stdout, "w3", "2 WAVs")?;
    require_text(&stdout, "w3", "primary_wav=wf20-stretch-fx.wav")?;
    require_text(&stdout, "w3", "w2g-m1-report.json")?;
    let out_note = format!("out={}", dir.display());
    require_text(&stdout, "w3", &out_note)?;
    if stdout.contains(", soak=") {
        return Err(format!("w3: unexpected soak note: {stdout}"));
    }
    verify_scope_artifacts(dir, &W3_PNGS, &W3_WAVS, "w3")?;
    let report_path = dir.join("w2g-m1-report.json");
    let report = verify_report_json(&report_path, "w3", "WF-19..WF-22", 4, 19..=22, "w3")?;
    require_text(&report, "w3 report", "\"config_path\": null")?;
    require_text(&report, "w3 report", "\"bundle_path\": null")?;
    for forbidden in ["w2g-m2-report.json", "w2g-v1-report.json"] {
        if dir.join(forbidden).exists() {
            return Err(format!("w3: unexpected report {forbidden}"));
        }
    }
    Ok(())
}

fn run_all_scope_case(dir: &Path) -> Result<(), String> {
    let out = run_cmd(
        sim_cmd()
            .args([
                "--headless-smoke",
                "--wf",
                "all",
                "--soak-blocks",
                "1",
                "--out-dir",
            ])
            .arg(dir),
    )?;
    let stdout = expect_success(&out, "--wf all")?;
    expect_empty_stderr(&out, "--wf all")?;
    require_text(&stdout, "all", "WF-01..WF-22: 22/22 PASS")?;
    require_text(&stdout, "all", "33 distinct 800x480 PNGs")?;
    require_text(&stdout, "all", "11 WAVs")?;
    require_text(&stdout, "all", "primary_wav=m0-smoke.wav")?;
    require_text(&stdout, "all", "soak=1 blks rss=")?;
    require_text(&stdout, "all", "w2g-v1-report.json")?;
    let out_note = format!("out={}", dir.display());
    require_text(&stdout, "all", &out_note)?;
    verify_scope_artifacts(dir, &M0_PNGS, &[], "all")?;
    verify_scope_artifacts(dir, &M1_PNGS, &M1_WAVS, "all")?;
    verify_scope_artifacts(dir, &M2_PNGS, &M2_WAVS, "all")?;
    verify_scope_artifacts(dir, &M3_PNGS, &M3_WAVS, "all")?;
    verify_scope_artifacts(dir, &W3_PNGS, &W3_WAVS, "all")?;
    verify_wav_artifact(&dir.join("m0-smoke.wav"), "all/m0-smoke.wav")?;
    let config_path = dir.join("config").join("sp16live.cbor");
    verify_nonempty_file(&config_path, "all config")?;
    verify_m1_bundle(dir, "all")?;
    let prj_dir = dir.join("wf18-stock.prj");
    verify_nonempty_file(&prj_dir.join("project.prj"), "all/prj/project.prj")?;
    verify_nonempty_file(&prj_dir.join("scene_01.scn"), "all/prj/scene_01.scn")?;
    verify_nonempty_file(&prj_dir.join("scene_16.scn"), "all/prj/scene_16.scn")?;
    verify_nonempty_file(&prj_dir.join("pattern_01.pat"), "all/prj/pattern_01.pat")?;
    verify_nonempty_file(&prj_dir.join("pattern_16.pat"), "all/prj/pattern_16.pat")?;
    verify_nonempty_file(
        &prj_dir.join("compat_report.txt"),
        "all/prj/compat_report.txt",
    )?;
    verify_nonempty_file(&dir.join("wf18-stock-bin.prj"), "all/bin prj")?;
    verify_nonempty_file(&dir.join("wf18-stock.sp16"), "all/sp16 zip")?;
    for name in [
        "w2g-m1-report.json",
        "w2g-m2-report.json",
        "w2g-v1-report.json",
    ] {
        let report_path = dir.join(name);
        let report = verify_report_json(&report_path, "all", "WF-01..WF-22", 22, 1..=22, name)?;
        require_text(&report, name, "\"config_path\": \"")?;
        require_text(&report, name, "sp16live.cbor")?;
        require_text(&report, name, "\"bundle_path\": \"")?;
        require_text(&report, name, "wf12-project.sixteen")?;
    }
    Ok(())
}

#[test]
fn sp16_sim_binary_scoped_filters_and_all_emit_verified_artifacts() -> Result<(), String> {
    let m1_dir = CleanupDir::new("wf_m1")?;
    let m2_dir = CleanupDir::new("wf_m2")?;
    let w3_dir = CleanupDir::new("wf_w3")?;
    let all_dir = CleanupDir::new("wf_all")?;
    std::thread::scope(|scope| -> Result<(), String> {
        let m1 = scope.spawn(|| run_m1_filter_case(m1_dir.path()));
        let m2 = scope.spawn(|| run_m2_filter_case(m2_dir.path()));
        let w3 = scope.spawn(|| run_w3_filter_case(w3_dir.path()));
        let all = scope.spawn(|| run_all_scope_case(all_dir.path()));
        m1.join()
            .map_err(|_| "m1 worker thread panicked".to_owned())??;
        m2.join()
            .map_err(|_| "m2 worker thread panicked".to_owned())??;
        w3.join()
            .map_err(|_| "w3 worker thread panicked".to_owned())??;
        all.join()
            .map_err(|_| "all worker thread panicked".to_owned())??;
        Ok(())
    })
}

#[test]
fn sp16_sim_binary_contract_help_version_boundary_and_parse_edges() -> Result<(), String> {
    let expected_version = format!("sp16-sim {}", env!("CARGO_PKG_VERSION"));
    for flag in ["--version", "-V"] {
        let out = sim_args(&[flag])?;
        let stdout = expect_success(&out, flag)?;
        let trimmed = stdout.trim_end();
        if trimmed != expected_version {
            return Err(format!(
                "{flag}: expected {expected_version:?}, got {trimmed:?}"
            ));
        }
        expect_empty_stderr(&out, flag)?;
    }
    for flag in ["--help", "-h"] {
        let out = sim_args(&[flag])?;
        let stdout = expect_success(&out, flag)?;
        expect_empty_stderr(&out, flag)?;
        require_text(&stdout, flag, "Usage:")?;
        require_text(&stdout, flag, "sp16-sim [--version | -V]")?;
        require_text(&stdout, flag, "--headless-smoke [--out-dir <dir>]")?;
        require_text(&stdout, flag, "--wf all|m0|m1|m2|m3] [--soak-blocks <N>]")?;
        require_text(&stdout, flag, "--render-parity-suite [--out-dir <dir>]")?;
        require_text(&stdout, flag, "sp16-sim [--help | -h]")?;
    }
    let out = sim_args(&[])?;
    let stdout = expect_success(&out, "no args")?;
    expect_empty_stderr(&out, "no args")?;
    require_text(&stdout, "no args", "Usage:")?;

    let max_dir = CleanupDir::new("max_soak_m0")?;
    let out = run_cmd(
        sim_cmd()
            .args([
                "--headless-smoke",
                "--wf=m0",
                "--soak-blocks=100000",
                "--out-dir",
            ])
            .arg(max_dir.path()),
    )?;
    let stdout = expect_success(&out, "--wf=m0 max soak")?;
    expect_empty_stderr(&out, "--wf=m0 max soak")?;
    require_text(&stdout, "m0 max soak", "WF-01..WF-03: 3/3 PASS")?;
    require_text(&stdout, "m0 max soak", "10 distinct 800x480 PNGs")?;
    require_text(&stdout, "m0 max soak", "1 WAVs")?;
    require_text(&stdout, "m0 max soak", "primary_wav=m0-smoke.wav")?;
    require_text(&stdout, "m0 max soak", "w2g-m1-report.json")?;
    if stdout.contains(", soak=") {
        return Err(format!("m0 max soak: unexpected soak note: {stdout}"));
    }
    verify_scope_artifacts(max_dir.path(), &M0_PNGS, &[], "m0")?;
    verify_wav_artifact(&max_dir.path().join("m0-smoke.wav"), "m0/m0-smoke.wav")?;
    let report_path = max_dir.path().join("w2g-m1-report.json");
    let report = verify_report_json(&report_path, "m0", "WF-01..WF-03", 3, 1..=3, "m0")?;
    require_text(&report, "m0 report", "\"config_path\": \"")?;
    require_text(&report, "m0 report", "sp16live.cbor")?;
    require_text(&report, "m0 report", "\"bundle_path\": null")?;
    let config_path = max_dir.path().join("config").join("sp16live.cbor");
    verify_nonempty_file(&config_path, "m0 config")?;
    if max_dir.path().join("w2g-m2-report.json").exists()
        || max_dir.path().join("w2g-v1-report.json").exists()
    {
        return Err("m0: unexpected extra scope report".to_owned());
    }

    let out = sim_args(&["--headless-smoke", "--wf="])?;
    expect_exit2(&out, "unsupported --wf scope ''")?;
    let out = sim_args(&["--headless-smoke", "--wf", ""])?;
    expect_exit2(&out, "unsupported --wf scope ''")?;
    let out = sim_args(&["--headless-smoke", "--soak-blocks="])?;
    expect_exit2(&out, "invalid --soak-blocks value ''")?;
    let out = sim_args(&["--render-parity-suite", "--wf", "all"])?;
    expect_exit2(&out, "missing --render-parity-suite <out_dir>")?;
    let out = sim_args(&["--headless-smoke", "--wf=all", "--render-parity-suite"])?;
    expect_exit2(&out, "use either --headless-smoke or --render-parity-suite")?;
    Ok(())
}
