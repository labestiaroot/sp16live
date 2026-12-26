/*
 * SP16:LIVE v3 — Real Mainline Linux 6.12 LTS Hardware Drivers (Pure C11)
 * License: AGPL-3.0-only
 *
 * Direct Linux 6.12 kernel UAPI bindings with zero external shared library
 * dependencies beyond libc:
 *   1. Display: DRM/KMS dumb-buffer (/dev/dri/card0) with /dev/fb0 fallback
 *   2. Front Panel: ECSPI1 CS1 spidev (SPI_MODE_1 | SPI_CS_WORD) + XREADY2 GPIO_V2
 *   3. Touch Strip (AD7147, SPI_MODE_3, 1 reg/CS) & Prophet-6 DAC7811 + SEL_xDSF_THRU=0
 *   4. Triple-SSI ALSA PCM (raw /dev/snd/pcmC* ioctls, RED-09 slave-first teardown)
 *   5. Backlight sysfs (INV-MS-BL adaptive pwm-backlight*)
 *   6. Real-time SCHED_FIFO scheduling & monotonic microsecond sleep
 */

#if defined(__linux__)
#ifndef _FILE_OFFSET_BITS
#define _FILE_OFFSET_BITS 64
#endif
#ifndef _GNU_SOURCE
#define _GNU_SOURCE
#endif
#ifndef _POSIX_C_SOURCE
#define _POSIX_C_SOURCE 200809L
#endif
#endif

#include "sp16_hal_612.h"

#include <stdatomic.h>
#include <string.h>

#if defined(__linux__)
#include <drm/drm.h>
#include <drm/drm_mode.h>
#include <errno.h>
#include <fcntl.h>
#include <linux/fb.h>
#include <linux/gpio.h>
#include <linux/spi/spidev.h>
#include <sched.h>
#include <sound/asound.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <time.h>
#include <unistd.h>
#endif

#define SP16_HW_PATH_MAX (512u)
#define SP16_HW_SPI_SPEED_HZ (1500000u)
#define SP16_HW_XREADY2_POLL_STEP_US (100u)
#define SP16_HW_XREADY2_POLL_MAX_STEPS (50u) /* 50 * 100 us = 5 ms max bound */
#define SP16_HW_AD7147_REG_STAGE_HIGH_INT (0x0009u)
#define SP16_HW_AD7147_REG_STAGE0_RESULT (0x000Bu)
#define SP16_HW_AD7147_MAX_STAGES (12u)
#define SP16_HW_ALSA_CARDS_BUF_BYTES (8192u)

#define SP16_DRM_MAX_CONNECTORS (16u)
#define SP16_DRM_MAX_CRTCS (16u)
#define SP16_DRM_MAX_ENCODERS (16u)
#define SP16_DRM_MAX_MODES (64u)

#ifndef DRM_MODE_CONNECTED
#define DRM_MODE_CONNECTED (1u)
#endif

#ifndef DRM_MODE_TYPE_PREFERRED
#define DRM_MODE_TYPE_PREFERRED (1u << 3)
#endif

#ifndef SPI_CS_WORD
#define SPI_CS_WORD (0x1000u)
#endif

/* -------------------------------------------------------------------------
 * Internal Static Slot Structures (Zero Heap Leaks)
 * ------------------------------------------------------------------------- */

#if defined(__linux__)
typedef struct sp16_drm_dumb_buf {
    uint32_t handle;
    uint32_t fb_id;
    uint32_t width;
    uint32_t height;
    uint32_t pitch;
    uint64_t size;
    uint8_t *map;
} sp16_drm_dumb_buf_t;
#endif

struct sp16_hw_display {
    atomic_bool in_use;
    int32_t fd;
    bool is_drm;
#if defined(__linux__)
    uint32_t conn_id;
    uint32_t crtc_id;
    uint32_t back_idx;
    struct drm_mode_modeinfo mode;
    sp16_drm_dumb_buf_t drm_bufs[2];
    uint8_t *fb_map;
    size_t fb_map_size;
    uint32_t fb_width;
    uint32_t fb_height;
    uint32_t fb_pitch;
    uint32_t fb_bpp;
#endif
};

struct sp16_hw_panel {
    atomic_bool in_use;
    int32_t spi_fd;
    int32_t gpio_line_fd;
    bool primed;
    uint8_t last_xready2;
};

struct sp16_hw_strip {
    atomic_bool in_use;
    int32_t spi_fd;
};

struct sp16_hw_dac {
    atomic_bool in_use;
    int32_t spi_fd;
    int32_t gpio_line_fd;
};

struct sp16_hw_alsa {
    atomic_bool in_use;
    int32_t fd_ak4458_0p;
    int32_t fd_ak4452_0p;
    int32_t fd_ak4452_0c;
    int32_t fd_ak4452_1p;
    int32_t fd_ak4452_1c;
    uint32_t rate_hz;
    uint32_t period_frames;
    uint32_t periods;
};

static struct sp16_hw_display g_display_slot;
static struct sp16_hw_panel g_panel_slot;
static struct sp16_hw_strip g_strip_slot;
static struct sp16_hw_dac g_dac_slot;
static struct sp16_hw_alsa g_alsa_slot;

/* -------------------------------------------------------------------------
 * Small Pure C11 Formatting & Syscall Helpers
 * ------------------------------------------------------------------------- */

static bool sp16_hw_acquire_slot(atomic_bool *flag)
{
    return !atomic_exchange_explicit(flag, true, memory_order_acq_rel);
}

static void sp16_hw_release_slot(atomic_bool *flag)
{
    atomic_store_explicit(flag, false, memory_order_release);
}

static size_t sp16_hw_u32_to_dec(uint32_t val, char *out, size_t cap)
{
    char rev[16];
    size_t n = 0u;
    if (out == NULL || cap < 2u) {
        return 0u;
    }
    if (val == 0u) {
        rev[n++] = '0';
    } else {
        while (val > 0u && n < sizeof(rev)) {
            rev[n++] = (char)('0' + (char)(val % 10u));
            val /= 10u;
        }
    }
    if (n + 1u > cap) {
        return 0u;
    }
    for (size_t i = 0u; i < n; ++i) {
        out[i] = rev[n - 1u - i];
    }
    out[n] = '\0';
    return n;
}

static bool sp16_hw_parse_u32(const char *s, size_t len, uint32_t *out_val)
{
    if (s == NULL || out_val == NULL || len == 0u) {
        return false;
    }
    size_t i = 0u;
    while (i < len && (s[i] == ' ' || s[i] == '\t' || s[i] == '\r' || s[i] == '\n')) {
        ++i;
    }
    if (i >= len || s[i] < '0' || s[i] > '9') {
        return false;
    }
    uint64_t acc = 0u;
    while (i < len && s[i] >= '0' && s[i] <= '9') {
        acc = acc * 10u + (uint64_t)(s[i] - '0');
        if (acc > 0xFFFFFFFFULL) {
            return false;
        }
        ++i;
    }
    *out_val = (uint32_t)acc;
    return true;
}

#if defined(__linux__)
static int sp16_hw_ioctl_retry(int fd, unsigned long req, void *arg)
{
    for (int attempt = 0; attempt < 8; ++attempt) {
        const int rc = ioctl(fd, req, arg);
        if (rc >= 0 || errno != EINTR) {
            return rc;
        }
    }
    return -1;
}

static int sp16_hw_ioctl_u32_retry(int fd, unsigned long req, unsigned long val)
{
    for (int attempt = 0; attempt < 8; ++attempt) {
        const int rc = ioctl(fd, req, val);
        if (rc >= 0 || errno != EINTR) {
            return rc;
        }
    }
    return -1;
}

static bool sp16_hw_write_all(int fd, const void *buf, size_t len)
{
    const uint8_t *p = (const uint8_t *)buf;
    size_t off = 0u;
    int retries = 0;
    while (off < len) {
        const ssize_t n = write(fd, p + off, len - off);
        if (n > 0) {
            off += (size_t)n;
        } else if (n < 0 && errno == EINTR && retries < 8) {
            ++retries;
        } else {
            return false;
        }
    }
    return true;
}

static ssize_t sp16_hw_read_bounded(int fd, char *buf, size_t max_bytes)
{
    size_t total = 0u;
    int retries = 0;
    while (total < max_bytes) {
        const ssize_t n = read(fd, buf + total, max_bytes - total);
        if (n > 0) {
            total += (size_t)n;
        } else if (n == 0) {
            break;
        } else if (errno == EINTR && retries < 8) {
            ++retries;
        } else {
            return -1;
        }
    }
    return (ssize_t)total;
}

static bool sp16_hw_build_pcm_path(
    int32_t card_idx,
    uint32_t dev_idx,
    char dir_ch,
    char out_path[SP16_HW_PATH_MAX])
{
    if (card_idx < 0 || (dir_ch != 'p' && dir_ch != 'c')) {
        return false;
    }
    char c_str[16];
    char d_str[16];
    const size_t c_len = sp16_hw_u32_to_dec((uint32_t)card_idx, c_str, sizeof(c_str));
    const size_t d_len = sp16_hw_u32_to_dec(dev_idx, d_str, sizeof(d_str));
    if (c_len == 0u || d_len == 0u) {
        return false;
    }

    static const char prefix[] = "/dev/snd/pcmC";
    const size_t prefix_len = sizeof(prefix) - 1u;
    const size_t total = prefix_len + c_len + 1u + d_len + 1u;
    if (total + 1u > SP16_HW_PATH_MAX) {
        return false;
    }

    size_t pos = 0u;
    memcpy(out_path + pos, prefix, prefix_len);
    pos += prefix_len;
    memcpy(out_path + pos, c_str, c_len);
    pos += c_len;
    out_path[pos++] = 'D';
    memcpy(out_path + pos, d_str, d_len);
    pos += d_len;
    out_path[pos++] = dir_ch;
    out_path[pos] = '\0';
    return true;
}
#endif

