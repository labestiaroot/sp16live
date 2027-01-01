/*
 * SP16:LIVE v3 — Mainline Linux 6.12 HAL Safety Foundation (Pure C11)
 * License: AGPL-3.0-only
 */

#if defined(__linux__)
#ifndef _GNU_SOURCE
#define _GNU_SOURCE
#endif
#endif

#include "sp16_hal_612.h"

#include <stdatomic.h>
#include <string.h>

#if defined(__linux__)
#include <errno.h>
#include <fcntl.h>
#include <linux/gpio.h>
#include <sched.h>
#include <signal.h>
#include <stdio.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>
#endif

#define SP16_PATH_MAX_BYTES (511u)
#define SP16_PATH_MAX_SEGS (32u)
#define SP16_NEXT_TARGET_MAX_LEN (32u)
#define SP16_CRASH_ALTSTACK_BYTES (65536u)
#define SP16_CRASH_ALTSTACK_MIN_BYTES (16384u)
#define SP16_DEFAULT_CRASH_LOG_PATH "/run/sp16-crash.log"

/* Linux kernel ABI-stable ioctl numbers (identical on x86_64 and ARMv7). */
#define SP16_SPI_IOC_MESSAGE_1 (0x40206B00UL)
#define SP16_DRM_IOCTL_DROP_MASTER (0x0000641FUL)

typedef struct sp16_spi_ioc_transfer {
    uint64_t tx_buf;
    uint64_t rx_buf;
    uint32_t len;
    uint32_t speed_hz;
    uint16_t delay_usecs;
    uint8_t bits_per_word;
    uint8_t cs_change;
    uint8_t tx_nbits;
    uint8_t rx_nbits;
    uint8_t word_delay_usecs;
    uint8_t pad;
} sp16_spi_ioc_transfer_t;

_Static_assert(sizeof(sp16_spi_ioc_transfer_t) == 32u,
               "sp16_spi_ioc_transfer_t must match 32-byte Linux spi_ioc_transfer ABI");

typedef struct sp16_path_seg {
    const char *ptr;
    size_t len;
} sp16_path_seg_t;

static const uint8_t SP16_BACKLIGHT_PWM_STEPS[5] = {
    0x13u, 0x2cu, 0x5bu, 0x9eu, 0xf8u
};

/*
 * 33-knot calibrated exponential curve for DAC7811 (4 * 819^(k/32), k = 0..32).
 * Pure integer interpolation over raw_pot_10bit in [56..1023] requires zero -lm.
 */
static const uint16_t SP16_DAC7811_LUT_KNOTS[33] = {
    4u, 5u, 6u, 8u, 9u, 11u, 14u, 17u,
    21u, 26u, 33u, 40u, 49u, 61u, 75u, 93u,
    114u, 141u, 174u, 215u, 265u, 327u, 403u, 497u,
    612u, 755u, 931u, 1149u, 1416u, 1747u, 2154u, 2656u,
    3276u
};

static const char *const SP16_ALSA_TEARDOWN_ORDER[SP16_HAL_ALSA_STREAM_COUNT] = {
    "hw:ak4452audio,1c",
    "hw:ak4452audio,1p",
    "hw:ak4452audio,0c",
    "hw:ak4452audio,0p",
    "hw:ak4458audio,0p"
};

#if defined(__linux__)
static volatile sig_atomic_t g_crash_panel_spi_fd = -1;
static volatile sig_atomic_t g_crash_panel_xready2_fd = -1;
static volatile sig_atomic_t g_crash_drm_card_fd = -1;
static volatile sig_atomic_t g_crash_phase = 0;
static volatile sig_atomic_t g_shutdown_state = 0;
static atomic_flag g_crash_entered = ATOMIC_FLAG_INIT;
static uint8_t g_crash_hard_mute_frame[SP16_HAL_PANEL_FRAME_BYTES];
static unsigned char g_crash_altstack[SP16_CRASH_ALTSTACK_BYTES];
static char g_crash_log_path[SP16_PATH_MAX_BYTES + 1u] = SP16_DEFAULT_CRASH_LOG_PATH;
#endif

static bool sp16_seg_eq(sp16_path_seg_t seg, const char *lit)
{
    const size_t lit_len = strlen(lit);
    return (seg.len == lit_len) && (memcmp(seg.ptr, lit, lit_len) == 0);
}

static bool sp16_seg_starts_with(sp16_path_seg_t seg, const char *prefix)
{
    const size_t prefix_len = strlen(prefix);
    return (seg.len >= prefix_len) && (memcmp(seg.ptr, prefix, prefix_len) == 0);
}

static bool sp16_seg_ends_with(sp16_path_seg_t seg, const char *suffix)
{
    const size_t suffix_len = strlen(suffix);
    return (seg.len >= suffix_len) &&
           (memcmp(seg.ptr + (seg.len - suffix_len), suffix, suffix_len) == 0);
}

static bool sp16_seg_is_emmc_special_part(sp16_path_seg_t seg)
{
    return sp16_seg_ends_with(seg, "boot0") ||
           sp16_seg_ends_with(seg, "boot1") ||
           sp16_seg_ends_with(seg, "rpmb");
}

static bool sp16_seg_is_raw_scsi_disk(sp16_path_seg_t node)
{
    if (node.len != 3u && node.len != 4u) {
        return false;
    }
    if (!sp16_seg_starts_with(node, "sd")) {
        return false;
    }
    for (size_t i = 2u; i < node.len; ++i) {
        const char ch = node.ptr[i];
        if (ch < 'a' || ch > 'z') {
            return false;
        }
    }
    return true;
}

static bool sp16_seg_is_forbidden_dev_node(sp16_path_seg_t node)
{
    return sp16_seg_starts_with(node, "mtd") ||
           sp16_seg_starts_with(node, "ubi") ||
           sp16_seg_starts_with(node, "mmcblk0") ||
           sp16_seg_is_emmc_special_part(node) ||
           sp16_seg_eq(node, "subucom_spi0.0") ||
           sp16_seg_eq(node, "ttymxc1") ||
           sp16_seg_starts_with(node, "watchdog") ||
           sp16_seg_eq(node, "mem") ||
           sp16_seg_eq(node, "kmem") ||
           sp16_seg_eq(node, "port") ||
           sp16_seg_eq(node, "gpiodrv") ||
           sp16_seg_is_raw_scsi_disk(node);
}

static char sp16_ascii_upper(char ch)
{
    if (ch >= 'a' && ch <= 'z') {
        return (char)(ch - ('a' - 'A'));
    }
    return ch;
}

