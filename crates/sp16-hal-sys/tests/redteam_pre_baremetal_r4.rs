//! Pre-bare-metal Red-Team Round 4 C-FFI regression suite for `sp16_hal_sys::alsa_advance_ptr`.
//!
//! Verifies overflow-safe modular ring-pointer advancement across zero boundary,
//! 32-bit ARMv7 ALSA boundaries, `u64::MAX` boundaries, unnormalized inputs, and
//! multi-period soak execution against exact `u128` reference arithmetic.

use sp16_hal_sys::{
    alsa_advance_ptr, backlight_step_to_sysfs_value, hw_parse_thermal_millic_buf,
    is_valid_next_target, write_next_target, HalStatus, HwAlsa, HwDac, HwDisplay, HwPanel, HwStrip,
    SysDynLib,
};

#[inline]
fn expected_mod(cur: u64, delta: u64, boundary: u64) -> u64 {
    if boundary == 0 {
        return 0;
    }
    let sum = u128::from(cur) + u128::from(delta);
    let rem = sum % u128::from(boundary);
    u64::try_from(rem).unwrap_or(0)
}

#[test]
fn rt4_alsa_advance_ptr_zero_boundary_safe() {
    let inputs = [
        0u64,
        1,
        16,
        128,
        4096,
        0x4000_0000,
        u64::from(u32::MAX),
        u64::MAX - 1,
        u64::MAX,
    ];

    for cur in inputs {
        for delta in inputs {
            assert_eq!(
                alsa_advance_ptr(cur, delta, 0),
                0,
                "boundary == 0 must safely return 0 for cur={cur}, delta={delta}"
            );
        }
    }
}

#[test]
fn rt4_alsa_advance_ptr_armv7_u32_boundary_no_overflow() {
    let armv7_boundary = 0x4000_0000u64;
    assert_eq!(
        alsa_advance_ptr(armv7_boundary - 16, 64, armv7_boundary),
        48
    );
    assert_eq!(
        alsa_advance_ptr(armv7_boundary - 16, 64, armv7_boundary),
        expected_mod(armv7_boundary - 16, 64, armv7_boundary)
    );
    assert_eq!(alsa_advance_ptr(armv7_boundary - 1, 1, armv7_boundary), 0);
    assert_eq!(
        alsa_advance_ptr(armv7_boundary - 128, 256, armv7_boundary),
        128
    );

    let u32_max_boundary = u64::from(u32::MAX);
    assert_eq!(
        alsa_advance_ptr(u32_max_boundary - 16, 64, u32_max_boundary),
        48
    );

    let cur = u32_max_boundary - 3;
    let delta = u32_max_boundary - 5;
    let expected = expected_mod(cur, delta, u32_max_boundary);
    assert_eq!(alsa_advance_ptr(cur, delta, u32_max_boundary), expected);

    let edge_cases = [
        (u32_max_boundary - 1, u32_max_boundary - 1, u32_max_boundary),
        (u32_max_boundary - 1, 1, u32_max_boundary),
        (u32_max_boundary - 128, 256, u32_max_boundary),
        (0, u32_max_boundary, u32_max_boundary),
    ];
    for (c, d, b) in edge_cases {
        let got = alsa_advance_ptr(c, d, b);
        let exp = expected_mod(c, d, b);
        assert_eq!(got, exp, "cur={c}, delta={d}, boundary={b}");
        assert!(got < b, "result {got} must be strictly less than {b}");
    }
}

#[test]
fn rt4_alsa_advance_ptr_u64_max_no_overflow() {
    let cases = [
        (u64::MAX - 7, u64::MAX - 11, u64::MAX),
        (u64::MAX - 1, u64::MAX - 1, u64::MAX),
        (u64::MAX, u64::MAX, u64::MAX),
        (u64::MAX - 1, 2, u64::MAX),
        (u64::MAX / 2 + 1, u64::MAX / 2 + 1, u64::MAX),
        (u64::MAX, 1, u64::MAX - 1),
        (u64::MAX - 3, u64::MAX - 5, u64::MAX - 1),
        (u64::MAX - 16, 64, u64::MAX),
    ];

    for (cur, delta, boundary) in cases {
        let got = alsa_advance_ptr(cur, delta, boundary);
        let exp = expected_mod(cur, delta, boundary);
        assert_eq!(
            got, exp,
            "u64 overflow parity failed for cur={cur}, delta={delta}, boundary={boundary}"
        );
        assert!(
            got < boundary,
            "result {got} must be strictly less than boundary={boundary}"
        );
    }
}

