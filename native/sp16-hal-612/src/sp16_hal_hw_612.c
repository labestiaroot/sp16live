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
#include <dlfcn.h>
#include <drm/drm.h>
#include <drm/drm_mode.h>
#include <errno.h>
#include <fcntl.h>
#include <linux/fb.h>
#include <linux/futex.h>
#include <linux/gpio.h>
#include <linux/spi/spidev.h>
#include <poll.h>
#include <sched.h>
#include <sound/asound.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <sys/mount.h>
#include <sys/statvfs.h>
#include <sys/syscall.h>
#include <time.h>
#include <unistd.h>
#endif

#define SP16_HW_PATH_MAX (512u)
#define SP16_HW_SPI_SPEED_HZ (1500000u)
#define SP16_HW_XREADY2_POLL_STEP_US (100u)
#define SP16_HW_XREADY2_POLL_MAX_STEPS (11u) /* Stock subucom_spi / djs_panel: 11 * 100 us = 1.1 ms */
#define SP16_HW_PANEL_TICK_US (3000u)
#define SP16_HW_PANEL_SHUTDOWN_FRAMES (4u) /* >= 4 XREADY2-gated frames (>= 12 ms Trap C hold) */
#define SP16_HW_DRM_FLIP_TIMEOUT_MS (18)
#define SP16_HW_AD7147_REG_PWR_CONTROL (0x0000u)
#define SP16_HW_AD7147_REG_STAGE_CAL_EN (0x0001u)
#define SP16_HW_AD7147_REG_AMB_COMP_CTRL0 (0x0002u)
#define SP16_HW_AD7147_REG_AMB_COMP_CTRL1 (0x0003u)
#define SP16_HW_AD7147_REG_AMB_COMP_CTRL2 (0x0004u)
#define SP16_HW_AD7147_REG_STAGE_LOW_INT_EN (0x0005u)
#define SP16_HW_AD7147_REG_STAGE_HIGH_INT_EN (0x0006u)
#define SP16_HW_AD7147_REG_STAGE_COMPLETE_INT_EN (0x0007u)
#define SP16_HW_AD7147_REG_STAGE_HIGH_INT (0x0009u)
#define SP16_HW_AD7147_REG_STAGE0_RESULT (0x000Bu)
#define SP16_HW_AD7147_REG_DEVID (0x0017u)
#define SP16_HW_AD7147_REG_STAGE0_BASE (0x0080u)
#define SP16_HW_AD7147_REG_STAGE0_SF_AMBIENT (0x00F1u)
#define SP16_HW_AD7147_BANK3_STRIDE (0x0024u)
#define SP16_HW_AD7147_MAX_STAGES (12u)
#define SP16_HW_AD7147_INIT_STAGES (8u)
#define SP16_HW_AD7147_EDGE_GLITCH_DELTA (24)
#define SP16_HW_ALSA_CARDS_BUF_BYTES (8192u)
#define SP16_HW_THERMAL_DEFAULT_PATH "/sys/class/thermal/thermal_zone0/temp"
#define SP16_HW_THERMAL_MIN_MILLIC (-50000)
#define SP16_HW_THERMAL_MAX_MILLIC (150000)
#define SP16_HW_GPIO_LABEL_GPIO1 "209c000.gpio"
#define SP16_HW_GPIO_LABEL_GPIO3 "20a4000.gpio"
#define SP16_HW_GPIO_LABEL_GPIO4 "20a8000.gpio"
#define SP16_HW_GPIO_LABEL_GPIO5 "20ac000.gpio"
#define SP16_HW_GPIO_MAX_CHIPS (16u)
#define SP16_HW_GPIO_CDC_PCON_CHIP "/dev/gpiochip3"
#define SP16_HW_GPIO_CDC_PCON_LINE (25u) /* GPIO4_IO25 = pin 121 */
#define SP16_HW_GPIO_USB_OC_CHIP "/dev/gpiochip3"
#define SP16_HW_GPIO_USB_OC_LINE (14u) /* GPIO4_IO14 = pin 110 */
#define SP16_HW_GPIO_LIMITER_CHIP "/dev/gpiochip4"
#define SP16_HW_GPIO_LIMITER_LINE (6u) /* GPIO5_IO06 = pin 134 */
#define SP16_HW_GPIO_MIDI_PASS_CHIP "/dev/gpiochip0"
#define SP16_HW_GPIO_MIDI_PASS_LINE (5u) /* GPIO1_IO05 = pin 5 */
#define SP16_HW_GPIO_SEL_DSF_CHIP "/dev/gpiochip4"
#define SP16_HW_GPIO_SEL_DSF_LINE (5u) /* GPIO5_IO05 = pin 133 */
#define SP16_HW_GPIO_XREADY2_CHIP "/dev/gpiochip4"
#define SP16_HW_GPIO_XREADY2_LINE (31u) /* GPIO5_IO31 = pin 159 */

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

#ifndef DRM_MODE_PAGE_FLIP_EVENT
#define DRM_MODE_PAGE_FLIP_EVENT (0x01u)
#endif

#ifndef DRM_EVENT_FLIP_COMPLETE
#define DRM_EVENT_FLIP_COMPLETE (0x02u)
#endif

#ifndef SNDRV_PCM_SYNC_PTR_AVAIL_MIN
#define SNDRV_PCM_SYNC_PTR_AVAIL_MIN (1 << 2)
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
    uint64_t flip_seq;
    bool crtc_initialized;
    bool page_flip_supported;
    bool flip_pending;
    bool buf_initialized[2];
    sp16_hw_dirty_rect_t prev_rects[SP16_HW_MAX_DIRTY_RECTS];
    size_t prev_rect_count;
    bool prev_was_full;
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
    bool standby_ack_on_close;
    uint8_t last_xready2;
#if defined(__linux__)
    bool has_last_xfer_ts;
    struct timespec last_xfer_ts;
#endif
};

struct sp16_hw_strip {
    atomic_bool in_use;
    int32_t spi_fd;
    int32_t pcon_gpio_fd;
    uint16_t cached_ambient[SP16_HW_AD7147_MAX_STAGES];
    bool ambient_cached;
    bool in_contact;
    int32_t last_pos;
    bool pending_edge;
    int32_t pending_edge_pos;
};

struct sp16_hw_dac {
    atomic_bool in_use;
    int32_t spi_fd;
    int32_t gpio_line_fd;
};

typedef struct sp16_alsa_stream {
    int32_t fd;
    uint32_t channels;
    uint32_t sample_bytes;
    uint32_t period_frames;
    uint32_t periods;
    uint32_t buffer_frames;
    unsigned long boundary;
    unsigned long appl_ptr;
    bool is_capture;
    bool nonblock;
    bool started;
    bool use_mmap;
    uint8_t *mmap_buf;
    size_t mmap_bytes;
#if defined(__linux__)
    bool has_mapped_sc;
    volatile struct snd_pcm_mmap_status *mmap_status;
    volatile struct snd_pcm_mmap_control *mmap_control;
    size_t sc_page_bytes;
#endif
} sp16_alsa_stream_t;

struct sp16_hw_alsa {
    atomic_bool in_use;
    sp16_alsa_stream_t ak4458_0p;
    sp16_alsa_stream_t ak4452_0p;
    sp16_alsa_stream_t ak4452_0c;
    sp16_alsa_stream_t ak4452_1p;
    sp16_alsa_stream_t ak4452_1c;
    uint32_t rate_hz;
    uint32_t period_frames;
    uint32_t periods;
    bool streams_started;
};

static struct sp16_hw_display g_display_slot;
static struct sp16_hw_panel g_panel_slot;
static struct sp16_hw_strip g_strip_slot;
static struct sp16_hw_dac g_dac_slot;
static struct sp16_hw_alsa g_alsa_slot;
#if defined(__linux__)
static int32_t g_gpio_limiter_fd = -1;
static int32_t g_gpio_midi_pass_fd = -1;
#endif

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
    const int fd = open(drm_path, O_RDWR | O_CLOEXEC | O_NOFOLLOW);
    if (fd < 0) {
        return false;
    }

    /* Explicitly assert DRM master ownership (safe no-op if already master). */
    (void)sp16_hw_ioctl_u32_retry(fd, DRM_IOCTL_SET_MASTER, 0u);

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

    const uint32_t n_conns = (res.count_connectors < SP16_DRM_MAX_CONNECTORS)
                                 ? res.count_connectors
                                 : SP16_DRM_MAX_CONNECTORS;
    const uint32_t n_crtcs =
        (res.count_crtcs < SP16_DRM_MAX_CRTCS) ? res.count_crtcs : SP16_DRM_MAX_CRTCS;

    bool found = false;
    uint32_t chosen_conn_id = 0u;
    uint32_t chosen_crtc_id = 0u;
    struct drm_mode_modeinfo chosen_mode;
    memset(&chosen_mode, 0, sizeof(chosen_mode));

    for (uint32_t ci = 0u; ci < n_conns && !found; ++ci) {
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

        const uint32_t n_modes =
            (conn.count_modes < SP16_DRM_MAX_MODES) ? conn.count_modes : SP16_DRM_MAX_MODES;
        const uint32_t n_encoders = (conn.count_encoders < SP16_DRM_MAX_ENCODERS)
                                        ? conn.count_encoders
                                        : SP16_DRM_MAX_ENCODERS;

        /* Prefer exact 800x480 SP-16 CWX4352 mode, then preferred, else mode[0]. */
        uint32_t mode_idx = 0u;
        bool exact_800x480 = false;
        bool has_preferred = false;
        for (uint32_t mi = 0u; mi < n_modes; ++mi) {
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
                    for (uint32_t cr = 0u; cr < n_crtcs; ++cr) {
                        if ((enc.possible_crtcs & (1u << cr)) != 0u) {
                            crtc_id = crtc_ids[cr];
                            break;
                        }
                    }
                }
            }
        }

        if (crtc_id == 0u) {
            for (uint32_t ei = 0u; ei < n_encoders && crtc_id == 0u; ++ei) {
                struct drm_mode_get_encoder enc;
                memset(&enc, 0, sizeof(enc));
                enc.encoder_id = conn_encoders[ei];
                if (sp16_hw_ioctl_retry(fd, DRM_IOCTL_MODE_GETENCODER, &enc) < 0) {
                    continue;
                }
                for (uint32_t cr = 0u; cr < n_crtcs; ++cr) {
                    if ((enc.possible_crtcs & (1u << cr)) != 0u) {
                        crtc_id = crtc_ids[cr];
                        break;
                    }
                }
            }
        }

        if (crtc_id == 0u && n_crtcs > 0u) {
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
    disp->flip_seq = 0u;
    disp->crtc_initialized = false;
    disp->page_flip_supported = true;
    disp->flip_pending = false;

    /* Preserve previously registered panel fd and crash log path in CrashGuard. */
    sp16_hal_crash_guard_register_fds(
        sp16_hal_crash_guard_get_panel_fd(),
        fd,
        sp16_hal_crash_guard_get_log_path());
    return true;
}

static bool sp16_drm_set_crtc(struct sp16_hw_display *disp, uint32_t fb_id)
{
    struct drm_mode_crtc crtc;
    memset(&crtc, 0, sizeof(crtc));
    crtc.set_connectors_ptr = (uint64_t)(uintptr_t)&disp->conn_id;
    crtc.count_connectors = 1u;
    crtc.crtc_id = disp->crtc_id;
    crtc.fb_id = fb_id;
    crtc.x = 0u;
    crtc.y = 0u;
    crtc.mode_valid = 1u;
    crtc.mode = disp->mode;
    return sp16_hw_ioctl_retry(disp->fd, DRM_IOCTL_MODE_SETCRTC, &crtc) >= 0;
}

static int64_t sp16_monotonic_ms(void)
{
    struct timespec ts;
    memset(&ts, 0, sizeof(ts));
    if (clock_gettime(CLOCK_MONOTONIC, &ts) != 0) {
        return 0;
    }
    return (int64_t)ts.tv_sec * 1000 + (int64_t)(ts.tv_nsec / 1000000L);
}

static bool sp16_drm_wait_flip_event(int fd, uint64_t expected_seq)
{
    const int64_t start_ms = sp16_monotonic_ms();
    int64_t remaining_ms = (int64_t)SP16_HW_DRM_FLIP_TIMEOUT_MS;

    for (int iter = 0; iter < 64 && remaining_ms > 0; ++iter) {
        struct pollfd pfd;
        pfd.fd = fd;
        pfd.events = POLLIN;
        pfd.revents = 0;

        const int prc = poll(&pfd, 1, (int)remaining_ms);
        if (prc < 0) {
            if (errno == EINTR) {
                const int64_t elapsed = sp16_monotonic_ms() - start_ms;
                remaining_ms = (int64_t)SP16_HW_DRM_FLIP_TIMEOUT_MS - elapsed;
                continue;
            }
            return false;
        }
        if (prc == 0) {
            return false;
        }
        if ((pfd.revents & POLLIN) == 0) {
            return false;
        }

        uint8_t ev_buf[256];
        const ssize_t n = read(fd, ev_buf, sizeof(ev_buf));
        if (n <= 0) {
            if (n < 0 && (errno == EINTR || errno == EAGAIN)) {
                const int64_t elapsed = sp16_monotonic_ms() - start_ms;
                remaining_ms = (int64_t)SP16_HW_DRM_FLIP_TIMEOUT_MS - elapsed;
                continue;
            }
            return false;
        }

        size_t off = 0u;
        while (off + sizeof(struct drm_event) <= (size_t)n) {
            struct drm_event ev;
            memcpy(&ev, ev_buf + off, sizeof(ev));
            if (ev.length < sizeof(struct drm_event) || off + (size_t)ev.length > (size_t)n) {
                break;
            }
            if (ev.type == DRM_EVENT_FLIP_COMPLETE &&
                ev.length >= sizeof(struct drm_event_vblank)) {
                struct drm_event_vblank vbl;
                memcpy(&vbl, ev_buf + off, sizeof(vbl));
                if (vbl.user_data == expected_seq) {
                    return true;
                }
            }
            off += (size_t)ev.length;
        }

        const int64_t elapsed = sp16_monotonic_ms() - start_ms;
        remaining_ms = (int64_t)SP16_HW_DRM_FLIP_TIMEOUT_MS - elapsed;
    }

    return false;
}

static void sp16_drm_drain_flip_events(int fd)
{
    if (fd < 0) {
        return;
    }
    for (int iter = 0; iter < 64; ++iter) {
        struct pollfd pfd;
        pfd.fd = fd;
        pfd.events = POLLIN;
        pfd.revents = 0;
        const int prc = poll(&pfd, 1, 0);
        if (prc <= 0 || (pfd.revents & POLLIN) == 0) {
            break;
        }
        uint8_t ev_buf[1024];
        const ssize_t n = read(fd, ev_buf, sizeof(ev_buf));
        if (n <= 0) {
            break;
        }
    }
}

static void sp16_blit_rect_rgba_to_xrgb32(
    const uint8_t *rgba,
    uint8_t *dst_base,
    uint32_t dst_pitch,
    size_t dst_size,
    uint32_t max_w,
    uint32_t max_h,
    uint32_t rx,
    uint32_t ry,
    uint32_t rw,
    uint32_t rh)
{
    if (rx >= max_w || ry >= max_h || rw == 0u || rh == 0u) {
        return;
    }
    const uint32_t max_span = max_w - rx;
    const uint32_t span = (rw < max_span) ? rw : max_span;
    const uint32_t max_rows = max_h - ry;
    const uint32_t rows = (rh < max_rows) ? rh : max_rows;
    const uint32_t x_end = rx + span;
    const uint32_t y_end = ry + rows;

    for (uint32_t y = ry; y < y_end; ++y) {
        const size_t row_off = (size_t)y * (size_t)dst_pitch;
        const size_t row_end = (size_t)x_end * 4u;
        if (row_end > dst_size || row_off > dst_size - row_end) {
            break;
        }
        const uint8_t *src =
            rgba + ((size_t)y * (size_t)SP16_HW_DISPLAY_WIDTH + (size_t)rx) * 4u;
        uint8_t *dst = dst_base + row_off + (size_t)rx * 4u;
        for (uint32_t i = 0u; i < span; ++i) {
            const uint32_t r = (uint32_t)src[i * 4u + 0u];
            const uint32_t g = (uint32_t)src[i * 4u + 1u];
            const uint32_t b = (uint32_t)src[i * 4u + 2u];
            const uint32_t xrgb = (r << 16) | (g << 8) | b;
            memcpy(dst + (size_t)i * 4u, &xrgb, sizeof(xrgb));
        }
    }
}

static void sp16_blit_rect_rgba_to_rgb565(
    const uint8_t *rgba,
    uint8_t *dst_base,
    uint32_t dst_pitch,
    size_t dst_size,
    uint32_t max_w,
    uint32_t max_h,
    uint32_t rx,
    uint32_t ry,
    uint32_t rw,
    uint32_t rh)
{
    if (rx >= max_w || ry >= max_h || rw == 0u || rh == 0u) {
        return;
    }
    const uint32_t max_span = max_w - rx;
    const uint32_t span = (rw < max_span) ? rw : max_span;
    const uint32_t max_rows = max_h - ry;
    const uint32_t rows = (rh < max_rows) ? rh : max_rows;
    const uint32_t x_end = rx + span;
    const uint32_t y_end = ry + rows;

    for (uint32_t y = ry; y < y_end; ++y) {
        const size_t row_off = (size_t)y * (size_t)dst_pitch;
        const size_t row_end = (size_t)x_end * 2u;
        if (row_end > dst_size || row_off > dst_size - row_end) {
            break;
        }
        const uint8_t *src =
            rgba + ((size_t)y * (size_t)SP16_HW_DISPLAY_WIDTH + (size_t)rx) * 4u;
        uint8_t *dst = dst_base + row_off + (size_t)rx * 2u;
        for (uint32_t i = 0u; i < span; ++i) {
            const uint16_t r = (uint16_t)src[i * 4u + 0u];
            const uint16_t g = (uint16_t)src[i * 4u + 1u];
            const uint16_t b = (uint16_t)src[i * 4u + 2u];
            const uint16_t rgb565 =
                (uint16_t)(((r & 0xF8u) << 8) | ((g & 0xFCu) << 3) | (b >> 3));
            memcpy(dst + (size_t)i * 2u, &rgb565, sizeof(rgb565));
        }
    }
}

