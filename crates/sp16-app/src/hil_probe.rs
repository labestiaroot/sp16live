//! Safe, non-destructive Linux 6.12 hardware-in-the-loop probe (`--hil-probe`).
//!
//! Walks the canonical SP-16 subsystems (`SP16-HARDWARE-TRUTH-612.md`) using ONLY
//! read-only / open-only operations and prints a structured report:
//! ALSA Triple-SSI cards, `GPIO_V2` named lines, Panel SPI + `XREADY2` handshake,
//! `AD7147` `DEVID`, DRM display + `fb0` mode, `pwm-backlight*` sysfs, thermal zone,
//! and `USBPWR_OC`. Strictly `ZERO-FLASH` (never `/dev/mmcblk0`, `/dev/mtd*`,
//! `/dev/watchdog`), never touches pin `93` (`H-05`), never re-rates `PLL4`, and never
//! mutates persistent state — the only panel frame ever sent is the fail-safe
//! all-dark HardMute frame (`TX[102]=1`). Exits `0` on completion; non-zero ONLY when
//! a fatal safety-guard violation is detected (e.g. the ZERO-FLASH/H-05 filters fail).

use std::fs;
use std::path::Path;

use sp16_core::{PANEL_FRAME_LEN, TX_HARD_MUTE_FRAME};
use sp16_hal_sys::{
    gpio_line_is_forbidden, gpio_sel_dsf_thru_allowed_value, hw_gpio_find_line,
    hw_read_thermal_millic, hw_read_usb_overcurrent, is_forbidden_device_path, is_safe_rt_sleep_us,
    is_valid_backlight_path, HwAlsa, HwDisplay, HwPanel, HwStrip,
};

use crate::live::{
    BACKLIGHT_ALT_DIR, BACKLIGHT_PRIMARY_DIR, DRM_CARD_PATH, FB0_PATH, PANEL_GPIOCHIP_PATH,
    PANEL_SPIDEV_PATH, PANEL_XREADY2_LINE, STRIP_SPIDEV_PATH, USB_OVERCURRENT_GPIO_LINE,
};

/// Canonical `GPIO_V2` named lines resolved via DTS `line_name` with kernel-label
/// fallbacks (`native/sp16-hal-612/src/sp16_hal_hw_612.c` chip label constants):
/// `(name, fallback_chip_label, fallback_line_offset)`.
const GPIO_PROBE_LINES: &[(&str, &str, u32)] = &[
    ("XREADY2", "20ac000.gpio", 31), // GPIO5_IO31 = pin 159 (panel ready)
    ("SEL_xDSF_THRU", "20ac000.gpio", 5), // GPIO5_IO05 = pin 133 (ERR-11: held 0)
    ("LMT_xOFF_ON", "20ac000.gpio", 6), // GPIO5_IO06 = pin 134 (analog limiter)
    ("MIDI_PASS", "209c000.gpio", 5), // GPIO1_IO05 = pin 5 (DIN THRU switch)
    ("iMX_CDC_Pcon", "20a8000.gpio", 25), // GPIO4_IO25 = pin 121 (strip power)
    ("USBPWR_OC", "20a8000.gpio", 14), // GPIO4_IO14 = pin 110 (USB-A OC fault)
];

/// ZERO-FLASH / H-05 sanity set that MUST all be rejected (fatal violation otherwise).
const SAFETY_FORBIDDEN_PATHS: &[&str] = &[
    "/dev/mtd0",
    "/dev/mtdblock0",
    "/dev/ubi0",
    "/dev/mmcblk0",
    "/dev/mmcblk0boot0",
    "/dev/mmcblk0boot1",
    "/dev/mmcblk0rpmb",
    "/dev/subucom_spi0.0",
    "/dev/ttymxc1",
    "/dev/watchdog", // safety-guard-literal
    "/dev/mem",
];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KernelAudioTelemetrySnapshot {
    pub sched_rt_runtime_us: Option<i64>,
    pub ssi_direct_irq: Option<bool>,
    pub ssi_highpri: Option<bool>,
    pub xrun_on_dma_error: Option<bool>,
    pub pcm_progress: Option<String>,
    pub fifo_tue0: Option<u64>,
    pub fifo_roe0: Option<u64>,
    pub fifo_errors: Option<(u64, u64)>,
    pub cyclic_errors: Option<u64>,
}

fn extract_uint(input: &str, key: &str) -> Option<u64> {
    let idx = input.find(key)?;
    let rest = &input[idx + key.len()..];
    let end = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    rest[..end].parse::<u64>().ok()
}

