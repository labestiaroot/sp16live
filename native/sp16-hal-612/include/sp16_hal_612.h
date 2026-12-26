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
#define SP16_HAL_BACKLIGHT_STEP_MIN (1u)
#define SP16_HAL_BACKLIGHT_STEP_MAX (5u)
#define SP16_HAL_RT_SLEEP_MIN_US (500u)
#define SP16_HAL_RT_SLEEP_MAX_US (10000u)
#define SP16_HAL_DAC7811_MIN (4u)
#define SP16_HAL_DAC7811_MAX (3276u)
#define SP16_HAL_DAC7811_CTRL_LOAD (0x1000u)
#define SP16_HAL_DAC7811_SLEW_MIN_MS (50.0f)
#define SP16_HAL_PANEL_FRAME_BYTES (128u)
#define SP16_HAL_ALSA_STREAM_COUNT (5u)
#define SP16_HAL_CRASH_LOG_MAX_BYTES (65536u)
#define SP16_HAL_CRASH_STDERR_MAX_BYTES (512u)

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
 * backlight sysfs node, legacy gpiodrv, or raw physical memory/port).
 * Fail-closed on NULL/empty/overlong paths. Performs zero filesystem syscalls.
 */
bool sp16_hal_is_forbidden_device_path(const char *path);

/* Clamp RGB LED intensity into [0, 74] (0x4A thermal/current ceiling). */
uint8_t sp16_hal_clamp_led_rgb(int32_t level);

/* Clamp front-panel dimmer level into [1, 4]. */
uint8_t sp16_hal_clamp_dimmer(int32_t level);

/*
 * Map calibrated backlight step 1..=5 (clamped) to exact pwm-backlight PWM
 * brightness value {0x13, 0x2c, 0x5b, 0x9e, 0xf8} (INV-MS-BL).
 */
uint8_t sp16_hal_backlight_step_to_pwm(uint8_t step);

/*
 * Adaptively map calibrated backlight step 1..=5 (clamped) to the sysfs
 * brightness value for the active pwm-backlight DT table (INV-MS-BL,
 * newkernel imx6q-pioneer-cwx4352.dtsi):
 * - max_brightness == 0: returns 0.
 * - max_brightness == 5: returns clamped step 1..=5 (DT index into
 *   brightness-levels = <0 19 44 91 158 248>, avoiding -EINVAL on raw 248).
 * - max_brightness >= 248: returns sp16_hal_backlight_step_to_pwm(step).
 * - Otherwise: scales (uint32_t)pwm * max_brightness / 255u clamped to
 *   [1, max_brightness].
 */
uint8_t sp16_hal_backlight_step_to_sysfs_value(uint8_t step, uint32_t max_brightness);

/*
 * Return true iff path strictly targets the pwm-backlight brightness sysfs node
 * (sys / class / backlight / pwm-backlight<suffix> / brightness) with no
 * traversal ("..") and never matching unsafe legacy backlight nodes.
 */
bool sp16_hal_is_valid_backlight_path(const char *path);

/*
 * Return true if the GPIO line or pin is forbidden under H-05
 * (pin 93 / GPIO3_IO29 power-off latch).
 */
bool sp16_hal_gpio_line_is_forbidden(const char *line_name, int32_t pin_num);

/* Return true iff val is allowed for SEL_xDSF_THRU (ERR-11: must be 0). */
bool sp16_hal_gpio_sel_dsf_thru_allowed_value(uint8_t val);

/*
 * Clamp DAC7811 code into [4, 3276], OR with 0x1000 control nibble, and write
 * big-endian wire bytes into out_be[0..1] (if non-NULL). Returns 16-bit word.
 */
uint16_t sp16_hal_dac7811_encode_be(int32_t code, uint8_t out_be[2]);

/*
 * Pure integer deterministic exponential LUT for DAC7811 HPF cutoff CV:
 * flat 4 for raw_pot_10bit <= 56, monotonic exponential 4..=3276 for 57..=1023.
 */
uint16_t sp16_hal_dac7811_lut_code(uint16_t raw_pot_10bit);

/*
 * Single-step IIR slew filter for DAC7811 enforcing slew_ms >= 50.0f and
 * clamping the returned value into [4.0f, 3276.0f] with NaN/Inf protection.
 */
float sp16_hal_dac7811_slew_step(float current, float target, float dt_ms, float slew_ms);

/* Encode AD7147 single-register CS write word: ((0xE000 | (addr & 0x03FF)) << 16) | data. */
uint32_t sp16_hal_ad7147_encode_write(uint16_t addr, uint16_t data);