#[test]
fn rt4_alsa_advance_ptr_unnormalized_inputs_and_multi_period_soak() {
    let unnormalized_cases = [
        (4096u64, 128u64, 4096u64),
        (4096 * 3 + 17, 4096 * 5 + 29, 4096),
        (u64::MAX, 4096 * 2 + 13, 4096),
        (4096 * 7 + 5, u64::MAX, 4096),
        (u64::MAX, u64::MAX, 4096),
        (u64::MAX, u64::MAX, 1),
        (0x4000_0000 * 3 + 99, 0x4000_0000 * 2 + 45, 0x4000_0000),
        (
            u64::from(u32::MAX) + 77,
            u64::from(u32::MAX) + 33,
            u64::from(u32::MAX),
        ),
    ];

    for (cur, delta, boundary) in unnormalized_cases {
        let got = alsa_advance_ptr(cur, delta, boundary);
        let exp = expected_mod(cur, delta, boundary);
        assert_eq!(
            got, exp,
            "unnormalized input failed for cur={cur}, delta={delta}, boundary={boundary}"
        );
        assert!(got < boundary);
    }

    let boundary = 4096u64;
    let period_frames = 128u64;
    let mut ptr = 0u64;

    for step in 1u64..=10_000 {
        let next = alsa_advance_ptr(ptr, period_frames, boundary);
        let exp_step = expected_mod(ptr, period_frames, boundary);
        let exp_total =
            u64::try_from((u128::from(step) * u128::from(period_frames)) % u128::from(boundary))
                .unwrap_or(0);
        assert_eq!(
            next, exp_step,
            "step={step}: step recurrence mismatch (ptr={ptr})"
        );
        assert_eq!(
            next, exp_total,
            "step={step}: cumulative modular invariant mismatch"
        );
        assert!(next < boundary);
        ptr = next;
    }
}

#[test]
fn c46_alsa_xrun_hw_ptr_relative_prefill_advances_cleanly() {
    let boundary = 441_600u64;
    let buffer_frames = 1_024u64;
    let hw_ptrs = [441_000u64, boundary - 64, 0];
    let prefills = [192u64, 256u64];

    for hw_ptr in hw_ptrs {
        assert!(hw_ptr < boundary);
        for prefill_frames in prefills {
            let new_hw_ptr = alsa_advance_ptr(hw_ptr, prefill_frames, boundary);
            assert_eq!(
                new_hw_ptr,
                expected_mod(hw_ptr, prefill_frames, boundary),
                "hw_ptr={hw_ptr} prefill={prefill_frames}"
            );
            assert!(new_hw_ptr < boundary);

            let used = (new_hw_ptr + boundary - hw_ptr) % boundary;
            assert_eq!(
                used, prefill_frames,
                "wrap-around distance must equal prefill for hw_ptr={hw_ptr} prefill={prefill_frames}"
            );
            let avail = buffer_frames - used;
            assert_eq!(avail, buffer_frames - prefill_frames);
            assert!(
                avail > 0,
                "avail={avail} must stay positive for prefill={prefill_frames}"
            );
        }
    }

    assert_eq!(alsa_advance_ptr(441_000, 192, boundary), 441_192);
    assert_eq!(alsa_advance_ptr(441_000, 256, boundary), 441_256);
    assert_eq!(alsa_advance_ptr(boundary - 64, 192, boundary), 128);
    assert_eq!(alsa_advance_ptr(boundary - 64, 256, boundary), 192);
    assert_eq!(alsa_advance_ptr(0, 192, boundary), 192);
    assert_eq!(alsa_advance_ptr(0, 256, boundary), 256);
}

