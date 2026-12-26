#![no_std]
#![deny(unsafe_code)]

mod neon_ffi;

pub use neon_ffi::NeonBiquad;

pub const DSF_SEND_GAIN: f32 = 0.5;
pub const DSF_RETURN_GAIN: f32 = -2.1672;
pub const BLOCK_FRAMES: usize = 64;

#[repr(C, align(16))]
#[derive(Copy, Clone, Debug)]
pub struct Block64Stereo {
    pub left: [f32; BLOCK_FRAMES],
    pub right: [f32; BLOCK_FRAMES],
}

impl Block64Stereo {
    #[inline]
    pub const fn silent() -> Self {
        Self {
            left: [0.0; BLOCK_FRAMES],
            right: [0.0; BLOCK_FRAMES],
        }
    }

    #[inline]
    pub fn sanitize_clamp(&mut self, limit: f32) -> usize {
        sanitize_clamp(&mut self.left, limit) + sanitize_clamp(&mut self.right, limit)
    }

    #[inline]
    pub fn peak_abs(&self) -> f32 {
        let l = peak_abs(&self.left);
        let r = peak_abs(&self.right);
        if l >= r {
            l
        } else {
            r
        }
    }
}

impl Default for Block64Stereo {
    fn default() -> Self {
        Self::silent()
    }
}

/// Enable ARMv7 VFPv3 `FPSCR.FZ | FPSCR.DN` (`0x0300_0000`) on RT threads.
#[inline]
pub fn set_fpscr_fz_dn() -> u32 {
    neon_ffi::set_fpscr_fz_dn()
}

/// Replace `qNaN`, `sNaN`, `+/-Inf`, and subnormals with `+0.0f` and clamp to `[-limit, limit]`.
#[inline]
pub fn sanitize_clamp(buf: &mut [f32], limit: f32) -> usize {
    neon_ffi::sanitize_clamp_f32(buf, limit)
}

/// NaN-safe peak absolute amplitude across `buf`.
#[inline]
pub fn peak_abs(buf: &[f32]) -> f32 {
    neon_ffi::peak_abs_f32(buf)
}

/// Accumulate `dst[i] += src[i] * gain`.
#[inline]
pub fn mix_add_gain(dst: &mut [f32], src: &[f32], gain: f32) {
    neon_ffi::mix_add_gain_f32(dst, src, gain);
}

/// Linearly faded stereo accumulation from `gain_start` to `gain_end`.
#[inline]
pub fn mix_fade_stereo(
    dst_l: &mut [f32],
    dst_r: &mut [f32],
    src_l: &[f32],
    src_r: &[f32],
    gain_start: f32,
    gain_end: f32,
) {
    neon_ffi::mix_fade_stereo_f32(dst_l, dst_r, src_l, src_r, gain_start, gain_end);
}

/// In-place NaN-safe smooth soft clipper bounded to `[-1.0, 1.0]`.
#[inline]
pub fn soft_clip(buf: &mut [f32], drive: f32) {
    neon_ffi::soft_clip_f32(buf, drive);
}

/// Apply Prophet-6 DSF send attenuation (`0.5f`) with NaN/subnormal scrub.
#[inline]
pub fn dsf_condition_send(input: &[f32], output: &mut [f32]) {
    neon_ffi::dsf_condition_send_f32(input, output);
}

/// Apply Prophet-6 DSF return gain recovery + 180-deg invert (`-2.1672f`).
#[inline]
pub fn dsf_condition_return(input: &[f32], output: &mut [f32]) {
    neon_ffi::dsf_condition_return_f32(input, output);
}

/// Process a Direct Form II Transposed biquad filter block with NaN/subnormal scrub.
#[inline]
pub fn biquad_process(state: &mut NeonBiquad, buf: &mut [f32]) {
    neon_ffi::biquad_block_f32(state, buf);
}

/// 4-point cubic Hermite fractional resampler returning `(frames_written, end_pos)`.
#[inline]
pub fn resample_hermite(
    src: &[f32],
    dst: &mut [f32],
    start_pos: f64,
    ratio: f64,
) -> (usize, f64) {
    neon_ffi::resample_hermite_f32(src, dst, start_pos, ratio)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn abs_f32(x: f32) -> f32 {
        f32::from_bits(x.to_bits() & 0x7FFF_FFFF)
    }

    #[test]
    fn sanitize_clamp_scrubs_qnan_snan_inf_and_subnormals() {
        let qnan = f32::from_bits(0x7FC0_0001);
        let snan = f32::from_bits(0x7F80_0001);
        let subnormal = f32::from_bits(0x0000_0001);
        let mut buf = [
            qnan,
            snan,
            f32::INFINITY,
            f32::NEG_INFINITY,
            subnormal,
            -2.5,
            0.75,
            3.25,
        ];

        let nf = sanitize_clamp(&mut buf, 1.0);
        assert_eq!(nf, 4);
        assert_eq!(buf[0].to_bits(), 0);
        assert_eq!(buf[1].to_bits(), 0);
        assert_eq!(buf[2].to_bits(), 0);
        assert_eq!(buf[3].to_bits(), 0);
        assert_eq!(buf[4].to_bits(), 0);
        assert_eq!(buf[5], -1.0);
        assert_eq!(buf[6], 0.75);
        assert_eq!(buf[7], 1.0);
        assert_eq!(peak_abs(&buf), 1.0);
    }

    #[test]
    fn dsf_conditioning_applies_send_half_and_inverted_return_gain() {
        let input = [1.0f32, -0.5, f32::NAN, 0.25];
        let mut send = [0.0f32; 4];
        let mut ret = [0.0f32; 4];

        dsf_condition_send(&input, &mut send);
        dsf_condition_return(&input, &mut ret);

        assert!(abs_f32(send[0] - 0.5) < 1e-6);
        assert!(abs_f32(send[1] + 0.25) < 1e-6);
        assert_eq!(send[2].to_bits(), 0);
        assert!(abs_f32(send[3] - 0.125) < 1e-6);

        assert!(abs_f32(ret[0] - DSF_RETURN_GAIN) < 1e-5);
        assert!(abs_f32(ret[1] - (-0.5 * DSF_RETURN_GAIN)) < 1e-5);
        assert_eq!(ret[2].to_bits(), 0);
    }

    #[test]
    fn biquad_and_hermite_remain_finite() {
        let mut bq = NeonBiquad {
            b0: 0.5,
            b1: 0.5,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
            z1: 0.0,
            z2: 0.0,
        };
        let mut sig = [f32::NAN, 1.0, 1.0, 1.0];
        biquad_process(&mut bq, &mut sig);
        for s in sig {
            assert!(s.is_finite());
        }

        let src = [0.0f32, 0.25, 0.5, 0.75, 1.0];
        let mut dst = [0.0f32; 4];
        let (written, end_pos) = resample_hermite(&src, &mut dst, 0.0, 1.0);
        assert_eq!(written, 4);
        assert!((end_pos - 4.0) * (end_pos - 4.0) < 1e-12);
        assert!(abs_f32(dst[2] - 0.5) < 1e-5);
    }
}