/* Encode AD7147 single-register CS read word: (0xE400 | (addr & 0x03FF)) << 16. */
uint32_t sp16_hal_ad7147_encode_read(uint16_t addr);

/* Return true iff req matches the forbidden CDC-SPI-32 2-second stall reset ioctl. */
bool sp16_hal_ad7147_is_forbidden_ioctl(uint32_t req);

/* Decode AD7147 touch strip position ((0x7F - b0) & 0x7F) and contact bit ((b1 >> 7) & 1). */
uint8_t sp16_hal_ad7147_decode_pos(uint8_t b0, uint8_t b1, bool *out_contact);

/* Byte-swap each complete 32-bit word in-place for SPI_CS_WORD wire framing. */
void sp16_hal_swab32_inplace(uint8_t *buf, size_t len_bytes);

/*
 * Validate a BOOT-CONTRACT v0.2 /run/sp16-next target ("menu", "poweroff", or
 * ^[a-z0-9_-]{1,32}$); rejects empty, >32/>64 B, slashes, dots, or uppercase.
 */
bool sp16_hal_is_valid_next_target(const char *target);

/*
 * Atomically write a validated BOOT-CONTRACT v0.2 next-target ("<target>\n")
 * via <path>.tmp (O_WRONLY|O_CREAT|O_TRUNC|O_NOFOLLOW|O_CLOEXEC), fsync(fd),
 * close(fd), rename, and fsync(parent_dir). Rejects forbidden paths.
 */
sp16_hal_status_t sp16_hal_write_next_target(const char *path, const char *target);

/*
 * Populate out_names[0..4] (if non-NULL) with the mandatory RED-09 slave-first
 * Triple-SSI ALSA teardown order and return 5.
 */
size_t sp16_hal_alsa_teardown_order(const char *out_names[5]);

/*
 * Build a valid CRC-16/X-25-sealed 128-byte panel HardMute TX frame:
 * byte 0 = 0x02, bytes 1..96 = 0, byte 102 = 1 (HardMute), byte 103 = 0
 * (no standby cutoff), byte 110 = 1, byte 119 = 0xAA, CRC LE at [124..125],
 * optionally swab32'd.
 */
void sp16_hal_crash_guard_build_hard_mute_frame(uint8_t out_128[128], bool swab32);

/*
 * Register live file descriptors and crash log path (defaults to
 * "/run/sp16-crash.log" when NULL/empty/invalid) for async-signal-safe CrashGuard.
 */
void sp16_hal_crash_guard_register_fds(
    int32_t panel_spi_fd,
    int32_t drm_card_fd,
    const char *crash_log_path);

/*
 * Install 64 KiB static sigaltstack and SA_ONSTACK|SA_SIGINFO|SA_RESETHAND
 * async-signal-safe CrashGuard handlers for SIGSEGV, SIGABRT, SIGFPE, SIGBUS,
 * SIGTERM, and SIGILL.
 */
sp16_hal_status_t sp16_hal_crash_guard_install(void);

/*
 * Pure deterministic, zero-heap, zero-snprintf CrashGuard summary formatter.
 * Writes a NUL-terminated "SP16_CRASH sig=... phase=... clap=0x... budget=...\n"
 * line into out_buf (up to out_cap bytes including NUL).
 */
void sp16_hal_crash_guard_format_summary(
    int32_t sig,
    uint32_t phase,
    uint64_t clap_hash,
    uint64_t budget_bytes,
    char *out_buf,
    size_t out_cap);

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

/*
 * Return true iff sleep_us lies within the bounded RT sleep window
 * [500, 10000] microseconds. Documents and enforces the newkernel
 * SP16_WDOG_CPU_SILENT (15 s heartbeat) guard against unbounded SCHED_FIFO
 * loops starving sp16-wdog.
 */
bool sp16_hal_is_safe_rt_sleep_us(uint32_t sleep_us);

/* Query currently registered CrashGuard file descriptors and crash log path. */
int32_t sp16_hal_crash_guard_get_panel_fd(void);
int32_t sp16_hal_crash_guard_get_drm_fd(void);
const char *sp16_hal_crash_guard_get_log_path(void);

/* -------------------------------------------------------------------------
 * Real Mainline Linux 6.12 LTS Hardware Drivers (Zero External .so Deps)
 * ------------------------------------------------------------------------- */

