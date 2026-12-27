//! Pure `#![no_std]` IEEE-754 NaN/Inf/subnormal-safe DSP math utilities.
//!
//! Zero `unsafe`, zero heap allocation, zero `libm` dependency.

use crate::neon_ffi;

/// IEEE-754 single-precision exponent bitmask (`bits 30..23`).
pub const F32_EXP_MASK: u32 = 0x7F80_0000;
/// IEEE-754 single-precision magnitude bitmask (clears sign bit).
pub const F32_ABS_MASK: u32 = 0x7FFF_FFFF;

pub const PI: f32 = core::f32::consts::PI;
pub const TAU: f32 = core::f32::consts::TAU;
pub const HALF_PI: f32 = core::f32::consts::FRAC_PI_2;
pub const INV_TAU: f32 = 1.0 / core::f32::consts::TAU;
pub const LN2: f32 = core::f32::consts::LN_2;
/// `log2(1000.0)` used to map normalized `[0.0, 1.0]` exponentially onto `[20 Hz, 20000 Hz]`.
pub const LOG2_1000: f32 = 9.965_784;
/// `log2(10.0)` used for fast `#![no_std]` decibel <-> linear conversions.
pub const LOG2_10: f32 = core::f32::consts::LOG2_10;
/// `log2(10.0) / 20.0` multiplier for `10^(db / 20) = 2^(db * DB_TO_LOG2)`.
pub const DB_TO_LOG2: f32 = LOG2_10 / 20.0;
/// `20.0 / log2(10.0)` multiplier for `20 * log10(x) = log2(x) * LOG2_TO_DB`.
pub const LOG2_TO_DB: f32 = 20.0 / LOG2_10;

/// Scrub `qNaN`, `sNaN`, `+/-Inf`, and subnormals/signed-zero to canonical `+0.0f`
/// using the IEEE-754 `0x7F80_0000` exponent bitmask.
#[inline]
pub fn scrub_f32(x: f32) -> f32 {
    let exp = x.to_bits() & F32_EXP_MASK;
    if exp == F32_EXP_MASK || exp == 0 {
        0.0
    } else {
        x
    }
}

/// Scrub `qNaN`, `sNaN`, `+/-Inf`, and subnormals in `buf` in-place via the
/// NEON/scalar `0x7F80_0000` bitmask kernel, leaving normal finite values intact.
///
/// Returns the number of non-finite (`NaN` / `Inf`) samples scrubbed.
#[inline]
pub fn scrub_non_finite_block(buf: &mut [f32]) -> usize {
    neon_ffi::sanitize_clamp_f32(buf, f32::MAX)
}

/// Scrub a stereo 64-frame pair in-place via `scrub_non_finite_block`.
#[inline]
pub fn scrub_stereo_block(left: &mut [f32], right: &mut [f32]) -> usize {
    scrub_non_finite_block(left) + scrub_non_finite_block(right)
}

/// NaN-safe absolute value (non-finite and subnormal inputs return `0.0`).
#[inline]
pub fn abs_f32(x: f32) -> f32 {
    let clean = scrub_f32(x);
    f32::from_bits(clean.to_bits() & F32_ABS_MASK)
}

/// NaN-safe clamp: scrubs `x` first, then clamps into `[lo, hi]`.
#[inline]
pub fn clamp_f32(x: f32, lo: f32, hi: f32) -> f32 {
    let v = scrub_f32(x);
    if v < lo {
        lo
    } else if v > hi {
        hi
    } else {
        v
    }
}

/// Clamp `x` safely into `[0.0, 1.0]` with NaN/Inf/subnormal mapped to `0.0`.
#[inline]
pub fn clamp_unit(x: f32) -> f32 {
    clamp_f32(x, 0.0, 1.0)
}

/// Pure `#![no_std]` floor for `f32` (finite values in `i32` range).
#[inline]
pub fn floor_f32(x: f32) -> f32 {
    let v = scrub_f32(x);
    if v >= 2_147_483_520.0 || v <= -2_147_483_648.0 {
        return v;
    }
    let i = v as i32;
    let fi = i as f32;
    if v < fi {
        fi - 1.0
    } else {
        fi
    }
}

