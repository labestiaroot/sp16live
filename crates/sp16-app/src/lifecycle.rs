#![allow(dead_code)]
use std::panic;
use std::process;

use sp16_core::{
    crc16_x25 as core_crc16_x25, unswab32_rx, PanelTxFrame, PANEL_CRC_LEN, PANEL_FRAME_LEN,
    PANEL_FRAME_WORDS, PANEL_LED_COUNT, PANEL_TX_DIMMER_IDX, PANEL_TX_HARD_MUTE_IDX,
    PANEL_TX_HEADER, PANEL_TX_STANDBY_ACK_IDX, PANEL_TX_SYNC_IDX, PANEL_TX_SYNC_MARKER,
    SPI_DIMMER_MIN, SPI_LED_RGB_MAX,
};
use sp16_hal_sys::{
    alsa_teardown_order, crash_guard_install, crash_guard_register_fds, crc16_x25 as hal_crc16_x25,
    is_forbidden_device_path, is_valid_next_target, validate_device_path, write_next_target,
    HalStatus,
};

pub const DEFAULT_NEXT_PATH: &str = "/run/sp16-next";

/// Linux `O_NOFOLLOW` flag value (architecture-specific: `0o100000` on ARM/AArch64,
/// `0o400000` on x86/x86_64).
#[cfg(all(unix, any(target_arch = "arm", target_arch = "aarch64")))]
const O_NOFOLLOW_FLAG: i32 = 0o100000;
#[cfg(all(unix, any(target_arch = "x86", target_arch = "x86_64")))]
const O_NOFOLLOW_FLAG: i32 = 0o400000;
#[cfg(all(
    unix,
    not(any(
        target_arch = "arm",
        target_arch = "aarch64",
        target_arch = "x86",
        target_arch = "x86_64"
    ))
))]
const O_NOFOLLOW_FLAG: i32 = 0o400000;

/// Mandatory `RED-09` slave-first Triple-SSI ALSA teardown order.
pub const EXPECTED_RED_09_TEARDOWN_ORDER: [&str; 5] = [
    "hw:ak4452audio,1c",
    "hw:ak4452audio,1p",
    "hw:ak4452audio,0c",
    "hw:ak4452audio,0p",
    "hw:ak4458audio,0p",
];

/// Resolved `BOOT-CONTRACT v0.2` environment propagated by `sp16-app-init.sh`.
#[derive(Clone, Eq, PartialEq, Debug)]
pub struct BootContractEnv {
    pub unit: String,
    pub app_id: String,
    pub app_dir: String,
    pub stick: String,
    pub home: String,
    pub kernel: String,
}

