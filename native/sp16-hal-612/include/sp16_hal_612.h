/*
 * SP16:LIVE v3 — Mainline Linux 6.12 HAL Safety Foundation (Pure C11)
 * License: AGPL-3.0-only
 *
 * Enforces TORAIZ SP-16 physical survival invariants on Mainline Linux 6.12 LTS:
 * - ZERO-FLASH raw storage/bootloader/updater node rejection
 * - INV-MS-BL unsafe sysfs backlight rejection
 * - INV-MS-WDG hardware watchdog rejection
 * - ERR-12 current-pages-only memory locking
 * - Hardware LED RGB (<= 74), dimmer (1..4), DAC7811 (4..3276, 0x1000 control)
 * - Front-panel CRC-16/X-25 (reflected polynomial 0x8408)
 * - Real-time thread CPU affinity pinning
 */

#ifndef SP16_HAL_612_H
#define SP16_HAL_612_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define SP16_HAL_LED_RGB_MAX (74u)
#define SP16_HAL_DIMMER_MIN (1u)
#define SP16_HAL_DIMMER_MAX (4u)
#define SP16_HAL_DAC7811_MIN (4u)
#define SP16_HAL_DAC7811_MAX (3276u)
#define SP16_HAL_DAC7811_CTRL_LOAD (0x1000u)

typedef enum sp16_hal_status {
    SP16_HAL_OK = 0,
    SP16_HAL_ERR_INVALID_ARG = -1,
    SP16_HAL_ERR_FORBIDDEN_PATH = -2,
    SP16_HAL_ERR_UNSUPPORTED = -3,
    SP16_HAL_ERR_SYS = -4
} sp16_hal_status_t;

/*
 * Return true if path resolves to any forbidden SP-16 device or sysfs node
 * (ZERO-FLASH storage/bootloader/updater nodes, hardware watchdog, unsafe
 * backlight sysfs node, or raw physical memory). Fail-closed on NULL/empty/
 * overlong paths. Performs zero filesystem syscalls.
 */
bool sp16_hal_is_forbidden_device_path(const char *path);

/* Clamp RGB LED intensity into [0, 74] (0x4A thermal/current ceiling). */
uint8_t sp16_hal_clamp_led_rgb(int32_t level);

/* Clamp front-panel dimmer level into [1, 4]. */
uint8_t sp16_hal_clamp_dimmer(int32_t level);

/*
 * Clamp DAC7811 code into [4, 3276], OR with 0x1000 control nibble, and write
 * big-endian wire bytes into out_be[0..1] (if non-NULL). Returns 16-bit word.
 */
uint16_t sp16_hal_dac7811_encode_be(int32_t code, uint8_t out_be[2]);

/*
 * Lock currently mapped process pages in RAM (ERR-12: current mappings only;
 * future page pre-faulting is strictly prohibited on i.MX6 GPU/DMA VMAs).
 */
sp16_hal_status_t sp16_hal_mlock_current_only(void);

/*
 * Compute CRC-16/X-25 (init 0xFFFF, reflected poly 0x8408, final XOR 0xFFFF)
 * used by front-panel M1/M2 SPI frames. Check value for "123456789" is 0x906E.
 */
uint16_t sp16_hal_crc16_x25(const uint8_t *data, size_t len);

/* Pin the calling thread to a single CPU core index via sched_setaffinity. */
sp16_hal_status_t sp16_hal_rt_set_cpu_affinity(uint32_t cpu_index);

#ifdef __cplusplus
}
#endif

#endif /* SP16_HAL_612_H */
