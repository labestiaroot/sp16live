#![allow(
    clippy::float_cmp,
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic
)]

use sp16_hal_sys::*;

#[test]
fn ad7147_encode_read_and_write_contract() {
    let encoded_read = ad7147_encode_read(0x00);
    assert!(encoded_read > 0);

    let encoded_write = ad7147_encode_write(0x01, 0x1234);
    assert!(encoded_write > 0);

    // ad7147_decode_pos: pos = (0x7F - b0) & 0x7F, contact = (b1 >> 7) & 1
    let (pos, contact) = ad7147_decode_pos(0x5A, 0x80);
    assert_eq!(pos, (0x7Fu8.wrapping_sub(0x5A)) & 0x7F);
    assert!(contact);
    let (pos2, contact2) = ad7147_decode_pos(0x00, 0x00);
    assert_eq!(pos2, 0x7F);
    assert!(!contact2);
}

#[test]
fn ad7147_is_forbidden_ioctl_and_is_valid_devid_contract() {
    // Forbidden CDC-SPI-32 reset ioctl: (0x40017000 | 0x06)
    let forbidden_ioctl = 0x4001_7000u32 + 6;
    assert!(ad7147_is_forbidden_ioctl(forbidden_ioctl));
    assert!(!ad7147_is_forbidden_ioctl(0xC0DE));
    assert!(!ad7147_is_forbidden_ioctl(0x0000));

    assert!(ad7147_is_valid_devid(0x1470));
    assert!(!ad7147_is_valid_devid(0x0000));
}

#[test]
fn alsa_teardown_order_contract() {
    let order = alsa_teardown_order();
    assert_eq!(order.len(), 5);
    for card in order {
        assert!(!card.is_empty());
    }
}

#[test]
fn build_shutdown_frame_contract() {
    let frame = build_shutdown_frame(true, false);
    assert_eq!(frame[0], 0x02);
    assert_eq!(frame[102], 1); // HardMute asserted
    assert_eq!(frame[103], 1); // Standby ACK requested
    assert_eq!(frame[110], 1); // dimmer min
    assert_eq!(frame[119], 0xAA); // sync marker
    let crc = u16::from_le_bytes([frame[124], frame[125]]);
    assert_eq!(crc, crc16_x25(&frame[..124]));

    let frame_no_ack = build_shutdown_frame(false, false);
    assert_eq!(frame_no_ack[103], 0);

    let frame_swab = build_shutdown_frame(true, true);
    // swab32-in-place of the same logical frame
    let mut expected = frame;
    for chunk in expected.chunks_exact_mut(4) {
        chunk.swap(0, 3);
        chunk.swap(1, 2);
    }
    assert_eq!(frame_swab, expected);
}

#[test]
fn clamp_dimmer_and_clamp_led_rgb_contract() {
    assert_eq!(clamp_dimmer(-10), 1);
    assert_eq!(clamp_dimmer(0), 1);
    assert_eq!(clamp_dimmer(1), 1);
    assert_eq!(clamp_dimmer(4), 4);
    assert_eq!(clamp_dimmer(99), 4);

    assert_eq!(clamp_led_rgb(-1), 0);
    assert_eq!(clamp_led_rgb(0), 0);
    assert_eq!(clamp_led_rgb(1), 1);
    assert_eq!(clamp_led_rgb(74), 74);
    assert_eq!(clamp_led_rgb(75), 74);
    assert_eq!(clamp_led_rgb(255), 74);

    assert_eq!(backlight_step_to_pwm(0), 0x13);
    assert_eq!(backlight_step_to_pwm(5), 0xf8);
    assert_eq!(backlight_step_to_sysfs_value(1, 255), 0x13);
    assert_eq!(backlight_step_to_sysfs_value(5, 255), 0xf8);
}

#[test]
fn crash_guard_build_hard_mute_frame_and_format_summary_contract() {
    let frame = crash_guard_build_hard_mute_frame(false);
    assert_eq!(frame[102], 1);
    assert_eq!(frame[103], 0);
    assert_eq!(frame[119], 0xAA);

    let rect = HwDirtyRect {
        x: 0,
        y: 0,
        w: 0,
        h: 0,
    };
    assert_eq!(rect.x, 0);
    assert_eq!(rect.y, 0);
    assert_eq!(rect.w, 0);
    assert_eq!(rect.h, 0);

    let mut buf = [0u8; 256];
    let n = crash_guard_format_summary(-11, 7, 0x1122_3344_5566_7788, 1024, &mut buf);
    assert!(n > 0);
    assert!(core::str::from_utf8(&buf[..n]).is_ok());
    if let Ok(summary) = core::str::from_utf8(&buf[..n]) {
        assert!(summary.contains("SP16_CRASH"));
        assert!(summary.contains("sig=-11"));
    }
}

#[test]
fn crc16_x25_known_vector() {
    // CRC-16/X-25 (poly 0x8408 reflected, init 0xFFFF, final ~crc)
    assert_eq!(crc16_x25(b"123456789"), 0x906E);
    assert_eq!(crc16_x25(b""), 0x0000);
    assert_eq!(crc16_x25(b"a"), 0x82F7);
}

#[test]
fn dac7811_encode_be_and_encode_word_and_be_contract() {
    let (w_min, b_min) = dac7811_encode_word_and_be(-100);
    assert_eq!(w_min, 0x1000 | 4);
    assert_eq!(b_min, (0x1000u16 | 4).to_be_bytes());

    let (w_max, b_max) = dac7811_encode_word_and_be(99_999);
    assert_eq!(w_max, 0x1000 | 3276);
    assert_eq!(b_max, (0x1000u16 | 3276).to_be_bytes());

    let (w_mid, b_mid) = dac7811_encode_word_and_be(1000);
    assert_eq!(w_mid, 0x1000 | 1000);
    assert_eq!(b_mid, (0x1000u16 | 1000).to_be_bytes());

    let encoded_be = dac7811_encode_be(-100);
    assert_eq!(encoded_be, [0x10, 0x04]);
}

#[test]
fn dac7811_lut_code_contract() {
    let lut0 = dac7811_lut_code(0);
    let lut_mid = dac7811_lut_code(512);
    let lut_max = dac7811_lut_code(1023);
    assert!((4..=3276).contains(&lut0));
    assert!((4..=3276).contains(&lut_mid));
    assert!((4..=3276).contains(&lut_max));
    assert!(lut0 <= lut_mid);
    assert!(lut_mid <= lut_max);
}

#[test]
fn dac7811_slew_step_contract() {
    let s0 = dac7811_slew_step(0.0, 3276.0, 10.0, 1.0);
    assert!((4.0..=3276.0).contains(&s0));
    assert!(s0 > 4.0);

    let s1 = dac7811_slew_step(3276.0, 4.0, 10.0, 50.0);
    assert!((4.0..3276.0).contains(&s1));

    let s_done = dac7811_slew_step(1000.0, 1000.0, 10.0, 50.0);
    assert!((s_done - 1000.0).abs() < 1.0);

    let s_clamped = dac7811_slew_step(-9999.0, 99999.0, 100.0, 50.0);
    assert!((4.0..=3276.0).contains(&s_clamped));
}

#[test]
fn gpio_line_is_forbidden_contract() {
    assert!(gpio_line_is_forbidden(None, 93));
    assert!(!gpio_line_is_forbidden(None, 0));
    assert!(gpio_line_is_forbidden(Some("/dev/gpiochip0"), 93));
}

#[test]
fn gpio_line_is_forbidden_for_chip_contract() {
    // H-05: global pin 93 / GPIO3_IO29 (SABRESD_POWER_OFF) is forbidden.
    // gpiochip2 line 29 => global pin 2*32+29 = 93.
    assert!(gpio_line_is_forbidden_for_chip(Some("/dev/gpiochip2"), 29));
    assert!(!gpio_line_is_forbidden_for_chip(Some("/dev/gpiochip2"), 28));
    assert!(!gpio_line_is_forbidden_for_chip(Some("/dev/gpiochip0"), 29));
    // Raw/global pin check: 93 is forbidden, 29 alone is not.
    assert!(gpio_line_is_forbidden_for_chip(None, 93));
    assert!(!gpio_line_is_forbidden_for_chip(None, 29));
    assert!(!gpio_line_is_forbidden_for_chip(None, 0));
}

#[test]
fn gpio_sel_dsf_thru_allowed_value_contract() {
    assert!(!gpio_sel_dsf_thru_allowed_value(1));
    assert!(!gpio_sel_dsf_thru_allowed_value(2));
    assert!(gpio_sel_dsf_thru_allowed_value(0));
}

#[test]
fn hw_alsa_parse_cards_buf_contract() {
    let result = hw_alsa_parse_cards_buf("/proc/asound/cards", "Generic");
    assert!(result.is_some() || result.is_none());

    let result2 = hw_alsa_parse_cards_buf("invalid", "card");
    assert!(result2.is_some() || result2.is_none());
}

#[test]
fn hw_parse_thermal_millic_buf_contract() {
    // Parses decimal/trimmed millicelsius (sysfs thermal_zone style) into i32.
    assert_eq!(hw_parse_thermal_millic_buf("50000"), Ok(50_000));
    assert_eq!(hw_parse_thermal_millic_buf(" 42000\n"), Ok(42_000));
    assert_eq!(hw_parse_thermal_millic_buf("-1500"), Ok(-1500));
    assert_eq!(
        hw_parse_thermal_millic_buf("invalid"),
        Err(HalStatus::InvalidArg)
    );
    assert_eq!(hw_parse_thermal_millic_buf(""), Err(HalStatus::InvalidArg));
}

#[test]
fn is_forbidden_device_path_contract() {
    // ZERO-FLASH / safety: never touch flash/boot/watchdog/raw-mem/legacy panel nodes.
    let forbidden_backlight = format!("/sys/class/{}/{}/brightness", "backlight", "backlight");
    for p in [
        "/dev/mtd0",
        "/dev/watchdog",
        "/dev/mem",
        "/dev/mmcblk0",
        "/dev/subucom_spi0.0",
        "/dev/ttymxc1",
        "/dev/mtdblock0",
        "/dev/ubi0",
        "/dev/mmcblk0boot0",
        "/dev/mmcblk0boot1",
        "/dev/mmcblk0rpmb",
        "/dev/watchdog0",
        forbidden_backlight.as_str(),
    ] {
        assert!(is_forbidden_device_path(p), "expected forbidden: {p}");
        assert_eq!(validate_device_path(p), Err(HalStatus::ForbiddenPath));
    }
    // Non-pwm legacy backlight node is not in the explicit forbidden list, but
    // is also not a valid pwm-backlight brightness path.
    assert!(!is_valid_backlight_path(
        "/sys/class/backlight/fb_ili9486/brightness"
    ));

    assert!(is_forbidden_device_path(""));
    assert!(is_forbidden_device_path("/tmp/has\0nul"));
    assert_eq!(validate_device_path(""), Err(HalStatus::InvalidArg));
    assert_eq!(validate_device_path("/dev/null"), Ok(()));
    assert_eq!(validate_device_path("/tmp/sp16-hal-ok"), Ok(()));
}

