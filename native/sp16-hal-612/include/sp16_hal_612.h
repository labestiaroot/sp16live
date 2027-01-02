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

/*
 * Best-effort release of the kernel boot display hold (writes "0\n" to
 * /sys/module/imx_ipu_v3/parameters/boot_display_hold_ms). Returns 0 if
 * released or if the file does not exist on non-SP16 hosts.
 */
int sp16_hal_release_boot_display_hold(void);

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
    SP16_HAL_ERR_SYS = -4,
    SP16_HAL_ERR_TIMEOUT = -5
} sp16_hal_status_t;

/*
 * Return true if path resolves to any forbidden SP-16 device or sysfs node
 * (ZERO-FLASH storage/bootloader/updater nodes, hardware watchdog, unsafe
 * backlight sysfs node, legacy gpiodrv, or raw physical memory/port).
 * Fail-closed on NULL/empty/overlong paths. Performs zero filesystem syscalls.
 */
bool sp16_hal_is_forbidden_device_path(const char *path);

/*
 * Return true if `path` contains the forbidden Pioneer stock-sample tree
 * marker `PIONEER DJ SAMPLER` (case-insensitive). Pure string check.
 */
bool sp16_hal_path_is_forbidden(const char *path);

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

/* Decode legacy /dev/cdc_spi2.0 position ((0x7F - b0) & 0x7F) and contact bit ((b1 >> 7) & 1). */
uint8_t sp16_hal_ad7147_decode_pos(uint8_t b0, uint8_t b1, bool *out_contact);

/* Return true iff AD7147 DEVID (reg 0x0017) matches expected chip ID ((devid & 0xFFF0) == 0x1470). */
bool sp16_hal_ad7147_is_valid_devid(uint16_t devid);

/*
 * Compute AD7147 touch-strip centroid (0..=127) strictly from positive
 * delta = max(0, cdc_results[s] - ambient[s]). Rejects floating-HIGH bus faults
 * where reserved bits (high_int & 0xF000) are non-zero.
 */
sp16_hal_status_t sp16_hal_ad7147_compute_centroid(
    uint16_t high_int,
    const uint16_t cdc_results[12],
    const uint16_t ambient[12],
    uint8_t *out_pos,
    bool *out_contact);

/*
 * Return true iff backing_partition is either empty "" (LUN unbind) or a valid
 * partition-scoped block device (/dev/mmcblk<d>p<1..=15> or /dev/sd<a..=z><1..=15>).
 * Strictly forbids raw /dev/mmcblk0, /dev/sda, boot0/1, rpmb, /dev/mtd*, /dev/ubi*, /dev/mem.
 */
bool sp16_hal_is_valid_usb_lun_backing(const char *backing_partition);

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
 * Overflow-free modular ring-pointer advance for ALSA mmap/forward paths
 * (RT4-02: prevents 32-bit unsigned long wraparound near UINT32_MAX on ARMv7).
 * Returns 0 when boundary == 0; otherwise returns (cur + delta) % boundary.
 */
uint64_t sp16_hal_alsa_advance_ptr(uint64_t cur, uint64_t delta, uint64_t boundary);

/*
 * Build a valid CRC-16/X-25-sealed 128-byte panel shutdown frame:
 * byte 0 = 0x02, bytes 1..96 = 0, byte 102 = 1 (HardMute), byte 103 = standby_ack ? 1 : 0,
 * byte 110 = 1, byte 119 = 0xAA, CRC LE at [124..125], optionally swab32'd.
 */
void sp16_hal_build_shutdown_frame(uint8_t out_128[128], bool standby_ack, bool swab32);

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
 * async-signal-safe CrashGuard handlers strictly for fatal crash signals
 * (SIGSEGV, SIGABRT, SIGFPE, SIGBUS, SIGILL), plus a clean non-exiting atomic
 * shutdown handler for SIGTERM and SIGINT (polled via sp16_hal_shutdown_requested()).
 */
sp16_hal_status_t sp16_hal_crash_guard_install(void);

/*
 * Install a caller-provided per-thread sigaltstack for CrashGuard. Rejects
 * NULL or buffers smaller than MINSIGSTKSZ (16384 bytes).
 */
sp16_hal_status_t sp16_hal_crash_guard_install_thread_altstack(
    void *stack_buf,
    size_t stack_bytes);

/* Query/clear clean shutdown request latched by SIGTERM or SIGINT. */
bool sp16_hal_shutdown_requested(void);
int32_t sp16_hal_shutdown_signal(void);
void sp16_hal_shutdown_clear(void);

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

