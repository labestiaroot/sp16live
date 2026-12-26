//! Milestone M1 Forensic QA Suite for `sp16-hal-sys` (Mainline Linux 6.12 LTS invariants).
//!
//! Strictly executable, zero-mock, zero-unwrap/expect/panic verification of:
//! - Adaptive `backlight_step_to_sysfs_value` across `max_brightness = 0, 5, 255` & intermediate tables
//! - `is_safe_rt_sleep_us` boundary enforcement (`[500, 10_000]` us for `sp16-wdog` survival)
//! - Hardware survival guards (`H-05`, `ERR-11`, `RED-09`, `ZERO-FLASH`, `CDC-SPI-32`, `DAC7811`, `HardMute`)

use sp16_hal_sys::{
    ad7147_is_forbidden_ioctl, alsa_teardown_order, backlight_step_to_pwm,
    backlight_step_to_sysfs_value, clamp_dimmer, clamp_led_rgb, crash_guard_build_hard_mute_frame,
    crc16_x25, dac7811_encode_word_and_be, dac7811_slew_step, gpio_line_is_forbidden,
    gpio_sel_dsf_thru_allowed_value, is_forbidden_device_path, is_safe_rt_sleep_us,
    is_valid_backlight_path, swab32_inplace, validate_device_path, HalStatus,
};

#[test]
fn m1_backlight_step_to_sysfs_value_covers_dt5_raw255_zero_and_intermediate_tables() {
    // 1. newkernel imx6q-pioneer-cwx4352.dtsi: max_brightness == 5 -> direct table indices 1..=5.
    assert_eq!(backlight_step_to_sysfs_value(0, 5), 1);
    assert_eq!(backlight_step_to_sysfs_value(1, 5), 1);
    assert_eq!(backlight_step_to_sysfs_value(2, 5), 2);
    assert_eq!(backlight_step_to_sysfs_value(3, 5), 3);
    assert_eq!(backlight_step_to_sysfs_value(4, 5), 4);
    assert_eq!(backlight_step_to_sysfs_value(5, 5), 5);
    assert_eq!(backlight_step_to_sysfs_value(6, 5), 5);
    assert_eq!(backlight_step_to_sysfs_value(255, 5), 5);

    // 2. Raw 255-scale (and >= 248): exact calibrated PWM steps {0x13, 0x2c, 0x5b, 0x9e, 0xf8}.
    let expected_raw: [u8; 5] = [0x13, 0x2C, 0x5B, 0x9E, 0xF8];
    for max_b in [248u32, 255u32, 1023u32, 4095u32] {
        assert_eq!(backlight_step_to_sysfs_value(0, max_b), expected_raw[0]);
        for (idx, &expected) in expected_raw.iter().enumerate() {
            let step = (idx + 1) as u8;
            assert_eq!(backlight_step_to_sysfs_value(step, max_b), expected);
            assert_eq!(backlight_step_to_pwm(step), expected);
        }
        assert_eq!(backlight_step_to_sysfs_value(6, max_b), expected_raw[4]);
        assert_eq!(backlight_step_to_sysfs_value(255, max_b), expected_raw[4]);
    }

    // 3. Degenerate max_brightness == 0 must ALWAYS return 0 (never divide by zero).
    for step in [0u8, 1, 2, 3, 4, 5, 6, 255] {
        assert_eq!(backlight_step_to_sysfs_value(step, 0), 0);
    }

    // 4. Intermediate DT tables scale monotonically within 1..=min(max_brightness, 255).
    for max_b in [1u32, 2, 4, 10, 32, 100, 200, 247] {
        let ceiling = max_b.min(255) as u8;
        let mut prev = 0u8;
        for step in 1u8..=5 {
            let val = backlight_step_to_sysfs_value(step, max_b);
            assert!(
                (1..=ceiling).contains(&val),
                "max_b={max_b} step={step} produced out-of-range val={val}"
            );
            assert!(
                val >= prev,
                "max_b={max_b} step={step} non-monotonic: {val} < {prev}"
            );
            prev = val;
        }
    }
}