static bool sp16_str_eq_ascii_ci(const char *a, const char *b)
{
    if (a == NULL || b == NULL) {
        return false;
    }
    while (*a != '\0' && *b != '\0') {
        if (sp16_ascii_upper(*a) != sp16_ascii_upper(*b)) {
            return false;
        }
        ++a;
        ++b;
    }
    return (*a == '\0' && *b == '\0');
}

static bool sp16_is_finite_f32(float x)
{
    uint32_t bits = 0u;
    memcpy(&bits, &x, sizeof(bits));
    return (bits & 0x7F800000u) != 0x7F800000u;
}

static float sp16_clamp_dac_f32(float v)
{
    if (!sp16_is_finite_f32(v) || v <= (float)SP16_HAL_DAC7811_MIN) {
        return (float)SP16_HAL_DAC7811_MIN;
    }
    if (v >= (float)SP16_HAL_DAC7811_MAX) {
        return (float)SP16_HAL_DAC7811_MAX;
    }
    return v;
}

bool sp16_hal_path_is_forbidden(const char *path);

bool sp16_hal_is_forbidden_device_path(const char *path)
{
    if (path == NULL || path[0] == '\0') {
        return true;
    }

    if (sp16_hal_path_is_forbidden(path)) {
        return true;
    }

    const size_t total_len = strlen(path);
    if (total_len > SP16_PATH_MAX_BYTES) {
        return true;
    }

    sp16_path_seg_t segs[SP16_PATH_MAX_SEGS];
    size_t count = 0u;
    size_t i = 0u;

    while (i < total_len) {
        while (i < total_len && path[i] == '/') {
            ++i;
        }
        if (i >= total_len) {
            break;
        }
        const size_t start = i;
        while (i < total_len && path[i] != '/') {
            ++i;
        }
        const size_t seg_len = i - start;

        if (seg_len == 1u && path[start] == '.') {
            continue;
        }
        if (seg_len == 2u && path[start] == '.' && path[start + 1u] == '.') {
            if (count > 0u) {
                --count;
            }
            continue;
        }
        if (count >= SP16_PATH_MAX_SEGS) {
            return true;
        }
        segs[count].ptr = path + start;
        segs[count].len = seg_len;
        ++count;
    }

    if (count == 0u) {
        return false;
    }

    /* Check forbidden device nodes under dev/ */
    if (count >= 2u && sp16_seg_eq(segs[0], "dev")) {
        if (sp16_seg_is_forbidden_dev_node(segs[1])) {
            return true;
        }
    }

    /* Check unsafe legacy backlight sysfs hierarchy (INV-MS-BL) */
    if (count >= 4u &&
        sp16_seg_eq(segs[0], "sys") &&
        sp16_seg_eq(segs[1], "class") &&
        sp16_seg_eq(segs[2], "backlight") &&
        sp16_seg_starts_with(segs[3], "backlight")) {
        return true;
    }

    /* Check raw block sysfs entries targeting internal eMMC / boot / rpmb */
    if (count >= 3u &&
        sp16_seg_eq(segs[0], "sys") &&
        sp16_seg_eq(segs[1], "block") &&
        (sp16_seg_starts_with(segs[2], "mmcblk0") || sp16_seg_is_emmc_special_part(segs[2]))) {
        return true;
    }

    /* Fail-closed on relative paths naming forbidden device/partition nodes */
    if (path[0] != '/' && count >= 1u &&
        sp16_seg_is_forbidden_dev_node(segs[count - 1u])) {
        return true;
    }

    return false;
}

uint8_t sp16_hal_clamp_led_rgb(int32_t level)
{
    if (level <= 0) {
        return 0u;
    }
    if (level >= (int32_t)SP16_HAL_LED_RGB_MAX) {
        return (uint8_t)SP16_HAL_LED_RGB_MAX;
    }
    return (uint8_t)level;
}

uint8_t sp16_hal_clamp_dimmer(int32_t level)
{
    if (level <= (int32_t)SP16_HAL_DIMMER_MIN) {
        return (uint8_t)SP16_HAL_DIMMER_MIN;
    }
    if (level >= (int32_t)SP16_HAL_DIMMER_MAX) {
        return (uint8_t)SP16_HAL_DIMMER_MAX;
    }
    return (uint8_t)level;
}

uint8_t sp16_hal_backlight_step_to_pwm(uint8_t step)
{
    if (step <= (uint8_t)SP16_HAL_BACKLIGHT_STEP_MIN) {
        return SP16_BACKLIGHT_PWM_STEPS[0];
    }
    if (step >= (uint8_t)SP16_HAL_BACKLIGHT_STEP_MAX) {
        return SP16_BACKLIGHT_PWM_STEPS[4];
    }
    return SP16_BACKLIGHT_PWM_STEPS[step - 1u];
}

uint8_t sp16_hal_backlight_step_to_sysfs_value(uint8_t step, uint32_t max_brightness)
{
    uint8_t clamped_step = step;
    if (clamped_step < (uint8_t)SP16_HAL_BACKLIGHT_STEP_MIN) {
        clamped_step = (uint8_t)SP16_HAL_BACKLIGHT_STEP_MIN;
    } else if (clamped_step > (uint8_t)SP16_HAL_BACKLIGHT_STEP_MAX) {
        clamped_step = (uint8_t)SP16_HAL_BACKLIGHT_STEP_MAX;
    }

    if (max_brightness == 0u) {
        return 0u;
    }
    if (max_brightness == (uint32_t)SP16_HAL_BACKLIGHT_STEP_MAX) {
        return clamped_step;
    }

    const uint8_t pwm = sp16_hal_backlight_step_to_pwm(clamped_step);
    if (max_brightness >= 248u) {
        return pwm;
    }

    uint32_t scaled = ((uint32_t)pwm * max_brightness) / 255u;
    if (scaled < 1u) {
        scaled = 1u;
    }
    if (scaled > max_brightness) {
        scaled = max_brightness;
    }
    return (uint8_t)scaled;
}

static bool sp16_str_eq_ascii_ci_pair(const char *s, const char *prefix, const char *suffix)
{
    if (s == NULL || prefix == NULL || suffix == NULL) {
        return false;
    }
    while (*prefix != '\0') {
        if (*s == '\0' || sp16_ascii_upper(*s) != sp16_ascii_upper(*prefix)) {
            return false;
        }
        ++s;
        ++prefix;
    }
    return sp16_str_eq_ascii_ci(s, suffix);
}