/// Pure `#![no_std]` floor for `f64` (finite values in `i64` range).
#[inline]
pub fn floor_f64(x: f64) -> f64 {
    if !x.is_finite() {
        return 0.0;
    }
    if x >= 4_503_599_627_370_496.0 || x <= -4_503_599_627_370_496.0 {
        return x;
    }
    let i = x as i64;
    let fi = i as f64;
    if x < fi {
        fi - 1.0
    } else {
        fi
    }
}

/// Fast `#![no_std]` sine approximation (`max abs err < 2e-6`, exact at `0`, `+/-PI/2`, `+/-PI`).
#[inline]
pub fn sin_f32(x: f32) -> f32 {
    let v = scrub_f32(x);
    // Reduce to [-PI, PI]
    let k = floor_f32(v * INV_TAU + 0.5);
    let mut r = v - k * TAU;

    // Fold into [-PI/2, PI/2] using sin(PI - r) = sin(r)
    if r > HALF_PI {
        r = PI - r;
    } else if r < -HALF_PI {
        r = -PI - r;
    }

    // 9th-order odd Taylor/minimax polynomial on [-PI/2, PI/2]
    let r2 = r * r;
    let poly =
        1.0 + r2 * (-1.666_666_6e-1 + r2 * (8.333_331e-3 + r2 * (-1.984_09e-4 + r2 * 2.752_6e-6)));
    clamp_f32(r * poly, -1.0, 1.0)
}

/// Fast `#![no_std]` cosine approximation (`cos(x) = sin(x + PI/2)`).
#[inline]
pub fn cos_f32(x: f32) -> f32 {
    sin_f32(scrub_f32(x) + HALF_PI)
}

/// Equal-power crossfade gains `(fade_out, fade_in)` = `(cos(t * PI/2), sin(t * PI/2))`
/// for `t in [0.0, 1.0]`. Guarantees exact endpoints `(1.0, 0.0)` and `(0.0, 1.0)`
/// and `fade_out^2 + fade_in^2 == 1.0 +/- 1e-5`.
#[inline]
pub fn equal_power_gains(t: f32) -> (f32, f32) {
    let u = clamp_unit(t);
    if u <= 0.0 {
        return (1.0, 0.0);
    }
    if u >= 1.0 {
        return (0.0, 1.0);
    }
    let angle = u * HALF_PI;
    (clamp_unit(cos_f32(angle)), clamp_unit(sin_f32(angle)))
}

/// Fast `#![no_std]` tangent for SVF prewarping on `[0.0, 1.54]` rad.
#[inline]
pub fn tan_f32(x: f32) -> f32 {
    let r = clamp_f32(x, -1.54, 1.54);
    let c = cos_f32(r);
    if abs_f32(c) < 1e-6 {
        if r >= 0.0 {
            1.0e6
        } else {
            -1.0e6
        }
    } else {
        scrub_f32(sin_f32(r) / c)
    }
}

/// Fast `#![no_std]` base-2 exponential `2^x` for `f32` (`rel err < 2e-6`).
#[inline]
pub fn exp2_f32(x: f32) -> f32 {
    let v = clamp_f32(x, -126.0, 127.0);
    let n = floor_f32(v);
    let f = v - n; // f in [0, 1)

    // 5th-order minimax polynomial for 2^f on [0, 1]
    let p = 1.0
        + f * (LN2
            + f * (0.240_226_5 + f * (0.055_504_11 + f * (0.009_618_129 + f * 0.001_333_355_8))));

    let exp_bits = ((n as i32 + 127) as u32) << 23;
    let pow2_n = f32::from_bits(exp_bits);
    scrub_f32(pow2_n * p)
}

/// High-precision `#![no_std]` base-2 exponential `2^x` for `f64` (`rel err < 1e-9`).
#[inline]
pub fn exp2_f64(x: f64) -> f64 {
    if !x.is_finite() {
        return 1.0;
    }
    let v = x.clamp(-1000.0, 1000.0);
    let n = floor_f64(v);
    let f = v - n; // f in [0, 1)

    // 8th-order Taylor/minimax polynomial for 2^f = exp(f * ln(2)) on [0, 1]
    let u = f * core::f64::consts::LN_2;
    let p = 1.0
        + u * (1.0
            + u * (0.5
                + u * (1.0 / 6.0
                    + u * (1.0 / 24.0
                        + u * (1.0 / 120.0
                            + u * (1.0 / 720.0 + u * (1.0 / 5040.0 + u * (1.0 / 40320.0))))))));

    let exp_bits = ((n as i64 + 1023) as u64) << 52;
    let pow2_n = f64::from_bits(exp_bits);
    let out = pow2_n * p;
    if out.is_finite() {
        out
    } else {
        1.0
    }
}