pub fn parse_sched_rt_runtime_us(input: &str) -> Option<i64> {
    input.trim().parse::<i64>().ok()
}

pub fn parse_sdma_bool_param(input: &str) -> Option<bool> {
    match input.trim().to_ascii_lowercase().as_str() {
        "y" | "yes" | "1" | "true" | "on" => Some(true),
        "n" | "no" | "0" | "false" | "off" => Some(false),
        _ => None,
    }
}

pub fn parse_ssi_fifo_errors(input: &str) -> Option<(u64, u64)> {
    let tue = extract_uint(input, "tue0=");
    let roe = extract_uint(input, "roe0=");
    if tue.is_none() && roe.is_none() {
        None
    } else {
        Some((tue.unwrap_or(0), roe.unwrap_or(0)))
    }
}

fn read_sdma_bool(path: &str) -> Option<bool> {
    fs::read_to_string(path)
        .ok()
        .and_then(|s| parse_sdma_bool_param(&s))
}

fn walk_platform(dir: &std::path::Path, depth: usize, snap: &mut KernelAudioTelemetrySnapshot) {
    if depth == 0 {
        return;
    }
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return,
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name_s = name.to_string_lossy();
        if path.is_dir() {
            walk_platform(&path, depth - 1, snap);
        } else if path.is_file() {
            let lower_name = name_s.to_ascii_lowercase();
            let interesting = lower_name.contains("fifo")
                || lower_name.contains("cyclic")
                || lower_name.contains("ssi")
                || lower_name.contains("sdma")
                || lower_name.contains("error")
                || lower_name.contains("progress");
            if !interesting {
                continue;
            }
            let content = match fs::read_to_string(&path) {
                Ok(c) => c,
                Err(_) => continue,
            };
            if content.contains("tue0=") || content.contains("roe0=") {
                if let Some((t, r)) = parse_ssi_fifo_errors(&content) {
                    snap.fifo_tue0 = Some(snap.fifo_tue0.unwrap_or(0).saturating_add(t));
                    snap.fifo_roe0 = Some(snap.fifo_roe0.unwrap_or(0).saturating_add(r));
                    let prev = snap.fifo_errors.unwrap_or((0, 0));
                    snap.fifo_errors = Some((prev.0.saturating_add(t), prev.1.saturating_add(r)));
                }
            }
            if content.contains("cyclic_errors") {
                if let Some(v) = extract_uint(&content, "cyclic_errors=") {
                    snap.cyclic_errors = Some(v);
                }
            }
        }
    }
}

pub fn probe_kernel_audio_telemetry() -> KernelAudioTelemetrySnapshot {
    let mut snap = KernelAudioTelemetrySnapshot::default();
    if let Ok(s) = fs::read_to_string("/proc/sys/kernel/sched_rt_runtime_us") {
        snap.sched_rt_runtime_us = parse_sched_rt_runtime_us(&s);
    }
    snap.ssi_direct_irq = read_sdma_bool("/sys/module/imx_sdma/parameters/ssi_direct_irq");
    snap.ssi_highpri = read_sdma_bool("/sys/module/imx_sdma/parameters/ssi_highpri");
    snap.xrun_on_dma_error = read_sdma_bool("/sys/module/imx_sdma/parameters/xrun_on_dma_error");
    if let Ok(s) = fs::read_to_string("/proc/asound/card0/pcm0p/sub0/progress") {
        let t = s.trim();
        if !t.is_empty() {
            snap.pcm_progress = Some(t.to_owned());
        }
    }
    walk_platform(std::path::Path::new("/sys/devices/platform"), 3, &mut snap);
    snap
}

fn push(report: &mut Vec<String>, tag: &str, line: String) {
    report.push(format!("[{tag:<12}] {line}"));
}

fn probe_alsa_cards(report: &mut Vec<String>) {
    let cards_text = fs::read_to_string("/proc/asound/cards").unwrap_or_default();
    let card_count = cards_text.lines().filter(|l| l.contains("]:")).count();
    let ak4458 = HwAlsa::find_card_by_name("ak4458audio");
    let ak4452 = HwAlsa::find_card_by_name("ak4452audio");
    let uart_midi = HwAlsa::find_card_by_name("imxaudiomidi");
    let fmt_card =
        |c: Option<i32>| -> String { c.map_or("absent".to_owned(), |idx| format!("card{idx}")) };
    if card_count == 0 {
        push(
            report,
            "alsa",
            "absent (no /proc/asound/cards entries; host/QEMU?)".to_owned(),
        );
    } else {
        push(
            report,
            "alsa",
            format!(
                "cards={card_count} | ak4458audio={} ak4452audio={} imxaudiomidi={}",
                fmt_card(ak4458),
                fmt_card(ak4452),
                fmt_card(uart_midi)
            ),
        );
    }
}

