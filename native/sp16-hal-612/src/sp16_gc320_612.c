/*
 * SP16:LIVE v3 — GC320 (Vivante 2D, ETNA_PIPE_2D) clean-slate HAL (Pure C11)
 * License: AGPL-3.0-only
 *
 * Probes /dev/dri render/card nodes for an etnaviv GC320 (0x320) without
 * touching GC2000 3D. Provides geometry validation and a PROOFS=1024 job-proof
 * ring check. No external kernel-header dependencies beyond standard Linux UAPI.
 */

#if defined(__linux__)
#ifndef _GNU_SOURCE
#define _GNU_SOURCE
#endif
#endif

#include "sp16_hal_612.h"

#include <errno.h>
#include <fcntl.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/stat.h>
#include <sys/types.h>
#include <unistd.h>

#if defined(__linux__)
#include <drm/drm.h>
#endif

#ifndef O_CLOEXEC
#define O_CLOEXEC 02000000
#endif

/* --- Minimal etnaviv DRM UAPI (guarded) ---------------------------------- */
#ifndef DRM_ETNAVIV_GET_PARAM
#define DRM_ETNAVIV_GET_PARAM 0x00
#endif
#ifndef DRM_ETNAVIV_GEM_NEW
#define DRM_ETNAVIV_GEM_NEW 0x02
#endif
#ifndef DRM_ETNAVIV_GEM_SUBMIT
#define DRM_ETNAVIV_GEM_SUBMIT 0x06
#endif
#ifndef DRM_ETNAVIV_WAIT_FENCE
#define DRM_ETNAVIV_WAIT_FENCE 0x07
#endif
#ifndef DRM_ETNAVIV_GEM_CPU_PREP
#define DRM_ETNAVIV_GEM_CPU_PREP 0x04
#endif
#ifndef DRM_ETNAVIV_GEM_INFO
#define DRM_ETNAVIV_GEM_INFO 0x03
#endif

#ifndef DRM_IOCTL_ETNAVIV_GET_PARAM
struct drm_etnaviv_param {
    uint32_t pipe;
    uint32_t param;
    uint64_t value;
};
#define DRM_IOCTL_ETNAVIV_GET_PARAM \
    DRM_IOWR(DRM_COMMAND_BASE + DRM_ETNAVIV_GET_PARAM, struct drm_etnaviv_param)
#endif

#ifndef ETNA_PIPE_2D
#define ETNA_PIPE_2D 0x01
#endif
#ifndef ETNAVIV_PARAM_GPU_MODEL
#define ETNAVIV_PARAM_GPU_MODEL 0x01
#endif
#ifndef ETNAVIV_PARAM_GPU_REVISION
#define ETNAVIV_PARAM_GPU_REVISION 0x02
#endif

#ifndef DRM_IOCTL_ETNAVIV_GEM_NEW
struct drm_etnaviv_gem_new {
    uint64_t size;
    uint32_t flags;
    uint32_t handle;
};
#define DRM_IOCTL_ETNAVIV_GEM_NEW \
    DRM_IOWR(DRM_COMMAND_BASE + DRM_ETNAVIV_GEM_NEW, struct drm_etnaviv_gem_new)
#endif

#ifndef DRM_IOCTL_ETNAVIV_GEM_SUBMIT
struct drm_etnaviv_gem_submit_bo {
    uint32_t flags;
    uint32_t handle;
    uint64_t presumed;
};
struct drm_etnaviv_gem_submit_reloc {
    uint32_t submit_offset;
    uint32_t reloc_idx;
    uint64_t reloc_offset;
    uint32_t flags;
};
struct drm_etnaviv_gem_submit_pmr {
    uint32_t flags;
    uint8_t domain;
    uint8_t pad;
    uint16_t signal;
    uint32_t sequence;
    uint32_t read_offset;
    uint32_t read_idx;
};
struct drm_etnaviv_gem_submit {
    uint32_t fence;
    uint32_t pipe;
    uint32_t exec_state;
    uint32_t nr_bos;
    uint32_t nr_relocs;
    uint32_t stream_size;
    uint64_t bos;
    uint64_t relocs;
    uint64_t stream;
    uint32_t flags;
    int32_t fence_fd;
    uint64_t pmrs;
    uint32_t nr_pmrs;
    uint32_t pad;
};
#define DRM_IOCTL_ETNAVIV_GEM_SUBMIT \
    DRM_IOWR(DRM_COMMAND_BASE + DRM_ETNAVIV_GEM_SUBMIT, struct drm_etnaviv_gem_submit)
#endif

#ifndef DRM_IOCTL_ETNAVIV_WAIT_FENCE
struct drm_etnaviv_timespec {
    int64_t tv_sec;
    int64_t tv_nsec;
};
struct drm_etnaviv_wait_fence {
    uint32_t pipe;
    uint32_t fence;
    uint32_t flags;
    uint32_t pad;
    struct drm_etnaviv_timespec timeout;
};
#define DRM_IOCTL_ETNAVIV_WAIT_FENCE \
    DRM_IOW(DRM_COMMAND_BASE + DRM_ETNAVIV_WAIT_FENCE, struct drm_etnaviv_wait_fence)