/* -------------------------------------------------------------------------
 * 1. Display: DRM/KMS Dumb-Buffer (/dev/dri/card0) + /dev/fb0 Fallback
 * ------------------------------------------------------------------------- */

#if defined(__linux__)
static void sp16_drm_destroy_dumb_buf(int fd, sp16_drm_dumb_buf_t *b)
{
    if (b == NULL) {
        return;
    }
    if (b->map != NULL && b->size > 0u) {
        (void)munmap(b->map, (size_t)b->size);
        b->map = NULL;
    }
    if (b->fb_id != 0u && fd >= 0) {
        unsigned int fb_id = b->fb_id;
        (void)sp16_hw_ioctl_retry(fd, DRM_IOCTL_MODE_RMFB, &fb_id);
        b->fb_id = 0u;
    }
    if (b->handle != 0u && fd >= 0) {
        struct drm_mode_destroy_dumb dreq;
        memset(&dreq, 0, sizeof(dreq));
        dreq.handle = b->handle;
        (void)sp16_hw_ioctl_retry(fd, DRM_IOCTL_MODE_DESTROY_DUMB, &dreq);
        b->handle = 0u;
    }
    b->size = 0u;
    b->pitch = 0u;
    b->width = 0u;
    b->height = 0u;
}

static bool sp16_drm_create_dumb_buf(
    int fd,
    uint32_t width,
    uint32_t height,
    sp16_drm_dumb_buf_t *out_buf)
{
    memset(out_buf, 0, sizeof(*out_buf));

    struct drm_mode_create_dumb creq;
    memset(&creq, 0, sizeof(creq));
    creq.width = width;
    creq.height = height;
    creq.bpp = 32u;
    creq.flags = 0u;
    if (sp16_hw_ioctl_retry(fd, DRM_IOCTL_MODE_CREATE_DUMB, &creq) < 0) {
        return false;
    }
    out_buf->handle = creq.handle;
    out_buf->width = width;
    out_buf->height = height;
    out_buf->pitch = creq.pitch;
    out_buf->size = creq.size;

    if (out_buf->size == 0u || out_buf->pitch < width * 4u) {
        sp16_drm_destroy_dumb_buf(fd, out_buf);
        return false;
    }

    struct drm_mode_fb_cmd fb_cmd;
    memset(&fb_cmd, 0, sizeof(fb_cmd));
    fb_cmd.width = width;
    fb_cmd.height = height;
    fb_cmd.pitch = creq.pitch;
    fb_cmd.bpp = 32u;
    fb_cmd.depth = 24u;
    fb_cmd.handle = creq.handle;
    if (sp16_hw_ioctl_retry(fd, DRM_IOCTL_MODE_ADDFB, &fb_cmd) < 0) {
        sp16_drm_destroy_dumb_buf(fd, out_buf);
        return false;
    }
    out_buf->fb_id = fb_cmd.fb_id;

    struct drm_mode_map_dumb mreq;
    memset(&mreq, 0, sizeof(mreq));
    mreq.handle = creq.handle;
    if (sp16_hw_ioctl_retry(fd, DRM_IOCTL_MODE_MAP_DUMB, &mreq) < 0) {
        sp16_drm_destroy_dumb_buf(fd, out_buf);
        return false;
    }

    void *mapped = mmap(
        NULL,
        (size_t)creq.size,
        PROT_READ | PROT_WRITE,
        MAP_SHARED,
        fd,
        (off_t)mreq.offset);
    if (mapped == MAP_FAILED) {
        sp16_drm_destroy_dumb_buf(fd, out_buf);
        return false;
    }
    out_buf->map = (uint8_t *)mapped;
    memset(out_buf->map, 0, (size_t)creq.size);
    return true;
}

static bool sp16_drm_try_open(const char *drm_path, struct sp16_hw_display *disp)
{
    const int fd = open(drm_path, O_RDWR | O_CLOEXEC);
    if (fd < 0) {
        return false;
    }

    struct drm_mode_card_res res;
    memset(&res, 0, sizeof(res));
    if (sp16_hw_ioctl_retry(fd, DRM_IOCTL_MODE_GETRESOURCES, &res) < 0) {
        (void)sp16_hw_ioctl_u32_retry(fd, DRM_IOCTL_DROP_MASTER, 0u);
        (void)close(fd);
        return false;
    }

    if (res.count_connectors == 0u || res.count_crtcs == 0u ||
        res.count_connectors > SP16_DRM_MAX_CONNECTORS ||
        res.count_crtcs > SP16_DRM_MAX_CRTCS ||
        res.count_encoders > SP16_DRM_MAX_ENCODERS) {
        (void)sp16_hw_ioctl_u32_retry(fd, DRM_IOCTL_DROP_MASTER, 0u);
        (void)close(fd);
        return false;
    }

    uint32_t conn_ids[SP16_DRM_MAX_CONNECTORS];
    uint32_t crtc_ids[SP16_DRM_MAX_CRTCS];
    uint32_t enc_ids[SP16_DRM_MAX_ENCODERS];
    memset(conn_ids, 0, sizeof(conn_ids));
    memset(crtc_ids, 0, sizeof(crtc_ids));
    memset(enc_ids, 0, sizeof(enc_ids));

    res.fb_id_ptr = 0u;
    res.count_fbs = 0u;
    res.connector_id_ptr = (uint64_t)(uintptr_t)conn_ids;
    res.crtc_id_ptr = (uint64_t)(uintptr_t)crtc_ids;
    res.encoder_id_ptr = (uint64_t)(uintptr_t)enc_ids;

    if (sp16_hw_ioctl_retry(fd, DRM_IOCTL_MODE_GETRESOURCES, &res) < 0) {
        (void)sp16_hw_ioctl_u32_retry(fd, DRM_IOCTL_DROP_MASTER, 0u);
        (void)close(fd);
        return false;
    }

    bool found = false;
    uint32_t chosen_conn_id = 0u;
    uint32_t chosen_crtc_id = 0u;
    struct drm_mode_modeinfo chosen_mode;
    memset(&chosen_mode, 0, sizeof(chosen_mode));

    for (uint32_t ci = 0u; ci < res.count_connectors && !found; ++ci) {
        struct drm_mode_get_connector conn;
        memset(&conn, 0, sizeof(conn));
        conn.connector_id = conn_ids[ci];
        if (sp16_hw_ioctl_retry(fd, DRM_IOCTL_MODE_GETCONNECTOR, &conn) < 0) {
            continue;
        }
        if (conn.connection != DRM_MODE_CONNECTED || conn.count_modes == 0u ||
            conn.count_modes > SP16_DRM_MAX_MODES ||
            conn.count_encoders > SP16_DRM_MAX_ENCODERS) {
            continue;
        }

        struct drm_mode_modeinfo modes[SP16_DRM_MAX_MODES];
        uint32_t conn_encoders[SP16_DRM_MAX_ENCODERS];
        memset(modes, 0, sizeof(modes));
        memset(conn_encoders, 0, sizeof(conn_encoders));

        conn.modes_ptr = (uint64_t)(uintptr_t)modes;
        conn.encoders_ptr = (uint64_t)(uintptr_t)conn_encoders;
        conn.props_ptr = 0u;
        conn.prop_values_ptr = 0u;
        conn.count_props = 0u;

        if (sp16_hw_ioctl_retry(fd, DRM_IOCTL_MODE_GETCONNECTOR, &conn) < 0 ||
            conn.count_modes == 0u) {
            continue;
        }

        /* Prefer exact 800x480 SP-16 CWX4352 mode, then preferred, else mode[0]. */
        uint32_t mode_idx = 0u;
        bool exact_800x480 = false;
        bool has_preferred = false;
        for (uint32_t mi = 0u; mi < conn.count_modes; ++mi) {
            if (modes[mi].hdisplay == SP16_HW_DISPLAY_WIDTH &&
                modes[mi].vdisplay == SP16_HW_DISPLAY_HEIGHT) {
                mode_idx = mi;
                exact_800x480 = true;
                break;
            }
            if (!has_preferred && (modes[mi].type & DRM_MODE_TYPE_PREFERRED) != 0u) {
                mode_idx = mi;
                has_preferred = true;
            }
        }
        (void)exact_800x480;

        /* Resolve encoder -> CRTC. */
        uint32_t crtc_id = 0u;
        if (conn.encoder_id != 0u) {
            struct drm_mode_get_encoder enc;
            memset(&enc, 0, sizeof(enc));
            enc.encoder_id = conn.encoder_id;
            if (sp16_hw_ioctl_retry(fd, DRM_IOCTL_MODE_GETENCODER, &enc) >= 0) {
                if (enc.crtc_id != 0u) {
                    crtc_id = enc.crtc_id;
                } else {
                    for (uint32_t cr = 0u; cr < res.count_crtcs; ++cr) {
                        if ((enc.possible_crtcs & (1u << cr)) != 0u) {
                            crtc_id = crtc_ids[cr];
                            break;
                        }
                    }
                }
            }
        }

        if (crtc_id == 0u) {
            for (uint32_t ei = 0u; ei < conn.count_encoders && crtc_id == 0u; ++ei) {
                struct drm_mode_get_encoder enc;
                memset(&enc, 0, sizeof(enc));
                enc.encoder_id = conn_encoders[ei];
                if (sp16_hw_ioctl_retry(fd, DRM_IOCTL_MODE_GETENCODER, &enc) < 0) {
                    continue;
                }
                for (uint32_t cr = 0u; cr < res.count_crtcs; ++cr) {
                    if ((enc.possible_crtcs & (1u << cr)) != 0u) {
                        crtc_id = crtc_ids[cr];
                        break;
                    }
                }
            }
        }

        if (crtc_id == 0u && res.count_crtcs > 0u) {
            crtc_id = crtc_ids[0];
        }

        if (crtc_id != 0u) {
            chosen_conn_id = conn.connector_id;
            chosen_crtc_id = crtc_id;
            chosen_mode = modes[mode_idx];
            found = true;
        }
    }

    if (!found) {
        (void)sp16_hw_ioctl_u32_retry(fd, DRM_IOCTL_DROP_MASTER, 0u);
        (void)close(fd);
        return false;
    }

    const uint32_t buf_w =
        (chosen_mode.hdisplay > 0u) ? (uint32_t)chosen_mode.hdisplay : SP16_HW_DISPLAY_WIDTH;
    const uint32_t buf_h =
        (chosen_mode.vdisplay > 0u) ? (uint32_t)chosen_mode.vdisplay : SP16_HW_DISPLAY_HEIGHT;

    if (!sp16_drm_create_dumb_buf(fd, buf_w, buf_h, &disp->drm_bufs[0]) ||
        !sp16_drm_create_dumb_buf(fd, buf_w, buf_h, &disp->drm_bufs[1])) {
        sp16_drm_destroy_dumb_buf(fd, &disp->drm_bufs[0]);
        sp16_drm_destroy_dumb_buf(fd, &disp->drm_bufs[1]);
        (void)sp16_hw_ioctl_u32_retry(fd, DRM_IOCTL_DROP_MASTER, 0u);
        (void)close(fd);
        return false;
    }

    disp->fd = fd;
    disp->is_drm = true;
    disp->conn_id = chosen_conn_id;
    disp->crtc_id = chosen_crtc_id;
    disp->mode = chosen_mode;
    disp->back_idx = 0u;

    /* Preserve previously registered panel fd and crash log path in CrashGuard. */
    sp16_hal_crash_guard_register_fds(
        sp16_hal_crash_guard_get_panel_fd(),
        fd,
        sp16_hal_crash_guard_get_log_path());
    return true;
}

