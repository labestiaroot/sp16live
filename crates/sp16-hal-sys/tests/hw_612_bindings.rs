//! Forensic QA Suite for Mainline Linux 6.12 hardware driver bindings in `sp16-hal-sys`.
//!
//! Strictly executable, zero-mock, zero-unwrap/expect/panic verification of:
//! - `HwAlsa::parse_cards_buf` dynamic card-index resolution for `ak4458audio` &
//!   `ak4452audio` across shifted Linux `6.12` enumeration orders (`0/1 -> 1/2`,
//!   sparse/reordered indices, and strict `None` on absent or malformed entries).
//! - `HwPanel::open` path safety (`ZERO-FLASH`, `INV-MS-WDG`, traversal) and `H-05`
//!   rejection of `gpiochip2` line `29` (global pin `93` `SABRESD_POWER_OFF`).
//! - `HwDac::open` forbidden path & `H-05` rejection and `hw_backlight_set_step`
//!   rejection of the unsafe legacy backlight sysfs hierarchy (`INV-MS-BL`).
//! - `HwDisplay::open` graceful error handling on nonexistent DRM/FB nodes.

use sp16_hal_sys::{
    gpio_line_is_forbidden, gpio_line_is_forbidden_for_chip, hw_backlight_set_step, HalStatus,
    HwAlsa, HwDac, HwDisplay, HwPanel, HwStrip,
};

#[test]
fn hw_alsa_parse_cards_buf_resolves_standard_and_shifted_612_indices_and_rejects_absent() {
    // 1. Canonical SP-16 enumeration (0 = ak4458audio, 1 = ak4452audio).
    let cards_standard = "\
 0 [ak4458audio    ]: ak4458-audio - ak4458-audio\n\
                      ak4458-audio\n\
 1 [ak4452audio    ]: ak4452-audio - ak4452-audio\n\
                      ak4452-audio\n";
    assert_eq!(
        HwAlsa::parse_cards_buf(cards_standard, "ak4458audio"),
        Some(0)
    );
    assert_eq!(
        HwAlsa::parse_cards_buf(cards_standard, "ak4452audio"),
        Some(1)
    );

    // 2. Shifted Linux 6.12 probe order (0/1 -> 1/2 when USB MIDI or HDMI probes first).
    let cards_shifted = "\
 0 [USB            ]: USB-Audio - Pioneer TSP-16 USB\n\
                      Pioneer DJ TSP-16 at usb-ci_hdrc.1-1, high speed\n\
 1 [ak4458audio    ]: ak4458-audio - ak4458-audio\n\
                      ak4458-audio\n\
 2 [ak4452audio    ]: ak4452-audio - ak4452-audio\n\
                      ak4452-audio\n";
    assert_eq!(
        HwAlsa::parse_cards_buf(cards_shifted, "ak4458audio"),
        Some(1)
    );
    assert_eq!(
        HwAlsa::parse_cards_buf(cards_shifted, "ak4452audio"),
        Some(2)
    );
    assert_eq!(HwAlsa::parse_cards_buf(cards_shifted, "USB"), Some(0));

    // 3. Reversed and multi-digit sparse card indices.
    let cards_reordered = "\
 3 [ak4452audio    ]: ak4452-audio - ak4452-audio\n\
                      ak4452-audio\n\
14 [ak4458audio    ]: ak4458-audio - ak4458-audio\n\
                      ak4458-audio\n";
    assert_eq!(
        HwAlsa::parse_cards_buf(cards_reordered, "ak4458audio"),
        Some(14)
    );
    assert_eq!(
        HwAlsa::parse_cards_buf(cards_reordered, "ak4452audio"),
        Some(3)
    );

    // 4. Absent cards, strict boundary mismatches, and malformed buffers return None.
    let cards_without_sp16 = "\
 0 [Loopback       ]: Loopback - Loopback\n\
                      Loopback 1\n\
 1 [Dummy          ]: Dummy - Dummy\n\
                      Dummy 1\n";
    assert_eq!(
        HwAlsa::parse_cards_buf(cards_without_sp16, "ak4458audio"),
        None
    );
    assert_eq!(
        HwAlsa::parse_cards_buf(cards_without_sp16, "ak4452audio"),
        None
    );
    assert_eq!(HwAlsa::parse_cards_buf(cards_shifted, "ak4458"), None);
    assert_eq!(HwAlsa::parse_cards_buf(cards_shifted, "ak4458audio2"), None);
    assert_eq!(HwAlsa::parse_cards_buf(cards_shifted, "ak4458-audio"), None);
    assert_eq!(HwAlsa::parse_cards_buf(cards_shifted, ""), None);
    assert_eq!(
        HwAlsa::parse_cards_buf(cards_shifted, "ak4458audio\0"),
        None
    );
    assert_eq!(HwAlsa::parse_cards_buf("", "ak4458audio"), None);
    assert_eq!(
        HwAlsa::parse_cards_buf(
            "garbage line\n 1 missing_brackets ak4458audio\n",
            "ak4458audio"
        ),
        None
    );
}

