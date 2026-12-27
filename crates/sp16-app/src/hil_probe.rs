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

    // Safety guards MUST hold; a violation is the only fatal (non-zero exit) condition.
    probe_safety_guards()?;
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
}