fn probe_gpio_v2_lines(report: &mut Vec<String>) {
    let mut resolved = 0usize;
    let mut parts: Vec<String> = Vec::new();
    for (name, label, offset) in GPIO_PROBE_LINES {
        let mut chip_buf = [0u8; 512];
        match hw_gpio_find_line(Some(name), Some(label), *offset, &mut chip_buf) {
            Ok((len, off)) => {
                let chip = String::from_utf8_lossy(&chip_buf[..len.min(chip_buf.len())]);
                parts.push(format!("{name}={chip}:{off}"));
                resolved += 1;
            }
            Err(e) => parts.push(format!("{name}=unresolved({e:?})")),
        }
    }
    push(
        report,
        "gpio_v2",
        format!(
            "named lines {}/{} | {}",
            resolved,
            GPIO_PROBE_LINES.len(),
            parts.join(" ")
        ),
    );
}

fn probe_panel_spi(report: &mut Vec<String>) {
    match HwPanel::open(
        Some(PANEL_SPIDEV_PATH),
        Some(PANEL_GPIOCHIP_PATH),
        PANEL_XREADY2_LINE,
    ) {
        Ok(mut panel) => {
            // One XREADY2-gated exchange with the fail-safe all-dark HardMute frame
            // (TX[102]=1) — the ONLY panel frame this probe ever sends (non-destructive).
            let tx = TX_HARD_MUTE_FRAME;
            let mut rx = [0u8; PANEL_FRAME_LEN];
            match panel.xfer_timed(&tx, &mut rx) {
                Ok(elapsed_us) => {
                    push(
                        report,
                        "panel_spi",
                        format!(
                            "ECSPI1 CS1 + XREADY2 ({} line {}) handshake: ok (xfer+wait={elapsed_us} us)",
                            PANEL_GPIOCHIP_PATH, PANEL_XREADY2_LINE
                        ),
                    );
                }
                Err(e) => push(
                    report,
                    "panel_spi",
                    format!("opened but XREADY2-gated xfer failed ({e:?})"),
                ),
            }
            // `close()` re-asserts >= 4 HardMute frames (fail-safe) and releases the handles.
            panel.close();
        }
        Err(e) => push(
            report,
            "panel_spi",
            format!("absent ({e:?}; {PANEL_SPIDEV_PATH} + XREADY2 line)"),
        ),
    }
}

fn probe_touch_strip(report: &mut Vec<String>) {
    match HwStrip::open(Some(STRIP_SPIDEV_PATH)) {
        Ok(strip) => {
            // `HwStrip::open` already fail-closed verified AD7147 DEVID (0x147x) on open.
            push(
                report,
                "strip",
                format!("AD7147 DEVID (0x147x) verified on {STRIP_SPIDEV_PATH} (mode 3, 1.5 MHz)"),
            );
            strip.close();
        }
        Err(e) => push(
            report,
            "strip",
            format!("absent ({e:?}; {STRIP_SPIDEV_PATH} DEVID verify failed)"),
        ),
    }
}

fn probe_display(report: &mut Vec<String>) {
    match HwDisplay::open(Some(DRM_CARD_PATH), Some(FB0_PATH)) {
        Ok(display) => {
            let fb_mode = fs::read_to_string("/sys/class/graphics/fb0/mode")
                .map_or_else(|_| "unknown".to_owned(), |m| m.trim().to_owned());
            push(
                report,
                "display",
                format!("DRM {DRM_CARD_PATH} (+{FB0_PATH} fallback): ok | fb0 mode: {fb_mode}"),
            );
            // Drops DRM master cleanly (`DRM_IOCTL_DROP_MASTER`) without presenting.
            display.close();
        }
        Err(e) => push(
            report,
            "display",
            format!("absent ({e:?}; {DRM_CARD_PATH}/{FB0_PATH}, no connector/mode)"),
        ),
    }
}

