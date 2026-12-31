/*
 * SP16:LIVE v3 — Mixing, stereo fade, soft clip, and Prophet-6 DSF conditioning.
 * License: AGPL-3.0-only
 */

#include "sp16_neon.h"

#include <string.h>

#if defined(__ARM_NEON)
#include <arm_neon.h>
#endif

static inline uint32_t sp16_mix_f32_to_u32(float x)
{
    uint32_t bits = 0u;
    memcpy(&bits, &x, sizeof(bits));
    return bits;
}

static inline float sp16_mix_scrub_scalar(float x)
{
    const uint32_t exp = sp16_mix_f32_to_u32(x) & SP16_NEON_F32_EXP_MASK;
    if (exp == SP16_NEON_F32_EXP_MASK || exp == 0u) {
        return 0.0f;
    }
    return x;
}

#if defined(__ARM_NEON)
static inline float32x4_t sp16_mix_scrub_f32x4(float32x4_t vx)
{
    const uint32x4_t v_exp_mask = vdupq_n_u32(SP16_NEON_F32_EXP_MASK);
    const uint32x4_t v_zero_u32 = vdupq_n_u32(0u);
    const uint32x4_t vbits = vreinterpretq_u32_f32(vx);
    const uint32x4_t vexp = vandq_u32(vbits, v_exp_mask);
    const uint32x4_t vbad = vorrq_u32(
        vceqq_u32(vexp, v_exp_mask),
        vceqq_u32(vexp, v_zero_u32)
    );
    return vreinterpretq_f32_u32(vbicq_u32(vbits, vbad));
}
#endif

static inline float sp16_soft_clip_scalar(float x)
{
    if (x >= 3.0f) {
        return 1.0f;
    }
    if (x <= -3.0f) {
        return -1.0f;
    }
    const float x2 = x * x;
    return (x * (27.0f + x2)) / (27.0f + 9.0f * x2);
}

void sp16_neon_mix_add_gain_f32(float *dst, const float *src, size_t len, float gain)
{
    if (dst == NULL || src == NULL || len == 0u) {
        return;
    }

    const float g = sp16_mix_scrub_scalar(gain);

    size_t i = 0u;

#if defined(__ARM_NEON)
    for (; i + 4u <= len; i += 4u) {
        const float32x4_t vd = sp16_mix_scrub_f32x4(vld1q_f32(dst + i));
        const float32x4_t vs = sp16_mix_scrub_f32x4(vld1q_f32(src + i));
        const float32x4_t vout = sp16_mix_scrub_f32x4(vaddq_f32(vd, vmulq_n_f32(vs, g)));
        vst1q_f32(dst + i, vout);
    }
#endif

    for (; i < len; ++i) {
        const float d = sp16_mix_scrub_scalar(dst[i]);
        const float s = sp16_mix_scrub_scalar(src[i]);
        dst[i] = sp16_mix_scrub_scalar(d + (s * g));
    }
}

void sp16_neon_mix_fade_stereo_f32(
    float *dst_l,
    float *dst_r,
    const float *src_l,
    const float *src_r,
    size_t frames,
    float gain_start,
    float gain_end
)
{
    if (dst_l == NULL || dst_r == NULL || src_l == NULL || src_r == NULL || frames == 0u) {
        return;
    }

    const float g0 = sp16_mix_scrub_scalar(gain_start);
    const float g1 = sp16_mix_scrub_scalar(gain_end);
    const float step = (frames > 1u)
        ? sp16_mix_scrub_scalar((g1 - g0) / (float)(frames - 1u))
        : 0.0f;
    size_t i = 0u;

#if defined(__ARM_NEON)
    if (frames >= 4u) {
        const float ramp_init[4] = {
            g0,
            g0 + step,
            g0 + (2.0f * step),
            g0 + (3.0f * step)
        };
        float32x4_t vg = vld1q_f32(ramp_init);
        const float32x4_t vstep4 = vdupq_n_f32(4.0f * step);

        for (; i + 4u <= frames; i += 4u) {
            const float32x4_t vdl = sp16_mix_scrub_f32x4(vld1q_f32(dst_l + i));
            const float32x4_t vdr = sp16_mix_scrub_f32x4(vld1q_f32(dst_r + i));
            const float32x4_t vsl = sp16_mix_scrub_f32x4(vld1q_f32(src_l + i));
            const float32x4_t vsr = sp16_mix_scrub_f32x4(vld1q_f32(src_r + i));
            const float32x4_t vgc = sp16_mix_scrub_f32x4(vg);

            vst1q_f32(dst_l + i, sp16_mix_scrub_f32x4(vaddq_f32(vdl, vmulq_f32(vsl, vgc))));
            vst1q_f32(dst_r + i, sp16_mix_scrub_f32x4(vaddq_f32(vdr, vmulq_f32(vsr, vgc))));
            vg = vaddq_f32(vg, vstep4);
        }
    }
#endif

    for (; i < frames; ++i) {
        const float g = sp16_mix_scrub_scalar(g0 + ((float)i * step));
        const float dl = sp16_mix_scrub_scalar(dst_l[i]);
        const float dr = sp16_mix_scrub_scalar(dst_r[i]);
        const float sl = sp16_mix_scrub_scalar(src_l[i]);
        const float sr = sp16_mix_scrub_scalar(src_r[i]);
        dst_l[i] = sp16_mix_scrub_scalar(dl + (sl * g));
        dst_r[i] = sp16_mix_scrub_scalar(dr + (sr * g));
    }
}

