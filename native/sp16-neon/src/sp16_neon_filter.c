/*
 * SP16:LIVE v3 — Direct Form II Transposed biquad filter with NaN/subnormal scrub.
 * License: AGPL-3.0-only
 */

#include "sp16_neon.h"

#include <string.h>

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