static int32_t sp16_sign_extend_u16(uint16_t v)
{
    return ((v & 0x8000u) != 0u) ? ((int32_t)v - 65536) : (int32_t)v;
}

static bool sp16_dirty_rect_sanitize(
    const sp16_hw_dirty_rect_t *r,
    uint32_t max_w,
    uint32_t max_h,
    uint32_t *out_x,
    uint32_t *out_y,
    uint32_t *out_w,
    uint32_t *out_h)
{
    int32_t sx;
    int32_t sy;
    int32_t sw;
    int32_t sh;
    uint32_t x;
    uint32_t y;
    uint32_t w;
    uint32_t h;

    if (r == NULL || out_x == NULL || out_y == NULL ||
        out_w == NULL || out_h == NULL) {
        return false;
    }
    sx = sp16_sign_extend_u16(r->x);
    sy = sp16_sign_extend_u16(r->y);
    sw = sp16_sign_extend_u16(r->w);
    sh = sp16_sign_extend_u16(r->h);
    if (sx < 0 || sy < 0 || sw <= 0 || sh <= 0) {
        return false;
    }
    x = (uint32_t)sx;
    y = (uint32_t)sy;
    w = (uint32_t)sw;
    h = (uint32_t)sh;
    if (x >= max_w || y >= max_h) {
        return false;
    }
    if (w > max_w - x) {
        w = max_w - x;
    }
    if (h > max_h - y) {
        h = max_h - y;
    }
    *out_x = x;
    *out_y = y;
    *out_w = w;
    *out_h = h;
    return true;
}

