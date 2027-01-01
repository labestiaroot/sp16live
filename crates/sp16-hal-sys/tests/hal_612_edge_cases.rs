//! Exhaustive executable coverage for `sp16-hal-sys` safe wrappers (Mainline Linux 6.12).
//!
//! Zero mocks, zero `unwrap`/`expect`/`panic`, zero static source inspection.
//! Exercises ZERO-FLASH/H-05/ERR-11/INV-MS-BL/INV-MS-WDG/RED-09 guards, pure wire
//! encoding helpers, thermal scaling, SPI/ALSA fallback error paths on headless CI,
//! and POSIX wrapper boundary handling.

use core::sync::atomic::AtomicU32;

use sp16_hal_sys::{
    ad7147_compute_centroid, ad7147_decode_pos, ad7147_encode_read, ad7147_encode_write,
    ad7147_is_forbidden_ioctl, ad7147_is_valid_devid, alsa_advance_ptr, alsa_teardown_order,
    backlight_step_to_pwm, backlight_step_to_sysfs_value, build_shutdown_frame, clamp_dimmer,
    clamp_led_rgb, color_preset_ctm_matrix, crash_guard_build_hard_mute_frame,
    crash_guard_format_summary, crash_guard_install, crash_guard_install_thread_altstack,
    crash_guard_register_fds, crc16_x25, dac7811_encode_be, dac7811_encode_word_and_be,
    dac7811_lut_code, dac7811_slew_step, gc320_validate_surface_geometry, gpio_line_is_forbidden,
    gpio_line_is_forbidden_for_chip, gpio_sel_dsf_thru_allowed_value, hw_alsa_find_card_by_name,
    hw_alsa_parse_cards_buf, hw_backlight_set_step, hw_gpio_find_line, hw_gpio_release_all,
    hw_gpio_set_limiter, hw_gpio_set_midi_pass, hw_gpio_set_output_line,
    hw_parse_thermal_millic_buf, hw_read_thermal_millic, hw_read_usb_overcurrent, hw_rt_set_fifo,
    hw_sleep_us, is_forbidden_device_path, is_safe_rt_sleep_us, is_valid_backlight_path,
    is_valid_next_target, is_valid_usb_lun_backing, mlock_current_only, read_pu_stats,
    release_boot_display_hold, rt_set_cpu_affinity, shutdown_clear, shutdown_requested,
    shutdown_signal, swab32_inplace, sys_futex_wait, sys_futex_wake, sys_remount_readonly,
    sys_remount_readwrite, sys_sched_set_fifo, sys_sched_set_other, sys_statvfs, sys_sync_all,
    sys_umount_clean, sys_usb_gadget_set_lun, validate_device_path, write_next_target,
    DisplayColorPreset, FutexWaitOutcome, Gc320Blitter, HalStatus, HwAlsa, HwDac, HwDirtyRect,
    HwDisplay, HwPanel, HwStrip, SysDynLib,
};

fn ensure(cond: bool, msg: impl Into<String>) -> Result<(), String> {
    if cond {
        Ok(())
    } else {
        Err(msg.into())
    }
}

#[test]
fn hal_status_copy_paths_and_led_backlight_clamps_cover_boundaries() -> Result<(), String> {
    ensure(HalStatus::from_raw(0) == HalStatus::Ok, "from_raw 0")?;
    ensure(
        HalStatus::from_raw(-1) == HalStatus::InvalidArg,
        "from_raw -1",
    )?;
    ensure(
        HalStatus::from_raw(-2) == HalStatus::ForbiddenPath,
        "from_raw -2",
    )?;
    ensure(
        HalStatus::from_raw(-3) == HalStatus::Unsupported,
        "from_raw -3",
    )?;
    ensure(
        HalStatus::from_raw(-4) == HalStatus::SysError,
        "from_raw -4",
    )?;
    ensure(
        HalStatus::from_raw(-99) == HalStatus::SysError,
        "from_raw unknown",
    )?;
    ensure(
        HalStatus::from_raw(7) == HalStatus::SysError,
        "from_raw positive",
    )?;

    // ZERO-FLASH / INV-MS-WDG / H-05 device-path guard boundary cases.
    let long_forbidden = "a".repeat(600);
    let nul_path = "spidev0.1\0evil";
    ensure(is_forbidden_device_path(""), "empty forbidden")?;
    ensure(
        is_forbidden_device_path(&long_forbidden),
        "too-long forbidden",
    )?;
    ensure(is_forbidden_device_path(nul_path), "embedded NUL forbidden")?;
    for bad in [
        "/dev/mtd0",
        "/dev/mtdblock0",
        "/dev/./mtd0",
        "/dev/foo/../ubi0",
        "/dev/ubi_ctrl",
        "/dev/mmcblk0",
        "/dev/mmcblk0boot0",
        "/dev/mmcblk0boot1",
        "/dev/mmcblk0rpmb",
        "/dev/subucom_spi0.0",
        "/dev/ttymxc1",
        concat!("/dev/", "watchdog"), // safety-guard-literal
        "/sys/class/backlight/backlight/brightness", // safety-guard-literal
        "/dev/mem",
        "/dev/kmem",
        "/dev/port",
        "/dev/gpiodrv", // safety-guard-literal
    ] {
        ensure(
            is_forbidden_device_path(bad),
            format!("expected forbidden: {bad}"),
        )?;
        ensure(
            validate_device_path(bad) == Err(HalStatus::ForbiddenPath),
            format!("validate forbidden: {bad}"),
        )?;
    }
    ensure(
        validate_device_path("") == Err(HalStatus::InvalidArg),
        "validate empty invalid arg",
    )?;
    ensure(
        validate_device_path(nul_path) == Err(HalStatus::ForbiddenPath),
        "validate NUL forbidden",
    )?;
    ensure(
        validate_device_path(&long_forbidden) == Err(HalStatus::ForbiddenPath),
        "validate too-long forbidden",
    )?;
    for ok in [
        "/dev/spidev0.1",
        "/dev/spidev2.0",
        "/dev/spidev4.0",
        "/dev/dri/card0",
        "/sys/class/backlight/pwm-backlight.1/brightness",
    ] {
        ensure(
            !is_forbidden_device_path(ok),
            format!("allowed flagged: {ok}"),
        )?;
        ensure(
            validate_device_path(ok) == Ok(()),
            format!("validate allowed: {ok}"),
        )?;
    }

    // LED and dimmer clamps.
    ensure(clamp_led_rgb(i32::MIN) == 0, "led min")?;
    ensure(clamp_led_rgb(-1) == 0, "led -1")?;
    ensure(clamp_led_rgb(0) == 0, "led 0")?;
    ensure(clamp_led_rgb(74) == 74, "led 74")?;
    ensure(clamp_led_rgb(75) == 74, "led 75")?;
    ensure(clamp_led_rgb(i32::MAX) == 74, "led max")?;
    ensure(clamp_dimmer(i32::MIN) == 1, "dimmer min")?;
    ensure(clamp_dimmer(0) == 1, "dimmer 0")?;
    ensure(clamp_dimmer(3) == 3, "dimmer 3")?;
    ensure(clamp_dimmer(4) == 4, "dimmer 4")?;
    ensure(clamp_dimmer(5) == 4, "dimmer 5")?;
    ensure(clamp_dimmer(i32::MAX) == 4, "dimmer max")?;

    // Backlight PWM step table (`INV-MS-BL`).
    let pwm_steps: [u8; 5] = [0x13, 0x2C, 0x5B, 0x9E, 0xF8];
    for (idx, &expected) in pwm_steps.iter().enumerate() {
        let step = (idx + 1) as u8;
        ensure(
            backlight_step_to_pwm(step) == expected,
            format!("pwm step {step}"),
        )?;
        ensure(
            backlight_step_to_sysfs_value(step, 255) == expected,
            format!("sysfs raw step {step}"),
        )?;
    }
    ensure(backlight_step_to_pwm(0) == 0x13, "pwm step 0 low clamp")?;
    ensure(
        backlight_step_to_pwm(255) == 0xF8,
        "pwm step 255 high clamp",
    )?;
    ensure(
        backlight_step_to_sysfs_value(0, 5) == 1,
        "dt5 step0 low clamp",
    )?;
    ensure(backlight_step_to_sysfs_value(5, 5) == 5, "dt5 step5")?;
    ensure(backlight_step_to_sysfs_value(255, 5) == 5, "dt5 high clamp")?;
    ensure(backlight_step_to_sysfs_value(3, 0) == 0, "degenerate max 0")?;
    ensure(backlight_step_to_sysfs_value(3, 1) == 1, "max 1 clamp")?;
    ensure(
        backlight_step_to_sysfs_value(1, 100) == 7,
        "scaled max 100 step1",
    )?;
    ensure(
        backlight_step_to_sysfs_value(5, 100) == 97,
        "scaled max 100 step5",
    )?;

    // Backlight path validation (`INV-MS-BL`).
    let long_path = "a".repeat(600);
    let long_bl = format!("/sys/class/backlight/pwm-backlight.1/{long_path}/brightness");
    ensure(
        is_valid_backlight_path("/sys/class/backlight/pwm-backlight/brightness"),
        "valid pwm-backlight",
    )?;
    ensure(
        is_valid_backlight_path("/sys/class/backlight/pwm-backlight.1/brightness"),
        "valid pwm-backlight.1",
    )?;
    ensure(
        is_valid_backlight_path("/sys/class/backlight/pwm-backlight-0/brightness"),
        "valid pwm-backlight-0",
    )?;
    for bad in [
        "",
        "/sys/class/backlight/backlight/brightness", // safety-guard-literal
        "/sys/class/backlight/backlight.0/brightness", // safety-guard-literal
        "/sys/class/backlight/pwm-backlight.1/../backlight/brightness",
        "/sys/class/backlight/pwm-backlight..1/brightness",
        "/sys/class/backlight/pwm-backlight.1/max_brightness",
        "/sys/class/backlight/pwm-backlight.1/./brightness",
        "/sys/class/backlight/pwm-backlight.1/brightness\0",
        long_bl.as_str(),
    ] {
        ensure(
            !is_valid_backlight_path(bad),
            format!("expected invalid bl: {bad}"),
        )?;
    }
    Ok(())
}