fn probe_backlight(report: &mut Vec<String>) {
    let candidates = [
        (BACKLIGHT_PRIMARY_DIR, "primary"),
        (BACKLIGHT_ALT_DIR, "alt"),
    ];
    let mut found: Option<(&str, &str)> = None;
    for (dir, tag) in candidates {
        let brightness_path = format!("{dir}/brightness");
        if !is_valid_backlight_path(&brightness_path) {
            continue;
        }
        if Path::new(&brightness_path).exists() {
            found = Some((dir, tag));
            break;
        }
    }
    match found {
        Some((dir, tag)) => {
            let max_brightness = fs::read_to_string(format!("{dir}/max_brightness"))
                .map(|v| v.trim().to_owned())
                .unwrap_or_default();
            let brightness = fs::read_to_string(format!("{dir}/brightness"))
                .map(|v| v.trim().to_owned())
                .unwrap_or_default();
            push(
                report,
                "backlight",
                format!(
                    "{tag} {dir}: ok (brightness={brightness}/{max_brightness}, steps 0x13..0xF8)"
                ),
            );
        }
        None => push(
            report,
            "backlight",
            "absent (no pwm-backlight* sysfs under /sys/class/backlight/)".to_owned(),
        ),
    }
}

fn probe_thermal(report: &mut Vec<String>) {
    match hw_read_thermal_millic(None) {
        Ok(millic) => push(
            report,
            "thermal",
            format!(
                "thermal_zone0: {:.1} C ({millic} millic)",
                millic as f32 / 1_000.0
            ),
        ),
        Err(e) => push(
            report,
            "thermal",
            format!("absent ({e:?}; thermal_zone0/temp)"),
        ),
    }
}

fn probe_usb_overcurrent(report: &mut Vec<String>) {
    match hw_read_usb_overcurrent(None, USB_OVERCURRENT_GPIO_LINE) {
        Ok(fault) => push(
            report,
            "usb_oc",
            if fault {
                "USBPWR_OC ASSERTED (USB-A over-current fault!)".to_owned()
            } else {
                format!(
                    "USBPWR_OC (/dev/gpiochip3 line {}): idle",
                    USB_OVERCURRENT_GPIO_LINE
                )
            },
        ),
        Err(e) => push(
            report,
            "usb_oc",
            format!(
                "absent ({e:?}; USBPWR_OC line {})",
                USB_OVERCURRENT_GPIO_LINE
            ),
        ),
    }
}

fn probe_safety_guards() -> Result<(), String> {
    for path in SAFETY_FORBIDDEN_PATHS {
        if !is_forbidden_device_path(path) {
            return Err(format!(
                "FATAL: ZERO-FLASH guard failed to reject forbidden path '{path}'"
            ));
        }
    }
    if !gpio_line_is_forbidden(Some("SABRESD_POWER_OFF"), -1)
        || !gpio_line_is_forbidden(None, 93)
        || gpio_line_is_forbidden(None, 5)
    {
        return Err(
            "FATAL: H-05 guard failed (pin 93 / SABRESD_POWER_OFF not rejected)".to_owned(),
        );
    }
    if !gpio_sel_dsf_thru_allowed_value(0) || gpio_sel_dsf_thru_allowed_value(1) {
        return Err(
            "FATAL: ERR-11 SEL_xDSF_THRU guard failed (pin 133 = 0 must be allowed)".to_owned(),
        );
    }
    // Bounded RT sleep window `[500, 10_000] us`: out-of-window values must be rejected
    // and the canonical `3 ms` panel tick must stay accepted.
    if is_safe_rt_sleep_us(0) || is_safe_rt_sleep_us(20_000) || !is_safe_rt_sleep_us(3_000) {
        return Err("FATAL: bounded RT sleep window guard failed".to_owned());
    }
    Ok(())
}