/* Query/register CrashGuard file descriptors (panel SPI, XREADY2 GPIO, DRM) and crash log path. */
int32_t sp16_hal_crash_guard_get_panel_fd(void);
int32_t sp16_hal_crash_guard_get_drm_fd(void);
void sp16_hal_crash_guard_register_xready2_fd(int32_t xready2_fd);
int32_t sp16_hal_crash_guard_get_xready2_fd(void);
const char *sp16_hal_crash_guard_get_log_path(void);

/* -------------------------------------------------------------------------
 * Real Mainline Linux 6.12 LTS Hardware Drivers (Zero External .so Deps)
 * ------------------------------------------------------------------------- */

#define SP16_HW_DISPLAY_WIDTH (800u)
#define SP16_HW_DISPLAY_HEIGHT (480u)
#define SP16_HW_DISPLAY_RGBA_BYTES \
    (SP16_HW_DISPLAY_WIDTH * SP16_HW_DISPLAY_HEIGHT * 4u)
#define SP16_HW_MAX_DIRTY_RECTS (32u)
#define SP16_HW_ALSA_TDM16_CHANNELS (16u)
#define SP16_HW_ALSA_STEREO_CHANNELS (2u)
#define SP16_HW_ALSA_CAPTURE_LINEIN (0u)
#define SP16_HW_ALSA_CAPTURE_P6_RETURN (1u)

typedef struct sp16_hw_dirty_rect {
    uint16_t x;
    uint16_t y;
    uint16_t w;
    uint16_t h;
} sp16_hw_dirty_rect_t;

typedef struct sp16_hw_display sp16_hw_display_t;
typedef struct sp16_hw_panel sp16_hw_panel_t;
typedef struct sp16_hw_strip sp16_hw_strip_t;
typedef struct sp16_hw_dac sp16_hw_dac_t;
typedef struct sp16_hw_alsa sp16_hw_alsa_t;

/* 1. Display: DRM/KMS dumb-buffer (/dev/dri/card0, PAGE_FLIP+VSync w/ SETCRTC fallback) + /dev/fb0. */
sp16_hw_display_t *sp16_hw_display_open(const char *drm_path, const char *fb_path);
sp16_hal_status_t sp16_hw_display_present_rgba8888(
    sp16_hw_display_t *disp,
    const uint8_t *rgba,
    size_t len);
sp16_hal_status_t sp16_hw_display_present_rgba8888_dirty(
    sp16_hw_display_t *disp,
    const uint8_t *rgba,
    size_t len,
    const sp16_hw_dirty_rect_t *rects,
    size_t rect_count);
int32_t sp16_hw_display_fd(const sp16_hw_display_t *disp);
void sp16_hw_display_close(sp16_hw_display_t *disp);
typedef struct sp16_hw_gles2 sp16_hw_gles2_t;

typedef struct sp16_gles2_draw_run {
    uint32_t pipeline;
    uint32_t first_vertex;
    uint32_t vertex_count;
    int32_t scissor_x;
    int32_t scissor_y;
    int32_t scissor_w;
    int32_t scissor_h;
    uint32_t has_scissor;
} sp16_gles2_draw_run_t;

sp16_hw_gles2_t *sp16_hw_gles2_open(
    sp16_hw_display_t *disp,
    uint32_t width,
    uint32_t height,
    const uint8_t *atlas_alpha,
    uint32_t atlas_w,
    uint32_t atlas_h);

sp16_hal_status_t sp16_hw_gles2_present(
    sp16_hw_gles2_t *ctx,
    const float *vertices_xyuvrgba,
    uint32_t vertex_count,
    const sp16_gles2_draw_run_t *runs,
    uint32_t run_count,
    const int32_t *damage_rects_xywh,
    uint32_t damage_count,
    uint32_t vbo_slot);

sp16_hal_status_t sp16_hw_gles2_read_rgba8888(
    sp16_hw_gles2_t *ctx,
    uint8_t *out_rgba,
    uint32_t byte_len);

void sp16_hw_gles2_close(sp16_hw_gles2_t *ctx);

/* 2. Front Panel SPI (/dev/spidev0.1) + XREADY2 GPIO_V2 (resolved by line name / chip label). */
sp16_hw_panel_t *sp16_hw_panel_open(
    const char *spidev_path,
    const char *gpiochip_path,
    uint32_t xready2_line);
sp16_hal_status_t sp16_hw_panel_xfer(
    sp16_hw_panel_t *panel,
    const uint8_t tx_in[128],
    uint8_t rx_out[128]);