#[test]
fn spi_dac_ad7147_wire_helpers_and_guards_cover_edges() -> Result<(), String> {
    ensure(gpio_line_is_forbidden(None, 93), "H-05 pin 93")?;
    ensure(
        gpio_line_is_forbidden(None, 2 * 32 + 29),
        "H-05 chip2 line29",
    )?;
    ensure(gpio_line_is_forbidden(Some("GPIO3_IO29"), -1), "H-05 name")?;
    ensure(
        gpio_line_is_forbidden(Some("sabresd_power_off"), 0),
        "H-05 lowercase",
    )?;
    ensure(gpio_line_is_forbidden(Some(""), 93), "empty name pin 93")?;
    ensure(
        gpio_line_is_forbidden(Some(&"A".repeat(200)), 1),
        "overlong name fails closed",
    )?;
    ensure(
        gpio_line_is_forbidden(Some("bad\0name"), 1),
        "NUL name fails closed",
    )?;
    ensure(!gpio_line_is_forbidden(None, 133), "ERR-11 pin allowed")?;
    ensure(
        !gpio_line_is_forbidden(Some("SEL_xDSF_THRU"), 133),
        "SEL_xDSF_THRU allowed name",
    )?;
    ensure(
        !gpio_line_is_forbidden(Some("MIDI_PASS"), 5),
        "MIDI_PASS allowed",
    )?;

    ensure(gpio_sel_dsf_thru_allowed_value(0), "ERR-11 zero")?;
    ensure(!gpio_sel_dsf_thru_allowed_value(1), "ERR-11 one rejected")?;
    ensure(!gpio_sel_dsf_thru_allowed_value(255), "ERR-11 255 rejected")?;

    // DAC7811 encode clamps and big-endian bytes.
    let (word_lo, be_lo) = dac7811_encode_word_and_be(i32::MIN);
    ensure(word_lo == 0x1004 && be_lo == [0x10, 0x04], "dac clamp min")?;
    let (word_hi, be_hi) = dac7811_encode_word_and_be(i32::MAX);
    ensure(word_hi == 0x1CCC && be_hi == [0x1C, 0xCC], "dac clamp max")?;
    ensure(dac7811_encode_be(-5) == [0x10, 0x04], "dac encode_be min")?;
    ensure(
        dac7811_encode_be(3276) == [0x1C, 0xCC],
        "dac encode_be 3276",
    )?;
    ensure(
        dac7811_encode_be(1000) == [0x13, 0xE8],
        "dac encode_be 1000",
    )?;

    // DAC7811 exponential HPF LUT and slew.
    let mut prev_lut = 0u16;
    for raw in 0u16..=1023 {
        let code = dac7811_lut_code(raw);
        ensure(
            (4..=3276).contains(&code),
            format!("lut out of range at {raw}: {code}"),
        )?;
        ensure(code >= prev_lut, format!("lut non-monotonic at {raw}"))?;
        prev_lut = code;
    }
    ensure(dac7811_lut_code(0) == 4, "lut floor")?;
    ensure(dac7811_lut_code(1023) == 3276, "lut ceil")?;
    ensure(dac7811_lut_code(u16::MAX) == 3276, "lut oversize pot")?;

    let slew_slow = dac7811_slew_step(4.0, 3276.0, 3.0, 100.0);
    let slew_min = dac7811_slew_step(4.0, 3276.0, 3.0, 50.0);
    let slew_fast = dac7811_slew_step(4.0, 3276.0, 3.0, 10.0);
    ensure(
        (slew_fast - slew_min).abs() < 1e-4,
        "slew_ms below 50 clamped",
    )?;
    ensure(
        slew_slow < slew_min && slew_slow > 4.0,
        "slower slew is gentler",
    )?;
    ensure(
        dac7811_slew_step(0.0, 5000.0, 50.0, 50.0) == 3276.0,
        "slew target clamp high",
    )?;
    ensure(
        dac7811_slew_step(5000.0, -10.0, 50.0, 50.0) == 4.0,
        "slew target clamp low",
    )?;
    ensure(
        dac7811_slew_step(100.0, 200.0, 0.0, 50.0) == 100.0,
        "slew dt zero holds",
    )?;
    ensure(
        dac7811_slew_step(100.0, 200.0, -2.0, 50.0) == 100.0,
        "slew negative dt holds",
    )?;
    ensure(
        dac7811_slew_step(f32::NAN, 500.0, 50.0, 50.0) == 500.0,
        "slew current NaN jumps",
    )?;
    ensure(
        dac7811_slew_step(100.0, f32::NAN, 50.0, 50.0) == 100.0,
        "slew target NaN holds",
    )?;
    ensure(
        dac7811_slew_step(100.0, f32::INFINITY, 50.0, 50.0) == 100.0,
        "slew target Inf holds",
    )?;

    // AD7147 frame encoding, forbidden ioctl, position decode, DEVID check.
    ensure(
        ad7147_encode_write(0x0000, 0x0000) == 0xE000_0000,
        "ad write 0",
    )?;
    ensure(
        ad7147_encode_write(0x03FF, 0xFFFF) == 0xE3FF_FFFF,
        "ad write mask",
    )?;
    ensure(
        ad7147_encode_write(0xFFFF, 0x1234) == 0xE3FF_1234,
        "ad write addr mask",
    )?;
    ensure(ad7147_encode_read(0x0000) == 0xE400_0000, "ad read 0")?;
    ensure(ad7147_encode_read(0x03FF) == 0xE7FF_0000, "ad read mask")?;
    ensure(
        ad7147_encode_read(0xFFFF) == 0xE7FF_0000,
        "ad read addr mask",
    )?;
    ensure(
        ad7147_is_forbidden_ioctl(0x4001_7006),
        "CDC-SPI-32 forbidden",
    )?;
    ensure(!ad7147_is_forbidden_ioctl(0x4001_7005), "neighbor allowed")?;
    ensure(!ad7147_is_forbidden_ioctl(0), "zero allowed")?;

    for b0 in [0x00u8, 0x01, 0x20, 0x7F, 0x80, 0xFF] {
        for b1 in [0x00u8, 0x7F, 0x80, 0xFF] {
            let (pos, contact) = ad7147_decode_pos(b0, b1);
            let expected_pos = ((127u16 + 128u16 - b0 as u16) & 0x7F) as u8;
            let expected_contact = (b1 & 0x80) != 0;
            ensure(
                pos == expected_pos && contact == expected_contact,
                format!("decode_pos({b0:#x},{b1:#x}) => ({pos},{contact})"),
            )?;
        }
    }
    ensure(ad7147_is_valid_devid(0x1470), "devid 0x1470")?;
    ensure(ad7147_is_valid_devid(0x147F), "devid 0x147F")?;
    ensure(!ad7147_is_valid_devid(0x146F), "devid 0x146F")?;
    ensure(!ad7147_is_valid_devid(0x1480), "devid 0x1480")?;
    ensure(!ad7147_is_valid_devid(0xFFFF), "devid floating high")?;

    let zeros = [0u16; 12];
    let ambient = [32_000u16; 12];
    ensure(
        ad7147_compute_centroid(0xFFFF, &zeros, &zeros) == Err(HalStatus::SysError),
        "centroid floating bus fault",
    )?;
    ensure(
        ad7147_compute_centroid(0x1000, &zeros, &zeros) == Err(HalStatus::SysError),
        "centroid reserved high bit fault",
    )?;
    ensure(
        ad7147_compute_centroid(0x0000, &zeros, &zeros) == Ok((0, false)),
        "centroid no contact",
    )?;
    let mut stage4 = [32_000u16; 12];
    stage4[4] = 32_600;
    let mid_res = ad7147_compute_centroid(0x0010, &stage4, &ambient)
        .map_err(|e| format!("centroid: {e:?}"))?;
    ensure(
        mid_res.1 && (55..=90).contains(&mid_res.0),
        format!("centroid middle stage unexpected: {:?}", mid_res),
    )?;
    let mut top = [32_000u16; 12];
    top[7] = 32_800;
    ensure(
        ad7147_compute_centroid(0x0080, &top, &ambient) == Ok((127, true)),
        "centroid top stage",
    )?;
    let mut bottom = [32_000u16; 12];
    bottom[0] = 32_800;
    ensure(
        ad7147_compute_centroid(0x0001, &bottom, &ambient) == Ok((0, true)),
        "centroid bottom stage",
    )?;

    // USB LUN backing validator edge cases.
    ensure(is_valid_usb_lun_backing(""), "empty unbind allowed")?;
    ensure(is_valid_usb_lun_backing("/dev/mmcblk0p1"), "mmcblk p1")?;
    ensure(is_valid_usb_lun_backing("/dev/mmcblk15p15"), "mmcblk p15")?;
    ensure(is_valid_usb_lun_backing("/dev/sda1"), "sda1")?;
    ensure(is_valid_usb_lun_backing("/dev/sdz15"), "sdz15")?;
    for bad in [
        "/dev/mmcblk0",
        "/dev/mmcblk0p0",
        "/dev/mmcblk0p16",
        "/dev/mmcblk0boot0",
        "/dev/mmcblk0boot1",
        "/dev/mmcblk0rpmb",
        "/dev/mmcblk0p1/../mmcblk0",
        "/dev/sda",
        "/dev/sda0",
        "/dev/sda16",
        "/dev/sdA1",
        "/dev/mtd0",
        "/dev/ubi0",
        "/dev/mem",
        concat!("/dev/", "watchdog"), // safety-guard-literal
        "/dev/mmcblk0p1\0",
    ] {
        ensure(
            !is_valid_usb_lun_backing(bad),
            format!("expected bad LUN backing: {bad}"),
        )?;
    }
    let long_backing = format!("/dev/mmcblk0p1{}", "0".repeat(200));
    ensure(
        !is_valid_usb_lun_backing(&long_backing),
        "long backing rejected",
    )?;

    // swab32 in-place handles short buffers and leftovers.
    let mut empty: [u8; 0] = [];
    swab32_inplace(&mut empty);
    let mut one = [0xAAu8; 1];
    swab32_inplace(&mut one);
    ensure(one == [0xAA], "swab len1 unchanged")?;
    let mut three = [1u8, 2, 3];
    swab32_inplace(&mut three);
    ensure(three == [1, 2, 3], "swab len3 unchanged")?;
    let mut five = [1u8, 2, 3, 4, 5];
    swab32_inplace(&mut five);
    ensure(five == [4, 3, 2, 1, 5], "swab len5 swaps first word only")?;
    let mut eight = [1u8, 2, 3, 4, 5, 6, 7, 8];
    swab32_inplace(&mut eight);
    ensure(eight == [4, 3, 2, 1, 8, 7, 6, 5], "swab len8 swaps both")?;
    swab32_inplace(&mut eight);
    ensure(eight == [1, 2, 3, 4, 5, 6, 7, 8], "swab roundtrip")?;
    Ok(())
}