bool sp16_hal_path_is_forbidden(const char *path)
{
    if (path == NULL) {
        return false;
    }

    const size_t raw_len = strlen(path);
    if (raw_len > SP16_PATH_MAX_BYTES) {
        return true;
    }

    char norm[SP16_PATH_MAX_BYTES + 1u];
    size_t out = 0u;
    size_t pos = 0u;
    while (pos < raw_len) {
        if (path[pos] == '/') {
            if (out == 0u || norm[out - 1u] != '/') {
                norm[out++] = '/';
            }
            ++pos;
            continue;
        }
        const size_t start = pos;
        while (pos < raw_len && path[pos] != '/') {
            ++pos;
        }
        const size_t seg_len = pos - start;
        if (seg_len == 1u && path[start] == '.') {
            continue;
        }
        if (out + seg_len > SP16_PATH_MAX_BYTES) {
            return true;
        }
        memcpy(norm + out, path + start, seg_len);
        out += seg_len;
    }
    norm[out] = '\0';

    const char *np = norm;
    const size_t plen = out;

    /* FAT32 8.3 short filename for "PIONEER" directory. */
    static const char *needle_sfn = "PIONE~1";
    size_t slen = 0u;
    while (needle_sfn[slen] != '\0') {
        ++slen;
    }
    for (size_t i = 0u; plen >= slen && i + slen <= plen; ++i) {
        bool match = true;
        for (size_t j = 0u; j < slen; ++j) {
            char pc = np[i + j];
            char nc = needle_sfn[j];
            if (pc >= 'a' && pc <= 'z') {
                pc = (char)(pc - ('a' - 'A'));
            }
            if (nc >= 'a' && nc <= 'z') {
                nc = (char)(nc - ('a' - 'A'));
            }
            if (pc != nc) {
                match = false;
                break;
            }
        }
        if (match) {
            return true;
        }
    }

    /* Reject /mnt/emmc paths containing ".." traversal components. */
    if (strstr(np, "/mnt/emmc") != NULL && strstr(np, "..") != NULL) {
        return true;
    }

    static const char *needle = "PIONEER DJ SAMPLER";
    size_t nlen = 0u;
    while (needle[nlen] != '\0') {
        ++nlen;
    }
    if (plen < nlen) {
        return false;
    }
    for (size_t i = 0u; i + nlen <= plen; ++i) {
        bool match = true;
        for (size_t j = 0u; j < nlen; ++j) {
            char pc = np[i + j];
            char nc = needle[j];
            if (pc >= 'a' && pc <= 'z') {
                pc = (char)(pc - ('a' - 'A'));
            }
            if (nc >= 'a' && nc <= 'z') {
                nc = (char)(nc - ('a' - 'A'));
            }
            if (pc != nc) {
                match = false;
                break;
            }
        }
        if (match) {
            return true;
        }
    }
    return false;
}

bool sp16_hal_is_valid_backlight_path(const char *path)
{
    if (path == NULL || path[0] != '/') {
        return false;
    }

    const size_t total_len = strlen(path);
    if (total_len > SP16_PATH_MAX_BYTES || strstr(path, "..") != NULL) {
        return false;
    }

    if (sp16_hal_is_forbidden_device_path(path)) {
        return false;
    }

    sp16_path_seg_t segs[5];
    size_t count = 0u;
    size_t i = 0u;

    while (i < total_len) {
        if (path[i] != '/') {
            return false;
        }
        ++i;
        if (i >= total_len || path[i] == '/') {
            return false;
        }
        const size_t start = i;
        while (i < total_len && path[i] != '/') {
            ++i;
        }
        if (count >= 5u) {
            return false;
        }
        segs[count].ptr = path + start;
        segs[count].len = i - start;
        ++count;
    }

    if (count != 5u) {
        return false;
    }

    if (!sp16_seg_eq(segs[0], "sys") ||
        !sp16_seg_eq(segs[1], "class") ||
        !sp16_seg_eq(segs[2], "backlight") ||
        !sp16_seg_starts_with(segs[3], "pwm-backlight") ||
        !sp16_seg_eq(segs[4], "brightness")) {
        return false;
    }

    const size_t dev_prefix_len = strlen("pwm-backlight");
    for (size_t k = dev_prefix_len; k < segs[3].len; ++k) {
        const char ch = segs[3].ptr[k];
        const bool ok_char =
            (ch >= 'a' && ch <= 'z') ||
            (ch >= 'A' && ch <= 'Z') ||
            (ch >= '0' && ch <= '9') ||
            ch == '.' || ch == '_' || ch == '-';
        if (!ok_char) {
            return false;
        }
    }

    return true;
}

bool sp16_hal_gpio_line_is_forbidden(const char *line_name, int32_t pin_num)
{
    if (pin_num == 93) {
        return true;
    }
    if (line_name != NULL &&
        (sp16_str_eq_ascii_ci_pair(line_name, "GPIO3_", "IO29") ||
         sp16_str_eq_ascii_ci_pair(line_name, "SABRESD_", "POWER_OFF"))) {
        return true;
    }
    return false;
}

bool sp16_hal_gpio_sel_dsf_thru_allowed_value(uint8_t val)
{
    return val == 0u;
}

uint16_t sp16_hal_dac7811_encode_be(int32_t code, uint8_t out_be[2])
{
    uint16_t clamped = 0u;
    if (code <= (int32_t)SP16_HAL_DAC7811_MIN) {
        clamped = (uint16_t)SP16_HAL_DAC7811_MIN;
    } else if (code >= (int32_t)SP16_HAL_DAC7811_MAX) {
        clamped = (uint16_t)SP16_HAL_DAC7811_MAX;
    } else {
        clamped = (uint16_t)code;
    }

    const uint16_t wire = (uint16_t)(SP16_HAL_DAC7811_CTRL_LOAD | clamped);
    if (out_be != NULL) {
        out_be[0] = (uint8_t)((wire >> 8) & 0xFFu);
        out_be[1] = (uint8_t)(wire & 0xFFu);
    }
    return wire;
}

uint16_t sp16_hal_dac7811_lut_code(uint16_t raw_pot_10bit)
{
    if (raw_pot_10bit <= 56u) {
        return (uint16_t)SP16_HAL_DAC7811_MIN;
    }
    if (raw_pot_10bit >= 1023u) {
        return (uint16_t)SP16_HAL_DAC7811_MAX;
    }

    const uint32_t x = (uint32_t)(raw_pot_10bit - 56u);
    const uint32_t scaled = x * 32u;
    const uint32_t idx = scaled / 967u;
    const uint32_t rem = scaled % 967u;
    if (idx >= 32u) {
        return (uint16_t)SP16_HAL_DAC7811_MAX;
    }

    const uint32_t k0 = (uint32_t)SP16_DAC7811_LUT_KNOTS[idx];
    const uint32_t k1 = (uint32_t)SP16_DAC7811_LUT_KNOTS[idx + 1u];
    const uint32_t val = k0 + ((k1 - k0) * rem + 483u) / 967u;

    if (val <= SP16_HAL_DAC7811_MIN) {
        return (uint16_t)SP16_HAL_DAC7811_MIN;
    }
    if (val >= SP16_HAL_DAC7811_MAX) {
        return (uint16_t)SP16_HAL_DAC7811_MAX;
    }
    return (uint16_t)val;
}