impl BootContractEnv {
    /// Reads and validates the boot contract environment, defaulting safely
    /// (desktop / QEMU) when variables are absent or invalid.
    pub fn from_env() -> Self {
        let unit = std::env::var("BOOTMENU_UNIT")
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "sp16live".to_owned());
        let raw_app_id = std::env::var("BOOTMENU_APP_ID")
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "sp16live".to_owned());
        let app_id = if Self::valid_app_id(&raw_app_id) {
            raw_app_id
        } else {
            "sp16live".to_owned()
        };
        let app_dir = std::env::var("BOOTMENU_APP_DIR")
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| ".".to_owned());
        let stick = std::env::var("BOOTMENU_STICK")
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or_default();
        let home = std::env::var("HOME")
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or_default();
        let kernel = std::env::var("BOOTMENU_KERNEL")
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "6.12".to_owned());
        Self {
            unit,
            app_id,
            app_dir,
            stick,
            home,
            kernel,
        }
    }

    fn valid_app_id(value: &str) -> bool {
        !value.is_empty()
            && value.len() <= 32
            && value
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
    }

    /// Resolves the canonical `bootmenu.next` target for a requested target.
    ///
    /// LIF-01: `sp16-app-init.sh` (`sp16-bootlib.sh` `sp16_valid_next`)
    /// treats `"menu"` as return-to-menu and *any other* `[a-z0-9_-]`
    /// token as an app id to chain into. `"poweroff"` is therefore NOT a
    /// valid `/run/sp16-next` token — writing it would make init search
    /// for an app literally named `poweroff`. Clean shutdown must not
    /// write `"poweroff"` at all (see [`write_sp16_next`]); the safe
    /// fall-through token is `"menu"`.
    pub fn resolve_next_target(requested: &str) -> &'static str {
        match requested {
            "menu" => "menu",
            "sp16live" => "sp16live",
            // LIF-01: never resolve a shutdown request to a "poweroff"
            // token; init would misread it as an app id.
            _ => "menu",
        }
    }

    /// Resolves the primary data directory: `HOME` -> `BOOTMENU_STICK/sp16live`
    /// -> fallback.
    pub fn primary_data_dir(&self) -> std::path::PathBuf {
        if !self.home.is_empty() {
            std::path::PathBuf::from(&self.home)
        } else if !self.stick.is_empty() {
            std::path::PathBuf::from(&self.stick).join("sp16live")
        } else {
            std::path::PathBuf::from("./sp16live-data")
        }
    }

    /// Alias for `primary_data_dir`.
    pub fn data_dir(&self) -> std::path::PathBuf {
        self.primary_data_dir()
    }
}

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct CleanExitReport {
    pub hard_mute: bool,
    pub standby_ack: bool,
    pub frame_crc: u16,
    pub alsa_order: [&'static str; 5],
}

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum TestFaultKind {
    Abort,
    Panic,
}

impl TestFaultKind {
    pub fn parse(token: &str) -> Option<Self> {
        match token {
            "abort" => Some(Self::Abort),
            "panic" => Some(Self::Panic),
            _ => None,
        }
    }
}

/// Builds and verifies the sealed `PanelTxFrame` for clean `BOOT-CONTRACT v0.2` exit:
/// `TX[102] = 1` (HardMute), `TX[103] = 0` for `menu` / chained app, `TX[103] = 1` for `poweroff`.
pub fn build_clean_exit_frame(
    target: &str,
) -> Result<([u8; PANEL_FRAME_LEN], [u32; PANEL_FRAME_WORDS], u16), &'static str> {
    if !is_valid_next_target(target) {
        return Err("invalid BOOT-CONTRACT v0.2 next target");
    }

    let standby = target == "poweroff";
    let mut tx = PanelTxFrame::new_hard_mute();
    tx.set_hard_mute(true);
    tx.set_standby_ack(standby);

    let sealed = tx.seal();
    let swab = tx.seal_swab32();

    if sealed[0] != PANEL_TX_HEADER {
        return Err("clean exit PanelTxFrame header mismatch");
    }
    for &led in &sealed[1..=PANEL_LED_COUNT] {
        if led != 0 || led > SPI_LED_RGB_MAX {
            return Err("clean exit PanelTxFrame LEDs must be dark and clamped <= 74");
        }
    }
    if sealed[PANEL_TX_HARD_MUTE_IDX] != 1 {
        return Err("clean exit PanelTxFrame failed to assert HardMute TX[102]=1");
    }
    if sealed[PANEL_TX_STANDBY_ACK_IDX] != u8::from(standby) {
        return Err("clean exit PanelTxFrame TX[103] standby bit mismatch");
    }
    if sealed[PANEL_TX_DIMMER_IDX] != SPI_DIMMER_MIN {
        return Err("clean exit PanelTxFrame dimmer mismatch");
    }
    if sealed[PANEL_TX_SYNC_IDX] != PANEL_TX_SYNC_MARKER {
        return Err("clean exit PanelTxFrame sync marker TX[119]!=0xAA");
    }

    let crc_core = core_crc16_x25(&sealed[..PANEL_CRC_LEN]);
    let crc_hal = hal_crc16_x25(&sealed[..PANEL_CRC_LEN]);
    let crc_wire = u16::from_le_bytes([sealed[124], sealed[125]]);
    if crc_core != crc_hal || crc_core != crc_wire {
        return Err("clean exit PanelTxFrame CRC-16/X-25 mismatch");
    }
    if unswab32_rx(&swab) != sealed {
        return Err("clean exit PanelTxFrame swab32 round-trip mismatch");
    }

    Ok((sealed, swab, crc_wire))
}