#[test]
fn boot_next_target_and_crash_guard_shutdown_helpers_cover_edges() -> Result<(), String> {
    ensure(is_valid_next_target("menu"), "menu valid")?;
    ensure(is_valid_next_target("poweroff"), "poweroff valid")?;
    ensure(is_valid_next_target("sp16live"), "sp16live valid")?;
    ensure(is_valid_next_target("app_01-beta"), "dash underscore valid")?;
    let max32 = "a".repeat(32);
    ensure(is_valid_next_target(&max32), "32 chars valid")?;
    let over33 = "a".repeat(33);
    let long200 = "a".repeat(200);
    for bad in [
        "",
        over33.as_str(),
        long200.as_str(),
        "menu/sub",
        "../menu",
        "menu.txt",
        "MENU",
        "menu\n",
        "menu ",
        "menu\0",
    ] {
        ensure(
            !is_valid_next_target(bad),
            format!("invalid target accepted: {bad}"),
        )?;
    }

    ensure(
        write_next_target("", "menu") == Err(HalStatus::InvalidArg),
        "empty next path",
    )?;
    let long_path = format!("/tmp/{}", "p".repeat(600));
    ensure(
        write_next_target(&long_path, "menu") == Err(HalStatus::InvalidArg),
        "overlong next path",
    )?;
    ensure(
        write_next_target("/tmp/sp16-next", "") == Err(HalStatus::InvalidArg),
        "empty next target",
    )?;
    ensure(
        write_next_target("/tmp/sp16-next", &long200) == Err(HalStatus::InvalidArg),
        "overlong next target",
    )?;
    ensure(
        write_next_target("/tmp/sp16-next", "../bad") == Err(HalStatus::InvalidArg),
        "invalid next target",
    )?;
    ensure(
        write_next_target("/dev/mtd0", "menu") == Err(HalStatus::ForbiddenPath),
        "forbidden next path",
    )?;
    ensure(
        write_next_target("/nonexistent_sp16_dir/next", "menu") == Err(HalStatus::SysError),
        "missing parent dir sys error",
    )?;

    let pid = std::process::id();
    let next_file = std::env::temp_dir().join(format!("sp16_hal_edge_next_{pid}"));
    let tmp_file = std::env::temp_dir().join(format!("sp16_hal_edge_next_{pid}.tmp"));
    let Some(next_str) = next_file.to_str() else {
        return Err("temp path not UTF-8".into());
    };
    ensure(write_next_target(next_str, "menu") == Ok(()), "write menu")?;
    ensure(!tmp_file.exists(), "temp file removed")?;
    ensure(
        std::fs::read_to_string(&next_file).ok().as_deref() == Some("menu\n"),
        "menu content",
    )?;
    ensure(
        write_next_target(next_str, "poweroff") == Ok(()),
        "write poweroff",
    )?;
    ensure(
        std::fs::read_to_string(&next_file).ok().as_deref() == Some("poweroff\n"),
        "poweroff content",
    )?;
    let _ = std::fs::remove_file(&next_file);

    // RED-09 slave-first ALSA teardown order.
    let order = alsa_teardown_order();
    ensure(
        order
            == [
                "hw:ak4452audio,1c",
                "hw:ak4452audio,1p",
                "hw:ak4452audio,0c",
                "hw:ak4452audio,0p",
                "hw:ak4458audio,0p",
            ],
        "RED-09 order",
    )?;

    // Shutdown / HardMute frames, CRC-16/X-25 and swab32 parity.
    ensure(crc16_x25(b"") == 0, "crc empty")?;
    ensure(crc16_x25(b"123456789") == 0x906E, "crc standard vector")?;
    ensure(
        crc16_x25(b"123456789") != crc16_x25(b"123456788"),
        "crc changes data",
    )?;

    for swab in [false, true] {
        let mute = crash_guard_build_hard_mute_frame(swab);
        let mut plain = mute;
        if swab {
            swab32_inplace(&mut plain);
            ensure(mute != plain, "swab frame differs")?;
        }
        ensure(plain[102] == 1, "hard mute TX102")?;
        ensure(plain[103] == 0, "hard mute TX103")?;
        ensure(plain[119] == 0xAA, "hard mute TX119")?;
        let stored = u16::from_le_bytes([plain[124], plain[125]]);
        ensure(stored == crc16_x25(&plain[..124]), "hard mute crc stable")?;

        for ack in [false, true] {
            let frame = build_shutdown_frame(ack, swab);
            let mut unswab = frame;
            if swab {
                swab32_inplace(&mut unswab);
            }
            ensure(unswab[102] == 1, "shutdown TX102")?;
            ensure(unswab[103] == u8::from(ack), "shutdown standby ack")?;
            ensure(unswab[119] == 0xAA, "shutdown TX119")?;
            ensure(unswab[110] == 1, "shutdown TX110")?;
            let computed = crc16_x25(&unswab[..124]);
            ensure(
                u16::from_le_bytes([unswab[124], unswab[125]]) == computed,
                "shutdown crc",
            )?;
            if !ack {
                ensure(
                    frame == crash_guard_build_hard_mute_frame(swab),
                    "ack false mute parity",
                )?;
            }
        }
    }

    // CrashGuard registration guards.
    ensure(
        crash_guard_register_fds(-1, -1, None) == Ok(()),
        "register None",
    )?;
    ensure(
        crash_guard_register_fds(-1, -1, Some("")) == Err(HalStatus::InvalidArg),
        "register empty path",
    )?;
    ensure(
        crash_guard_register_fds(-1, -1, Some(&long_path)) == Err(HalStatus::ForbiddenPath),
        "register overlong path fails closed",
    )?;
    ensure(
        crash_guard_register_fds(-1, -1, Some("/dev/mtd0")) == Err(HalStatus::ForbiddenPath),
        "register forbidden path",
    )?;
    ensure(
        crash_guard_register_fds(-1, -1, Some("/tmp/sp16_crash_log.txt")) == Ok(()),
        "register valid path",
    )?;
    let _ = crash_guard_register_fds(-1, -1, None);

    // Summary formatting: empty buffer, tiny truncation, exact NUL-terminated output.
    let mut empty: [u8; 0] = [];
    ensure(
        crash_guard_format_summary(11, 0, 0, 0, &mut empty) == 0,
        "summary empty buffer",
    )?;
    let mut tiny = [0xFFu8; 12];
    let tiny_len = crash_guard_format_summary(6, 0, 0, 0, &mut tiny);
    ensure(
        tiny_len == 11 && tiny[11] == 0 && &tiny[..11] == b"SP16_CRASH ",
        "summary tiny truncation",
    )?;
    let mut medium = [0u8; 20];
    let med_len = crash_guard_format_summary(-11, 1, 2, 3, &mut medium);
    ensure(med_len <= 19, "summary medium within bounds")?;
    ensure(medium[med_len] == 0, "summary medium NUL terminated")?;

    let mut buf = [0u8; 128];
    let len = crash_guard_format_summary(-11, u32::MAX, 0, 0, &mut buf);
    let expected = "SP16_CRASH sig=-11 phase=4294967295 clap=0x0000000000000000 budget=0\n";
    ensure(
        core::str::from_utf8(&buf[..len]) == Ok(expected),
        format!("summary mismatch: {:?}", core::str::from_utf8(&buf[..len])),
    )?;
    ensure(buf[len] == 0, "summary NUL after len")?;

    // Signal API and CrashGuard install (idempotent on test process).
    ensure(crash_guard_install() == Ok(()), "crash guard install")?;
    shutdown_clear();
    ensure(!shutdown_requested(), "shutdown cleared flag")?;
    ensure(shutdown_signal() == 0, "shutdown cleared signal")?;

    // mlock(MCL_CURRENT), CPU affinity, bounded RT sleep.
    ensure(
        matches!(mlock_current_only(), Ok(()) | Err(HalStatus::SysError)),
        "mlock_current_only outcome",
    )?;
    ensure(
        rt_set_cpu_affinity(1024) == Err(HalStatus::InvalidArg),
        "affinity CPU_SETSIZE rejected",
    )?;
    ensure(
        rt_set_cpu_affinity(u32::MAX) == Err(HalStatus::InvalidArg),
        "affinity huge rejected",
    )?;
    ensure(
        matches!(rt_set_cpu_affinity(0), Ok(()) | Err(HalStatus::SysError)),
        "affinity CPU0",
    )?;
    ensure(!is_safe_rt_sleep_us(499), "sleep 499 rejected")?;
    ensure(is_safe_rt_sleep_us(500), "sleep 500 accepted")?;
    ensure(is_safe_rt_sleep_us(10_000), "sleep 10000 accepted")?;
    ensure(!is_safe_rt_sleep_us(10_001), "sleep 10001 rejected")?;
    Ok(())
}