float sp16_hal_dac7811_slew_step(float current, float target, float dt_ms, float slew_ms)
{
    const float cur = sp16_clamp_dac_f32(current);
    const float tgt = sp16_is_finite_f32(target) ? sp16_clamp_dac_f32(target) : cur;

    if (!sp16_is_finite_f32(dt_ms) || dt_ms <= 0.0f) {
        return cur;
    }

    float eff_slew = slew_ms;
    if (!sp16_is_finite_f32(eff_slew) || eff_slew < SP16_HAL_DAC7811_SLEW_MIN_MS) {
        eff_slew = SP16_HAL_DAC7811_SLEW_MIN_MS;
    }

    float alpha = dt_ms / eff_slew;
    if (!sp16_is_finite_f32(alpha) || alpha <= 0.0f) {
        return cur;
    }
    if (alpha > 1.0f) {
        alpha = 1.0f;
    }

    const float next = cur + alpha * (tgt - cur);
    return sp16_clamp_dac_f32(next);
}

uint32_t sp16_hal_ad7147_encode_write(uint16_t addr, uint16_t data)
{
    const uint32_t cmd = 0xE000u | ((uint32_t)addr & 0x03FFu);
    return (cmd << 16) | (uint32_t)data;
}

uint32_t sp16_hal_ad7147_encode_read(uint16_t addr)
{
    const uint32_t cmd = 0xE400u | ((uint32_t)addr & 0x03FFu);
    return cmd << 16;
}

bool sp16_hal_ad7147_is_forbidden_ioctl(uint32_t req)
{
    const uint32_t forbidden_reset = (0x40017000u | 0x6u);
    return req == forbidden_reset;
}

uint8_t sp16_hal_ad7147_decode_pos(uint8_t b0, uint8_t b1, bool *out_contact)
{
    if (out_contact != NULL) {
        *out_contact = (((b1 >> 7) & 1u) != 0u);
    }
    return (uint8_t)((0x7Fu - (uint32_t)b0) & 0x7Fu);
}

bool sp16_hal_ad7147_is_valid_devid(uint16_t devid)
{
    return (devid & 0xFFF0u) == 0x1470u;
}