void sp16_neon_soft_clip_f32(float *buf, size_t len, float drive)
{
    if (buf == NULL || len == 0u) {
        return;
    }

    const float d = sp16_mix_scrub_scalar(drive);
    if (d == 0.0f) {
        for (size_t k = 0u; k < len; ++k) {
            buf[k] = 0.0f;
        }
        return;
    }

    size_t i = 0u;

#if defined(__ARM_NEON)
    const uint32x4_t v_exp_mask = vdupq_n_u32(SP16_NEON_F32_EXP_MASK);
    const uint32x4_t v_zero_u32 = vdupq_n_u32(0u);
    const float32x4_t v_drive = vdupq_n_f32(d);
    const float32x4_t v_pos3 = vdupq_n_f32(3.0f);
    const float32x4_t v_neg3 = vdupq_n_f32(-3.0f);
    const float32x4_t v_27 = vdupq_n_f32(27.0f);
    const float32x4_t v_9 = vdupq_n_f32(9.0f);
    const float32x4_t v_pos1 = vdupq_n_f32(1.0f);
    const float32x4_t v_neg1 = vdupq_n_f32(-1.0f);

    for (; i + 4u <= len; i += 4u) {
        const uint32x4_t vbits = vreinterpretq_u32_f32(vld1q_f32(buf + i));
        const uint32x4_t vexp = vandq_u32(vbits, v_exp_mask);
        const uint32x4_t vbad = vorrq_u32(
            vceqq_u32(vexp, v_exp_mask),
            vceqq_u32(vexp, v_zero_u32)
        );
        const float32x4_t vclean = vreinterpretq_f32_u32(vbicq_u32(vbits, vbad));
        const float32x4_t vx = vminq_f32(vmaxq_f32(vmulq_f32(vclean, v_drive), v_neg3), v_pos3);
        const float32x4_t vx2 = vmulq_f32(vx, vx);
        const float32x4_t vnum = vmulq_f32(vx, vaddq_f32(v_27, vx2));
        const float32x4_t vden = vaddq_f32(v_27, vmulq_f32(v_9, vx2));

        /* Two Newton-Raphson steps give full 24-bit IEEE single precision. */
        float32x4_t vinv = vrecpeq_f32(vden);
        vinv = vmulq_f32(vrecpsq_f32(vden, vinv), vinv);
        vinv = vmulq_f32(vrecpsq_f32(vden, vinv), vinv);

        const float32x4_t vy = vminq_f32(vmaxq_f32(vmulq_f32(vnum, vinv), v_neg1), v_pos1);
        vst1q_f32(buf + i, sp16_mix_scrub_f32x4(vy));
    }
#endif

    for (; i < len; ++i) {
        const float x = sp16_mix_scrub_scalar(buf[i]) * d;
        buf[i] = sp16_mix_scrub_scalar(sp16_soft_clip_scalar(x));
    }
}

static void sp16_scale_scrub_f32(const float *src, float *dst, size_t len, float gain)
{
    size_t i = 0u;

#if defined(__ARM_NEON)
    const uint32x4_t v_exp_mask = vdupq_n_u32(SP16_NEON_F32_EXP_MASK);
    const uint32x4_t v_zero_u32 = vdupq_n_u32(0u);
    const float32x4_t v_gain = vdupq_n_f32(gain);

    for (; i + 4u <= len; i += 4u) {
        const uint32x4_t vbits = vreinterpretq_u32_f32(vld1q_f32(src + i));
        const uint32x4_t vexp = vandq_u32(vbits, v_exp_mask);
        const uint32x4_t vbad = vorrq_u32(
            vceqq_u32(vexp, v_exp_mask),
            vceqq_u32(vexp, v_zero_u32)
        );
        const float32x4_t vclean = vreinterpretq_f32_u32(vbicq_u32(vbits, vbad));
        const float32x4_t vscaled = vmulq_f32(vclean, v_gain);
        /* Recompute exponent mask post-mul so finite overflow yields canonical +0.0f. */
        const uint32x4_t vscaled_bits = vreinterpretq_u32_f32(vscaled);
        const uint32x4_t vscaled_exp = vandq_u32(vscaled_bits, v_exp_mask);
        const uint32x4_t vscaled_bad = vorrq_u32(
            vceqq_u32(vscaled_exp, v_exp_mask),
            vceqq_u32(vscaled_exp, v_zero_u32)
        );
        const float32x4_t vout = vreinterpretq_f32_u32(
            vbicq_u32(vscaled_bits, vscaled_bad)
        );
        vst1q_f32(dst + i, vout);
    }
#endif

    for (; i < len; ++i) {
        const uint32_t exp = sp16_mix_f32_to_u32(src[i]) & SP16_NEON_F32_EXP_MASK;
        if (exp == SP16_NEON_F32_EXP_MASK || exp == 0u) {
            dst[i] = 0.0f;
        } else {
            const float scaled = src[i] * gain;
            const uint32_t scaled_exp =
                sp16_mix_f32_to_u32(scaled) & SP16_NEON_F32_EXP_MASK;
            if (scaled_exp == SP16_NEON_F32_EXP_MASK || scaled_exp == 0u) {
                dst[i] = 0.0f;
            } else {
                dst[i] = scaled;
            }
        }
    }
}

void sp16_neon_dsf_condition_f32(
    const float *in_send,
    float *out_send,
    const float *in_ret,
    float *out_ret,
    size_t len
)
{
    if (len == 0u) {
        return;
    }

    if (in_send != NULL && out_send != NULL) {
        sp16_scale_scrub_f32(in_send, out_send, len, SP16_NEON_DSF_SEND_GAIN);
    }
    if (in_ret != NULL && out_ret != NULL) {
        sp16_scale_scrub_f32(in_ret, out_ret, len, SP16_NEON_DSF_RETURN_GAIN);
    }
}
