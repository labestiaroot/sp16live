/*
 * SP16:LIVE v3 — Direct Form II Transposed biquad filters with ARMv7 NEON SIMD
 * (2-lane stereo + 4-lane quad) and exact C11 scalar fallback + 0x7F800000 scrub.
 * License: AGPL-3.0-only
 */

#include "sp16_neon.h"

#include <string.h>

#if defined(__ARM_NEON)
#include <arm_neon.h>
#endif

static inline float sp16_biquad_scrub(float x)
{
    uint32_t bits = 0u;
    memcpy(&bits, &x, sizeof(bits));
    const uint32_t exp = bits & SP16_NEON_F32_EXP_MASK;
    if (exp == SP16_NEON_F32_EXP_MASK || exp == 0u) {
        return 0.0f;
    }
    return x;
}

#if defined(__ARM_NEON)
static inline float32x2_t sp16_biquad_scrub_f32x2(
    float32x2_t vx,
    uint32x2_t v_exp_mask,
    uint32x2_t v_zero_u32
)
{
    const uint32x2_t vbits = vreinterpret_u32_f32(vx);
    const uint32x2_t vexp = vand_u32(vbits, v_exp_mask);
    const uint32x2_t vbad = vorr_u32(
        vceq_u32(vexp, v_exp_mask),
        vceq_u32(vexp, v_zero_u32)
    );
    return vreinterpret_f32_u32(vbic_u32(vbits, vbad));
}

static inline float32x4_t sp16_biquad_scrub_f32x4(
    float32x4_t vx,
    uint32x4_t v_exp_mask,
    uint32x4_t v_zero_u32
)
{
    const uint32x4_t vbits = vreinterpretq_u32_f32(vx);
    const uint32x4_t vexp = vandq_u32(vbits, v_exp_mask);
    const uint32x4_t vbad = vorrq_u32(
        vceqq_u32(vexp, v_exp_mask),
        vceqq_u32(vexp, v_zero_u32)
    );
    return vreinterpretq_f32_u32(vbicq_u32(vbits, vbad));
}
#endif

void sp16_neon_biquad_block_f32(sp16_neon_biquad_t *st, float *buf, size_t len)
{
    if (st == NULL || buf == NULL || len == 0u) {
        return;
    }

    const float b0 = sp16_biquad_scrub(st->b0);
    const float b1 = sp16_biquad_scrub(st->b1);
    const float b2 = sp16_biquad_scrub(st->b2);
    const float a1 = sp16_biquad_scrub(st->a1);
    const float a2 = sp16_biquad_scrub(st->a2);
    float z1 = sp16_biquad_scrub(st->z1);
    float z2 = sp16_biquad_scrub(st->z2);

    for (size_t i = 0u; i < len; ++i) {
        const float x = sp16_biquad_scrub(buf[i]);
        const float y = sp16_biquad_scrub((b0 * x) + z1);
        z1 = sp16_biquad_scrub(((b1 * x) - (a1 * y)) + z2);
        z2 = sp16_biquad_scrub((b2 * x) - (a2 * y));
        buf[i] = y;
    }

    st->z1 = z1;
    st->z2 = z2;
}

void sp16_neon_biquad_stereo_block_f32(
    sp16_neon_biquad_t *st_l,
    sp16_neon_biquad_t *st_r,
    float *buf_l,
    float *buf_r,
    size_t len
)
{
    if (st_l == NULL || st_r == NULL || buf_l == NULL || buf_r == NULL || len == 0u) {
        return;
    }

#if defined(__ARM_NEON)
    const uint32x2_t v_exp_mask = vdup_n_u32(SP16_NEON_F32_EXP_MASK);
    const uint32x2_t v_zero_u32 = vdup_n_u32(0u);

    const float c_b0[2] = { sp16_biquad_scrub(st_l->b0), sp16_biquad_scrub(st_r->b0) };
    const float c_b1[2] = { sp16_biquad_scrub(st_l->b1), sp16_biquad_scrub(st_r->b1) };
    const float c_b2[2] = { sp16_biquad_scrub(st_l->b2), sp16_biquad_scrub(st_r->b2) };
    const float c_a1[2] = { sp16_biquad_scrub(st_l->a1), sp16_biquad_scrub(st_r->a1) };
    const float c_a2[2] = { sp16_biquad_scrub(st_l->a2), sp16_biquad_scrub(st_r->a2) };
    const float c_z1[2] = { sp16_biquad_scrub(st_l->z1), sp16_biquad_scrub(st_r->z1) };
    const float c_z2[2] = { sp16_biquad_scrub(st_l->z2), sp16_biquad_scrub(st_r->z2) };

    const float32x2_t vb0 = vld1_f32(c_b0);
    const float32x2_t vb1 = vld1_f32(c_b1);
    const float32x2_t vb2 = vld1_f32(c_b2);
    const float32x2_t va1 = vld1_f32(c_a1);
    const float32x2_t va2 = vld1_f32(c_a2);
    float32x2_t vz1 = vld1_f32(c_z1);
    float32x2_t vz2 = vld1_f32(c_z2);

    for (size_t i = 0u; i < len; ++i) {
        const float pair_in[2] = { buf_l[i], buf_r[i] };
        const float32x2_t vx = sp16_biquad_scrub_f32x2(vld1_f32(pair_in), v_exp_mask, v_zero_u32);
        const float32x2_t vy = sp16_biquad_scrub_f32x2(
            vadd_f32(vmul_f32(vb0, vx), vz1),
            v_exp_mask,
            v_zero_u32
        );
        vz1 = sp16_biquad_scrub_f32x2(
            vadd_f32(vsub_f32(vmul_f32(vb1, vx), vmul_f32(va1, vy)), vz2),
            v_exp_mask,
            v_zero_u32
        );
        vz2 = sp16_biquad_scrub_f32x2(
            vsub_f32(vmul_f32(vb2, vx), vmul_f32(va2, vy)),
            v_exp_mask,
            v_zero_u32
        );
        float pair_out[2];
        vst1_f32(pair_out, vy);
        buf_l[i] = pair_out[0];
        buf_r[i] = pair_out[1];
    }

    float z1_out[2];
    float z2_out[2];
    vst1_f32(z1_out, vz1);
    vst1_f32(z2_out, vz2);
    st_l->z1 = z1_out[0];
    st_r->z1 = z1_out[1];
    st_l->z2 = z2_out[0];
    st_r->z2 = z2_out[1];
#else
    sp16_neon_biquad_block_f32(st_l, buf_l, len);
    sp16_neon_biquad_block_f32(st_r, buf_r, len);
#endif
}