/// Writes the `/run/sp16-next` handoff token for `target` (LIF-01).
///
/// `sp16_valid_next` in `sp16-bootlib.sh` accepts only `"menu"` or a
/// valid app id (`[a-z0-9_-]{1,32}`); any other token in the file is
/// treated as an app id to chain. Therefore:
///
/// * `"menu"` (menu return) and valid app ids are written atomically.
/// * `"poweroff"` (clean shutdown) is **never written**: the panel
///   standby frame (`TX[103]=1`) already signals power-off, and writing
///   the token would confuse init into launching a nonexistent
///   `poweroff` app. This is a successful no-op, not an error.
pub fn write_sp16_next(next_path: &str, target: &str) -> Result<(), &'static str> {
    if !is_valid_next_target(target) {
        return Err("invalid BOOT-CONTRACT v0.2 next target");
    }
    if target == "poweroff" {
        return Ok(());
    }
    match write_next_target(next_path, target) {
        Ok(()) => Ok(()),
        Err(HalStatus::ForbiddenPath) => Err("write_next_target blocked forbidden path"),
        Err(HalStatus::InvalidArg) => Err("write_next_target rejected invalid argument"),
        Err(HalStatus::Unsupported) => Err("write_next_target unsupported on this host"),
        Err(HalStatus::SysError | HalStatus::Timeout | HalStatus::Ok) => {
            Err("write_next_target I/O failure")
        }
    }
}

/// Executes the deterministic `BOOT-CONTRACT v0.2` clean exit sequence:
/// 1. Validates `target` and `next_path` (`ZERO-FLASH` guard).
/// 2. Builds and verifies hard-mute `PanelTxFrame` (`TX[102]=1`, `TX[103]=0` for `menu` / `1` for `poweroff`).
/// 3. Verifies `RED-09` slave-first ALSA teardown order.
/// 4. Atomically writes `<target>\n` to `next_path` via [`write_sp16_next`]
///    (skipped entirely for `"poweroff"`, LIF-01).
pub fn execute_clean_exit(target: &str, next_path: &str) -> Result<CleanExitReport, &'static str> {
    if !is_valid_next_target(target) {
        return Err("invalid BOOT-CONTRACT v0.2 next target");
    }
    match validate_device_path(next_path) {
        Ok(()) => {}
        Err(HalStatus::ForbiddenPath) => return Err("forbidden device path for --next-path"),
        Err(_) => return Err("invalid --next-path argument"),
    }

    let (sealed, _swab, frame_crc) = build_clean_exit_frame(target)?;

    let alsa_order = alsa_teardown_order();
    if alsa_order != EXPECTED_RED_09_TEARDOWN_ORDER {
        return Err("RED-09 slave-first ALSA teardown order mismatch");
    }

    match write_sp16_next(next_path, target) {
        Ok(()) => Ok(CleanExitReport {
            hard_mute: sealed[PANEL_TX_HARD_MUTE_IDX] == 1,
            standby_ack: sealed[PANEL_TX_STANDBY_ACK_IDX] == 1,
            frame_crc,
            alsa_order,
        }),
        Err(e) => Err(e),
    }
}