#[test]
fn m1_is_safe_rt_sleep_us_enforces_exact_wdog_boundaries() {
    // Below lower bound (starves SCHED_OTHER / sp16-wdog)
    assert!(!is_safe_rt_sleep_us(0));
    assert!(!is_safe_rt_sleep_us(1));
    assert!(!is_safe_rt_sleep_us(250));
    assert!(!is_safe_rt_sleep_us(499));

    // Inside bounded RT sleep window [500, 10_000] us
    assert!(is_safe_rt_sleep_us(500));
    assert!(is_safe_rt_sleep_us(501));
    assert!(is_safe_rt_sleep_us(3_000)); // Canonical Core 2 panel SPI tick
    assert!(is_safe_rt_sleep_us(9_999));
    assert!(is_safe_rt_sleep_us(10_000));

    // Above upper bound (excessive latency / jitter)
    assert!(!is_safe_rt_sleep_us(10_001));
    assert!(!is_safe_rt_sleep_us(20_000));
    assert!(!is_safe_rt_sleep_us(15_000_000));
    assert!(!is_safe_rt_sleep_us(u32::MAX));
}

#[test]
fn m1_silicon_612_survival_guards_h05_err11_red09_zero_flash_and_hard_mute() {
    // H-05 & ERR-11
    assert!(gpio_line_is_forbidden(None, 93));
    assert!(gpio_line_is_forbidden(Some("GPIO3_IO29"), -1));
    assert!(gpio_line_is_forbidden(Some("SABRESD_POWER_OFF"), -1));
    assert!(!gpio_line_is_forbidden(Some("SEL_xDSF_THRU"), 133));
    assert!(gpio_sel_dsf_thru_allowed_value(0));
    assert!(!gpio_sel_dsf_thru_allowed_value(1));

    // INV-MS-BL path guard
    assert!(is_valid_backlight_path(
        "/sys/class/backlight/pwm-backlight.1/brightness"
    ));
    assert!(!is_valid_backlight_path(
        "/sys/class/backlight/pwm-backlight.1/../backlight/brightness"
    ));

    // ZERO-FLASH
    assert_eq!(
        validate_device_path("/dev/mtd0"),
        Err(HalStatus::ForbiddenPath)
    );
    assert!(is_forbidden_device_path("/dev/mmcblk0boot0"));
    assert!(is_forbidden_device_path("/dev/subucom_spi0.0"));
    assert_eq!(validate_device_path("/dev/spidev0.1"), Ok(()));

    // CDC-SPI-32 & DAC7811 & LED clamps
    assert!(ad7147_is_forbidden_ioctl(0x4001_7006));
    assert_eq!(clamp_led_rgb(200), 74);
    assert_eq!(clamp_dimmer(0), 1);
    assert_eq!(clamp_dimmer(9), 4);
    assert_eq!(dac7811_encode_word_and_be(0), (0x1004, [0x10, 0x04]));
    assert_eq!(dac7811_encode_word_and_be(9999), (0x1CCC, [0x1C, 0xCC]));
    let s_50 = dac7811_slew_step(4.0, 3276.0, 3.0, 50.0);
    let s_fast = dac7811_slew_step(4.0, 3276.0, 3.0, 5.0);
    assert!((s_50 - s_fast).abs() < 1e-4);

    // RED-09 exact slave-first ALSA close order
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

    // CrashGuard HardMute frame CRC-16/X-25 + swab32 parity
    let plain = crash_guard_build_hard_mute_frame(false);
    assert_eq!(plain[102], 1);
    assert_eq!(plain[103], 0);
    assert_eq!(plain[119], 0xAA);
    let crc = u16::from_le_bytes([plain[124], plain[125]]);
    assert_eq!(crc, crc16_x25(&plain[..124]));

    let mut swabbed = crash_guard_build_hard_mute_frame(true);
    swab32_inplace(&mut swabbed);
    assert_eq!(swabbed, plain);
}
