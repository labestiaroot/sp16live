#![forbid(unsafe_code)]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

//! Executable regression tests for `fix/convergence-c1-hardening`:
//! - `C1-B01`: `sp16_core::midi::DinBudget` 20.97152 s (`65_536` wraparound) and 60 s idle saturation.
//! - `C1-D02`: `scripts/analyze-telemetry.py` rejection of `rt_latency_over_budget` and `SKIP_HOST`/`EMU` grades.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use sp16_core::midi::DinBudget;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        let id = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("sp16_c1_reg_{}_{}_{}", tag, std::process::id(), id));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp telemetry dir");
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

fn analyze_telemetry_script() -> PathBuf {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let repo_root = manifest_dir
        .parent()
        .and_then(Path::parent)
        .expect("resolve workspace root from CARGO_MANIFEST_DIR");
    let script = repo_root.join("scripts").join("analyze-telemetry.py");
    assert!(
        script.is_file(),
        "analyze-telemetry.py must exist at {}",
        script.display()
    );
    script
}

fn write_base_telemetry_files(root: &Path, status_json: &str, evidence_jsonl: &str) {
    fs::write(root.join("sp16-app-status.json"), status_json).expect("write sp16-app-status.json");
    fs::write(root.join("evidence.jsonl"), evidence_jsonl).expect("write evidence.jsonl");
    fs::write(
        root.join("sp16live-0.jsonl"),
        concat!(
            "{\"ts_us\":1000,\"kind\":\"AudioTick\",\"dsp_load_pct\":35,\"xrun_count\":0,",
            "\"temp_mc\":45000,\"ram_used_mib\":120,\"active_voices\":4,\"code\":0,",
            "\"rt_latency_us\":[120,180,240,310,400]}\n"
        ),
    )
    .expect("write sp16live-0.jsonl");
    fs::write(root.join("dmesg.txt"), "audio subsystem nominal\n").expect("write dmesg.txt");
    fs::write(root.join("pstore.txt"), "").expect("write pstore.txt");
}

// ============================================================================
// C1-B01: DinBudget 20.97152 s (65,536 byte) & 60 s Idle Saturation
// ============================================================================

#[test]
fn c1_b01_din_budget_20_97s_idle_saturation() {
    let cap = DinBudget::DEFAULT_CAPACITY_BYTES;
    let mut budget = DinBudget::new(cap);

    // Initialize timestamp at a non-zero monotonic mark and saturate budget to cap.
    let t0 = 1_000u64;
    assert!(
        budget.try_consume(t0, cap),
        "initial consume up to capacity must succeed"
    );
    assert_eq!(budget.debt_bytes(), cap);
    assert!(
        !budget.try_consume(t0, 1),
        "budget at cap must reject additional bytes before time advances"
    );

    // Advance by exactly 20_971_520 us:
    // 20_971_520 * 3_125 / 1_000_000 == 65_536 (exact u16 wraparound point).
    let t_wrap = t0 + 20_971_520;
    budget.tick(t_wrap);
    assert_eq!(
        budget.debt_bytes(),
        0,
        "debt_bytes must drain cleanly to 0 at 20.97152 s (65_536 wraparound point)"
    );
    assert!(
        budget.try_consume(t_wrap, cap),
        "try_consume must succeed after 20.97152 s idle drain"
    );
    assert_eq!(budget.debt_bytes(), cap);

    // Advance by 60_000_000 us (60 s idle -> 187_500 bytes replenished before saturation).
    let t_60s = t_wrap + 60_000_000;
    budget.tick(t_60s);
    assert_eq!(
        budget.debt_bytes(),
        0,
        "debt_bytes must drain cleanly to 0 after 60 s idle"
    );
    assert!(
        budget.try_consume(t_60s, cap),
        "try_consume must succeed after 60 s idle drain"
    );
    assert_eq!(budget.debt_bytes(), cap);

    // Verify direct try_consume across another 20_971_520 us gap without a separate tick() call.
    let t_wrap_direct = t_60s + 20_971_520;
    assert!(
        budget.try_consume(t_wrap_direct, 24),
        "direct try_consume after 20.97152 s idle must drain debt and accept new bytes"
    );
    assert_eq!(budget.debt_bytes(), 24);
}