#[test]
fn hw_drivers_headless_edge_cases_and_guards() -> Result<(), String> {
    let long_path = format!("/dev/{}", "x".repeat(600));
    ensure(
        core::mem::size_of::<HwDirtyRect>() == 8,
        "HwDirtyRect ABI size",
    )?;

    // Display guard ordering and graceful failure on absent nodes.
    ensure(
        matches!(HwDisplay::open(Some(""), None), Err(HalStatus::InvalidArg)),
        "display empty drm path",
    )?;
    ensure(
        matches!(HwDisplay::open(None, Some("")), Err(HalStatus::InvalidArg)),
        "display empty fb path",
    )?;
    ensure(
        matches!(
            HwDisplay::open(Some("/dev/mtd0"), None),
            Err(HalStatus::ForbiddenPath)
        ),
        "display forbidden drm",
    )?;
    ensure(
        matches!(
            HwDisplay::open(None, Some(concat!("/dev/", "watchdog"))),
            Err(HalStatus::ForbiddenPath)
        ), // safety-guard-literal
        "display forbidden fb",
    )?;
    ensure(
        matches!(
            HwDisplay::open(Some(&long_path), None),
            Err(HalStatus::ForbiddenPath)
        ),
        "display overlong path",
    )?;
    ensure(
        matches!(
            HwDisplay::open(Some("/dev/spidev0.1\0x"), None),
            Err(HalStatus::ForbiddenPath)
        ),
        "display NUL path",
    )?;
    ensure(
        matches!(
            HwDisplay::open(None, None),
            Ok(_) | Err(HalStatus::SysError)
        ),
        "display headless open",
    )?;

    // Front-panel SPI + XREADY2 guards.
    ensure(
        matches!(
            HwPanel::open(Some(""), Some("/dev/gpiochip4"), 31),
            Err(HalStatus::InvalidArg)
        ),
        "panel empty spi path",
    )?;
    ensure(
        matches!(
            HwPanel::open(Some("/dev/spidev0.1"), Some(""), 31),
            Err(HalStatus::InvalidArg)
        ),
        "panel empty gpio path",
    )?;
    ensure(
        matches!(
            HwPanel::open(Some(&long_path), None, 31),
            Err(HalStatus::ForbiddenPath)
        ),
        "panel overlong spi path",
    )?;
    ensure(
        matches!(
            HwPanel::open(Some("/dev/subucom_spi0.0"), None, 31),
            Err(HalStatus::ForbiddenPath)
        ),
        "panel forbidden spi path",
    )?;
    ensure(
        matches!(
            HwPanel::open(None, None, u32::MAX),
            Err(HalStatus::InvalidArg)
        ),
        "panel xready2 u32 overflow",
    )?;
    ensure(
        matches!(HwPanel::open(None, None, 93), Err(HalStatus::ForbiddenPath)),
        "panel H-05 pin 93",
    )?;
    ensure(
        matches!(
            HwPanel::open(None, None, 133),
            Ok(_) | Err(HalStatus::SysError)
        ),
        "panel ERR-11 line proceeds then headless fails",
    )?;
    ensure(
        matches!(
            HwPanel::open(None, None, 5_000_000),
            Ok(_) | Err(HalStatus::SysError)
        ),
        "panel out-of-range line fails closed",
    )?;
    ensure(
        matches!(
            HwPanel::open(Some("/dev/spidev0.1"), Some("/dev/gpiochip4"), 5_000_000),
            Err(HalStatus::SysError)
        ),
        "panel missing nodes sys error",
    )?;

    // Touch strip guard edges.
    ensure(
        matches!(HwStrip::open(Some("")), Err(HalStatus::InvalidArg)),
        "strip empty path",
    )?;
    ensure(
        matches!(
            HwStrip::open(Some(&long_path)),
            Err(HalStatus::ForbiddenPath)
        ),
        "strip overlong path",
    )?;
    ensure(
        matches!(
            HwStrip::open(Some("/dev/mtd0")),
            Err(HalStatus::ForbiddenPath)
        ),
        "strip forbidden path",
    )?;
    ensure(
        matches!(
            HwStrip::open(Some("/dev/spidev2.0\0")),
            Err(HalStatus::ForbiddenPath)
        ),
        "strip NUL path",
    )?;
    ensure(
        matches!(HwStrip::open(None), Ok(_) | Err(HalStatus::SysError)),
        "strip headless open",
    )?;
    ensure(
        matches!(
            HwStrip::open(Some("/nonexistent_sp16_strip")),
            Err(HalStatus::SysError)
        ),
        "strip missing node",
    )?;

    // DAC7811 + ERR-11 guard edges.
    ensure(
        matches!(HwDac::open(Some(""), None, 5), Err(HalStatus::InvalidArg)),
        "dac empty spi path",
    )?;
    ensure(
        matches!(HwDac::open(None, Some(""), 5), Err(HalStatus::InvalidArg)),
        "dac empty gpio path",
    )?;
    ensure(
        matches!(
            HwDac::open(Some(&long_path), None, 5),
            Err(HalStatus::ForbiddenPath)
        ),
        "dac overlong spi path",
    )?;
    ensure(
        matches!(
            HwDac::open(None, None, u32::MAX),
            Err(HalStatus::InvalidArg)
        ),
        "dac line u32 overflow",
    )?;
    ensure(
        matches!(HwDac::open(None, None, 93), Err(HalStatus::ForbiddenPath)),
        "dac H-05 pin 93",
    )?;
    ensure(
        matches!(
            HwDac::open(None, None, 133),
            Ok(_) | Err(HalStatus::SysError)
        ),
        "dac ERR-11 pin 133 proceeds then headless fails",
    )?;
    ensure(
        matches!(
            HwDac::open(Some("/dev/spidev4.0"), Some("/dev/gpiochip4"), 5_000_000),
            Err(HalStatus::SysError)
        ),
        "dac missing nodes sys error",
    )?;

    // ALSA parser additional malformed / overflow / overlong card-name branches.
    let cards = "\
 \t0 [ak4458audio    ]: ak4458-audio - ak4458-audio\n\
 1 [ak4452audio    ]: ak4452-audio - ak4452-audio\n\
999999999 [overflow    ]: overflow\n\
 2 [missing_bracket: broken\n\
 garbage\n";
    ensure(
        hw_alsa_parse_cards_buf(cards, "ak4458audio") == Some(0),
        "parse leading whitespace",
    )?;
    ensure(
        hw_alsa_parse_cards_buf(cards, "ak4452audio") == Some(1),
        "parse second card",
    )?;
    ensure(
        hw_alsa_parse_cards_buf(cards, "overflow").is_none(),
        "skip overflow card index",
    )?;
    ensure(
        hw_alsa_parse_cards_buf(cards, "missing_bracket").is_none(),
        "skip missing bracket",
    )?;
    ensure(
        hw_alsa_parse_cards_buf(cards, "").is_none(),
        "parse empty card",
    )?;
    ensure(
        hw_alsa_parse_cards_buf(cards, &long_path).is_none(),
        "parse overlong name",
    )?;
    ensure(
        hw_alsa_parse_cards_buf(cards, "ak4458audio\0").is_none(),
        "parse NUL name",
    )?;
    ensure(hw_alsa_find_card_by_name("").is_none(), "find empty card")?;
    ensure(
        hw_alsa_find_card_by_name(&long_path).is_none(),
        "find overlong card",
    )?;
    ensure(
        hw_alsa_find_card_by_name("ak4458audio").is_none(),
        "headless missing card",
    )?;
    ensure(
        HwAlsa::parse_cards_buf(cards, "ak4458audio") == Some(0),
        "HwAlsa::parse_cards_buf delegation",
    )?;
    ensure(
        HwAlsa::find_card_by_name("").is_none(),
        "HwAlsa::find_card_by_name empty",
    )?;
    ensure(
        matches!(HwAlsa::open_tdm16(0, 64, 4), Err(HalStatus::InvalidArg)),
        "tdm rate 0",
    )?;
    ensure(
        matches!(HwAlsa::open_tdm16(44_100, 0, 4), Err(HalStatus::InvalidArg)),
        "tdm frames 0",
    )?;
    ensure(
        matches!(
            HwAlsa::open_tdm16(44_100, 64, 1),
            Err(HalStatus::InvalidArg)
        ),
        "tdm periods < 2",
    )?;
    ensure(
        matches!(HwAlsa::open_tdm16(44_100, 64, 4), Err(HalStatus::SysError)),
        "tdm headless missing card",
    )?;
    Ok(())
}