sp16_hal_status_t sp16_hw_panel_xfer_timed(
    sp16_hw_panel_t *panel,
    const uint8_t tx_in[128],
    uint8_t rx_out[128],
    uint32_t *out_elapsed_us);
int32_t sp16_hw_panel_fd(const sp16_hw_panel_t *panel);
void sp16_hw_panel_set_standby_on_close(sp16_hw_panel_t *panel, bool standby_ack);
void sp16_hw_panel_close_with_standby(sp16_hw_panel_t *panel, bool standby_ack);
void sp16_hw_panel_close(sp16_hw_panel_t *panel);

/* 3A. Touch Strip AD7147 (/dev/spidev2.0, SPI_MODE_3, 32 bpw, 1 reg/CS, DEVID 0x147x check). */
sp16_hw_strip_t *sp16_hw_strip_open(const char *spidev_path);
sp16_hal_status_t sp16_hw_strip_read_pos(
    sp16_hw_strip_t *strip,
    uint8_t *out_pos,
    bool *out_contact);
int32_t sp16_hw_strip_fd(const sp16_hw_strip_t *strip);
void sp16_hw_strip_close(sp16_hw_strip_t *strip);

/* 3B. Prophet-6 DAC7811 (/dev/spidev4.0) + SEL_xDSF_THRU=0 (ERR-11, -EBUSY kernel-hog tolerant). */
sp16_hw_dac_t *sp16_hw_dac_open(
    const char *spidev_path,
    const char *gpiochip_path,
    uint32_t sel_dsf_thru_line);
sp16_hal_status_t sp16_hw_dac_write_code(sp16_hw_dac_t *dac, int32_t code);
int32_t sp16_hw_dac_fd(const sp16_hw_dac_t *dac);
void sp16_hw_dac_close(sp16_hw_dac_t *dac);

/* 3C. GPIO_V2 line-name / chip-label lookup & safe output helpers (H-05 & ERR-11 enforced). */
sp16_hal_status_t sp16_hw_gpio_find_line(
    const char *line_name,
    const char *fallback_label,
    uint32_t fallback_offset,
    char *out_chip_path,
    size_t out_chip_cap,
    uint32_t *out_offset);
sp16_hal_status_t sp16_hw_gpio_set_output_line(
    const char *gpiochip_path,
    uint32_t line,
    bool high,
    int32_t *in_out_fd);
sp16_hal_status_t sp16_hw_gpio_set_limiter(bool enabled);
sp16_hal_status_t sp16_hw_gpio_set_midi_pass(bool enabled);
void sp16_hw_gpio_release_all(void);

/* 4. Triple-SSI Linux Kernel ALSA PCM (Zero libasound, prefilled, master-first start, RED-09). */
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
sp16_hal_status_t sp16_hw_alsa_start_streams(sp16_hw_alsa_t *alsa);
sp16_hal_status_t sp16_hw_alsa_forward_capture(
    sp16_hw_alsa_t *alsa,
    uint32_t capture_stream_idx,
    uint32_t max_lag_periods,
    uint32_t *out_skipped_frames);
sp16_hal_status_t sp16_hw_alsa_write_tdm16(
    sp16_hw_alsa_t *alsa,
    const int16_t *interleaved,
    uint32_t frames,
    uint32_t *out_xruns);
sp16_hal_status_t sp16_hw_alsa_write_ak4452_phones(
    sp16_hw_alsa_t *alsa,
    const int32_t *interleaved_s24,
    uint32_t frames,
    uint32_t *out_xruns);
sp16_hal_status_t sp16_hw_alsa_read_ak4452_linein(
    sp16_hw_alsa_t *alsa,
    int32_t *interleaved_s24,
    uint32_t frames,
    uint32_t *out_xruns);
sp16_hal_status_t sp16_hw_alsa_write_ak4452_p6_send(
    sp16_hw_alsa_t *alsa,
    const int32_t *interleaved_s24,
    uint32_t frames,
    uint32_t *out_xruns);
sp16_hal_status_t sp16_hw_alsa_read_ak4452_p6_return(
    sp16_hw_alsa_t *alsa,
    int32_t *interleaved_s24,
    uint32_t frames,
    uint32_t *out_xruns);
int32_t sp16_hw_alsa_fd(const sp16_hw_alsa_t *alsa);
void sp16_hw_alsa_close(sp16_hw_alsa_t *alsa);

/* 5. Backlight sysfs (INV-MS-BL adaptive pwm-backlight*). */
sp16_hal_status_t sp16_hw_backlight_set_step(const char *dir_path, uint8_t step);

