#![allow(unsafe_code)]

#[repr(C)]
#[derive(Copy, Clone, PartialEq, Debug, Default)]
pub struct NeonBiquad {
    pub b0: f32,
    pub b1: f32,
    pub b2: f32,
    pub a1: f32,
    pub a2: f32,
    pub z1: f32,
    pub z2: f32,
}

extern "C" {
    fn sp16_neon_set_fpscr_fz_dn() -> u32;
    fn sp16_neon_sanitize_clamp_f32(buf: *mut f32, len: usize, limit: f32) -> usize;
    fn sp16_neon_peak_abs_f32(buf: *const f32, len: usize) -> f32;
    fn sp16_neon_mix_add_gain_f32(dst: *mut f32, src: *const f32, len: usize, gain: f32);
    fn sp16_neon_mix_fade_stereo_f32(
        dst_l: *mut f32,
        dst_r: *mut f32,
        src_l: *const f32,
        src_r: *const f32,
        frames: usize,
        gain_start: f32,
        gain_end: f32,
    );
    fn sp16_neon_soft_clip_f32(buf: *mut f32, len: usize, drive: f32);
    fn sp16_neon_dsf_condition_f32(
        in_send: *const f32,
        out_send: *mut f32,
        in_ret: *const f32,
        out_ret: *mut f32,
        len: usize,
    );
    fn sp16_neon_biquad_block_f32(st: *mut NeonBiquad, buf: *mut f32, len: usize);
    fn sp16_neon_biquad_stereo_block_f32(
        st_l: *mut NeonBiquad,
        st_r: *mut NeonBiquad,
        buf_l: *mut f32,
        buf_r: *mut f32,
        len: usize,
    );
    fn sp16_neon_biquad_quad_block_f32(
        states: *mut NeonBiquad,
        ch0: *mut f32,
        ch1: *mut f32,
        ch2: *mut f32,
        ch3: *mut f32,
        len: usize,
    );
    fn sp16_neon_hermite_interp_f32(y0: f32, y1: f32, y2: f32, y3: f32, t: f32) -> f32;
    fn sp16_neon_resample_hermite_f32(
        src: *const f32,
        src_len: usize,
        dst: *mut f32,
        dst_len: usize,
        start_pos: f64,
        ratio: f64,
        out_end_pos: *mut f64,
    ) -> usize;
    fn sp16_neon_resample_hermite_block_f32(
        src: *const f32,
        src_len: usize,
        dst: *mut f32,
        dst_len: usize,
        start_pos: f64,
        ratio: f64,
        out_end_pos: *mut f64,
    ) -> usize;
    fn sp16_neon_resample_sinc16_block_f32(
        src: *const f32,
        src_len: usize,
        dst: *mut f32,
        dst_len: usize,
        start_pos: f64,
        ratio: f64,
        out_end_pos: *mut f64,
    ) -> usize;
}

pub(crate) fn set_fpscr_fz_dn() -> u32 {
    // SAFETY: Configures thread-local ARMv7 VFPv3 FPSCR FZ|DN bits (no-op on non-ARM).
    unsafe { sp16_neon_set_fpscr_fz_dn() }
}

pub(crate) fn sanitize_clamp_f32(buf: &mut [f32], limit: f32) -> usize {
    // SAFETY: buf is valid for buf.len() mutable f32 elements.
    unsafe { sp16_neon_sanitize_clamp_f32(buf.as_mut_ptr(), buf.len(), limit) }
}

pub(crate) fn peak_abs_f32(buf: &[f32]) -> f32 {
    // SAFETY: buf is valid for buf.len() readable f32 elements.
    unsafe { sp16_neon_peak_abs_f32(buf.as_ptr(), buf.len()) }
}

pub(crate) fn mix_add_gain_f32(dst: &mut [f32], src: &[f32], gain: f32) {
    let len = dst.len().min(src.len());
    // SAFETY: Both slices have at least len valid elements and do not alias mutably.
    unsafe { sp16_neon_mix_add_gain_f32(dst.as_mut_ptr(), src.as_ptr(), len, gain) }
}

pub(crate) fn mix_fade_stereo_f32(
    dst_l: &mut [f32],
    dst_r: &mut [f32],
    src_l: &[f32],
    src_r: &[f32],
    gain_start: f32,
    gain_end: f32,
) {
    let frames = dst_l
        .len()
        .min(dst_r.len())
        .min(src_l.len())
        .min(src_r.len());
    // SAFETY: All four slices have at least frames valid elements.
    unsafe {
        sp16_neon_mix_fade_stereo_f32(
            dst_l.as_mut_ptr(),
            dst_r.as_mut_ptr(),
            src_l.as_ptr(),
            src_r.as_ptr(),
            frames,
            gain_start,
            gain_end,
        );
    }
}

