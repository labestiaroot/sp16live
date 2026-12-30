//! Pre-bare-metal Red-Team Round 4 C-FFI regression suite for `sp16_hal_sys::alsa_advance_ptr`.
//!
//! Verifies overflow-safe modular ring-pointer advancement across zero boundary,
//! 32-bit ARMv7 ALSA boundaries, `u64::MAX` boundaries, unnormalized inputs, and
//! multi-period soak execution against exact `u128` reference arithmetic.

use sp16_hal_sys::alsa_advance_ptr;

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
