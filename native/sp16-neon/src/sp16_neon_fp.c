/*
 * SP16:LIVE v3 — Floating-point FPSCR, NaN-safe sanitize/clamp, and peak abs.
 * License: AGPL-3.0-only
 */

#include "sp16_neon.h"

#include <string.h>

#if defined(__ARM_NEON)
#include <arm_neon.h>
#endif

static inline uint32_t sp16_f32_to_u32(float x)
{
    uint32_t bits = 0u;
    memcpy(&bits, &x, sizeof(bits));
    return bits;
}

static inline float sp16_u32_to_f32(uint32_t bits)
{
    float x = 0.0f;
    memcpy(&x, &bits, sizeof(x));
    return x;
}

static inline float sp16_sanitize_limit(float limit)
{
    uint32_t bits = sp16_f32_to_u32(limit);
    uint32_t exp = bits & SP16_NEON_F32_EXP_MASK;
    if (exp == SP16_NEON_F32_EXP_MASK || exp == 0u) {
        return 0.0f;
    }
    if ((bits & 0x80000000u) != 0u) {
        return 0.0f;
    }
    return limit;
}

uint32_t sp16_neon_set_fpscr_fz_dn(void)
{
#if defined(__arm__) && defined(__ARM_FP)
    uint32_t fpscr = 0u;
    __asm__ __volatile__("vmrs %0, fpscr" : "=r"(fpscr));
    fpscr |= SP16_NEON_FPSCR_FZ_DN_MASK;
    __asm__ __volatile__("vmsr fpscr, %0" : : "r"(fpscr));
    __asm__ __volatile__("vmrs %0, fpscr" : "=r"(fpscr));
    return fpscr;
#else
    return 0u;
#endif
}

size_t sp16_neon_sanitize_clamp_f32(float *buf, size_t len, float limit)
{
    if (buf == NULL || len == 0u) {
        return 0u;
    }

    const float pos_lim = sp16_sanitize_limit(limit);
    const float neg_lim = (pos_lim == 0.0f) ? 0.0f : -pos_lim;
    size_t nonfinite_count = 0u;
    size_t i = 0u;

#if defined(__ARM_NEON)
    const uint32x4_t v_exp_mask = vdupq_n_u32(SP16_NEON_F32_EXP_MASK);
    const uint32x4_t v_zero_u32 = vdupq_n_u32(0u);
    const float32x4_t v_pos_lim = vdupq_n_f32(pos_lim);
    const float32x4_t v_neg_lim = vdupq_n_f32(neg_lim);
    uint32x4_t v_nf_acc = vdupq_n_u32(0u);

    for (; i + 4u <= len; i += 4u) {
        const float32x4_t vx = vld1q_f32(buf + i);
        const uint32x4_t vbits = vreinterpretq_u32_f32(vx);
        const uint32x4_t vexp = vandq_u32(vbits, v_exp_mask);
        const uint32x4_t v_nonfin = vceqq_u32(vexp, v_exp_mask);
        const uint32x4_t v_subz = vceqq_u32(vexp, v_zero_u32);
        const uint32x4_t v_bad = vorrq_u32(v_nonfin, v_subz);

        /* Count non-finite lanes: v_nonfin lane is 0xFFFFFFFF (-1) when true. */
        v_nf_acc = vsubq_u32(v_nf_acc, v_nonfin);

        /* Zero bad lanes in integer domain before FP vminq/vmaxq. */
        const float32x4_t vclean = vreinterpretq_f32_u32(vbicq_u32(vbits, v_bad));
        const float32x4_t vclamped = vminq_f32(vmaxq_f32(vclean, v_neg_lim), v_pos_lim);
        vst1q_f32(buf + i, vclamped);
    }

    {
        uint32_t nf_lanes[4];
        vst1q_u32(nf_lanes, v_nf_acc);
        nonfinite_count += (size_t)nf_lanes[0] + (size_t)nf_lanes[1] +
                           (size_t)nf_lanes[2] + (size_t)nf_lanes[3];
    }
#endif

    for (; i < len; ++i) {
        const uint32_t bits = sp16_f32_to_u32(buf[i]);
        const uint32_t exp = bits & SP16_NEON_F32_EXP_MASK;
        if (exp == SP16_NEON_F32_EXP_MASK) {
            nonfinite_count += 1u;
            buf[i] = 0.0f;
        } else if (exp == 0u) {
            buf[i] = 0.0f;
        } else {
            float v = buf[i];
            if (v > pos_lim) {
                v = pos_lim;
            } else if (v < neg_lim) {
                v = neg_lim;
            }
            buf[i] = v;
        }
    }

    return nonfinite_count;
}

float sp16_neon_peak_abs_f32(const float *buf, size_t len)
{
    if (buf == NULL || len == 0u) {
        return 0.0f;
    }

    uint32_t max_bits = 0u;
    size_t i = 0u;

#if defined(__ARM_NEON)
    const uint32x4_t v_exp_mask = vdupq_n_u32(SP16_NEON_F32_EXP_MASK);
    const uint32x4_t v_abs_mask = vdupq_n_u32(SP16_NEON_F32_ABS_MASK);
    const uint32x4_t v_zero_u32 = vdupq_n_u32(0u);
    uint32x4_t v_max_u32 = vdupq_n_u32(0u);

    for (; i + 4u <= len; i += 4u) {
        const uint32x4_t vbits = vreinterpretq_u32_f32(vld1q_f32(buf + i));
        const uint32x4_t vexp = vandq_u32(vbits, v_exp_mask);
        const uint32x4_t v_bad = vorrq_u32(
            vceqq_u32(vexp, v_exp_mask),
            vceqq_u32(vexp, v_zero_u32)
        );
        const uint32x4_t vabs = vandq_u32(vbicq_u32(vbits, v_bad), v_abs_mask);
        v_max_u32 = vmaxq_u32(v_max_u32, vabs);
    }

    {
        uint32_t lanes[4];
        vst1q_u32(lanes, v_max_u32);
        for (size_t k = 0u; k < 4u; ++k) {
            if (lanes[k] > max_bits) {
                max_bits = lanes[k];
            }
        }
    }
#endif

    for (; i < len; ++i) {
        const uint32_t bits = sp16_f32_to_u32(buf[i]);
        const uint32_t exp = bits & SP16_NEON_F32_EXP_MASK;
        if (exp != SP16_NEON_F32_EXP_MASK && exp != 0u) {
            const uint32_t abs_bits = bits & SP16_NEON_F32_ABS_MASK;
            if (abs_bits > max_bits) {
                max_bits = abs_bits;
            }
        }
    }

    return sp16_u32_to_f32(max_bits);
}