static bool sp16_fb_try_open(const char *fb_path, struct sp16_hw_display *disp)
{
    const int fd = open(fb_path, O_RDWR | O_CLOEXEC);
    if (fd < 0) {
        return false;
    }

    struct fb_var_screeninfo vinfo;
    struct fb_fix_screeninfo finfo;
    memset(&vinfo, 0, sizeof(vinfo));
    memset(&finfo, 0, sizeof(finfo));

    if (sp16_hw_ioctl_retry(fd, FBIOGET_VSCREENINFO, &vinfo) < 0 ||
        sp16_hw_ioctl_retry(fd, FBIOGET_FSCREENINFO, &finfo) < 0) {
        (void)close(fd);
        return false;
    }

    if ((vinfo.bits_per_pixel != 32u && vinfo.bits_per_pixel != 16u) ||
        vinfo.xres == 0u || vinfo.yres == 0u ||
        finfo.line_length == 0u || finfo.smem_len == 0u) {
        (void)close(fd);
        return false;
    }

    void *mapped = mmap(
        NULL,
        (size_t)finfo.smem_len,
        PROT_READ | PROT_WRITE,
        MAP_SHARED,
        fd,
        0);
    if (mapped == MAP_FAILED) {
        (void)close(fd);
        return false;
    }

    disp->fd = fd;
    disp->is_drm = false;
    disp->fb_map = (uint8_t *)mapped;
    disp->fb_map_size = (size_t)finfo.smem_len;
    disp->fb_width = vinfo.xres;
    disp->fb_height = vinfo.yres;
    disp->fb_pitch = finfo.line_length;
    disp->fb_bpp = vinfo.bits_per_pixel;
    return true;
}
#endif

sp16_hw_display_t *sp16_hw_display_open(const char *drm_path, const char *fb_path)
{
    const char *eff_drm = (drm_path != NULL && drm_path[0] != '\0') ? drm_path : "/dev/dri/card0";
    const char *eff_fb = (fb_path != NULL && fb_path[0] != '\0') ? fb_path : "/dev/fb0";

    if (sp16_hal_is_forbidden_device_path(eff_drm) ||
        sp16_hal_is_forbidden_device_path(eff_fb)) {
        return NULL;
    }

#if defined(__linux__)
    if (!sp16_hw_acquire_slot(&g_display_slot.in_use)) {
        return NULL;
    }

    g_display_slot.fd = -1;
    g_display_slot.is_drm = false;
    g_display_slot.conn_id = 0u;
    g_display_slot.crtc_id = 0u;
    g_display_slot.back_idx = 0u;
    memset(&g_display_slot.mode, 0, sizeof(g_display_slot.mode));
    memset(g_display_slot.drm_bufs, 0, sizeof(g_display_slot.drm_bufs));
    g_display_slot.fb_map = NULL;
    g_display_slot.fb_map_size = 0u;
    g_display_slot.fb_width = 0u;
    g_display_slot.fb_height = 0u;
    g_display_slot.fb_pitch = 0u;
    g_display_slot.fb_bpp = 0u;

    if (sp16_drm_try_open(eff_drm, &g_display_slot)) {
        return &g_display_slot;
    }
    if (sp16_fb_try_open(eff_fb, &g_display_slot)) {
        return &g_display_slot;
    }

    sp16_hw_release_slot(&g_display_slot.in_use);
    return NULL;
#else
    return NULL;
#endif
}

sp16_hal_status_t sp16_hw_display_present_rgba8888(
    sp16_hw_display_t *disp,
    const uint8_t *rgba,
    size_t len)
{
    if (disp == NULL || rgba == NULL || len != SP16_HW_DISPLAY_RGBA_BYTES) {
        return SP16_HAL_ERR_INVALID_ARG;
    }

#if defined(__linux__)
    if (disp->fd < 0) {
        return SP16_HAL_ERR_INVALID_ARG;
    }

    if (disp->is_drm) {
        const uint32_t idx = disp->back_idx & 1u;
        sp16_drm_dumb_buf_t *buf = &disp->drm_bufs[idx];
        if (buf->map == NULL) {
            return SP16_HAL_ERR_SYS;
        }

        const uint32_t copy_w =
            (buf->width < SP16_HW_DISPLAY_WIDTH) ? buf->width : SP16_HW_DISPLAY_WIDTH;
        const uint32_t copy_h =
            (buf->height < SP16_HW_DISPLAY_HEIGHT) ? buf->height : SP16_HW_DISPLAY_HEIGHT;

        for (uint32_t y = 0u; y < copy_h; ++y) {
            const size_t row_off = (size_t)y * (size_t)buf->pitch;
            if (row_off + (size_t)copy_w * 4u > (size_t)buf->size) {
                break;
            }
            const uint8_t *src = rgba + (size_t)y * (size_t)SP16_HW_DISPLAY_WIDTH * 4u;
            uint8_t *dst = buf->map + row_off;
            for (uint32_t x = 0u; x < copy_w; ++x) {
                const uint32_t r = (uint32_t)src[x * 4u + 0u];
                const uint32_t g = (uint32_t)src[x * 4u + 1u];
                const uint32_t b = (uint32_t)src[x * 4u + 2u];
                const uint32_t xrgb = (r << 16) | (g << 8) | b;
                memcpy(dst + (size_t)x * 4u, &xrgb, sizeof(xrgb));
            }
        }

        struct drm_mode_crtc crtc;
        memset(&crtc, 0, sizeof(crtc));
        crtc.set_connectors_ptr = (uint64_t)(uintptr_t)&disp->conn_id;
        crtc.count_connectors = 1u;
        crtc.crtc_id = disp->crtc_id;
        crtc.fb_id = buf->fb_id;
        crtc.x = 0u;
        crtc.y = 0u;
        crtc.mode_valid = 1u;
        crtc.mode = disp->mode;

        if (sp16_hw_ioctl_retry(disp->fd, DRM_IOCTL_MODE_SETCRTC, &crtc) < 0) {
            return SP16_HAL_ERR_SYS;
        }

        disp->back_idx = idx ^ 1u;
        return SP16_HAL_OK;
    }

    if (disp->fb_map == NULL) {
        return SP16_HAL_ERR_SYS;
    }

    const uint32_t copy_w =
        (disp->fb_width < SP16_HW_DISPLAY_WIDTH) ? disp->fb_width : SP16_HW_DISPLAY_WIDTH;
    const uint32_t copy_h =
        (disp->fb_height < SP16_HW_DISPLAY_HEIGHT) ? disp->fb_height : SP16_HW_DISPLAY_HEIGHT;

    if (disp->fb_bpp == 32u) {
        for (uint32_t y = 0u; y < copy_h; ++y) {
            const size_t row_off = (size_t)y * (size_t)disp->fb_pitch;
            if (row_off + (size_t)copy_w * 4u > disp->fb_map_size) {
                break;
            }
            const uint8_t *src = rgba + (size_t)y * (size_t)SP16_HW_DISPLAY_WIDTH * 4u;
            uint8_t *dst = disp->fb_map + row_off;
            for (uint32_t x = 0u; x < copy_w; ++x) {
                const uint32_t r = (uint32_t)src[x * 4u + 0u];
                const uint32_t g = (uint32_t)src[x * 4u + 1u];
                const uint32_t b = (uint32_t)src[x * 4u + 2u];
                const uint32_t xrgb = (r << 16) | (g << 8) | b;
                memcpy(dst + (size_t)x * 4u, &xrgb, sizeof(xrgb));
            }
        }
        return SP16_HAL_OK;
    }

    if (disp->fb_bpp == 16u) {
        for (uint32_t y = 0u; y < copy_h; ++y) {
            const size_t row_off = (size_t)y * (size_t)disp->fb_pitch;
            if (row_off + (size_t)copy_w * 2u > disp->fb_map_size) {
                break;
            }
            const uint8_t *src = rgba + (size_t)y * (size_t)SP16_HW_DISPLAY_WIDTH * 4u;
            uint8_t *dst = disp->fb_map + row_off;
            for (uint32_t x = 0u; x < copy_w; ++x) {
                const uint16_t r = (uint16_t)src[x * 4u + 0u];
                const uint16_t g = (uint16_t)src[x * 4u + 1u];
                const uint16_t b = (uint16_t)src[x * 4u + 2u];
                const uint16_t rgb565 =
                    (uint16_t)(((r & 0xF8u) << 8) | ((g & 0xFCu) << 3) | (b >> 3));
                memcpy(dst + (size_t)x * 2u, &rgb565, sizeof(rgb565));
            }
        }
        return SP16_HAL_OK;
    }

    return SP16_HAL_ERR_UNSUPPORTED;
#else
    return SP16_HAL_ERR_UNSUPPORTED;
#endif
}