static bool sp16_fb_try_open(const char *fb_path, struct sp16_hw_display *disp)
{
    const int fd = open(fb_path, O_RDWR | O_CLOEXEC | O_NOFOLLOW);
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
    g_display_slot.flip_seq = 0u;
    g_display_slot.crtc_initialized = false;
    g_display_slot.page_flip_supported = false;
    g_display_slot.buf_initialized[0] = false;
    g_display_slot.buf_initialized[1] = false;
    memset(g_display_slot.prev_rects, 0, sizeof(g_display_slot.prev_rects));
    g_display_slot.prev_rect_count = 0u;
    g_display_slot.prev_was_full = true;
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

sp16_hal_status_t sp16_hw_display_present_rgba8888_dirty(
    sp16_hw_display_t *disp,
    const uint8_t *rgba,
    size_t len,
    const sp16_hw_dirty_rect_t *rects,
    size_t rect_count)
{
    if (disp == NULL || rgba == NULL || len != SP16_HW_DISPLAY_RGBA_BYTES) {
        return SP16_HAL_ERR_INVALID_ARG;
    }
    if (rect_count > 0u && rects == NULL) {
        return SP16_HAL_ERR_INVALID_ARG;
    }

#if defined(__linux__)
    if (disp->fd < 0) {
        return SP16_HAL_ERR_INVALID_ARG;
    }

    const bool use_partial =
        (rects != NULL && rect_count > 0u && rect_count <= SP16_HW_MAX_DIRTY_RECTS);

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

        /*
         * Double-buffered dumb-buffer synchronization:
         * - On first touch of a dumb buffer, or when the previous/current frame is full-screen,
         *   sync the full frame once.
         * - Otherwise, replay ONLY previous-frame dirty rects (age=2 sync) + current dirty rects,
         *   eliminating 1.5 MB full-frame DDR copies while preventing double-buffer flicker.
         */
        const bool need_full =
            (!disp->buf_initialized[idx]) || (!use_partial) || disp->prev_was_full;
        if (need_full) {
            sp16_blit_rect_rgba_to_xrgb32(
                rgba,
                buf->map,
                buf->pitch,
                (size_t)buf->size,
                copy_w,
                copy_h,
                0u,
                0u,
                copy_w,
                copy_h);
            disp->buf_initialized[idx] = true;
            if (!use_partial) {
                disp->prev_was_full = true;
                disp->prev_rect_count = 0u;
            } else {
                disp->prev_was_full = false;
                disp->prev_rect_count = rect_count;
                memcpy(disp->prev_rects, rects, rect_count * sizeof(sp16_hw_dirty_rect_t));
            }
        } else {
            for (size_t i = 0u; i < disp->prev_rect_count; ++i) {
                const sp16_hw_dirty_rect_t r = disp->prev_rects[i];
                uint32_t rx;
                uint32_t ry;
                uint32_t rw;
                uint32_t rh;
                if (sp16_dirty_rect_sanitize(&r, copy_w, copy_h, &rx, &ry, &rw, &rh)) {
                    sp16_blit_rect_rgba_to_xrgb32(
                        rgba,
                        buf->map,
                        buf->pitch,
                        (size_t)buf->size,
                        copy_w,
                        copy_h,
                        rx,
                        ry,
                        rw,
                        rh);
                }
            }
            for (size_t i = 0u; i < rect_count; ++i) {
                const sp16_hw_dirty_rect_t r = rects[i];
                uint32_t rx;
                uint32_t ry;
                uint32_t rw;
                uint32_t rh;
                if (sp16_dirty_rect_sanitize(&r, copy_w, copy_h, &rx, &ry, &rw, &rh)) {
                    sp16_blit_rect_rgba_to_xrgb32(
                        rgba,
                        buf->map,
                        buf->pitch,
                        (size_t)buf->size,
                        copy_w,
                        copy_h,
                        rx,
                        ry,
                        rw,
                        rh);
                }
            }
            disp->prev_was_full = false;
            disp->prev_rect_count = rect_count;
            memcpy(disp->prev_rects, rects, rect_count * sizeof(sp16_hw_dirty_rect_t));
        }

        if (!disp->crtc_initialized) {
            if (!sp16_drm_set_crtc(disp, buf->fb_id)) {
                return SP16_HAL_ERR_SYS;
            }
            disp->crtc_initialized = true;
            disp->back_idx = idx ^ 1u;
            return SP16_HAL_OK;
        }

        if (disp->flip_pending) {
            sp16_drm_drain_flip_events(disp->fd);
            disp->flip_pending = false;
        }

        if (disp->page_flip_supported) {
            struct drm_mode_crtc_page_flip flip;
            memset(&flip, 0, sizeof(flip));
            flip.crtc_id = disp->crtc_id;
            flip.fb_id = buf->fb_id;
            flip.flags = DRM_MODE_PAGE_FLIP_EVENT;
            disp->flip_seq = disp->flip_seq + 1u;
            if (disp->flip_seq == 0u) {
                disp->flip_seq = 1u;
            }
            const uint64_t expected_seq = disp->flip_seq;
            flip.user_data = expected_seq;

            if (sp16_hw_ioctl_retry(disp->fd, DRM_IOCTL_MODE_PAGE_FLIP, &flip) >= 0) {
                if (sp16_drm_wait_flip_event(disp->fd, expected_seq)) {
                    disp->flip_pending = false;
                    disp->back_idx = idx ^ 1u;
                    return SP16_HAL_OK;
                }
                disp->flip_pending = true;
                sp16_drm_drain_flip_events(disp->fd);
                if (sp16_drm_set_crtc(disp, buf->fb_id)) {
                    disp->back_idx = idx ^ 1u;
                    return SP16_HAL_OK;
                }
                disp->back_idx = idx ^ 1u;
                disp->prev_was_full = true;
                disp->prev_rect_count = 0u;
                return SP16_HAL_ERR_TIMEOUT;
            }

            if (errno == EINVAL || errno == EOPNOTSUPP || errno == ENOTTY) {
                disp->page_flip_supported = false;
            }
        }

        if (!sp16_drm_set_crtc(disp, buf->fb_id)) {
            disp->prev_was_full = true;
            disp->prev_rect_count = 0u;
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
        if (use_partial) {
            for (size_t i = 0u; i < rect_count; ++i) {
                const sp16_hw_dirty_rect_t r = rects[i];
                uint32_t rx;
                uint32_t ry;
                uint32_t rw;
                uint32_t rh;
                if (sp16_dirty_rect_sanitize(&r, copy_w, copy_h, &rx, &ry, &rw, &rh)) {
                    sp16_blit_rect_rgba_to_xrgb32(
                        rgba,
                        disp->fb_map,
                        disp->fb_pitch,
                        disp->fb_map_size,
                        copy_w,
                        copy_h,
                        rx,
                        ry,
                        rw,
                        rh);
                }
            }
        } else {
            sp16_blit_rect_rgba_to_xrgb32(
                rgba,
                disp->fb_map,
                disp->fb_pitch,
                disp->fb_map_size,
                copy_w,
                copy_h,
                0u,
                0u,
                copy_w,
                copy_h);
        }
        return SP16_HAL_OK;
    }

    if (disp->fb_bpp == 16u) {
        if (use_partial) {
            for (size_t i = 0u; i < rect_count; ++i) {
                const sp16_hw_dirty_rect_t r = rects[i];
                uint32_t rx;
                uint32_t ry;
                uint32_t rw;
                uint32_t rh;
                if (sp16_dirty_rect_sanitize(&r, copy_w, copy_h, &rx, &ry, &rw, &rh)) {
                    sp16_blit_rect_rgba_to_rgb565(
                        rgba,
                        disp->fb_map,
                        disp->fb_pitch,
                        disp->fb_map_size,
                        copy_w,
                        copy_h,
                        rx,
                        ry,
                        rw,
                        rh);
                }
            }
        } else {
            sp16_blit_rect_rgba_to_rgb565(
                rgba,
                disp->fb_map,
                disp->fb_pitch,
                disp->fb_map_size,
                copy_w,
                copy_h,
                0u,
                0u,
                copy_w,
                copy_h);
        }
        return SP16_HAL_OK;
    }

    return SP16_HAL_ERR_UNSUPPORTED;
#else
    (void)rects;
    (void)rect_count;
    return SP16_HAL_ERR_UNSUPPORTED;
#endif
}

sp16_hal_status_t sp16_hw_display_present_rgba8888(
    sp16_hw_display_t *disp,
    const uint8_t *rgba,
    size_t len)
{
    return sp16_hw_display_present_rgba8888_dirty(disp, rgba, len, NULL, 0u);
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
            /* Drop DRM master BEFORE tearing down active scanout FBs/dumb buffers. */
            (void)sp16_hw_ioctl_u32_retry(disp->fd, DRM_IOCTL_DROP_MASTER, 0u);
            sp16_drm_destroy_dumb_buf(disp->fd, &disp->drm_bufs[0]);
            sp16_drm_destroy_dumb_buf(disp->fd, &disp->drm_bufs[1]);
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

int sp16_hw_display_get_drm_target(
    const sp16_hw_display_t *disp,
    int *out_fd,
    uint32_t *out_conn_id,
    uint32_t *out_crtc_id,
    void *out_mode_info,
    uint32_t mode_info_cap)
{
#if defined(__linux__)
    if (disp == NULL || out_fd == NULL || out_conn_id == NULL || out_crtc_id == NULL) {
        return -1;
    }
    if (!atomic_load(&disp->in_use) || !disp->is_drm || disp->fd < 0 ||
        disp->conn_id == 0u || disp->crtc_id == 0u) {
        return -1;
    }
    if (out_mode_info != NULL && mode_info_cap < (uint32_t)sizeof(disp->mode)) {
        return -1;
    }
    *out_fd = (int)disp->fd;
    *out_conn_id = disp->conn_id;
    *out_crtc_id = disp->crtc_id;
    if (out_mode_info != NULL) {
        memcpy(out_mode_info, &disp->mode, sizeof(disp->mode));
    }
    return 0;
#else
    (void)disp;
    (void)out_fd;
    (void)out_conn_id;
    (void)out_crtc_id;
    (void)out_mode_info;
    (void)mode_info_cap;
    return -1;
#endif
}

/* -------------------------------------------------------------------------
 * 2. GPIO_V2 Chip-Label / Line-Name Resolution (H-05 & ERR-11 Enforced)
 * ------------------------------------------------------------------------- */

static bool sp16_hw_gpio_label_line_is_forbidden(const char *chip_label, uint32_t line)
{
    if (sp16_hal_gpio_line_is_forbidden(NULL, (int32_t)line)) {
        return true;
    }
    if (chip_label != NULL &&
        strcmp(chip_label, SP16_HW_GPIO_LABEL_GPIO3) == 0 &&
        line == 29u) {
        return true;
    }
    return false;
}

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

static bool sp16_hw_build_gpiochip_path(uint32_t idx, char out_path[32])
{
    char num[16];
    const size_t nlen = sp16_hw_u32_to_dec(idx, num, sizeof(num));
    if (nlen == 0u) {
        return false;
    }
    static const char prefix[] = "/dev/gpiochip";
    const size_t plen = sizeof(prefix) - 1u;
    if (plen + nlen + 1u > 32u) {
        return false;
    }
    memcpy(out_path, prefix, plen);
    memcpy(out_path + plen, num, nlen);
    out_path[plen + nlen] = '\0';
    return true;
}

sp16_hal_status_t sp16_hw_gpio_find_line(
    const char *line_name,
    const char *fallback_label,
    uint32_t fallback_offset,
    char *out_chip_path,
    size_t out_chip_cap,
    uint32_t *out_offset)
{
    if (out_chip_path == NULL || out_offset == NULL || out_chip_cap < 16u) {
        return SP16_HAL_ERR_INVALID_ARG;
    }
    if ((line_name == NULL || line_name[0] == '\0') &&
        (fallback_label == NULL || fallback_label[0] == '\0')) {
        return SP16_HAL_ERR_INVALID_ARG;
    }

    /* Fail-closed H-05 check before opening any gpiochip node. */
    if ((line_name != NULL && sp16_hal_gpio_line_is_forbidden(line_name, -1)) ||
        sp16_hw_gpio_label_line_is_forbidden(fallback_label, fallback_offset)) {
        return SP16_HAL_ERR_FORBIDDEN_PATH;
    }

#if defined(__linux__)
    char fallback_path[32];
    bool has_fallback = false;
    fallback_path[0] = '\0';

    for (uint32_t idx = 0u; idx < SP16_HW_GPIO_MAX_CHIPS; ++idx) {
        char chip_path[32];
        if (!sp16_hw_build_gpiochip_path(idx, chip_path)) {
            continue;
        }
        if (sp16_hal_is_forbidden_device_path(chip_path)) {
            continue;
        }

        const int chip_fd = open(chip_path, O_RDWR | O_CLOEXEC | O_NOFOLLOW);
        if (chip_fd < 0) {
            continue;
        }

        struct gpiochip_info cinfo;
        memset(&cinfo, 0, sizeof(cinfo));
        if (sp16_hw_ioctl_retry(chip_fd, GPIO_GET_CHIPINFO_IOCTL, &cinfo) < 0) {
            (void)close(chip_fd);
            continue;
        }
        cinfo.label[sizeof(cinfo.label) - 1u] = '\0';

        const uint32_t num_lines =
            (cinfo.lines < GPIO_V2_LINES_MAX) ? cinfo.lines : GPIO_V2_LINES_MAX;

        if (!has_fallback && fallback_label != NULL && fallback_label[0] != '\0' &&
            strcmp(cinfo.label, fallback_label) == 0 && fallback_offset < num_lines) {
            if (!sp16_hw_gpio_label_line_is_forbidden(cinfo.label, fallback_offset) &&
                !sp16_hw_gpio_chip_line_is_forbidden(chip_path, fallback_offset)) {
                memcpy(fallback_path, chip_path, strlen(chip_path) + 1u);
                has_fallback = true;
            }
        }

        if (line_name != NULL && line_name[0] != '\0') {
            for (uint32_t off = 0u; off < num_lines; ++off) {
                struct gpio_v2_line_info linfo;
                memset(&linfo, 0, sizeof(linfo));
                linfo.offset = off;
                if (sp16_hw_ioctl_retry(chip_fd, GPIO_V2_GET_LINEINFO_IOCTL, &linfo) < 0) {
                    continue;
                }
                linfo.name[sizeof(linfo.name) - 1u] = '\0';
                if (strcmp(linfo.name, line_name) == 0) {
                    if (sp16_hw_gpio_label_line_is_forbidden(cinfo.label, off) ||
                        sp16_hw_gpio_chip_line_is_forbidden(chip_path, off) ||
                        sp16_hal_gpio_line_is_forbidden(linfo.name, -1)) {
                        (void)close(chip_fd);
                        return SP16_HAL_ERR_FORBIDDEN_PATH;
                    }
                    const size_t plen = strlen(chip_path);
                    if (plen + 1u > out_chip_cap) {
                        (void)close(chip_fd);
                        return SP16_HAL_ERR_INVALID_ARG;
                    }
                    memcpy(out_chip_path, chip_path, plen + 1u);
                    *out_offset = off;
                    (void)close(chip_fd);
                    return SP16_HAL_OK;
                }
            }
        }

        (void)close(chip_fd);
    }

    if (has_fallback) {
        const size_t plen = strlen(fallback_path);
        if (plen + 1u > out_chip_cap) {
            return SP16_HAL_ERR_INVALID_ARG;
        }
        memcpy(out_chip_path, fallback_path, plen + 1u);
        *out_offset = fallback_offset;
        return SP16_HAL_OK;
    }

    return SP16_HAL_ERR_SYS;
#else
    return SP16_HAL_ERR_UNSUPPORTED;
#endif
}

/* -------------------------------------------------------------------------
 * 2B. Front Panel SPI (/dev/spidev0.1) + XREADY2 GPIO_V2
 * ------------------------------------------------------------------------- */

#if defined(__linux__)
static uint32_t sp16_timespec_diff_us(struct timespec a, struct timespec b)
{
    const int64_t ds = (int64_t)b.tv_sec - (int64_t)a.tv_sec;
    const int64_t dns = (int64_t)b.tv_nsec - (int64_t)a.tv_nsec;
    const int64_t total_us = ds * 1000000 + (dns / 1000);
    if (total_us <= 0) {
        return 0u;
    }
    if (total_us > (int64_t)UINT32_MAX) {
        return UINT32_MAX;
    }
    return (uint32_t)total_us;
}

static bool sp16_hw_panel_wait_xready2(
    int gpio_line_fd,
    uint8_t *last_xready2,
    uint32_t max_steps)
{
    if (gpio_line_fd < 0 || last_xready2 == NULL) {
        return false;
    }
    for (uint32_t step = 0u; step < max_steps; ++step) {
        struct gpio_v2_line_values vals;
        memset(&vals, 0, sizeof(vals));
        vals.mask = 1ULL;
        if (sp16_hw_ioctl_retry(gpio_line_fd, GPIO_V2_LINE_GET_VALUES_IOCTL, &vals) >= 0) {
            const uint8_t cur = (uint8_t)(vals.bits & 1ULL);
            if (cur != *last_xready2) {
                *last_xready2 = cur;
                return true;
            }
        }
        (void)sp16_hw_sleep_us(SP16_HW_XREADY2_POLL_STEP_US);
    }
    return false;
}

static bool sp16_hw_chip_fd_line_is_forbidden(int chip_fd, uint32_t line)
{
    if (sp16_hal_gpio_line_is_forbidden(NULL, (int32_t)line)) {
        return true;
    }
    struct gpiochip_info cinfo;
    memset(&cinfo, 0, sizeof(cinfo));
    if (sp16_hw_ioctl_retry(chip_fd, GPIO_GET_CHIPINFO_IOCTL, &cinfo) >= 0) {
        cinfo.label[sizeof(cinfo.label) - 1u] = '\0';
        if (sp16_hw_gpio_label_line_is_forbidden(cinfo.label, line)) {
            return true;
        }
    }
    struct gpio_v2_line_info linfo;
    memset(&linfo, 0, sizeof(linfo));
    linfo.offset = line;
    if (sp16_hw_ioctl_retry(chip_fd, GPIO_V2_GET_LINEINFO_IOCTL, &linfo) >= 0) {
        linfo.name[sizeof(linfo.name) - 1u] = '\0';
        if (sp16_hal_gpio_line_is_forbidden(linfo.name, -1)) {
            return true;
        }
    }
    return false;
}

static bool sp16_hw_chip_fd_line_is_sel_dsf_thru(int chip_fd, uint32_t line)
{
    if (line == 133u) {
        return true;
    }
    struct gpiochip_info cinfo;
    memset(&cinfo, 0, sizeof(cinfo));
    if (sp16_hw_ioctl_retry(chip_fd, GPIO_GET_CHIPINFO_IOCTL, &cinfo) >= 0) {
        cinfo.label[sizeof(cinfo.label) - 1u] = '\0';
        if (strcmp(cinfo.label, SP16_HW_GPIO_LABEL_GPIO5) == 0 && line == 5u) {
            return true;
        }
    }
    struct gpio_v2_line_info linfo;
    memset(&linfo, 0, sizeof(linfo));
    linfo.offset = line;
    if (sp16_hw_ioctl_retry(chip_fd, GPIO_V2_GET_LINEINFO_IOCTL, &linfo) >= 0) {
        linfo.name[sizeof(linfo.name) - 1u] = '\0';
        if (strcmp(linfo.name, "SEL_xDSF_THRU") == 0) {
            return true;
        }
    }
    return false;
}
#endif

sp16_hw_panel_t *sp16_hw_panel_open(
    const char *spidev_path,
    const char *gpiochip_path,
    uint32_t xready2_line)
{
    const char *eff_spi =
        (spidev_path != NULL && spidev_path[0] != '\0') ? spidev_path : "/dev/spidev0.1";
    const bool use_default_gpio =
        (gpiochip_path == NULL || gpiochip_path[0] == '\0') ||
        (strcmp(gpiochip_path, SP16_HW_GPIO_XREADY2_CHIP) == 0 &&
         xready2_line == SP16_HW_GPIO_XREADY2_LINE);
    const char *req_gpio =
        (gpiochip_path != NULL && gpiochip_path[0] != '\0')
            ? gpiochip_path
            : SP16_HW_GPIO_XREADY2_CHIP;

    if (sp16_hal_is_forbidden_device_path(eff_spi) ||
        sp16_hal_is_forbidden_device_path(req_gpio) ||
        sp16_hw_gpio_chip_line_is_forbidden(req_gpio, xready2_line)) {
        return NULL;
    }

#if defined(__linux__)
    if (xready2_line >= GPIO_V2_LINES_MAX) {
        return NULL;
    }

    char resolved_chip[SP16_HW_PATH_MAX];
    const char *eff_gpio = req_gpio;
    uint32_t eff_line = xready2_line;
    if (use_default_gpio) {
        uint32_t found_off = SP16_HW_GPIO_XREADY2_LINE;
        if (sp16_hw_gpio_find_line(
                "XREADY2",
                SP16_HW_GPIO_LABEL_GPIO5,
                SP16_HW_GPIO_XREADY2_LINE,
                resolved_chip,
                sizeof(resolved_chip),
                &found_off) == SP16_HAL_OK) {
            eff_gpio = resolved_chip;
            eff_line = found_off;
        }
    }

    if (sp16_hal_is_forbidden_device_path(eff_gpio) ||
        sp16_hw_gpio_chip_line_is_forbidden(eff_gpio, eff_line)) {
        return NULL;
    }

    if (!sp16_hw_acquire_slot(&g_panel_slot.in_use)) {
        return NULL;
    }

    const int spi_fd = open(eff_spi, O_RDWR | O_NONBLOCK | O_CLOEXEC | O_NOFOLLOW);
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

    const int chip_fd = open(eff_gpio, O_RDWR | O_CLOEXEC | O_NOFOLLOW);
    if (chip_fd < 0) {
        (void)close(spi_fd);
        sp16_hw_release_slot(&g_panel_slot.in_use);
        return NULL;
    }

    if (sp16_hw_chip_fd_line_is_forbidden(chip_fd, eff_line)) {
        (void)close(chip_fd);
        (void)close(spi_fd);
        sp16_hw_release_slot(&g_panel_slot.in_use);
        return NULL;
    }

    struct gpio_v2_line_request req;
    memset(&req, 0, sizeof(req));
    req.offsets[0] = eff_line;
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
    g_panel_slot.standby_ack_on_close = false;
    g_panel_slot.last_xready2 = init_level;
    g_panel_slot.has_last_xfer_ts = false;
    memset(&g_panel_slot.last_xfer_ts, 0, sizeof(g_panel_slot.last_xfer_ts));

    sp16_hal_crash_guard_register_fds(
        spi_fd,
        sp16_hal_crash_guard_get_drm_fd(),
        sp16_hal_crash_guard_get_log_path());
    sp16_hal_crash_guard_register_xready2_fd(req.fd);
    return &g_panel_slot;
#else
    return NULL;
#endif
}

sp16_hal_status_t sp16_hw_panel_xfer_timed(
    sp16_hw_panel_t *panel,
    const uint8_t tx_in[128],
    uint8_t rx_out[128],
    uint32_t *out_elapsed_us)
{
    if (out_elapsed_us != NULL) {
        *out_elapsed_us = 0u;
    }
    if (panel == NULL || tx_in == NULL || rx_out == NULL) {
        return SP16_HAL_ERR_INVALID_ARG;
    }

#if defined(__linux__)
    if (panel->spi_fd < 0 || panel->gpio_line_fd < 0) {
        return SP16_HAL_ERR_INVALID_ARG;
    }

    struct timespec t_start;
    memset(&t_start, 0, sizeof(t_start));
    (void)clock_gettime(CLOCK_MONOTONIC, &t_start);

    /*
     * Prime first exchange; gate subsequent exchanges on XREADY2 toggle bounded
     * to 11 * 100 us = 1.1 ms (stock subucom_spi / djs_panel rule), avoiding
     * 5 ms + 3 ms double-sleep cadence degradation.
     */
    if (panel->primed) {
        const bool xready2_ready = sp16_hw_panel_wait_xready2(
            panel->gpio_line_fd,
            &panel->last_xready2,
            SP16_HW_XREADY2_POLL_MAX_STEPS);
        if (!xready2_ready && (tx_in[103] & 1u) == 0u) {
            return SP16_HAL_ERR_TIMEOUT;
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
    tx[102] &= 1u;
    tx[103] &= 1u;
    tx[104] &= 1u;
    tx[110] = sp16_hal_clamp_dimmer((int32_t)tx[110]);
    tx[119] = 0xAAu;

    /* Latch standby_ack so panel_close never overwrites TX[103]=1 with 0 during poweroff. */
    if (tx[103] != 0u) {
        panel->standby_ack_on_close = true;
    }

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

    struct timespec t_end;
    memset(&t_end, 0, sizeof(t_end));
    (void)clock_gettime(CLOCK_MONOTONIC, &t_end);
    panel->last_xfer_ts = t_end;
    panel->has_last_xfer_ts = true;

    if (out_elapsed_us != NULL) {
        *out_elapsed_us = sp16_timespec_diff_us(t_start, t_end);
    }
    return SP16_HAL_OK;
#else
    return SP16_HAL_ERR_UNSUPPORTED;
#endif
}

sp16_hal_status_t sp16_hw_panel_xfer(
    sp16_hw_panel_t *panel,
    const uint8_t tx_in[128],
    uint8_t rx_out[128])
{
    return sp16_hw_panel_xfer_timed(panel, tx_in, rx_out, NULL);
}

int32_t sp16_hw_panel_fd(const sp16_hw_panel_t *panel)
{
    if (panel == NULL) {
        return -1;
    }
    return panel->spi_fd;
}

void sp16_hw_panel_set_standby_on_close(sp16_hw_panel_t *panel, bool standby_ack)
{
    if (panel == NULL) {
        return;
    }
    panel->standby_ack_on_close = standby_ack;
}

void sp16_hw_panel_close_with_standby(sp16_hw_panel_t *panel, bool standby_ack)
{
    if (panel == NULL) {
        return;
    }

#if defined(__linux__)
    const bool eff_standby = standby_ack || panel->standby_ack_on_close;
    if (panel->spi_fd >= 0) {
        /*
         * Send >= 4 XREADY2-gated frames (>= 12 ms Trap C hold) with valid non-NULL
         * rx_buf so TX[102]=1 (HardMute) and TX[103]=1 (Standby ACK) are never
         * dropped mid-cycle by M2 uCOM.
         */
        uint8_t mute_tx[SP16_HAL_PANEL_FRAME_BYTES];
        uint8_t mute_rx[SP16_HAL_PANEL_FRAME_BYTES];
        sp16_hal_build_shutdown_frame(mute_tx, eff_standby, true);

        const uint32_t shutdown_frames = eff_standby ? 5u : SP16_HW_PANEL_SHUTDOWN_FRAMES;
        for (uint32_t frame = 0u; frame < shutdown_frames; ++frame) {
            struct timespec t0;
            memset(&t0, 0, sizeof(t0));
            (void)clock_gettime(CLOCK_MONOTONIC, &t0);

            if (panel->gpio_line_fd >= 0 && (panel->primed || frame > 0u)) {
                (void)sp16_hw_panel_wait_xready2(
                    panel->gpio_line_fd,
                    &panel->last_xready2,
                    30u);
            }

            memset(mute_rx, 0, sizeof(mute_rx));
            struct spi_ioc_transfer xfer;
            memset(&xfer, 0, sizeof(xfer));
            xfer.tx_buf = (uint64_t)(uintptr_t)mute_tx;
            xfer.rx_buf = (uint64_t)(uintptr_t)mute_rx;
            xfer.len = SP16_HAL_PANEL_FRAME_BYTES;
            xfer.speed_hz = SP16_HW_SPI_SPEED_HZ;
            xfer.bits_per_word = 32u;
            (void)sp16_hw_ioctl_retry(panel->spi_fd, SPI_IOC_MESSAGE(1), &xfer);
            panel->primed = true;

            struct timespec t1;
            memset(&t1, 0, sizeof(t1));
            (void)clock_gettime(CLOCK_MONOTONIC, &t1);
            const uint32_t elapsed_us = sp16_timespec_diff_us(t0, t1);
            if (elapsed_us < SP16_HW_PANEL_TICK_US) {
                (void)sp16_hw_sleep_us(SP16_HW_PANEL_TICK_US - elapsed_us);
            }
        }

        if (sp16_hal_crash_guard_get_panel_fd() == panel->spi_fd) {
            sp16_hal_crash_guard_register_fds(
                -1,
                sp16_hal_crash_guard_get_drm_fd(),
                sp16_hal_crash_guard_get_log_path());
        }
        if (sp16_hal_crash_guard_get_xready2_fd() == panel->gpio_line_fd) {
            sp16_hal_crash_guard_register_xready2_fd(-1);
        }
        (void)close(panel->spi_fd);
        panel->spi_fd = -1;
    }
    if (panel->gpio_line_fd >= 0) {
        if (sp16_hal_crash_guard_get_xready2_fd() == panel->gpio_line_fd) {
            sp16_hal_crash_guard_register_xready2_fd(-1);
        }
        (void)close(panel->gpio_line_fd);
        panel->gpio_line_fd = -1;
    }
    panel->primed = false;
    panel->standby_ack_on_close = false;
    panel->last_xready2 = 0u;
    panel->has_last_xfer_ts = false;
#else
    (void)standby_ack;
#endif
    sp16_hw_release_slot(&panel->in_use);
}

void sp16_hw_panel_close(sp16_hw_panel_t *panel)
{
    if (panel == NULL) {
        return;
    }
    sp16_hw_panel_close_with_standby(panel, panel->standby_ack_on_close);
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

static sp16_hal_status_t sp16_ad7147_write_reg(int spi_fd, uint16_t addr, uint16_t data)
{
    uint32_t tx_word = sp16_hal_ad7147_encode_write(addr, data);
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

    return SP16_HAL_OK;
}

/*
 * Clean-room AD7147 8-stage capacitive touch-strip register initialization
 * (1 register per CS frame; NEVER issues the forbidden 0x40017006UL reset).
 */
static sp16_hal_status_t sp16_ad7147_init_stages(int spi_fd)
{
    /* Configure 8 stages (CIN0..CIN7 -> positive CDC input, all other CINs to bias). */
    for (uint32_t s = 0u; s < SP16_HW_AD7147_INIT_STAGES; ++s) {
        const uint16_t base = (uint16_t)(SP16_HW_AD7147_REG_STAGE0_BASE + s * 8u);
        uint16_t conn_lo = 0x3FFFu;
        uint16_t conn_hi = 0x1FFFu; /* Bits 13:12 = 01 (single-ended positive), CIN7..12 = bias */
        if (s < 7u) {
            conn_lo &= (uint16_t)~(1u << (s * 2u)); /* 11 (bias) -> 10 (positive CDC input) */
        } else {
            conn_hi &= (uint16_t)~(1u << ((s - 7u) * 2u));
        }

        const uint16_t stage_offset = 2900u;
        const uint16_t stage_clamp = 2320u; /* 80% of offset */

        if (sp16_ad7147_write_reg(spi_fd, (uint16_t)(base + 0u), conn_lo) != SP16_HAL_OK ||
            sp16_ad7147_write_reg(spi_fd, (uint16_t)(base + 1u), conn_hi) != SP16_HAL_OK ||
            sp16_ad7147_write_reg(spi_fd, (uint16_t)(base + 2u), 0x0100u) != SP16_HAL_OK ||
            sp16_ad7147_write_reg(spi_fd, (uint16_t)(base + 3u), 0x2020u) != SP16_HAL_OK ||
            sp16_ad7147_write_reg(spi_fd, (uint16_t)(base + 4u), stage_offset) != SP16_HAL_OK ||
            sp16_ad7147_write_reg(spi_fd, (uint16_t)(base + 5u), stage_offset) != SP16_HAL_OK ||
            sp16_ad7147_write_reg(spi_fd, (uint16_t)(base + 6u), stage_clamp) != SP16_HAL_OK ||
            sp16_ad7147_write_reg(spi_fd, (uint16_t)(base + 7u), stage_clamp) != SP16_HAL_OK) {
            return SP16_HAL_ERR_SYS;
        }
    }

    /*
     * Ambient compensation, stage high-limit interrupt enable (0x0FFF),
     * power control (8 stages, decimation 64, full power), and calibration.
     */
    if (sp16_ad7147_write_reg(spi_fd, SP16_HW_AD7147_REG_AMB_COMP_CTRL0, 0x32F2u) != SP16_HAL_OK ||
        sp16_ad7147_write_reg(spi_fd, SP16_HW_AD7147_REG_AMB_COMP_CTRL1, 0x0119u) != SP16_HAL_OK ||
        sp16_ad7147_write_reg(spi_fd, SP16_HW_AD7147_REG_AMB_COMP_CTRL2, 0x0832u) != SP16_HAL_OK ||
        sp16_ad7147_write_reg(spi_fd, SP16_HW_AD7147_REG_STAGE_LOW_INT_EN, 0x0000u) != SP16_HAL_OK ||
        sp16_ad7147_write_reg(spi_fd, SP16_HW_AD7147_REG_STAGE_HIGH_INT_EN, 0x0FFFu) != SP16_HAL_OK ||
        sp16_ad7147_write_reg(spi_fd, SP16_HW_AD7147_REG_STAGE_COMPLETE_INT_EN, 0x0080u) != SP16_HAL_OK ||
        sp16_ad7147_write_reg(spi_fd, SP16_HW_AD7147_REG_PWR_CONTROL, 0x0270u) != SP16_HAL_OK ||
        sp16_ad7147_write_reg(spi_fd, SP16_HW_AD7147_REG_STAGE_CAL_EN, 0x00FFu) != SP16_HAL_OK ||
        sp16_ad7147_write_reg(spi_fd, SP16_HW_AD7147_REG_AMB_COMP_CTRL0, 0x72F2u) != SP16_HAL_OK) {
        return SP16_HAL_ERR_SYS;
    }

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

    /* Power on GPIO4_IO25 (iMX_CDC_Pcon via named line / 20a8000.gpio, non-fatal if absent). */
    int32_t pcon_fd = -1;
    char pcon_chip[SP16_HW_PATH_MAX];
    uint32_t pcon_line = SP16_HW_GPIO_CDC_PCON_LINE;
    const char *eff_pcon_chip = SP16_HW_GPIO_CDC_PCON_CHIP;
    if (sp16_hw_gpio_find_line(
            "iMX_CDC_Pcon",
            SP16_HW_GPIO_LABEL_GPIO4,
            SP16_HW_GPIO_CDC_PCON_LINE,
            pcon_chip,
            sizeof(pcon_chip),
            &pcon_line) == SP16_HAL_OK) {
        eff_pcon_chip = pcon_chip;
    }
    if (sp16_hw_gpio_set_output_line(eff_pcon_chip, pcon_line, true, &pcon_fd) == SP16_HAL_OK) {
        (void)sp16_hw_sleep_us(2000u);
    }

    const int spi_fd = open(eff_spi, O_RDWR | O_NONBLOCK | O_CLOEXEC | O_NOFOLLOW);
    if (spi_fd < 0) {
        if (pcon_fd >= 0) {
            (void)close(pcon_fd);
        }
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
        if (pcon_fd >= 0) {
            (void)close(pcon_fd);
        }
        sp16_hw_release_slot(&g_strip_slot.in_use);
        return NULL;
    }

    /*
     * Mandatory AD7147 silicon presence verification (DEVID reg 0x0017):
     * fail-closed if chip is unpowered, absent, or MISO floats HIGH (0xFFFF).
     */
    uint16_t devid = 0u;
    if (sp16_ad7147_read_reg(spi_fd, SP16_HW_AD7147_REG_DEVID, &devid) != SP16_HAL_OK ||
        !sp16_hal_ad7147_is_valid_devid(devid)) {
        (void)close(spi_fd);
        if (pcon_fd >= 0) {
            (void)close(pcon_fd);
        }
        sp16_hw_release_slot(&g_strip_slot.in_use);
        return NULL;
    }

    /* Clean-room AD7147 stage/power initialization (1 reg/CS, zero CDC-SPI-32 stall ioctl). */
    if (sp16_ad7147_init_stages(spi_fd) != SP16_HAL_OK) {
        (void)close(spi_fd);
        if (pcon_fd >= 0) {
            (void)close(pcon_fd);
        }
        sp16_hw_release_slot(&g_strip_slot.in_use);
        return NULL;
    }

    memset(g_strip_slot.cached_ambient, 0, sizeof(g_strip_slot.cached_ambient));
    bool all_amb_ok = true;
    for (uint32_t s = 0u; s < SP16_HW_AD7147_INIT_STAGES; ++s) {
        const uint16_t amb_addr = (uint16_t)(
            SP16_HW_AD7147_REG_STAGE0_SF_AMBIENT + s * SP16_HW_AD7147_BANK3_STRIDE);
        uint16_t amb = 0u;
        if (sp16_ad7147_read_reg(spi_fd, amb_addr, &amb) == SP16_HAL_OK) {
            g_strip_slot.cached_ambient[s] = amb;
        } else {
            all_amb_ok = false;
        }
    }

    g_strip_slot.spi_fd = spi_fd;
    g_strip_slot.pcon_gpio_fd = pcon_fd;
    g_strip_slot.ambient_cached = all_amb_ok;
    g_strip_slot.in_contact = false;
    g_strip_slot.last_pos = -1;
    g_strip_slot.pending_edge = false;
    g_strip_slot.pending_edge_pos = 0;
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

    /* Reject floating-HIGH MISO bus faults (bits 15:12 are always 0 on real AD7147). */
    if ((high_int & 0xF000u) != 0u) {
        strip->in_contact = false;
        strip->pending_edge = false;
        *out_pos = 0u;
        *out_contact = false;
        return SP16_HAL_ERR_SYS;
    }

    const uint16_t init_stage_mask =
        (uint16_t)((1u << SP16_HW_AD7147_INIT_STAGES) - 1u);
    const uint16_t touched_mask = (uint16_t)(high_int & init_stage_mask);
    if (touched_mask == 0u) {
        strip->in_contact = false;
        strip->pending_edge = false;
        *out_pos = 0u;
        *out_contact = false;
        return SP16_HAL_OK;
    }

    const uint32_t max_stage = SP16_HW_AD7147_INIT_STAGES - 1u;
    uint16_t cdc_results[SP16_HW_AD7147_MAX_STAGES];
    uint16_t ambient[SP16_HW_AD7147_MAX_STAGES];
    memset(cdc_results, 0, sizeof(cdc_results));
    memcpy(ambient, strip->cached_ambient, sizeof(ambient));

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
        cdc_results[s] = cdc_val;

        /* Read live Bank-3 STAGE_SF_AMBIENT (0x00F1 + s*0x24) for positive-delta centroid. */
        const uint16_t amb_addr = (uint16_t)(
            SP16_HW_AD7147_REG_STAGE0_SF_AMBIENT + s * SP16_HW_AD7147_BANK3_STRIDE);
        uint16_t amb_val = 0u;
        if (sp16_ad7147_read_reg(strip->spi_fd, amb_addr, &amb_val) == SP16_HAL_OK) {
            ambient[s] = amb_val;
            strip->cached_ambient[s] = amb_val;
        }
    }

    uint8_t raw_pos = 0u;
    bool contact = false;
    const sp16_hal_status_t c_rc =
        sp16_hal_ad7147_compute_centroid(touched_mask, cdc_results, ambient, &raw_pos, &contact);
    if (c_rc != SP16_HAL_OK || !contact) {
        strip->in_contact = false;
        strip->pending_edge = false;
        *out_pos = 0u;
        *out_contact = false;
        return c_rc;
    }

    /* Edge-glitch spike filter: hold single-frame jumps >= 24 to extremes 0 or 127. */
    int32_t final_pos = (int32_t)raw_pos;
    if (strip->in_contact && strip->last_pos >= 0 && (final_pos == 0 || final_pos == 127)) {
        const int32_t diff =
            (final_pos >= strip->last_pos) ? (final_pos - strip->last_pos)
                                           : (strip->last_pos - final_pos);
        if (diff >= SP16_HW_AD7147_EDGE_GLITCH_DELTA) {
            const int32_t pend_diff =
                (final_pos >= strip->pending_edge_pos)
                    ? (final_pos - strip->pending_edge_pos)
                    : (strip->pending_edge_pos - final_pos);
            if (strip->pending_edge && pend_diff < SP16_HW_AD7147_EDGE_GLITCH_DELTA) {
                strip->pending_edge = false;
                strip->last_pos = final_pos;
            } else {
                strip->pending_edge = true;
                strip->pending_edge_pos = final_pos;
                final_pos = strip->last_pos;
            }
        } else {
            strip->pending_edge = false;
            strip->last_pos = final_pos;
        }
    } else {
        strip->in_contact = true;
        strip->pending_edge = false;
        strip->last_pos = final_pos;
    }

    *out_pos = (uint8_t)final_pos;
    *out_contact = true;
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
    if (strip->pcon_gpio_fd >= 0) {
        (void)close(strip->pcon_gpio_fd);
        strip->pcon_gpio_fd = -1;
    }
    strip->ambient_cached = false;
    strip->in_contact = false;
    strip->last_pos = -1;
    strip->pending_edge = false;
    strip->pending_edge_pos = 0;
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
    const bool use_default_gpio =
        (gpiochip_path == NULL || gpiochip_path[0] == '\0') ||
        (strcmp(gpiochip_path, SP16_HW_GPIO_SEL_DSF_CHIP) == 0 &&
         sel_dsf_thru_line == SP16_HW_GPIO_SEL_DSF_LINE);
    const char *req_gpio =
        (gpiochip_path != NULL && gpiochip_path[0] != '\0')
            ? gpiochip_path
            : SP16_HW_GPIO_SEL_DSF_CHIP;

    if (sp16_hal_is_forbidden_device_path(eff_spi) ||
        sp16_hal_is_forbidden_device_path(req_gpio)) {
        return NULL;
    }

    /* Enforce H-05 and ERR-11 (SEL_xDSF_THRU pin 133 held strictly at 0). */
    if (sp16_hal_gpio_line_is_forbidden("SEL_xDSF_THRU", 133) ||
        sp16_hw_gpio_chip_line_is_forbidden(req_gpio, sel_dsf_thru_line) ||
        !sp16_hal_gpio_sel_dsf_thru_allowed_value(0u)) {
        return NULL;
    }

#if defined(__linux__)
    if (sel_dsf_thru_line >= GPIO_V2_LINES_MAX) {
        return NULL;
    }

    char resolved_chip[SP16_HW_PATH_MAX];
    const char *eff_gpio = req_gpio;
    uint32_t eff_line = sel_dsf_thru_line;
    if (use_default_gpio) {
        uint32_t found_off = SP16_HW_GPIO_SEL_DSF_LINE;
        if (sp16_hw_gpio_find_line(
                "SEL_xDSF_THRU",
                SP16_HW_GPIO_LABEL_GPIO5,
                SP16_HW_GPIO_SEL_DSF_LINE,
                resolved_chip,
                sizeof(resolved_chip),
                &found_off) == SP16_HAL_OK) {
            eff_gpio = resolved_chip;
            eff_line = found_off;
        }
    }

    if (sp16_hal_is_forbidden_device_path(eff_gpio) ||
        sp16_hw_gpio_chip_line_is_forbidden(eff_gpio, eff_line)) {
        return NULL;
    }

    if (!sp16_hw_acquire_slot(&g_dac_slot.in_use)) {
        return NULL;
    }

    const int spi_fd = open(eff_spi, O_RDWR | O_NONBLOCK | O_CLOEXEC | O_NOFOLLOW);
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

    int32_t gpio_line_fd = -1;
    const int chip_fd = open(eff_gpio, O_RDWR | O_CLOEXEC | O_NOFOLLOW);
    if (chip_fd < 0) {
        (void)close(spi_fd);
        sp16_hw_release_slot(&g_dac_slot.in_use);
        return NULL;
    }

    if (sp16_hw_chip_fd_line_is_forbidden(chip_fd, eff_line)) {
        (void)close(chip_fd);
        (void)close(spi_fd);
        sp16_hw_release_slot(&g_dac_slot.in_use);
        return NULL;
    }

    struct gpio_v2_line_request req;
    memset(&req, 0, sizeof(req));
    req.offsets[0] = eff_line;
    req.num_lines = 1u;
    req.config.flags = GPIO_V2_LINE_FLAG_OUTPUT;
    req.config.num_attrs = 1u;
    req.config.attrs[0].attr.id = GPIO_V2_LINE_ATTR_ID_OUTPUT_VALUES;
    req.config.attrs[0].attr.values = 0ULL;
    req.config.attrs[0].mask = 1ULL;
    memcpy(req.consumer, "sp16-sel-dsf", 13u);

    const int line_rc = sp16_hw_ioctl_retry(chip_fd, GPIO_V2_GET_LINE_IOCTL, &req);
    const int line_errno = errno;
    (void)close(chip_fd);
    if (line_rc >= 0 && req.fd >= 0) {
        gpio_line_fd = req.fd;
    } else if (line_errno == EBUSY) {
        /*
         * DTS dsf-thru-hog (on kernels without patch 0016 release-after-init) already
         * holds SEL_xDSF_THRU=0 in hardware; keep /dev/spidev4.0 open for DAC7811 CV!
         */
        gpio_line_fd = -1;
    } else {
        (void)close(spi_fd);
        sp16_hw_release_slot(&g_dac_slot.in_use);
        return NULL;
    }

    g_dac_slot.spi_fd = spi_fd;
    g_dac_slot.gpio_line_fd = gpio_line_fd;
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
 * 3C. GPIO_V2 Safe Output Helpers (LMT_xOFF_ON, MIDI_PASS; H-05 & ERR-11)
 * ------------------------------------------------------------------------- */

static bool sp16_hw_gpio_chip_line_is_sel_dsf_thru(const char *gpiochip_path, uint32_t line)
{
    if (line == 133u) {
        return true;
    }
    if (gpiochip_path == NULL) {
        return false;
    }
    const char *base = strrchr(gpiochip_path, '/');
    base = (base != NULL) ? (base + 1) : gpiochip_path;
    static const char prefix[] = "gpiochip";
    const size_t prefix_len = sizeof(prefix) - 1u;
    if (strncmp(base, prefix, prefix_len) == 0) {
        uint32_t bank = 0u;
        const char *num = base + prefix_len;
        if (sp16_hw_parse_u32(num, strlen(num), &bank) && bank == 4u && line == 5u) {
            return true;
        }
    }
    return false;
}

sp16_hal_status_t sp16_hw_gpio_set_output_line(
    const char *gpiochip_path,
    uint32_t line,
    bool high,
    int32_t *in_out_fd)
{
    if (gpiochip_path == NULL || gpiochip_path[0] == '\0') {
        return SP16_HAL_ERR_INVALID_ARG;
    }
    if (sp16_hal_is_forbidden_device_path(gpiochip_path) ||
        sp16_hw_gpio_chip_line_is_forbidden(gpiochip_path, line)) {
        return SP16_HAL_ERR_FORBIDDEN_PATH;
    }
    /* ERR-11: SEL_xDSF_THRU (GPIO5_IO05 = pin 133) must stay 0 permanently. */
    if (sp16_hw_gpio_chip_line_is_sel_dsf_thru(gpiochip_path, line) &&
        !sp16_hal_gpio_sel_dsf_thru_allowed_value(high ? 1u : 0u)) {
        return SP16_HAL_ERR_FORBIDDEN_PATH;
    }

#if defined(__linux__)
    if (line >= GPIO_V2_LINES_MAX) {
        return SP16_HAL_ERR_INVALID_ARG;
    }

    if (in_out_fd != NULL && *in_out_fd >= 0) {
        struct gpio_v2_line_values vals;
        memset(&vals, 0, sizeof(vals));
        vals.mask = 1ULL;
        vals.bits = high ? 1ULL : 0ULL;
        if (sp16_hw_ioctl_retry(*in_out_fd, GPIO_V2_LINE_SET_VALUES_IOCTL, &vals) < 0) {
            return SP16_HAL_ERR_SYS;
        }
        return SP16_HAL_OK;
    }

    const int chip_fd = open(gpiochip_path, O_RDWR | O_CLOEXEC | O_NOFOLLOW);
    if (chip_fd < 0) {
        return SP16_HAL_ERR_SYS;
    }

    if (sp16_hw_chip_fd_line_is_forbidden(chip_fd, line)) {
        (void)close(chip_fd);
        return SP16_HAL_ERR_FORBIDDEN_PATH;
    }
    const bool is_sel_dsf_thru =
        sp16_hw_gpio_chip_line_is_sel_dsf_thru(gpiochip_path, line) ||
        sp16_hw_chip_fd_line_is_sel_dsf_thru(chip_fd, line);
    if (high && is_sel_dsf_thru) {
        (void)close(chip_fd);
        return SP16_HAL_ERR_FORBIDDEN_PATH;
    }

    struct gpio_v2_line_request req;
    memset(&req, 0, sizeof(req));
    req.offsets[0] = line;
    req.num_lines = 1u;
    req.config.flags = GPIO_V2_LINE_FLAG_OUTPUT;
    req.config.num_attrs = 1u;
    req.config.attrs[0].attr.id = GPIO_V2_LINE_ATTR_ID_OUTPUT_VALUES;
    req.config.attrs[0].attr.values = high ? 1ULL : 0ULL;
    req.config.attrs[0].mask = 1ULL;
    memcpy(req.consumer, "sp16-gpio", 10u);

    const int line_rc = sp16_hw_ioctl_retry(chip_fd, GPIO_V2_GET_LINE_IOCTL, &req);
    (void)close(chip_fd);
    if (line_rc < 0 || req.fd < 0) {
        return SP16_HAL_ERR_SYS;
    }

    if (is_sel_dsf_thru) {
        /* ERR-11: Never cache a GPIO_V2 output line fd for SEL_xDSF_THRU. */
        (void)close(req.fd);
        if (in_out_fd != NULL) {
            *in_out_fd = -1;
        }
    } else if (in_out_fd != NULL) {
        *in_out_fd = req.fd;
    } else {
        (void)close(req.fd);
    }
    return SP16_HAL_OK;
#else
    (void)high;
    (void)in_out_fd;
    return SP16_HAL_ERR_UNSUPPORTED;
#endif
}

sp16_hal_status_t sp16_hw_gpio_set_limiter(bool enabled)
{
#if defined(__linux__)
    char chip_path[SP16_HW_PATH_MAX];
    uint32_t line = SP16_HW_GPIO_LIMITER_LINE;
    const char *eff_chip = SP16_HW_GPIO_LIMITER_CHIP;
    if (g_gpio_limiter_fd < 0 &&
        sp16_hw_gpio_find_line(
            "LMT_xOFF_ON",
            SP16_HW_GPIO_LABEL_GPIO5,
            SP16_HW_GPIO_LIMITER_LINE,
            chip_path,
            sizeof(chip_path),
            &line) == SP16_HAL_OK) {
        eff_chip = chip_path;
    }
    return sp16_hw_gpio_set_output_line(eff_chip, line, enabled, &g_gpio_limiter_fd);
#else
    (void)enabled;
    return SP16_HAL_ERR_UNSUPPORTED;
#endif
}

sp16_hal_status_t sp16_hw_gpio_set_midi_pass(bool enabled)
{
#if defined(__linux__)
    char chip_path[SP16_HW_PATH_MAX];
    uint32_t line = SP16_HW_GPIO_MIDI_PASS_LINE;
    const char *eff_chip = SP16_HW_GPIO_MIDI_PASS_CHIP;
    if (g_gpio_midi_pass_fd < 0 &&
        sp16_hw_gpio_find_line(
            "MIDI_PASS",
            SP16_HW_GPIO_LABEL_GPIO1,
            SP16_HW_GPIO_MIDI_PASS_LINE,
            chip_path,
            sizeof(chip_path),
            &line) == SP16_HAL_OK) {
        eff_chip = chip_path;
    }
    return sp16_hw_gpio_set_output_line(eff_chip, line, enabled, &g_gpio_midi_pass_fd);
#else
    (void)enabled;
    return SP16_HAL_ERR_UNSUPPORTED;
#endif
}

void sp16_hw_gpio_release_all(void)
{
#if defined(__linux__)
    if (g_gpio_midi_pass_fd >= 0) {
        /* Reset MIDI_PASS to 0 before releasing line on exit. */
        (void)sp16_hw_gpio_set_midi_pass(false);
        (void)close(g_gpio_midi_pass_fd);
        g_gpio_midi_pass_fd = -1;
    }
    if (g_gpio_limiter_fd >= 0) {
        (void)close(g_gpio_limiter_fd);
        g_gpio_limiter_fd = -1;
    }
#endif
}

/* -------------------------------------------------------------------------
 * 4. Triple-SSI Linux Kernel ALSA PCM (Zero libasound, RED-09 Teardown)
 * ------------------------------------------------------------------------- */

uint64_t sp16_hal_alsa_advance_ptr(uint64_t cur, uint64_t delta, uint64_t boundary)
{
    if (boundary == 0u) {
        return 0u;
    }
    cur %= boundary;
    delta %= boundary;
    const uint64_t dist = boundary - cur;
    return (delta >= dist) ? (delta - dist) : (cur + delta);
}

#if defined(__linux__)
static inline unsigned long sp16_alsa_advance_ptr(
    unsigned long cur,
    unsigned long delta,
    unsigned long boundary)
{
    return (unsigned long)sp16_hal_alsa_advance_ptr(
        (uint64_t)cur,
        (uint64_t)delta,
        (uint64_t)boundary);
}
#endif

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

static const uint8_t SP16_ALSA_ZERO_CHUNK[4096];

static void sp16_alsa_stream_reset(sp16_alsa_stream_t *s)
{
    if (s == NULL) {
        return;
    }
    s->fd = -1;
    s->channels = 0u;
    s->sample_bytes = 0u;
    s->period_frames = 0u;
    s->periods = 0u;
    s->buffer_frames = 0u;
    s->boundary = 0u;
    s->appl_ptr = 0u;
    s->is_capture = false;
    s->nonblock = false;
    s->started = false;
    s->use_mmap = false;
    s->mmap_buf = NULL;
    s->mmap_bytes = 0u;
    s->has_mapped_sc = false;
    s->mmap_status = NULL;
    s->mmap_control = NULL;
    s->sc_page_bytes = 0u;
}

static void sp16_alsa_unmap_stream(sp16_alsa_stream_t *s)
{
    if (s == NULL) {
        return;
    }
    if (s->mmap_buf != NULL && s->mmap_bytes > 0u) {
        (void)munmap(s->mmap_buf, s->mmap_bytes);
        s->mmap_buf = NULL;
        s->mmap_bytes = 0u;
    }
    if (s->mmap_status != NULL && s->sc_page_bytes > 0u) {
        (void)munmap((void *)(uintptr_t)s->mmap_status, s->sc_page_bytes);
        s->mmap_status = NULL;
    }
    if (s->mmap_control != NULL && s->sc_page_bytes > 0u) {
        (void)munmap((void *)(uintptr_t)s->mmap_control, s->sc_page_bytes);
        s->mmap_control = NULL;
    }
    s->has_mapped_sc = false;
    s->sc_page_bytes = 0u;
}

static bool sp16_alsa_prefill_playback(sp16_alsa_stream_t *s)
{
    if (s == NULL || s->fd < 0 || s->is_capture || s->period_frames == 0u) {
        return false;
    }
    const uint32_t prefill_periods = (s->periods > 1u) ? (s->periods - 1u) : 1u;
    uint32_t remaining = prefill_periods * s->period_frames;
    if (remaining > s->buffer_frames) {
        remaining = s->buffer_frames;
    }

    if (s->use_mmap && s->has_mapped_sc && s->mmap_buf != NULL && s->mmap_control != NULL &&
        s->mmap_status != NULL && s->boundary != 0u) {
        memset(s->mmap_buf, 0, s->mmap_bytes);
        atomic_thread_fence(memory_order_acquire);
        const unsigned long base_ptr = (unsigned long)s->mmap_status->hw_ptr;
        const unsigned long next_appl =
            sp16_alsa_advance_ptr(base_ptr, (unsigned long)remaining, s->boundary);
        atomic_thread_fence(memory_order_release);
        s->mmap_control->appl_ptr = (snd_pcm_uframes_t)next_appl;
        s->appl_ptr = next_appl;
        return true;
    }

    const size_t frame_bytes = (size_t)s->channels * (size_t)s->sample_bytes;
    if (frame_bytes == 0u) {
        return false;
    }
    const uint32_t max_chunk = (uint32_t)(sizeof(SP16_ALSA_ZERO_CHUNK) / frame_bytes);
    if (max_chunk == 0u) {
        return false;
    }

    while (remaining > 0u) {
        const uint32_t chunk = (remaining < max_chunk) ? remaining : max_chunk;
        struct snd_xferi xfer;
        memset(&xfer, 0, sizeof(xfer));
        xfer.buf = (void *)(uintptr_t)SP16_ALSA_ZERO_CHUNK;
        xfer.frames = (snd_pcm_uframes_t)chunk;
        xfer.result = 0;

        const int rc = ioctl(s->fd, SNDRV_PCM_IOCTL_WRITEI_FRAMES, &xfer);
        if (rc < 0) {
            if (errno == EINTR) {
                continue;
            }
            return false;
        }
        if (xfer.result <= 0) {
            return false;
        }
        const uint32_t done = (uint32_t)xfer.result;
        if (done > remaining) {
            remaining = 0u;
        } else {
            remaining -= done;
        }
    }

    s->appl_ptr = (unsigned long)(prefill_periods * s->period_frames);
    return true;
}

static bool sp16_alsa_verify_mmap_interleaved(
    int fd,
    uint32_t channels,
    uint32_t sample_bytes)
{
    const unsigned int expected_step = channels * sample_bytes * 8u;
    for (uint32_t ch = 0u; ch < channels; ++ch) {
        struct snd_pcm_channel_info ci;
        memset(&ci, 0, sizeof(ci));
        ci.channel = ch;
        if (sp16_hw_ioctl_retry(fd, SNDRV_PCM_IOCTL_CHANNEL_INFO, &ci) < 0) {
            return false;
        }
        if (ci.offset != 0u ||
            ci.first != ch * sample_bytes * 8u ||
            ci.step != expected_step) {
            return false;
        }
    }
    return true;
}

static bool sp16_alsa_try_configure_mode(
    int fd,
    bool nonblock,
    bool try_mmap,
    bool is_capture,
    unsigned int format,
    uint32_t channels,
    uint32_t sample_bytes,
    uint32_t rate_hz,
    uint32_t period_frames,
    uint32_t periods,
    sp16_alsa_stream_t *out_stream)
{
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
        (unsigned int)(try_mmap ? SNDRV_PCM_ACCESS_MMAP_INTERLEAVED
                                : SNDRV_PCM_ACCESS_RW_INTERLEAVED));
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
        return false;
    }

    const snd_pcm_uframes_t eff_period =
        (snd_pcm_uframes_t)hw.intervals[SNDRV_PCM_HW_PARAM_PERIOD_SIZE -
                                        SNDRV_PCM_HW_PARAM_FIRST_INTERVAL]
            .min;
    const snd_pcm_uframes_t eff_buffer =
        (snd_pcm_uframes_t)hw.intervals[SNDRV_PCM_HW_PARAM_BUFFER_SIZE -
                                        SNDRV_PCM_HW_PARAM_FIRST_INTERVAL]
            .min;

    const uint32_t final_period = (eff_period > 0u) ? (uint32_t)eff_period : period_frames;
    const uint32_t final_buffer =
        (eff_buffer > 0u) ? (uint32_t)eff_buffer : (period_frames * periods);
    const uint32_t final_periods =
        (final_period > 0u && final_buffer >= final_period) ? (final_buffer / final_period)
                                                            : periods;

    /* Pass 1 SW_PARAMS: query kernel-computed ring boundary. */
    struct snd_pcm_sw_params sw;
    memset(&sw, 0, sizeof(sw));
    sw.tstamp_mode = SNDRV_PCM_TSTAMP_NONE;
    sw.period_step = 1u;
    sw.avail_min = (snd_pcm_uframes_t)final_period;
    sw.xfer_align = 1u;
    sw.start_threshold = (snd_pcm_uframes_t)final_buffer;
    sw.stop_threshold = (snd_pcm_uframes_t)final_buffer;
    sw.silence_threshold = 0u;
    sw.silence_size = 0u;

    if (sp16_hw_ioctl_retry(fd, SNDRV_PCM_IOCTL_SW_PARAMS, &sw) < 0) {
        return false;
    }

    /*
     * Pass 2 SW_PARAMS: set start_threshold = boundary (explicit master-first
     * SNDRV_PCM_IOCTL_START after prefill) and enable playback auto-silence.
     */
    const unsigned long boundary =
        (sw.boundary > 0u) ? (unsigned long)sw.boundary : (unsigned long)final_buffer;
    sw.start_threshold = (snd_pcm_uframes_t)boundary;
    sw.stop_threshold = (snd_pcm_uframes_t)final_buffer;
    if (!is_capture) {
        sw.silence_threshold = 0u;
        sw.silence_size = (snd_pcm_uframes_t)boundary;
    }
    if (sp16_hw_ioctl_retry(fd, SNDRV_PCM_IOCTL_SW_PARAMS, &sw) < 0) {
        return false;
    }

    uint8_t *mmap_buf = NULL;
    size_t mmap_bytes = 0u;
    volatile struct snd_pcm_mmap_status *mmap_status = NULL;
    volatile struct snd_pcm_mmap_control *mmap_control = NULL;
    size_t sc_page_bytes = 0u;
    bool has_mapped_sc = false;

    if (try_mmap) {
        if (!sp16_alsa_verify_mmap_interleaved(fd, channels, sample_bytes)) {
            return false;
        }
        const size_t frame_bytes = (size_t)channels * (size_t)sample_bytes;
        if (final_buffer == 0u || frame_bytes == 0u ||
            (size_t)final_buffer > (SIZE_MAX / frame_bytes)) {
            return false;
        }
        const long page_sz = sysconf(_SC_PAGESIZE);
        if (page_sz <= 0) {
            return false;
        }
        sc_page_bytes = (size_t)page_sz;

        /*
         * Only engage MMAP when BOTH status & control pages map cleanly (newkernel
         * patch 0154 -> 0 syscalls/block in steady state). Otherwise fall back to
         * RW_INTERLEAVED (1 syscall/stream <= 5 syscalls/block, never 2x SYNC_PTR).
         */
        void *st_map = mmap(
            NULL,
            sc_page_bytes,
            PROT_READ,
            MAP_SHARED,
            fd,
            (off_t)(uint32_t)SNDRV_PCM_MMAP_OFFSET_STATUS);
        if (st_map == MAP_FAILED) {
            return false;
        }
        void *ct_map = mmap(
            NULL,
            sc_page_bytes,
            PROT_READ | PROT_WRITE,
            MAP_SHARED,
            fd,
            (off_t)(uint32_t)SNDRV_PCM_MMAP_OFFSET_CONTROL);
        if (ct_map == MAP_FAILED) {
            (void)munmap(st_map, sc_page_bytes);
            return false;
        }

        mmap_bytes = (size_t)final_buffer * frame_bytes;
        void *mapped = mmap(
            NULL,
            mmap_bytes,
            is_capture ? PROT_READ : (PROT_READ | PROT_WRITE),
            MAP_SHARED,
            fd,
            0);
        if (mapped == MAP_FAILED) {
            (void)munmap(ct_map, sc_page_bytes);
            (void)munmap(st_map, sc_page_bytes);
            return false;
        }
        mmap_buf = (uint8_t *)mapped;
        mmap_status = (volatile struct snd_pcm_mmap_status *)st_map;
        mmap_control = (volatile struct snd_pcm_mmap_control *)ct_map;
        has_mapped_sc = true;
    }

    if (sp16_hw_ioctl_u32_retry(fd, SNDRV_PCM_IOCTL_PREPARE, 0u) < 0) {
        if (mmap_buf != NULL && mmap_bytes > 0u) {
            (void)munmap(mmap_buf, mmap_bytes);
        }
        if (mmap_control != NULL && sc_page_bytes > 0u) {
            (void)munmap((void *)(uintptr_t)mmap_control, sc_page_bytes);
        }
        if (mmap_status != NULL && sc_page_bytes > 0u) {
            (void)munmap((void *)(uintptr_t)mmap_status, sc_page_bytes);
        }
        return false;
    }

    out_stream->fd = fd;
    out_stream->channels = channels;
    out_stream->sample_bytes = sample_bytes;
    out_stream->period_frames = final_period;
    out_stream->periods = final_periods;
    out_stream->buffer_frames = final_buffer;
    out_stream->boundary = boundary;
    out_stream->appl_ptr = 0u;
    out_stream->is_capture = is_capture;
    out_stream->nonblock = nonblock;
    out_stream->started = false;
    out_stream->use_mmap = try_mmap && has_mapped_sc;
    out_stream->mmap_buf = mmap_buf;
    out_stream->mmap_bytes = mmap_bytes;
    out_stream->has_mapped_sc = has_mapped_sc;
    out_stream->mmap_status = mmap_status;
    out_stream->mmap_control = mmap_control;
    out_stream->sc_page_bytes = sc_page_bytes;

    /* Prefill (periods - 1) silence blocks ahead of explicit master-first START. */
    if (!is_capture && !sp16_alsa_prefill_playback(out_stream)) {
        sp16_alsa_unmap_stream(out_stream);
        sp16_alsa_stream_reset(out_stream);
        return false;
    }

    return true;
}

static bool sp16_alsa_open_and_configure_stream(
    int32_t card_idx,
    uint32_t dev_idx,
    char dir_ch,
    bool nonblock,
    bool allow_mmap,
    unsigned int format,
    uint32_t channels,
    uint32_t sample_bytes,
    uint32_t rate_hz,
    uint32_t period_frames,
    uint32_t periods,
    sp16_alsa_stream_t *out_stream)
{
    sp16_alsa_stream_reset(out_stream);

    char pcm_path[SP16_HW_PATH_MAX];
    if (!sp16_hw_build_pcm_path(card_idx, dev_idx, dir_ch, pcm_path)) {
        return false;
    }
    if (sp16_hal_is_forbidden_device_path(pcm_path)) {
        return false;
    }

    const bool is_capture = (dir_ch == 'c');
    const int open_flags = O_RDWR | O_CLOEXEC | O_NOFOLLOW | (nonblock ? O_NONBLOCK : 0);
    const int first_pass = allow_mmap ? 0 : 1;

    for (int mode_pass = first_pass; mode_pass < 2; ++mode_pass) {
        const bool try_mmap = (mode_pass == 0);
        const int fd = open(pcm_path, open_flags);
        if (fd < 0) {
            return false;
        }
        if (sp16_alsa_try_configure_mode(
                fd,
                nonblock,
                try_mmap,
                is_capture,
                format,
                channels,
                sample_bytes,
                rate_hz,
                period_frames,
                periods,
                out_stream)) {
            return true;
        }
        (void)close(fd);
    }

    return false;
}

static sp16_hal_status_t sp16_alsa_recover_xrun(sp16_alsa_stream_t *s, uint32_t *out_xruns)
{
    if (out_xruns != NULL) {
        *out_xruns += 1u;
    }
    if (sp16_hw_ioctl_u32_retry(s->fd, SNDRV_PCM_IOCTL_PREPARE, 0u) < 0) {
        s->started = false;
        return SP16_HAL_ERR_SYS;
    }
    if (s->has_mapped_sc && s->mmap_status != NULL && s->mmap_control != NULL) {
        atomic_thread_fence(memory_order_acquire);
        const unsigned long base_ptr = (unsigned long)s->mmap_status->hw_ptr;
        atomic_thread_fence(memory_order_release);
        s->mmap_control->appl_ptr = (snd_pcm_uframes_t)base_ptr;
        s->appl_ptr = base_ptr;
    } else {
        s->appl_ptr = 0u;
    }
    if (!s->is_capture && !sp16_alsa_prefill_playback(s)) {
        s->started = false;
        return SP16_HAL_ERR_SYS;
    }
    const int start_rc = sp16_hw_ioctl_u32_retry(s->fd, SNDRV_PCM_IOCTL_START, 0u);
    if (start_rc < 0 && errno != EBADFD && errno != EALREADY) {
        s->started = false;
        return SP16_HAL_ERR_SYS;
    }
    s->started = true;
    return SP16_HAL_OK;
}

static sp16_hal_status_t sp16_alsa_stream_write_mmap_sc(
    sp16_alsa_stream_t *s,
    const uint8_t *src_bytes,
    uint32_t frames,
    uint32_t *out_xruns)
{
    if (s->buffer_frames == 0u || s->boundary == 0u || frames > s->buffer_frames) {
        return SP16_HAL_ERR_INVALID_ARG;
    }
    const size_t frame_bytes = (size_t)s->channels * (size_t)s->sample_bytes;
    atomic_thread_fence(memory_order_acquire);

    const snd_pcm_state_t state = s->mmap_status->state;
    if (state == SNDRV_PCM_STATE_XRUN) {
        const sp16_hal_status_t rc = sp16_alsa_recover_xrun(s, out_xruns);
        if (rc != SP16_HAL_OK) {
            return rc;
        }
        atomic_thread_fence(memory_order_acquire);
    }
    if (state == SNDRV_PCM_STATE_PREPARED) {
        const int start_rc = sp16_hw_ioctl_u32_retry(s->fd, SNDRV_PCM_IOCTL_START, 0u);
        if (start_rc < 0 && errno != EBADFD && errno != EALREADY) {
            s->started = false;
            return SP16_HAL_ERR_SYS;
        }
        s->started = true;
    }

    const unsigned long hw_ptr = (unsigned long)s->mmap_status->hw_ptr;
    const unsigned long appl_ptr = (unsigned long)s->mmap_control->appl_ptr;
    const unsigned long used = (appl_ptr >= hw_ptr)
                                   ? (appl_ptr - hw_ptr)
                                   : (s->boundary - hw_ptr + appl_ptr);
    const unsigned long avail =
        (used < (unsigned long)s->buffer_frames)
            ? ((unsigned long)s->buffer_frames - used)
            : 0u;

    /* Non-blocking auxiliary ring full: drop cleanly without stalling Core 3. */
    if (avail < (unsigned long)frames) {
        return SP16_HAL_OK;
    }

    const uint32_t ring_pos = (uint32_t)(appl_ptr % (unsigned long)s->buffer_frames);
    const uint32_t first = (ring_pos + frames <= s->buffer_frames)
                               ? frames
                               : (s->buffer_frames - ring_pos);
    const uint32_t second = frames - first;

    memcpy(
        s->mmap_buf + (size_t)ring_pos * frame_bytes,
        src_bytes,
        (size_t)first * frame_bytes);
    if (second > 0u) {
        memcpy(
            s->mmap_buf,
            src_bytes + (size_t)first * frame_bytes,
            (size_t)second * frame_bytes);
    }

    const unsigned long next_appl =
        sp16_alsa_advance_ptr(appl_ptr, (unsigned long)frames, s->boundary);
    atomic_thread_fence(memory_order_release);
    s->mmap_control->appl_ptr = (snd_pcm_uframes_t)next_appl;
    s->appl_ptr = next_appl;
    return SP16_HAL_OK;
}

static sp16_hal_status_t sp16_alsa_stream_read_mmap_sc(
    sp16_alsa_stream_t *s,
    uint8_t *dst_bytes,
    uint32_t frames,
    uint32_t *out_xruns)
{
    if (s->buffer_frames == 0u || s->boundary == 0u || frames > s->buffer_frames) {
        return SP16_HAL_ERR_INVALID_ARG;
    }
    const size_t frame_bytes = (size_t)s->channels * (size_t)s->sample_bytes;
    const size_t total_bytes = (size_t)frames * frame_bytes;
    atomic_thread_fence(memory_order_acquire);

    const snd_pcm_state_t state = s->mmap_status->state;
    if (state == SNDRV_PCM_STATE_XRUN) {
        const sp16_hal_status_t rc = sp16_alsa_recover_xrun(s, out_xruns);
        if (rc != SP16_HAL_OK) {
            return rc;
        }
        memset(dst_bytes, 0, total_bytes);
        return SP16_HAL_OK;
    }
    if (state == SNDRV_PCM_STATE_PREPARED) {
        const int start_rc = sp16_hw_ioctl_u32_retry(s->fd, SNDRV_PCM_IOCTL_START, 0u);
        if (start_rc < 0 && errno != EBADFD && errno != EALREADY) {
            s->started = false;
            return SP16_HAL_ERR_SYS;
        }
        s->started = true;
    }

    const unsigned long hw_ptr = (unsigned long)s->mmap_status->hw_ptr;
    unsigned long appl_ptr = (unsigned long)s->mmap_control->appl_ptr;
    unsigned long avail = (hw_ptr >= appl_ptr)
                              ? (hw_ptr - appl_ptr)
                              : (s->boundary - appl_ptr + hw_ptr);

    if (avail > (unsigned long)s->buffer_frames) {
        const sp16_hal_status_t rc = sp16_alsa_recover_xrun(s, out_xruns);
        if (rc != SP16_HAL_OK) {
            return rc;
        }
        memset(dst_bytes, 0, total_bytes);
        return SP16_HAL_OK;
    }

    /* Cap capture lag <= 2 periods (zero syscalls via mapped control page). */
    const unsigned long max_lag = 2UL * (unsigned long)s->period_frames;
    if (avail > max_lag) {
        const unsigned long skip = avail - max_lag;
        appl_ptr = sp16_alsa_advance_ptr(appl_ptr, skip, s->boundary);
        avail = max_lag;
        atomic_thread_fence(memory_order_release);
        s->mmap_control->appl_ptr = (snd_pcm_uframes_t)appl_ptr;
        s->appl_ptr = appl_ptr;
    }

    if (avail < (unsigned long)frames) {
        memset(dst_bytes, 0, total_bytes);
        return SP16_HAL_OK;
    }

    const uint32_t ring_pos = (uint32_t)(appl_ptr % (unsigned long)s->buffer_frames);
    const uint32_t first = (ring_pos + frames <= s->buffer_frames)
                               ? frames
                               : (s->buffer_frames - ring_pos);
    const uint32_t second = frames - first;

    memcpy(
        dst_bytes,
        s->mmap_buf + (size_t)ring_pos * frame_bytes,
        (size_t)first * frame_bytes);
    if (second > 0u) {
        memcpy(
            dst_bytes + (size_t)first * frame_bytes,
            s->mmap_buf,
            (size_t)second * frame_bytes);
    }

    const unsigned long next_appl =
        sp16_alsa_advance_ptr(appl_ptr, (unsigned long)frames, s->boundary);
    atomic_thread_fence(memory_order_release);
    s->mmap_control->appl_ptr = (snd_pcm_uframes_t)next_appl;
    s->appl_ptr = next_appl;
    return SP16_HAL_OK;
}

static sp16_hal_status_t sp16_alsa_stream_write(
    sp16_alsa_stream_t *s,
    const void *interleaved,
    uint32_t frames,
    uint32_t *out_xruns)
{
    if (s == NULL || interleaved == NULL || s->fd < 0 || s->is_capture) {
        return SP16_HAL_ERR_INVALID_ARG;
    }
    if (frames == 0u) {
        return SP16_HAL_OK;
    }

    const uint8_t *src_bytes = (const uint8_t *)interleaved;
    if (s->use_mmap && s->has_mapped_sc && s->mmap_buf != NULL &&
        s->mmap_status != NULL && s->mmap_control != NULL) {
        return sp16_alsa_stream_write_mmap_sc(s, src_bytes, frames, out_xruns);
    }

    const size_t frame_bytes = (size_t)s->channels * (size_t)s->sample_bytes;

    /* Non-blocking ak4452 auxiliary stream: single ioctl, never spin/poll on EAGAIN. */
    if (s->nonblock) {
        struct snd_xferi xfer;
        memset(&xfer, 0, sizeof(xfer));
        xfer.buf = (void *)(uintptr_t)(const void *)src_bytes;
        xfer.frames = (snd_pcm_uframes_t)frames;
        xfer.result = 0;

        const int rc = ioctl(s->fd, SNDRV_PCM_IOCTL_WRITEI_FRAMES, &xfer);
        if (rc < 0) {
            if (errno == EAGAIN || errno == EWOULDBLOCK || errno == EINTR) {
                return SP16_HAL_OK;
            }
            if (errno == EPIPE) {
                (void)sp16_alsa_recover_xrun(s, out_xruns);
                return SP16_HAL_OK;
            }
            return SP16_HAL_ERR_SYS;
        }
        return SP16_HAL_OK;
    }

    /* Blocking pacing master (ak4458_0p TDM16): single RW_INTERLEAVED pacing transfer. */
    uint32_t written = 0u;
    uint32_t remaining = frames;
    int xrun_recoveries = 0;

    while (remaining > 0u) {
        struct snd_xferi xfer;
        memset(&xfer, 0, sizeof(xfer));
        const uint8_t *chunk = src_bytes + (size_t)written * frame_bytes;
        xfer.buf = (void *)(uintptr_t)(const void *)chunk;
        xfer.frames = (snd_pcm_uframes_t)remaining;
        xfer.result = 0;

        const int rc = ioctl(s->fd, SNDRV_PCM_IOCTL_WRITEI_FRAMES, &xfer);
        if (rc < 0) {
            if (errno == EINTR) {
                continue;
            }
            if (errno == EPIPE && xrun_recoveries < 4) {
                ++xrun_recoveries;
                if (sp16_alsa_recover_xrun(s, out_xruns) != SP16_HAL_OK) {
                    return SP16_HAL_ERR_SYS;
                }
                continue;
            }
            return SP16_HAL_ERR_SYS;
        }

        if (xfer.result <= 0 || (unsigned long)xfer.result > (unsigned long)remaining) {
            return SP16_HAL_ERR_SYS;
        }
        const uint32_t done = (uint32_t)xfer.result;
        written += done;
        remaining -= done;
    }

    return SP16_HAL_OK;
}

static sp16_hal_status_t sp16_alsa_stream_read(
    sp16_alsa_stream_t *s,
    void *interleaved,
    uint32_t frames,
    uint32_t *out_xruns)
{
    if (s == NULL || interleaved == NULL || s->fd < 0 || !s->is_capture) {
        return SP16_HAL_ERR_INVALID_ARG;
    }
    if (frames == 0u) {
        return SP16_HAL_OK;
    }

    uint8_t *dst_bytes = (uint8_t *)interleaved;
    if (s->use_mmap && s->has_mapped_sc && s->mmap_buf != NULL &&
        s->mmap_status != NULL && s->mmap_control != NULL) {
        return sp16_alsa_stream_read_mmap_sc(s, dst_bytes, frames, out_xruns);
    }

    const size_t frame_bytes = (size_t)s->channels * (size_t)s->sample_bytes;
    const size_t total_bytes = (size_t)frames * frame_bytes;

    /* Non-blocking ak4452 capture stream: single ioctl, silence on EAGAIN/EPIPE. */
    if (s->nonblock) {
        struct snd_xferi xfer;
        memset(&xfer, 0, sizeof(xfer));
        xfer.buf = (void *)dst_bytes;
        xfer.frames = (snd_pcm_uframes_t)frames;
        xfer.result = 0;

        const int rc = ioctl(s->fd, SNDRV_PCM_IOCTL_READI_FRAMES, &xfer);
        if (rc < 0) {
            memset(dst_bytes, 0, total_bytes);
            if (errno == EAGAIN || errno == EWOULDBLOCK || errno == EINTR) {
                return SP16_HAL_OK;
            }
            if (errno == EPIPE) {
                (void)sp16_alsa_recover_xrun(s, out_xruns);
                return SP16_HAL_OK;
            }
            return SP16_HAL_ERR_SYS;
        }
        if (xfer.result < 0) {
            memset(dst_bytes, 0, total_bytes);
            return SP16_HAL_OK;
        }
        if ((unsigned long)xfer.result > (unsigned long)frames) {
            memset(dst_bytes, 0, total_bytes);
            return SP16_HAL_ERR_SYS;
        }
        const uint32_t done = (uint32_t)xfer.result;
        if (done < frames) {
            memset(dst_bytes + (size_t)done * frame_bytes, 0, (size_t)(frames - done) * frame_bytes);
        }
        return SP16_HAL_OK;
    }

    uint32_t copied = 0u;
    uint32_t remaining = frames;
    int xrun_recoveries = 0;

    while (remaining > 0u) {
        struct snd_xferi xfer;
        memset(&xfer, 0, sizeof(xfer));
        uint8_t *chunk = dst_bytes + (size_t)copied * frame_bytes;
        xfer.buf = (void *)chunk;
        xfer.frames = (snd_pcm_uframes_t)remaining;
        xfer.result = 0;

        const int rc = ioctl(s->fd, SNDRV_PCM_IOCTL_READI_FRAMES, &xfer);
        if (rc < 0) {
            if (errno == EINTR) {
                continue;
            }
            if (errno == EPIPE && xrun_recoveries < 4) {
                ++xrun_recoveries;
                if (sp16_alsa_recover_xrun(s, out_xruns) != SP16_HAL_OK) {
                    return SP16_HAL_ERR_SYS;
                }
                continue;
            }
            return SP16_HAL_ERR_SYS;
        }

        if (xfer.result <= 0 || (unsigned long)xfer.result > (unsigned long)remaining) {
            return SP16_HAL_ERR_SYS;
        }
        const uint32_t done = (uint32_t)xfer.result;
        copied += done;
        remaining -= done;
    }

    return SP16_HAL_OK;
}

static void sp16_alsa_drop_and_close_stream(sp16_alsa_stream_t *s)
{
    if (s == NULL) {
        return;
    }
    sp16_alsa_unmap_stream(s);
    if (s->fd >= 0) {
        (void)sp16_hw_ioctl_u32_retry(s->fd, SNDRV_PCM_IOCTL_DROP, 0u);
        (void)close(s->fd);
        s->fd = -1;
    }
    sp16_alsa_stream_reset(s);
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

    sp16_alsa_stream_reset(&g_alsa_slot.ak4458_0p);
    sp16_alsa_stream_reset(&g_alsa_slot.ak4452_0p);
    sp16_alsa_stream_reset(&g_alsa_slot.ak4452_0c);
    sp16_alsa_stream_reset(&g_alsa_slot.ak4452_1p);
    sp16_alsa_stream_reset(&g_alsa_slot.ak4452_1c);
    g_alsa_slot.rate_hz = rate_hz;
    g_alsa_slot.period_frames = period_frames;
    g_alsa_slot.periods = periods;
    g_alsa_slot.streams_started = false;

    /*
     * ak4458_0p (SSI1 TDM16): sole Core 3 pacing master — blocking RW_INTERLEAVED
     * strictly (never MMAP on TDM16), prefilled with (periods - 1) silence blocks.
     */
    if (!sp16_alsa_open_and_configure_stream(
            card_idx,
            0u,
            'p',
            false,
            false,
            (unsigned int)SNDRV_PCM_FORMAT_S16_LE,
            SP16_HW_ALSA_TDM16_CHANNELS,
            sizeof(int16_t),
            rate_hz,
            period_frames,
            periods,
            &g_alsa_slot.ak4458_0p)) {
        sp16_hw_release_slot(&g_alsa_slot.in_use);
        return NULL;
    }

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
    if (alsa->ak4458_0p.fd < 0) {
        return SP16_HAL_ERR_INVALID_ARG;
    }

    /* Slave SSI3 (dev 1) requires master SSI2 (dev 0) running first. */
    if ((open_slave_1p || open_slave_1c) &&
        !open_master_0p && !open_master_0c &&
        alsa->ak4452_0p.fd < 0 && alsa->ak4452_0c.fd < 0) {
        return SP16_HAL_ERR_INVALID_ARG;
    }

    const int32_t card_idx = sp16_hw_alsa_find_card_by_name("ak4452audio");
    if (card_idx < 0) {
        return SP16_HAL_ERR_SYS;
    }

    bool opened_0p = false;
    bool opened_0c = false;
    bool opened_1p = false;
    bool opened_1c = false;

    /* All 4 unlinked ak4452 streams open O_NONBLOCK so Core 3 never stalls on phase drift. */
    if (open_master_0p && alsa->ak4452_0p.fd < 0) {
        if (!sp16_alsa_open_and_configure_stream(
                card_idx,
                0u,
                'p',
                true,
                true,
                (unsigned int)SNDRV_PCM_FORMAT_S24_LE,
                SP16_HW_ALSA_STEREO_CHANNELS,
                sizeof(int32_t),
                alsa->rate_hz,
                alsa->period_frames,
                alsa->periods,
                &alsa->ak4452_0p)) {
            goto rollback_ak4452;
        }
        opened_0p = true;
    }

    if (open_master_0c && alsa->ak4452_0c.fd < 0) {
        if (!sp16_alsa_open_and_configure_stream(
                card_idx,
                0u,
                'c',
                true,
                true,
                (unsigned int)SNDRV_PCM_FORMAT_S24_LE,
                SP16_HW_ALSA_STEREO_CHANNELS,
                sizeof(int32_t),
                alsa->rate_hz,
                alsa->period_frames,
                alsa->periods,
                &alsa->ak4452_0c)) {
            goto rollback_ak4452;
        }
        opened_0c = true;
    }

    if (open_slave_1p && alsa->ak4452_1p.fd < 0) {
        if (!sp16_alsa_open_and_configure_stream(
                card_idx,
                1u,
                'p',
                true,
                true,
                (unsigned int)SNDRV_PCM_FORMAT_S24_LE,
                SP16_HW_ALSA_STEREO_CHANNELS,
                sizeof(int32_t),
                alsa->rate_hz,
                alsa->period_frames,
                alsa->periods,
                &alsa->ak4452_1p)) {
            goto rollback_ak4452;
        }
        opened_1p = true;
    }

    if (open_slave_1c && alsa->ak4452_1c.fd < 0) {
        if (!sp16_alsa_open_and_configure_stream(
                card_idx,
                1u,
                'c',
                true,
                true,
                (unsigned int)SNDRV_PCM_FORMAT_S24_LE,
                SP16_HW_ALSA_STEREO_CHANNELS,
                sizeof(int32_t),
                alsa->rate_hz,
                alsa->period_frames,
                alsa->periods,
                &alsa->ak4452_1c)) {
            goto rollback_ak4452;
        }
        opened_1c = true;
    }

    alsa->streams_started = false;
    return SP16_HAL_OK;

rollback_ak4452:
    /* RED-09 slave-first teardown of only the streams opened by this call. */
    if (opened_1c) {
        sp16_alsa_drop_and_close_stream(&alsa->ak4452_1c);
    }
    if (opened_1p) {
        sp16_alsa_drop_and_close_stream(&alsa->ak4452_1p);
    }
    if (opened_0c) {
        sp16_alsa_drop_and_close_stream(&alsa->ak4452_0c);
    }
    if (opened_0p) {
        sp16_alsa_drop_and_close_stream(&alsa->ak4452_0p);
    }
    alsa->streams_started = false;
    return SP16_HAL_ERR_SYS;
#else
    (void)open_master_0p;
    (void)open_master_0c;
    (void)open_slave_1p;
    (void)open_slave_1c;
    return SP16_HAL_ERR_UNSUPPORTED;
#endif
}

sp16_hal_status_t sp16_hw_alsa_start_streams(sp16_hw_alsa_t *alsa)
{
    if (alsa == NULL) {
        return SP16_HAL_ERR_INVALID_ARG;
    }
#if defined(__linux__)
    if (alsa->ak4458_0p.fd < 0) {
        return SP16_HAL_ERR_INVALID_ARG;
    }

    /* Mandatory master-first bring-up: ak4452,0p -> 0c -> 1p -> 1c -> ak4458,0p. */
    sp16_alsa_stream_t *order[5] = {
        &alsa->ak4452_0p,
        &alsa->ak4452_0c,
        &alsa->ak4452_1p,
        &alsa->ak4452_1c,
        &alsa->ak4458_0p
    };

    for (size_t i = 0u; i < 5u; ++i) {
        sp16_alsa_stream_t *s = order[i];
        if (s->fd < 0 || s->started) {
            continue;
        }
        const int rc = sp16_hw_ioctl_u32_retry(s->fd, SNDRV_PCM_IOCTL_START, 0u);
        if (rc < 0 && errno != EBADFD && errno != EALREADY) {
            return SP16_HAL_ERR_SYS;
        }
        s->started = true;
    }

    alsa->streams_started = true;
    return SP16_HAL_OK;
#else
    return SP16_HAL_ERR_UNSUPPORTED;
#endif
}

sp16_hal_status_t sp16_hw_alsa_forward_capture(
    sp16_hw_alsa_t *alsa,
    uint32_t capture_stream_idx,
    uint32_t max_lag_periods,
    uint32_t *out_skipped_frames)
{
    if (out_skipped_frames != NULL) {
        *out_skipped_frames = 0u;
    }
    if (alsa == NULL || capture_stream_idx > SP16_HW_ALSA_CAPTURE_P6_RETURN) {
        return SP16_HAL_ERR_INVALID_ARG;
    }

#if defined(__linux__)
    sp16_alsa_stream_t *s = (capture_stream_idx == SP16_HW_ALSA_CAPTURE_LINEIN)
                                ? &alsa->ak4452_0c
                                : &alsa->ak4452_1c;
    if (s->fd < 0 || !s->is_capture || s->period_frames == 0u ||
        s->buffer_frames == 0u || s->boundary == 0u) {
        return SP16_HAL_ERR_INVALID_ARG;
    }

    const uint32_t eff_periods = (max_lag_periods == 0u) ? 2u : max_lag_periods;
    const uint64_t max_lag_frames = (uint64_t)eff_periods * (uint64_t)s->period_frames;

    if (s->use_mmap && s->has_mapped_sc && s->mmap_status != NULL && s->mmap_control != NULL) {
        atomic_thread_fence(memory_order_acquire);
        if (s->mmap_status->state == SNDRV_PCM_STATE_XRUN) {
            if (sp16_alsa_recover_xrun(s, NULL) != SP16_HAL_OK) {
                return SP16_HAL_ERR_SYS;
            }
            return SP16_HAL_OK;
        }
        const unsigned long hw_ptr = (unsigned long)s->mmap_status->hw_ptr;
        const unsigned long appl_ptr = (unsigned long)s->mmap_control->appl_ptr;
        const unsigned long avail = (hw_ptr >= appl_ptr)
                                        ? (hw_ptr - appl_ptr)
                                        : (s->boundary - appl_ptr + hw_ptr);
        if (avail > (unsigned long)s->buffer_frames) {
            if (sp16_alsa_recover_xrun(s, NULL) != SP16_HAL_OK) {
                return SP16_HAL_ERR_SYS;
            }
            return SP16_HAL_OK;
        }
        if ((uint64_t)avail > max_lag_frames) {
            const unsigned long skip = (unsigned long)((uint64_t)avail - max_lag_frames);
            const unsigned long next_appl = sp16_alsa_advance_ptr(appl_ptr, skip, s->boundary);
            atomic_thread_fence(memory_order_release);
            s->mmap_control->appl_ptr = (snd_pcm_uframes_t)next_appl;
            s->appl_ptr = next_appl;
            if (out_skipped_frames != NULL) {
                *out_skipped_frames = (uint32_t)skip;
            }
        }
        return SP16_HAL_OK;
    }

    struct snd_pcm_sync_ptr sp;
    memset(&sp, 0, sizeof(sp));
    sp.flags = SNDRV_PCM_SYNC_PTR_HWSYNC | SNDRV_PCM_SYNC_PTR_APPL |
               SNDRV_PCM_SYNC_PTR_AVAIL_MIN;
    if (sp16_hw_ioctl_retry(s->fd, SNDRV_PCM_IOCTL_SYNC_PTR, &sp) < 0) {
        return SP16_HAL_ERR_SYS;
    }
    if (sp.s.status.state == SNDRV_PCM_STATE_XRUN) {
        if (sp16_alsa_recover_xrun(s, NULL) != SP16_HAL_OK) {
            return SP16_HAL_ERR_SYS;
        }
        return SP16_HAL_OK;
    }

    const unsigned long hw_ptr = (unsigned long)sp.s.status.hw_ptr;
    const unsigned long appl_ptr = (unsigned long)sp.c.control.appl_ptr;
    const unsigned long avail = (hw_ptr >= appl_ptr)
                                    ? (hw_ptr - appl_ptr)
                                    : (s->boundary - appl_ptr + hw_ptr);
    if ((uint64_t)avail > max_lag_frames) {
        snd_pcm_uframes_t skip = (snd_pcm_uframes_t)((uint64_t)avail - max_lag_frames);
        if (sp16_hw_ioctl_retry(s->fd, SNDRV_PCM_IOCTL_FORWARD, &skip) < 0) {
            if (errno == EPIPE) {
                if (sp16_alsa_recover_xrun(s, NULL) != SP16_HAL_OK) {
                    return SP16_HAL_ERR_SYS;
                }
                return SP16_HAL_OK;
            }
            return SP16_HAL_ERR_SYS;
        }
        if (out_skipped_frames != NULL) {
            *out_skipped_frames = (uint32_t)skip;
        }
    }
    return SP16_HAL_OK;
#else
    (void)max_lag_periods;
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
    if (!alsa->streams_started) {
        const sp16_hal_status_t st = sp16_hw_alsa_start_streams(alsa);
        if (st != SP16_HAL_OK) {
            return st;
        }
    }
    return sp16_alsa_stream_write(&alsa->ak4458_0p, interleaved, frames, out_xruns);
#else
    (void)out_xruns;
    return SP16_HAL_ERR_UNSUPPORTED;
#endif
}

sp16_hal_status_t sp16_hw_alsa_write_ak4452_phones(
    sp16_hw_alsa_t *alsa,
    const int32_t *interleaved_s24,
    uint32_t frames,
    uint32_t *out_xruns)
{
    if (alsa == NULL || interleaved_s24 == NULL) {
        return SP16_HAL_ERR_INVALID_ARG;
    }
    if (frames == 0u) {
        return SP16_HAL_OK;
    }
#if defined(__linux__)
    if (!alsa->streams_started) {
        const sp16_hal_status_t st = sp16_hw_alsa_start_streams(alsa);
        if (st != SP16_HAL_OK) {
            return st;
        }
    }
    return sp16_alsa_stream_write(&alsa->ak4452_0p, interleaved_s24, frames, out_xruns);
#else
    (void)out_xruns;
    return SP16_HAL_ERR_UNSUPPORTED;
#endif
}

sp16_hal_status_t sp16_hw_alsa_read_ak4452_linein(
    sp16_hw_alsa_t *alsa,
    int32_t *interleaved_s24,
    uint32_t frames,
    uint32_t *out_xruns)
{
    if (alsa == NULL || interleaved_s24 == NULL) {
        return SP16_HAL_ERR_INVALID_ARG;
    }
    if (frames == 0u) {
        return SP16_HAL_OK;
    }
#if defined(__linux__)
    if (!alsa->streams_started) {
        const sp16_hal_status_t st = sp16_hw_alsa_start_streams(alsa);
        if (st != SP16_HAL_OK) {
            return st;
        }
    }
    return sp16_alsa_stream_read(&alsa->ak4452_0c, interleaved_s24, frames, out_xruns);
#else
    (void)out_xruns;
    return SP16_HAL_ERR_UNSUPPORTED;
#endif
}

sp16_hal_status_t sp16_hw_alsa_write_ak4452_p6_send(
    sp16_hw_alsa_t *alsa,
    const int32_t *interleaved_s24,
    uint32_t frames,
    uint32_t *out_xruns)
{
    if (alsa == NULL || interleaved_s24 == NULL) {
        return SP16_HAL_ERR_INVALID_ARG;
    }
    if (frames == 0u) {
        return SP16_HAL_OK;
    }
#if defined(__linux__)
    if (!alsa->streams_started) {
        const sp16_hal_status_t st = sp16_hw_alsa_start_streams(alsa);
        if (st != SP16_HAL_OK) {
            return st;
        }
    }
    return sp16_alsa_stream_write(&alsa->ak4452_1p, interleaved_s24, frames, out_xruns);
#else
    (void)out_xruns;
    return SP16_HAL_ERR_UNSUPPORTED;
#endif
}

sp16_hal_status_t sp16_hw_alsa_read_ak4452_p6_return(
    sp16_hw_alsa_t *alsa,
    int32_t *interleaved_s24,
    uint32_t frames,
    uint32_t *out_xruns)
{
    if (alsa == NULL || interleaved_s24 == NULL) {
        return SP16_HAL_ERR_INVALID_ARG;
    }
    if (frames == 0u) {
        return SP16_HAL_OK;
    }
#if defined(__linux__)
    if (!alsa->streams_started) {
        const sp16_hal_status_t st = sp16_hw_alsa_start_streams(alsa);
        if (st != SP16_HAL_OK) {
            return st;
        }
    }
    return sp16_alsa_stream_read(&alsa->ak4452_1c, interleaved_s24, frames, out_xruns);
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
    return alsa->ak4458_0p.fd;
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
    sp16_alsa_drop_and_close_stream(&alsa->ak4452_1c);
    sp16_alsa_drop_and_close_stream(&alsa->ak4452_1p);
    sp16_alsa_drop_and_close_stream(&alsa->ak4452_0c);
    sp16_alsa_drop_and_close_stream(&alsa->ak4452_0p);
    sp16_alsa_drop_and_close_stream(&alsa->ak4458_0p);
#endif
    alsa->rate_hz = 0u;
    alsa->period_frames = 0u;
    alsa->periods = 0u;
    alsa->streams_started = false;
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
 * 6. Real-Time SCHED_FIFO, Sleep, Thermal & USB Over-Current Telemetry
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
    memset(&rem, 0, sizeof(rem));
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
    if (rem.tv_sec > 0 || rem.tv_nsec > 0) {
        return SP16_HAL_ERR_TIMEOUT;
    }
    return SP16_HAL_OK;
#else
    return SP16_HAL_ERR_UNSUPPORTED;
#endif
}

sp16_hal_status_t sp16_hw_parse_thermal_millic_buf(
    const char *buf,
    size_t len,
    int32_t *out_millic)
{
    if (buf == NULL || out_millic == NULL || len == 0u) {
        return SP16_HAL_ERR_INVALID_ARG;
    }

    size_t i = 0u;
    while (i < len && (buf[i] == ' ' || buf[i] == '\t' || buf[i] == '\r' || buf[i] == '\n')) {
        ++i;
    }
    if (i >= len) {
        return SP16_HAL_ERR_INVALID_ARG;
    }

    bool neg = false;
    if (buf[i] == '-') {
        neg = true;
        ++i;
    } else if (buf[i] == '+') {
        ++i;
    }

    if (i >= len || buf[i] < '0' || buf[i] > '9') {
        return SP16_HAL_ERR_INVALID_ARG;
    }

    int64_t acc = 0;
    while (i < len && buf[i] >= '0' && buf[i] <= '9') {
        acc = acc * 10 + (int64_t)(buf[i] - '0');
        if (acc > 1000000) {
            return SP16_HAL_ERR_INVALID_ARG;
        }
        ++i;
    }

    while (i < len && (buf[i] == ' ' || buf[i] == '\t' || buf[i] == '\r' || buf[i] == '\n')) {
        ++i;
    }
    if (i < len) {
        return SP16_HAL_ERR_INVALID_ARG;
    }

    int64_t val = neg ? -acc : acc;
    /* Auto-scale whole degrees C (|val| < 1000) to millidegrees C. */
    if (val > -1000 && val < 1000) {
        val *= 1000;
    }
    if (val < (int64_t)SP16_HW_THERMAL_MIN_MILLIC ||
        val > (int64_t)SP16_HW_THERMAL_MAX_MILLIC) {
        return SP16_HAL_ERR_INVALID_ARG;
    }

    *out_millic = (int32_t)val;
    return SP16_HAL_OK;
}

sp16_hal_status_t sp16_hw_read_thermal_millic(
    const char *sysfs_path,
    int32_t *out_millic)
{
    if (out_millic == NULL) {
        return SP16_HAL_ERR_INVALID_ARG;
    }
    const char *eff_path =
        (sysfs_path != NULL && sysfs_path[0] != '\0') ? sysfs_path : SP16_HW_THERMAL_DEFAULT_PATH;
    if (sp16_hal_is_forbidden_device_path(eff_path)) {
        return SP16_HAL_ERR_FORBIDDEN_PATH;
    }

#if defined(__linux__)
    const int fd = open(eff_path, O_RDONLY | O_CLOEXEC | O_NOFOLLOW);
    if (fd < 0) {
        return SP16_HAL_ERR_SYS;
    }
    char buf[64];
    const ssize_t n = sp16_hw_read_bounded(fd, buf, sizeof(buf) - 1u);
    (void)close(fd);
    if (n <= 0) {
        return SP16_HAL_ERR_SYS;
    }
    return sp16_hw_parse_thermal_millic_buf(buf, (size_t)n, out_millic);
#else
    return SP16_HAL_ERR_UNSUPPORTED;
#endif
}

sp16_hal_status_t sp16_hw_read_usb_overcurrent(
    const char *gpiochip_path,
    uint32_t line,
    bool *out_fault)
{
    if (out_fault == NULL) {
        return SP16_HAL_ERR_INVALID_ARG;
    }
    const bool use_default_gpio = (gpiochip_path == NULL || gpiochip_path[0] == '\0');
    const char *req_chip = use_default_gpio ? SP16_HW_GPIO_USB_OC_CHIP : gpiochip_path;
    const uint32_t req_line = use_default_gpio ? SP16_HW_GPIO_USB_OC_LINE : line;

    if (sp16_hal_is_forbidden_device_path(req_chip) ||
        sp16_hw_gpio_chip_line_is_forbidden(req_chip, req_line)) {
        return SP16_HAL_ERR_FORBIDDEN_PATH;
    }

#if defined(__linux__)
    if (req_line >= GPIO_V2_LINES_MAX) {
        return SP16_HAL_ERR_INVALID_ARG;
    }

    char resolved_chip[SP16_HW_PATH_MAX];
    const char *eff_chip = req_chip;
    uint32_t eff_line = req_line;
    if (use_default_gpio) {
        uint32_t found_off = SP16_HW_GPIO_USB_OC_LINE;
        if (sp16_hw_gpio_find_line(
                "USBPWR_OC",
                SP16_HW_GPIO_LABEL_GPIO4,
                SP16_HW_GPIO_USB_OC_LINE,
                resolved_chip,
                sizeof(resolved_chip),
                &found_off) == SP16_HAL_OK) {
            eff_chip = resolved_chip;
            eff_line = found_off;
        }
    }

    if (sp16_hal_is_forbidden_device_path(eff_chip) ||
        sp16_hw_gpio_chip_line_is_forbidden(eff_chip, eff_line)) {
        return SP16_HAL_ERR_FORBIDDEN_PATH;
    }

    const int chip_fd = open(eff_chip, O_RDWR | O_CLOEXEC | O_NOFOLLOW);
    if (chip_fd < 0) {
        return SP16_HAL_ERR_SYS;
    }

    if (sp16_hw_chip_fd_line_is_forbidden(chip_fd, eff_line)) {
        (void)close(chip_fd);
        return SP16_HAL_ERR_FORBIDDEN_PATH;
    }

    struct gpio_v2_line_request req;
    memset(&req, 0, sizeof(req));
    req.offsets[0] = eff_line;
    req.num_lines = 1u;
    req.config.flags = GPIO_V2_LINE_FLAG_INPUT;
    memcpy(req.consumer, "sp16-usb-oc", 12u);

    const int line_rc = sp16_hw_ioctl_retry(chip_fd, GPIO_V2_GET_LINE_IOCTL, &req);
    (void)close(chip_fd);
    if (line_rc < 0 || req.fd < 0) {
        return SP16_HAL_ERR_SYS;
    }

    struct gpio_v2_line_values vals;
    memset(&vals, 0, sizeof(vals));
    vals.mask = 1ULL;
    const int get_rc = sp16_hw_ioctl_retry(req.fd, GPIO_V2_LINE_GET_VALUES_IOCTL, &vals);
    (void)close(req.fd);
    if (get_rc < 0) {
        return SP16_HAL_ERR_SYS;
    }

    /* IC502 TPS2557DRB USBPWR_OC (GPIO4_IO14 pin 110) is active-LOW fault (0 = over-current). */
    *out_fault = ((vals.bits & 1ULL) == 0ULL);
    return SP16_HAL_OK;
#else
    return SP16_HAL_ERR_UNSUPPORTED;
#endif
}

/* -------------------------------------------------------------------------
 * 7. Zero-Dependency Linux OS System Helpers (dlopen, statvfs, futex, sched)
 * ------------------------------------------------------------------------- */

void *sp16_sys_dlopen(const char *path, bool global_syms)
{
    if (path == NULL || path[0] == '\0') {
        return NULL;
    }
    if (sp16_hal_is_forbidden_device_path(path)) {
        return NULL;
    }
#if defined(__linux__)
    const int flags = RTLD_NOW | (global_syms ? RTLD_GLOBAL : RTLD_LOCAL);
    return dlopen(path, flags);
#else
    (void)global_syms;
    return NULL;
#endif
}

void *sp16_sys_dlsym(void *handle, const char *symbol)
{
    if (handle == NULL || symbol == NULL || symbol[0] == '\0') {
        return NULL;
    }
#if defined(__linux__)
    return dlsym(handle, symbol);
#else
    return NULL;
#endif
}

sp16_hal_status_t sp16_sys_dlclose(void *handle)
{
    if (handle == NULL) {
        return SP16_HAL_ERR_INVALID_ARG;
    }
#if defined(__linux__)
    return (dlclose(handle) == 0) ? SP16_HAL_OK : SP16_HAL_ERR_SYS;
#else
    return SP16_HAL_ERR_UNSUPPORTED;
#endif
}

sp16_hal_status_t sp16_sys_statvfs_bytes(
    const char *path,
    uint64_t *out_avail_bytes,
    uint64_t *out_total_bytes)
{
    if (path == NULL || path[0] == '\0' ||
        (out_avail_bytes == NULL && out_total_bytes == NULL)) {
        return SP16_HAL_ERR_INVALID_ARG;
    }
    if (sp16_hal_is_forbidden_device_path(path)) {
        return SP16_HAL_ERR_FORBIDDEN_PATH;
    }

#if defined(__linux__)
    struct statvfs st;
    memset(&st, 0, sizeof(st));
    if (statvfs(path, &st) != 0) {
        return SP16_HAL_ERR_SYS;
    }

    const uint64_t unit = (st.f_frsize > 0u) ? (uint64_t)st.f_frsize : (uint64_t)st.f_bsize;
    if (out_avail_bytes != NULL) {
        const uint64_t bavail = (uint64_t)st.f_bavail;
        if (unit > 0u && bavail > (UINT64_MAX / unit)) {
            *out_avail_bytes = UINT64_MAX;
        } else {
            *out_avail_bytes = bavail * unit;
        }
    }
    if (out_total_bytes != NULL) {
        const uint64_t blocks = (uint64_t)st.f_blocks;
        if (unit > 0u && blocks > (UINT64_MAX / unit)) {
            *out_total_bytes = UINT64_MAX;
        } else {
            *out_total_bytes = blocks * unit;
        }
    }
    return SP16_HAL_OK;
#else
    return SP16_HAL_ERR_UNSUPPORTED;
#endif
}

int32_t sp16_sys_futex_wait(
    const uint32_t *word,
    uint32_t expected,
    uint32_t timeout_us)
{
    if (word == NULL) {
        return (int32_t)SP16_HAL_ERR_INVALID_ARG;
    }
#if defined(__linux__)
    long rc = -1;
#if defined(SYS_futex_time64)
    struct {
        int64_t tv_sec;
        int64_t tv_nsec;
    } ts64;
    const void *ts64_ptr = NULL;
    if (timeout_us > 0u) {
        ts64.tv_sec = (int64_t)(timeout_us / 1000000u);
        ts64.tv_nsec = (int64_t)((timeout_us % 1000000u) * 1000u);
        ts64_ptr = &ts64;
    }
    rc = syscall(
        SYS_futex_time64,
        (uint32_t *)(uintptr_t)word,
        FUTEX_WAIT_PRIVATE,
        expected,
        ts64_ptr,
        NULL,
        0);
#if defined(SYS_futex)
    if (rc < 0 && errno == ENOSYS) {
        struct {
            long tv_sec;
            long tv_nsec;
        } ts32;
        const void *ts32_ptr = NULL;
        if (timeout_us > 0u) {
            ts32.tv_sec = (long)(timeout_us / 1000000u);
            ts32.tv_nsec = (long)((timeout_us % 1000000u) * 1000u);
            ts32_ptr = &ts32;
        }
        rc = syscall(
            SYS_futex,
            (uint32_t *)(uintptr_t)word,
            FUTEX_WAIT_PRIVATE,
            expected,
            ts32_ptr,
            NULL,
            0);
    }
#endif
#elif defined(SYS_futex)
    struct {
        long tv_sec;
        long tv_nsec;
    } ts;
    const void *ts_ptr = NULL;
    if (timeout_us > 0u) {
        ts.tv_sec = (long)(timeout_us / 1000000u);
        ts.tv_nsec = (long)((timeout_us % 1000000u) * 1000u);
        ts_ptr = &ts;
    }
    rc = syscall(
        SYS_futex,
        (uint32_t *)(uintptr_t)word,
        FUTEX_WAIT_PRIVATE,
        expected,
        ts_ptr,
        NULL,
        0);
#else
    (void)expected;
    (void)timeout_us;
    return (int32_t)SP16_HAL_ERR_UNSUPPORTED;
#endif
    if (rc == 0) {
        return SP16_FUTEX_WOKEN;
    }
    if (errno == EAGAIN) {
        return SP16_FUTEX_VALUE_CHANGED;
    }
    if (errno == ETIMEDOUT) {
        return SP16_FUTEX_TIMED_OUT;
    }
    if (errno == EINTR) {
        return SP16_FUTEX_WOKEN;
    }
    return (int32_t)SP16_HAL_ERR_SYS;
#else
    (void)expected;
    (void)timeout_us;
    return (int32_t)SP16_HAL_ERR_UNSUPPORTED;
#endif
}

int32_t sp16_sys_futex_wake(const uint32_t *word, uint32_t max_waiters)
{
    if (word == NULL) {
        return (int32_t)SP16_HAL_ERR_INVALID_ARG;
    }
    if (max_waiters == 0u) {
        return 0;
    }
#if defined(__linux__)
    const int capped = (max_waiters > (uint32_t)INT32_MAX) ? INT32_MAX : (int)max_waiters;
    long rc = -1;
#if defined(SYS_futex_time64)
    rc = syscall(
        SYS_futex_time64,
        (uint32_t *)(uintptr_t)word,
        FUTEX_WAKE_PRIVATE,
        capped,
        NULL,
        NULL,
        0);
#if defined(SYS_futex)
    if (rc < 0 && errno == ENOSYS) {
        rc = syscall(
            SYS_futex,
            (uint32_t *)(uintptr_t)word,
            FUTEX_WAKE_PRIVATE,
            capped,
            NULL,
            NULL,
            0);
    }
#endif
#elif defined(SYS_futex)
    rc = syscall(
        SYS_futex,
        (uint32_t *)(uintptr_t)word,
        FUTEX_WAKE_PRIVATE,
        capped,
        NULL,
        NULL,
        0);
#else
    (void)capped;
    return (int32_t)SP16_HAL_ERR_UNSUPPORTED;
#endif
    if (rc < 0) {
        return (int32_t)SP16_HAL_ERR_SYS;
    }
    return (int32_t)rc;
#else
    return (int32_t)SP16_HAL_ERR_UNSUPPORTED;
#endif
}

sp16_hal_status_t sp16_sys_sched_set_fifo(int32_t prio)
{
    return sp16_hw_rt_set_fifo(prio);
}

sp16_hal_status_t sp16_sys_sched_set_other(void)
{
#if defined(__linux__)
    struct sched_param sp;
    memset(&sp, 0, sizeof(sp));
    sp.sched_priority = 0;
    if (sched_setscheduler(0, SCHED_OTHER, &sp) != 0) {
        return SP16_HAL_ERR_SYS;
    }
    return SP16_HAL_OK;
#else
    return SP16_HAL_ERR_UNSUPPORTED;
#endif
}

static sp16_hal_status_t sp16_sys_validate_mountpoint(const char *mountpoint)
{
    if (mountpoint == NULL || mountpoint[0] != '/') {
        return SP16_HAL_ERR_INVALID_ARG;
    }
    const size_t len = strlen(mountpoint);
    if (len == 0u || len >= SP16_HW_PATH_MAX || strstr(mountpoint, "..") != NULL) {
        return SP16_HAL_ERR_INVALID_ARG;
    }
    if (sp16_hal_is_forbidden_device_path(mountpoint)) {
        return SP16_HAL_ERR_FORBIDDEN_PATH;
    }
    return SP16_HAL_OK;
}

sp16_hal_status_t sp16_sys_sync_all(void)
{
#if defined(__linux__)
    sync();
    return SP16_HAL_OK;
#else
    return SP16_HAL_ERR_UNSUPPORTED;
#endif
}

sp16_hal_status_t sp16_sys_remount_readonly(const char *mountpoint)
{
    const sp16_hal_status_t v = sp16_sys_validate_mountpoint(mountpoint);
    if (v != SP16_HAL_OK) {
        return v;
    }
#if defined(__linux__)
    if (mount(NULL, mountpoint, NULL, (unsigned long)(MS_REMOUNT | MS_RDONLY), NULL) != 0) {
        return SP16_HAL_ERR_SYS;
    }
    return SP16_HAL_OK;
#else
    return SP16_HAL_ERR_UNSUPPORTED;
#endif
}

sp16_hal_status_t sp16_sys_remount_readwrite(const char *mountpoint)
{
    const sp16_hal_status_t v = sp16_sys_validate_mountpoint(mountpoint);
    if (v != SP16_HAL_OK) {
        return v;
    }
#if defined(__linux__)
    if (mount(NULL, mountpoint, NULL, (unsigned long)MS_REMOUNT, NULL) != 0) {
        return SP16_HAL_ERR_SYS;
    }
    return SP16_HAL_OK;
#else
    return SP16_HAL_ERR_UNSUPPORTED;
#endif
}

sp16_hal_status_t sp16_sys_umount_clean(const char *mountpoint)
{
    const sp16_hal_status_t v = sp16_sys_validate_mountpoint(mountpoint);
    if (v != SP16_HAL_OK) {
        return v;
    }
#if defined(__linux__)
    /* Clean umount ONLY (flags == 0); lazy detach is strictly prohibited on FAT32/eMMC. */
    if (umount2(mountpoint, 0) != 0) {
        return SP16_HAL_ERR_SYS;
    }
    return SP16_HAL_OK;
#else
    return SP16_HAL_ERR_UNSUPPORTED;
#endif
}

sp16_hal_status_t sp16_sys_usb_gadget_set_lun(
    const char *lun_file,
    const char *backing_partition)
{
    if (lun_file == NULL || lun_file[0] != '/' || backing_partition == NULL) {
        return SP16_HAL_ERR_INVALID_ARG;
    }
    const size_t lun_len = strlen(lun_file);
    if (lun_len == 0u || lun_len >= SP16_HW_PATH_MAX || strstr(lun_file, "..") != NULL) {
        return SP16_HAL_ERR_INVALID_ARG;
    }
    if (sp16_hal_is_forbidden_device_path(lun_file)) {
        return SP16_HAL_ERR_FORBIDDEN_PATH;
    }
    /* Strictly validate backing partition (empty "" = unbind, else partition-only /dev/mmcblkNpM or /dev/sdXN). */
    if (!sp16_hal_is_valid_usb_lun_backing(backing_partition)) {
        return SP16_HAL_ERR_FORBIDDEN_PATH;
    }

#if defined(__linux__)
    const int fd = open(lun_file, O_WRONLY | O_TRUNC | O_NOFOLLOW | O_CLOEXEC);
    if (fd < 0) {
        return SP16_HAL_ERR_SYS;
    }

    char payload[80];
    const size_t blen = strlen(backing_partition);
    if (blen + 1u > sizeof(payload)) {
        (void)close(fd);
        return SP16_HAL_ERR_INVALID_ARG;
    }
    if (blen > 0u) {
        memcpy(payload, backing_partition, blen);
    }
    payload[blen] = '\n';

    const bool ok = sp16_hw_write_all(fd, payload, blen + 1u);
    const int close_rc = close(fd);
    if (!ok || close_rc != 0) {
        return SP16_HAL_ERR_SYS;
    }
    return SP16_HAL_OK;
#else
    return SP16_HAL_ERR_UNSUPPORTED;
#endif
}

int sp16_hal_release_boot_display_hold(void)
{
#if defined(__linux__)
    const char *path = "/sys/module/imx_ipu_v3/parameters/boot_display_hold_ms";
    int fd = open(path, O_WRONLY | O_CLOEXEC | O_NOFOLLOW);
    if (fd < 0) {
        if (errno == ENOENT) {
            return 0;
        }
        return SP16_HAL_ERR_SYS;
    }
    ssize_t written = write(fd, "0\n", 2);
    close(fd);
    if (written != 2) {
        return SP16_HAL_ERR_SYS;
    }
    return 0;
#else
    return 0;
#endif
}

static bool sp16_pu_path_is_safe(const char *path)
{
    if (path == NULL || path[0] == '\0') {
        return false;
    }
    if (strstr(path, "..") != NULL) {
        return false;
    }
    if (sp16_hal_path_is_forbidden(path)) {
        return false;
    }
    if (strncmp(path, "/sys/kernel/debug/pioneer_", 26) == 0) {
        return true;
    }
    if (strncmp(path, "/tmp/", 5) == 0) {
        return true;
    }
    return false;
}

static uint64_t sp16_parse_u64_dec(const char *s)
{
    uint64_t v = 0u;
    if (s == NULL) {
        return 0u;
    }
    while (*s == ' ' || *s == '\t') {
        ++s;
    }
    while (*s >= '0' && *s <= '9') {
        uint64_t d = (uint64_t)(*s - '0');
        if (v > (UINT64_MAX - d) / 10u) {
            return UINT64_MAX;
        }
        v = (v * 10u) + d;
        ++s;
    }
    return v;
}

int sp16_hal_read_pu_stats(const char *path_override, sp16_pu_stats_t *out)
{
    const char *path = (path_override != NULL && path_override[0] != '\0')
        ? path_override
        : "/sys/kernel/debug/pioneer_PU_stats";
    char buf[512];
    ssize_t n;
    int fd;

    if (out == NULL) {
        return (int)SP16_HAL_ERR_INVALID_ARG;
    }
    memset(out, 0, sizeof(*out));
    out->available = false;

    if (!sp16_pu_path_is_safe(path)) {
        return (int)SP16_HAL_ERR_FORBIDDEN_PATH;
    }

#if !defined(__linux__)
    (void)fd;
    (void)n;
    (void)buf;
    return (int)SP16_HAL_ERR_UNSUPPORTED;
#else
    fd = open(path, O_RDONLY | O_CLOEXEC | O_NOFOLLOW);
    if (fd < 0) {
        return (int)SP16_HAL_ERR_SYS;
    }
    n = sp16_hw_read_bounded(fd, buf, sizeof(buf) - 1u);
    (void)close(fd);
    if (n < 0) {
        return (int)SP16_HAL_ERR_SYS;
    }
    buf[(size_t)n] = '\0';

    {
        const char *p;
        bool parsed_any = false;
        p = strstr(buf, "on_count");
        if (p != NULL) {
            p = strchr(p, ':');
            if (p != NULL) {
                out->on_count = sp16_parse_u64_dec(p + 1);
                parsed_any = true;
            }
        }
        p = strstr(buf, "off_count");
        if (p != NULL) {
            p = strchr(p, ':');
            if (p != NULL) {
                out->off_count = sp16_parse_u64_dec(p + 1);
                parsed_any = true;
            }
        }
        p = strstr(buf, "pdn_timeouts");
        if (p != NULL) {
            p = strchr(p, ':');
            if (p != NULL) {
                out->pdn_timeouts = sp16_parse_u64_dec(p + 1);
                parsed_any = true;
            }
        }
        p = strstr(buf, "is_on");
        if (p != NULL) {
            p = strchr(p, ':');
            if (p != NULL) {
                const char *v = p + 1;
                while (*v == ' ' || *v == '\t') ++v;
                out->is_on = (*v == '1' || *v == 'y' || *v == 'Y' || *v == 't' || *v == 'T');
                parsed_any = true;
            }
        }
        out->available = parsed_any;
    }
    return (int)SP16_HAL_OK;
#endif
}

int sp16_hal_color_preset_ctm_matrix(sp16_color_preset_t preset, int64_t out_ctm_3x3[9])
{
    /* S31.32 fixed-point: 1.0 == (1LL << 32). */
    static const int64_t ONE = (int64_t)1 << 32;
    static const int64_t ZERO = 0;
    static const int64_t mats[5][9] = {
        /* NORMAL */
        { (int64_t)1 << 32, 0, 0,  0, (int64_t)1 << 32, 0,  0, 0, (int64_t)1 << 32 },
        /* DIM (0.75) */
        { (int64_t)3221225472LL, 0, 0,  0, (int64_t)3221225472LL, 0,  0, 0, (int64_t)3221225472LL },
        /* WARM (r=1.0,g=0.92,b=0.82 approx) */
        { (int64_t)4294967296LL, 0, 0,  0, (int64_t)3951369912LL, 0,  0, 0, (int64_t)3521873182LL },
        /* NIGHT (0.55, red-biased) */
        { (int64_t)2791728742LL, 0, 0,  0, (int64_t)2147483648LL, 0,  0, 0, (int64_t)1717986918LL },
        /* GREY (luma Rec.709) */
        { (int64_t)915131444LL, (int64_t)3055741132LL, (int64_t)326417514LL,
          (int64_t)915131444LL, (int64_t)3055741132LL, (int64_t)326417514LL,
          (int64_t)915131444LL, (int64_t)3055741132LL, (int64_t)326417514LL }
    };
    int idx;
    size_t i;

    if (out_ctm_3x3 == NULL) {
        return (int)SP16_HAL_ERR_INVALID_ARG;
    }
    idx = (int)preset;
    if (idx < 0 || idx > 4) {
        return (int)SP16_HAL_ERR_INVALID_ARG;
    }
    for (i = 0u; i < 9u; ++i) {
        out_ctm_3x3[i] = mats[idx][i];
    }
    (void)ONE;
    (void)ZERO;
    return (int)SP16_HAL_OK;
}