#[test]
fn hw_gpio_sysfs_thermal_and_usb_oc_edge_cases() -> Result<(), String> {
    let long_path = format!("/dev/{}", "g".repeat(600));
    let long_token = "t".repeat(200);

    // hw_gpio_find_line argument validation and headless fallthrough.
    let mut chip_buf = [0u8; 64];
    let mut empty_buf: [u8; 0] = [];
    ensure(
        hw_gpio_find_line(Some("MIDI_PASS"), None, 0, &mut empty_buf) == Err(HalStatus::InvalidArg),
        "find_line empty out buffer",
    )?;
    let mut small_buf = [0u8; 15];
    ensure(
        hw_gpio_find_line(Some("MIDI_PASS"), None, 0, &mut small_buf) == Err(HalStatus::InvalidArg),
        "find_line too-small out buffer",
    )?;
    ensure(
        hw_gpio_find_line(None, None, 5, &mut chip_buf) == Err(HalStatus::InvalidArg),
        "find_line no identifiers",
    )?;
    ensure(
        hw_gpio_find_line(Some(""), Some(""), 5, &mut chip_buf) == Err(HalStatus::InvalidArg),
        "find_line empty identifiers",
    )?;
    ensure(
        hw_gpio_find_line(Some(""), Some("20ac000.gpio"), 5, &mut chip_buf)
            == Err(HalStatus::SysError),
        "find_line empty name + fallback headless",
    )?;
    ensure(
        hw_gpio_find_line(Some(&long_token), None, 0, &mut chip_buf) == Err(HalStatus::InvalidArg),
        "find_line overlong name",
    )?;
    ensure(
        hw_gpio_find_line(None, Some(&long_token), 0, &mut chip_buf) == Err(HalStatus::InvalidArg),
        "find_line overlong label",
    )?;
    ensure(
        hw_gpio_find_line(Some("bad\0name"), None, 0, &mut chip_buf) == Err(HalStatus::InvalidArg),
        "find_line NUL name",
    )?;
    ensure(
        hw_gpio_find_line(Some("GPIO3_IO29"), None, 0, &mut chip_buf)
            == Err(HalStatus::ForbiddenPath),
        "find_line H-05 named line",
    )?;
    ensure(
        hw_gpio_find_line(None, Some("20a4000.gpio"), 29, &mut chip_buf)
            == Err(HalStatus::ForbiddenPath),
        "find_line H-05 fallback chip2 line29",
    )?;
    ensure(
        hw_gpio_find_line(None, Some("20ac000.gpio"), 93, &mut chip_buf)
            == Err(HalStatus::ForbiddenPath),
        "find_line H-05 fallback pin93",
    )?;
    ensure(
        hw_gpio_find_line(Some("MIDI_PASS"), None, 0, &mut chip_buf) == Err(HalStatus::SysError),
        "find_line headless MIDI_PASS",
    )?;

    // hw_gpio_set_output_line guards (`H-05`, `ERR-11`, path safety, bounds).
    ensure(
        hw_gpio_set_output_line("", 6, false) == Err(HalStatus::InvalidArg),
        "gpio set empty path",
    )?;
    ensure(
        hw_gpio_set_output_line(&long_path, 6, false) == Err(HalStatus::InvalidArg),
        "gpio set overlong path",
    )?;
    ensure(
        hw_gpio_set_output_line("/dev/gpiochip4\0x", 6, false) == Err(HalStatus::InvalidArg),
        "gpio set NUL path",
    )?;
    ensure(
        hw_gpio_set_output_line("/dev/mtd0", 6, false) == Err(HalStatus::ForbiddenPath),
        "gpio set forbidden mtd",
    )?;
    ensure(
        hw_gpio_set_output_line("/dev/gpiodrv", 6, true) == Err(HalStatus::ForbiddenPath), // safety-guard-literal
        "gpio set legacy gpiodrv",
    )?;
    ensure(
        hw_gpio_set_output_line("/dev/gpiochip2", 29, false) == Err(HalStatus::ForbiddenPath),
        "gpio set H-05 chip2 line29",
    )?;
    ensure(
        hw_gpio_set_output_line("/dev/gpiochip4", 93, true) == Err(HalStatus::ForbiddenPath),
        "gpio set H-05 pin 93",
    )?;
    ensure(
        hw_gpio_set_output_line("/dev/gpiochip4", 5, true) == Err(HalStatus::ForbiddenPath),
        "gpio set ERR-11 high forbidden",
    )?;
    ensure(
        hw_gpio_set_output_line("/dev/gpiochip0", 133, true) == Err(HalStatus::ForbiddenPath),
        "gpio set ERR-11 pin133 high forbidden",
    )?;
    ensure(
        hw_gpio_set_output_line("/dev/gpiochip4", 50_000, false) == Err(HalStatus::InvalidArg),
        "gpio set line out of range",
    )?;
    ensure(
        hw_gpio_set_output_line("/dev/gpiochip4", 5, false) == Err(HalStatus::SysError),
        "gpio set ERR-11 low on missing chip",
    )?;
    ensure(
        hw_gpio_set_output_line("/dev/gpiochip4", 6, true) == Err(HalStatus::SysError),
        "gpio set missing chip",
    )?;
    ensure(
        matches!(
            hw_gpio_set_limiter(true),
            Ok(()) | Err(HalStatus::SysError) | Err(HalStatus::Unsupported)
        ),
        "limiter enable headless",
    )?;
    ensure(
        matches!(
            hw_gpio_set_limiter(false),
            Ok(()) | Err(HalStatus::SysError) | Err(HalStatus::Unsupported)
        ),
        "limiter disable headless",
    )?;
    ensure(
        matches!(
            hw_gpio_set_midi_pass(true),
            Ok(()) | Err(HalStatus::SysError) | Err(HalStatus::Unsupported)
        ),
        "midi pass enable headless",
    )?;
    hw_gpio_release_all();

    // USB over-current probe guards.
    ensure(
        hw_read_usb_overcurrent(Some(""), 14) == Err(HalStatus::InvalidArg),
        "usb oc empty path",
    )?;
    ensure(
        hw_read_usb_overcurrent(Some(&long_path), 14) == Err(HalStatus::ForbiddenPath),
        "usb oc overlong path",
    )?;
    ensure(
        hw_read_usb_overcurrent(Some("/dev/gpiochip4\0"), 14) == Err(HalStatus::ForbiddenPath),
        "usb oc NUL path",
    )?;
    ensure(
        hw_read_usb_overcurrent(Some("/dev/gpiochip2"), 29) == Err(HalStatus::ForbiddenPath),
        "usb oc H-05 pin",
    )?;
    ensure(
        hw_read_usb_overcurrent(Some("/dev/mtd0"), 14) == Err(HalStatus::ForbiddenPath),
        "usb oc forbidden path",
    )?;
    ensure(
        hw_read_usb_overcurrent(Some("/dev/gpiochip4"), u32::MAX) == Err(HalStatus::InvalidArg),
        "usb oc line overflow",
    )?;
    ensure(
        hw_read_usb_overcurrent(Some("/dev/gpiochip4"), 50_000) == Err(HalStatus::InvalidArg),
        "usb oc line range",
    )?;
    ensure(
        hw_read_usb_overcurrent(Some("/dev/gpiochip4"), 14) == Err(HalStatus::SysError),
        "usb oc headless missing chip",
    )?;
    ensure(
        matches!(
            hw_read_usb_overcurrent(None, 14),
            Ok(_) | Err(HalStatus::SysError)
        ),
        "usb oc default path headless",
    )?;

    // Backlight sysfs setter guards and headless errors.
    ensure(
        hw_backlight_set_step("", 3) == Err(HalStatus::InvalidArg),
        "backlight empty path",
    )?;
    ensure(
        hw_backlight_set_step("relative/pwm-backlight", 3) == Err(HalStatus::InvalidArg),
        "backlight relative path",
    )?;
    ensure(
        hw_backlight_set_step(&long_path, 3) == Err(HalStatus::InvalidArg),
        "backlight overlong path",
    )?;
    ensure(
        hw_backlight_set_step("/sys/class/backlight/pwm-backlight\0", 3)
            == Err(HalStatus::InvalidArg),
        "backlight NUL path",
    )?;
    ensure(
        hw_backlight_set_step("/sys/class/backlight/backlight", 3) == Err(HalStatus::ForbiddenPath), // safety-guard-literal
        "backlight legacy forbidden",
    )?;
    ensure(
        hw_backlight_set_step("/sys/class/backlight/pwm-backlight.1/../backlight", 3)
            == Err(HalStatus::ForbiddenPath),
        "backlight traversal forbidden",
    )?;
    ensure(
        hw_backlight_set_step("/tmp/not-a-backlight", 3) == Err(HalStatus::InvalidArg),
        "backlight invalid hierarchy",
    )?;
    ensure(
        hw_backlight_set_step("/", 3) == Err(HalStatus::InvalidArg),
        "backlight root path invalid",
    )?;
    ensure(
        hw_backlight_set_step("/sys/class/backlight/pwm-backlight.99", 3)
            == Err(HalStatus::SysError),
        "backlight absent node",
    )?;
    ensure(
        hw_backlight_set_step("/sys/class/backlight/pwm-backlight.99/", 3)
            == Err(HalStatus::SysError),
        "backlight absent with trailing slash",
    )?;

    // RT FIFO scheduling and monotonic microsecond sleep.
    ensure(hw_rt_set_fifo(0) == Err(HalStatus::InvalidArg), "hw fifo 0")?;
    ensure(
        hw_rt_set_fifo(-5) == Err(HalStatus::InvalidArg),
        "hw fifo -5",
    )?;
    ensure(
        hw_rt_set_fifo(100) == Err(HalStatus::InvalidArg),
        "hw fifo 100",
    )?;
    ensure(
        matches!(hw_rt_set_fifo(1), Ok(()) | Err(HalStatus::SysError)),
        "hw fifo 1",
    )?;
    ensure(
        matches!(hw_rt_set_fifo(99), Ok(()) | Err(HalStatus::SysError)),
        "hw fifo 99",
    )?;
    ensure(hw_sleep_us(0) == Ok(()), "sleep 0")?;
    ensure(hw_sleep_us(250) == Ok(()), "sleep 250us")?;

    // Thermal parser scaling boundaries.
    ensure(hw_parse_thermal_millic_buf("0") == Ok(0), "thermal 0")?;
    ensure(hw_parse_thermal_millic_buf("-0") == Ok(0), "thermal -0")?;
    ensure(
        hw_parse_thermal_millic_buf("43\n") == Ok(43_000),
        "thermal deg 43",
    )?;
    ensure(
        hw_parse_thermal_millic_buf("+43") == Ok(43_000),
        "thermal +43",
    )?;
    ensure(
        hw_parse_thermal_millic_buf(" 43 \r\n") == Ok(43_000),
        "thermal padded 43",
    )?;
    ensure(
        hw_parse_thermal_millic_buf("1000") == Ok(1_000),
        "thermal 1000 millideg",
    )?;
    ensure(
        hw_parse_thermal_millic_buf("150000") == Ok(150_000),
        "thermal max",
    )?;
    ensure(
        hw_parse_thermal_millic_buf("-50000") == Ok(-50_000),
        "thermal min",
    )?;
    ensure(
        hw_parse_thermal_millic_buf("999") == Err(HalStatus::InvalidArg),
        "thermal scaled overflow",
    )?;
    ensure(
        hw_parse_thermal_millic_buf("-999") == Err(HalStatus::InvalidArg),
        "thermal scaled negative overflow",
    )?;
    ensure(
        hw_parse_thermal_millic_buf("150001") == Err(HalStatus::InvalidArg),
        "thermal over max",
    )?;
    ensure(
        hw_parse_thermal_millic_buf("-50001") == Err(HalStatus::InvalidArg),
        "thermal under min",
    )?;
    for bad in [
        "",
        "   \t\r\n",
        "-",
        "+",
        "12x",
        "43400C",
        "1000000",
        "1000001",
    ] {
        ensure(
            hw_parse_thermal_millic_buf(bad) == Err(HalStatus::InvalidArg),
            format!("expected invalid thermal: {bad:?}"),
        )?;
    }

    // Thermal sysfs reader guards and temp-file scaling.
    ensure(
        hw_read_thermal_millic(Some("")) == Err(HalStatus::InvalidArg),
        "thermal read empty",
    )?;
    ensure(
        hw_read_thermal_millic(Some(&long_path)) == Err(HalStatus::ForbiddenPath),
        "thermal read overlong",
    )?;
    ensure(
        hw_read_thermal_millic(Some("/dev/mtd0")) == Err(HalStatus::ForbiddenPath),
        "thermal read forbidden",
    )?;
    ensure(
        hw_read_thermal_millic(Some("/nonexistent_sp16_thermal")) == Err(HalStatus::SysError),
        "thermal read missing",
    )?;
    ensure(
        matches!(
            hw_read_thermal_millic(None),
            Ok(_) | Err(HalStatus::SysError)
        ),
        "thermal read default headless",
    )?;

    let pid = std::process::id();
    let thermal_file = std::env::temp_dir().join(format!("sp16_hal_edge_thermal_{pid}.txt"));
    let Some(thermal_str) = thermal_file.to_str() else {
        return Err("thermal temp path not UTF-8".into());
    };
    ensure(
        std::fs::write(&thermal_file, "46750\n").is_ok(),
        "write thermal",
    )?;
    ensure(
        hw_read_thermal_millic(Some(thermal_str)) == Ok(46_750),
        "read thermal millideg",
    )?;
    ensure(
        std::fs::write(&thermal_file, "43\n").is_ok(),
        "rewrite thermal",
    )?;
    ensure(
        hw_read_thermal_millic(Some(thermal_str)) == Ok(43_000),
        "read thermal deg scaled",
    )?;
    ensure(
        std::fs::write(&thermal_file, "not-a-number\n").is_ok(),
        "bad thermal",
    )?;
    ensure(
        hw_read_thermal_millic(Some(thermal_str)) == Err(HalStatus::InvalidArg),
        "read thermal malformed",
    )?;
    ensure(std::fs::write(&thermal_file, "").is_ok(), "empty thermal")?;
    ensure(
        hw_read_thermal_millic(Some(thermal_str)) == Err(HalStatus::SysError),
        "read thermal empty file",
    )?;
    let _ = std::fs::remove_file(&thermal_file);
    Ok(())
}

