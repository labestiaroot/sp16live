/*
 * SP16:LIVE v3 — 4-point cubic Hermite (Catmull-Rom) fractional pitch resampler.
 * License: AGPL-3.0-only
 *
 * Zero libm dependency: safe IEEE-754 finite checks and bounded index conversion.
 */

#include "sp16_neon.h"

#include <string.h>

static inline float sp16_resamp_scrub(float x)
{
    uint32_t bits = 0u;
    memcpy(&bits, &x, sizeof(bits));
    const uint32_t exp = bits & SP16_NEON_F32_EXP_MASK;
    if (exp == SP16_NEON_F32_EXP_MASK || exp == 0u) {
        return 0.0f;
    }
    return x;
}

static inline int sp16_f64_is_finite(double x)
{
    uint64_t bits = 0u;
    memcpy(&bits, &x, sizeof(bits));
    return ((bits & 0x7FF0000000000000ULL) != 0x7FF0000000000000ULL);
}

static inline float sp16_sample_clamped(const float *src, size_t src_len, long idx)
{
    if (idx <= 0L) {
        return sp16_resamp_scrub(src[0]);
    }
    if ((size_t)idx >= src_len) {
        return sp16_resamp_scrub(src[src_len - 1u]);
    }
    return sp16_resamp_scrub(src[(size_t)idx]);
}

size_t sp16_neon_resample_hermite_f32(
    const float *src,
    size_t src_len,
    float *dst,
    size_t dst_len,
    double start_pos,
    double ratio,
    double *out_end_pos
)
{
    if (src == NULL || dst == NULL || src_len == 0u || dst_len == 0u) {
        if (out_end_pos != NULL) {
            *out_end_pos = start_pos;
        }
        return 0u;
    }

    if (!sp16_f64_is_finite(start_pos) || !sp16_f64_is_finite(ratio) || ratio < 0.0) {
        for (size_t k = 0u; k < dst_len; ++k) {
            dst[k] = 0.0f;
        }
        if (out_end_pos != NULL) {
            *out_end_pos = 0.0;
        }
        return 0u;
    }

    const double max_idx_d = (double)(src_len - 1u);
    double pos = start_pos;

    for (size_t i = 0u; i < dst_len; ++i) {
        long i1 = 0L;
        float t = 0.0f;

        if (pos <= 0.0) {
            i1 = 0L;
            t = 0.0f;
        } else if (pos >= max_idx_d) {
            i1 = (long)(src_len - 1u);
            t = 0.0f;
        } else {
            const size_t idx_u = (size_t)pos;
            i1 = (long)idx_u;
            t = (float)(pos - (double)idx_u);
        }

        const float y0 = sp16_sample_clamped(src, src_len, i1 - 1L);
        const float y1 = sp16_sample_clamped(src, src_len, i1);
        const float y2 = sp16_sample_clamped(src, src_len, i1 + 1L);
        const float y3 = sp16_sample_clamped(src, src_len, i1 + 2L);

        const float c0 = y1;
        const float c1 = 0.5f * (y2 - y0);
        const float c2 = y0 - (2.5f * y1) + (2.0f * y2) - (0.5f * y3);
        const float c3 = (0.5f * (y3 - y0)) + (1.5f * (y1 - y2));

        const float out = (((((c3 * t) + c2) * t) + c1) * t) + c0;
        dst[i] = sp16_resamp_scrub(out);
        pos += ratio;
    }

    if (out_end_pos != NULL) {
        *out_end_pos = pos;
    }
    return dst_len;
}