#define SP16_HW_DISPLAY_WIDTH (800u)
#define SP16_HW_DISPLAY_HEIGHT (480u)
#define SP16_HW_DISPLAY_RGBA_BYTES \
    (SP16_HW_DISPLAY_WIDTH * SP16_HW_DISPLAY_HEIGHT * 4u)
#define SP16_HW_ALSA_TDM16_CHANNELS (16u)

typedef struct sp16_hw_display sp16_hw_display_t;
typedef struct sp16_hw_panel sp16_hw_panel_t;
typedef struct sp16_hw_strip sp16_hw_strip_t;
typedef struct sp16_hw_dac sp16_hw_dac_t;
typedef struct sp16_hw_alsa sp16_hw_alsa_t;

/* 1. Display: DRM/KMS dumb-buffer (/dev/dri/card0) with /dev/fb0 fallback. */
sp16_hw_display_t *sp16_hw_display_open(const char *drm_path, const char *fb_path);
sp16_hal_status_t sp16_hw_display_present_rgba8888(
    sp16_hw_display_t *disp,
    const uint8_t *rgba,
    size_t len);
int32_t sp16_hw_display_fd(const sp16_hw_display_t *disp);
void sp16_hw_display_close(sp16_hw_display_t *disp);

/* 2. Front Panel SPI (/dev/spidev0.1) + XREADY2 GPIO_V2 (/dev/gpiochip4). */
sp16_hw_panel_t *sp16_hw_panel_open(
    const char *spidev_path,
    const char *gpiochip_path,
    uint32_t xready2_line);
sp16_hal_status_t sp16_hw_panel_xfer(
    sp16_hw_panel_t *panel,
    const uint8_t tx_in[128],
    uint8_t rx_out[128]);
int32_t sp16_hw_panel_fd(const sp16_hw_panel_t *panel);
void sp16_hw_panel_close(sp16_hw_panel_t *panel);

/* 3A. Touch Strip AD7147 (/dev/spidev2.0, SPI_MODE_3, 32 bpw, 1 reg/CS). */
sp16_hw_strip_t *sp16_hw_strip_open(const char *spidev_path);
sp16_hal_status_t sp16_hw_strip_read_pos(
    sp16_hw_strip_t *strip,
    uint8_t *out_pos,
    bool *out_contact);
int32_t sp16_hw_strip_fd(const sp16_hw_strip_t *strip);
void sp16_hw_strip_close(sp16_hw_strip_t *strip);

/* 3B. Prophet-6 DAC7811 (/dev/spidev4.0) + SEL_xDSF_THRU=0 (ERR-11). */
sp16_hw_dac_t *sp16_hw_dac_open(
    const char *spidev_path,
    const char *gpiochip_path,
    uint32_t sel_dsf_thru_line);
sp16_hal_status_t sp16_hw_dac_write_code(sp16_hw_dac_t *dac, int32_t code);
int32_t sp16_hw_dac_fd(const sp16_hw_dac_t *dac);
void sp16_hw_dac_close(sp16_hw_dac_t *dac);

/* 4. Triple-SSI Linux Kernel ALSA PCM (Zero libasound, RED-09 teardown). */
int32_t sp16_hw_alsa_parse_cards_buf(const char *buf, size_t len, const char *card_name);
int32_t sp16_hw_alsa_find_card_by_name(const char *card_name);
sp16_hw_alsa_t *sp16_hw_alsa_open_tdm16(
    uint32_t rate_hz,
    uint32_t period_frames,
    uint32_t periods);
sp16_hal_status_t sp16_hw_alsa_open_ak4452_streams(
    sp16_hw_alsa_t *alsa,
    bool open_master_0p,
    bool open_master_0c,
    bool open_slave_1p,
    bool open_slave_1c);
sp16_hal_status_t sp16_hw_alsa_write_tdm16(
    sp16_hw_alsa_t *alsa,
    const int16_t *interleaved,
    uint32_t frames,
    uint32_t *out_xruns);
int32_t sp16_hw_alsa_fd(const sp16_hw_alsa_t *alsa);
void sp16_hw_alsa_close(sp16_hw_alsa_t *alsa);

/* 5. Backlight sysfs (INV-MS-BL adaptive pwm-backlight*). */
sp16_hal_status_t sp16_hw_backlight_set_step(const char *dir_path, uint8_t step);

/* 6. Real-time SCHED_FIFO scheduling and monotonic microsecond sleep. */
sp16_hal_status_t sp16_hw_rt_set_fifo(int32_t prio);
sp16_hal_status_t sp16_hw_sleep_us(uint32_t us);

#ifdef __cplusplus
}
#endif

#endif /* SP16_HAL_612_H */
