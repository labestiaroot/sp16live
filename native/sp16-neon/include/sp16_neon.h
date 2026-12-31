/*
 * SP16:LIVE v3 — ARMv7 NEON + Portable C11 Scalar DSP Kernel Library
 * License: AGPL-3.0-only
 *
 * Strictly compiled with -std=c11 -ffp-contract=off -fno-fast-math.
 * Zero dynamic allocation, zero syscalls, zero locks, 100% RT-safe.
 */

#ifndef SP16_NEON_H
#define SP16_NEON_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* ARMv7 VFPv3 FPSCR Flush-to-Zero (bit 24) | Default NaN (bit 25). */
#define SP16_NEON_FPSCR_FZ_DN_MASK (0x03000000u)

/* IEEE-754 single-precision exponent mask (bits 30..23). */
#define SP16_NEON_F32_EXP_MASK (0x7F800000u)
#define SP16_NEON_F32_ABS_MASK (0x7FFFFFFFu)

/* Prophet-6 analog filter (DSF) verified send/return conditioning constants. */
#define SP16_NEON_DSF_SEND_GAIN (0.5f)
#define SP16_NEON_DSF_RETURN_GAIN (-2.1672f)

/* Direct Form II Transposed biquad filter state. */
typedef struct sp16_neon_biquad {
    float b0;
    float b1;
    float b2;
    float a1;
    float a2;
    float z1;
    float z2;
} sp16_neon_biquad_t;

/*
 * Enable VFPv3 Flush-to-Zero (FZ) and Default-NaN (DN) bits on ARMv7 threads.
 * Returns the updated FPSCR register value on ARMv7 with VFP, or 0 on non-ARM.
 */
uint32_t sp16_neon_set_fpscr_fz_dn(void);

/*
 * Replace qNaN, sNaN, +/-Inf, and subnormal/zero samples with +0.0f using
 * integer bitmasks (never propagating NaN through FP min/max), then clamp
 * finite values to [-limit, +limit].
 *
 * Returns the count of non-finite (NaN / Inf) samples scrubbed.
 */
size_t sp16_neon_sanitize_clamp_f32(float *buf, size_t len, float limit);

/*
 * Compute NaN-safe peak absolute sample amplitude across buf[0..len).
 * Non-finite and subnormal samples contribute 0.0f.
 */
float sp16_neon_peak_abs_f32(const float *buf, size_t len);

/*
 * Accumulate dst[i] += src[i] * gain for i in [0, len).
 * Non-finite gain is treated as 0.0f; dst[] is still scrubbed in-place.
 */
void sp16_neon_mix_add_gain_f32(float *dst, const float *src, size_t len, float gain);

/*
 * Accumulate stereo source into stereo destination with a linear gain ramp
 * from gain_start to gain_end over frames samples.
 */
void sp16_neon_mix_fade_stereo_f32(
    float *dst_l,
    float *dst_r,
    const float *src_l,
    const float *src_r,
    size_t frames,
    float gain_start,
    float gain_end
);

/*
 * In-place NaN-safe smooth soft clipper in [-1.0f, +1.0f] with pre-drive gain.
 */
void sp16_neon_soft_clip_f32(float *buf, size_t len, float drive);

/*
 * Prophet-6 DSF send/return conditioning:
 * - out_send[i] = sanitize(in_send[i]) * 0.5f        (if in_send && out_send)
 * - out_ret[i]  = sanitize(in_ret[i])  * (-2.1672f)  (180-deg invert, if in_ret && out_ret)
 * In-place aliasing (in == out) is supported.
 */
void sp16_neon_dsf_condition_f32(
    const float *in_send,
    float *out_send,
    const float *in_ret,
    float *out_ret,
    size_t len
);

/*
 * Process an in-place block through a Direct Form II Transposed biquad filter,
 * scrubbing NaN/Inf/subnormals on output and filter state z1/z2.
 */
void sp16_neon_biquad_block_f32(sp16_neon_biquad_t *st, float *buf, size_t len);

/*
 * Process a stereo pair of buffers in-place through 2 parallel DF2T biquads
 * using ARMv7 NEON 2-lane float32x2_t SIMD (or exact C11 scalar fallback).
 */
void sp16_neon_biquad_stereo_block_f32(
    sp16_neon_biquad_t *st_l,
    sp16_neon_biquad_t *st_r,
    float *buf_l,
    float *buf_r,
    size_t len
);

/*
 * Process 4 independent buffers in-place through 4 parallel DF2T biquads
 * using ARMv7 NEON 4-lane float32x4_t SIMD (or exact C11 scalar fallback).
 */
void sp16_neon_biquad_quad_block_f32(
    sp16_neon_biquad_t states[4],
    float *ch0,
    float *ch1,
    float *ch2,
    float *ch3,
    size_t len
);

/*
 * Single-sample 4-point cubic Hermite (Catmull-Rom) interpolation with
 * IEEE-754 NaN/Inf/subnormal scrub on inputs and output.
 * Fractional position t is clamped to [0.0f, 1.0f].
 */
float sp16_neon_hermite_interp_f32(float y0, float y1, float y2, float y3, float t);

/*
 * 4-point cubic Hermite (Catmull-Rom) fractional-pitch resampler.
 * Returns number of output samples written to dst and updates *out_end_pos.
 */
size_t sp16_neon_resample_hermite_f32(
    const float *src,
    size_t src_len,
    float *dst,
    size_t dst_len,
    double start_pos,
    double ratio,
    double *out_end_pos
);

/*
 * Block-level 4-point cubic Hermite (Catmull-Rom) resampler supporting
 * positive, zero, and negative playback ratios with ARMv7 NEON 4-wide SIMD
 * (and exact C11 scalar fallback).
 */
size_t sp16_neon_resample_hermite_block_f32(
    const float *src,
    size_t src_len,
    float *dst,
    size_t dst_len,
    double start_pos,
    double ratio,
    double *out_end_pos
);

/*
 * Block-level 16-tap Kaiser-windowed (beta=6.5) polyphase sinc16 resampler
 * supporting positive, zero, and negative playback ratios with ARMv7 NEON
 * 4x4 vector dot-product SIMD (and exact C11 scalar fallback).
 */
size_t sp16_neon_resample_sinc16_block_f32(
    const float *src,
    size_t src_len,
    float *dst,
    size_t dst_len,
    double start_pos,
    double ratio,
    double *out_end_pos
);

#ifdef __cplusplus
}
#endif

#endif /* SP16_NEON_H */