sp16_hal_status_t sp16_hal_ad7147_compute_centroid(
    uint16_t high_int,
    const uint16_t cdc_results[12],
    const uint16_t ambient[12],
    uint8_t *out_pos,
    bool *out_contact)
{
    if (cdc_results == NULL || ambient == NULL || out_pos == NULL || out_contact == NULL) {
        return SP16_HAL_ERR_INVALID_ARG;
    }

    /*
     * AD7147 STAGE_HIGH_LIMIT_INT (0x0009) bits 15:12 are reserved and always 0.
     * Non-zero upper nibble (e.g. 0xFFFF floating MISO) indicates a bus/power fault.
     */
    if ((high_int & 0xF000u) != 0u) {
        *out_pos = 0u;
        *out_contact = false;
        return SP16_HAL_ERR_SYS;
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

    for (uint32_t s = 0u; s <= max_stage && s < 12u; ++s) {
        if ((touched_mask & (uint16_t)(1u << s)) == 0u) {
            continue;
        }
        const uint32_t delta =
            (cdc_results[s] > ambient[s]) ? (uint32_t)(cdc_results[s] - ambient[s]) : 0u;
        weighted_sum += (uint64_t)s * (uint64_t)delta;
        weight_total += (uint64_t)delta;
        bit_sum += s;
        bit_count += 1u;
    }

    uint32_t pos = 0u;
    if (weight_total > 0u) {
        const uint64_t denom = weight_total * (uint64_t)max_stage;
        pos = (uint32_t)((weighted_sum * 127u + (denom / 2u)) / denom);
    } else if (bit_count > 0u) {
        const uint32_t denom = bit_count * max_stage;
        pos = (bit_sum * 127u + (denom / 2u)) / denom;
    }
    if (pos > 127u) {
        pos = 127u;
    }

    *out_pos = (uint8_t)pos;
    *out_contact = true;
    return SP16_HAL_OK;
}

static bool sp16_parse_part_1_to_15(const char *s, size_t len)
{
    if (s == NULL || len == 0u || len > 2u) {
        return false;
    }
    uint32_t val = 0u;
    for (size_t i = 0u; i < len; ++i) {
        if (s[i] < '0' || s[i] > '9') {
            return false;
        }
        val = val * 10u + (uint32_t)(s[i] - '0');
    }
    return (val >= 1u && val <= 15u);
}

bool sp16_hal_is_valid_usb_lun_backing(const char *backing_partition)
{
    if (backing_partition == NULL) {
        return false;
    }
    /* Empty string explicitly unbinds/ejects the USB Mass Storage LUN. */
    if (backing_partition[0] == '\0') {
        return true;
    }

    const size_t total_len = strlen(backing_partition);
    if (total_len > 64u || strstr(backing_partition, "..") != NULL ||
        strstr(backing_partition, "//") != NULL) {
        return false;
    }
    for (size_t i = 0u; i < total_len; ++i) {
        const unsigned char c = (unsigned char)backing_partition[i];
        if (c <= 0x20u || c >= 0x7Fu || c == '\\') {
            return false;
        }
    }

    static const char dev_prefix[] = "/dev/";
    const size_t dev_prefix_len = sizeof(dev_prefix) - 1u;
    if (total_len <= dev_prefix_len || memcmp(backing_partition, dev_prefix, dev_prefix_len) != 0) {
        return false;
    }

    const char *name = backing_partition + dev_prefix_len;
    const size_t name_len = total_len - dev_prefix_len;
    if (name_len == 0u || strchr(name, '/') != NULL) {
        return false;
    }

    /* Case 1: /dev/mmcblk<digits>p<1..=15> (strictly rejects raw /dev/mmcblk0, boot0/1, rpmb). */
    static const char mmc_prefix[] = "mmcblk";
    const size_t mmc_prefix_len = sizeof(mmc_prefix) - 1u;
    if (name_len > mmc_prefix_len && memcmp(name, mmc_prefix, mmc_prefix_len) == 0) {
        const char *rest = name + mmc_prefix_len;
        const char *p_pos = strchr(rest, 'p');
        if (p_pos == NULL || p_pos == rest) {
            return false;
        }
        const size_t disk_len = (size_t)(p_pos - rest);
        if (disk_len == 0u || disk_len > 3u) {
            return false;
        }
        for (size_t i = 0u; i < disk_len; ++i) {
            if (rest[i] < '0' || rest[i] > '9') {
                return false;
            }
        }
        const char *part_str = p_pos + 1;
        const size_t part_len = (size_t)((name + name_len) - part_str);
        return sp16_parse_part_1_to_15(part_str, part_len);
    }

    /* Case 2: /dev/sd<a..=z><1..=15> (strictly rejects raw /dev/sda). */
    if (name_len >= 4u && name[0] == 's' && name[1] == 'd' &&
        name[2] >= 'a' && name[2] <= 'z') {
        return sp16_parse_part_1_to_15(name + 3, name_len - 3u);
    }

    return false;
}

void sp16_hal_swab32_inplace(uint8_t *buf, size_t len_bytes)
{
    if (buf == NULL) {
        return;
    }
    for (size_t i = 0u; i + 4u <= len_bytes; i += 4u) {
        const uint8_t b0 = buf[i];
        const uint8_t b1 = buf[i + 1u];
        buf[i] = buf[i + 3u];
        buf[i + 1u] = buf[i + 2u];
        buf[i + 2u] = b1;
        buf[i + 3u] = b0;
    }
}

bool sp16_hal_is_valid_next_target(const char *target)
{
    if (target == NULL) {
        return false;
    }

    size_t len = 0u;
    while (target[len] != '\0') {
        if (len >= SP16_NEXT_TARGET_MAX_LEN) {
            return false;
        }
        const char ch = target[len];
        const bool valid_ch =
            (ch >= 'a' && ch <= 'z') ||
            (ch >= '0' && ch <= '9') ||
            ch == '_' || ch == '-';
        if (!valid_ch) {
            return false;
        }
        ++len;
    }

    return len >= 1u;
}

sp16_hal_status_t sp16_hal_write_next_target(const char *path, const char *target)
{
    if (path == NULL || path[0] == '\0' || target == NULL) {
        return SP16_HAL_ERR_INVALID_ARG;
    }
    if (!sp16_hal_is_valid_next_target(target)) {
        return SP16_HAL_ERR_INVALID_ARG;
    }
    if (sp16_hal_is_forbidden_device_path(path)) {
        return SP16_HAL_ERR_FORBIDDEN_PATH;
    }

    const size_t path_len = strlen(path);
    if (path_len == 0u || path_len > SP16_PATH_MAX_BYTES - 4u || path[path_len - 1u] == '/') {
        return SP16_HAL_ERR_INVALID_ARG;
    }

#if defined(__linux__)
    char parent_dir[SP16_PATH_MAX_BYTES + 1u];
    char base_name[SP16_PATH_MAX_BYTES + 1u];
    char tmp_name[SP16_PATH_MAX_BYTES + 1u];

    const char *last_slash = strrchr(path, '/');
    const char *base_ptr = (last_slash == NULL) ? path : (last_slash + 1);
    const size_t base_len = strlen(base_ptr);
    if (base_len == 0u || base_len + 4u > SP16_PATH_MAX_BYTES) {
        return SP16_HAL_ERR_INVALID_ARG;
    }
    memcpy(base_name, base_ptr, base_len);
    base_name[base_len] = '\0';
    memcpy(tmp_name, base_ptr, base_len);
    memcpy(tmp_name + base_len, ".tmp", 5u);

    if (last_slash == NULL) {
        parent_dir[0] = '.';
        parent_dir[1] = '\0';
    } else if (last_slash == path) {
        parent_dir[0] = '/';
        parent_dir[1] = '\0';
    } else {
        const size_t dir_len = (size_t)(last_slash - path);
        memcpy(parent_dir, path, dir_len);
        parent_dir[dir_len] = '\0';
    }

    char tmp_path[SP16_PATH_MAX_BYTES + 1u];
    memcpy(tmp_path, path, path_len);
    memcpy(tmp_path + path_len, ".tmp", 5u);

    if (sp16_hal_is_forbidden_device_path(tmp_path)) {
        return SP16_HAL_ERR_FORBIDDEN_PATH;
    }

    char payload[SP16_NEXT_TARGET_MAX_LEN + 2u];
    const size_t target_len = strlen(target);
    memcpy(payload, target, target_len);
    payload[target_len] = '\n';
    const size_t payload_len = target_len + 1u;

    const int dir_fd = open(parent_dir, O_RDONLY | O_DIRECTORY | O_CLOEXEC | O_NOFOLLOW);
    if (dir_fd < 0) {
        return SP16_HAL_ERR_SYS;
    }

    int fd = openat(
        dir_fd,
        tmp_name,
        O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC,
        0644);
    if (fd < 0 && errno == EEXIST) {
        struct stat st;
        if (fstatat(dir_fd, tmp_name, &st, AT_SYMLINK_NOFOLLOW) == 0 &&
            S_ISREG(st.st_mode)) {
            if (unlinkat(dir_fd, tmp_name, 0) == 0) {
                fd = openat(
                    dir_fd,
                    tmp_name,
                    O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC,
                    0644);
            }
        }
    }
    if (fd < 0) {
        (void)close(dir_fd);
        return SP16_HAL_ERR_SYS;
    }

    size_t written = 0u;
    int retries = 0;
    while (written < payload_len) {
        const ssize_t n = write(fd, payload + written, payload_len - written);
        if (n > 0) {
            written += (size_t)n;
        } else if (n < 0 && errno == EINTR && retries < 8) {
            ++retries;
        } else {
            (void)close(fd);
            (void)unlinkat(dir_fd, tmp_name, 0);
            (void)close(dir_fd);
            return SP16_HAL_ERR_SYS;
        }
    }

    if (fsync(fd) != 0) {
        (void)close(fd);
        (void)unlinkat(dir_fd, tmp_name, 0);
        (void)close(dir_fd);
        return SP16_HAL_ERR_SYS;
    }

    if (close(fd) != 0) {
        (void)unlinkat(dir_fd, tmp_name, 0);
        (void)close(dir_fd);
        return SP16_HAL_ERR_SYS;
    }

    if (renameat(dir_fd, tmp_name, dir_fd, base_name) != 0) {
        (void)unlinkat(dir_fd, tmp_name, 0);
        (void)close(dir_fd);
        return SP16_HAL_ERR_SYS;
    }

    const int dir_sync_rc = fsync(dir_fd);
    const int dir_close_rc = close(dir_fd);
    if (dir_sync_rc != 0 || dir_close_rc != 0) {
        return SP16_HAL_ERR_SYS;
    }

    return SP16_HAL_OK;
#else
    return SP16_HAL_ERR_UNSUPPORTED;
#endif
}

size_t sp16_hal_alsa_teardown_order(const char *out_names[5])
{
    if (out_names != NULL) {
        for (size_t i = 0u; i < SP16_HAL_ALSA_STREAM_COUNT; ++i) {
            out_names[i] = SP16_ALSA_TEARDOWN_ORDER[i];
        }
    }
    return SP16_HAL_ALSA_STREAM_COUNT;
}

void sp16_hal_build_shutdown_frame(uint8_t out_128[128], bool standby_ack, bool swab32)
{
    if (out_128 == NULL) {
        return;
    }
    memset(out_128, 0, SP16_HAL_PANEL_FRAME_BYTES);
    out_128[0] = 0x02u;
    out_128[102] = 0x01u; /* HardMute asserted */
    out_128[103] = standby_ack ? 0x01u : 0x00u; /* Standby ACK ONLY when explicitly requested */
    out_128[110] = (uint8_t)SP16_HAL_DIMMER_MIN;
    out_128[119] = 0xAAu; /* Sync marker */

    const uint16_t crc = sp16_hal_crc16_x25(out_128, 124u);
    out_128[124] = (uint8_t)(crc & 0xFFu);
    out_128[125] = (uint8_t)((crc >> 8) & 0xFFu);

    if (swab32) {
        sp16_hal_swab32_inplace(out_128, SP16_HAL_PANEL_FRAME_BYTES);
    }
}

void sp16_hal_crash_guard_build_hard_mute_frame(uint8_t out_128[128], bool swab32)
{
    sp16_hal_build_shutdown_frame(out_128, false, swab32);
}

static void sp16_buf_append_ch(char *buf, size_t cap, size_t *pos, char ch)
{
    if (*pos + 1u < cap) {
        buf[*pos] = ch;
        *pos += 1u;
    }
}

static void sp16_buf_append_str(char *buf, size_t cap, size_t *pos, const char *s)
{
    while (*s != '\0' && *pos + 1u < cap) {
        buf[*pos] = *s;
        *pos += 1u;
        ++s;
    }
}

static void sp16_buf_append_u64_dec(char *buf, size_t cap, size_t *pos, uint64_t val)
{
    char digits[24];
    size_t n = 0u;
    if (val == 0u) {
        digits[n++] = '0';
    } else {
        while (val > 0u && n < sizeof(digits)) {
            digits[n++] = (char)('0' + (char)(val % 10u));
            val /= 10u;
        }
    }
    while (n > 0u) {
        --n;
        sp16_buf_append_ch(buf, cap, pos, digits[n]);
    }
}

static void sp16_buf_append_i32_dec(char *buf, size_t cap, size_t *pos, int32_t val)
{
    uint64_t mag = 0u;
    if (val < 0) {
        sp16_buf_append_ch(buf, cap, pos, '-');
        mag = (uint64_t)(-(int64_t)val);
    } else {
        mag = (uint64_t)val;
    }
    sp16_buf_append_u64_dec(buf, cap, pos, mag);
}

static void sp16_buf_append_u64_hex16(char *buf, size_t cap, size_t *pos, uint64_t val)
{
    static const char hex_chars[16] = "0123456789abcdef";
    for (int shift = 60; shift >= 0; shift -= 4) {
        const uint8_t nib = (uint8_t)((val >> (unsigned)shift) & 0xFu);
        sp16_buf_append_ch(buf, cap, pos, hex_chars[nib]);
    }
}

void sp16_hal_crash_guard_format_summary(
    int32_t sig,
    uint32_t phase,
    uint64_t clap_hash,
    uint64_t budget_bytes,
    char *out_buf,
    size_t out_cap)
{
    if (out_buf == NULL || out_cap == 0u) {
        return;
    }

    size_t pos = 0u;
    sp16_buf_append_str(out_buf, out_cap, &pos, "SP16_CRASH sig=");
    sp16_buf_append_i32_dec(out_buf, out_cap, &pos, sig);
    sp16_buf_append_str(out_buf, out_cap, &pos, " phase=");
    sp16_buf_append_u64_dec(out_buf, out_cap, &pos, (uint64_t)phase);
    sp16_buf_append_str(out_buf, out_cap, &pos, " clap=0x");
    sp16_buf_append_u64_hex16(out_buf, out_cap, &pos, clap_hash);
    sp16_buf_append_str(out_buf, out_cap, &pos, " budget=");
    sp16_buf_append_u64_dec(out_buf, out_cap, &pos, budget_bytes);
    sp16_buf_append_ch(out_buf, out_cap, &pos, '\n');
    out_buf[pos] = '\0';
}

void sp16_hal_crash_guard_register_fds(
    int32_t panel_spi_fd,
    int32_t drm_card_fd,
    const char *crash_log_path)
{
#if defined(__linux__)
    g_crash_panel_spi_fd = (sig_atomic_t)panel_spi_fd;
    g_crash_drm_card_fd = (sig_atomic_t)drm_card_fd;

    if (crash_log_path == NULL || crash_log_path[0] == '\0') {
        const size_t def_len = sizeof(SP16_DEFAULT_CRASH_LOG_PATH);
        memcpy(g_crash_log_path, SP16_DEFAULT_CRASH_LOG_PATH, def_len);
        return;
    }

    const size_t path_len = strlen(crash_log_path);
    if (path_len <= SP16_PATH_MAX_BYTES && !sp16_hal_is_forbidden_device_path(crash_log_path)) {
        if (crash_log_path != g_crash_log_path) {
            memmove(g_crash_log_path, crash_log_path, path_len + 1u);
        }
    } else {
        const size_t def_len = sizeof(SP16_DEFAULT_CRASH_LOG_PATH);
        memcpy(g_crash_log_path, SP16_DEFAULT_CRASH_LOG_PATH, def_len);
    }
#else
    (void)panel_spi_fd;
    (void)drm_card_fd;
    (void)crash_log_path;
#endif
}

int32_t sp16_hal_crash_guard_get_panel_fd(void)
{
#if defined(__linux__)
    return (int32_t)g_crash_panel_spi_fd;
#else
    return -1;
#endif
}

int32_t sp16_hal_crash_guard_get_drm_fd(void)
{
#if defined(__linux__)
    return (int32_t)g_crash_drm_card_fd;
#else
    return -1;
#endif
}

void sp16_hal_crash_guard_register_xready2_fd(int32_t xready2_fd)
{
#if defined(__linux__)
    g_crash_panel_xready2_fd = (sig_atomic_t)xready2_fd;
#else
    (void)xready2_fd;
#endif
}

int32_t sp16_hal_crash_guard_get_xready2_fd(void)
{
#if defined(__linux__)
    return (int32_t)g_crash_panel_xready2_fd;
#else
    return -1;
#endif
}

const char *sp16_hal_crash_guard_get_log_path(void)
{
#if defined(__linux__)
    return g_crash_log_path;
#else
    return SP16_DEFAULT_CRASH_LOG_PATH;
#endif
}

#if defined(__linux__)
static void sp16_write_all_bounded_async(int fd, const char *buf, size_t len)
{
    if (fd < 0 || buf == NULL || len == 0u) {
        return;
    }
    const size_t cap =
        (len > SP16_HAL_CRASH_LOG_MAX_BYTES) ? SP16_HAL_CRASH_LOG_MAX_BYTES : len;
    size_t off = 0u;
    int retries = 0;
    while (off < cap && retries < 8) {
        const ssize_t n = write(fd, buf + off, cap - off);
        if (n > 0) {
            off += (size_t)n;
        } else if (n < 0 && errno == EINTR) {
            ++retries;
        } else {
            break;
        }
    }
}

static size_t sp16_strnlen_async(const char *s, size_t max_len)
{
    size_t n = 0u;
    while (n < max_len && s[n] != '\0') {
        ++n;
    }
    return n;
}

static void sp16_crash_signal_handler(int sig, siginfo_t *info, void *ucontext)
{
    (void)ucontext;
    const int exit_code = 128 + (sig & 0x7F);

    if (atomic_flag_test_and_set_explicit(&g_crash_entered, memory_order_acq_rel)) {
        _exit(exit_code);
    }

    /*
     * 1. Speaker-pop protection FIRST: send >= 4 XREADY2-gated HardMute frames
     *    (>= 12 ms Trap C hold) with a valid non-NULL rx_buf so TX[102]=1 is
     *    never dropped mid-cycle by M2 uCOM.
     */
    const int panel_fd = (int)g_crash_panel_spi_fd;
    const int xready2_fd = (int)g_crash_panel_xready2_fd;
    if (panel_fd >= 0) {
        uint8_t crash_rx[SP16_HAL_PANEL_FRAME_BYTES];
        sp16_spi_ioc_transfer_t xfer;
        uint8_t last_xready2 = 0u;
        bool has_xready2 = false;

        if (xready2_fd >= 0) {
            struct gpio_v2_line_values init_vals;
            memset(&init_vals, 0, sizeof(init_vals));
            init_vals.mask = 1ULL;
            if (ioctl(xready2_fd, GPIO_V2_LINE_GET_VALUES_IOCTL, &init_vals) >= 0) {
                last_xready2 = (uint8_t)(init_vals.bits & 1ULL);
                has_xready2 = true;
            }
        }

        const struct timespec poll_step = { 0, 100000L };  /* 100 us */
        const struct timespec frame_gap = { 0, 3000000L }; /* 3 ms */

        for (int frame = 0; frame < 4; ++frame) {
            if (frame > 0) {
                if (has_xready2) {
                    bool toggled = false;
                    for (int step = 0; step < 30; ++step) {
                        struct gpio_v2_line_values vals;
                        memset(&vals, 0, sizeof(vals));
                        vals.mask = 1ULL;
                        if (ioctl(xready2_fd, GPIO_V2_LINE_GET_VALUES_IOCTL, &vals) >= 0) {
                            const uint8_t cur = (uint8_t)(vals.bits & 1ULL);
                            if (cur != last_xready2) {
                                last_xready2 = cur;
                                toggled = true;
                                break;
                            }
                        }
                        (void)nanosleep(&poll_step, NULL);
                    }
                    if (!toggled) {
                        (void)nanosleep(&frame_gap, NULL);
                    }
                } else {
                    (void)nanosleep(&frame_gap, NULL);
                }
            }

            memset(crash_rx, 0, sizeof(crash_rx));
            memset(&xfer, 0, sizeof(xfer));
            xfer.tx_buf = (uint64_t)(uintptr_t)g_crash_hard_mute_frame;
            xfer.rx_buf = (uint64_t)(uintptr_t)crash_rx;
            xfer.len = SP16_HAL_PANEL_FRAME_BYTES;
            xfer.speed_hz = 1500000u;
            xfer.bits_per_word = 32u;
            xfer.cs_change = 0u;

            bool raw_write_fallback = false;
            bool fatal_err = false;
            bool xfer_sent = false;
            for (int attempt = 0; attempt < 3; ++attempt) {
                if (ioctl(panel_fd, SP16_SPI_IOC_MESSAGE_1, &xfer) >= 0) {
                    xfer_sent = true;
                    break;
                }
                if (errno == ENOTTY) {
                    sp16_write_all_bounded_async(
                        panel_fd,
                        (const char *)g_crash_hard_mute_frame,
                        SP16_HAL_PANEL_FRAME_BYTES);
                    raw_write_fallback = true;
                    break;
                }
                if (errno != EINTR && errno != EAGAIN) {
                    fatal_err = true;
                    break;
                }
            }
            if (!xfer_sent && !fatal_err && !raw_write_fallback) {
                sp16_write_all_bounded_async(
                    panel_fd,
                    (const char *)g_crash_hard_mute_frame,
                    SP16_HAL_PANEL_FRAME_BYTES);
                raw_write_fallback = true;
            }
            if (raw_write_fallback || fatal_err) {
                break;
            }
        }
        (void)nanosleep(&frame_gap, NULL);
    }

    /* 2. Release DRM master immediately so imx-drm / fb0 tears down cleanly. */
    const int drm_fd = (int)g_crash_drm_card_fd;
    if (drm_fd >= 0) {
        const int drm_rc = ioctl(drm_fd, SP16_DRM_IOCTL_DROP_MASTER, 0);
        (void)drm_rc;
    }

    /* 3. Format bounded summary line (<= 512 B) + optional siginfo metadata (< 64 KiB). */
    char summary[SP16_HAL_CRASH_STDERR_MAX_BYTES];
    sp16_hal_crash_guard_format_summary(
        (int32_t)sig,
        (uint32_t)g_crash_phase,
        0u,
        0u,
        summary,
        sizeof(summary));
    const size_t summary_len = sp16_strnlen_async(summary, sizeof(summary));

    char log_buf[1024];
    size_t log_pos = 0u;
    sp16_buf_append_str(log_buf, sizeof(log_buf), &log_pos, summary);
    if (info != NULL) {
        sp16_buf_append_str(log_buf, sizeof(log_buf), &log_pos, "si_code=");
        sp16_buf_append_i32_dec(log_buf, sizeof(log_buf), &log_pos, (int32_t)info->si_code);
        sp16_buf_append_str(log_buf, sizeof(log_buf), &log_pos, " si_addr=0x");
        sp16_buf_append_u64_hex16(
            log_buf,
            sizeof(log_buf),
            &log_pos,
            (uint64_t)(uintptr_t)info->si_addr);
        sp16_buf_append_ch(log_buf, sizeof(log_buf), &log_pos, '\n');
    }
    log_buf[log_pos] = '\0';

    const int log_fd = open(
        g_crash_log_path,
        O_WRONLY | O_CREAT | O_TRUNC | O_NOFOLLOW | O_CLOEXEC,
        0600);
    if (log_fd >= 0) {
        sp16_write_all_bounded_async(log_fd, log_buf, log_pos);
        const int sync_rc = fsync(log_fd);
        (void)sync_rc;
        const int close_rc = close(log_fd);
        (void)close_rc;
    }

    /* 4. Emit compact <= 512 B summary to STDERR_FILENO for k612-init.log capture. */
    sp16_write_all_bounded_async(STDERR_FILENO, summary, summary_len);

    _exit(exit_code);
}

static void sp16_shutdown_signal_handler(int sig)
{
    g_shutdown_state = (sig_atomic_t)sig;
}
#endif

bool sp16_hal_shutdown_requested(void)
{
#if defined(__linux__)
    return g_shutdown_state != 0;
#else
    return false;
#endif
}

int32_t sp16_hal_shutdown_signal(void)
{
#if defined(__linux__)
    return (int32_t)g_shutdown_state;
#else
    return 0;
#endif
}

void sp16_hal_shutdown_clear(void)
{
#if defined(__linux__)
    g_shutdown_state = 0;
#endif
}

sp16_hal_status_t sp16_hal_crash_guard_install_thread_altstack(
    void *stack_buf,
    size_t stack_bytes)
{
#if defined(__linux__)
    if (stack_buf == NULL || stack_bytes < SP16_CRASH_ALTSTACK_MIN_BYTES) {
        return SP16_HAL_ERR_INVALID_ARG;
    }
    stack_t alt;
    memset(&alt, 0, sizeof(alt));
    alt.ss_sp = stack_buf;
    alt.ss_size = stack_bytes;
    alt.ss_flags = 0;
    if (sigaltstack(&alt, NULL) != 0) {
        return SP16_HAL_ERR_SYS;
    }
    return SP16_HAL_OK;
#else
    (void)stack_buf;
    (void)stack_bytes;
    return SP16_HAL_ERR_UNSUPPORTED;
#endif
}

sp16_hal_status_t sp16_hal_crash_guard_install(void)
{
#if defined(__linux__)
    sp16_hal_crash_guard_build_hard_mute_frame(g_crash_hard_mute_frame, true);
    atomic_flag_clear_explicit(&g_crash_entered, memory_order_release);
    g_shutdown_state = 0;

    if (sp16_hal_crash_guard_install_thread_altstack(
            g_crash_altstack,
            sizeof(g_crash_altstack)) != SP16_HAL_OK) {
        return SP16_HAL_ERR_SYS;
    }

    struct sigaction sa_crash;
    memset(&sa_crash, 0, sizeof(sa_crash));
    sa_crash.sa_sigaction = sp16_crash_signal_handler;
    if (sigemptyset(&sa_crash.sa_mask) != 0) {
        return SP16_HAL_ERR_SYS;
    }
    sa_crash.sa_flags = SA_ONSTACK | SA_SIGINFO | SA_RESETHAND;

    /* CrashGuard handles strictly synchronous/fatal crash signals. */
    static const int fatal_sigs[5] = {
        SIGSEGV, SIGABRT, SIGFPE, SIGBUS, SIGILL
    };
    for (size_t i = 0u; i < 5u; ++i) {
        if (sigaction(fatal_sigs[i], &sa_crash, NULL) != 0) {
            return SP16_HAL_ERR_SYS;
        }
    }

    /* Clean termination signals latch an atomic flag so autosave + RED-09 run cleanly. */
    struct sigaction sa_term;
    memset(&sa_term, 0, sizeof(sa_term));
    sa_term.sa_handler = sp16_shutdown_signal_handler;
    if (sigemptyset(&sa_term.sa_mask) != 0) {
        return SP16_HAL_ERR_SYS;
    }
    sa_term.sa_flags = 0;
    if (sigaction(SIGTERM, &sa_term, NULL) != 0 ||
        sigaction(SIGINT, &sa_term, NULL) != 0) {
        return SP16_HAL_ERR_SYS;
    }

    return SP16_HAL_OK;
#else
    return SP16_HAL_ERR_UNSUPPORTED;
#endif
}

sp16_hal_status_t sp16_hal_mlock_current_only(void)
{
#if defined(__linux__)
    if (mlockall(MCL_CURRENT) != 0) {
        return SP16_HAL_ERR_SYS;
    }
    return SP16_HAL_OK;
#else
    return SP16_HAL_ERR_UNSUPPORTED;
#endif
}

uint16_t sp16_hal_crc16_x25(const uint8_t *data, size_t len)
{
    if (data == NULL) {
        return 0u;
    }

    uint16_t crc = 0xFFFFu;
    for (size_t i = 0u; i < len; ++i) {
        crc ^= (uint16_t)data[i];
        for (int bit = 0; bit < 8; ++bit) {
            if ((crc & 1u) != 0u) {
                crc = (uint16_t)((crc >> 1) ^ 0x8408u);
            } else {
                crc = (uint16_t)(crc >> 1);
            }
        }
    }
    return (uint16_t)((~crc) & 0xFFFFu);
}

sp16_hal_status_t sp16_hal_rt_set_cpu_affinity(uint32_t cpu_index)
{
#if defined(__linux__)
    if (cpu_index >= (uint32_t)CPU_SETSIZE) {
        return SP16_HAL_ERR_INVALID_ARG;
    }
    cpu_set_t set;
    CPU_ZERO(&set);
    CPU_SET((int)cpu_index, &set);
    if (sched_setaffinity(0, sizeof(set), &set) != 0) {
        return SP16_HAL_ERR_SYS;
    }
    return SP16_HAL_OK;
#else
    if (cpu_index >= 64u) {
        return SP16_HAL_ERR_INVALID_ARG;
    }
    return SP16_HAL_ERR_UNSUPPORTED;
#endif
}

/*
 * Bounded RT polling sleep guard [500, 10000] us preventing unbounded
 * SCHED_FIFO loops from starving sp16-wdog (newkernel SP16_WDOG_CPU_SILENT
 * 15 s heartbeat).
 */
bool sp16_hal_is_safe_rt_sleep_us(uint32_t sleep_us)
{
    return (sleep_us >= SP16_HAL_RT_SLEEP_MIN_US) &&
           (sleep_us <= SP16_HAL_RT_SLEEP_MAX_US);
}