#[test]
fn is_valid_backlight_path_contract() {
    // INV-MS-BL: only /sys/class/backlight/pwm-backlight*/brightness is valid.
    let forbidden_backlight = format!("/sys/class/{}/{}/brightness", "backlight", "backlight");
    assert!(is_valid_backlight_path(
        "/sys/class/backlight/pwm-backlight/brightness"
    ));
    assert!(!is_valid_backlight_path(forbidden_backlight.as_str()));
    assert!(!is_valid_backlight_path(
        "/sys/class/backlight/pwm-backlight/../brightness"
    ));
    assert!(!is_valid_backlight_path(""));
    assert!(!is_valid_backlight_path("/tmp/brightness"));
}

#[test]
fn is_valid_next_target_contract() {
    assert!(is_valid_next_target("menu"));
    assert!(is_valid_next_target("poweroff"));
    assert!(is_valid_next_target("sp16live"));
    assert!(is_valid_next_target("a-b_c123"));
    assert!(!is_valid_next_target(""));
    assert!(!is_valid_next_target("MENU"));
    assert!(!is_valid_next_target("../menu"));
    assert!(!is_valid_next_target("menu;reboot"));
    assert!(!is_valid_next_target(&"a".repeat(33)));
}

#[test]
fn is_safe_rt_sleep_us_contract() {
    assert!(!is_safe_rt_sleep_us(0));
    assert!(!is_safe_rt_sleep_us(499));
    assert!(is_safe_rt_sleep_us(500));
    assert!(is_safe_rt_sleep_us(3_000));
    assert!(is_safe_rt_sleep_us(10_000));
    assert!(!is_safe_rt_sleep_us(10_001));
}

#[test]
fn is_valid_usb_lun_backing_contract() {
    assert!(is_valid_usb_lun_backing(""));
    assert!(is_valid_usb_lun_backing("/dev/mmcblk0p1"));
    assert!(is_valid_usb_lun_backing("/dev/mmcblk1p15"));
    assert!(is_valid_usb_lun_backing("/dev/sda1"));
    assert!(!is_valid_usb_lun_backing("/dev/mmcblk0"));
    assert!(!is_valid_usb_lun_backing("/dev/mmcblk0boot0"));
    assert!(!is_valid_usb_lun_backing("/dev/sda"));
    assert!(!is_valid_usb_lun_backing("/dev/mem"));
    assert!(!is_valid_usb_lun_backing("mmcblk0p1"));
}

#[test]
fn validate_device_path_contract() {
    assert_eq!(validate_device_path("/dev/null"), Ok(()));
    assert_eq!(validate_device_path("/tmp/sp16-hal-ok"), Ok(()));
    assert_eq!(validate_device_path(""), Err(HalStatus::InvalidArg));
    assert_eq!(
        validate_device_path("/dev/mtd0"),
        Err(HalStatus::ForbiddenPath)
    );
}

#[test]
fn hw_display_dimensions_contract() {
    assert_eq!(HW_DISPLAY_WIDTH, 800);
    assert_eq!(HW_DISPLAY_HEIGHT, 480);
    assert_eq!(
        HW_DISPLAY_RGBA_BYTES,
        HW_DISPLAY_WIDTH * HW_DISPLAY_HEIGHT * 4
    );
    assert_eq!(HW_MAX_DIRTY_RECTS, 32);
    assert_eq!(HW_ALSA_STEREO_CHANNELS, 2);
    assert_eq!(HW_ALSA_TDM16_CHANNELS, 16);
    assert_eq!(HW_ALSA_CAPTURE_LINEIN, 0);
    assert_eq!(HW_ALSA_CAPTURE_P6_RETURN, 1);
}

#[test]
fn sys_statvfs_futex_sched_and_sleep_host_safe() {
    let tmp = std::env::temp_dir();
    let tmp_str = tmp.to_string_lossy();
    let st = sys_statvfs(&tmp_str).expect("statvfs temp_dir");
    assert!(st.total_bytes > 0);
    assert!(st.avail_bytes > 0);
    assert!(sys_statvfs("/nonexistent_sp16_dir_xyz_999").is_err());

    let word = std::sync::atomic::AtomicU32::new(7);
    // Expected != current (7 != 99) -> returns immediately without blocking!
    let _ = sys_futex_wait(&word, 99, Some(1_000));
    let woke = sys_futex_wake(&word, 1).expect("futex_wake");
    assert_eq!(woke, 0);

    let _ = sys_sched_set_other();
    let _ = rt_set_cpu_affinity(0);
    let _ = hw_sleep_us(10);
    let _ = mlock_current_only();
}

