//! Convergence C6 hardware-safety C-FFI regression suite (`W1-A-01`).
//!
//! Exercises the real compiled `libsp16_hal.a` C FFI (`sp16_hw_gpio_set_output_line`,
//! `sp16_hal_gpio_sel_dsf_thru_allowed_value`, and `sp16_hal_gpio_line_is_forbidden`)
//! to verify that:
//! - `ERR-11`: `SEL_xDSF_THRU` (`GPIO5_IO05`, `/dev/gpiochip4` line `5` / global pin `133`)
//!   is unconditionally rejected with `HalStatus::ForbiddenPath` whenever `high = true`.
//! - `H-05`: `SABRESD_POWER_OFF` (`GPIO3_IO29`, `/dev/gpiochip2` line `29` / global pin `93`)
//!   is unconditionally rejected with `HalStatus::ForbiddenPath` for both `high = false`
//!   and `high = true`.

use sp16_hal_sys::{
    gpio_line_is_forbidden, gpio_line_is_forbidden_for_chip, gpio_sel_dsf_thru_allowed_value,
    hw_gpio_set_output_line, hw_read_thermal_millic, read_pu_stats, HalStatus,
};

#[test]
fn w1_a01_err11_sel_dsf_thru_high_rejected_via_hal_ffi() {
    // ERR-11 helper invariant: strictly 0 is allowed for SEL_xDSF_THRU; any non-zero value is forbidden.
    assert!(gpio_sel_dsf_thru_allowed_value(0));
    assert!(!gpio_sel_dsf_thru_allowed_value(1));
    assert!(!gpio_sel_dsf_thru_allowed_value(2));
    assert!(!gpio_sel_dsf_thru_allowed_value(u8::MAX));

    // ERR-11 via C FFI: /dev/gpiochip4 line 5 (GPIO5_IO05 = pin 133) with high = true MUST be ForbiddenPath.
    assert_eq!(
        hw_gpio_set_output_line("/dev/gpiochip4", 5, true),
        Err(HalStatus::ForbiddenPath),
        "ERR-11 violation: /dev/gpiochip4 line 5 high=true must be rejected as ForbiddenPath"
    );

    // ERR-11 via C FFI: global line 133 with high = true MUST be ForbiddenPath regardless of chip path.
    for chip_path in ["/dev/gpiochip0", "/dev/gpiochip4", "/dev/null"] {
        assert_eq!(
            hw_gpio_set_output_line(chip_path, 133, true),
            Err(HalStatus::ForbiddenPath),
            "ERR-11 violation: {chip_path} line 133 high=true must be rejected as ForbiddenPath"
        );
    }

    // H-05 via C FFI: GPIO3_IO29 (/dev/gpiochip2 line 29 == global pin 93) MUST be ForbiddenPath
    // for BOTH high=false and high=true (never allow touching SABRESD_POWER_OFF).
    assert!(gpio_line_is_forbidden(Some("SABRESD_POWER_OFF"), -1));
    assert!(gpio_line_is_forbidden(None, 93));
    assert!(gpio_line_is_forbidden_for_chip(Some("/dev/gpiochip2"), 29));

    for high in [false, true] {
        assert_eq!(
            hw_gpio_set_output_line("/dev/gpiochip2", 29, high),
            Err(HalStatus::ForbiddenPath),
            "H-05 violation: /dev/gpiochip2 line 29 high={high} must be rejected as ForbiddenPath"
        );
        assert_eq!(
            hw_gpio_set_output_line("/dev/gpiochip0", 93, high),
            Err(HalStatus::ForbiddenPath),
            "H-05 violation: /dev/gpiochip0 line 93 high={high} must be rejected as ForbiddenPath"
        );
        assert_eq!(
            hw_gpio_set_output_line("/dev/gpiochip4", 93, high),
            Err(HalStatus::ForbiddenPath),
            "H-05 violation: /dev/gpiochip4 line 93 high={high} must be rejected as ForbiddenPath"
        );
    }
}