/// Installs `sp16_hal_sys::crash_guard_install()`, registers the optional crash log path,
/// sets a zero-unwind panic hook routing to `std::process::abort()`, and triggers a
/// controlled fault for `VG-CRASH-01` verification without any `unsafe` in `sp16-app`.
pub fn execute_test_fault(
    kind: TestFaultKind,
    crash_log_path: Option<&str>,
) -> Result<(), &'static str> {
    match crash_guard_register_fds(-1, -1, crash_log_path) {
        Ok(()) => {}
        Err(HalStatus::ForbiddenPath) => return Err("forbidden path for --crash-log"),
        Err(_) => return Err("invalid --crash-log path"),
    }

    if crash_guard_install().is_err() {
        return Err("crash_guard_install failed");
    }

    panic::set_hook(Box::new(|_info| {
        process::abort();
    }));

    match kind {
        TestFaultKind::Abort => process::abort(),
        TestFaultKind::Panic => {
            let empty: [u8; 0] = [];
            let idx = std::hint::black_box(0usize);
            let _ = std::hint::black_box(empty[idx]);
            process::abort()
        }
    }
}

pub const STANDBY_EXIT_CODE: i32 = 76;

#[derive(Clone, Eq, PartialEq, Debug)]
pub enum StandbyRefusal {
    NoHandoffPath,
    RelativePath,
    ForbiddenFlashPath,
    PersistFailed(String),
    ReceiptWriteFailed(String),
}

#[derive(Clone, Debug, Default)]
pub struct StandbyHandoff {
    pub receipt_path: Option<std::path::PathBuf>,
    pub handoff_path: Option<std::path::PathBuf>,
    pub path: Option<std::path::PathBuf>,
    pub ready_path: Option<std::path::PathBuf>,
    pub receipt: Option<std::path::PathBuf>,
    pub handoff: Option<std::path::PathBuf>,
}

impl StandbyHandoff {
    pub fn new() -> Self {
        Self::from_env()
    }

    pub fn from_env() -> Self {
        let p = std::env::var_os("BOOTMENU_STANDBY_READY").map(std::path::PathBuf::from);
        Self {
            receipt_path: p.clone(),
            handoff_path: p.clone(),
            path: p.clone(),
            ready_path: p.clone(),
            receipt: p.clone(),
            handoff: p,
        }
    }

    pub fn with_receipt_path(path: impl Into<std::path::PathBuf>) -> Self {
        Self::with_path(Some(path.into()))
    }

    pub fn with_handoff_path(path: impl Into<std::path::PathBuf>) -> Self {
        Self::with_path(Some(path.into()))
    }

    pub fn with_path(path: Option<std::path::PathBuf>) -> Self {
        Self {
            receipt_path: path.clone(),
            handoff_path: path.clone(),
            path: path.clone(),
            ready_path: path.clone(),
            receipt: path.clone(),
            handoff: path,
        }
    }

    pub fn from_path(path: impl Into<std::path::PathBuf>) -> Self {
        Self::with_path(Some(path.into()))
    }

    pub fn from_receipt_path(path: impl Into<std::path::PathBuf>) -> Self {
        Self::with_path(Some(path.into()))
    }

    pub fn from_handoff_path(path: impl Into<std::path::PathBuf>) -> Self {
        Self::with_path(Some(path.into()))
    }

    fn primary_path(&self) -> Option<&std::path::PathBuf> {
        self.receipt_path
            .as_ref()
            .or(self.handoff_path.as_ref())
            .or(self.path.as_ref())
            .or(self.ready_path.as_ref())
            .or(self.receipt.as_ref())
            .or(self.handoff.as_ref())
    }

    pub fn offered(&self) -> bool {
        self.primary_path()
            .map(|p| !p.as_os_str().is_empty() && p.is_absolute())
            .unwrap_or(false)
    }