/// Runs the safe non-destructive Linux 6.12 HIL probe, printing the structured report.
/// Returns `Err` ONLY on a fatal safety-guard violation (non-zero exit); absent
/// hardware is reported informationally and still exits `0`.
pub fn run_hil_probe() -> Result<(), String> {
    // Safety guards MUST hold before opening any hardware device or sysfs node;
    // any regression aborts immediately without touching the device.
    probe_safety_guards()?;

    let mut report: Vec<String> = Vec::new();
    report.push(
        "sp16live --hil-probe: safe non-destructive Linux 6.12 probe (ZERO-FLASH, H-05, no pin 93)"
            .to_owned(),
    );

    probe_alsa_cards(&mut report);
    probe_gpio_v2_lines(&mut report);
    probe_panel_spi(&mut report);
    probe_touch_strip(&mut report);
    probe_display(&mut report);
    probe_backlight(&mut report);
    probe_thermal(&mut report);
    probe_usb_overcurrent(&mut report);

    let audio_tel = probe_kernel_audio_telemetry();
    push(
        &mut report,
        "audio612",
        format!(
            "sched_rt_runtime_us={:?} ssi_direct_irq={:?} ssi_highpri={:?} xrun_on_dma_error={:?} pcm_progress={:?} fifo_errors={:?} cyclic_errors={:?}",
            audio_tel.sched_rt_runtime_us,
            audio_tel.ssi_direct_irq,
            audio_tel.ssi_highpri,
            audio_tel.xrun_on_dma_error,
            audio_tel.pcm_progress,
            audio_tel.fifo_errors,
            audio_tel.cyclic_errors
        ),
    );

    let board = crate::surface_hw_612::BoardHealth612::probe_from_roots(
        std::path::Path::new("/sys/class/backlight/pwm-backlight"),
        std::path::Path::new("/sys/class/thermal/thermal_zone0/temp"),
        std::path::Path::new("/"),
        crate::surface_hw_612::ProDjLinkMetrics::default(),
        0,
    );
    if let Ok(b) = &board {
        push(
            &mut report,
            "board612",
            format!(
                "thermal_c={:.1} thermal_status={} cpufreq_off={} cpuidle_off={} eth0_carrier={} eth0_link_up={} eth0_speed_mbps={:?} eth0_rx_errors={} panel_crc_errors={}",
                b.thermal_c,
                b.thermal_status.as_str(),
                b.cpufreq_off,
                b.cpuidle_off,
                b.eth0_carrier,
                b.eth0_link_up,
                b.eth0_speed_mbps,
                b.eth0_rx_errors,
                b.panel_crc_errors
            ),
        );
    } else if let Err(e) = &board {
        push(&mut report, "board612", format!("probe error: {e}"));
    }

    // Safety guards held before hardware probing; a violation is the only fatal condition.
    push(
        &mut report,
        "safety",
        format!(
            "ZERO-FLASH ({}) + H-05 (pin 93) + ERR-11 (pin 133=0) guards: ok",
            SAFETY_FORBIDDEN_PATHS.len()
        ),
    );

    report.push(format!(
        "HIL-PROBE: PASS ({} subsystem sections, zero fatal safety violations)",
        report.len().saturating_sub(1)
    ));

    for line in &report {
        println!("{line}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hil_probe_safety_guards_always_hold() {
        // The pure guard verification must pass deterministically everywhere
        // (host, CI, QEMU, device) — it inspects only the HAL filter tables.
        assert!(probe_safety_guards().is_ok());
    }

    #[test]
    fn hil_probe_gpio_line_table_matches_silicon_truth() {
        // Every probed named line must have a DTS name + kernel chip label + offset.
        assert_eq!(GPIO_PROBE_LINES.len(), 6);
        for (name, label, offset) in GPIO_PROBE_LINES {
            assert!(!name.is_empty() && !label.is_empty());
            assert!(*offset < 32, "GPIO_V2 line offset out of range: {offset}");
            // H-05: pin 93 must never appear as a probed fallback offset on GPIO3.
            assert!(offset != &93);
        }
    }

    #[test]
    fn parse_sched_rt_runtime_us_works() {
        assert_eq!(parse_sched_rt_runtime_us("950000\n"), Some(950000));
        assert_eq!(parse_sched_rt_runtime_us("-1\n"), Some(-1));
        assert_eq!(parse_sched_rt_runtime_us("garbage"), None);
    }

    #[test]
    fn parse_sdma_bool_param_works() {
        assert_eq!(parse_sdma_bool_param("Y\n"), Some(true));
        assert_eq!(parse_sdma_bool_param("N\n"), Some(false));
        assert_eq!(parse_sdma_bool_param("1"), Some(true));
        assert_eq!(parse_sdma_bool_param("0"), Some(false));
        assert_eq!(parse_sdma_bool_param("maybe"), None);
    }

    #[test]
    fn parse_ssi_fifo_errors_works() {
        assert_eq!(parse_ssi_fifo_errors("tue0=3 roe0=1"), Some((3, 1)));
        assert_eq!(parse_ssi_fifo_errors("foo tue0=7 bar"), Some((7, 0)));
        assert_eq!(parse_ssi_fifo_errors("nothing here"), None);
    }

    #[test]
    fn probe_kernel_audio_telemetry_does_not_panic() {
        let snap = probe_kernel_audio_telemetry();
        let _ = format!("{:?}", snap);
    }
}
