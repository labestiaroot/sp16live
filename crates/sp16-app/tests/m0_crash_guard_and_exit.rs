use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

const BIN_PATH: &str = env!("CARGO_BIN_EXE_sp16live");
const MAX_CRASH_LOG_BYTES: usize = 65_536;
const MAX_CRASH_STDERR_BYTES: usize = 512;

static DIR_SEQ: AtomicU64 = AtomicU64::new(1);

fn make_temp_dir(tag: &str) -> Result<PathBuf, std::io::Error> {
    let pid = std::process::id();
    let seq = DIR_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("sp16_app_qa_{tag}_{pid}_{seq}"));
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

#[test]
fn vg_crash_01_abort_fault_exits_134_and_writes_bounded_crash_log_and_stderr(
) -> Result<(), Box<dyn std::error::Error>> {
    let dir = make_temp_dir("vg_crash_abort")?;
    let crash_log = dir.join("crash-abort.log");

    let output = Command::new(BIN_PATH)
        .arg("--test-fault")
        .arg("abort")
        .arg("--crash-log")
        .arg(&crash_log)
        .output()?;

    assert_eq!(output.status.code(), Some(134));
    assert!(output.stderr.len() <= MAX_CRASH_STDERR_BYTES);
    let stderr_str = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr_str.contains("SP16_CRASH sig=6"),
        "expected SP16_CRASH sig=6 in stderr, got: {stderr_str}"
    );

    let log_bytes = fs::read(&crash_log)?;
    assert!(!log_bytes.is_empty());
    assert!(log_bytes.len() < MAX_CRASH_LOG_BYTES);
    let log_str = String::from_utf8_lossy(&log_bytes);
    assert!(
        log_str.contains("SP16_CRASH sig=6"),
        "expected SP16_CRASH sig=6 in crash log, got: {log_str}"
    );

    let _ = fs::remove_dir_all(&dir);
    Ok(())
}

#[test]
fn vg_crash_01_panic_fault_routes_to_abort_exits_134_and_writes_bounded_log(
) -> Result<(), Box<dyn std::error::Error>> {
    let dir = make_temp_dir("vg_crash_panic")?;
    let crash_log = dir.join("crash-panic.log");

    let output = Command::new(BIN_PATH)
        .arg("--test-fault=panic")
        .arg("--crash-log")
        .arg(&crash_log)
        .output()?;

    assert_eq!(output.status.code(), Some(134));
    assert!(output.stderr.len() <= MAX_CRASH_STDERR_BYTES);
    let stderr_str = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr_str.contains("SP16_CRASH sig=6"),
        "expected SP16_CRASH sig=6 in stderr, got: {stderr_str}"
    );

    let log_bytes = fs::read(&crash_log)?;
    assert!(!log_bytes.is_empty());
    assert!(log_bytes.len() < MAX_CRASH_LOG_BYTES);
    let log_str = String::from_utf8_lossy(&log_bytes);
    assert!(
        log_str.contains("SP16_CRASH sig=6"),
        "expected SP16_CRASH sig=6 in crash log, got: {log_str}"
    );

    let _ = fs::remove_dir_all(&dir);
    Ok(())
}

#[test]
fn boot_contract_exit_next_writes_atomic_menu_and_poweroff_and_rejects_forbidden_paths(
) -> Result<(), Box<dyn std::error::Error>> {
    let dir = make_temp_dir("exit_next")?;
    let next_path = dir.join("sp16-next");

    // 1. --exit-next menu -> writes "menu\n", hard_mute=true, standby_ack=false
    let out_menu = Command::new(BIN_PATH)
        .arg("--exit-next")
        .arg("menu")
        .arg("--next-path")
        .arg(&next_path)
        .output()?;
    assert!(out_menu.status.success());
    let stdout_menu = String::from_utf8_lossy(&out_menu.stdout);
    assert!(stdout_menu.contains("hard_mute=true"));
    assert!(stdout_menu.contains("standby_ack=false"));
    assert_eq!(fs::read_to_string(&next_path)?, "menu\n");

    // 2. --exit-next poweroff -> writes "poweroff\n", hard_mute=true, standby_ack=true
    let out_poweroff = Command::new(BIN_PATH)
        .arg("--exit-next")
        .arg("poweroff")
        .arg("--next-path")
        .arg(&next_path)
        .output()?;
    assert!(out_poweroff.status.success());
    let stdout_poweroff = String::from_utf8_lossy(&out_poweroff.stdout);
    assert!(stdout_poweroff.contains("hard_mute=true"));
    assert!(stdout_poweroff.contains("standby_ack=true"));
    assert_eq!(fs::read_to_string(&next_path)?, "poweroff\n");

    // Verify no leftover temp files in directory.
    let names: Vec<String> = fs::read_dir(&dir)?
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec!["sp16-next".to_owned()]);

    // 3. Forbidden ZERO-FLASH target path (/dev/mtd0) is rejected with non-zero exit.
    let out_forbidden = Command::new(BIN_PATH)
        .arg("--exit-next")
        .arg("menu")
        .arg("--next-path")
        .arg("/dev/mtd0")
        .output()?;
    assert!(!out_forbidden.status.success());

    // 4. Invalid next target (path traversal) is rejected with non-zero exit.
    let out_bad_target = Command::new(BIN_PATH)
        .arg("--exit-next")
        .arg("../escape")
        .arg("--next-path")
        .arg(&next_path)
        .output()?;
    assert!(!out_bad_target.status.success());

    // 5. --self-check passes cleanly with 12/12 invariants verified.
    let out_self_check = Command::new(BIN_PATH).arg("--self-check").output()?;
    assert!(out_self_check.status.success());
    let stdout_sc = String::from_utf8_lossy(&out_self_check.stdout);
    assert!(stdout_sc.contains("PASS (12/12 invariants verified)"));

    let _ = fs::remove_dir_all(&dir);
    Ok(())
}