int32_t sp16_hw_display_fd(const sp16_hw_display_t *disp)
{
    if (disp == NULL) {
        return -1;
    }
    return disp->fd;
}

void sp16_hw_display_close(sp16_hw_display_t *disp)
{
    if (disp == NULL) {
        return;
    }

#if defined(__linux__)
    if (disp->fd >= 0) {
        if (disp->is_drm) {
            if (sp16_hal_crash_guard_get_drm_fd() == disp->fd) {
                sp16_hal_crash_guard_register_fds(
                    sp16_hal_crash_guard_get_panel_fd(),
                    -1,
                    sp16_hal_crash_guard_get_log_path());
            }
            sp16_drm_destroy_dumb_buf(disp->fd, &disp->drm_bufs[0]);
            sp16_drm_destroy_dumb_buf(disp->fd, &disp->drm_bufs[1]);
            (void)sp16_hw_ioctl_u32_retry(disp->fd, DRM_IOCTL_DROP_MASTER, 0u);
        } else if (disp->fb_map != NULL && disp->fb_map_size > 0u) {
            (void)munmap(disp->fb_map, disp->fb_map_size);
            disp->fb_map = NULL;
            disp->fb_map_size = 0u;
        }
        (void)close(disp->fd);
        disp->fd = -1;
    }
    disp->is_drm = false;
#endif
    sp16_hw_release_slot(&disp->in_use);
}

/* -------------------------------------------------------------------------
 * 2. Front Panel SPI (/dev/spidev0.1) + XREADY2 GPIO_V2 (/dev/gpiochip4)
 * ------------------------------------------------------------------------- */

static bool sp16_hw_gpio_chip_line_is_forbidden(const char *gpiochip_path, uint32_t line)
{
    if (sp16_hal_gpio_line_is_forbidden(NULL, (int32_t)line)) {
        return true;
    }
    if (gpiochip_path == NULL) {
        return true;
    }
    const char *base = strrchr(gpiochip_path, '/');
    base = (base != NULL) ? (base + 1) : gpiochip_path;
    static const char prefix[] = "gpiochip";
    const size_t prefix_len = sizeof(prefix) - 1u;
    if (strncmp(base, prefix, prefix_len) == 0) {
        uint32_t bank = 0u;
        const char *num = base + prefix_len;
        if (sp16_hw_parse_u32(num, strlen(num), &bank) && bank < 8u && line < 32u) {
            const int32_t global_pin = (int32_t)(bank * 32u + line);
            if (sp16_hal_gpio_line_is_forbidden(NULL, global_pin)) {
                return true;
            }
        }
    }
    return false;
}

sp16_hw_panel_t *sp16_hw_panel_open(
    const char *spidev_path,
    const char *gpiochip_path,
    uint32_t xready2_line)
{
    const char *eff_spi =
        (spidev_path != NULL && spidev_path[0] != '\0') ? spidev_path : "/dev/spidev0.1";
    const char *eff_gpio =
        (gpiochip_path != NULL && gpiochip_path[0] != '\0') ? gpiochip_path : "/dev/gpiochip4";

    if (sp16_hal_is_forbidden_device_path(eff_spi) ||
        sp16_hal_is_forbidden_device_path(eff_gpio) ||
        sp16_hw_gpio_chip_line_is_forbidden(eff_gpio, xready2_line)) {
        return NULL;
    }

#if defined(__linux__)
    if (xready2_line >= GPIO_V2_LINES_MAX) {
        return NULL;
    }

    if (!sp16_hw_acquire_slot(&g_panel_slot.in_use)) {
        return NULL;
    }

    const int spi_fd = open(eff_spi, O_RDWR | O_CLOEXEC);
    if (spi_fd < 0) {
        sp16_hw_release_slot(&g_panel_slot.in_use);
        return NULL;
    }

    uint32_t mode32 = (uint32_t)(SPI_MODE_1 | SPI_CS_WORD);
    uint8_t bpw = 32u;
    uint32_t speed = SP16_HW_SPI_SPEED_HZ;

    if (sp16_hw_ioctl_retry(spi_fd, SPI_IOC_WR_MODE32, &mode32) < 0 ||
        sp16_hw_ioctl_retry(spi_fd, SPI_IOC_WR_BITS_PER_WORD, &bpw) < 0 ||
        sp16_hw_ioctl_retry(spi_fd, SPI_IOC_WR_MAX_SPEED_HZ, &speed) < 0) {
        (void)close(spi_fd);
        sp16_hw_release_slot(&g_panel_slot.in_use);
        return NULL;
    }

    const int chip_fd = open(eff_gpio, O_RDWR | O_CLOEXEC);
    if (chip_fd < 0) {
        (void)close(spi_fd);
        sp16_hw_release_slot(&g_panel_slot.in_use);
        return NULL;
    }

    struct gpio_v2_line_request req;
    memset(&req, 0, sizeof(req));
    req.offsets[0] = xready2_line;
    req.num_lines = 1u;
    req.config.flags = GPIO_V2_LINE_FLAG_INPUT;
    memcpy(req.consumer, "sp16-xready2", 13u);

    const int line_rc = sp16_hw_ioctl_retry(chip_fd, GPIO_V2_GET_LINE_IOCTL, &req);
    (void)close(chip_fd);
    if (line_rc < 0 || req.fd < 0) {
        (void)close(spi_fd);
        sp16_hw_release_slot(&g_panel_slot.in_use);
        return NULL;
    }

    uint8_t init_level = 0u;
    struct gpio_v2_line_values vals;
    memset(&vals, 0, sizeof(vals));
    vals.mask = 1ULL;
    if (sp16_hw_ioctl_retry(req.fd, GPIO_V2_LINE_GET_VALUES_IOCTL, &vals) >= 0) {
        init_level = (uint8_t)(vals.bits & 1ULL);
    }

    g_panel_slot.spi_fd = spi_fd;
    g_panel_slot.gpio_line_fd = req.fd;
    g_panel_slot.primed = false;
    g_panel_slot.last_xready2 = init_level;

    sp16_hal_crash_guard_register_fds(
        spi_fd,
        sp16_hal_crash_guard_get_drm_fd(),
        sp16_hal_crash_guard_get_log_path());
    return &g_panel_slot;
#else
    return NULL;
#endif
}

sp16_hal_status_t sp16_hw_panel_xfer(
    sp16_hw_panel_t *panel,
    const uint8_t tx_in[128],
    uint8_t rx_out[128])
{
    if (panel == NULL || tx_in == NULL || rx_out == NULL) {
        return SP16_HAL_ERR_INVALID_ARG;
    }

#if defined(__linux__)
    if (panel->spi_fd < 0 || panel->gpio_line_fd < 0) {
        return SP16_HAL_ERR_INVALID_ARG;
    }

    /* Prime first exchange; gate subsequent exchanges on XREADY2 toggle (<= 5 ms). */
    if (panel->primed) {
        for (uint32_t step = 0u; step < SP16_HW_XREADY2_POLL_MAX_STEPS; ++step) {
            struct gpio_v2_line_values vals;
            memset(&vals, 0, sizeof(vals));
            vals.mask = 1ULL;
            if (sp16_hw_ioctl_retry(
                    panel->gpio_line_fd,
                    GPIO_V2_LINE_GET_VALUES_IOCTL,
                    &vals) >= 0) {
                const uint8_t cur = (uint8_t)(vals.bits & 1ULL);
                if (cur != panel->last_xready2) {
                    panel->last_xready2 = cur;
                    break;
                }
            }
            (void)sp16_hw_sleep_us(SP16_HW_XREADY2_POLL_STEP_US);
        }
    } else {
        struct gpio_v2_line_values vals;
        memset(&vals, 0, sizeof(vals));
        vals.mask = 1ULL;
        if (sp16_hw_ioctl_retry(
                panel->gpio_line_fd,
                GPIO_V2_LINE_GET_VALUES_IOCTL,
                &vals) >= 0) {
            panel->last_xready2 = (uint8_t)(vals.bits & 1ULL);
        }
    }

    uint8_t tx[SP16_HAL_PANEL_FRAME_BYTES];
    memcpy(tx, tx_in, SP16_HAL_PANEL_FRAME_BYTES);
    tx[0] = 0x02u;
    for (size_t i = 1u; i <= 96u; ++i) {
        tx[i] = sp16_hal_clamp_led_rgb((int32_t)tx[i]);
    }
    tx[110] = sp16_hal_clamp_dimmer((int32_t)tx[110]);
    tx[119] = 0xAAu;

    const uint16_t crc = sp16_hal_crc16_x25(tx, 124u);
    tx[124] = (uint8_t)(crc & 0xFFu);
    tx[125] = (uint8_t)((crc >> 8) & 0xFFu);
    tx[126] = 0u;
    tx[127] = 0u;

    sp16_hal_swab32_inplace(tx, SP16_HAL_PANEL_FRAME_BYTES);
    memset(rx_out, 0, SP16_HAL_PANEL_FRAME_BYTES);

    struct spi_ioc_transfer xfer;
    memset(&xfer, 0, sizeof(xfer));
    xfer.tx_buf = (uint64_t)(uintptr_t)tx;
    xfer.rx_buf = (uint64_t)(uintptr_t)rx_out;
    xfer.len = SP16_HAL_PANEL_FRAME_BYTES;
    xfer.speed_hz = SP16_HW_SPI_SPEED_HZ;
    xfer.bits_per_word = 32u;

    if (sp16_hw_ioctl_retry(panel->spi_fd, SPI_IOC_MESSAGE(1), &xfer) < 0) {
        return SP16_HAL_ERR_SYS;
    }

    sp16_hal_swab32_inplace(rx_out, SP16_HAL_PANEL_FRAME_BYTES);
    panel->primed = true;
    return SP16_HAL_OK;
#else
    return SP16_HAL_ERR_UNSUPPORTED;
#endif
}

