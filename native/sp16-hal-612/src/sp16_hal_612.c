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

#include <string.h>

#if defined(__linux__)
#include <sched.h>
#include <sys/mman.h>
#endif

#define SP16_PATH_MAX_BYTES (511u)
#define SP16_PATH_MAX_SEGS (32u)

typedef struct sp16_path_seg {
    const char *ptr;
    size_t len;
} sp16_path_seg_t;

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

bool sp16_hal_is_forbidden_device_path(const char *path)
{
    if (path == NULL || path[0] == '\0') {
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
        const sp16_path_seg_t node = segs[1];
        if (sp16_seg_starts_with(node, "mtd") ||
            sp16_seg_starts_with(node, "ubi") ||
            sp16_seg_starts_with(node, "mmcblk0") ||
            sp16_seg_is_emmc_special_part(node) ||
            sp16_seg_eq(node, "subucom_spi0.0") ||
            sp16_seg_eq(node, "ttymxc1") ||
            sp16_seg_starts_with(node, "watchdog") ||
            sp16_seg_eq(node, "mem") ||
            sp16_seg_eq(node, "kmem")) {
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

    /* Reject bare special partition identifiers passed without directory prefix */
    if (path[0] != '/' && count == 1u &&
        (sp16_seg_eq(segs[0], "boot0") ||
         sp16_seg_eq(segs[0], "boot1") ||
         sp16_seg_eq(segs[0], "rpmb"))) {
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