#[test]
fn c46_hal_sys_error_and_status_branches_coverage() {
    // All HalStatus variants and fail-closed unknown mappings.
    assert_eq!(HalStatus::Ok as i32, 0);
    assert_eq!(HalStatus::from_raw(0), HalStatus::Ok);
    assert_eq!(HalStatus::from_raw(-1), HalStatus::InvalidArg);
    assert_eq!(HalStatus::from_raw(-2), HalStatus::ForbiddenPath);
    assert_eq!(HalStatus::from_raw(-3), HalStatus::Unsupported);
    assert_eq!(HalStatus::from_raw(-4), HalStatus::SysError);
    assert_eq!(HalStatus::from_raw(-5), HalStatus::Timeout);
    assert_eq!(HalStatus::from_raw(-6), HalStatus::SysError);
    assert_eq!(HalStatus::from_raw(i32::MIN), HalStatus::SysError);

    let long_path = format!("/tmp/{}", "p".repeat(600));
    let long_600_dev = format!("/dev/{}", "x".repeat(600));
    let long_token = "t".repeat(200);

    // SysDynLib::open guards and loader failure.
    assert_eq!(
        SysDynLib::open("", false).err(),
        Some(HalStatus::InvalidArg)
    );
    assert_eq!(
        SysDynLib::open(&long_600_dev, true).err(),
        Some(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        SysDynLib::open("/dev/spidev0.1\0", false).err(),
        Some(HalStatus::ForbiddenPath)
    );
    for forbidden in [
        "/dev/mtd0",
        "/dev/ubi0",
        "/dev/mmcblk0",
        concat!("/dev/", "watchdog"),
        "/dev/mem",
    ] {
        assert_eq!(
            SysDynLib::open(forbidden, false).err(),
            Some(HalStatus::ForbiddenPath),
            "SysDynLib should reject {forbidden}"
        );
    }
    assert_eq!(
        SysDynLib::open("/nonexistent_sp16_r4_lib.so", false).err(),
        Some(HalStatus::SysError)
    );

    // HwDisplay::open guards (drm and fb paths).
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
        HwDisplay::open(None, Some(concat!("/dev/", "watchdog"))).err(),
        Some(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        HwDisplay::open(Some(&long_600_dev), None).err(),
        Some(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        HwDisplay::open(None, Some(&long_600_dev)).err(),
        Some(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        HwDisplay::open(Some("/dev/dri/card0\0junk"), None).err(),
        Some(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        HwDisplay::open(
            Some("/nonexistent_sp16_r4_drm"),
            Some("/nonexistent_sp16_r4_fb")
        )
        .err(),
        Some(HalStatus::SysError)
    );
    assert!(matches!(
        HwDisplay::open(None, None),
        Ok(_) | Err(HalStatus::SysError)
    ));

    // HwPanel::open guards and H-05 chip/line resolution.
    assert_eq!(
        HwPanel::open(Some(""), Some("/dev/gpiochip4"), 31).err(),
        Some(HalStatus::InvalidArg)
    );
    assert_eq!(
        HwPanel::open(Some("/dev/spidev0.1"), Some(""), 31).err(),
        Some(HalStatus::InvalidArg)
    );
    assert_eq!(
        HwPanel::open(Some(&long_600_dev), None, 31).err(),
        Some(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        HwPanel::open(Some("/dev/subucom_spi0.0"), None, 31).err(),
        Some(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        HwPanel::open(Some("/dev/spidev0.1\0"), None, 31).err(),
        Some(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        HwPanel::open(
            Some("/dev/spidev0.1"),
            Some(concat!("/dev/", "watchdog")),
            31
        )
        .err(),
        Some(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        HwPanel::open(None, None, u32::MAX).err(),
        Some(HalStatus::InvalidArg)
    );
    assert_eq!(
        HwPanel::open(None, None, 93).err(),
        Some(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        HwPanel::open(None, Some("/dev/gpiochip2"), 29).err(),
        Some(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        HwPanel::open(
            Some("/nonexistent_sp16_r4_panel_spi"),
            Some("/nonexistent_sp16_r4_panel_gpio"),
            31
        )
        .err(),
        Some(HalStatus::SysError)
    );

    // HwStrip::open guards.
    assert_eq!(HwStrip::open(Some("")).err(), Some(HalStatus::InvalidArg));
    assert_eq!(
        HwStrip::open(Some(&long_600_dev)).err(),
        Some(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        HwStrip::open(Some("/dev/mtd0")).err(),
        Some(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        HwStrip::open(Some("/dev/spidev2.0\0")).err(),
        Some(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        HwStrip::open(Some("/nonexistent_sp16_r4_strip")).err(),
        Some(HalStatus::SysError)
    );

    // HwDac::open guards and H-05 chip/line resolution.
    assert_eq!(
        HwDac::open(Some(""), None, 5).err(),
        Some(HalStatus::InvalidArg)
    );
    assert_eq!(
        HwDac::open(None, Some(""), 5).err(),
        Some(HalStatus::InvalidArg)
    );
    assert_eq!(
        HwDac::open(Some(&long_600_dev), None, 5).err(),
        Some(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        HwDac::open(Some("/dev/subucom_spi0.0"), None, 5).err(),
        Some(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        HwDac::open(Some("/dev/spidev4.0\0"), None, 5).err(),
        Some(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        HwDac::open(
            Some("/dev/spidev4.0"),
            Some(concat!("/dev/", "watchdog")),
            5
        )
        .err(),
        Some(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        HwDac::open(None, None, u32::MAX).err(),
        Some(HalStatus::InvalidArg)
    );
    assert_eq!(
        HwDac::open(None, None, 93).err(),
        Some(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        HwDac::open(None, Some("/dev/gpiochip2"), 29).err(),
        Some(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        HwDac::open(
            Some("/nonexistent_sp16_r4_dac_spi"),
            Some("/nonexistent_sp16_r4_dac_gpio"),
            5
        )
        .err(),
        Some(HalStatus::SysError)
    );

    // HwAlsa (HwAudio) parser/open argument guards.
    assert_eq!(HwAlsa::parse_cards_buf("", "ak4458audio"), None);
    assert_eq!(HwAlsa::find_card_by_name(""), None);
    assert_eq!(HwAlsa::find_card_by_name(&long_token), None);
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
    assert_eq!(
        HwAlsa::open_tdm16(44_100, 64, 4).err(),
        Some(HalStatus::SysError)
    );

    // Backlight step-to-sysfs mapping clamps and adaptive max_brightness tables.
    assert_eq!(backlight_step_to_sysfs_value(0, 5), 1);
    assert_eq!(backlight_step_to_sysfs_value(1, 5), 1);
    assert_eq!(backlight_step_to_sysfs_value(5, 5), 5);
    assert_eq!(backlight_step_to_sysfs_value(6, 5), 5);
    assert_eq!(backlight_step_to_sysfs_value(255, 5), 5);
    assert_eq!(backlight_step_to_sysfs_value(0, 0), 0);
    assert_eq!(backlight_step_to_sysfs_value(5, 0), 0);
    assert_eq!(backlight_step_to_sysfs_value(3, 1), 1);
    assert_eq!(backlight_step_to_sysfs_value(1, 255), 0x13);
    assert_eq!(backlight_step_to_sysfs_value(2, 255), 0x2c);
    assert_eq!(backlight_step_to_sysfs_value(3, 255), 0x5b);
    assert_eq!(backlight_step_to_sysfs_value(4, 255), 0x9e);
    assert_eq!(backlight_step_to_sysfs_value(5, 255), 0xf8);
    assert_eq!(backlight_step_to_sysfs_value(1, 100), 7);
    assert_eq!(backlight_step_to_sysfs_value(5, 100), 97);
    assert_eq!(backlight_step_to_sysfs_value(2, 248), 0x2c);
    assert_eq!(backlight_step_to_sysfs_value(2, 1000), 0x2c);

    // Thermal millidegree parser: valid scaling and all rejection branches.
    assert_eq!(hw_parse_thermal_millic_buf("0"), Ok(0));
    assert_eq!(hw_parse_thermal_millic_buf(" 42500\n"), Ok(42_500));
    assert_eq!(hw_parse_thermal_millic_buf("43"), Ok(43_000));
    assert_eq!(hw_parse_thermal_millic_buf("-15"), Ok(-15_000));
    assert_eq!(hw_parse_thermal_millic_buf("150000"), Ok(150_000));
    assert_eq!(hw_parse_thermal_millic_buf("-50000"), Ok(-50_000));
    for bad in [
        "",
        "   \t\r\n",
        "-",
        "+",
        "not-a-number",
        "999",
        "150001",
        "-50001",
    ] {
        assert_eq!(
            hw_parse_thermal_millic_buf(bad),
            Err(HalStatus::InvalidArg),
            "thermal parser should reject {bad:?}"
        );
    }

    // write_next_target invalid path/target/forbidden branches plus target validator.
    assert!(!is_valid_next_target(""));
    assert!(!is_valid_next_target("../menu"));
    assert!(!is_valid_next_target("menu\0"));
    assert!(!is_valid_next_target(&long_token));
    assert!(is_valid_next_target("menu"));
    assert!(is_valid_next_target("poweroff"));
    assert_eq!(write_next_target("", "menu"), Err(HalStatus::InvalidArg));
    assert_eq!(
        write_next_target(&long_path, "menu"),
        Err(HalStatus::InvalidArg)
    );
    assert_eq!(
        write_next_target("/tmp/sp16_next\0x", "menu"),
        Err(HalStatus::InvalidArg)
    );
    assert_eq!(
        write_next_target("/tmp/sp16_next", ""),
        Err(HalStatus::InvalidArg)
    );
    assert_eq!(
        write_next_target("/tmp/sp16_next", "menu\0"),
        Err(HalStatus::InvalidArg)
    );
    assert_eq!(
        write_next_target("/tmp/sp16_next", "../bad"),
        Err(HalStatus::InvalidArg)
    );
    assert_eq!(
        write_next_target("/tmp/sp16_next", "MENU"),
        Err(HalStatus::InvalidArg)
    );
    assert_eq!(
        write_next_target("/tmp/sp16_next", &long_token),
        Err(HalStatus::InvalidArg)
    );
    assert_eq!(
        write_next_target("/dev/mtd0", "menu"),
        Err(HalStatus::ForbiddenPath)
    );
    assert_eq!(
        write_next_target(
            &format!("/nonexistent_sp16_r4_dir_{}/next", std::process::id()),
            "menu"
        ),
        Err(HalStatus::SysError)
    );
}