int32_t sp16_hw_panel_fd(const sp16_hw_panel_t *panel)
{
    if (panel == NULL) {
        return -1;
    }
    return panel->spi_fd;
}

void sp16_hw_panel_close(sp16_hw_panel_t *panel)
{
    if (panel == NULL) {
        return;
    }

#if defined(__linux__)
    if (panel->spi_fd >= 0) {
        /* Assert HardMute (TX[102]=1) without standby cutoff before closing panel SPI. */
        uint8_t mute_tx[SP16_HAL_PANEL_FRAME_BYTES];
        uint8_t mute_rx[SP16_HAL_PANEL_FRAME_BYTES];
        sp16_hal_crash_guard_build_hard_mute_frame(mute_tx, true);
        memset(mute_rx, 0, sizeof(mute_rx));

        struct spi_ioc_transfer xfer;
        memset(&xfer, 0, sizeof(xfer));
        xfer.tx_buf = (uint64_t)(uintptr_t)mute_tx;
        xfer.rx_buf = (uint64_t)(uintptr_t)mute_rx;
        xfer.len = SP16_HAL_PANEL_FRAME_BYTES;
        xfer.speed_hz = SP16_HW_SPI_SPEED_HZ;
        xfer.bits_per_word = 32u;
        (void)sp16_hw_ioctl_retry(panel->spi_fd, SPI_IOC_MESSAGE(1), &xfer);
        (void)sp16_hw_sleep_us(3000u);

        if (sp16_hal_crash_guard_get_panel_fd() == panel->spi_fd) {
            sp16_hal_crash_guard_register_fds(
                -1,
                sp16_hal_crash_guard_get_drm_fd(),
                sp16_hal_crash_guard_get_log_path());
        }
        (void)close(panel->spi_fd);
        panel->spi_fd = -1;
    }
    if (panel->gpio_line_fd >= 0) {
        (void)close(panel->gpio_line_fd);
        panel->gpio_line_fd = -1;
    }
    panel->primed = false;
    panel->last_xready2 = 0u;
#endif
    sp16_hw_release_slot(&panel->in_use);
}

/* -------------------------------------------------------------------------
 * 3A. Touch Strip AD7147 (/dev/spidev2.0, SPI_MODE_3, 32 bpw, 1 reg/CS)
 * ------------------------------------------------------------------------- */

#if defined(__linux__)
static sp16_hal_status_t sp16_ad7147_read_reg(int spi_fd, uint16_t addr, uint16_t *out_val)
{
    uint32_t tx_word = sp16_hal_ad7147_encode_read(addr);
    uint32_t rx_word = 0u;

    struct spi_ioc_transfer xfer;
    memset(&xfer, 0, sizeof(xfer));
    xfer.tx_buf = (uint64_t)(uintptr_t)&tx_word;
    xfer.rx_buf = (uint64_t)(uintptr_t)&rx_word;
    xfer.len = sizeof(tx_word);
    xfer.speed_hz = SP16_HW_SPI_SPEED_HZ;
    xfer.bits_per_word = 32u;
    xfer.cs_change = 0u;

    if (sp16_hw_ioctl_retry(spi_fd, SPI_IOC_MESSAGE(1), &xfer) < 0) {
        return SP16_HAL_ERR_SYS;
    }

    *out_val = (uint16_t)(rx_word & 0xFFFFu);
    return SP16_HAL_OK;
}
#endif

sp16_hw_strip_t *sp16_hw_strip_open(const char *spidev_path)
{
    const char *eff_spi =
        (spidev_path != NULL && spidev_path[0] != '\0') ? spidev_path : "/dev/spidev2.0";

    if (sp16_hal_is_forbidden_device_path(eff_spi)) {
        return NULL;
    }

#if defined(__linux__)
    if (!sp16_hw_acquire_slot(&g_strip_slot.in_use)) {
        return NULL;
    }

    const int spi_fd = open(eff_spi, O_RDWR | O_CLOEXEC);
    if (spi_fd < 0) {
        sp16_hw_release_slot(&g_strip_slot.in_use);
        return NULL;
    }

    uint32_t mode32 = (uint32_t)SPI_MODE_3;
    uint8_t bpw = 32u;
    uint32_t speed = SP16_HW_SPI_SPEED_HZ;

    if (sp16_hw_ioctl_retry(spi_fd, SPI_IOC_WR_MODE32, &mode32) < 0 ||
        sp16_hw_ioctl_retry(spi_fd, SPI_IOC_WR_BITS_PER_WORD, &bpw) < 0 ||
        sp16_hw_ioctl_retry(spi_fd, SPI_IOC_WR_MAX_SPEED_HZ, &speed) < 0) {
        (void)close(spi_fd);
        sp16_hw_release_slot(&g_strip_slot.in_use);
        return NULL;
    }

    g_strip_slot.spi_fd = spi_fd;
    return &g_strip_slot;
#else
    return NULL;
#endif
}

sp16_hal_status_t sp16_hw_strip_read_pos(
    sp16_hw_strip_t *strip,
    uint8_t *out_pos,
    bool *out_contact)
{
    if (strip == NULL || out_pos == NULL || out_contact == NULL) {
        return SP16_HAL_ERR_INVALID_ARG;
    }

#if defined(__linux__)
    if (strip->spi_fd < 0) {
        return SP16_HAL_ERR_INVALID_ARG;
    }

    /* Read 1 register per CS frame: STAGE_HIGH_LIMIT_INT (0x0009). */
    uint16_t high_int = 0u;
    const sp16_hal_status_t rc =
        sp16_ad7147_read_reg(strip->spi_fd, SP16_HW_AD7147_REG_STAGE_HIGH_INT, &high_int);
    if (rc != SP16_HAL_OK) {
        return rc;
    }

    const uint16_t touched_mask = (uint16_t)(high_int & 0x0FFFu);
    if (touched_mask == 0u) {
        *out_pos = 0u;
        *out_contact = false;
        return SP16_HAL_OK;
    }

    const uint32_t max_stage = ((touched_mask & 0x0F00u) != 0u) ? 11u : 7u;
    uint64_t weighted_sum = 0u;
    uint64_t weight_total = 0u;
    uint32_t bit_sum = 0u;
    uint32_t bit_count = 0u;

    for (uint32_t s = 0u; s <= max_stage && s < SP16_HW_AD7147_MAX_STAGES; ++s) {
        if ((touched_mask & (uint16_t)(1u << s)) == 0u) {
            continue;
        }
        uint16_t cdc_val = 0u;
        const sp16_hal_status_t r_rc = sp16_ad7147_read_reg(
            strip->spi_fd,
            (uint16_t)(SP16_HW_AD7147_REG_STAGE0_RESULT + s),
            &cdc_val);
        if (r_rc != SP16_HAL_OK) {
            return r_rc;
        }
        weighted_sum += (uint64_t)s * (uint64_t)cdc_val;
        weight_total += (uint64_t)cdc_val;
        bit_sum += s;
        bit_count += 1u;
    }

    uint32_t raw_pos = 0u;
    if (weight_total > 0u) {
        const uint64_t denom = weight_total * (uint64_t)max_stage;
        raw_pos = (uint32_t)((weighted_sum * 127u + (denom / 2u)) / denom);
    } else if (bit_count > 0u) {
        const uint32_t denom = bit_count * max_stage;
        raw_pos = (bit_sum * 127u + (denom / 2u)) / denom;
    }
    if (raw_pos > 127u) {
        raw_pos = 127u;
    }

    *out_pos = sp16_hal_ad7147_decode_pos((uint8_t)raw_pos, 0x80u, out_contact);
    return SP16_HAL_OK;
#else
    return SP16_HAL_ERR_UNSUPPORTED;
#endif
}

int32_t sp16_hw_strip_fd(const sp16_hw_strip_t *strip)
{
    if (strip == NULL) {
        return -1;
    }
    return strip->spi_fd;
}