#[test]
fn hw_panel_open_rejects_forbidden_paths_traversal_and_h05_gpiochip2_line29() {
    // Forbidden device paths under ZERO-FLASH & INV-MS-WDG.
    assert!(matches!(
        HwPanel::open(Some("/dev/subucom_spi0.0"), Some("/dev/gpiochip4"), 31),
        Err(HalStatus::ForbiddenPath)
    ));
    assert!(matches!(
        HwPanel::open(Some("/dev/mtd0"), Some("/dev/gpiochip4"), 31),
        Err(HalStatus::ForbiddenPath)
    ));
    assert!(matches!(
        HwPanel::open(Some("/dev/watchdog"), Some("/dev/gpiochip4"), 31), // safety-guard-literal
        Err(HalStatus::ForbiddenPath)
    ));
    assert!(matches!(
        HwPanel::open(Some("/dev/spidev0.1"), Some("/dev/mtd0"), 31),
        Err(HalStatus::ForbiddenPath)
    ));
    assert!(matches!(
        HwPanel::open(Some("/dev/spidev0.1"), Some("/dev/watchdog"), 31), // safety-guard-literal
        Err(HalStatus::ForbiddenPath)
    ));

    // Path traversal targeting forbidden nodes or parent directory escape (`../`).
    assert!(matches!(
        HwPanel::open(
            Some("/dev/spidev0.1/../subucom_spi0.0"),
            Some("/dev/gpiochip4"),
            31
        ),
        Err(HalStatus::ForbiddenPath)
    ));
    assert!(matches!(
        HwPanel::open(Some("../dev/mtd0"), Some("/dev/gpiochip4"), 31),
        Err(HalStatus::ForbiddenPath)
    ));
    assert!(
        HwPanel::open(Some("../"), Some("/dev/gpiochip4"), 31).is_err(),
        "HwPanel::open must reject '../' spidev path"
    );
    assert!(
        HwPanel::open(Some("/dev/spidev0.1"), Some("../"), 31).is_err(),
        "HwPanel::open must reject '../' gpiochip path"
    );

    // H-05: gpiochip2 line 29 == global pin 93 (GPIO3_IO29 / SABRESD_POWER_OFF).
    assert!(gpio_line_is_forbidden(None, 2 * 32 + 29));
    assert!(gpio_line_is_forbidden_for_chip(Some("/dev/gpiochip2"), 29));
    assert!(gpio_line_is_forbidden_for_chip(Some("/dev/gpiochip4"), 93));
    assert!(!gpio_line_is_forbidden_for_chip(Some("/dev/gpiochip2"), 30));
    assert!(gpio_line_is_forbidden(Some("GPIO3_IO29"), -1));
    assert!(gpio_line_is_forbidden(Some("SABRESD_POWER_OFF"), -1));
    assert!(
        matches!(
            HwPanel::open(Some("/dev/spidev0.1"), Some("/dev/gpiochip2"), 29),
            Err(HalStatus::ForbiddenPath)
        ),
        "HwPanel::open must reject H-05 gpiochip2 line 29"
    );
    // Even if spidev points to an existing node (/dev/null), C guard rejects gpiochip2 line 29 before open().
    assert!(
        matches!(
            HwPanel::open(Some("/dev/null"), Some("/dev/gpiochip2"), 29),
            Err(HalStatus::ForbiddenPath)
        ),
        "HwPanel::open must fail-closed on H-05 gpiochip2 line 29 even with existing SPI path"
    );
    assert!(matches!(
        HwPanel::open(Some("/dev/spidev0.1"), Some("/dev/gpiochip4"), 93),
        Err(HalStatus::ForbiddenPath)
    ));
}