/* 6. Real-time SCHED_FIFO scheduling, monotonic sleep, thermal & USB over-current telemetry. */
sp16_hal_status_t sp16_hw_rt_set_fifo(int32_t prio);
sp16_hal_status_t sp16_hw_sleep_us(uint32_t us);
sp16_hal_status_t sp16_hw_parse_thermal_millic_buf(
    const char *buf,
    size_t len,
    int32_t *out_millic);
sp16_hal_status_t sp16_hw_read_thermal_millic(
    const char *sysfs_path,
    int32_t *out_millic);
sp16_hal_status_t sp16_hw_read_usb_overcurrent(
    const char *gpiochip_path,
    uint32_t line,
    bool *out_fault);

/* 7. Zero-Dependency Linux OS System Helpers (dlopen, statvfs, futex, sched, storage/USB LUN). */
#define SP16_FUTEX_WOKEN (0)
#define SP16_FUTEX_VALUE_CHANGED (1)
#define SP16_FUTEX_TIMED_OUT (2)

void *sp16_sys_dlopen(const char *path, bool global_syms);
void *sp16_sys_dlsym(void *handle, const char *symbol);
sp16_hal_status_t sp16_sys_dlclose(void *handle);
sp16_hal_status_t sp16_sys_statvfs_bytes(
    const char *path,
    uint64_t *out_avail_bytes,
    uint64_t *out_total_bytes);
int32_t sp16_sys_futex_wait(
    const uint32_t *word,
    uint32_t expected,
    uint32_t timeout_us);
int32_t sp16_sys_futex_wake(const uint32_t *word, uint32_t max_waiters);
sp16_hal_status_t sp16_sys_sched_set_fifo(int32_t prio);
sp16_hal_status_t sp16_sys_sched_set_other(void);
sp16_hal_status_t sp16_sys_sync_all(void);
sp16_hal_status_t sp16_sys_remount_readonly(const char *mountpoint);
sp16_hal_status_t sp16_sys_remount_readwrite(const char *mountpoint);
sp16_hal_status_t sp16_sys_umount_clean(const char *mountpoint);
sp16_hal_status_t sp16_sys_usb_gadget_set_lun(
    const char *lun_file,
    const char *backing_partition);

/* -------------------------------------------------------------------------
 * GC320 (Vivante 2D, ETNA_PIPE_2D) clean-slate probe + command-stream helpers
 * ------------------------------------------------------------------------- */

typedef struct sp16_gc320_ctx {
    int32_t drm_fd;
    uint32_t gpu_model;
    uint8_t mask_way;
    uint8_t whole_step;
    uint8_t is_primary;
    uint8_t _pad;
    uint32_t jobs_submitted;
    uint32_t jobs_proven;
    uint32_t hung_errors;
    bool available;
} sp16_gc320_ctx_t;

int sp16_gc320_open(sp16_gc320_ctx_t *ctx, uint8_t mask_way, uint8_t whole_step);
void sp16_gc320_close(sp16_gc320_ctx_t *ctx);
int sp16_gc320_set_calibration(sp16_gc320_ctx_t *ctx, uint8_t mask_way, uint8_t whole_step);
int sp16_gc320_validate_surface_geometry(
    uint32_t width,
    uint32_t height,
    uint32_t stride,
    uint8_t bpp);
int sp16_gc320_record_job_proof(
    sp16_gc320_ctx_t *ctx,
    uint32_t submitted_seq,
    uint32_t observed_seq);

/* -------------------------------------------------------------------------
 * pioneer_PU_stats telemetry (read-only debugfs/sysfs, no /dev/mem)
 * ------------------------------------------------------------------------- */

typedef struct sp16_pu_stats {
    uint64_t on_count;
    uint64_t off_count;
    uint64_t pdn_timeouts;
    bool is_on;
    bool available;
} sp16_pu_stats_t;

int sp16_hal_read_pu_stats(const char *path_override, sp16_pu_stats_t *out);

/* -------------------------------------------------------------------------
 * DRM CRTC color preset CTM (S31.32 fixed-point, 3x3 row-major)
 * ------------------------------------------------------------------------- */

typedef enum sp16_color_preset {
    SP16_COLOR_NORMAL = 0,
    SP16_COLOR_DIM = 1,
    SP16_COLOR_WARM = 2,
    SP16_COLOR_NIGHT = 3,
    SP16_COLOR_GREY = 4
} sp16_color_preset_t;

int sp16_hal_color_preset_ctm_matrix(sp16_color_preset_t preset, int64_t out_ctm_3x3[9]);

#ifdef __cplusplus
}
#endif

#endif /* SP16_HAL_612_H */