void sp16_hw_strip_close(sp16_hw_strip_t *strip)
{
    if (strip == NULL) {
        return;
    }

#if defined(__linux__)
    if (strip->spi_fd >= 0) {
        (void)close(strip->spi_fd);
        strip->spi_fd = -1;
    }
#endif
    sp16_hw_release_slot(&strip->in_use);
}

/* -------------------------------------------------------------------------
 * 3B. Prophet-6 DAC7811 (/dev/spidev4.0) + SEL_xDSF_THRU=0 (ERR-11)
 * ------------------------------------------------------------------------- */

sp16_hw_dac_t *sp16_hw_dac_open(
    const char *spidev_path,
    const char *gpiochip_path,
    uint32_t sel_dsf_thru_line)
{
    const char *eff_spi =
        (spidev_path != NULL && spidev_path[0] != '\0') ? spidev_path : "/dev/spidev4.0";
    const char *eff_gpio =
        (gpiochip_path != NULL && gpiochip_path[0] != '\0') ? gpiochip_path : "/dev/gpiochip4";

    if (sp16_hal_is_forbidden_device_path(eff_spi) ||
        sp16_hal_is_forbidden_device_path(eff_gpio)) {
        return NULL;
    }

    /* Enforce H-05 and ERR-11 (SEL_xDSF_THRU pin 133 held strictly at 0). */
    if (sp16_hal_gpio_line_is_forbidden("SEL_xDSF_THRU", 133) ||
        sp16_hw_gpio_chip_line_is_forbidden(eff_gpio, sel_dsf_thru_line) ||
        !sp16_hal_gpio_sel_dsf_thru_allowed_value(0u)) {
        return NULL;
    }

#if defined(__linux__)
    if (sel_dsf_thru_line >= GPIO_V2_LINES_MAX) {
        return NULL;
    }

    if (!sp16_hw_acquire_slot(&g_dac_slot.in_use)) {
        return NULL;
    }

    const int spi_fd = open(eff_spi, O_RDWR | O_CLOEXEC);
    if (spi_fd < 0) {
        sp16_hw_release_slot(&g_dac_slot.in_use);
        return NULL;
    }

    uint32_t mode32 = (uint32_t)SPI_MODE_1;
    uint8_t bpw = 8u;
    uint32_t speed = SP16_HW_SPI_SPEED_HZ;

    if (sp16_hw_ioctl_retry(spi_fd, SPI_IOC_WR_MODE32, &mode32) < 0 ||
        sp16_hw_ioctl_retry(spi_fd, SPI_IOC_WR_BITS_PER_WORD, &bpw) < 0 ||
        sp16_hw_ioctl_retry(spi_fd, SPI_IOC_WR_MAX_SPEED_HZ, &speed) < 0) {
        (void)close(spi_fd);
        sp16_hw_release_slot(&g_dac_slot.in_use);
        return NULL;
    }

    const int chip_fd = open(eff_gpio, O_RDWR | O_CLOEXEC);
    if (chip_fd < 0) {
        (void)close(spi_fd);
        sp16_hw_release_slot(&g_dac_slot.in_use);
        return NULL;
    }

    struct gpio_v2_line_request req;
    memset(&req, 0, sizeof(req));
    req.offsets[0] = sel_dsf_thru_line;
    req.num_lines = 1u;
    req.config.flags = GPIO_V2_LINE_FLAG_OUTPUT;
    req.config.num_attrs = 1u;
    req.config.attrs[0].attr.id = GPIO_V2_LINE_ATTR_ID_OUTPUT_VALUES;
    req.config.attrs[0].attr.values = 0ULL;
    req.config.attrs[0].mask = 1ULL;
    memcpy(req.consumer, "sp16-sel-dsf", 13u);

    const int line_rc = sp16_hw_ioctl_retry(chip_fd, GPIO_V2_GET_LINE_IOCTL, &req);
    (void)close(chip_fd);
    if (line_rc < 0 || req.fd < 0) {
        (void)close(spi_fd);
        sp16_hw_release_slot(&g_dac_slot.in_use);
        return NULL;
    }

    g_dac_slot.spi_fd = spi_fd;
    g_dac_slot.gpio_line_fd = req.fd;
    return &g_dac_slot;
#else
    return NULL;
#endif
}

sp16_hal_status_t sp16_hw_dac_write_code(sp16_hw_dac_t *dac, int32_t code)
{
    if (dac == NULL) {
        return SP16_HAL_ERR_INVALID_ARG;
    }

#if defined(__linux__)
    if (dac->spi_fd < 0) {
        return SP16_HAL_ERR_INVALID_ARG;
    }

    uint8_t be[2];
    (void)sp16_hal_dac7811_encode_be(code, be);

    struct spi_ioc_transfer xfer;
    memset(&xfer, 0, sizeof(xfer));
    xfer.tx_buf = (uint64_t)(uintptr_t)be;
    xfer.rx_buf = 0u;
    xfer.len = 2u;
    xfer.speed_hz = SP16_HW_SPI_SPEED_HZ;
    xfer.bits_per_word = 8u;

    if (sp16_hw_ioctl_retry(dac->spi_fd, SPI_IOC_MESSAGE(1), &xfer) < 0) {
        return SP16_HAL_ERR_SYS;
    }

    return SP16_HAL_OK;
#else
    (void)code;
    return SP16_HAL_ERR_UNSUPPORTED;
#endif
}

int32_t sp16_hw_dac_fd(const sp16_hw_dac_t *dac)
{
    if (dac == NULL) {
        return -1;
    }
    return dac->spi_fd;
}

void sp16_hw_dac_close(sp16_hw_dac_t *dac)
{
    if (dac == NULL) {
        return;
    }

#if defined(__linux__)
    if (dac->gpio_line_fd >= 0) {
        (void)close(dac->gpio_line_fd);
        dac->gpio_line_fd = -1;
    }
    if (dac->spi_fd >= 0) {
        (void)close(dac->spi_fd);
        dac->spi_fd = -1;
    }
#endif
    sp16_hw_release_slot(&dac->in_use);
}

/* -------------------------------------------------------------------------
 * 4. Triple-SSI Linux Kernel ALSA PCM (Zero libasound, RED-09 Teardown)
 * ------------------------------------------------------------------------- */

int32_t sp16_hw_alsa_parse_cards_buf(const char *buf, size_t len, const char *card_name)
{
    if (buf == NULL || card_name == NULL || card_name[0] == '\0') {
        return -1;
    }

    const size_t target_len = strlen(card_name);
    size_t pos = 0u;

    while (pos < len) {
        const size_t line_start = pos;
        while (pos < len && buf[pos] != '\n') {
            ++pos;
        }
        const size_t line_end = pos;
        if (pos < len && buf[pos] == '\n') {
            ++pos;
        }

        size_t i = line_start;
        while (i < line_end && (buf[i] == ' ' || buf[i] == '\t')) {
            ++i;
        }
        if (i >= line_end || buf[i] < '0' || buf[i] > '9') {
            continue;
        }

        uint32_t card_idx = 0u;
        bool overflow = false;
        while (i < line_end && buf[i] >= '0' && buf[i] <= '9') {
            const uint32_t digit = (uint32_t)(buf[i] - '0');
            if (card_idx > 100000u) {
                overflow = true;
                break;
            }
            card_idx = card_idx * 10u + digit;
            ++i;
        }
        if (overflow) {
            continue;
        }

        while (i < line_end && (buf[i] == ' ' || buf[i] == '\t')) {
            ++i;
        }
        if (i >= line_end || buf[i] != '[') {
            continue;
        }
        ++i; /* Skip '[' */

        const size_t name_start = i;
        while (i < line_end && buf[i] != ']') {
            ++i;
        }
        if (i >= line_end || buf[i] != ']') {
            continue;
        }

        size_t name_end = i;
        while (name_end > name_start &&
               (buf[name_end - 1u] == ' ' || buf[name_end - 1u] == '\t')) {
            --name_end;
        }

        const size_t name_len = name_end - name_start;
        if (name_len == target_len && memcmp(buf + name_start, card_name, target_len) == 0) {
            return (int32_t)card_idx;
        }
    }

    return -1;
}

int32_t sp16_hw_alsa_find_card_by_name(const char *card_name)
{
    if (card_name == NULL || card_name[0] == '\0') {
        return -1;
    }

#if defined(__linux__)
    const int fd = open("/proc/asound/cards", O_RDONLY | O_CLOEXEC);
    if (fd < 0) {
        return -1;
    }

    char buf[SP16_HW_ALSA_CARDS_BUF_BYTES];
    const ssize_t n = sp16_hw_read_bounded(fd, buf, sizeof(buf));
    (void)close(fd);
    if (n <= 0) {
        return -1;
    }

    return sp16_hw_alsa_parse_cards_buf(buf, (size_t)n, card_name);
#else
    return -1;
#endif
}

#if defined(__linux__)
static void sp16_alsa_mask_set_single(
    struct snd_pcm_hw_params *params,
    unsigned int param,
    unsigned int val)
{
    if (param > SNDRV_PCM_HW_PARAM_LAST_MASK) {
        return;
    }
    struct snd_mask *mask = &params->masks[param - SNDRV_PCM_HW_PARAM_FIRST_MASK];
    memset(mask->bits, 0, sizeof(mask->bits));
    const unsigned int word = val >> 5;
    if (word < (sizeof(mask->bits) / sizeof(mask->bits[0]))) {
        mask->bits[word] = (1u << (val & 31u));
    }
}

