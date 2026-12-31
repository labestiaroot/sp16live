use super::{mix_add_gain, mix_fade_stereo, soft_clip, F32_EXP_MASK};

fn is_clean_finite(x: f32) -> bool {
    let bits = x.to_bits();
    let exp = bits & F32_EXP_MASK;
    if exp == F32_EXP_MASK {
        return false;
    }
    if exp == 0 && (bits & 0x007F_FFFF) != 0 {
        return false;
    }
    true
}

fn assert_all_clean(buf: &[f32]) {
    for &sample in buf {
        assert!(
            is_clean_finite(sample),
            "dirty sample bits: {:#010x}",
            sample.to_bits()
        );
    }
}

#[test]
fn mix_add_gain_scrubs_dirty_dst_and_src_to_finite_non_subnormal() {
    let dirty = [
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::from_bits(0x0000_0001),
        f32::from_bits(0x8000_0001),
        f32::from_bits(0x007F_FFFF),
        f32::MAX,
        0.5,
        -0.25,
    ];
    let mut dst = dirty;
    let src = dirty;

    mix_add_gain(&mut dst, &src, 1.0);
    assert_all_clean(&dst);

    mix_add_gain(&mut dst, &src, f32::NAN);
    assert_all_clean(&dst);
    mix_add_gain(&mut dst, &src, f32::INFINITY);
    assert_all_clean(&dst);
    mix_add_gain(&mut dst, &src, f32::from_bits(0x0000_0001));
    assert_all_clean(&dst);
}

#[test]
fn mix_add_gain_zero_or_nonfinite_gain_scrubs_dirty_dst_in_place() {
    let dirty = [
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::from_bits(0x0000_0001),
        f32::from_bits(0x8000_0001),
        f32::from_bits(0x007F_FFFF),
        f32::MAX,
        0.5,
        -0.25,
    ];
    let src = [0.25f32; 9];
    let gains = [
        0.0f32,
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::from_bits(0x0000_0001),
        f32::from_bits(0x8000_0001),
    ];

    for gain in gains {
        let mut dst = dirty;
        mix_add_gain(&mut dst, &src, gain);
        assert_all_clean(&dst);
        assert_eq!(dst[0].to_bits(), 0);
        assert_eq!(dst[1].to_bits(), 0);
        assert_eq!(dst[2].to_bits(), 0);
        assert_eq!(dst[3].to_bits(), 0);
        assert_eq!(dst[4].to_bits(), 0);
        assert_eq!(dst[5].to_bits(), 0);
        assert_eq!(dst[6], f32::MAX);
        assert_eq!(dst[7], 0.5);
        assert_eq!(dst[8], -0.25);
    }
}

#[test]
fn mix_fade_stereo_scrubs_dirty_stereo_inputs_to_finite_non_subnormal() {
    let dirty = [
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::from_bits(0x0000_0001),
        f32::from_bits(0x8000_0001),
        f32::from_bits(0x007F_FFFF),
        f32::MAX,
        -f32::MAX,
        0.25,
    ];
    let mut dst_l = dirty;
    let mut dst_r = dirty;
    let src_l = dirty;
    let src_r = dirty;

    mix_fade_stereo(&mut dst_l, &mut dst_r, &src_l, &src_r, 1.0, -1.0);
    assert_all_clean(&dst_l);
    assert_all_clean(&dst_r);

    mix_fade_stereo(&mut dst_l, &mut dst_r, &src_l, &src_r, f32::NAN, f32::NAN);
    assert_all_clean(&dst_l);
    assert_all_clean(&dst_r);

    mix_fade_stereo(
        &mut dst_l,
        &mut dst_r,
        &src_l,
        &src_r,
        f32::NEG_INFINITY,
        f32::INFINITY,
    );
    assert_all_clean(&dst_l);
    assert_all_clean(&dst_r);

    mix_fade_stereo(
        &mut dst_l,
        &mut dst_r,
        &src_l,
        &src_r,
        f32::from_bits(0x0000_0001),
        f32::from_bits(0x8000_0001),
    );
    assert_all_clean(&dst_l);
    assert_all_clean(&dst_r);
}

#[test]
fn soft_clip_min_positive_with_small_drive_produces_zero_not_subnormal() {
    // 5 samples exercise the NEON block (first 4) and the scalar tail (last).
    // f32::MIN_POSITIVE * 0.1f is subnormal; scrubbing must collapse it to +0.0.
    let mut buf = [f32::MIN_POSITIVE; 5];

    soft_clip(&mut buf, 0.1);

    assert_all_clean(&buf);
    for &sample in &buf {
        assert_eq!(sample.to_bits(), 0);
        assert_eq!(sample, 0.0);
    }
}