    pub fn prepare<F>(&self, persist: F) -> Result<i32, StandbyRefusal>
    where
        F: FnOnce() -> Result<(), String>,
    {
        let path = self
            .primary_path()
            .cloned()
            .ok_or(StandbyRefusal::NoHandoffPath)?;
        if path.as_os_str().is_empty() {
            return Err(StandbyRefusal::NoHandoffPath);
        }
        if !path.is_absolute() {
            return Err(StandbyRefusal::RelativePath);
        }
        if is_forbidden_device_path(&path.to_string_lossy()) {
            return Err(StandbyRefusal::ForbiddenFlashPath);
        }

        let mut prefix = std::path::PathBuf::new();
        let mut deepest_existing: Option<std::path::PathBuf> = None;
        for comp in path.components() {
            match comp {
                std::path::Component::ParentDir => {
                    return Err(StandbyRefusal::ForbiddenFlashPath);
                }
                std::path::Component::RootDir
                | std::path::Component::CurDir
                | std::path::Component::Prefix(_) => {
                    prefix.push(comp.as_os_str());
                }
                std::path::Component::Normal(seg) => {
                    prefix.push(seg);
                    if let Ok(meta) = std::fs::symlink_metadata(&prefix) {
                        if meta.file_type().is_symlink() {
                            return Err(StandbyRefusal::ForbiddenFlashPath);
                        }
                        deepest_existing = Some(prefix.clone());
                    }
                }
            }
        }
        if let Some(ancestor) = deepest_existing {
            if let Ok(canon) = std::fs::canonicalize(&ancestor) {
                if is_forbidden_device_path(&canon.to_string_lossy()) {
                    return Err(StandbyRefusal::ForbiddenFlashPath);
                }
                if let Ok(rem) = path.strip_prefix(&ancestor) {
                    let resolved = canon.join(rem);
                    if is_forbidden_device_path(&resolved.to_string_lossy()) {
                        return Err(StandbyRefusal::ForbiddenFlashPath);
                    }
                }
            }
        }

        persist().map_err(StandbyRefusal::PersistFailed)?;

        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                if let Err(e) = std::fs::create_dir_all(parent) {
                    return Err(StandbyRefusal::ReceiptWriteFailed(e.to_string()));
                }
            }
        }

        let mut opts = std::fs::OpenOptions::new();
        opts.create(true).write(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.custom_flags(O_NOFOLLOW_FLAG);
        }
        match opts.open(&path) {
            Ok(f) => {
                if let Err(e) = f.sync_all() {
                    return Err(StandbyRefusal::ReceiptWriteFailed(e.to_string()));
                }
            }
            Err(e) => {
                return Err(StandbyRefusal::ReceiptWriteFailed(e.to_string()));
            }
        }

        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                if let Ok(dir) = std::fs::File::open(parent) {
                    let _ = dir.sync_all();
                }
            }
        }

        Ok(STANDBY_EXIT_CODE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sp16_hal_sys::{
        crash_guard_format_summary, shutdown_clear, shutdown_requested, shutdown_signal,
    };
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_next_path(tag: &str) -> Option<(PathBuf, PathBuf)> {
        let pid = process::id();
        let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("sp16lifecycle_{tag}_{pid}_{seq}"));
        if fs::create_dir_all(&dir).is_err() {
            return None;
        }
        let path = dir.join("sp16-next");
        Some((dir, path))
    }

    #[test]
    fn clean_exit_frame_targets_validate_and_assert_hardmute_standby_crc() {
        for (target, expect_standby) in [("menu", false), ("poweroff", true), ("sp16live", false)] {
            match build_clean_exit_frame(target) {
                Ok((sealed, swab, crc)) => {
                    assert_eq!(sealed[0], sp16_core::PANEL_TX_HEADER);
                    assert_eq!(sealed[PANEL_TX_HARD_MUTE_IDX], 1);
                    assert_eq!(
                        sealed[PANEL_TX_STANDBY_ACK_IDX],
                        u8::from(expect_standby),
                        "target {target}"
                    );
                    assert_eq!(sealed[PANEL_TX_DIMMER_IDX], SPI_DIMMER_MIN);
                    assert_eq!(sealed[PANEL_TX_SYNC_IDX], PANEL_TX_SYNC_MARKER);
                    assert_eq!(u16::from_le_bytes([sealed[124], sealed[125]]), crc);
                    assert_eq!(
                        core_crc16_x25(&sealed[..PANEL_CRC_LEN]),
                        hal_crc16_x25(&sealed[..PANEL_CRC_LEN])
                    );
                    assert_eq!(unswab32_rx(&swab), sealed);
                    for &led in &sealed[1..=PANEL_LED_COUNT] {
                        assert!(led == 0 && led <= SPI_LED_RGB_MAX);
                    }
                }
                Err(err) => assert_eq!(err, "", "target {target} unexpectedly rejected"),
            }
            assert!(is_valid_next_target(target));
        }

        for bad in ["", "../menu", "MENU", "menu/sub", "reboot.now", "poweroff/"] {
            assert_eq!(
                build_clean_exit_frame(bad),
                Err("invalid BOOT-CONTRACT v0.2 next target"),
                "bad target {bad:?}"
            );
            assert_eq!(
                execute_clean_exit(bad, "/tmp/sp16-unused"),
                Err("invalid BOOT-CONTRACT v0.2 next target"),
                "bad target {bad:?}"
            );
        }
    }

    #[test]
    fn execute_clean_exit_writes_targets_and_rejects_forbidden_bad_io_paths() {
        if let Some((dir, next_file)) = temp_next_path("exit") {
            if let Some(next_str) = next_file.to_str() {
                match execute_clean_exit("menu", next_str) {
                    Ok(report) => {
                        assert!(report.hard_mute);
                        assert!(!report.standby_ack);
                        assert_eq!(report.alsa_order, EXPECTED_RED_09_TEARDOWN_ORDER);
                        assert!(report.frame_crc != 0);
                    }
                    Err(err) => assert_eq!(err, "", "menu exit unexpectedly failed"),
                }
                assert_eq!(
                    fs::read_to_string(&next_file).ok().as_deref(),
                    Some("menu\n")
                );

                match execute_clean_exit("poweroff", next_str) {
                    Ok(report) => {
                        assert!(report.hard_mute);
                        assert!(report.standby_ack);
                    }
                    Err(err) => assert_eq!(err, "", "poweroff exit unexpectedly failed"),
                }
                // LIF-01: clean shutdown must NOT write "poweroff" to
                // /run/sp16-next (init would treat it as an app id); the
                // previous "menu\n" contents remain untouched.
                assert_eq!(
                    fs::read_to_string(&next_file).ok().as_deref(),
                    Some("menu\n")
                );

                match execute_clean_exit("sp16live", next_str) {
                    Ok(report) => {
                        assert!(report.hard_mute);
                        assert!(!report.standby_ack);
                    }
                    Err(err) => assert_eq!(err, "", "chained exit unexpectedly failed"),
                }
                assert_eq!(
                    fs::read_to_string(&next_file).ok().as_deref(),
                    Some("sp16live\n")
                );

                // Trailing slash path passes device validation but write rejects it.
                let trailing = format!("{next_str}/");
                assert_eq!(
                    execute_clean_exit("menu", &trailing),
                    Err("write_next_target rejected invalid argument")
                );

                // Missing parent directory triggers deterministic I/O failure.
                let missing = dir.join("missing").join("sp16-next");
                if let Some(missing_str) = missing.to_str() {
                    assert_eq!(
                        execute_clean_exit("menu", missing_str),
                        Err("write_next_target I/O failure")
                    );
                }
            }
            let _ = fs::remove_dir_all(&dir);
        }

        // LIF-01: resolve_next_target never yields a "poweroff" token.
        assert_eq!(BootContractEnv::resolve_next_target("menu"), "menu");
        assert_eq!(BootContractEnv::resolve_next_target("poweroff"), "menu");
        assert_eq!(BootContractEnv::resolve_next_target("sp16live"), "sp16live");
        assert_eq!(BootContractEnv::resolve_next_target("bogus"), "menu");
        assert_eq!(BootContractEnv::resolve_next_target(""), "menu");

        // Forbidden device paths and empty paths are rejected before any frame/write.
        let forbidden = concat!("/dev/", "mtd0");
        assert_eq!(
            execute_clean_exit("menu", forbidden),
            Err("forbidden device path for --next-path")
        );
        let forbidden_wdt = concat!("/dev/", "watchdog");
        assert_eq!(
            execute_clean_exit("menu", forbidden_wdt),
            Err("forbidden device path for --next-path")
        );
        assert_eq!(
            execute_clean_exit("menu", ""),
            Err("invalid --next-path argument")
        );
    }

    #[test]
    fn test_fault_parse_crash_guard_paths_and_summary_signal_helpers() {
        assert_eq!(TestFaultKind::parse("abort"), Some(TestFaultKind::Abort));
        assert_eq!(TestFaultKind::parse("panic"), Some(TestFaultKind::Panic));
        assert_eq!(TestFaultKind::parse(""), None);
        assert_eq!(TestFaultKind::parse("Abort"), None);
        assert_eq!(TestFaultKind::parse("segv"), None);

        assert_eq!(
            execute_test_fault(TestFaultKind::Abort, Some(concat!("/dev/", "mtd0"))),
            Err("forbidden path for --crash-log")
        );
        assert_eq!(
            execute_test_fault(TestFaultKind::Panic, Some(concat!("/dev/", "watchdog"))),
            Err("forbidden path for --crash-log")
        );
        assert_eq!(
            execute_test_fault(TestFaultKind::Abort, Some("")),
            Err("invalid --crash-log path")
        );

        shutdown_clear();
        assert!(!shutdown_requested());
        assert_eq!(shutdown_signal(), 0);

        let mut summary = [0u8; 256];
        let len = crash_guard_format_summary(11, 3, 0x0123_4567_89ab_cdef, 1_048_576, &mut summary);
        assert_eq!(
            core::str::from_utf8(&summary[..len]),
            Ok("SP16_CRASH sig=11 phase=3 clap=0x0123456789abcdef budget=1048576\n")
        );
        assert_eq!(crash_guard_format_summary(11, 0, 0, 0, &mut []), 0);
    }

    #[test]
    fn write_sp16_next_menu_writes_poweroff_never_writes() {
        if let Some((dir, next_file)) = temp_next_path("write_next") {
            if let Some(next_str) = next_file.to_str() {
                // menu return writes the menu token
                assert_eq!(write_sp16_next(next_str, "menu"), Ok(()));
                assert_eq!(
                    fs::read_to_string(&next_file).ok().as_deref(),
                    Some("menu\n")
                );
                // LIF-01: clean shutdown writes nothing (no app-id confusion)
                assert_eq!(write_sp16_next(next_str, "poweroff"), Ok(()));
                assert_eq!(
                    fs::read_to_string(&next_file).ok().as_deref(),
                    Some("menu\n")
                );
                // chained app ids still write through
                assert_eq!(write_sp16_next(next_str, "sp16live"), Ok(()));
                assert_eq!(
                    fs::read_to_string(&next_file).ok().as_deref(),
                    Some("sp16live\n")
                );
                assert_eq!(
                    write_sp16_next(next_str, "BAD/TOKEN"),
                    Err("invalid BOOT-CONTRACT v0.2 next target")
                );
            }
            let _ = fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn standby_handoff_persist_before_receipt_and_refusal() {
        let dir = std::env::temp_dir();
        let pid = std::process::id();
        let seq = 9999u64;
        let receipt = dir.join(format!("sp16_standby_{pid}_{seq}"));
        let _ = std::fs::remove_file(&receipt);

        let handoff = StandbyHandoff::with_path(Some(receipt.clone()));
        assert!(handoff.offered());

        // persist fails -> no receipt
        let res = handoff.prepare(|| Err("persist boom".to_string()));
        assert!(matches!(res, Err(StandbyRefusal::PersistFailed(_))));
        assert!(!receipt.exists());

        // success -> receipt created and exit 76
        let res = handoff.prepare(|| Ok(()));
        assert_eq!(res, Ok(STANDBY_EXIT_CODE));
        assert!(receipt.exists());

        let _ = std::fs::remove_file(&receipt);
    }

    #[test]
    fn standby_handoff_path_validation() {
        // no path
        let h = StandbyHandoff::with_path(None);
        assert_eq!(h.prepare(|| Ok(())), Err(StandbyRefusal::NoHandoffPath));

        // relative
        let h = StandbyHandoff::with_path(Some(std::path::PathBuf::from("relative/receipt")));
        assert_eq!(h.prepare(|| Ok(())), Err(StandbyRefusal::RelativePath));

        // forbidden flash
        let forbidden = std::path::PathBuf::from(concat!("/dev/", "mtd0"));
        let h = StandbyHandoff::with_path(Some(forbidden));
        assert_eq!(
            h.prepare(|| Ok(())),
            Err(StandbyRefusal::ForbiddenFlashPath)
        );

        // env-based default (may be unset) -> NoHandoffPath
        std::env::remove_var("BOOTMENU_STANDBY_READY");
        let h = StandbyHandoff::new();
        assert_eq!(h.prepare(|| Ok(())), Err(StandbyRefusal::NoHandoffPath));
    }

    #[test]
    fn w1_d01_standby_handoff_rejects_parent_dir_and_symlinks() {
        let pid = process::id();
        let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("sp16_standby_d01_{pid}_{seq}"));
        let _ = fs::remove_dir_all(&root);
        assert!(fs::create_dir_all(&root).is_ok());

        // 1. Rejects `..` traversal component before invoking persist.
        let mut persisted = false;
        let traversal = root.join("sub").join("..").join("standby.ready");
        let h_trav = StandbyHandoff::with_path(Some(traversal));
        assert_eq!(
            h_trav.prepare(|| {
                persisted = true;
                Ok(())
            }),
            Err(StandbyRefusal::ForbiddenFlashPath)
        );
        assert!(!persisted);

        #[cfg(unix)]
        {
            // 2. Rejects symlinked target receipt file and leaves victim file untouched.
            let victim = root.join("victim.txt");
            assert!(fs::write(&victim, b"untouched-victim").is_ok());
            let link_receipt = root.join("standby-link.ready");
            assert!(std::os::unix::fs::symlink(&victim, &link_receipt).is_ok());
            let h_link = StandbyHandoff::with_path(Some(link_receipt));
            assert_eq!(
                h_link.prepare(|| {
                    persisted = true;
                    Ok(())
                }),
                Err(StandbyRefusal::ForbiddenFlashPath)
            );
            assert!(!persisted);
            assert_eq!(
                fs::read(&victim).ok().as_deref(),
                Some(&b"untouched-victim"[..])
            );

            // 3. Rejects symlinked parent directory.
            let real_parent = root.join("real_parent");
            assert!(fs::create_dir_all(&real_parent).is_ok());
            let link_parent = root.join("link_parent");
            assert!(std::os::unix::fs::symlink(&real_parent, &link_parent).is_ok());
            let via_link_parent = link_parent.join("standby.ready");
            let h_parent = StandbyHandoff::with_path(Some(via_link_parent));
            assert_eq!(
                h_parent.prepare(|| {
                    persisted = true;
                    Ok(())
                }),
                Err(StandbyRefusal::ForbiddenFlashPath)
            );
            assert!(!persisted);
            assert!(!real_parent.join("standby.ready").exists());
        }

        let _ = fs::remove_dir_all(&root);
    }
}
