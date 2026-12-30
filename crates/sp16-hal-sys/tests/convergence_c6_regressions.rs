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
    hw_gpio_set_output_line, HalStatus,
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