static void sp16_alsa_interval_set_exact(
    struct snd_pcm_hw_params *params,
    unsigned int param,
    unsigned int val)
{
    if (param < SNDRV_PCM_HW_PARAM_FIRST_INTERVAL ||
        param > SNDRV_PCM_HW_PARAM_LAST_INTERVAL) {
        return;
    }
    struct snd_interval *iv = &params->intervals[param - SNDRV_PCM_HW_PARAM_FIRST_INTERVAL];
    iv->min = val;
    iv->max = val;
    iv->openmin = 0u;
    iv->openmax = 0u;
    iv->integer = 1u;
    iv->empty = 0u;
}

static int sp16_alsa_open_and_configure_pcm(
    int32_t card_idx,
    uint32_t dev_idx,
    char dir_ch,
    unsigned int format,
    uint32_t channels,
    uint32_t rate_hz,
    uint32_t period_frames,
    uint32_t periods)
{
    char pcm_path[SP16_HW_PATH_MAX];
    if (!sp16_hw_build_pcm_path(card_idx, dev_idx, dir_ch, pcm_path)) {
        return -1;
    }
    if (sp16_hal_is_forbidden_device_path(pcm_path)) {
        return -1;
    }

    const int fd = open(pcm_path, O_RDWR | O_CLOEXEC);
    if (fd < 0) {
        return -1;
    }

    struct snd_pcm_hw_params hw;
    memset(&hw, 0, sizeof(hw));

    const size_t mask_count =
        (size_t)(SNDRV_PCM_HW_PARAM_LAST_MASK - SNDRV_PCM_HW_PARAM_FIRST_MASK + 1);
    for (size_t m = 0u; m < mask_count; ++m) {
        memset(hw.masks[m].bits, 0xFF, sizeof(hw.masks[m].bits));
    }

    const size_t iv_count =
        (size_t)(SNDRV_PCM_HW_PARAM_LAST_INTERVAL - SNDRV_PCM_HW_PARAM_FIRST_INTERVAL + 1);
    for (size_t iv = 0u; iv < iv_count; ++iv) {
        hw.intervals[iv].min = 0u;
        hw.intervals[iv].max = 0xFFFFFFFFu;
    }

    hw.rmask = 0xFFFFFFFFu;
    hw.cmask = 0u;
    hw.info = 0xFFFFFFFFu;

    sp16_alsa_mask_set_single(
        &hw,
        SNDRV_PCM_HW_PARAM_ACCESS,
        (unsigned int)SNDRV_PCM_ACCESS_RW_INTERLEAVED);
    sp16_alsa_mask_set_single(&hw, SNDRV_PCM_HW_PARAM_FORMAT, format);
    sp16_alsa_mask_set_single(
        &hw,
        SNDRV_PCM_HW_PARAM_SUBFORMAT,
        (unsigned int)SNDRV_PCM_SUBFORMAT_STD);

    sp16_alsa_interval_set_exact(&hw, SNDRV_PCM_HW_PARAM_CHANNELS, channels);
    sp16_alsa_interval_set_exact(&hw, SNDRV_PCM_HW_PARAM_RATE, rate_hz);
    sp16_alsa_interval_set_exact(&hw, SNDRV_PCM_HW_PARAM_PERIOD_SIZE, period_frames);
    sp16_alsa_interval_set_exact(&hw, SNDRV_PCM_HW_PARAM_PERIODS, periods);

    if (sp16_hw_ioctl_retry(fd, SNDRV_PCM_IOCTL_HW_PARAMS, &hw) < 0) {
        (void)close(fd);
        return -1;
    }

    const snd_pcm_uframes_t eff_period =
        (snd_pcm_uframes_t)hw.intervals[SNDRV_PCM_HW_PARAM_PERIOD_SIZE -
                                        SNDRV_PCM_HW_PARAM_FIRST_INTERVAL]
            .min;
    const snd_pcm_uframes_t eff_buffer =
        (snd_pcm_uframes_t)hw.intervals[SNDRV_PCM_HW_PARAM_BUFFER_SIZE -
                                        SNDRV_PCM_HW_PARAM_FIRST_INTERVAL]
            .min;

    struct snd_pcm_sw_params sw;
    memset(&sw, 0, sizeof(sw));
    sw.tstamp_mode = SNDRV_PCM_TSTAMP_NONE;
    sw.period_step = 1u;
    sw.avail_min = (eff_period > 0u) ? eff_period : (snd_pcm_uframes_t)period_frames;
    sw.xfer_align = 1u;
    sw.start_threshold = sw.avail_min;
    sw.stop_threshold =
        (eff_buffer > 0u) ? eff_buffer : (snd_pcm_uframes_t)(period_frames * periods);
    sw.silence_threshold = 0u;
    sw.silence_size = 0u;

    if (sp16_hw_ioctl_retry(fd, SNDRV_PCM_IOCTL_SW_PARAMS, &sw) < 0) {
        (void)close(fd);
        return -1;
    }

    if (sp16_hw_ioctl_u32_retry(fd, SNDRV_PCM_IOCTL_PREPARE, 0u) < 0) {
        (void)close(fd);
        return -1;
    }

    return fd;
}

static void sp16_alsa_drop_and_close_fd(int32_t *fd_slot)
{
    if (fd_slot != NULL && *fd_slot >= 0) {
        (void)sp16_hw_ioctl_u32_retry(*fd_slot, SNDRV_PCM_IOCTL_DROP, 0u);
        (void)close(*fd_slot);
        *fd_slot = -1;
    }
}
#endif

sp16_hw_alsa_t *sp16_hw_alsa_open_tdm16(
    uint32_t rate_hz,
    uint32_t period_frames,
    uint32_t periods)
{
    if (rate_hz == 0u || period_frames == 0u || periods < 2u) {
        return NULL;
    }

#if defined(__linux__)
    const int32_t card_idx = sp16_hw_alsa_find_card_by_name("ak4458audio");
    if (card_idx < 0) {
        return NULL;
    }

    if (!sp16_hw_acquire_slot(&g_alsa_slot.in_use)) {
        return NULL;
    }

    g_alsa_slot.fd_ak4458_0p = -1;
    g_alsa_slot.fd_ak4452_0p = -1;
    g_alsa_slot.fd_ak4452_0c = -1;
    g_alsa_slot.fd_ak4452_1p = -1;
    g_alsa_slot.fd_ak4452_1c = -1;
    g_alsa_slot.rate_hz = rate_hz;
    g_alsa_slot.period_frames = period_frames;
    g_alsa_slot.periods = periods;

    const int fd = sp16_alsa_open_and_configure_pcm(
        card_idx,
        0u,
        'p',
        (unsigned int)SNDRV_PCM_FORMAT_S16_LE,
        SP16_HW_ALSA_TDM16_CHANNELS,
        rate_hz,
        period_frames,
        periods);
    if (fd < 0) {
        sp16_hw_release_slot(&g_alsa_slot.in_use);
        return NULL;
    }

    g_alsa_slot.fd_ak4458_0p = fd;
    return &g_alsa_slot;
#else
    return NULL;
#endif
}

sp16_hal_status_t sp16_hw_alsa_open_ak4452_streams(
    sp16_hw_alsa_t *alsa,
    bool open_master_0p,
    bool open_master_0c,
    bool open_slave_1p,
    bool open_slave_1c)
{
    if (alsa == NULL) {
        return SP16_HAL_ERR_INVALID_ARG;
    }

#if defined(__linux__)
    if (alsa->fd_ak4458_0p < 0) {
        return SP16_HAL_ERR_INVALID_ARG;
    }

    /* Slave SSI3 (dev 1) requires master SSI2 (dev 0) running first. */
    if ((open_slave_1p || open_slave_1c) &&
        !open_master_0p && !open_master_0c &&
        alsa->fd_ak4452_0p < 0 && alsa->fd_ak4452_0c < 0) {
        return SP16_HAL_ERR_INVALID_ARG;
    }

    const int32_t card_idx = sp16_hw_alsa_find_card_by_name("ak4452audio");
    if (card_idx < 0) {
        return SP16_HAL_ERR_SYS;
    }

    if (open_master_0p && alsa->fd_ak4452_0p < 0) {
        alsa->fd_ak4452_0p = sp16_alsa_open_and_configure_pcm(
            card_idx,
            0u,
            'p',
            (unsigned int)SNDRV_PCM_FORMAT_S24_LE,
            2u,
            alsa->rate_hz,
            alsa->period_frames,
            alsa->periods);
        if (alsa->fd_ak4452_0p < 0) {
            return SP16_HAL_ERR_SYS;
        }
    }

    if (open_master_0c && alsa->fd_ak4452_0c < 0) {
        alsa->fd_ak4452_0c = sp16_alsa_open_and_configure_pcm(
            card_idx,
            0u,
            'c',
            (unsigned int)SNDRV_PCM_FORMAT_S24_LE,
            2u,
            alsa->rate_hz,
            alsa->period_frames,
            alsa->periods);
        if (alsa->fd_ak4452_0c < 0) {
            return SP16_HAL_ERR_SYS;
        }
    }

    if (open_slave_1p && alsa->fd_ak4452_1p < 0) {
        alsa->fd_ak4452_1p = sp16_alsa_open_and_configure_pcm(
            card_idx,
            1u,
            'p',
            (unsigned int)SNDRV_PCM_FORMAT_S24_LE,
            2u,
            alsa->rate_hz,
            alsa->period_frames,
            alsa->periods);
        if (alsa->fd_ak4452_1p < 0) {
            return SP16_HAL_ERR_SYS;
        }
    }

    if (open_slave_1c && alsa->fd_ak4452_1c < 0) {
        alsa->fd_ak4452_1c = sp16_alsa_open_and_configure_pcm(
            card_idx,
            1u,
            'c',
            (unsigned int)SNDRV_PCM_FORMAT_S24_LE,
            2u,
            alsa->rate_hz,
            alsa->period_frames,
            alsa->periods);
        if (alsa->fd_ak4452_1c < 0) {
            return SP16_HAL_ERR_SYS;
        }
    }

    return SP16_HAL_OK;
#else
    (void)open_master_0p;
    (void)open_master_0c;
    (void)open_slave_1p;
    (void)open_slave_1c;
    return SP16_HAL_ERR_UNSUPPORTED;
#endif
}