void sp16_neon_biquad_quad_block_f32(
    sp16_neon_biquad_t states[4],
    float *ch0,
    float *ch1,
    float *ch2,
    float *ch3,
    size_t len
)
{
    if (states == NULL || ch0 == NULL || ch1 == NULL || ch2 == NULL || ch3 == NULL || len == 0u) {
        return;
    }

#if defined(__ARM_NEON)
    const uint32x4_t v_exp_mask = vdupq_n_u32(SP16_NEON_F32_EXP_MASK);
    const uint32x4_t v_zero_u32 = vdupq_n_u32(0u);

    const float c_b0[4] = {
        sp16_biquad_scrub(states[0].b0), sp16_biquad_scrub(states[1].b0),
        sp16_biquad_scrub(states[2].b0), sp16_biquad_scrub(states[3].b0)
    };
    const float c_b1[4] = {
        sp16_biquad_scrub(states[0].b1), sp16_biquad_scrub(states[1].b1),
        sp16_biquad_scrub(states[2].b1), sp16_biquad_scrub(states[3].b1)
    };
    const float c_b2[4] = {
        sp16_biquad_scrub(states[0].b2), sp16_biquad_scrub(states[1].b2),
        sp16_biquad_scrub(states[2].b2), sp16_biquad_scrub(states[3].b2)
    };
    const float c_a1[4] = {
        sp16_biquad_scrub(states[0].a1), sp16_biquad_scrub(states[1].a1),
        sp16_biquad_scrub(states[2].a1), sp16_biquad_scrub(states[3].a1)
    };
    const float c_a2[4] = {
        sp16_biquad_scrub(states[0].a2), sp16_biquad_scrub(states[1].a2),
        sp16_biquad_scrub(states[2].a2), sp16_biquad_scrub(states[3].a2)
    };
    const float c_z1[4] = {
        sp16_biquad_scrub(states[0].z1), sp16_biquad_scrub(states[1].z1),
        sp16_biquad_scrub(states[2].z1), sp16_biquad_scrub(states[3].z1)
    };
    const float c_z2[4] = {
        sp16_biquad_scrub(states[0].z2), sp16_biquad_scrub(states[1].z2),
        sp16_biquad_scrub(states[2].z2), sp16_biquad_scrub(states[3].z2)
    };

    const float32x4_t vb0 = vld1q_f32(c_b0);
    const float32x4_t vb1 = vld1q_f32(c_b1);
    const float32x4_t vb2 = vld1q_f32(c_b2);
    const float32x4_t va1 = vld1q_f32(c_a1);
    const float32x4_t va2 = vld1q_f32(c_a2);
    float32x4_t vz1 = vld1q_f32(c_z1);
    float32x4_t vz2 = vld1q_f32(c_z2);

    for (size_t i = 0u; i < len; ++i) {
        const float quad_in[4] = { ch0[i], ch1[i], ch2[i], ch3[i] };
        const float32x4_t vx = sp16_biquad_scrub_f32x4(vld1q_f32(quad_in), v_exp_mask, v_zero_u32);
        const float32x4_t vy = sp16_biquad_scrub_f32x4(
            vaddq_f32(vmulq_f32(vb0, vx), vz1),
            v_exp_mask,
            v_zero_u32
        );
        vz1 = sp16_biquad_scrub_f32x4(
            vaddq_f32(vsubq_f32(vmulq_f32(vb1, vx), vmulq_f32(va1, vy)), vz2),
            v_exp_mask,
            v_zero_u32
        );
        vz2 = sp16_biquad_scrub_f32x4(
            vsubq_f32(vmulq_f32(vb2, vx), vmulq_f32(va2, vy)),
            v_exp_mask,
            v_zero_u32
        );
        float quad_out[4];
        vst1q_f32(quad_out, vy);
        ch0[i] = quad_out[0];
        ch1[i] = quad_out[1];
        ch2[i] = quad_out[2];
        ch3[i] = quad_out[3];
    }

    float z1_out[4];
    float z2_out[4];
    vst1q_f32(z1_out, vz1);
    vst1q_f32(z2_out, vz2);
    for (size_t lane = 0u; lane < 4u; ++lane) {
        states[lane].z1 = z1_out[lane];
        states[lane].z2 = z2_out[lane];
    }
#else
    sp16_neon_biquad_block_f32(&states[0], ch0, len);
    sp16_neon_biquad_block_f32(&states[1], ch1, len);
    sp16_neon_biquad_block_f32(&states[2], ch2, len);
    sp16_neon_biquad_block_f32(&states[3], ch3, len);
#endif
}