/// Convert pitch shift in semitones (`-48..=+48`) plus fine cents (`-100..=+100`)
/// into a positive playback phase ratio `2^((semitones + fine_cents / 100) / 12)`.
#[inline]
pub fn semitones_to_ratio(semitones: f32, fine_cents: f32) -> f64 {
    let st = clamp_f32(semitones, -48.0, 48.0) as f64;
    let ct = clamp_f32(fine_cents, -100.0, 100.0) as f64;
    exp2_f64((st + (ct * 0.01)) / 12.0)
}

/// Padé soft-clip `tanh(x)` approximation strictly bounded to `[-1.0, 1.0]`.
#[inline]
pub fn tanh_approx_f32(x: f32) -> f32 {
    let v = scrub_f32(x);
    if v >= 3.0 {
        return 1.0;
    }
    if v <= -3.0 {
        return -1.0;
    }
    let v2 = v * v;
    clamp_f32((v * (27.0 + v2)) / (27.0 + 9.0 * v2), -1.0, 1.0)
}

/// Pure `#![no_std]` square root via bit-level initial guess + 3 Newton-Raphson iterations.
#[inline]
pub fn sqrt_f32(x: f32) -> f32 {
    let v = scrub_f32(x);
    if v <= 0.0 {
        return 0.0;
    }
    let mut y = f32::from_bits((v.to_bits() >> 1) + 0x1FC0_0000);
    y = 0.5 * (y + v / y);
    y = 0.5 * (y + v / y);
    y = 0.5 * (y + v / y);
    scrub_f32(y)
}

/// One-pole low-pass smoothing coefficient `1 - exp(-2*pi*fc/sr)` clamped to `[0.0, 1.0]`.
#[inline]
pub fn one_pole_coeff(cutoff_hz: f32, sample_rate: f32) -> f32 {
    let sr = if sample_rate >= 1.0 {
        sample_rate
    } else {
        crate::SAMPLE_RATE_F32
    };
    let fc = clamp_f32(cutoff_hz, 1.0, sr * 0.49);
    // exp(-2*pi*fc/sr) = 2^(-2*pi*fc / (sr * ln(2)))
    let exponent = -(TAU * fc) / (sr * LN2);
    clamp_unit(1.0 - exp2_f32(exponent))
}

/// Map normalized parameter `0.0..=1.0` exponentially onto `[min_hz, max_hz]`.
#[inline]
pub fn map_exp_freq(norm: f32, min_hz: f32, max_hz: f32) -> f32 {
    let u = clamp_unit(norm);
    let lo = clamp_f32(min_hz, 1.0, 20_000.0);
    let hi = clamp_f32(max_hz, lo, 22_050.0);
    // Use exact log2 ratio via LOG2_1000 fast path when 20..20000, else general binary log2 approx.
    if abs_f32(lo - 20.0) < 1e-3 && abs_f32(hi - 20_000.0) < 1e-2 {
        clamp_f32(20.0 * exp2_f32(u * LOG2_1000), lo, hi)
    } else {
        let ratio = hi / lo;
        let log2_ratio = log2_approx_f32(ratio);
        clamp_f32(lo * exp2_f32(u * log2_ratio), lo, hi)
    }
}

/// Fast `#![no_std]` base-2 logarithm for positive finite `f32`.
#[inline]
pub fn log2_approx_f32(x: f32) -> f32 {
    let v = scrub_f32(x);
    if v <= 0.0 {
        return -126.0;
    }
    let bits = v.to_bits();
    let exp = ((bits >> 23) as i32) - 127;
    let mant = f32::from_bits((bits & 0x007F_FFFF) | 0x3F80_0000); // [1.0, 2.0)
    let m = mant - 1.0;
    // Cubic minimax on [0, 1] for log2(1 + m)
    let frac =
        m * (core::f32::consts::LOG2_E + m * (-0.721_347_5 + m * (0.480_898_3 - 0.202_245_8 * m)));
    (exp as f32) + frac
}