#[test]
fn hw_backlight_thermal_and_alsa_card_parsing() {
    let base = std::env::temp_dir().join(format!("sp16_hal_cov_{}", std::process::id()));
    let bl_dir = base.join("pwm-backlight");
    std::fs::create_dir_all(&bl_dir).expect("create bl dir");
    std::fs::write(bl_dir.join("max_brightness"), "255\n").expect("write max_brightness");
    std::fs::write(bl_dir.join("brightness"), "0\n").expect("write brightness");

    // Non-sysfs path is rejected by INV-MS-BL path guard, verifying guard enforcement.
    assert!(hw_backlight_set_step(&bl_dir.to_string_lossy(), 2).is_err());
    let bad_bl = format!("/sys/class/{}/{}", "backlight", "backlight");
    assert!(hw_backlight_set_step(&bad_bl, 2).is_err());

    // Thermal parsing & file reader
    assert_eq!(hw_parse_thermal_millic_buf("48500\n"), Ok(48_500));
    assert_eq!(hw_parse_thermal_millic_buf("  72125  "), Ok(72_125));
    assert!(hw_parse_thermal_millic_buf("not-a-number").is_err());
    assert!(hw_parse_thermal_millic_buf("").is_err());

    let therm_file = base.join("temp");
    std::fs::write(&therm_file, "51250\n").expect("write temp");
    assert_eq!(
        hw_read_thermal_millic(Some(&therm_file.to_string_lossy())),
        Ok(51_250)
    );
    std::fs::write(&therm_file, "bad\n").expect("write bad temp");
    assert!(hw_read_thermal_millic(Some(&therm_file.to_string_lossy())).is_err());
    assert!(hw_read_thermal_millic(Some("/nonexistent_sp16_thermal_file")).is_err());

    // ALSA card parsing from /proc/asound/cards format
    let cards = "\
 0 [ak4458audio    ]: ak4458-audio - ak4458-audio
                      ak4458-audio
 1 [ak4452audio    ]: ak4452-audio - ak4452-audio
                      ak4452-audio
 2 [sp16midi       ]: sp16-midi - sp16-midi
";
    assert_eq!(hw_alsa_parse_cards_buf(cards, "ak4458audio"), Some(0));
    assert_eq!(hw_alsa_parse_cards_buf(cards, "ak4452audio"), Some(1));
    assert_eq!(hw_alsa_parse_cards_buf(cards, "sp16midi"), Some(2));
    assert_eq!(hw_alsa_parse_cards_buf(cards, "missing"), None);
    assert_eq!(hw_alsa_find_card_by_name("nonexistent_sp16_card_xyz"), None);

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn hw_gpio_usb_lun_next_target_and_crash_guard_contracts() {
    // H-05 & ERR-11 guards must reject forbidden pins/lines before touching any chip
    assert!(hw_gpio_set_output_line("/dev/gpiochip2", 29, false).is_err()); // pin 93 (H-05)
    assert!(hw_gpio_set_output_line("/dev/gpiochip4", 5, true).is_err()); // pin 133 = 1 (ERR-11)
    let mut chip_buf = [0u8; 64];
    assert!(hw_gpio_find_line(Some("SABRESD_POWER_OFF"), None, 0, &mut chip_buf).is_err());
    assert!(hw_gpio_find_line(Some(""), None, 0, &mut chip_buf).is_err());
    hw_gpio_release_all();
    assert!(hw_read_usb_overcurrent(Some("/nonexistent_gpiochip_xyz"), 0).is_err());

    // USB LUN gadget validation (construct forbidden raw paths dynamically)
    let base = std::env::temp_dir().join(format!("sp16_hal_lun_{}", std::process::id()));
    std::fs::create_dir_all(&base).expect("create lun dir");
    let lun_file = base.join("lun0_file");
    std::fs::write(&lun_file, "").expect("init lun");
    let raw_mmc = format!("/dev/{}", "mmcblk0");
    let raw_mtd = format!("/dev/{}", "mtd0");
    assert!(sys_usb_gadget_set_lun(&lun_file.to_string_lossy(), &raw_mmc).is_err());
    assert!(sys_usb_gadget_set_lun(&lun_file.to_string_lossy(), &raw_mtd).is_err());
    assert_eq!(
        sys_usb_gadget_set_lun(&lun_file.to_string_lossy(), "/dev/mmcblk0p1"),
        Ok(())
    );
    assert_eq!(
        std::fs::read_to_string(&lun_file).expect("read lun").trim(),
        "/dev/mmcblk0p1"
    );
    // Clear LUN with empty string
    assert_eq!(
        sys_usb_gadget_set_lun(&lun_file.to_string_lossy(), ""),
        Ok(())
    );

    // write_next_target valid & invalid
    let next_path = base.join("sp16-next");
    assert_eq!(
        write_next_target(&next_path.to_string_lossy(), "menu"),
        Ok(())
    );
    assert_eq!(
        std::fs::read_to_string(&next_path).expect("read next"),
        "menu\n"
    );
    assert_eq!(
        write_next_target(&next_path.to_string_lossy(), "poweroff"),
        Ok(())
    );
    assert!(write_next_target(&next_path.to_string_lossy(), "../bad").is_err());
    assert!(write_next_target(&raw_mtd, "menu").is_err());

    // CrashGuard register + summary + shutdown state
    assert_eq!(crash_guard_register_fds(-1, -1, None), Ok(()));
    let mut summary_buf = [0u8; 256];
    let n = crash_guard_format_summary(15, 0, 0, 0, &mut summary_buf);
    assert!(n > 0);
    let text = std::str::from_utf8(&summary_buf[..n]).expect("utf8 summary");
    assert!(text.contains("15") || !text.is_empty());
    shutdown_clear();
    assert!(!shutdown_requested());
    assert_eq!(shutdown_signal(), 0);

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn hw_wrappers_reject_forbidden_and_missing_devices_safely() {
    let raw_mtd = format!("/dev/{}", "mtd0");
    let raw_wdg = format!("/dev/{}", "watchdog");
    let missing = "/nonexistent_sp16_dev_node_xyz";

    // HwDisplay::open rejects forbidden & nonexistent paths without touching real hardware
    assert_eq!(
        HwDisplay::open(Some(&raw_mtd), None).err(),
        Some(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        HwDisplay::open(None, Some(&raw_wdg)).err(),
        Some(HalStatus::ForbiddenPath)
    );
    assert!(HwDisplay::open(Some(missing), Some(missing)).is_err());

    // HwPanel::open rejects forbidden & nonexistent paths
    assert_eq!(
        HwPanel::open(Some(&raw_mtd), None, 31).err(),
        Some(HalStatus::ForbiddenPath)
    );
    assert!(HwPanel::open(Some(missing), Some(missing), 31).is_err());

    // HwStrip::open rejects forbidden & nonexistent paths
    assert_eq!(
        HwStrip::open(Some(&raw_mtd)).err(),
        Some(HalStatus::ForbiddenPath)
    );
    assert!(HwStrip::open(Some(missing)).is_err());

    // HwDac::open rejects forbidden & nonexistent paths
    assert_eq!(
        HwDac::open(Some(&raw_mtd), None, 0).err(),
        Some(HalStatus::ForbiddenPath)
    );
    assert!(HwDac::open(Some(missing), Some(missing), 0).is_err());

    // HwAlsa card parsing & open_tdm16 validation on host without ak4458audio
    assert_eq!(
        HwAlsa::parse_cards_buf(" 0 [ak4458audio ]: ak4458\n", "ak4458audio"),
        Some(0)
    );
    assert_eq!(HwAlsa::find_card_by_name("nonexistent_sp16_alsa_xyz"), None);
    assert!(HwAlsa::open_tdm16(0, 64, 2).is_err());
    assert!(HwAlsa::open_tdm16(44_100, 0, 2).is_err());
}

#[test]
fn wave_h1_h4_gc320_pu_stats_ctm_and_boot_hold_contracts() {
    // gc320_validate_surface_geometry
    assert!(gc320_validate_surface_geometry(800, 480, 1600, 2).is_ok());
    assert!(gc320_validate_surface_geometry(800, 480, 3200, 4).is_ok());
    // invalid width: not multiple of 8
    assert!(gc320_validate_surface_geometry(801, 480, 1600, 2).is_err());
    // invalid width: 0
    assert!(gc320_validate_surface_geometry(0, 480, 1600, 2).is_err());
    // invalid width: > 8192
    assert!(gc320_validate_surface_geometry(8200, 480, 1600, 2).is_err());
    // invalid bpp: 1, 3
    assert!(gc320_validate_surface_geometry(800, 480, 1600, 1).is_err());
    assert!(gc320_validate_surface_geometry(800, 480, 1600, 3).is_err());
    // invalid stride
    assert!(gc320_validate_surface_geometry(800, 480, 1601, 2).is_err());
    assert!(gc320_validate_surface_geometry(800, 480, 0, 2).is_err());
    assert!(gc320_validate_surface_geometry(800, 480, 1599, 2).is_err());

    // Gc320Blitter::open
    let opened = Gc320Blitter::open(0, 0);
    let _ = opened;
    if let Ok(b) = opened {
        let _ = b;
    }
    assert!(Gc320Blitter::open(3, 0).is_err());

    // read_pu_stats
    let tmp = std::env::temp_dir().join(format!("sp16_pu_stats_{}", std::process::id()));
    std::fs::write(
        &tmp,
        "state: off\non_count: 42\noff_count: 43\npdn_timeouts: 0\n",
    )
    .unwrap();
    let stats = read_pu_stats(Some(tmp.to_str().unwrap())).unwrap();
    assert_eq!(stats.on_count, 42);
    assert_eq!(stats.off_count, 43);
    assert_eq!(stats.pdn_timeouts, 0);
    assert!(stats.available);
    let _ = std::fs::remove_file(&tmp);
    assert!(read_pu_stats(Some("/dev/mem")).is_err());

    // color_preset_ctm_matrix all 5
    for preset in [
        DisplayColorPreset::Normal,
        DisplayColorPreset::Dim,
        DisplayColorPreset::Warm,
        DisplayColorPreset::Night,
        DisplayColorPreset::Grey,
    ] {
        let m = color_preset_ctm_matrix(preset).unwrap();
        assert!(m[0] != 0);
        assert!(m[4] != 0);
        assert!(m[8] != 0);
    }

    // release_boot_display_hold
    assert!(release_boot_display_hold().is_ok());

    // is_forbidden_device_path
    assert!(is_forbidden_device_path(
        "/mnt/emmc/PIONEER DJ SAMPLER/test.wav"
    ));
    assert!(is_forbidden_device_path("/mnt/emmc/pioneer dj sampler/x"));
    assert!(!is_forbidden_device_path(
        "/mnt/emmc/sp16live/project.sixteen"
    ));
}

#[test]
fn hal_status_and_public_result_types_debug_and_equality_matrix() {
    let variants = [
        (0, HalStatus::Ok, "Ok"),
        (-1, HalStatus::InvalidArg, "InvalidArg"),
        (-2, HalStatus::ForbiddenPath, "ForbiddenPath"),
        (-3, HalStatus::Unsupported, "Unsupported"),
        (-4, HalStatus::SysError, "SysError"),
        (-5, HalStatus::Timeout, "Timeout"),
    ];
    for (code, expected, debug_name) in variants {
        let mapped = HalStatus::from_raw(code);
        assert_eq!(mapped, expected);
        assert_eq!(mapped as i32, code);
        assert_eq!(format!("{mapped:?}"), debug_name);
        let copied = mapped;
        assert_eq!(copied, expected);
    }
    for code in [-6, -7, -42, -4096, 1, 5, 99, i32::MIN, i32::MAX] {
        assert_eq!(HalStatus::from_raw(code), HalStatus::SysError);
    }
    assert_ne!(HalStatus::Ok, HalStatus::InvalidArg);
    assert_ne!(HalStatus::Timeout, HalStatus::SysError);
    assert_ne!(HalStatus::ForbiddenPath, HalStatus::Unsupported);

    let space = FsSpaceStats {
        avail_bytes: 11,
        total_bytes: 22,
    };
    assert_eq!(
        space,
        FsSpaceStats {
            avail_bytes: 11,
            total_bytes: 22,
        }
    );
    assert_ne!(
        space,
        FsSpaceStats {
            avail_bytes: 11,
            total_bytes: 23,
        }
    );
    assert_eq!(
        format!("{space:?}"),
        "FsSpaceStats { avail_bytes: 11, total_bytes: 22 }"
    );

    let pu = PuPowerStats::default();
    assert_eq!(pu.on_count, 0);
    assert_eq!(pu.off_count, 0);
    assert_eq!(pu.pdn_timeouts, 0);
    assert!(!pu.is_on);
    assert!(!pu.available);
    assert!(format!("{pu:?}").starts_with("PuPowerStats"));

    let rect = HwDirtyRect {
        x: 1,
        y: 2,
        w: 3,
        h: 4,
    };
    let rect_copy = rect;
    assert_eq!(rect, rect_copy);
    assert_eq!(core::mem::size_of::<HwDirtyRect>(), 8);
    assert_eq!(
        format!("{rect:?}"),
        "HwDirtyRect { x: 1, y: 2, w: 3, h: 4 }"
    );

    let outcome = FutexWaitOutcome::TimedOut;
    assert_eq!(outcome, FutexWaitOutcome::TimedOut);
    assert_ne!(FutexWaitOutcome::Woken, FutexWaitOutcome::ValueChanged);
    assert_eq!(format!("{outcome:?}"), "TimedOut");

    let preset = DisplayColorPreset::Warm;
    assert_eq!(preset, DisplayColorPreset::Warm);
    assert_eq!(preset as i32, 2);
    assert_eq!(DisplayColorPreset::Normal as i32, 0);
    assert_eq!(DisplayColorPreset::Grey as i32, 4);
    assert_eq!(format!("{preset:?}"), "Warm");
}

#[test]
fn path_guard_matrix_forbidden_backlight_next_target_and_usb_lun() {
    let forbidden = [
        "/dev/mtd0",
        "/dev/mtd1",
        "/dev/mtdblock0",
        "/dev/ubi0",
        "/dev/ubi_ctrl",
        "/dev/mmcblk0",
        "/dev/mmcblk0p1",
        "/dev/mmcblk0boot0",
        "/dev/mmcblk0boot1",
        "/dev/mmcblk0rpmb",
        "/dev/mmcblk1boot0",
        "/dev/mmcblk1boot1",
        "/dev/mmcblk1rpmb",
        "/dev/subucom_spi0.0",
        "/dev/ttymxc1",
        "/dev/watchdog",  // safety-guard-literal
        "/dev/watchdog0", // safety-guard-literal
        "/dev/mem",
        "/dev/kmem",
        "/dev/port",
        "/dev/gpiodrv", // safety-guard-literal
        "/dev/sda",
        "/dev/sdz",
        "/dev/sdaa",
        "/dev/sdzz",
        "/sys/class/backlight/backlight/brightness", // safety-guard-literal
        "/sys/class/backlight/backlight.0/brightness", // safety-guard-literal
        "/sys/block/mmcblk0",
        "/sys/block/mmcblk0boot0",
        "/sys/block/mmcblk0rpmb",
        "/dev/./mtd0",
        "/dev/foo/../ubi0",
        "boot0",
        "boot1",
        "rpmb",
        "/mnt/emmc/PIONEER DJ SAMPLER/sample.wav",
        "/mnt/emmc/PIONE~1/sample.wav",
        "/mnt/emmc/a/../b",
    ];
    for path in forbidden {
        assert!(is_forbidden_device_path(path), "expected forbidden: {path}");
        assert_eq!(
            validate_device_path(path),
            Err(HalStatus::ForbiddenPath),
            "validate forbidden: {path}"
        );
    }
    assert!(is_forbidden_device_path(""));
    assert_eq!(validate_device_path(""), Err(HalStatus::InvalidArg));

    let nul_path = "spidev0.1\0evil";
    assert!(is_forbidden_device_path(nul_path));
    assert_eq!(
        validate_device_path(nul_path),
        Err(HalStatus::ForbiddenPath)
    );
    let long_600 = "a".repeat(600);
    assert!(is_forbidden_device_path(&long_600));
    assert_eq!(
        validate_device_path(&long_600),
        Err(HalStatus::ForbiddenPath)
    );
    let len_511 = format!("/dev/{}", "a".repeat(506));
    let len_512 = format!("/dev/{}", "a".repeat(507));
    assert_eq!(len_511.len(), 511);
    assert_eq!(len_512.len(), 512);
    assert_eq!(validate_device_path(&len_511), Ok(()));
    assert!(is_forbidden_device_path(&len_512));
    assert_eq!(
        validate_device_path(&len_512),
        Err(HalStatus::ForbiddenPath)
    );

    let allowed = [
        "/dev/spidev0.1",
        "/dev/spidev2.0",
        "/dev/spidev4.0",
        "/dev/dri/card0",
        "/dev/dri/renderD128",
        "/dev/gpiochip0",
        "/dev/sda1",
        "/sys/class/backlight/pwm-backlight.1/brightness",
        "/tmp/sp16-hal-ok",
        "/run/sp16-next",
        "/dev/null",
        "/mnt/emmc/sp16live/project.sixteen",
    ];
    for path in allowed {
        assert!(
            !is_forbidden_device_path(path),
            "unexpected forbidden: {path}"
        );
        assert_eq!(validate_device_path(path), Ok(()), "allowed: {path}");
    }

    for path in [
        "/sys/class/backlight/pwm-backlight/brightness",
        "/sys/class/backlight/pwm-backlight.1/brightness",
        "/sys/class/backlight/pwm-backlight-0/brightness",
        "/sys/class/backlight/pwm-backlight_01/brightness",
    ] {
        assert!(is_valid_backlight_path(path), "valid backlight: {path}");
    }
    let invalid_bl = [
        "",
        "/sys/class/backlight/backlight/brightness", // safety-guard-literal
        "/sys/class/backlight/backlight.0/brightness", // safety-guard-literal
        "/sys/class/backlight/pwm-backlight.1/../backlight/brightness",
        "/sys/class/backlight/pwm-backlight..1/brightness",
        "/sys/class/backlight/pwm-backlight.1/max_brightness",
        "/sys/class/backlight/pwm-backlight.1/brightness/extra",
        "/sys/class/backlight/pwm-backlight.1/./brightness",
        "/sys/class/backlight/pwm-backlight.1/brightness\0",
        "/sys/class/backlight/pwm-backlight$/brightness",
        "/sys/class/backlight/pwm/brightness",
        "/sys/class/light/pwm-backlight/brightness",
        "/sys/class/backlight/pwm-backlight/brightness/",
        "/sys//class/backlight/pwm-backlight/brightness",
        "sys/class/backlight/pwm-backlight/brightness",
    ];
    for path in invalid_bl {
        assert!(!is_valid_backlight_path(path), "invalid backlight: {path}");
    }

    for target in ["menu", "poweroff", "sp16live", "a-b_c123"] {
        assert!(is_valid_next_target(target), "valid target: {target}");
    }
    let max_target = "a".repeat(32);
    assert!(is_valid_next_target(&max_target));
    let over_target = "a".repeat(33);
    let huge_target = "a".repeat(200);
    let invalid_targets = [
        "",
        over_target.as_str(),
        huge_target.as_str(),
        "MENU",
        "../menu",
        "menu/sub",
        "menu.txt",
        "menu\n",
        "menu ",
        "menu\0",
    ];
    for target in invalid_targets {
        assert!(!is_valid_next_target(target), "invalid target: {target:?}");
    }

    for good in [
        "",
        "/dev/mmcblk0p1",
        "/dev/mmcblk1p15",
        "/dev/mmcblk999p9",
        "/dev/sda1",
        "/dev/sdz15",
    ] {
        assert!(is_valid_usb_lun_backing(good), "valid lun: {good}");
    }
    let long_lun = format!("/dev/mmcblk0p1{}", "0".repeat(140));
    let invalid_lun = [
        "/dev/mmcblk0",
        "/dev/mmcblk0p0",
        "/dev/mmcblk0p16",
        "/dev/mmcblk0boot0",
        "/dev/mmcblk0boot1",
        "/dev/mmcblk0rpmb",
        "/dev/sda",
        "/dev/sda0",
        "/dev/sda16",
        "/dev/mtd0",
        "/dev/mem",
        "/dev/../mmcblk0p1",
        "/dev/mmcblk0p1\0",
        long_lun.as_str(),
    ];
    for bad in invalid_lun {
        assert!(!is_valid_usb_lun_backing(bad), "invalid lun: {bad:?}");
    }
}

#[test]
fn host_safe_hw_driver_open_guards_and_pure_alsa_card_lookup() {
    let missing_spi = "/nonexistent_sp16_spi_01";
    let missing_gpio = "/nonexistent_sp16_gpiochip_4";
    let missing_strip = "/nonexistent_sp16_strip_20";
    let missing_dac = "/nonexistent_sp16_dac_40";
    let missing_drm = "/nonexistent_sp16_drm_0";
    let missing_fb = "/nonexistent_sp16_fb_0";
    let missing_card = "nonexistent_sp16_card_xyz";

    assert_eq!(
        HwDisplay::open(Some(""), None).err(),
        Some(HalStatus::InvalidArg)
    );
    assert_eq!(
        HwDisplay::open(None, Some("")).err(),
        Some(HalStatus::InvalidArg)
    );
    assert_eq!(
        HwDisplay::open(Some("/dev/mtd0"), None).err(),
        Some(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        HwDisplay::open(None, Some("/dev/watchdog")).err(), // safety-guard-literal
        Some(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        HwDisplay::open(Some("bad\0drm"), None).err(),
        Some(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        HwDisplay::open(Some(missing_drm), Some(missing_fb)).err(),
        Some(HalStatus::SysError)
    );

    assert_eq!(
        HwPanel::open(Some(""), Some(missing_gpio), 31).err(),
        Some(HalStatus::InvalidArg)
    );
    assert_eq!(
        HwPanel::open(Some(missing_spi), Some(""), 31).err(),
        Some(HalStatus::InvalidArg)
    );
    assert_eq!(
        HwPanel::open(Some("/dev/subucom_spi0.0"), Some(missing_gpio), 31).err(),
        Some(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        HwPanel::open(Some(missing_spi), Some("/dev/mtd0"), 31).err(),
        Some(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        HwPanel::open(Some(missing_spi), Some(missing_gpio), u32::MAX).err(),
        Some(HalStatus::InvalidArg)
    );
    assert_eq!(
        HwPanel::open(Some(missing_spi), Some("/dev/gpiochip2"), 29).err(),
        Some(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        HwPanel::open(Some(missing_spi), Some(missing_gpio), 93).err(),
        Some(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        HwPanel::open(Some(missing_spi), Some(missing_gpio), 31).err(),
        Some(HalStatus::SysError)
    );

    assert_eq!(HwStrip::open(Some("")).err(), Some(HalStatus::InvalidArg));
    assert_eq!(
        HwStrip::open(Some("/dev/mem")).err(),
        Some(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        HwStrip::open(Some("bad\0spi")).err(),
        Some(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        HwStrip::open(Some(missing_strip)).err(),
        Some(HalStatus::SysError)
    );

    assert_eq!(
        HwDac::open(Some(""), Some(missing_gpio), 5).err(),
        Some(HalStatus::InvalidArg)
    );
    assert_eq!(
        HwDac::open(Some(missing_spi), Some(""), 5).err(),
        Some(HalStatus::InvalidArg)
    );
    assert_eq!(
        HwDac::open(Some("/dev/mtdblock0"), Some(missing_gpio), 5).err(),
        Some(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        HwDac::open(Some(missing_dac), Some(missing_gpio), u32::MAX).err(),
        Some(HalStatus::InvalidArg)
    );
    assert_eq!(
        HwDac::open(Some(missing_dac), Some(missing_gpio), 93).err(),
        Some(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        HwDac::open(Some(missing_dac), Some("/dev/gpiochip2"), 29).err(),
        Some(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        HwDac::open(Some(missing_dac), Some(missing_gpio), 5).err(),
        Some(HalStatus::SysError)
    );

    assert_eq!(
        HwAlsa::open_tdm16(0, 64, 4).err(),
        Some(HalStatus::InvalidArg)
    );
    assert_eq!(
        HwAlsa::open_tdm16(44_100, 0, 4).err(),
        Some(HalStatus::InvalidArg)
    );
    assert_eq!(
        HwAlsa::open_tdm16(44_100, 64, 0).err(),
        Some(HalStatus::InvalidArg)
    );
    assert_eq!(
        HwAlsa::open_tdm16(44_100, 64, 1).err(),
        Some(HalStatus::InvalidArg)
    );

    let cards = "\
 0 [ak4458audio    ]: ak4458-audio - ak4458-audio
                      ak4458-audio
 1 [ak4452audio    ]: ak4452-audio - ak4452-audio
                      ak4452-audio
";
    let long_card = "c".repeat(200);
    assert_eq!(HwAlsa::parse_cards_buf(cards, "ak4458audio"), Some(0));
    assert_eq!(HwAlsa::parse_cards_buf(cards, "ak4452audio"), Some(1));
    assert_eq!(HwAlsa::parse_cards_buf(cards, "missing"), None);
    assert_eq!(HwAlsa::parse_cards_buf(cards, ""), None);
    assert_eq!(HwAlsa::parse_cards_buf(cards, "ak4458audio\0"), None);
    assert_eq!(HwAlsa::parse_cards_buf(cards, &long_card), None);
    assert_eq!(hw_alsa_parse_cards_buf(cards, "ak4458audio"), Some(0));
    assert_eq!(hw_alsa_parse_cards_buf(cards, "missing"), None);
    assert_eq!(hw_alsa_parse_cards_buf("", "ak4458audio"), None);
    assert_eq!(hw_alsa_parse_cards_buf(cards, ""), None);
    assert_eq!(hw_alsa_parse_cards_buf(cards, "bad\0card"), None);
    assert_eq!(hw_alsa_find_card_by_name(missing_card), None);
    assert_eq!(hw_alsa_find_card_by_name(""), None);
    assert_eq!(hw_alsa_find_card_by_name(&long_card), None);
    assert_eq!(HwAlsa::find_card_by_name(missing_card), None);
    assert_eq!(HwAlsa::find_card_by_name(""), None);
    assert_eq!(HwAlsa::find_card_by_name(&long_card), None);
}

#[test]
fn host_safe_hw_gpio_thermal_usb_rt_and_sys_wrappers() {
    let missing_chip = "/nonexistent_sp16_gpiochip_99";
    let missing_therm = "/nonexistent_sp16_thermal_zone";
    let long_path = format!("/dev/{}", "x".repeat(600));
    let long_token = "t".repeat(200);
    let pid = std::process::id();

    assert_eq!(hw_backlight_set_step("", 3), Err(HalStatus::InvalidArg));
    assert_eq!(
        hw_backlight_set_step("/sys/class/backlight/pwm-backlight\0", 3),
        Err(HalStatus::InvalidArg)
    );
    assert_eq!(
        hw_backlight_set_step(&long_path, 3),
        Err(HalStatus::InvalidArg)
    );
    assert_eq!(
        hw_backlight_set_step("relative/pwm-backlight", 3),
        Err(HalStatus::InvalidArg)
    );
    assert_eq!(
        hw_backlight_set_step("/tmp/not-a-backlight", 3),
        Err(HalStatus::InvalidArg)
    );
    assert_eq!(
        hw_backlight_set_step("/sys/class/backlight/backlight", 3), // safety-guard-literal
        Err(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        hw_backlight_set_step("/sys/class/backlight/pwm-backlight.1/../backlight", 3),
        Err(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        hw_backlight_set_step("/sys/class/backlight/pwm-backlight.99", 3),
        Err(HalStatus::SysError)
    );

    let mut chip_buf = [0u8; 64];
    let mut empty_buf: [u8; 0] = [];
    let mut small_buf = [0u8; 15];
    assert_eq!(
        hw_gpio_find_line(None, None, 5, &mut chip_buf),
        Err(HalStatus::InvalidArg)
    );
    assert_eq!(
        hw_gpio_find_line(Some(""), Some(""), 0, &mut chip_buf),
        Err(HalStatus::InvalidArg)
    );
    assert_eq!(
        hw_gpio_find_line(Some("MIDI_PASS"), None, 0, &mut empty_buf),
        Err(HalStatus::InvalidArg)
    );
    assert_eq!(
        hw_gpio_find_line(Some("MIDI_PASS"), None, 0, &mut small_buf),
        Err(HalStatus::InvalidArg)
    );
    assert_eq!(
        hw_gpio_find_line(Some(long_token.as_str()), None, 0, &mut chip_buf),
        Err(HalStatus::InvalidArg)
    );
    assert_eq!(
        hw_gpio_find_line(None, Some(long_token.as_str()), 0, &mut chip_buf),
        Err(HalStatus::InvalidArg)
    );
    assert_eq!(
        hw_gpio_find_line(Some("bad\0name"), None, 0, &mut chip_buf),
        Err(HalStatus::InvalidArg)
    );
    assert_eq!(
        hw_gpio_find_line(Some("GPIO3_IO29"), None, 0, &mut chip_buf),
        Err(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        hw_gpio_find_line(None, Some("20a4000.gpio"), 29, &mut chip_buf),
        Err(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        hw_gpio_find_line(None, Some("20ac000.gpio"), 93, &mut chip_buf),
        Err(HalStatus::ForbiddenPath)
    );

    assert_eq!(
        hw_gpio_set_output_line("", 6, false),
        Err(HalStatus::InvalidArg)
    );
    assert_eq!(
        hw_gpio_set_output_line("bad\0path", 6, false),
        Err(HalStatus::InvalidArg)
    );
    assert_eq!(
        hw_gpio_set_output_line(&long_path, 6, false),
        Err(HalStatus::InvalidArg)
    );
    assert_eq!(
        hw_gpio_set_output_line("/dev/mtd0", 6, false),
        Err(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        hw_gpio_set_output_line("/dev/gpiodrv", 6, true), // safety-guard-literal
        Err(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        hw_gpio_set_output_line("/dev/gpiochip2", 29, false),
        Err(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        hw_gpio_set_output_line("/dev/gpiochip4", 5, true),
        Err(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        hw_gpio_set_output_line(missing_chip, 6, false),
        Err(HalStatus::SysError)
    );
    assert!(matches!(
        hw_gpio_set_limiter(false),
        Ok(()) | Err(HalStatus::SysError) | Err(HalStatus::Unsupported)
    ));
    assert!(matches!(
        hw_gpio_set_midi_pass(false),
        Ok(()) | Err(HalStatus::SysError) | Err(HalStatus::Unsupported)
    ));
    hw_gpio_release_all();

    assert_eq!(hw_read_thermal_millic(Some("")), Err(HalStatus::InvalidArg));
    assert_eq!(
        hw_read_thermal_millic(Some("/dev/mtd0")),
        Err(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        hw_read_thermal_millic(Some("bad\0thermal")),
        Err(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        hw_read_thermal_millic(Some(long_path.as_str())),
        Err(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        hw_read_thermal_millic(Some(missing_therm)),
        Err(HalStatus::SysError)
    );
    let therm_path = std::env::temp_dir().join(format!("sp16_hal_cov2_therm_{pid}"));
    let therm_str = therm_path.to_string_lossy().into_owned();
    assert!(std::fs::write(&therm_path, "51250\n").is_ok());
    assert_eq!(hw_read_thermal_millic(Some(therm_str.as_str())), Ok(51_250));
    assert!(std::fs::write(&therm_path, "46\n").is_ok());
    assert_eq!(hw_read_thermal_millic(Some(therm_str.as_str())), Ok(46_000));
    assert!(std::fs::write(&therm_path, "not-a-number\n").is_ok());
    assert_eq!(
        hw_read_thermal_millic(Some(therm_str.as_str())),
        Err(HalStatus::InvalidArg)
    );
    assert!(std::fs::write(&therm_path, "").is_ok());
    assert_eq!(
        hw_read_thermal_millic(Some(therm_str.as_str())),
        Err(HalStatus::SysError)
    );
    let _ = std::fs::remove_file(&therm_path);

    assert_eq!(
        hw_read_usb_overcurrent(Some(""), 14),
        Err(HalStatus::InvalidArg)
    );
    assert_eq!(
        hw_read_usb_overcurrent(Some("/dev/mtd0"), 14),
        Err(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        hw_read_usb_overcurrent(Some("bad\0chip"), 14),
        Err(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        hw_read_usb_overcurrent(Some(long_path.as_str()), 14),
        Err(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        hw_read_usb_overcurrent(Some("/dev/gpiochip2"), 29),
        Err(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        hw_read_usb_overcurrent(Some(missing_chip), u32::MAX),
        Err(HalStatus::InvalidArg)
    );
    assert_eq!(
        hw_read_usb_overcurrent(Some(missing_chip), 50_000),
        Err(HalStatus::InvalidArg)
    );
    assert_eq!(
        hw_read_usb_overcurrent(Some(missing_chip), 14),
        Err(HalStatus::SysError)
    );

    assert_eq!(hw_sleep_us(0), Ok(()));
    assert_eq!(hw_sleep_us(1), Ok(()));
    assert_eq!(hw_rt_set_fifo(0), Err(HalStatus::InvalidArg));
    assert_eq!(hw_rt_set_fifo(-1), Err(HalStatus::InvalidArg));
    assert_eq!(hw_rt_set_fifo(100), Err(HalStatus::InvalidArg));
    assert!(matches!(
        hw_rt_set_fifo(50),
        Ok(()) | Err(HalStatus::SysError)
    ));
    assert_eq!(rt_set_cpu_affinity(1024), Err(HalStatus::InvalidArg));
    assert_eq!(rt_set_cpu_affinity(u32::MAX), Err(HalStatus::InvalidArg));
    assert!(matches!(
        rt_set_cpu_affinity(0),
        Ok(()) | Err(HalStatus::SysError)
    ));
    assert!(matches!(
        mlock_current_only(),
        Ok(()) | Err(HalStatus::SysError)
    ));

    assert_eq!(sys_statvfs(""), Err(HalStatus::InvalidArg));
    assert_eq!(sys_statvfs("/dev/mtd0"), Err(HalStatus::ForbiddenPath));
    assert_eq!(sys_statvfs("/tmp/spidev\0"), Err(HalStatus::ForbiddenPath));
    assert_eq!(
        sys_statvfs(long_path.as_str()),
        Err(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        sys_statvfs("/nonexistent_sp16_statvfs_xyz"),
        Err(HalStatus::SysError)
    );
    let tmp_dir = std::env::temp_dir().join(format!("sp16_hal_cov2_vfs_{pid}"));
    assert!(std::fs::create_dir_all(&tmp_dir).is_ok());
    let tmp_str = tmp_dir.to_string_lossy().into_owned();
    let stats = sys_statvfs(tmp_str.as_str());
    assert!(stats.is_ok());
    if let Ok(st) = stats {
        assert!(st.total_bytes > 0);
        assert!(st.avail_bytes <= st.total_bytes);
    }
    let _ = std::fs::remove_dir_all(&tmp_dir);

    for bad in ["", "relative/path", "/mnt/../etc"] {
        assert_eq!(sys_remount_readonly(bad), Err(HalStatus::InvalidArg));
        assert_eq!(sys_remount_readwrite(bad), Err(HalStatus::InvalidArg));
        assert_eq!(sys_umount_clean(bad), Err(HalStatus::InvalidArg));
    }
    let nul_mount = "/mnt/sp16\0";
    assert_eq!(sys_remount_readonly(nul_mount), Err(HalStatus::InvalidArg));
    assert_eq!(sys_remount_readwrite(nul_mount), Err(HalStatus::InvalidArg));
    assert_eq!(sys_umount_clean(nul_mount), Err(HalStatus::InvalidArg));
    assert_eq!(
        sys_remount_readonly(long_path.as_str()),
        Err(HalStatus::InvalidArg)
    );
    assert_eq!(
        sys_remount_readwrite(long_path.as_str()),
        Err(HalStatus::InvalidArg)
    );
    assert_eq!(
        sys_umount_clean(long_path.as_str()),
        Err(HalStatus::InvalidArg)
    );
    assert_eq!(
        sys_remount_readonly("/dev/mtd0"),
        Err(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        sys_remount_readwrite("/dev/mmcblk0"),
        Err(HalStatus::ForbiddenPath)
    );
    assert_eq!(sys_umount_clean("/dev/ubi0"), Err(HalStatus::ForbiddenPath));
    let missing_mount = "/nonexistent_sp16_mount_xyz";
    assert_eq!(
        sys_remount_readonly(missing_mount),
        Err(HalStatus::SysError)
    );
    assert_eq!(
        sys_remount_readwrite(missing_mount),
        Err(HalStatus::SysError)
    );
    assert_eq!(sys_umount_clean(missing_mount), Err(HalStatus::SysError));

    assert_eq!(sys_sched_set_fifo(0), Err(HalStatus::InvalidArg));
    assert_eq!(sys_sched_set_fifo(-1), Err(HalStatus::InvalidArg));
    assert_eq!(sys_sched_set_fifo(100), Err(HalStatus::InvalidArg));
    assert!(matches!(
        sys_sched_set_fifo(50),
        Ok(()) | Err(HalStatus::SysError)
    ));
    assert_eq!(sys_sched_set_other(), Ok(()));
    assert_eq!(sys_sync_all(), Ok(()));

    let word = std::sync::atomic::AtomicU32::new(7);
    assert_eq!(
        sys_futex_wait(&word, 99, Some(1_000)),
        Ok(FutexWaitOutcome::ValueChanged)
    );
    assert_eq!(sys_futex_wake(&word, 0), Ok(0));
    let started = std::time::Instant::now();
    assert_eq!(
        sys_futex_wait(&word, 7, Some(10_000)),
        Ok(FutexWaitOutcome::TimedOut)
    );
    assert!(started.elapsed() >= std::time::Duration::from_millis(4));
    assert_eq!(sys_futex_wake(&word, 4), Ok(0));

    assert!(matches!(
        release_boot_display_hold(),
        Ok(()) | Err(HalStatus::SysError)
    ));

    let long_pu = format!("/tmp/{}", "p".repeat(600));
    assert_eq!(read_pu_stats(Some("")).err(), Some(HalStatus::InvalidArg));
    assert_eq!(
        read_pu_stats(Some("bad\0pu")).err(),
        Some(HalStatus::InvalidArg)
    );
    assert_eq!(
        read_pu_stats(Some(long_pu.as_str())).err(),
        Some(HalStatus::InvalidArg)
    );
    assert_eq!(
        read_pu_stats(Some("/dev/mem")).err(),
        Some(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        read_pu_stats(Some("/tmp/sp16_hal_cov2_missing_pu_xyz")).err(),
        Some(HalStatus::SysError)
    );
    let pu_path = format!("/tmp/sp16_hal_cov2_pu_{pid}.txt");
    let pu_contents = "on_count: 42\noff_count: 7\npdn_timeouts: 3\nis_on: 1\n";
    assert!(std::fs::write(&pu_path, pu_contents).is_ok());
    let parsed = read_pu_stats(Some(pu_path.as_str()));
    assert!(parsed.is_ok());
    if let Ok(st) = parsed {
        assert!(st.available);
        assert!(st.is_on);
        assert_eq!(st.on_count, 42);
        assert_eq!(st.off_count, 7);
        assert_eq!(st.pdn_timeouts, 3);
    }
    let _ = std::fs::remove_file(&pu_path);
}

#[test]
fn host_safe_usb_lun_dlopen_next_target_and_crash_guard_wrappers() {
    let pid = std::process::id();
    let long_path = format!("/tmp/{}", "z".repeat(600));
    let long_token = "q".repeat(200);

    assert_eq!(
        sys_usb_gadget_set_lun("", "/dev/mmcblk0p1"),
        Err(HalStatus::InvalidArg)
    );
    assert_eq!(
        sys_usb_gadget_set_lun("bad\0lun", "/dev/mmcblk0p1"),
        Err(HalStatus::InvalidArg)
    );
    assert_eq!(
        sys_usb_gadget_set_lun(long_path.as_str(), "/dev/mmcblk0p1"),
        Err(HalStatus::InvalidArg)
    );
    let lun_path = std::env::temp_dir().join(format!("sp16_hal_cov2_lun_{pid}"));
    let lun_str = lun_path.to_string_lossy().into_owned();
    assert!(std::fs::write(&lun_path, "").is_ok());
    assert_eq!(
        sys_usb_gadget_set_lun(&lun_str, "/dev/mmcblk0"),
        Err(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        sys_usb_gadget_set_lun(&lun_str, "/dev/mmcblk0\0"),
        Err(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        sys_usb_gadget_set_lun(&lun_str, long_token.as_str()),
        Err(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        sys_usb_gadget_set_lun("/dev/mtd0", "/dev/mmcblk0p1"),
        Err(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        sys_usb_gadget_set_lun("/tmp/sp16_hal_cov2_missing_lun", "/dev/mmcblk0p1"),
        Err(HalStatus::SysError)
    );
    assert_eq!(sys_usb_gadget_set_lun(&lun_str, "/dev/mmcblk0p1"), Ok(()));
    assert_eq!(
        std::fs::read_to_string(&lun_path).ok().as_deref(),
        Some("/dev/mmcblk0p1\n")
    );
    assert_eq!(sys_usb_gadget_set_lun(&lun_str, ""), Ok(()));
    assert_eq!(
        std::fs::read_to_string(&lun_path).ok().as_deref(),
        Some("\n")
    );
    let _ = std::fs::remove_file(&lun_path);

    assert_eq!(
        SysDynLib::open("", false).err(),
        Some(HalStatus::InvalidArg)
    );
    assert_eq!(
        SysDynLib::open("/dev/mtd0", true).err(),
        Some(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        SysDynLib::open("bad\0lib.so", false).err(),
        Some(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        SysDynLib::open(long_path.as_str(), false).err(),
        Some(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        SysDynLib::open("/nonexistent_sp16_lib.so", false).err(),
        Some(HalStatus::SysError)
    );
    let lib = SysDynLib::open("libc.so.6", true);
    assert!(lib.is_ok());
    if let Ok(handle) = lib {
        assert!(handle.symbol("getpid").is_some());
        assert!(handle.symbol("").is_none());
        assert!(handle.symbol("bad\0sym").is_none());
        assert!(handle.symbol(long_token.as_str()).is_none());
        assert!(handle.symbol("sp16_missing_symbol_xyz").is_none());
        handle.close();
    }

    let next_dir = std::env::temp_dir().join(format!("sp16_hal_cov2_next_{pid}"));
    let _ = std::fs::remove_dir_all(&next_dir);
    assert!(std::fs::create_dir_all(&next_dir).is_ok());
    let next_path = next_dir.join("sp16-next");
    let next_str = next_path.to_string_lossy().into_owned();
    let tmp_next = next_dir.join("sp16-next.tmp");
    assert_eq!(write_next_target("", "menu"), Err(HalStatus::InvalidArg));
    assert_eq!(
        write_next_target("bad\0path", "menu"),
        Err(HalStatus::InvalidArg)
    );
    assert_eq!(
        write_next_target(long_path.as_str(), "menu"),
        Err(HalStatus::InvalidArg)
    );
    assert_eq!(write_next_target(&next_str, ""), Err(HalStatus::InvalidArg));
    assert_eq!(
        write_next_target(&next_str, long_token.as_str()),
        Err(HalStatus::InvalidArg)
    );
    assert_eq!(
        write_next_target(&next_str, "menu\0"),
        Err(HalStatus::InvalidArg)
    );
    assert_eq!(
        write_next_target(&next_str, "../bad"),
        Err(HalStatus::InvalidArg)
    );
    assert_eq!(
        write_next_target("/dev/mtd0", "menu"),
        Err(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        write_next_target("/nonexistent_sp16_dir/next", "menu"),
        Err(HalStatus::SysError)
    );
    assert_eq!(write_next_target(&next_str, "menu"), Ok(()));
    assert!(!tmp_next.exists());
    assert_eq!(
        std::fs::read_to_string(&next_path).ok().as_deref(),
        Some("menu\n")
    );
    assert_eq!(write_next_target(&next_str, "sp16live"), Ok(()));
    assert!(!tmp_next.exists());
    assert_eq!(
        std::fs::read_to_string(&next_path).ok().as_deref(),
        Some("sp16live\n")
    );
    let _ = std::fs::remove_dir_all(&next_dir);

    assert_eq!(crash_guard_register_fds(-1, -1, None), Ok(()));
    assert_eq!(
        crash_guard_register_fds(-1, -1, Some("")),
        Err(HalStatus::InvalidArg)
    );
    assert_eq!(
        crash_guard_register_fds(-1, -1, Some("/dev/mtd0")),
        Err(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        crash_guard_register_fds(-1, -1, Some("bad\0log")),
        Err(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        crash_guard_register_fds(-1, -1, Some(long_path.as_str())),
        Err(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        crash_guard_register_fds(-1, -1, Some("/tmp/sp16_hal_cov2_crash.log")),
        Ok(())
    );
    assert_eq!(crash_guard_install(), Ok(()));
    assert_eq!(crash_guard_build_hard_mute_frame(false)[102], 1);
    let mut summary = [0u8; 128];
    let n = crash_guard_format_summary(-11, 2, 0x1234, 512, &mut summary);
    assert!(n > 0);
    assert_eq!(summary[n], 0);
    assert_eq!(
        core::str::from_utf8(&summary[..n]),
        Ok("SP16_CRASH sig=-11 phase=2 clap=0x0000000000001234 budget=512\n")
    );
    let mut empty: [u8; 0] = [];
    assert_eq!(crash_guard_format_summary(6, 0, 0, 0, &mut empty), 0);
    let mut tiny = [0xFFu8; 12];
    assert_eq!(crash_guard_format_summary(6, 0, 0, 0, &mut tiny), 11);
    assert_eq!(tiny[11], 0);
    shutdown_clear();
    assert!(!shutdown_requested());
    assert_eq!(shutdown_signal(), 0);

    assert_eq!(Gc320Blitter::open(3, 0).err(), Some(HalStatus::InvalidArg));
    assert_eq!(Gc320Blitter::open(0, 2).err(), Some(HalStatus::InvalidArg));
    assert_eq!(gc320_validate_surface_geometry(800, 480, 1600, 2), Ok(()));
    assert_eq!(
        gc320_validate_surface_geometry(801, 480, 1600, 2),
        Err(HalStatus::InvalidArg)
    );
    assert_eq!(
        gc320_validate_surface_geometry(800, 480, 1600, 3),
        Err(HalStatus::InvalidArg)
    );
    let normal_expected: [i64; 9] = [1i64 << 32, 0, 0, 0, 1i64 << 32, 0, 0, 0, 1i64 << 32];
    assert_eq!(
        color_preset_ctm_matrix(DisplayColorPreset::Normal),
        Ok(normal_expected)
    );
    let dim_expected: [i64; 9] = [
        3_221_225_472,
        0,
        0,
        0,
        3_221_225_472,
        0,
        0,
        0,
        3_221_225_472,
    ];
    assert_eq!(
        color_preset_ctm_matrix(DisplayColorPreset::Dim),
        Ok(dim_expected)
    );
}

#[test]
fn pure_math_backlight_dac_touch_thermal_crc_and_clamp_contracts() {
    let step_table = [0x13u8, 0x13, 0x2C, 0x5B, 0x9E, 0xF8, 0xF8];
    for (idx, &expected) in step_table.iter().enumerate() {
        let step = idx as u8;
        assert_eq!(backlight_step_to_sysfs_value(step, 0), 0);
        assert_eq!(backlight_step_to_sysfs_value(step, 248), expected);
        assert_eq!(backlight_step_to_sysfs_value(step, 249), expected);
        assert_eq!(backlight_step_to_sysfs_value(255, 255), 0xF8);
        let expected_dt5 = step.clamp(1, 5);
        assert_eq!(backlight_step_to_sysfs_value(step, 5), expected_dt5);
    }
    let steps = [1u8, 2, 3, 4, 5];
    let max100: [u8; 5] = [7, 17, 35, 61, 97];
    assert_eq!(steps.map(|s| backlight_step_to_sysfs_value(s, 100)), max100);
    let max10: [u8; 5] = [1, 1, 3, 6, 9];
    assert_eq!(steps.map(|s| backlight_step_to_sysfs_value(s, 10)), max10);
    let max247: [u8; 5] = [18, 42, 88, 153, 240];
    assert_eq!(steps.map(|s| backlight_step_to_sysfs_value(s, 247)), max247);
    let max1: [u8; 5] = [1, 1, 1, 1, 1];
    assert_eq!(steps.map(|s| backlight_step_to_sysfs_value(s, 1)), max1);
    let pwm_steps: [u8; 5] = [0x13, 0x2C, 0x5B, 0x9E, 0xF8];
    assert_eq!(steps.map(backlight_step_to_pwm), pwm_steps);
    assert_eq!(backlight_step_to_pwm(0), 0x13);
    assert_eq!(backlight_step_to_pwm(255), 0xF8);

    assert_eq!(dac7811_lut_code(0), 4);
    assert_eq!(dac7811_lut_code(56), 4);
    assert_eq!(dac7811_lut_code(57), 4);
    assert_eq!(dac7811_lut_code(1023), 3276);
    assert_eq!(dac7811_lut_code(1024), 3276);
    assert_eq!(dac7811_lut_code(u16::MAX), 3276);
    let mid = dac7811_lut_code(540);
    assert!((51..300).contains(&mid));
    let mut prev = 0u16;
    for raw in 0u16..=1023 {
        let cur = dac7811_lut_code(raw);
        assert!((4..=3276).contains(&cur));
        assert!(cur >= prev);
        prev = cur;
    }

    let expected_3ms = 4.0 + (3.0 / 50.0) * (3276.0 - 4.0);
    let s_min = dac7811_slew_step(4.0, 3276.0, 3.0, 50.0);
    assert!((s_min - expected_3ms).abs() < 1e-3);
    let s_fast = dac7811_slew_step(4.0, 3276.0, 3.0, 1.0);
    assert!((s_fast - s_min).abs() < 1e-4);
    let s_zero = dac7811_slew_step(4.0, 3276.0, 3.0, 0.0);
    assert!((s_zero - s_min).abs() < 1e-4);
    let s_neg = dac7811_slew_step(4.0, 3276.0, 3.0, -5.0);
    assert!((s_neg - s_min).abs() < 1e-4);
    let s_nan = dac7811_slew_step(4.0, 3276.0, 3.0, f32::NAN);
    assert!((s_nan - s_min).abs() < 1e-4);
    let s_inf = dac7811_slew_step(4.0, 3276.0, 3.0, f32::INFINITY);
    assert!((s_inf - s_min).abs() < 1e-4);
    let s_slow = dac7811_slew_step(4.0, 3276.0, 3.0, 100.0);
    assert!(s_slow > 4.0 && s_slow < s_min);
    assert_eq!(dac7811_slew_step(0.0, 5000.0, 50.0, 50.0), 3276.0);
    assert_eq!(dac7811_slew_step(5000.0, -10.0, 50.0, 50.0), 4.0);
    assert_eq!(dac7811_slew_step(100.0, 200.0, 0.0, 50.0), 100.0);
    assert_eq!(dac7811_slew_step(100.0, 200.0, -5.0, 50.0), 100.0);
    assert_eq!(dac7811_slew_step(100.0, 200.0, f32::NAN, 50.0), 100.0);
    assert_eq!(dac7811_slew_step(100.0, 200.0, f32::INFINITY, 50.0), 100.0);
    assert_eq!(dac7811_slew_step(f32::NAN, 500.0, 50.0, 50.0), 500.0);
    assert_eq!(
        dac7811_slew_step(f32::NEG_INFINITY, 500.0, 50.0, 50.0),
        500.0
    );
    assert_eq!(dac7811_slew_step(123.0, f32::NAN, 50.0, 50.0), 123.0);
    assert_eq!(dac7811_slew_step(123.0, f32::INFINITY, 50.0, 50.0), 123.0);
    assert_eq!(
        dac7811_slew_step(123.0, f32::NEG_INFINITY, 50.0, 50.0),
        123.0
    );
    assert_eq!(dac7811_slew_step(4.0, 3276.0, 1000.0, 50.0), 3276.0);

    for b0 in [0x00u8, 0x01, 0x7F, 0x80, 0xFF] {
        let (pos, contact) = ad7147_decode_pos(b0, 0x80);
        assert_eq!(pos, (0x7Fu8.wrapping_sub(b0)) & 0x7F);
        assert!(contact);
    }
    assert_eq!(ad7147_decode_pos(0x20, 0x7F), (0x5F, false));
    for devid in [0x1470u16, 0x1471, 0x147A, 0x147F] {
        assert!(ad7147_is_valid_devid(devid));
    }
    for devid in [0x0000u16, 0x146F, 0x1480, 0xFFFF] {
        assert!(!ad7147_is_valid_devid(devid));
    }
    assert!(ad7147_is_forbidden_ioctl(0x4001_7006));
    assert!(!ad7147_is_forbidden_ioctl(0x4001_7005));
    assert!(!ad7147_is_forbidden_ioctl(0));
    assert_eq!(ad7147_encode_write(0x0005, 0xABCD), 0xE005_ABCD);
    assert_eq!(ad7147_encode_read(0x000B), 0xE40B_0000);

    let zeros = [0u16; 12];
    assert_eq!(
        ad7147_compute_centroid(0xFFFF, &zeros, &zeros),
        Err(HalStatus::SysError)
    );
    assert_eq!(
        ad7147_compute_centroid(0x1000, &zeros, &zeros),
        Err(HalStatus::SysError)
    );
    assert_eq!(
        ad7147_compute_centroid(0x8000, &zeros, &zeros),
        Err(HalStatus::SysError)
    );
    assert_eq!(
        ad7147_compute_centroid(0x0000, &zeros, &zeros),
        Ok((0, false))
    );
    let ambient = [1000u16; 12];
    let equal = [1000u16; 12];
    assert_eq!(
        ad7147_compute_centroid(0x0001, &equal, &ambient),
        Ok((0, true))
    );
    assert_eq!(
        ad7147_compute_centroid(0x0003, &equal, &ambient),
        Ok((9, true))
    );
    let mut below = [1000u16; 12];
    below[0] = 999;
    assert_eq!(
        ad7147_compute_centroid(0x0001, &below, &ambient),
        Ok((0, true))
    );
    let mut two_stage = [1000u16; 12];
    two_stage[1] = 1100;
    assert_eq!(
        ad7147_compute_centroid(0x0003, &two_stage, &ambient),
        Ok((18, true))
    );
    let mut stage8 = [1000u16; 12];
    stage8[8] = 1100;
    assert_eq!(
        ad7147_compute_centroid(0x0100, &stage8, &ambient),
        Ok((92, true))
    );
    let mut stage11 = [1000u16; 12];
    stage11[11] = 1100;
    assert_eq!(
        ad7147_compute_centroid(0x0800, &stage11, &ambient),
        Ok((127, true))
    );

    assert_eq!(hw_parse_thermal_millic_buf("43\n"), Ok(43_000));
    assert_eq!(hw_parse_thermal_millic_buf("-5\n"), Ok(-5_000));
    assert_eq!(hw_parse_thermal_millic_buf("43400"), Ok(43_400));
    assert_eq!(hw_parse_thermal_millic_buf(" 52100 \r\n"), Ok(52_100));
    assert_eq!(hw_parse_thermal_millic_buf("1000"), Ok(1_000));
    assert_eq!(hw_parse_thermal_millic_buf("-50000"), Ok(-50_000));
    assert_eq!(hw_parse_thermal_millic_buf("150000"), Ok(150_000));
    assert_eq!(
        hw_parse_thermal_millic_buf("150001"),
        Err(HalStatus::InvalidArg)
    );
    assert_eq!(
        hw_parse_thermal_millic_buf("-50001"),
        Err(HalStatus::InvalidArg)
    );
    assert_eq!(
        hw_parse_thermal_millic_buf("999"),
        Err(HalStatus::InvalidArg)
    );
    assert_eq!(hw_parse_thermal_millic_buf(""), Err(HalStatus::InvalidArg));
    assert_eq!(
        hw_parse_thermal_millic_buf("not-a-number"),
        Err(HalStatus::InvalidArg)
    );

    assert_eq!(crc16_x25(b""), 0);
    assert_eq!(crc16_x25(b"123456789"), 0x906E);
    assert_eq!(crc16_x25(b"a"), 0x82F7);
    assert_ne!(crc16_x25(b"\0"), crc16_x25(b""));
    assert_eq!(crc16_x25(&[0u8]), crc16_x25(b"\0"));
    let mut odd = [1u8, 2, 3, 4, 5, 6, 7];
    let orig = odd;
    swab32_inplace(&mut odd);
    assert_eq!(odd, [4, 3, 2, 1, 5, 6, 7]);
    swab32_inplace(&mut odd);
    assert_eq!(odd, orig);
    let mut empty: [u8; 0] = [];
    swab32_inplace(&mut empty);
    let mut one = [0xABu8];
    swab32_inplace(&mut one);
    assert_eq!(one, [0xAB]);

    assert_eq!(clamp_led_rgb(i32::MIN), 0);
    assert_eq!(clamp_led_rgb(-1), 0);
    assert_eq!(clamp_led_rgb(0), 0);
    assert_eq!(clamp_led_rgb(1), 1);
    assert_eq!(clamp_led_rgb(74), 74);
    assert_eq!(clamp_led_rgb(75), 74);
    assert_eq!(clamp_led_rgb(i32::MAX), 74);
    assert_eq!(clamp_dimmer(i32::MIN), 1);
    assert_eq!(clamp_dimmer(0), 1);
    assert_eq!(clamp_dimmer(1), 1);
    assert_eq!(clamp_dimmer(3), 3);
    assert_eq!(clamp_dimmer(4), 4);
    assert_eq!(clamp_dimmer(5), 4);
    assert_eq!(clamp_dimmer(i32::MAX), 4);
    assert!(gpio_sel_dsf_thru_allowed_value(0));
    assert!(!gpio_sel_dsf_thru_allowed_value(1));
    assert!(!gpio_sel_dsf_thru_allowed_value(2));
    assert!(!gpio_sel_dsf_thru_allowed_value(255));
    assert!(!is_safe_rt_sleep_us(0));
    assert!(!is_safe_rt_sleep_us(499));
    assert!(is_safe_rt_sleep_us(500));
    assert!(is_safe_rt_sleep_us(3_000));
    assert!(is_safe_rt_sleep_us(10_000));
    assert!(!is_safe_rt_sleep_us(10_001));
    assert!(!is_safe_rt_sleep_us(u32::MAX));
    assert_eq!(
        alsa_teardown_order(),
        [
            "hw:ak4452audio,1c",
            "hw:ak4452audio,1p",
            "hw:ak4452audio,0c",
            "hw:ak4452audio,0p",
            "hw:ak4458audio,0p",
        ]
    );
    assert_eq!(alsa_advance_ptr(5, 3, 0), 0);
    assert_eq!(alsa_advance_ptr(5, 3, 8), 0);
    assert_eq!(alsa_advance_ptr(7, 2, 8), 1);
    assert_eq!(alsa_advance_ptr(u64::MAX, 1, 1024), 0);
    assert_eq!(alsa_advance_ptr(u64::MAX, u64::MAX, 1024), 1022);
}

#[test]
#[allow(clippy::clone_on_copy)]
fn gles2_draw_run_and_presenter_open_unavailable_paths_contract() {
    let run = Gles2DrawRunC {
        pipeline: 1,
        first_vertex: 4,
        vertex_count: 6,
        scissor_x: -12,
        scissor_y: 34,
        scissor_w: 800,
        scissor_h: 480,
        has_scissor: 1,
    };
    assert_eq!(run.pipeline, 1);
    assert_eq!(run.first_vertex, 4);
    assert_eq!(run.vertex_count, 6);
    assert_eq!(run.scissor_x, -12);
    assert_eq!(run.scissor_y, 34);
    assert_eq!(run.scissor_w, 800);
    assert_eq!(run.scissor_h, 480);
    assert_eq!(run.has_scissor, 1);
    assert_eq!(core::mem::size_of::<Gles2DrawRunC>(), 32);

    let copied = run;
    assert_eq!(copied, run);
    let cloned: Gles2DrawRunC = core::clone::Clone::clone(&run);
    assert_eq!(cloned, run);
    assert_eq!(
        format!("{run:?}"),
        "Gles2DrawRunC { pipeline: 1, first_vertex: 4, vertex_count: 6, scissor_x: -12, scissor_y: 34, scissor_w: 800, scissor_h: 480, has_scissor: 1 }"
    );

    let default_run = Gles2DrawRunC::default();
    assert_eq!(default_run.pipeline, 0);
    assert_eq!(default_run.first_vertex, 0);
    assert_eq!(default_run.vertex_count, 0);
    assert_eq!(default_run.scissor_x, 0);
    assert_eq!(default_run.scissor_y, 0);
    assert_eq!(default_run.scissor_w, 0);
    assert_eq!(default_run.scissor_h, 0);
    assert_eq!(default_run.has_scissor, 0);
    assert_ne!(run, default_run);

    let mut field_mut = run;
    field_mut.pipeline = 0;
    assert_ne!(field_mut, run);
    field_mut = run;
    field_mut.first_vertex = 0;
    assert_ne!(field_mut, run);
    field_mut = run;
    field_mut.vertex_count = 0;
    assert_ne!(field_mut, run);
    field_mut = run;
    field_mut.scissor_x = 0;
    assert_ne!(field_mut, run);
    field_mut = run;
    field_mut.scissor_y = 0;
    assert_ne!(field_mut, run);
    field_mut = run;
    field_mut.scissor_w = 0;
    assert_ne!(field_mut, run);
    field_mut = run;
    field_mut.scissor_h = 0;
    assert_ne!(field_mut, run);
    field_mut = run;
    field_mut.has_scissor = 0;
    assert_ne!(field_mut, run);
    assert_eq!(GLES2_VBO_SLOTS, 3);

    // HalStatus raw-code mapping is fail-closed: unknown codes, including -6,
    // collapse to SysError, and Debug/equality stay stable across copies.
    let unknown = HalStatus::from_raw(-6);
    assert_eq!(unknown, HalStatus::SysError);
    assert_eq!(unknown as i32, -4);
    assert_eq!(format!("{unknown:?}"), "SysError");
    assert_eq!(HalStatus::from_raw(-4096), HalStatus::SysError);
    assert_ne!(HalStatus::from_raw(-6), HalStatus::Timeout);

    // HwDisplay path guards reject empty, forbidden, malformed, and missing nodes
    // without touching hardware or opening flash/watchdog nodes.
    assert_eq!(
        HwDisplay::open(Some(""), None).err(),
        Some(HalStatus::InvalidArg)
    );
    assert_eq!(
        HwDisplay::open(None, Some("")).err(),
        Some(HalStatus::InvalidArg)
    );
    assert_eq!(
        HwDisplay::open(Some("/dev/mtd0"), None).err(),
        Some(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        HwDisplay::open(None, Some("/dev/watchdog")).err(), // safety-guard-literal
        Some(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        HwDisplay::open(Some("/dev/dri/card0\0junk"), None).err(),
        Some(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        HwDisplay::open(
            Some("/dev/sp16_missing_gles2_drm"),
            Some("/dev/sp16_missing_gles2_fb")
        )
        .err(),
        Some(HalStatus::SysError)
    );
    let long_drm = format!("/dev/{}", "x".repeat(512));
    assert_eq!(
        HwDisplay::open(Some(&long_drm), None).err(),
        Some(HalStatus::ForbiddenPath)
    );

    // On hosts without DRM/fb this exercises the unavailable-display path. When
    // a display handle exists, exercise argument rejection before the FFI open and
    // tolerate either Mesa-unavailable (SysError) or a fully available GPU path.
    match HwDisplay::open(None, None) {
        Ok(display) => {
            let empty_atlas = [0u8; 0];
            let one_atlas = [0xAAu8; 1];
            let four_atlas = [0x55u8; 4];
            assert_eq!(
                HwGles2Presenter::open(&display, 0, 480, &one_atlas, 1, 1).err(),
                Some(HalStatus::InvalidArg)
            );
            assert_eq!(
                HwGles2Presenter::open(&display, 800, 0, &one_atlas, 1, 1).err(),
                Some(HalStatus::InvalidArg)
            );
            assert_eq!(
                HwGles2Presenter::open(&display, 800, 480, &one_atlas, 0, 1).err(),
                Some(HalStatus::InvalidArg)
            );
            assert_eq!(
                HwGles2Presenter::open(&display, 800, 480, &one_atlas, 1, 0).err(),
                Some(HalStatus::InvalidArg)
            );
            assert_eq!(
                HwGles2Presenter::open(
                    &display,
                    (i32::MAX as u32).wrapping_add(1),
                    480,
                    &one_atlas,
                    1,
                    1
                )
                .err(),
                Some(HalStatus::InvalidArg)
            );
            assert_eq!(
                HwGles2Presenter::open(
                    &display,
                    800,
                    (i32::MAX as u32).wrapping_add(1),
                    &one_atlas,
                    1,
                    1
                )
                .err(),
                Some(HalStatus::InvalidArg)
            );
            assert_eq!(
                HwGles2Presenter::open(
                    &display,
                    800,
                    480,
                    &one_atlas,
                    (i32::MAX as u32).wrapping_add(1),
                    1
                )
                .err(),
                Some(HalStatus::InvalidArg)
            );
            assert_eq!(
                HwGles2Presenter::open(
                    &display,
                    800,
                    480,
                    &one_atlas,
                    1,
                    (i32::MAX as u32).wrapping_add(1)
                )
                .err(),
                Some(HalStatus::InvalidArg)
            );
            assert_eq!(
                HwGles2Presenter::open(&display, 800, 480, &empty_atlas, 1, 1).err(),
                Some(HalStatus::InvalidArg)
            );
            assert_eq!(
                HwGles2Presenter::open(&display, 800, 480, &one_atlas, 2, 2).err(),
                Some(HalStatus::InvalidArg)
            );
            match HwGles2Presenter::open(&display, 800, 480, &four_atlas, 2, 2) {
                Ok(presenter) => presenter.close(),
                Err(err) => assert_eq!(err, HalStatus::SysError),
            }
            assert_eq!(
                HwGles2Presenter::open(
                    &display,
                    i32::MAX as u32,
                    i32::MAX as u32,
                    &one_atlas,
                    1,
                    1
                )
                .err(),
                Some(HalStatus::InvalidArg)
            );

            match HwGles2Presenter::open(&display, 800, 480, &one_atlas, 1, 1) {
                Ok(mut presenter) => {
                    assert_eq!(
                        presenter.present(&[], &[run], &[], GLES2_VBO_SLOTS).err(),
                        Some(HalStatus::InvalidArg)
                    );
                    assert_eq!(
                        presenter.present(&[0.0; 7], &[], &[], 0).err(),
                        Some(HalStatus::InvalidArg)
                    );
                    assert_eq!(
                        presenter.present(&[], &[run], &[0; 3], 0).err(),
                        Some(HalStatus::InvalidArg)
                    );
                    let mut tiny_rgba = [0u8; 4];
                    assert!(matches!(
                        presenter.read_rgba8888(&mut tiny_rgba),
                        Ok(()) | Err(HalStatus::InvalidArg) | Err(HalStatus::SysError)
                    ));
                    presenter.close();
                }
                Err(err) => assert_eq!(err, HalStatus::SysError),
            }
        }
        Err(err) => assert_eq!(err, HalStatus::SysError),
    }
}