#endif

#ifndef DRM_IOCTL_PRIME_HANDLE_TO_FD
struct drm_prime_handle {
    uint32_t handle;
    uint32_t flags;
    int32_t fd;
};
#endif

#ifndef DRM_IOCTL_PRIME_FD_TO_HANDLE
#define DRM_IOCTL_PRIME_FD_TO_HANDLE DRM_IOWR(0x2e, struct drm_prime_handle)
#endif

#ifndef DRM_IOCTL_PRIME_HANDLE_TO_FD
#define DRM_IOCTL_PRIME_HANDLE_TO_FD DRM_IOWR(0x2d, struct drm_prime_handle)
#endif

#ifndef DRM_IOCTL_DROP_MASTER
#define DRM_IOCTL_DROP_MASTER DRM_IO(0x1f)
#endif

#ifndef ETNA_PREP_READ
#define ETNA_PREP_READ 0x01
#endif
#ifndef ETNA_PREP_WRITE
#define ETNA_PREP_WRITE 0x02
#endif

_Static_assert(sizeof(struct drm_prime_handle) == 12u,
               "drm_prime_handle must match 12-byte Linux DRM UAPI");
_Static_assert(sizeof(struct drm_etnaviv_wait_fence) == 32u,
               "drm_etnaviv_wait_fence must match 32-byte Linux 6.12 UAPI");
_Static_assert(sizeof(struct drm_etnaviv_gem_submit) == 72u,
               "drm_etnaviv_gem_submit must match 72-byte Linux 6.12 UAPI");

#define SP16_GC320_MODEL 0x320u
#define SP16_GC320_PROOFS_RING 1024u
#define SP16_GC320_MAX_DIM 8192u
#define SP16_GC320_RETRY_MAX 8

static int sp16_gc320_is_valid_ctx(const sp16_gc320_ctx_t *ctx)
{
    return (ctx != NULL) ? 1 : 0;
}

static void sp16_gc320_reset_ctx(sp16_gc320_ctx_t *ctx)
{
    if (ctx == NULL) {
        return;
    }
    ctx->drm_fd = -1;
    ctx->gpu_model = 0u;
    ctx->mask_way = 0u;
    ctx->whole_step = 0u;
    ctx->is_primary = 0u;
    ctx->jobs_submitted = 0u;
    ctx->jobs_proven = 0u;
    ctx->hung_errors = 0u;
    ctx->available = false;
}

static int sp16_gc320_open_retry(const char *path)
{
    int attempts;
    int fd = -1;

    for (attempts = 0; attempts < SP16_GC320_RETRY_MAX; ++attempts) {
        fd = open(path, O_RDWR | O_CLOEXEC | O_NOFOLLOW);
        if (fd >= 0) {
            return fd;
        }
        if (errno != EINTR) {
            return -1;
        }
    }
    errno = EINTR;
    return -1;
}

static int sp16_gc320_ioctl_retry(int fd, unsigned long request, void *arg)
{
    int attempts;
    int rc = -1;

    for (attempts = 0; attempts < SP16_GC320_RETRY_MAX; ++attempts) {
        rc = ioctl(fd, request, arg);
        if (rc == 0) {
            return 0;
        }
        if (errno != EINTR) {
            return rc;
        }
    }
    return rc;
}

static void sp16_gc320_release_fd(int fd, int drop_master)
{
    if (fd < 0) {
        return;
    }
#if defined(__linux__)
    if (drop_master != 0) {
        int attempts;
        for (attempts = 0; attempts < SP16_GC320_RETRY_MAX; ++attempts) {
            if (ioctl(fd, DRM_IOCTL_DROP_MASTER, 0) == 0 || errno != EINTR) {
                break;
            }
        }
    }
#else
    (void)drop_master;
#endif
    (void)close(fd);
}

static int sp16_gc320_probe_fd(int fd, uint32_t *out_model)
{
#if defined(__linux__)
    struct drm_version ver;
    char name_buf[32];
    struct drm_etnaviv_param param;

    memset(&ver, 0, sizeof(ver));
    memset(name_buf, 0, sizeof(name_buf));
    ver.name = name_buf;
    ver.name_len = (int)sizeof(name_buf) - 1;

    if (sp16_gc320_ioctl_retry(fd, DRM_IOCTL_VERSION, &ver) != 0) {
        return 0;
    }
    if (ver.name_len <= 0) {
        return 0;
    }
    name_buf[(ver.name_len < (int)sizeof(name_buf)) ? ver.name_len : (int)sizeof(name_buf) - 1] = '\0';
    if (strncmp(name_buf, "etnaviv", 7u) != 0) {
        return 0;
    }

    memset(&param, 0, sizeof(param));
    param.pipe = ETNA_PIPE_2D;
    param.param = ETNAVIV_PARAM_GPU_MODEL;
    param.value = 0u;
    if (sp16_gc320_ioctl_retry(fd, DRM_IOCTL_ETNAVIV_GET_PARAM, &param) != 0) {
        return 0;
    }
    if ((uint32_t)param.value != SP16_GC320_MODEL) {
        return 0;
    }
    if (out_model != NULL) {
        *out_model = (uint32_t)param.value;
    }
    return 1;
#else
    (void)fd;
    (void)out_model;
    return 0;
#endif
}