sp16_hal_status_t sp16_hw_alsa_write_tdm16(
    sp16_hw_alsa_t *alsa,
    const int16_t *interleaved,
    uint32_t frames,
    uint32_t *out_xruns)
{
    if (alsa == NULL || interleaved == NULL) {
        return SP16_HAL_ERR_INVALID_ARG;
    }
    if (frames == 0u) {
        return SP16_HAL_OK;
    }

#if defined(__linux__)
    if (alsa->fd_ak4458_0p < 0) {
        return SP16_HAL_ERR_INVALID_ARG;
    }

    uint32_t written = 0u;
    uint32_t remaining = frames;
    int xrun_recoveries = 0;

    while (remaining > 0u) {
        struct snd_xferi xfer;
        memset(&xfer, 0, sizeof(xfer));
        const int16_t *chunk =
            interleaved + (size_t)written * (size_t)SP16_HW_ALSA_TDM16_CHANNELS;
        xfer.buf = (void *)(uintptr_t)(const void *)chunk;
        xfer.frames = (snd_pcm_uframes_t)remaining;
        xfer.result = 0;

        const int rc = ioctl(alsa->fd_ak4458_0p, SNDRV_PCM_IOCTL_WRITEI_FRAMES, &xfer);
        if (rc < 0) {
            if (errno == EINTR) {
                continue;
            }
            if (errno == EPIPE && xrun_recoveries < 4) {
                ++xrun_recoveries;
                if (out_xruns != NULL) {
                    *out_xruns += 1u;
                }
                if (sp16_hw_ioctl_u32_retry(
                        alsa->fd_ak4458_0p,
                        SNDRV_PCM_IOCTL_PREPARE,
                        0u) < 0) {
                    return SP16_HAL_ERR_SYS;
                }
                continue;
            }
            return SP16_HAL_ERR_SYS;
        }

        if (xfer.result <= 0) {
            return SP16_HAL_ERR_SYS;
        }
        const uint32_t done = (uint32_t)xfer.result;
        if (done > remaining) {
            return SP16_HAL_ERR_SYS;
        }
        written += done;
        remaining -= done;
    }

    return SP16_HAL_OK;
#else
    (void)out_xruns;
    return SP16_HAL_ERR_UNSUPPORTED;
#endif
}

int32_t sp16_hw_alsa_fd(const sp16_hw_alsa_t *alsa)
{
    if (alsa == NULL) {
        return -1;
    }
    return alsa->fd_ak4458_0p;
}

void sp16_hw_alsa_close(sp16_hw_alsa_t *alsa)
{
    if (alsa == NULL) {
        return;
    }

#if defined(__linux__)
    /* Mandatory RED-09 slave-first teardown order:
     * ak4452,1c -> ak4452,1p -> ak4452,0c -> ak4452,0p -> ak4458,0p.
     */
    sp16_alsa_drop_and_close_fd(&alsa->fd_ak4452_1c);
    sp16_alsa_drop_and_close_fd(&alsa->fd_ak4452_1p);
    sp16_alsa_drop_and_close_fd(&alsa->fd_ak4452_0c);
    sp16_alsa_drop_and_close_fd(&alsa->fd_ak4452_0p);
    sp16_alsa_drop_and_close_fd(&alsa->fd_ak4458_0p);
#endif
    alsa->rate_hz = 0u;
    alsa->period_frames = 0u;
    alsa->periods = 0u;
    sp16_hw_release_slot(&alsa->in_use);
}

/* -------------------------------------------------------------------------
 * 5. Backlight sysfs (INV-MS-BL Adaptive pwm-backlight*)
 * ------------------------------------------------------------------------- */

sp16_hal_status_t sp16_hw_backlight_set_step(const char *dir_path, uint8_t step)
{
    if (dir_path == NULL || dir_path[0] != '/') {
        return SP16_HAL_ERR_INVALID_ARG;
    }

    size_t dir_len = strlen(dir_path);
    while (dir_len > 1u && dir_path[dir_len - 1u] == '/') {
        --dir_len;
    }

    static const char bright_suffix[] = "/brightness";
    static const char max_suffix[] = "/max_brightness";
    const size_t bright_suf_len = sizeof(bright_suffix) - 1u;
    const size_t max_suf_len = sizeof(max_suffix) - 1u;

    if (dir_len + max_suf_len + 1u > SP16_HW_PATH_MAX) {
        return SP16_HAL_ERR_INVALID_ARG;
    }

    char bright_path[SP16_HW_PATH_MAX];
    char max_path[SP16_HW_PATH_MAX];
    memcpy(bright_path, dir_path, dir_len);
    memcpy(bright_path + dir_len, bright_suffix, bright_suf_len + 1u);
    memcpy(max_path, dir_path, dir_len);
    memcpy(max_path + dir_len, max_suffix, max_suf_len + 1u);

    if (sp16_hal_is_forbidden_device_path(dir_path) ||
        sp16_hal_is_forbidden_device_path(bright_path) ||
        sp16_hal_is_forbidden_device_path(max_path)) {
        return SP16_HAL_ERR_FORBIDDEN_PATH;
    }

    if (!sp16_hal_is_valid_backlight_path(bright_path)) {
        return SP16_HAL_ERR_INVALID_ARG;
    }

#if defined(__linux__)
    const int max_fd = open(max_path, O_RDONLY | O_NOFOLLOW | O_CLOEXEC);
    if (max_fd < 0) {
        return SP16_HAL_ERR_SYS;
    }

    char max_buf[32];
    const ssize_t n_read = sp16_hw_read_bounded(max_fd, max_buf, sizeof(max_buf) - 1u);
    (void)close(max_fd);
    if (n_read <= 0) {
        return SP16_HAL_ERR_SYS;
    }
    max_buf[n_read] = '\0';

    uint32_t max_b = 0u;
    if (!sp16_hw_parse_u32(max_buf, (size_t)n_read, &max_b)) {
        return SP16_HAL_ERR_SYS;
    }

    const uint8_t sysfs_val = sp16_hal_backlight_step_to_sysfs_value(step, max_b);
    char val_buf[16];
    const size_t val_len = sp16_hw_u32_to_dec((uint32_t)sysfs_val, val_buf, sizeof(val_buf) - 1u);
    if (val_len == 0u) {
        return SP16_HAL_ERR_SYS;
    }
    val_buf[val_len] = '\n';

    const int b_fd = open(bright_path, O_WRONLY | O_NOFOLLOW | O_CLOEXEC);
    if (b_fd < 0) {
        return SP16_HAL_ERR_SYS;
    }
    const bool ok = sp16_hw_write_all(b_fd, val_buf, val_len + 1u);
    const int close_rc = close(b_fd);
    if (!ok || close_rc != 0) {
        return SP16_HAL_ERR_SYS;
    }

    return SP16_HAL_OK;
#else
    (void)step;
    return SP16_HAL_ERR_UNSUPPORTED;
#endif
}

/* -------------------------------------------------------------------------
 * 6. Real-Time SCHED_FIFO Scheduling & Monotonic Microsecond Sleep
 * ------------------------------------------------------------------------- */

sp16_hal_status_t sp16_hw_rt_set_fifo(int32_t prio)
{
#if defined(__linux__)
    const int min_p = sched_get_priority_min(SCHED_FIFO);
    const int max_p = sched_get_priority_max(SCHED_FIFO);
    if (min_p < 0 || max_p < 0) {
        return SP16_HAL_ERR_SYS;
    }
    if (prio < (int32_t)min_p || prio > (int32_t)max_p) {
        return SP16_HAL_ERR_INVALID_ARG;
    }

    struct sched_param sp;
    memset(&sp, 0, sizeof(sp));
    sp.sched_priority = (int)prio;
    if (sched_setscheduler(0, SCHED_FIFO, &sp) != 0) {
        return SP16_HAL_ERR_SYS;
    }
    return SP16_HAL_OK;
#else
    if (prio < 1 || prio > 99) {
        return SP16_HAL_ERR_INVALID_ARG;
    }
    return SP16_HAL_ERR_UNSUPPORTED;
#endif
}

sp16_hal_status_t sp16_hw_sleep_us(uint32_t us)
{
    if (us == 0u) {
        return SP16_HAL_OK;
    }

#if defined(__linux__)
    struct timespec req;
    struct timespec rem;
    req.tv_sec = (time_t)(us / 1000000u);
    req.tv_nsec = (long)((us % 1000000u) * 1000u);

    for (int attempt = 0; attempt < 16; ++attempt) {
        const int rc = clock_nanosleep(CLOCK_MONOTONIC, 0, &req, &rem);
        if (rc == 0) {
            return SP16_HAL_OK;
        }
        if (rc == EINTR) {
            req = rem;
            continue;
        }
        return SP16_HAL_ERR_SYS;
    }
    return SP16_HAL_OK;
#else
    return SP16_HAL_ERR_UNSUPPORTED;
#endif
}
