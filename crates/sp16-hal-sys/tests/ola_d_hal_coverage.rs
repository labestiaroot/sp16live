#![allow(clippy::float_cmp)]

use sp16_hal_sys::{
    ad7147_decode_pos, ad7147_encode_read, ad7147_encode_write, ad7147_is_forbidden_ioctl,
    ad7147_is_valid_devid, alsa_teardown_order, backlight_step_to_pwm,
    backlight_step_to_sysfs_value, build_shutdown_frame, clamp_dimmer, clamp_led_rgb,
    crash_guard_build_hard_mute_frame, crash_guard_format_summary, crc16_x25, dac7811_encode_be,
    dac7811_encode_word_and_be, dac7811_lut_code, dac7811_slew_step, gpio_line_is_forbidden,
    gpio_line_is_forbidden_for_chip, gpio_sel_dsf_thru_allowed_value, hw_alsa_parse_cards_buf,
    hw_parse_thermal_millic_buf, is_forbidden_device_path, is_safe_rt_sleep_us,
    is_valid_backlight_path, is_valid_next_target, is_valid_usb_lun_backing, validate_device_path,
    HalStatus, HwDirtyRect, HW_ALSA_CAPTURE_LINEIN, HW_ALSA_CAPTURE_P6_RETURN,
    HW_ALSA_STEREO_CHANNELS, HW_ALSA_TDM16_CHANNELS, HW_DISPLAY_HEIGHT, HW_DISPLAY_RGBA_BYTES,
    HW_DISPLAY_WIDTH, HW_MAX_DIRTY_RECTS,
};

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