#[test]
fn hw_dac_open_and_backlight_step_enforce_zero_flash_h05_and_inv_ms_bl() {
    // HwDac::open rejects forbidden ZERO-FLASH, watchdog, traversal, and H-05 lines.
    assert!(matches!(
        HwDac::open(Some("/dev/subucom_spi0.0"), Some("/dev/gpiochip4"), 5),
        Err(HalStatus::ForbiddenPath)
    ));
    assert!(matches!(
        HwDac::open(Some("/dev/mtd0"), Some("/dev/gpiochip4"), 5),
        Err(HalStatus::ForbiddenPath)
    ));
    assert!(matches!(
        HwDac::open(Some("/dev/watchdog"), Some("/dev/gpiochip4"), 5), // safety-guard-literal
        Err(HalStatus::ForbiddenPath)
    ));
    assert!(matches!(
        HwDac::open(Some("/dev/mmcblk0boot0"), Some("/dev/gpiochip4"), 5),
        Err(HalStatus::ForbiddenPath)
    ));
    assert!(matches!(
        HwDac::open(Some("../dev/mtd0"), Some("/dev/gpiochip4"), 5),
        Err(HalStatus::ForbiddenPath)
    ));
    assert!(
        HwDac::open(Some("../"), Some("/dev/gpiochip4"), 5).is_err(),
        "HwDac::open must reject '../' path"
    );
    assert!(
        matches!(
            HwDac::open(Some("/dev/spidev4.0"), Some("/dev/gpiochip2"), 29),
            Err(HalStatus::ForbiddenPath)
        ),
        "HwDac::open must reject H-05 gpiochip2 line 29"
    );
    assert!(matches!(
        HwDac::open(Some("/dev/spidev4.0"), Some("/dev/gpiochip4"), 93),
        Err(HalStatus::ForbiddenPath)
    ));
    assert!(matches!(
        HwDac::open(
            Some("/nonexistent/spidev4.0"),
            Some("/nonexistent/gpiochip4"),
            5
        ),
        Err(HalStatus::SysError)
    ));

    // HwStrip::open rejects forbidden device paths and nonexistent nodes cleanly.
    assert!(matches!(
        HwStrip::open(Some("/dev/subucom_spi0.0")),
        Err(HalStatus::ForbiddenPath)
    ));
    assert!(matches!(
        HwStrip::open(Some("/nonexistent/spidev2.0")),
        Err(HalStatus::SysError)
    ));

    // INV-MS-BL: hw_backlight_set_step must reject the unsafe legacy backlight sysfs node
    // and traversal attempts.
    assert_eq!(
        hw_backlight_set_step("/sys/class/backlight/backlight", 3), // safety-guard-literal
        Err(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        hw_backlight_set_step("/sys/class/backlight/backlight.0", 5), // safety-guard-literal
        Err(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        hw_backlight_set_step("/sys/class/backlight/pwm-backlight.1/../backlight", 3),
        Err(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        hw_backlight_set_step("/tmp/not-pwm-backlight", 3),
        Err(HalStatus::InvalidArg)
    );
    assert_eq!(hw_backlight_set_step("", 3), Err(HalStatus::InvalidArg));
    assert_eq!(
        hw_backlight_set_step("/sys/class/backlight/pwm-backlight.99", 3),
        Err(HalStatus::SysError)
    );
}

#[test]
fn hw_display_open_fails_cleanly_on_nonexistent_and_forbidden_nodes() {
    assert!(matches!(
        HwDisplay::open(Some("/nonexistent/dri"), Some("/nonexistent/fb")),
        Err(HalStatus::SysError)
    ));
    assert!(matches!(
        HwDisplay::open(Some("/dev/mtd0"), Some("/nonexistent/fb")),
        Err(HalStatus::ForbiddenPath)
    ));
    assert!(matches!(
        HwDisplay::open(Some("/nonexistent/dri"), Some("/dev/watchdog")), // safety-guard-literal
        Err(HalStatus::ForbiddenPath)
    ));
    assert!(matches!(
        HwDisplay::open(Some(""), Some("/nonexistent/fb")),
        Err(HalStatus::InvalidArg)
    ));
}