// ============================================================================
// C1-D02: analyze-telemetry.py Rejects RT Latency Over Budget
// ============================================================================

#[test]
fn c1_d02_analyze_telemetry_rejects_rt_latency_over_budget() {
    let tmp = TempDirGuard::new("d02_rt_latency");
    let status_json = concat!(
        "{",
        "\"app\":\"sp16live\",",
        "\"rt_p99_us\":1900.0,",
        "\"xrun_count\":0,",
        "\"ram_used_mib\":120,",
        "\"temp_mc\":45000",
        "}\n"
    );
    let evidence_jsonl = concat!(
        "{\"phase\":\"P5\",\"status\":\"PASS\",\"grade\":\"H\",",
        "\"metrics\":{\"xruns\":0,\"ssi_faults\":0,\"rt_allocs\":0}}\n",
        "{\"summary\":true,\"total_pass\":1,\"total_fail\":0,\"total_skip\":0,\"grade\":\"H\"}\n"
    );
    write_base_telemetry_files(tmp.path(), status_json, evidence_jsonl);

    let output = Command::new("python3")
        .arg(analyze_telemetry_script())
        .arg(tmp.path())
        .arg("--json")
        .output()
        .expect("execute scripts/analyze-telemetry.py");

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success(),
        "analyze-telemetry.py must fail when rt_p99_us=1900.0 > 1451.25; stdout={stdout}, stderr={stderr}"
    );
    assert!(
        stdout.contains("rt_latency_over_budget"),
        "JSON summary must report rt_latency_over_budget; stdout={stdout}, stderr={stderr}"
    );

    let summary_text = fs::read_to_string(tmp.path().join("telemetry-summary.json"))
        .expect("read generated telemetry-summary.json");
    assert!(
        summary_text.contains("\"rt_latency_over_budget\""),
        "telemetry-summary.json must contain rt_latency_over_budget; summary={summary_text}"
    );
    assert!(
        !summary_text.contains("\"grade\": \"H\""),
        "over-budget RT latency must not receive grade H; summary={summary_text}"
    );
}

// ============================================================================
// C1-D02: analyze-telemetry.py Rejects SKIP_HOST Phase & EMU Grade
// ============================================================================

#[test]
fn c1_d02_analyze_telemetry_rejects_skip_host_and_emu_grade() {
    let tmp = TempDirGuard::new("d02_skip_host_emu");
    let status_json = concat!(
        "{",
        "\"app\":\"sp16live\",",
        "\"rt_p99_us\":400.0,",
        "\"xrun_count\":0,",
        "\"ram_used_mib\":120,",
        "\"temp_mc\":45000",
        "}\n"
    );
    let evidence_jsonl = concat!(
        "{\"phase\":\"P5\",\"status\":\"SKIP_HOST\",\"grade\":\"EMU\"}\n",
        "{\"summary\":true,\"total_pass\":0,\"total_fail\":0,\"total_skip\":1,\"grade\":\"EMU\"}\n"
    );
    write_base_telemetry_files(tmp.path(), status_json, evidence_jsonl);

    let output = Command::new("python3")
        .arg(analyze_telemetry_script())
        .arg(tmp.path())
        .arg("--json")
        .output()
        .expect("execute scripts/analyze-telemetry.py");

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success(),
        "analyze-telemetry.py must fail on SKIP_HOST phase and EMU grade; stdout={stdout}, stderr={stderr}"
    );
    assert!(
        !stdout.contains("\"grade\": \"H\""),
        "verdict must NOT be grade H when evidence has SKIP_HOST and EMU; stdout={stdout}"
    );
    assert!(
        stdout.contains("\"grade\": \"EMU\""),
        "verdict should reflect EMU grade; stdout={stdout}"
    );
    assert!(
        stdout.contains("evidence_non_pass:P5:SKIP_HOST"),
        "failures must report SKIP_HOST non-pass phase; stdout={stdout}"
    );
    assert!(
        stdout.contains("evidence_grade:EMU"),
        "failures must report non-H evidence grade; stdout={stdout}"
    );
}