int sp16_gc320_open(sp16_gc320_ctx_t *ctx, uint8_t mask_way, uint8_t whole_step)
{
    static const char *const candidates[] = {
        "/dev/dri/renderD128",
        "/dev/dri/renderD129",
        "/dev/dri/card0",
        "/dev/dri/card1"
    };
    size_t i;

    if (mask_way > 2u || whole_step > 1u) {
        return SP16_HAL_ERR_INVALID_ARG;
    }
    if (!sp16_gc320_is_valid_ctx(ctx)) {
        return SP16_HAL_ERR_INVALID_ARG;
    }

    sp16_gc320_reset_ctx(ctx);
    ctx->mask_way = mask_way;
    ctx->whole_step = whole_step;

    for (i = 0u; i < (sizeof(candidates) / sizeof(candidates[0])); ++i) {
        const char *path = candidates[i];
        int fd;
        uint32_t model = 0u;

        if (sp16_hal_is_forbidden_device_path(path)) {
            continue;
        }
        fd = sp16_gc320_open_retry(path);
        if (fd < 0) {
            continue;
        }
        if (sp16_gc320_probe_fd(fd, &model) != 0) {
            ctx->drm_fd = (int32_t)fd;
            ctx->gpu_model = model;
            ctx->is_primary = (strncmp(path, "/dev/dri/card", 13u) == 0) ? 1u : 0u;
            ctx->available = true;
            return 0;
        }
        sp16_gc320_release_fd(fd, strncmp(path, "/dev/dri/card", 13u) == 0 ? 1 : 0);
    }

    sp16_gc320_reset_ctx(ctx);
    return SP16_HAL_ERR_UNSUPPORTED;
}

void sp16_gc320_close(sp16_gc320_ctx_t *ctx)
{
    if (!sp16_gc320_is_valid_ctx(ctx)) {
        return;
    }
    if (ctx->drm_fd >= 0) {
        sp16_gc320_release_fd((int)ctx->drm_fd, (ctx->is_primary != 0u) ? 1 : 0);
    }
    sp16_gc320_reset_ctx(ctx);
}

int sp16_gc320_set_calibration(sp16_gc320_ctx_t *ctx, uint8_t mask_way, uint8_t whole_step)
{
    if (!sp16_gc320_is_valid_ctx(ctx)) {
        return SP16_HAL_ERR_INVALID_ARG;
    }
    if (mask_way > 2u || whole_step > 1u) {
        return SP16_HAL_ERR_INVALID_ARG;
    }
    ctx->mask_way = mask_way;
    ctx->whole_step = whole_step;
    return 0;
}

int sp16_gc320_validate_surface_geometry(uint32_t width, uint32_t height, uint32_t stride, uint8_t bpp)
{
    uint32_t min_stride;
    uint32_t align;

    if (width == 0u || width > SP16_GC320_MAX_DIM || (width % 8u) != 0u) {
        return SP16_HAL_ERR_INVALID_ARG;
    }
    if (height == 0u || height > SP16_GC320_MAX_DIM) {
        return SP16_HAL_ERR_INVALID_ARG;
    }
    if (bpp != 2u && bpp != 4u) {
        return SP16_HAL_ERR_INVALID_ARG;
    }
    min_stride = width * (uint32_t)bpp;
    if (stride < min_stride) {
        return SP16_HAL_ERR_INVALID_ARG;
    }
    align = 8u * (uint32_t)bpp;
    if (align == 0u || (stride % align) != 0u) {
        return SP16_HAL_ERR_INVALID_ARG;
    }
    return 0;
}

int sp16_gc320_record_job_proof(sp16_gc320_ctx_t *ctx, uint32_t submitted_seq, uint32_t observed_seq)
{
    if (!sp16_gc320_is_valid_ctx(ctx)) {
        return SP16_HAL_ERR_INVALID_ARG;
    }
    if (!ctx->available || ctx->drm_fd < 0) {
        return SP16_HAL_ERR_UNSUPPORTED;
    }

    if (ctx->jobs_submitted < UINT32_MAX) {
        ctx->jobs_submitted++;
    }
    if (observed_seq != submitted_seq) {
        if (ctx->hung_errors < UINT32_MAX) {
            ctx->hung_errors++;
        }
        return SP16_HAL_ERR_SYS;
    }

    if (ctx->jobs_proven < UINT32_MAX) {
        ctx->jobs_proven++;
    }
    return 0;
}