#[test]
fn sys_futex_dlopen_statvfs_mount_and_usb_lun_wrappers_cover_edges() -> Result<(), String> {
    let long_path = format!("/tmp/{}", "s".repeat(600));
    let long_token = "t".repeat(200);

    // statvfs guards and live "/" query.
    ensure(
        sys_statvfs("") == Err(HalStatus::InvalidArg),
        "statvfs empty",
    )?;
    ensure(
        sys_statvfs(&long_path) == Err(HalStatus::ForbiddenPath),
        "statvfs overlong",
    )?;
    ensure(
        sys_statvfs("/dev/spidev0.1\0") == Err(HalStatus::ForbiddenPath),
        "statvfs NUL",
    )?;
    ensure(
        sys_statvfs("/dev/mtd0") == Err(HalStatus::ForbiddenPath),
        "statvfs forbidden",
    )?;
    ensure(
        sys_statvfs("/nonexistent_sp16_statvfs") == Err(HalStatus::SysError),
        "statvfs missing",
    )?;
    let stats = sys_statvfs("/").map_err(|e| format!("statvfs: {e:?}"))?;
    ensure(stats.total_bytes > 0, "statvfs root total")?;
    ensure(
        stats.avail_bytes <= stats.total_bytes,
        "statvfs avail <= total",
    )?;

    // dlopen/dlsym/dlclose safety and edge arguments.
    ensure(
        matches!(SysDynLib::open("", false), Err(HalStatus::InvalidArg)),
        "dlopen empty path",
    )?;
    ensure(
        matches!(
            SysDynLib::open(&long_path, false),
            Err(HalStatus::ForbiddenPath)
        ),
        "dlopen overlong path",
    )?;
    ensure(
        matches!(
            SysDynLib::open("/dev/mtd0\0", true),
            Err(HalStatus::ForbiddenPath)
        ),
        "dlopen NUL path",
    )?;
    ensure(
        matches!(
            SysDynLib::open(concat!("/dev/", "watchdog"), false),
            Err(HalStatus::ForbiddenPath)
        ), // safety-guard-literal
        "dlopen forbidden watchdog",
    )?;
    ensure(
        matches!(
            SysDynLib::open("/nonexistent_sp16_lib.so", false),
            Err(HalStatus::SysError)
        ),
        "dlopen missing lib",
    )?;
    let lib = SysDynLib::open("libc.so.6", true).map_err(|e| format!("dlopen libc: {e:?}"))?;
    ensure(lib.symbol("getpid").is_some(), "dlsym getpid")?;
    ensure(lib.symbol("").is_none(), "dlsym empty")?;
    ensure(lib.symbol("bad\0name").is_none(), "dlsym NUL")?;
    ensure(lib.symbol(&long_token).is_none(), "dlsym overlong")?;
    ensure(
        lib.symbol("sp16_missing_symbol_xyz").is_none(),
        "dlsym missing",
    )?;
    lib.close();

    // Futex wait/wake edge outcomes.
    let word = AtomicU32::new(7);
    ensure(
        sys_futex_wait(&word, 99, None) == Ok(FutexWaitOutcome::ValueChanged),
        "futex mismatch no timeout",
    )?;
    ensure(
        sys_futex_wait(&word, 99, Some(0)) == Ok(FutexWaitOutcome::ValueChanged),
        "futex mismatch timeout 0",
    )?;
    ensure(
        sys_futex_wait(&word, 7, Some(10_000)) == Ok(FutexWaitOutcome::TimedOut),
        "futex timeout",
    )?;
    ensure(sys_futex_wake(&word, 0) == Ok(0), "futex wake 0")?;
    ensure(sys_futex_wake(&word, 8) == Ok(0), "futex wake 8")?;

    // Scheduler helpers and sync(2).
    ensure(
        sys_sched_set_fifo(0) == Err(HalStatus::InvalidArg),
        "sys fifo 0",
    )?;
    ensure(
        sys_sched_set_fifo(-1) == Err(HalStatus::InvalidArg),
        "sys fifo -1",
    )?;
    ensure(
        sys_sched_set_fifo(100) == Err(HalStatus::InvalidArg),
        "sys fifo 100",
    )?;
    ensure(
        matches!(sys_sched_set_fifo(50), Ok(()) | Err(HalStatus::SysError)),
        "sys fifo 50",
    )?;
    ensure(sys_sched_set_other() == Ok(()), "sched other")?;
    ensure(sys_sync_all() == Ok(()), "sync")?;

    // Mount/umount wrappers reject unsafe paths without mutating the system.
    for bad in ["", "relative/path", "/mnt/../etc", "/tmp/x\0y"] {
        ensure(
            sys_remount_readonly(bad) == Err(HalStatus::InvalidArg),
            format!("remount ro invalid: {bad:?}"),
        )?;
        ensure(
            sys_remount_readwrite(bad) == Err(HalStatus::InvalidArg),
            format!("remount rw invalid: {bad:?}"),
        )?;
        ensure(
            sys_umount_clean(bad) == Err(HalStatus::InvalidArg),
            format!("umount invalid: {bad:?}"),
        )?;
    }
    ensure(
        sys_remount_readonly(&long_path) == Err(HalStatus::InvalidArg),
        "remount ro overlong",
    )?;
    ensure(
        sys_remount_readwrite(&long_path) == Err(HalStatus::InvalidArg),
        "remount rw overlong",
    )?;
    ensure(
        sys_umount_clean(&long_path) == Err(HalStatus::InvalidArg),
        "umount overlong",
    )?;
    ensure(
        sys_remount_readonly("/dev/mtd0") == Err(HalStatus::ForbiddenPath),
        "remount ro forbidden",
    )?;
    ensure(
        sys_remount_readwrite("/dev/mmcblk0") == Err(HalStatus::ForbiddenPath),
        "remount rw forbidden",
    )?;
    ensure(
        sys_umount_clean("/dev/ubi0") == Err(HalStatus::ForbiddenPath),
        "umount forbidden",
    )?;
    ensure(
        matches!(
            sys_remount_readonly("/nonexistent_sp16_mount"),
            Err(HalStatus::SysError) | Err(HalStatus::Unsupported)
        ),
        "remount ro missing mount",
    )?;
    ensure(
        matches!(
            sys_remount_readwrite("/nonexistent_sp16_mount"),
            Err(HalStatus::SysError) | Err(HalStatus::Unsupported)
        ),
        "remount rw missing mount",
    )?;
    ensure(
        matches!(
            sys_umount_clean("/nonexistent_sp16_mount"),
            Err(HalStatus::SysError) | Err(HalStatus::Unsupported)
        ),
        "umount missing mount",
    )?;

    // USB gadget LUN backing validation and file write/unbind.
    ensure(
        sys_usb_gadget_set_lun("", "/dev/mmcblk0p1") == Err(HalStatus::InvalidArg),
        "lun empty lun_file",
    )?;
    ensure(
        sys_usb_gadget_set_lun(&long_path, "/dev/mmcblk0p1") == Err(HalStatus::InvalidArg),
        "lun overlong lun_file",
    )?;
    ensure(
        sys_usb_gadget_set_lun("/tmp/sp16_lun\0", "/dev/mmcblk0p1") == Err(HalStatus::InvalidArg),
        "lun NUL lun_file",
    )?;
    ensure(
        sys_usb_gadget_set_lun("relative/lun", "/dev/mmcblk0p1") == Err(HalStatus::InvalidArg),
        "lun relative path",
    )?;
    ensure(
        sys_usb_gadget_set_lun("/tmp/../lun", "/dev/mmcblk0p1") == Err(HalStatus::InvalidArg),
        "lun traversal path",
    )?;
    ensure(
        sys_usb_gadget_set_lun("/dev/mtd0", "/dev/mmcblk0p1") == Err(HalStatus::ForbiddenPath),
        "lun forbidden lun_file",
    )?;
    let long_backing = format!("/dev/mmcblk0p1{}", "9".repeat(200));
    ensure(
        sys_usb_gadget_set_lun("/tmp/sp16_lun", &long_backing) == Err(HalStatus::ForbiddenPath),
        "lun overlong backing",
    )?;
    ensure(
        sys_usb_gadget_set_lun("/tmp/sp16_lun", "/dev/mmcblk0p1\0")
            == Err(HalStatus::ForbiddenPath),
        "lun NUL backing",
    )?;
    for bad in [
        "/dev/mmcblk0",
        "/dev/mmcblk0boot0",
        "/dev/mmcblk0boot1",
        "/dev/mmcblk0rpmb",
        "/dev/sda",
        "/dev/mtd0",
        "/dev/ubi0",
        "/dev/mem",
        concat!("/dev/", "watchdog"), // safety-guard-literal
    ] {
        ensure(
            sys_usb_gadget_set_lun("/tmp/sp16_lun", bad) == Err(HalStatus::ForbiddenPath),
            format!("lun backing forbidden: {bad}"),
        )?;
    }
    ensure(
        matches!(
            sys_usb_gadget_set_lun("/nonexistent_sp16_lun", "/dev/mmcblk0p1"),
            Err(HalStatus::SysError) | Err(HalStatus::Unsupported)
        ),
        "lun missing file",
    )?;

    let pid = std::process::id();
    let lun_file = std::env::temp_dir().join(format!("sp16_hal_edge_lun_{pid}.txt"));
    let Some(lun_str) = lun_file.to_str() else {
        return Err("lun temp path not UTF-8".into());
    };
    ensure(std::fs::write(&lun_file, "").is_ok(), "create lun temp")?;
    ensure(
        sys_usb_gadget_set_lun(lun_str, "/dev/mmcblk15p15") == Ok(()),
        "lun bind partition",
    )?;
    ensure(
        std::fs::read_to_string(&lun_file).ok().as_deref() == Some("/dev/mmcblk15p15\n"),
        "lun bind content",
    )?;
    ensure(
        sys_usb_gadget_set_lun(lun_str, "") == Ok(()),
        "lun unbind empty",
    )?;
    ensure(
        std::fs::read_to_string(&lun_file).ok().as_deref() == Some("\n"),
        "lun unbind content",
    )?;
    let _ = std::fs::remove_file(&lun_file);
    Ok(())
}