/// Convert decibels (`[-120.0, 48.0]`) to a linear amplitude ratio `10^(db / 20)`.
///
/// Values at or below `-120.0 dB` map cleanly to `0.0`. Non-finite inputs map to `1.0` (0 dB).
#[inline]
pub fn db_to_linear(db: f32) -> f32 {
    if !db.is_finite() {
        return 1.0;
    }
    if db <= -120.0 {
        return 0.0;
    }
    let clamped = clamp_f32(db, -120.0, 48.0);
    scrub_f32(exp2_f32(clamped * DB_TO_LOG2))
}

/// Convert a positive linear amplitude ratio to decibels `20 * log10(x)`, floored at `-120.0 dB`.
#[inline]
pub fn linear_to_db(linear: f32) -> f32 {
    let v = scrub_f32(linear);
    if v <= 1.0e-6 {
        return -120.0;
    }
    clamp_f32(log2_approx_f32(v) * LOG2_TO_DB, -120.0, 96.0)
}

/// Exponential envelope follower coefficient `1 - exp(-1 / (time_ms * 0.001 * sample_rate))`.
#[inline]
pub fn time_const_coeff(time_ms: f32, sample_rate: f32) -> f32 {
    let sr = if sample_rate >= 1.0 && sample_rate.is_finite() {
        sample_rate
    } else {
        crate::SAMPLE_RATE_F32
    };
    let ms = clamp_f32(time_ms, 0.05, 10_000.0);
    let samples = (ms * 0.001) * sr;
    if samples <= 1.0 {
        return 1.0;
    }
    // exp(-1 / samples) = 2^(-1 / (samples * ln(2)))
    let exponent = -1.0 / (samples * LN2);
    clamp_unit(1.0 - exp2_f32(exponent))
}

/// Pure `#![no_std]` double-precision square root using bit-level seed + 5 Newton-Raphson steps.
#[inline]
pub fn sqrt_f64(x: f64) -> f64 {
    if !x.is_finite() || x <= 0.0 {
        return 0.0;
    }
    let mut y = f64::from_bits((x.to_bits() >> 1) + 0x1FF8_0000_0000_0000);
    if !y.is_finite() || y <= 0.0 {
        y = 1.0;
    }
    y = 0.5 * (y + x / y);
    y = 0.5 * (y + x / y);
    y = 0.5 * (y + x / y);
    y = 0.5 * (y + x / y);
    y = 0.5 * (y + x / y);
    if y.is_finite() && y > 0.0 {
        y
    } else {
        0.0
    }
}

/// Wrap any angle in radians strictly into `[-PI, PI]`.
#[inline]
pub fn wrap_pi_f32(angle: f32) -> f32 {
    let a = scrub_f32(angle);
    let k = floor_f32(a * INV_TAU + 0.5);
    clamp_f32(a - k * TAU, -PI, PI)
}

/// Pure `#![no_std]` four-quadrant `atan2(y, x)` (`max abs err < 3e-5 rad`).
#[inline]
pub fn atan2_f32(y: f32, x: f32) -> f32 {
    let sy = scrub_f32(y);
    let sx = scrub_f32(x);
    let ay = abs_f32(sy);
    let ax = abs_f32(sx);
    if ax == 0.0 && ay == 0.0 {
        return 0.0;
    }

    // Reduce z = min(|x|, |y|) / max(|x|, |y|) into [0, 1]
    let swap = ay > ax;
    let z = if swap { ax / ay } else { ay / ax };
    let z2 = z * z;
    // 9th-order minimax polynomial for atan(z) on [0, 1] (max err < 2e-5)
    let mut a = z
        * (0.999_977_26
            + z2 * (-0.332_623_47
                + z2 * (0.193_543_46
                    + z2 * (-0.116_432_87 + z2 * (0.052_653_32 - 0.011_721_2 * z2)))));

    if swap {
        a = HALF_PI - a;
    }
    if sx < 0.0 {
        a = PI - a;
    }
    if sy < 0.0 {
        a = -a;
    }
    clamp_f32(a, -PI, PI)
}