pub(crate) fn soft_clip_f32(buf: &mut [f32], drive: f32) {
    // SAFETY: buf is valid for buf.len() mutable f32 elements.
    unsafe { sp16_neon_soft_clip_f32(buf.as_mut_ptr(), buf.len(), drive) }
}

pub(crate) fn dsf_condition_send_f32(input: &[f32], output: &mut [f32]) {
    let len = input.len().min(output.len());
    // SAFETY: input and output have at least len valid elements; return pointers are NULL.
    unsafe {
        sp16_neon_dsf_condition_f32(
            input.as_ptr(),
            output.as_mut_ptr(),
            core::ptr::null(),
            core::ptr::null_mut(),
            len,
        );
    }
}

pub(crate) fn dsf_condition_return_f32(input: &[f32], output: &mut [f32]) {
    let len = input.len().min(output.len());
    // SAFETY: input and output have at least len valid elements; send pointers are NULL.
    unsafe {
        sp16_neon_dsf_condition_f32(
            core::ptr::null(),
            core::ptr::null_mut(),
            input.as_ptr(),
            output.as_mut_ptr(),
            len,
        );
    }
}

pub(crate) fn biquad_block_f32(state: &mut NeonBiquad, buf: &mut [f32]) {
    // SAFETY: state points to an initialized NeonBiquad and buf has buf.len() elements.
    unsafe { sp16_neon_biquad_block_f32(state, buf.as_mut_ptr(), buf.len()) }
}

pub(crate) fn biquad_stereo_block_f32(
    st_l: &mut NeonBiquad,
    st_r: &mut NeonBiquad,
    buf_l: &mut [f32],
    buf_r: &mut [f32],
) {
    let len = buf_l.len().min(buf_r.len());
    // SAFETY: Both biquad states are valid and both slices have at least len mutable elements.
    unsafe {
        sp16_neon_biquad_stereo_block_f32(st_l, st_r, buf_l.as_mut_ptr(), buf_r.as_mut_ptr(), len);
    }
}

pub(crate) fn biquad_quad_block_f32(
    states: &mut [NeonBiquad; 4],
    ch0: &mut [f32],
    ch1: &mut [f32],
    ch2: &mut [f32],
    ch3: &mut [f32],
) {
    let len = ch0.len().min(ch1.len()).min(ch2.len()).min(ch3.len());
    // SAFETY: states has 4 initialized NeonBiquad entries and all 4 slices have >= len elements.
    unsafe {
        sp16_neon_biquad_quad_block_f32(
            states.as_mut_ptr(),
            ch0.as_mut_ptr(),
            ch1.as_mut_ptr(),
            ch2.as_mut_ptr(),
            ch3.as_mut_ptr(),
            len,
        );
    }
}

pub(crate) fn hermite_interp_f32(y0: f32, y1: f32, y2: f32, y3: f32, t: f32) -> f32 {
    // SAFETY: Pure scalar/value C11 math routine with zero pointers or shared state.
    unsafe { sp16_neon_hermite_interp_f32(y0, y1, y2, y3, t) }
}

pub(crate) fn resample_hermite_f32(
    src: &[f32],
    dst: &mut [f32],
    start_pos: f64,
    ratio: f64,
) -> (usize, f64) {
    let mut end_pos = start_pos;
    // SAFETY: src and dst slices are valid for their lengths and end_pos is a valid stack slot.
    let written = unsafe {
        sp16_neon_resample_hermite_f32(
            src.as_ptr(),
            src.len(),
            dst.as_mut_ptr(),
            dst.len(),
            start_pos,
            ratio,
            &mut end_pos,
        )
    };
    (written, end_pos)
}

pub(crate) fn resample_hermite_block_f32(
    src: &[f32],
    dst: &mut [f32],
    start_pos: f64,
    ratio: f64,
) -> (usize, f64) {
    let mut end_pos = start_pos;
    // SAFETY: src and dst slices are valid for their lengths and end_pos is a valid stack slot.
    let written = unsafe {
        sp16_neon_resample_hermite_block_f32(
            src.as_ptr(),
            src.len(),
            dst.as_mut_ptr(),
            dst.len(),
            start_pos,
            ratio,
            &mut end_pos,
        )
    };
    (written, end_pos)
}

pub(crate) fn resample_sinc16_block_f32(
    src: &[f32],
    dst: &mut [f32],
    start_pos: f64,
    ratio: f64,
) -> (usize, f64) {
    let mut end_pos = start_pos;
    // SAFETY: src and dst slices are valid for their lengths and end_pos is a valid stack slot.
    let written = unsafe {
        sp16_neon_resample_sinc16_block_f32(
            src.as_ptr(),
            src.len(),
            dst.as_mut_ptr(),
            dst.len(),
            start_pos,
            ratio,
            &mut end_pos,
        )
    };
    (written, end_pos)
}