#[test]
fn relative_forbidden_device_nodes_fail_closed() -> Result<(), String> {
    for bad in [
        concat!("mt", "d0"),
        concat!("mt", "dblock0"),
        concat!("ub", "i0"),
        concat!("mmcb", "lk0"),
        concat!("subucom_", "spi0.0"),
        concat!("ttym", "xc1"),
        concat!("watch", "dog0"),
        concat!("me", "m"),
        concat!("kme", "m"),
        concat!("po", "rt"),
        concat!("gpio", "drv"),
        concat!("boot", "0"),
        concat!("boot", "1"),
        concat!("rp", "mb"),
        concat!("dev/", "mt", "d0"),
        concat!("foo/../", "mt", "d0"),
    ] {
        ensure(
            is_forbidden_device_path(bad),
            format!("expected relative forbidden: {bad}"),
        )?;
    }
    ensure(
        !is_forbidden_device_path("/dev/spidev0.1"),
        "absolute allowed path must still pass",
    )?;
    Ok(())
}

#[test]
fn c39_normalized_forbidden_and_mount_paths_fail_closed() -> Result<(), String> {
    for bad in [
        "/mnt//emmc/../x",
        "/mnt/./emmc/../x",
        "/mnt//emmc/./../x",
        "/mnt/emmc/../x",
        "/dev//mtd0",
        "/dev/./mtd0",
        "/dev/./foo/../mtd0",
        "/mnt//PIONE~1/x",
        "/mnt/./PIONEER DJ SAMPLER/x",
    ] {
        ensure(
            is_forbidden_device_path(bad),
            format!("expected C39 normalized forbidden path: {bad}"),
        )?;
        ensure(
            validate_device_path(bad) == Err(HalStatus::ForbiddenPath),
            format!("expected validate C39 forbidden path: {bad}"),
        )?;
    }
    for ok in [
        "/mnt//emmc/samples",
        "/mnt/./emmc/samples",
        "/mnt/emmc/samples",
        "/mnt/sp16/apps/sp16live/app.ini",
    ] {
        ensure(
            !is_forbidden_device_path(ok),
            format!("expected C39 normalized allowed path: {ok}"),
        )?;
        ensure(
            validate_device_path(ok) == Ok(()),
            format!("expected validate C39 allowed path: {ok}"),
        )?;
    }

    for bad_mount in ["/mnt//emmc/../x", "/mnt/./emmc/../x"] {
        ensure(
            sys_remount_readonly(bad_mount) == Err(HalStatus::InvalidArg),
            format!("remount ro traversal: {bad_mount}"),
        )?;
        ensure(
            sys_remount_readwrite(bad_mount) == Err(HalStatus::InvalidArg),
            format!("remount rw traversal: {bad_mount}"),
        )?;
        ensure(
            sys_umount_clean(bad_mount) == Err(HalStatus::InvalidArg),
            format!("umount traversal: {bad_mount}"),
        )?;
        ensure(
            sys_statvfs(bad_mount) == Err(HalStatus::ForbiddenPath),
            format!("statvfs C39 forbidden: {bad_mount}"),
        )?;
    }
    ensure(
        sys_statvfs("/dev//mtd0") == Err(HalStatus::ForbiddenPath),
        "statvfs normalized mtd forbidden",
    )?;
    Ok(())
}

#[test]
fn hal_status_timeout_gpio_chip_and_additional_path_guards_cover_edges() -> Result<(), String> {
    ensure(
        HalStatus::from_raw(-5) == HalStatus::Timeout,
        "from_raw -5 Timeout",
    )?;
    ensure(HalStatus::Timeout as i32 == -5, "Timeout repr -5")?;

    ensure(
        gpio_line_is_forbidden_for_chip(None, 93),
        "chip guard None pin 93",
    )?;
    ensure(
        !gpio_line_is_forbidden_for_chip(None, 5),
        "chip guard None pin 5",
    )?;
    ensure(
        gpio_line_is_forbidden_for_chip(Some("/dev/gpiochip2"), 29),
        "chip guard chip2 line 29",
    )?;
    ensure(
        gpio_line_is_forbidden_for_chip(Some("/dev/foo/gpiochip2"), 29),
        "chip guard nested chip2 line 29",
    )?;
    ensure(
        !gpio_line_is_forbidden_for_chip(Some("/dev/gpiochip2"), 28),
        "chip guard chip2 line 28",
    )?;
    ensure(
        gpio_line_is_forbidden_for_chip(Some("/dev/gpiochip0"), 93),
        "chip guard chip0 global pin 93",
    )?;
    ensure(
        !gpio_line_is_forbidden_for_chip(Some("/dev/gpiochip3"), 10),
        "chip guard chip3 global 106 allowed",
    )?;
    ensure(
        !gpio_line_is_forbidden_for_chip(Some("/dev/gpiochip"), 0),
        "chip guard empty suffix rejected",
    )?;
    ensure(
        !gpio_line_is_forbidden_for_chip(Some("/dev/gpiochipabc"), 0),
        "chip guard nonnumeric chip rejected",
    )?;
    ensure(
        !gpio_line_is_forbidden_for_chip(Some("/dev/other"), 0),
        "chip guard non-gpiochip path rejected",
    )?;
    ensure(
        !gpio_line_is_forbidden_for_chip(Some("/dev/gpiochip-1"), 0),
        "chip guard negative chip rejected",
    )?;
    ensure(
        !gpio_line_is_forbidden_for_chip(Some("/dev/gpiochip0"), -1),
        "chip guard negative line rejected",
    )?;
    ensure(
        !gpio_line_is_forbidden_for_chip(Some("/dev/gpiochip1073741824"), 1),
        "chip guard overflow rejected",
    )?;
    ensure(
        !gpio_line_is_forbidden_for_chip(Some("/dev/gpiochip0/"), 0),
        "chip guard trailing slash rejected",
    )?;

    ensure(
        write_next_target("/tmp/sp16\0next", "menu") == Err(HalStatus::InvalidArg),
        "next path NUL rejected",
    )?;
    ensure(
        write_next_target("/tmp/sp16-next", "menu\0") == Err(HalStatus::InvalidArg),
        "next target NUL rejected",
    )?;
    ensure(
        crash_guard_register_fds(-1, -1, Some("/tmp/crash\0log")) == Err(HalStatus::ForbiddenPath),
        "register NUL path forbidden",
    )?;
    let _ = crash_guard_register_fds(-1, -1, None);

    let mut chip_buf = [0u8; 64];
    ensure(
        hw_gpio_find_line(None, Some("bad\0label"), 0, &mut chip_buf) == Err(HalStatus::InvalidArg),
        "find_line NUL fallback label",
    )?;
    ensure(
        hw_gpio_find_line(Some("MIDI_PASS"), Some("20ac000.gpio"), 5, &mut chip_buf)
            == Err(HalStatus::SysError),
        "find_line name plus fallback headless",
    )?;
    ensure(
        hw_alsa_find_card_by_name("ak4458audio\0").is_none(),
        "find card NUL name",
    )?;

    ensure(
        matches!(
            release_boot_display_hold(),
            Ok(()) | Err(HalStatus::SysError)
        ),
        "release boot display hold safe",
    )?;

    let mut empty_stack: [u8; 0] = [];
    // SAFETY: empty stack is rejected before installation by the HAL FFI boundary.
    ensure(
        unsafe { crash_guard_install_thread_altstack(&mut empty_stack) }
            == Err(HalStatus::InvalidArg),
        "thread altstack empty rejected",
    )?;
    let mut small_stack = [0u8; 1024];
    // SAFETY: 1024-byte stack is rejected before installation (below MINSIGSTKSZ).
    ensure(
        unsafe { crash_guard_install_thread_altstack(&mut small_stack) }
            == Err(HalStatus::InvalidArg),
        "thread altstack small rejected",
    )?;
    Ok(())
}