#[cfg(unix)]
#[test]
fn w1_a01_c7_gpio_symlink_rejected_by_o_nofollow() -> Result<(), Box<dyn std::error::Error>> {
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(1);

    struct TempDirGuard(PathBuf);
    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    let dir_path = std::env::temp_dir().join(format!(
        "sp16_hal_c7_symlink_{}_{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&dir_path)?;
    let _guard = TempDirGuard(dir_path.clone());

    for (name, target) in [
        ("gpio_link_null", "/dev/null"),
        ("gpio_link_chip4", "/dev/gpiochip4"),
    ] {
        let link_path = dir_path.join(name);
        symlink(target, &link_path)?;
        let link_str = link_path.to_string_lossy();

        for high in [false, true] {
            let res = hw_gpio_set_output_line(&link_str, 5, high);
            assert!(
                matches!(res, Err(HalStatus::SysError | HalStatus::ForbiddenPath)),
                "C7 O_NOFOLLOW violation: symlink {link_str} -> {target} (high={high}) must be rejected, got {res:?}"
            );
        }
    }

    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn w1_a01_c12_telemetry_thermal_and_pu_stats_reject_symlinks_via_o_nofollow(
) -> Result<(), Box<dyn std::error::Error>> {
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(1);

    struct TempDirGuard(PathBuf);
    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    // `sp16_hal_read_pu_stats` validates `/tmp/` prefix for non-debugfs overrides.
    let dir_path = PathBuf::from("/tmp").join(format!(
        "sp16_c12_o_nofollow_{}_{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&dir_path)?;
    let _guard = TempDirGuard(dir_path.clone());

    // 1) Thermal sysfs reader (`hw_read_thermal_millic`): real file succeeds, symlink rejected via O_NOFOLLOW.
    let thermal_real = dir_path.join("thermal_temp");
    fs::write(&thermal_real, b"54000\n")?;
    let thermal_link = dir_path.join("thermal_temp_link");
    symlink(&thermal_real, &thermal_link)?;

    let thermal_real_str = thermal_real.to_string_lossy();
    let thermal_link_str = thermal_link.to_string_lossy();

    assert_eq!(
        hw_read_thermal_millic(Some(&thermal_real_str)),
        Ok(54_000),
        "C12 regression: real thermal file must parse 54000 mC"
    );
    let thermal_link_res = hw_read_thermal_millic(Some(&thermal_link_str));
    assert!(
        matches!(thermal_link_res, Err(HalStatus::SysError)),
        "C12 O_NOFOLLOW violation: thermal symlink {thermal_link_str} must fail with SysError (ELOOP), got {thermal_link_res:?}"
    );

    // 2) Pioneer PU power stats reader (`read_pu_stats`): real file succeeds, symlink rejected via O_NOFOLLOW.
    let pu_real = dir_path.join("pioneer_pu_stats");
    fs::write(
        &pu_real,
        b"on_count: 7\noff_count: 3\npdn_timeouts: 0\nis_on: 1\n",
    )?;
    let pu_link = dir_path.join("pioneer_pu_stats_link");
    symlink(&pu_real, &pu_link)?;

    let pu_real_str = pu_real.to_string_lossy();
    let pu_link_str = pu_link.to_string_lossy();

    let pu_stats = read_pu_stats(Some(&pu_real_str))
        .map_err(|e| format!("C12 regression: real PU stats file failed: {e:?}"))?;
    assert_eq!(pu_stats.on_count, 7);
    assert_eq!(pu_stats.off_count, 3);
    assert_eq!(pu_stats.pdn_timeouts, 0);
    assert!(pu_stats.is_on);
    assert!(pu_stats.available);

    let pu_link_res = read_pu_stats(Some(&pu_link_str));
    assert!(
        matches!(pu_link_res, Err(HalStatus::SysError)),
        "C12 O_NOFOLLOW violation: PU stats symlink {pu_link_str} must fail with SysError (ELOOP), got {pu_link_res:?}"
    );

    Ok(())
}

#[test]
fn w1_a01_c12_hal_sys_wrapper_surface_and_error_paths() {
    use sp16_hal_sys::{
        ad7147_compute_centroid, ad7147_decode_pos, ad7147_encode_read, ad7147_encode_write,
        ad7147_is_forbidden_ioctl, ad7147_is_valid_devid, alsa_advance_ptr, alsa_teardown_order,
        backlight_step_to_pwm, backlight_step_to_sysfs_value, build_shutdown_frame, clamp_dimmer,
        clamp_led_rgb, color_preset_ctm_matrix, crash_guard_build_hard_mute_frame,
        crash_guard_format_summary, crash_guard_register_fds, crc16_x25, dac7811_encode_be,
        dac7811_encode_word_and_be, dac7811_lut_code, dac7811_slew_step,
        gc320_validate_surface_geometry, hw_alsa_find_card_by_name, hw_alsa_parse_cards_buf,
        hw_backlight_set_step, hw_gpio_find_line, hw_parse_thermal_millic_buf,
        hw_read_usb_overcurrent, hw_rt_set_fifo, is_forbidden_device_path, is_safe_rt_sleep_us,
        is_valid_backlight_path, is_valid_next_target, is_valid_usb_lun_backing, swab32_inplace,
        sys_remount_readonly, sys_remount_readwrite, sys_statvfs, sys_umount_clean,
        sys_usb_gadget_set_lun, validate_device_path, write_next_target, DisplayColorPreset,
        Gc320Blitter, HwAlsa, HwDac, HwDisplay, HwPanel, HwStrip, SysDynLib,
    };

    // 1. HalStatus raw mapping across all canonical codes and unknown fallbacks.
    assert_eq!(HalStatus::from_raw(0), HalStatus::Ok);
    assert_eq!(HalStatus::from_raw(-1), HalStatus::InvalidArg);
    assert_eq!(HalStatus::from_raw(-2), HalStatus::ForbiddenPath);
    assert_eq!(HalStatus::from_raw(-3), HalStatus::Unsupported);
    assert_eq!(HalStatus::from_raw(-4), HalStatus::SysError);
    assert_eq!(HalStatus::from_raw(-99), HalStatus::SysError);

    // 2. gpiochip_global_pin edge branches: empty suffix ("/dev/gpiochip"), negative chip/line,
    //    non-numeric chip, and overflow safety.
    assert!(!gpio_line_is_forbidden_for_chip(Some("/dev/gpiochip"), 29));
    assert!(!gpio_line_is_forbidden_for_chip(Some("/dev/gpiochip2"), -1));
    assert!(!gpio_line_is_forbidden_for_chip(
        Some("/dev/gpiochip-1"),
        29
    ));
    assert!(!gpio_line_is_forbidden_for_chip(Some("/dev/gpiochipX"), 29));
    assert!(gpio_line_is_forbidden_for_chip(Some("/dev/gpiochip2"), 29));
    assert!(gpio_line_is_forbidden_for_chip(Some("/dev/gpiochip"), 93));

    // 3. read_pu_stats copy_cstr failure branches (empty path, embedded NUL, oversized path).
    assert_eq!(read_pu_stats(Some("")), Err(HalStatus::InvalidArg));
    assert_eq!(
        read_pu_stats(Some("/tmp/pu\0stats")),
        Err(HalStatus::InvalidArg)
    );
    let long_path = format!("/tmp/{}", "a".repeat(600));
    assert_eq!(read_pu_stats(Some(&long_path)), Err(HalStatus::InvalidArg));

    // 4. Device-path validation, backlight & LED/dimmer/DAC/AD7147/CRC/swab32 invariants.
    assert_eq!(validate_device_path(""), Err(HalStatus::InvalidArg));
    assert_eq!(
        validate_device_path("/dev/mtd0"),
        Err(HalStatus::ForbiddenPath)
    );
    assert_eq!(validate_device_path("/dev/spidev0.1"), Ok(()));
    assert!(is_forbidden_device_path(&long_path));
    assert!(!is_valid_backlight_path(&long_path));
    assert_eq!(backlight_step_to_pwm(1), 0x13);
    assert_eq!(backlight_step_to_sysfs_value(5, 5), 5);
    assert_eq!(clamp_led_rgb(100), 74);
    assert_eq!(clamp_dimmer(0), 1);

    assert_eq!(dac7811_encode_be(4), [0x10, 0x04]);
    assert_eq!(dac7811_encode_word_and_be(4096), (0x1CCC, [0x1C, 0xCC]));
    assert!((4..=3276).contains(&dac7811_lut_code(512)));
    assert!((4.0..=3276.0).contains(&dac7811_slew_step(4.0, 3276.0, 3.0, 50.0)));

    assert_eq!(ad7147_encode_write(0x0001, 0x00FF), 0xE001_00FF);
    assert_eq!(ad7147_encode_read(0x0017), 0xE417_0000);
    assert!(ad7147_is_forbidden_ioctl(0x4001_7006));
    assert!(ad7147_is_valid_devid(0x1470));
    assert_eq!(ad7147_decode_pos(0x7F, 0x80), (0, true));
    let zeros = [0u16; 12];
    assert_eq!(
        ad7147_compute_centroid(0x0000, &zeros, &zeros),
        Ok((0, false))
    );

    let mut frame = build_shutdown_frame(false, false);
    assert_eq!(frame, crash_guard_build_hard_mute_frame(false));
    let expected_crc = crc16_x25(&frame[..124]);
    assert_eq!(u16::from_le_bytes([frame[124], frame[125]]), expected_crc);
    let orig = frame;
    swab32_inplace(&mut frame);
    swab32_inplace(&mut frame);
    assert_eq!(frame, orig);

    // 5. ALSA, CrashGuard, GC320, color CTM, and sys_* safe error paths on Linux host.
    assert_eq!(alsa_teardown_order()[0], "hw:ak4452audio,1c");
    assert_eq!(alsa_advance_ptr(100, 64, 128), 36);
    assert_eq!(hw_alsa_parse_cards_buf("", "ak4458audio"), None);
    assert_eq!(hw_alsa_find_card_by_name("sp16_absent_card"), None);
    assert!(matches!(
        HwAlsa::open_tdm16(44_100, 64, 1),
        Err(HalStatus::InvalidArg)
    ));
    assert!(matches!(
        HwDisplay::open(Some(""), None),
        Err(HalStatus::InvalidArg)
    ));
    assert!(matches!(
        HwPanel::open(Some("/dev/spidev0.1"), Some("/dev/gpiochip4"), u32::MAX),
        Err(HalStatus::InvalidArg)
    ));
    assert!(matches!(
        HwStrip::open(Some("/dev/mtd0")),
        Err(HalStatus::ForbiddenPath)
    ));
    assert!(matches!(
        HwDac::open(Some("/dev/spidev4.0"), Some("/dev/gpiochip4"), u32::MAX),
        Err(HalStatus::InvalidArg)
    ));
    assert!(matches!(
        hw_read_usb_overcurrent(Some("/dev/gpiochip3"), u32::MAX),
        Err(HalStatus::InvalidArg)
    ));

    let mut chip_buf = [0u8; 32];
    assert_eq!(
        hw_gpio_find_line(Some(&long_path), None, 0, &mut chip_buf),
        Err(HalStatus::InvalidArg)
    );
    assert_eq!(
        hw_gpio_find_line(None, Some(&long_path), 0, &mut chip_buf),
        Err(HalStatus::InvalidArg)
    );

    assert_eq!(
        crash_guard_register_fds(-1, -1, Some("")),
        Err(HalStatus::InvalidArg)
    );
    let mut summary = [0u8; 128];
    assert!(crash_guard_format_summary(11, 1, 0, 0, &mut summary) > 0);

    assert_eq!(
        hw_backlight_set_step(&long_path, 3),
        Err(HalStatus::InvalidArg)
    );
    assert_eq!(hw_rt_set_fifo(0), Err(HalStatus::InvalidArg));
    assert!(is_safe_rt_sleep_us(3_000));
    assert!(!is_valid_next_target(""));
    assert_eq!(write_next_target("", "menu"), Err(HalStatus::InvalidArg));
    assert_eq!(
        write_next_target("/tmp/sp16-next-c12", ""),
        Err(HalStatus::InvalidArg)
    );
    assert!(is_valid_usb_lun_backing(""));
    assert_eq!(sys_usb_gadget_set_lun("", ""), Err(HalStatus::InvalidArg));
    assert_eq!(
        sys_usb_gadget_set_lun("/tmp/lun", &long_path),
        Err(HalStatus::ForbiddenPath)
    );
    assert_eq!(sys_remount_readonly(""), Err(HalStatus::InvalidArg));
    assert_eq!(sys_remount_readwrite(""), Err(HalStatus::InvalidArg));
    assert_eq!(sys_umount_clean(""), Err(HalStatus::InvalidArg));
    assert_eq!(sys_statvfs(""), Err(HalStatus::InvalidArg));
    assert!(matches!(
        SysDynLib::open("", false),
        Err(HalStatus::InvalidArg)
    ));
    assert_eq!(hw_parse_thermal_millic_buf(""), Err(HalStatus::InvalidArg));

    assert!(matches!(
        Gc320Blitter::open(3, 0),
        Err(HalStatus::InvalidArg)
    ));
    assert!(gc320_validate_surface_geometry(800, 480, 3200, 4).is_ok());
    assert!(color_preset_ctm_matrix(DisplayColorPreset::Normal).is_ok());
}
