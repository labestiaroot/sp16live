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
    is_valid_next_target, validate_device_path, write_next_target, HalStatus,
};

pub const DEFAULT_NEXT_PATH: &str = "/run/sp16-next";

/// Mandatory `RED-09` slave-first Triple-SSI ALSA teardown order.
pub const EXPECTED_RED_09_TEARDOWN_ORDER: [&str; 5] = [
    "hw:ak4452audio,1c",
    "hw:ak4452audio,1p",
    "hw:ak4452audio,0c",
    "hw:ak4452audio,0p",
    "hw:ak4458audio,0p",
];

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

/// Executes the deterministic `BOOT-CONTRACT v0.2` clean exit sequence:
/// 1. Validates `target` and `next_path` (`ZERO-FLASH` guard).
/// 2. Builds and verifies hard-mute `PanelTxFrame` (`TX[102]=1`, `TX[103]=0` for `menu` / `1` for `poweroff`).
/// 3. Verifies `RED-09` slave-first ALSA teardown order.
/// 4. Atomically writes `<target>\n` to `next_path` via `sp16_hal_sys::write_next_target`.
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

    match write_next_target(next_path, target) {
        Ok(()) => Ok(CleanExitReport {
            hard_mute: sealed[PANEL_TX_HARD_MUTE_IDX] == 1,
            standby_ack: sealed[PANEL_TX_STANDBY_ACK_IDX] == 1,
            frame_crc,
            alsa_order,
        }),
        Err(HalStatus::ForbiddenPath) => Err("write_next_target blocked forbidden path"),
        Err(HalStatus::InvalidArg) => Err("write_next_target rejected invalid argument"),
        Err(HalStatus::Unsupported) => Err("write_next_target unsupported on this host"),
        Err(HalStatus::SysError | HalStatus::Ok) => Err("write_next_target I/O failure"),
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