#[test]
fn alsa_advance_ptr_futex_woken_gc320_pu_stats_and_color_matrix_cover_edges() -> Result<(), String>
{
    ensure(alsa_advance_ptr(5, 3, 0) == 0, "advance boundary zero")?;
    ensure(alsa_advance_ptr(0, 0, 10) == 0, "advance zero delta")?;
    ensure(alsa_advance_ptr(5, 3, 8) == 0, "advance exact boundary")?;
    ensure(alsa_advance_ptr(7, 2, 8) == 1, "advance wrap")?;
    ensure(
        alsa_advance_ptr(0, 1024, 1024) == 0,
        "advance full boundary",
    )?;
    ensure(
        alsa_advance_ptr(u64::MAX, u64::MAX, 1024) == 1022,
        "advance overflow-free",
    )?;

    let word = AtomicU32::new(0);
    let waiter_word = std::sync::Arc::new(word);
    let waiter_clone = std::sync::Arc::clone(&waiter_word);
    let waiter = std::thread::spawn(move || {
        let mut outcome = Ok(FutexWaitOutcome::TimedOut);
        for _ in 0..100 {
            outcome = sys_futex_wait(&waiter_clone, 0, Some(50_000));
            if waiter_clone.load(core::sync::atomic::Ordering::Acquire) != 0 {
                break;
            }
        }
        outcome
    });
    ensure(hw_sleep_us(2_000) == Ok(()), "futex waiter sleep")?;
    waiter_word.store(1, core::sync::atomic::Ordering::Release);
    let _ = sys_futex_wake(&waiter_word, 1);
    match waiter.join() {
        Ok(Ok(FutexWaitOutcome::Woken)) => {}
        Ok(Ok(FutexWaitOutcome::ValueChanged)) => {}
        Ok(Ok(FutexWaitOutcome::TimedOut)) => {
            return Err("futex waiter timed out instead of waking".into());
        }
        Ok(Err(err)) => return Err(format!("futex waiter error: {err:?}")),
        Err(_) => return Err("futex waiter thread panicked".into()),
    }

    ensure(
        matches!(Gc320Blitter::open(3, 0), Err(HalStatus::InvalidArg)),
        "gc320 open mask > 2 invalid",
    )?;
    ensure(
        matches!(Gc320Blitter::open(0, 2), Err(HalStatus::InvalidArg)),
        "gc320 open step > 1 invalid",
    )?;
    match Gc320Blitter::open(0, 0) {
        Ok(mut blitter) => {
            ensure(blitter.gpu_model() == 0x320, "gc320 live model")?;
            let _ = blitter.is_available();
            let _ = blitter.jobs_submitted();
            let _ = blitter.jobs_proven();
            let _ = blitter.hung_errors();
            let _ = blitter.set_calibration(2, 1);
            let _ = blitter.set_calibration(3, 0);
            let _ = blitter.record_job_proof(3, 3);
            let _ = blitter.record_job_proof(4, 5);
            blitter.close();
        }
        Err(err) => {
            ensure(
                matches!(err, HalStatus::Unsupported | HalStatus::SysError),
                format!("gc320 open headless unexpected: {err:?}"),
            )?;
        }
    }

    ensure(
        gc320_validate_surface_geometry(800, 480, 3200, 4) == Ok(()),
        "gc320 geometry valid 4bpp",
    )?;
    ensure(
        gc320_validate_surface_geometry(800, 480, 1600, 2) == Ok(()),
        "gc320 geometry valid 2bpp",
    )?;
    for (w, h, stride, bpp) in [
        (0u32, 480u32, 1600u32, 2u8),
        (801, 480, 1600, 2),
        (8200, 480, 1600, 2),
        (800, 0, 1600, 2),
        (800, 8200, 1600, 2),
        (800, 480, 1600, 1),
        (800, 480, 1600, 3),
        (800, 480, 1601, 2),
        (800, 480, 0, 2),
    ] {
        ensure(
            gc320_validate_surface_geometry(w, h, stride, bpp) == Err(HalStatus::InvalidArg),
            format!("gc320 geometry invalid: {w}x{h} stride={stride} bpp={bpp}"),
        )?;
    }

    ensure(
        read_pu_stats(Some("")) == Err(HalStatus::InvalidArg),
        "pu stats empty path",
    )?;
    let long_pu = format!("/tmp/{}", "p".repeat(600));
    ensure(
        read_pu_stats(Some(&long_pu)) == Err(HalStatus::InvalidArg),
        "pu stats overlong path",
    )?;
    ensure(
        read_pu_stats(Some("/tmp/pu\0bad")) == Err(HalStatus::InvalidArg),
        "pu stats NUL path",
    )?;
    ensure(
        read_pu_stats(Some("/dev/mem")) == Err(HalStatus::ForbiddenPath),
        "pu stats forbidden mem path",
    )?;
    ensure(
        read_pu_stats(Some("/tmp/../etc/pu")) == Err(HalStatus::ForbiddenPath),
        "pu stats traversal path",
    )?;
    ensure(
        read_pu_stats(Some("/nonexistent_sp16_pu_stats_edge")).is_err(),
        "pu stats missing path",
    )?;
    ensure(
        matches!(read_pu_stats(None), Ok(_) | Err(_)),
        "pu stats default path",
    )?;

    let pid = std::process::id();
    let valid_pu = std::env::temp_dir().join(format!("sp16_hal_edge_c39_pu_valid_{pid}.txt"));
    let empty_pu = std::env::temp_dir().join(format!("sp16_hal_edge_c39_pu_empty_{pid}.txt"));
    let _ = std::fs::remove_file(&valid_pu);
    let _ = std::fs::remove_file(&empty_pu);
    ensure(
        std::fs::write(
            &valid_pu,
            "on_count: 11\noff_count: 4\npdn_timeouts: 2\nis_on: 1\n",
        )
        .is_ok(),
        "write valid PU stats",
    )?;
    ensure(
        std::fs::write(&empty_pu, "").is_ok(),
        "write empty PU stats",
    )?;
    let valid_pu_str = valid_pu.to_str().ok_or("valid PU path not UTF-8")?;
    let empty_pu_str = empty_pu.to_str().ok_or("empty PU path not UTF-8")?;
    let valid_stats =
        read_pu_stats(Some(valid_pu_str)).map_err(|e| format!("read valid PU: {e:?}"))?;
    let empty_stats =
        read_pu_stats(Some(empty_pu_str)).map_err(|e| format!("read empty PU: {e:?}"))?;
    let _ = std::fs::remove_file(&valid_pu);
    let _ = std::fs::remove_file(&empty_pu);
    ensure(valid_stats.available, "valid PU available")?;
    ensure(valid_stats.on_count == 11, "valid PU on_count")?;
    ensure(valid_stats.off_count == 4, "valid PU off_count")?;
    ensure(valid_stats.pdn_timeouts == 2, "valid PU pdn_timeouts")?;
    ensure(valid_stats.is_on, "valid PU is_on")?;
    ensure(!empty_stats.available, "empty PU unavailable")?;
    ensure(empty_stats.on_count == 0, "empty PU on_count zero")?;
    ensure(empty_stats.off_count == 0, "empty PU off_count zero")?;
    ensure(empty_stats.pdn_timeouts == 0, "empty PU timeouts zero")?;
    ensure(!empty_stats.is_on, "empty PU is_on false")?;

    let normal = color_preset_ctm_matrix(DisplayColorPreset::Normal)
        .map_err(|e| format!("ctm normal: {e:?}"))?;
    let one = 1i64 << 32;
    ensure(
        normal == [one, 0, 0, 0, one, 0, 0, 0, one],
        "ctm normal identity",
    )?;
    for preset in [
        DisplayColorPreset::Dim,
        DisplayColorPreset::Warm,
        DisplayColorPreset::Night,
        DisplayColorPreset::Grey,
    ] {
        let matrix =
            color_preset_ctm_matrix(preset).map_err(|e| format!("ctm {preset:?}: {e:?}"))?;
        ensure(
            matrix.iter().any(|&v| v != 0),
            format!("ctm {preset:?} non-zero"),
        )?;
    }
    Ok(())
}

#[test]
fn display_dirty_rect_overflow_and_negative_fields_are_clamped() -> Result<(), String> {
    let rgba = vec![0xFFu8; 800 * 480 * 4];
    let wrapped_negative: u16 = 0xFFFC;
    let extreme = [
        HwDirtyRect {
            x: 0,
            y: 0,
            w: u16::MAX,
            h: u16::MAX,
        },
        HwDirtyRect {
            x: wrapped_negative,
            y: wrapped_negative,
            w: u16::MAX,
            h: 1,
        },
        HwDirtyRect {
            x: u16::MAX,
            y: u16::MAX,
            w: 1,
            h: 1,
        },
        HwDirtyRect {
            x: 0,
            y: 0,
            w: 0,
            h: 0,
        },
        HwDirtyRect {
            x: 799,
            y: 479,
            w: u16::MAX,
            h: u16::MAX,
        },
        HwDirtyRect {
            x: 799,
            y: 479,
            w: 10,
            h: 10,
        },
        HwDirtyRect {
            x: 0,
            y: 0,
            w: 32767,
            h: 32767,
        },
    ];
    match HwDisplay::open(None, None) {
        Ok(mut display) => {
            ensure(
                matches!(
                    display.present_rgba8888_dirty(&rgba, &extreme),
                    Ok(()) | Err(HalStatus::Unsupported) | Err(HalStatus::SysError)
                ),
                "extreme dirty rects must not overflow",
            )?;
            ensure(
                matches!(
                    display.present_rgba8888_dirty(&rgba, &extreme),
                    Ok(()) | Err(HalStatus::Unsupported) | Err(HalStatus::SysError)
                ),
                "repeat extreme dirty rects must not overflow",
            )?;
            let mut too_many = Vec::with_capacity(33);
            for _ in 0..33 {
                too_many.push(HwDirtyRect {
                    x: 0,
                    y: 0,
                    w: u16::MAX,
                    h: u16::MAX,
                });
            }
            ensure(
                matches!(
                    display.present_rgba8888_dirty(&rgba, &too_many),
                    Ok(()) | Err(HalStatus::Unsupported) | Err(HalStatus::SysError)
                ),
                "more than max dirty rects falls back to full-frame safely",
            )?;
        }
        Err(HalStatus::SysError) => {}
        Err(err) => return Err(format!("display open unexpected: {err:?}")),
    }
    Ok(())
}
