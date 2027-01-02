#![no_std]
#![deny(unsafe_code)]

mod ffi;

use core::marker::PhantomData;

const MAX_STACK_PATH_LEN: usize = 511;
const MAX_STACK_TOKEN_LEN: usize = 127;

#[repr(i32)]
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum HalStatus {
    Ok = 0,
    InvalidArg = -1,
    ForbiddenPath = -2,
    Unsupported = -3,
    SysError = -4,
    Timeout = -5,
}

impl HalStatus {
    #[inline]
    pub const fn from_raw(code: i32) -> Self {
        match code {
            0 => Self::Ok,
            -1 => Self::InvalidArg,
            -2 => Self::ForbiddenPath,
            -3 => Self::Unsupported,
            -5 => Self::Timeout,
            _ => Self::SysError,
        }
    }

    #[inline]
    const fn into_result(self) -> Result<(), Self> {
        match self {
            Self::Ok => Ok(()),
            err => Err(err),
        }
    }
}

fn copy_cstr<const N: usize>(s: &str, buf: &mut [u8; N]) -> Option<usize> {
    let bytes = s.as_bytes();
    if bytes.is_empty() || bytes.len() >= N || bytes.contains(&0) {
        return None;
    }
    buf[..bytes.len()].copy_from_slice(bytes);
    buf[bytes.len()] = 0;
    Some(bytes.len() + 1)
}

/// Fail-closed check against forbidden SP-16 flash, bootloader, watchdog,
/// unsafe backlight sysfs, legacy gpiodrv, and raw memory/port nodes (`ZERO-FLASH`).
pub fn is_forbidden_device_path(path: &str) -> bool {
    let mut stack_buf = [0u8; MAX_STACK_PATH_LEN + 1];
    match copy_cstr(path, &mut stack_buf) {
        Some(len) => ffi::is_forbidden_cstr(&stack_buf[..len]),
        None => true,
    }
}

/// Validate that a device path is safe before opening.
pub fn validate_device_path(path: &str) -> Result<(), HalStatus> {
    if path.is_empty() {
        return Err(HalStatus::InvalidArg);
    }
    if is_forbidden_device_path(path) {
        return Err(HalStatus::ForbiddenPath);
    }
    Ok(())
}

/// Clamp RGB LED brightness into `[0, 74]` (`0x4A` hardware ceiling).
#[inline]
pub fn clamp_led_rgb(level: i32) -> u8 {
    ffi::clamp_led_rgb(level)
}

/// Clamp front-panel dimmer level into `[1, 4]`.
#[inline]
pub fn clamp_dimmer(level: i32) -> u8 {
    ffi::clamp_dimmer(level)
}

/// Map calibrated backlight step `1..=5` (clamped) to `{0x13, 0x2c, 0x5b, 0x9e, 0xf8}`.
#[inline]
pub fn backlight_step_to_pwm(step: u8) -> u8 {
    ffi::backlight_step_to_pwm(step)
}

/// Adaptively map calibrated backlight step `1..=5` (clamped) to the sysfs
/// brightness value accepted by `/sys/class/backlight/pwm-backlight*/brightness`
/// for a given `max_brightness` (`INV-MS-BL`, `newkernel` `imx6q-pioneer-cwx4352.dtsi`).
#[inline]
pub fn backlight_step_to_sysfs_value(step: u8, max_brightness: u32) -> u8 {
    ffi::backlight_step_to_sysfs_value(step, max_brightness)
}

/// Validate that a sysfs backlight path strictly targets
/// `/sys/class/backlight/pwm-backlight*/brightness` without traversal (`INV-MS-BL`).
pub fn is_valid_backlight_path(path: &str) -> bool {
    let mut stack_buf = [0u8; MAX_STACK_PATH_LEN + 1];
    match copy_cstr(path, &mut stack_buf) {
        Some(len) => ffi::is_valid_backlight_cstr(&stack_buf[..len]),
        None => false,
    }
}

/// Return `true` if the GPIO line name or pin number is forbidden under `H-05`
/// (pin `93` / `GPIO3_IO29` / `SABRESD_POWER_OFF`).
pub fn gpio_line_is_forbidden(line_name: Option<&str>, pin_num: i32) -> bool {
    match line_name {
        None => ffi::gpio_line_is_forbidden_cstr(None, pin_num),
        Some("") => ffi::gpio_line_is_forbidden_cstr(None, pin_num),
        Some(name) => {
            let mut stack_buf = [0u8; MAX_STACK_TOKEN_LEN + 1];
            match copy_cstr(name, &mut stack_buf) {
                Some(len) => ffi::gpio_line_is_forbidden_cstr(Some(&stack_buf[..len]), pin_num),
                None => true,
            }
        }
    }
}

/// Resolve the global SoC GPIO pin (`chip_index * 32 + line`) for a `/dev/gpiochipN` path.
fn gpiochip_global_pin(gpiochip_path: Option<&str>, line: i32) -> Option<i32> {
    let path = gpiochip_path?;
    let name = path.rsplit('/').next()?;
    let suffix = name.strip_prefix("gpiochip")?;
    if suffix.is_empty() {
        return None;
    }
    let chip: i32 = suffix.parse().ok()?;
    if chip < 0 || line < 0 {
        return None;
    }
    chip.checked_mul(32)?.checked_add(line)
}

/// Return `true` if `line` on `gpiochip_path` maps to a forbidden global SoC GPIO pin
/// (`H-05`: `/dev/gpiochip2` line `29` == global pin `93` / `GPIO3_IO29`).
pub fn gpio_line_is_forbidden_for_chip(gpiochip_path: Option<&str>, line: i32) -> bool {
    if gpio_line_is_forbidden(None, line) {
        return true;
    }
    gpiochip_global_pin(gpiochip_path, line)
        .is_some_and(|global_pin| gpio_line_is_forbidden(None, global_pin))
}

/// Return `true` iff `val` is allowed for `SEL_xDSF_THRU` (`ERR-11`: strictly `0`).
#[inline]
pub fn gpio_sel_dsf_thru_allowed_value(val: u8) -> bool {
    ffi::gpio_sel_dsf_thru_allowed_value(val)
}

/// Encode DAC7811 SPI control+data word (`0x1000 | clamp(4..=3276)`) in big-endian bytes.
#[inline]
pub fn dac7811_encode_be(code: i32) -> [u8; 2] {
    ffi::dac7811_encode_be(code).1
}

/// Encode DAC7811 returning both the 16-bit word and big-endian wire bytes.
#[inline]
pub fn dac7811_encode_word_and_be(code: i32) -> (u16, [u8; 2]) {
    ffi::dac7811_encode_be(code)
}

/// Map 10-bit HPF cutoff pot (`0..=1023`) through the deterministic exponential LUT (`4..=3276`).
#[inline]
pub fn dac7811_lut_code(raw_pot_10bit: u16) -> u16 {
    ffi::dac7811_lut_code(raw_pot_10bit)
}

/// Advance the DAC7811 IIR slew filter by `dt_ms`, enforcing `slew_ms >= 50.0` and `[4.0, 3276.0]`.
#[inline]
pub fn dac7811_slew_step(current: f32, target: f32, dt_ms: f32, slew_ms: f32) -> f32 {
    ffi::dac7811_slew_step(current, target, dt_ms, slew_ms)
}

/// Encode an `AD7147` single-register SPI write frame (`((0xE000 | (addr & 0x03FF)) << 16) | data`).
#[inline]
pub fn ad7147_encode_write(addr: u16, data: u16) -> u32 {
    ffi::ad7147_encode_write(addr, data)
}

/// Encode an `AD7147` single-register SPI read frame (`(0xE400 | (addr & 0x03FF)) << 16`).
#[inline]
pub fn ad7147_encode_read(addr: u16) -> u32 {
    ffi::ad7147_encode_read(addr)
}

/// Return `true` iff `req` is the forbidden `CDC-SPI-32` 2-second stall reset ioctl.
#[inline]
pub fn ad7147_is_forbidden_ioctl(req: u32) -> bool {
    ffi::ad7147_is_forbidden_ioctl(req)
}

/// Decode legacy `/dev/cdc_spi2.0` position (`(0x7F - b0) & 0x7F`) and contact flag (`(b1 >> 7) & 1`).
#[inline]
pub fn ad7147_decode_pos(b0: u8, b1: u8) -> (u8, bool) {
    ffi::ad7147_decode_pos(b0, b1)
}

/// Return `true` iff `AD7147` `DEVID` (`0x0017`) matches expected silicon ID (`(devid & 0xFFF0) == 0x1470`).
#[inline]
pub fn ad7147_is_valid_devid(devid: u16) -> bool {
    ffi::ad7147_is_valid_devid(devid)
}

/// Compute `AD7147` touch-strip centroid (`0..=127`) strictly from positive
/// `delta = max(0, cdc_results[s] - ambient[s])`, rejecting floating-HIGH bus faults
/// (`(high_int & 0xF000) != 0`).
pub fn ad7147_compute_centroid(
    high_int: u16,
    cdc_results: &[u16; 12],
    ambient: &[u16; 12],
) -> Result<(u8, bool), HalStatus> {
    let (rc, pos, contact) = ffi::ad7147_compute_centroid(high_int, cdc_results, ambient);
    HalStatus::from_raw(rc).into_result()?;
    Ok((pos, contact))
}

/// Return `true` iff `backing_partition` is either empty `""` (LUN unbind) or a safe
/// partition-scoped block device (`/dev/mmcblk<d>p<1..=15>` or `/dev/sd<a..=z><1..=15>`).
pub fn is_valid_usb_lun_backing(backing_partition: &str) -> bool {
    if backing_partition.is_empty() {
        return ffi::is_valid_usb_lun_backing_cstr(&[0u8]);
    }
    let mut stack_buf = [0u8; MAX_STACK_TOKEN_LEN + 1];
    match copy_cstr(backing_partition, &mut stack_buf) {
        Some(len) => ffi::is_valid_usb_lun_backing_cstr(&stack_buf[..len]),
        None => false,
    }
}

/// Byte-swap each complete 32-bit word in-place for `SPI_CS_WORD` framing.
#[inline]
pub fn swab32_inplace(buf: &mut [u8]) {
    ffi::swab32_inplace(buf);
}

/// Validate a `BOOT-CONTRACT v0.2` `/run/sp16-next` target (`menu`, `poweroff`, or `^[a-z0-9_-]{1,32}$`).
pub fn is_valid_next_target(target: &str) -> bool {
    let mut stack_buf = [0u8; MAX_STACK_TOKEN_LEN + 1];
    match copy_cstr(target, &mut stack_buf) {
        Some(len) => ffi::is_valid_next_target_cstr(&stack_buf[..len]),
        None => false,
    }
}

/// Atomically write a validated `BOOT-CONTRACT v0.2` target to `path` via `<path>.tmp` + `fsync` + `rename`.
pub fn write_next_target(path: &str, target: &str) -> Result<(), HalStatus> {
    let mut path_buf = [0u8; MAX_STACK_PATH_LEN + 1];
    let mut target_buf = [0u8; MAX_STACK_TOKEN_LEN + 1];
    let Some(path_len) = copy_cstr(path, &mut path_buf) else {
        return Err(HalStatus::InvalidArg);
    };
    let Some(target_len) = copy_cstr(target, &mut target_buf) else {
        return Err(HalStatus::InvalidArg);
    };
    HalStatus::from_raw(ffi::write_next_target_cstr(
        &path_buf[..path_len],
        &target_buf[..target_len],
    ))
    .into_result()
}

/// Return the mandatory `RED-09` slave-first Triple-SSI ALSA teardown order.
#[inline]
pub fn alsa_teardown_order() -> [&'static str; 5] {
    ffi::alsa_teardown_order()
}

/// Overflow-free modular ring-pointer advance for ALSA mmap/forward paths (`RT4-02`).
/// Returns `0` when `boundary == 0`; otherwise returns `(cur + delta) % boundary`.
#[inline]
pub fn alsa_advance_ptr(cur: u64, delta: u64, boundary: u64) -> u64 {
    ffi::alsa_advance_ptr(cur, delta, boundary)
}

/// Build a CRC-16/X-25-sealed 128-byte panel shutdown frame (`TX[102]=1`, `TX[103]=standby_ack`,
/// `TX[110]=1`, `TX[119]=0xAA`, optionally `swab32`'d for `SPI_CS_WORD`).
#[inline]
pub fn build_shutdown_frame(standby_ack: bool, swab32: bool) -> [u8; 128] {
    ffi::build_shutdown_frame(standby_ack, swab32)
}

/// Build a CRC-16/X-25-sealed 128-byte panel HardMute TX frame (`TX[102]=1`, `TX[103]=0`, `TX[119]=0xAA`).
#[inline]
pub fn crash_guard_build_hard_mute_frame(swab32: bool) -> [u8; 128] {
    ffi::crash_guard_build_hard_mute_frame(swab32)
}

/// Register live panel SPI / DRM file descriptors and optional crash log path for `CrashGuard`.
pub fn crash_guard_register_fds(
    panel_spi_fd: i32,
    drm_card_fd: i32,
    crash_log_path: Option<&str>,
) -> Result<(), HalStatus> {
    match crash_log_path {
        None => {
            ffi::crash_guard_register_fds(panel_spi_fd, drm_card_fd, None);
            Ok(())
        }
        Some(path) => {
            if path.is_empty() {
                return Err(HalStatus::InvalidArg);
            }
            if is_forbidden_device_path(path) {
                return Err(HalStatus::ForbiddenPath);
            }
            let mut path_buf = [0u8; MAX_STACK_PATH_LEN + 1];
            let Some(len) = copy_cstr(path, &mut path_buf) else {
                return Err(HalStatus::InvalidArg);
            };
            ffi::crash_guard_register_fds(panel_spi_fd, drm_card_fd, Some(&path_buf[..len]));
            Ok(())
        }
    }
}

/// Install the 64 KiB static `sigaltstack` and async-signal-safe `CrashGuard` handlers
/// strictly for fatal crash signals (`SIGSEGV`, `SIGABRT`, `SIGFPE`, `SIGBUS`, `SIGILL`),
/// plus a clean non-exiting atomic shutdown handler for `SIGTERM` and `SIGINT`.
#[inline]
pub fn crash_guard_install() -> Result<(), HalStatus> {
    HalStatus::from_raw(ffi::crash_guard_install()).into_result()
}

/// Install a caller-provided per-thread `sigaltstack` for `CrashGuard`.
/// Rejects buffers smaller than `MINSIGSTKSZ` (`16384` bytes).
///
/// # Safety
///
/// `stack` must remain valid, writable, and at a fixed memory address for the entire
/// lifetime of the calling thread (or until disabled via `SS_DISABLE`). Moving or
/// deallocating the buffer while installed can cause undefined behavior on crash signal.
#[inline]
#[allow(unsafe_code)]
pub unsafe fn crash_guard_install_thread_altstack(stack: &mut [u8]) -> Result<(), HalStatus> {
    // SAFETY: Forwarding the caller's safety contract: `stack` remains valid and unmoved
    // for the lifetime of this thread (or until disabled via `SS_DISABLE`).
    let rc = unsafe { ffi::crash_guard_install_thread_altstack(stack) };
    HalStatus::from_raw(rc).into_result()
}

/// Returns `true` if a clean termination signal (`SIGTERM` or `SIGINT`) was received.
#[inline]
pub fn shutdown_requested() -> bool {
    ffi::shutdown_requested()
}

/// Returns the signal number (`SIGTERM`/`SIGINT`) that triggered clean shutdown, or `0`.
#[inline]
pub fn shutdown_signal() -> i32 {
    ffi::shutdown_signal()
}

/// Clears the latched clean shutdown flag and signal number.
#[inline]
pub fn shutdown_clear() {
    ffi::shutdown_clear();
}

/// Format a deterministic, zero-heap `SP16_CRASH sig=...` summary into `out_buf`.
/// Returns the byte length excluding the trailing NUL byte.
#[inline]
pub fn crash_guard_format_summary(
    sig: i32,
    phase: u32,
    clap_hash: u64,
    budget_bytes: u64,
    out_buf: &mut [u8],
) -> usize {
    ffi::crash_guard_format_summary(sig, phase, clap_hash, budget_bytes, out_buf)
}

/// Lock current process mappings into RAM (`mlockall(MCL_CURRENT)` only; `ERR-12`).
#[inline]
pub fn mlock_current_only() -> Result<(), HalStatus> {
    HalStatus::from_raw(ffi::mlock_current_only()).into_result()
}

/// Compute front-panel CRC-16/X-25 (`poly 0x8408` reflected, init `0xFFFF`, final `~crc`).
#[inline]
pub fn crc16_x25(data: &[u8]) -> u16 {
    ffi::crc16_x25(data)
}

/// Pin the calling thread to a single CPU core index.
#[inline]
pub fn rt_set_cpu_affinity(cpu_index: u32) -> Result<(), HalStatus> {
    HalStatus::from_raw(ffi::rt_set_cpu_affinity(cpu_index)).into_result()
}

/// Return `true` iff `sleep_us` is within the bounded RT sleep window `[500, 10_000]` us,
/// guarding against unbounded `SCHED_FIFO` loops starving `sp16-wdog`
/// (`newkernel` `SP16_WDOG_CPU_SILENT` 15 s heartbeat).
#[inline]
pub fn is_safe_rt_sleep_us(sleep_us: u32) -> bool {
    ffi::is_safe_rt_sleep_us(sleep_us)
}

/// SP-16 `CWX4352` LVDS0 native display width in pixels.
pub const HW_DISPLAY_WIDTH: usize = 800;
/// SP-16 `CWX4352` LVDS0 native display height in pixels.
pub const HW_DISPLAY_HEIGHT: usize = 480;
/// Expected RGBA8888 frame size in bytes (`800 * 480 * 4`).
pub const HW_DISPLAY_RGBA_BYTES: usize = HW_DISPLAY_WIDTH * HW_DISPLAY_HEIGHT * 4;
/// Triple-buffered streaming VBO ring slot count for the GLES2 presenter.
pub const GLES2_VBO_SLOTS: u32 = 3;
/// Maximum dirty rectangles tracked per double-buffered `HwDisplay::present_rgba8888_dirty` call.
pub const HW_MAX_DIRTY_RECTS: usize = 32;
/// TDM256 channel count on `hw:ak4458audio,0`.
pub const HW_ALSA_TDM16_CHANNELS: usize = 16;
/// Stereo channel count on `hw:ak4452audio,0` and `hw:ak4452audio,1` (`2ch S24_LE`).
pub const HW_ALSA_STEREO_CHANNELS: usize = 2;
/// Capture stream selector for `HwAlsa::forward_capture`: `hw:ak4452audio,0c` (Line-In).
pub const HW_ALSA_CAPTURE_LINEIN: u32 = 0;
/// Capture stream selector for `HwAlsa::forward_capture`: `hw:ak4452audio,1c` (Prophet-6 Return).
pub const HW_ALSA_CAPTURE_P6_RETURN: u32 = 1;

pub use ffi::{Gles2DrawRunC, HwDirtyRect};

fn validate_optional_path<const N: usize>(
    opt: Option<&str>,
    buf: &mut [u8; N],
) -> Result<Option<usize>, HalStatus> {
    match opt {
        None => Ok(None),
        Some(path) => {
            if path.is_empty() {
                return Err(HalStatus::InvalidArg);
            }
            if is_forbidden_device_path(path) {
                return Err(HalStatus::ForbiddenPath);
            }
            let Some(len) = copy_cstr(path, buf) else {
                return Err(HalStatus::InvalidArg);
            };
            Ok(Some(len))
        }
    }
}

/// Live Mainline Linux 6.12 display handle (`DRM/KMS` dumb-buffer with `/dev/fb0` fallback).
pub struct HwDisplay {
    inner: ffi::HwDisplayHandle,
}

/// Live Mesa `etnaviv` + `kmsro` GBM/EGL/GLES 2.0 presenter borrowing an open
/// [`HwDisplay`]'s DRM master fd, connector, CRTC, and mode.
pub struct HwGles2Presenter<'a> {
    inner: ffi::HwGles2Handle,
    _display: PhantomData<&'a HwDisplay>,
}

impl<'a> HwGles2Presenter<'a> {
    /// Open a `width x height` GBM/EGL/GLES 2.0 presenter reusing `display`
    /// and upload `atlas_alpha` (`atlas_w x atlas_h` 8-bit alpha) as `GL_ALPHA`.
    pub fn open(
        display: &'a HwDisplay,
        width: u32,
        height: u32,
        atlas_alpha: &[u8],
        atlas_w: u32,
        atlas_h: u32,
    ) -> Result<Self, HalStatus> {
        if width == 0
            || height == 0
            || atlas_w == 0
            || atlas_h == 0
            || width > i32::MAX as u32
            || height > i32::MAX as u32
            || atlas_w > i32::MAX as u32
            || atlas_h > i32::MAX as u32
        {
            return Err(HalStatus::InvalidArg);
        }
        let Some(required_atlas) = (atlas_w as usize).checked_mul(atlas_h as usize) else {
            return Err(HalStatus::InvalidArg);
        };
        if atlas_alpha.len() < required_atlas {
            return Err(HalStatus::InvalidArg);
        }
        let Some(pixel_bytes) = (width as usize)
            .checked_mul(height as usize)
            .and_then(|pixels| pixels.checked_mul(4))
        else {
            return Err(HalStatus::InvalidArg);
        };
        if u32::try_from(pixel_bytes).is_err() {
            return Err(HalStatus::InvalidArg);
        }
        ffi::HwGles2Handle::open(&display.inner, width, height, atlas_alpha, atlas_w, atlas_h)
            .map(|inner| Self {
                inner,
                _display: PhantomData,
            })
            .ok_or(HalStatus::SysError)
    }

    /// Draw `vertices_xyuvrgba` (8 floats per vertex: `x,y,u,v,r,g,b,a`) using
    /// the supplied draw runs, optional damage rects (`x,y,w,h` quads), and
    /// rotating VBO slot `0..GLES2_VBO_SLOTS`, then flip the front buffer.
    pub fn present(
        &mut self,
        vertices_xyuvrgba: &[f32],
        runs: &[Gles2DrawRunC],
        damage_rects_xywh: &[i32],
        vbo_slot: u32,
    ) -> Result<(), HalStatus> {
        if vbo_slot >= GLES2_VBO_SLOTS {
            return Err(HalStatus::InvalidArg);
        }
        if vertices_xyuvrgba.len() % 8 != 0 || damage_rects_xywh.len() % 4 != 0 {
            return Err(HalStatus::InvalidArg);
        }
        let Ok(vertex_count) = u32::try_from(vertices_xyuvrgba.len() / 8) else {
            return Err(HalStatus::InvalidArg);
        };
        let Ok(run_count) = u32::try_from(runs.len()) else {
            return Err(HalStatus::InvalidArg);
        };
        let Ok(damage_count) = u32::try_from(damage_rects_xywh.len() / 4) else {
            return Err(HalStatus::InvalidArg);
        };
        HalStatus::from_raw(self.inner.present(
            vertices_xyuvrgba,
            vertex_count,
            runs,
            run_count,
            damage_rects_xywh,
            damage_count,
            vbo_slot,
        ))
        .into_result()
    }

    /// Read the current RGBA8888 framebuffer and flip it to top-down row order.
    pub fn read_rgba8888(&mut self, out_rgba: &mut [u8]) -> Result<(), HalStatus> {
        let Ok(byte_len) = u32::try_from(out_rgba.len()) else {
            return Err(HalStatus::InvalidArg);
        };
        HalStatus::from_raw(self.inner.read_rgba8888(out_rgba, byte_len)).into_result()
    }

    /// Explicitly close the EGL/GBM presenter and release DRM framebuffer IDs.
    #[inline]
    pub fn close(self) {
        drop(self);
    }
}

impl HwDisplay {
    /// Open `/dev/dri/card0` (or `drm_path`) with `/dev/fb0` (or `fb_path`) fallback.
    pub fn open(drm_path: Option<&str>, fb_path: Option<&str>) -> Result<Self, HalStatus> {
        let mut drm_buf = [0u8; MAX_STACK_PATH_LEN + 1];
        let mut fb_buf = [0u8; MAX_STACK_PATH_LEN + 1];
        let drm_len = validate_optional_path(drm_path, &mut drm_buf)?;
        let fb_len = validate_optional_path(fb_path, &mut fb_buf)?;

        let drm_slice = drm_len.map(|n| &drm_buf[..n]);
        let fb_slice = fb_len.map(|n| &fb_buf[..n]);

        ffi::HwDisplayHandle::open(drm_slice, fb_slice)
            .map(|inner| Self { inner })
            .ok_or(HalStatus::SysError)
    }

    /// Convert an `800×480` RGBA8888 framebuffer to XRGB8888/RGB565 and present it.
    pub fn present_rgba8888(&mut self, rgba: &[u8]) -> Result<(), HalStatus> {
        if rgba.len() != HW_DISPLAY_RGBA_BYTES {
            return Err(HalStatus::InvalidArg);
        }
        HalStatus::from_raw(self.inner.present_rgba8888(rgba)).into_result()
    }

    /// Convert and copy only the specified dirty rectangles (plus age-2 double-buffer sync
    /// rectangles on DRM dumb buffers) from an `800×480` RGBA8888 framebuffer and present it.
    /// Passing an empty `rects` slice performs a full-screen present.
    pub fn present_rgba8888_dirty(
        &mut self,
        rgba: &[u8],
        rects: &[HwDirtyRect],
    ) -> Result<(), HalStatus> {
        if rgba.len() != HW_DISPLAY_RGBA_BYTES {
            return Err(HalStatus::InvalidArg);
        }
        HalStatus::from_raw(self.inner.present_rgba8888_dirty(rgba, rects)).into_result()
    }

    /// Return the underlying DRM or framebuffer file descriptor.
    #[inline]
    pub fn fd(&self) -> i32 {
        self.inner.fd()
    }

    /// Explicitly close the display handle (drops DRM master before freeing buffers).
    #[inline]
    pub fn close(self) {
        drop(self);
    }
}

/// Live Mainline Linux 6.12 front-panel SPI (`/dev/spidev0.1`) + `XREADY2` `GPIO_V2` handle.
pub struct HwPanel {
    inner: ffi::HwPanelHandle,
}

impl HwPanel {
    /// Open front-panel SPI (`SPI_MODE_1 | SPI_CS_WORD`, 32 bpw, 1.5 MHz) and `XREADY2` input line.
    pub fn open(
        spidev_path: Option<&str>,
        gpiochip_path: Option<&str>,
        xready2_line: u32,
    ) -> Result<Self, HalStatus> {
        let mut spi_buf = [0u8; MAX_STACK_PATH_LEN + 1];
        let mut gpio_buf = [0u8; MAX_STACK_PATH_LEN + 1];
        let spi_len = validate_optional_path(spidev_path, &mut spi_buf)?;
        let gpio_len = validate_optional_path(gpiochip_path, &mut gpio_buf)?;

        let Ok(line_i32) = i32::try_from(xready2_line) else {
            return Err(HalStatus::InvalidArg);
        };
        if gpio_line_is_forbidden_for_chip(gpiochip_path, line_i32) {
            return Err(HalStatus::ForbiddenPath);
        }

        let spi_slice = spi_len.map(|n| &spi_buf[..n]);
        let gpio_slice = gpio_len.map(|n| &gpio_buf[..n]);

        ffi::HwPanelHandle::open(spi_slice, gpio_slice, xready2_line)
            .map(|inner| Self { inner })
            .ok_or(HalStatus::SysError)
    }

    /// Execute one CRC-16/X-25 clamped 128-byte full-duplex `swab32` panel exchange.
    #[inline]
    pub fn xfer(&mut self, tx_in: &[u8; 128], rx_out: &mut [u8; 128]) -> Result<(), HalStatus> {
        HalStatus::from_raw(self.inner.xfer(tx_in, rx_out)).into_result()
    }

    /// Execute one panel exchange and return the total elapsed microseconds spent waiting
    /// on `XREADY2` and transferring so callers can sleep only the remaining `3 ms` budget.
    #[inline]
    pub fn xfer_timed(
        &mut self,
        tx_in: &[u8; 128],
        rx_out: &mut [u8; 128],
    ) -> Result<u32, HalStatus> {
        let (rc, elapsed_us) = self.inner.xfer_timed(tx_in, rx_out);
        HalStatus::from_raw(rc).into_result()?;
        Ok(elapsed_us)
    }

    /// Return the underlying panel `spidev` file descriptor.
    #[inline]
    pub fn fd(&self) -> i32 {
        self.inner.fd()
    }

    /// Controls whether `Drop` / `close()` preserves `Standby ACK` (`TX[103]=1`) in the final
    /// multi-frame `XREADY2`-gated HardMute shutdown sequence during `poweroff`.
    #[inline]
    pub fn set_standby_on_close(&mut self, standby_ack: bool) {
        self.inner.set_standby_on_close(standby_ack);
    }

    /// Close the panel SPI + GPIO handles with explicit `standby_ack` (`TX[103]`) selection so
    /// `poweroff` never overwrites `TX[103]=1` with `0`.
    #[inline]
    pub fn close_with_standby(mut self, standby_ack: bool) {
        self.inner.set_standby_on_close(standby_ack);
        drop(self);
    }

    /// Send `>= 4` `XREADY2`-gated HardMute frames (`TX[102]=1`, preserving any latched `TX[103]=1`)
    /// and close the panel handles.
    #[inline]
    pub fn close(self) {
        drop(self);
    }
}

/// Live Mainline Linux 6.12 `AD7147` capacitive touch-strip handle (`/dev/spidev2.0`).
pub struct HwStrip {
    inner: ffi::HwStripHandle,
}

impl HwStrip {
    /// Open `AD7147` touch strip (`SPI_MODE_3`, 32 bpw, 1.5 MHz, 1 register per CS frame,
    /// fail-closed `DEVID` `0x147x` verification).
    pub fn open(spidev_path: Option<&str>) -> Result<Self, HalStatus> {
        let mut spi_buf = [0u8; MAX_STACK_PATH_LEN + 1];
        let spi_len = validate_optional_path(spidev_path, &mut spi_buf)?;
        let spi_slice = spi_len.map(|n| &spi_buf[..n]);

        ffi::HwStripHandle::open(spi_slice)
            .map(|inner| Self { inner })
            .ok_or(HalStatus::SysError)
    }

    /// Read ambient-delta, edge-glitch-filtered touch-strip position (`0..=127`) and contact flag.
    pub fn read_pos(&mut self) -> Result<(u8, bool), HalStatus> {
        let (rc, pos, contact) = self.inner.read_pos();
        HalStatus::from_raw(rc).into_result()?;
        Ok((pos, contact))
    }

    /// Return the underlying touch-strip `spidev` file descriptor.
    #[inline]
    pub fn fd(&self) -> i32 {
        self.inner.fd()
    }

    /// Close the touch-strip handle.
    #[inline]
    pub fn close(self) {
        drop(self);
    }
}

/// Live Mainline Linux 6.12 Prophet-6 `DAC7811` (`/dev/spidev4.0`) + `SEL_xDSF_THRU=0` handle.
pub struct HwDac {
    inner: ffi::HwDacHandle,
}

impl HwDac {
    /// Open `DAC7811` (`SPI_MODE_1`, 8 bpw, 1.5 MHz) and hold `SEL_xDSF_THRU` at `0` (`ERR-11`).
    /// Tolerates `-EBUSY` when the kernel DTS `dsf-thru-hog` already holds `SEL_xDSF_THRU=0`.
    pub fn open(
        spidev_path: Option<&str>,
        gpiochip_path: Option<&str>,
        sel_dsf_thru_line: u32,
    ) -> Result<Self, HalStatus> {
        let mut spi_buf = [0u8; MAX_STACK_PATH_LEN + 1];
        let mut gpio_buf = [0u8; MAX_STACK_PATH_LEN + 1];
        let spi_len = validate_optional_path(spidev_path, &mut spi_buf)?;
        let gpio_len = validate_optional_path(gpiochip_path, &mut gpio_buf)?;

        let Ok(line_i32) = i32::try_from(sel_dsf_thru_line) else {
            return Err(HalStatus::InvalidArg);
        };
        if gpio_line_is_forbidden_for_chip(gpiochip_path, line_i32) {
            return Err(HalStatus::ForbiddenPath);
        }

        let spi_slice = spi_len.map(|n| &spi_buf[..n]);
        let gpio_slice = gpio_len.map(|n| &gpio_buf[..n]);

        ffi::HwDacHandle::open(spi_slice, gpio_slice, sel_dsf_thru_line)
            .map(|inner| Self { inner })
            .ok_or(HalStatus::SysError)
    }

    /// Clamp `code` into `[4, 3276]`, apply `0x1000` load control nibble, and write 2 BE bytes.
    #[inline]
    pub fn write_code(&mut self, code: i32) -> Result<(), HalStatus> {
        HalStatus::from_raw(self.inner.write_code(code)).into_result()
    }

    /// Return the underlying `DAC7811` `spidev` file descriptor.
    #[inline]
    pub fn fd(&self) -> i32 {
        self.inner.fd()
    }

    /// Close the `DAC7811` and `SEL_xDSF_THRU` handles.
    #[inline]
    pub fn close(self) {
        drop(self);
    }
}

/// Live Mainline Linux 6.12 Triple-SSI kernel ALSA PCM handle (zero `libasound.so`).
pub struct HwAlsa {
    inner: ffi::HwAlsaHandle,
}

impl HwAlsa {
    /// Parse a `/proc/asound/cards` buffer for an exact `[card_name]` match.
    pub fn parse_cards_buf(cards_text: &str, card_name: &str) -> Option<i32> {
        hw_alsa_parse_cards_buf(cards_text, card_name)
    }

    /// Look up an ALSA card index strictly by card name from `/proc/asound/cards`.
    pub fn find_card_by_name(card_name: &str) -> Option<i32> {
        hw_alsa_find_card_by_name(card_name)
    }

    /// Open `ak4458audio` device `0` playback (`16ch S16_LE TDM256`, blocking `RW_INTERLEAVED`,
    /// prefilled with `periods - 1` silence blocks) via raw kernel PCM ioctls.
    pub fn open_tdm16(rate_hz: u32, period_frames: u32, periods: u32) -> Result<Self, HalStatus> {
        if rate_hz == 0 || period_frames == 0 || periods < 2 {
            return Err(HalStatus::InvalidArg);
        }
        ffi::HwAlsaHandle::open_tdm16(rate_hz, period_frames, periods)
            .map(|inner| Self { inner })
            .ok_or(HalStatus::SysError)
    }

    /// Open unlinked `O_NONBLOCK` `ak4452audio` streams (master `0p`/`0c` before slave `1p`/`1c`).
    #[inline]
    pub fn open_ak4452_streams(
        &mut self,
        open_master_0p: bool,
        open_master_0c: bool,
        open_slave_1p: bool,
        open_slave_1c: bool,
    ) -> Result<(), HalStatus> {
        HalStatus::from_raw(self.inner.open_ak4452_streams(
            open_master_0p,
            open_master_0c,
            open_slave_1p,
            open_slave_1c,
        ))
        .into_result()
    }

    /// Explicitly start all opened Triple-SSI ALSA streams in mandatory master-first order
    /// (`ak4452,0p -> ak4452,0c -> ak4452,1p -> ak4452,1c -> ak4458,0p`).
    #[inline]
    pub fn start_streams(&mut self) -> Result<(), HalStatus> {
        HalStatus::from_raw(self.inner.start_streams()).into_result()
    }

    /// Cap capture ring drift on `capture_stream_idx` (`HW_ALSA_CAPTURE_LINEIN` or
    /// `HW_ALSA_CAPTURE_P6_RETURN`) to `<= max_lag_periods` (`<= 2` typical) via
    /// `SNDRV_PCM_IOCTL_FORWARD` (or zero-syscall mapped control page), returning skipped frames.
    #[inline]
    pub fn forward_capture(
        &mut self,
        capture_stream_idx: u32,
        max_lag_periods: u32,
    ) -> Result<u32, HalStatus> {
        let (rc, skipped) = self
            .inner
            .forward_capture(capture_stream_idx, max_lag_periods);
        HalStatus::from_raw(rc).into_result()?;
        Ok(skipped)
    }

    /// Write interleaved 16-channel `S16_LE` frames with automatic `-EPIPE` prefill+restart recovery.
    /// Returns the number of XRUN recoveries triggered during this write.
    pub fn write_tdm16(&mut self, interleaved: &[i16], frames: u32) -> Result<u32, HalStatus> {
        let Some(needed_samples) = (frames as usize).checked_mul(HW_ALSA_TDM16_CHANNELS) else {
            return Err(HalStatus::InvalidArg);
        };
        if interleaved.len() < needed_samples {
            return Err(HalStatus::InvalidArg);
        }
        let (rc, xruns) = self.inner.write_tdm16(interleaved, frames);
        HalStatus::from_raw(rc).into_result()?;
        Ok(xruns)
    }

    /// Non-blocking write of stereo `S24_LE` frames to `hw:ak4452audio,0` playback (Phones).
    pub fn write_ak4452_phones(
        &mut self,
        interleaved_s24: &[i32],
        frames: u32,
    ) -> Result<u32, HalStatus> {
        let Some(needed_samples) = (frames as usize).checked_mul(HW_ALSA_STEREO_CHANNELS) else {
            return Err(HalStatus::InvalidArg);
        };
        if interleaved_s24.len() < needed_samples {
            return Err(HalStatus::InvalidArg);
        }
        let (rc, xruns) = self.inner.write_ak4452_phones(interleaved_s24, frames);
        HalStatus::from_raw(rc).into_result()?;
        Ok(xruns)
    }

    /// Non-blocking read of stereo `S24_LE` frames from `hw:ak4452audio,0` capture (Line-In).
    pub fn read_ak4452_linein(
        &mut self,
        interleaved_s24: &mut [i32],
        frames: u32,
    ) -> Result<u32, HalStatus> {
        let Some(needed_samples) = (frames as usize).checked_mul(HW_ALSA_STEREO_CHANNELS) else {
            return Err(HalStatus::InvalidArg);
        };
        if interleaved_s24.len() < needed_samples {
            return Err(HalStatus::InvalidArg);
        }
        let (rc, xruns) = self.inner.read_ak4452_linein(interleaved_s24, frames);
        HalStatus::from_raw(rc).into_result()?;
        Ok(xruns)
    }

    /// Non-blocking write of stereo `S24_LE` frames to `hw:ak4452audio,1` playback (Prophet-6 Send).
    pub fn write_ak4452_p6_send(
        &mut self,
        interleaved_s24: &[i32],
        frames: u32,
    ) -> Result<u32, HalStatus> {
        let Some(needed_samples) = (frames as usize).checked_mul(HW_ALSA_STEREO_CHANNELS) else {
            return Err(HalStatus::InvalidArg);
        };
        if interleaved_s24.len() < needed_samples {
            return Err(HalStatus::InvalidArg);
        }
        let (rc, xruns) = self.inner.write_ak4452_p6_send(interleaved_s24, frames);
        HalStatus::from_raw(rc).into_result()?;
        Ok(xruns)
    }

    /// Non-blocking read of stereo `S24_LE` frames from `hw:ak4452audio,1` capture (Prophet-6 Return).
    pub fn read_ak4452_p6_return(
        &mut self,
        interleaved_s24: &mut [i32],
        frames: u32,
    ) -> Result<u32, HalStatus> {
        let Some(needed_samples) = (frames as usize).checked_mul(HW_ALSA_STEREO_CHANNELS) else {
            return Err(HalStatus::InvalidArg);
        };
        if interleaved_s24.len() < needed_samples {
            return Err(HalStatus::InvalidArg);
        }
        let (rc, xruns) = self.inner.read_ak4452_p6_return(interleaved_s24, frames);
        HalStatus::from_raw(rc).into_result()?;
        Ok(xruns)
    }

    /// Return the primary `ak4458audio,0` PCM file descriptor.
    #[inline]
    pub fn fd(&self) -> i32 {
        self.inner.fd()
    }

    /// Close all opened Triple-SSI PCM streams strictly in `RED-09` slave-first order.
    #[inline]
    pub fn close(self) {
        drop(self);
    }
}

/// Resolve a `GPIO_V2` chip path and line offset by DTS `line_name` or fallback `chip_label`
/// (e.g., `"20ac000.gpio"`), strictly enforcing `H-05` (`GPIO3_IO29` / pin 93 forbidden).
/// Writes the resolved UTF-8 chip path into `out_chip_buf` and returns `(path_len, line_offset)`.
pub fn hw_gpio_find_line(
    line_name: Option<&str>,
    fallback_label: Option<&str>,
    fallback_offset: u32,
    out_chip_buf: &mut [u8],
) -> Result<(usize, u32), HalStatus> {
    let mut name_buf = [0u8; MAX_STACK_TOKEN_LEN + 1];
    let mut label_buf = [0u8; MAX_STACK_TOKEN_LEN + 1];
    let name_len = match line_name {
        None | Some("") => None,
        Some(s) => Some(copy_cstr(s, &mut name_buf).ok_or(HalStatus::InvalidArg)?),
    };
    let label_len = match fallback_label {
        None | Some("") => None,
        Some(s) => Some(copy_cstr(s, &mut label_buf).ok_or(HalStatus::InvalidArg)?),
    };
    let (rc, written_len, offset) = ffi::hw_gpio_find_line_cstr(
        name_len.map(|n| &name_buf[..n]),
        label_len.map(|n| &label_buf[..n]),
        fallback_offset,
        out_chip_buf,
    );
    HalStatus::from_raw(rc).into_result()?;
    Ok((written_len, offset))
}

/// Set a `GPIO_V2` output line safely, strictly enforcing `H-05` (`GPIO3_IO29` / pin 93 forbidden)
/// and `ERR-11` (`SEL_xDSF_THRU` / `GPIO5_IO05` / pin 133 = `0` only).
pub fn hw_gpio_set_output_line(
    gpiochip_path: &str,
    line: u32,
    high: bool,
) -> Result<(), HalStatus> {
    let mut path_buf = [0u8; MAX_STACK_PATH_LEN + 1];
    let Some(len) = copy_cstr(gpiochip_path, &mut path_buf) else {
        return Err(HalStatus::InvalidArg);
    };
    HalStatus::from_raw(ffi::hw_gpio_set_output_line_cstr(
        &path_buf[..len],
        line,
        high,
    ))
    .into_result()
}

/// Toggle analog input limiter `LMT_xOFF_ON` (`GPIO5_IO06` / `"LMT_xOFF_ON"`) via `GPIO_V2`.
#[inline]
pub fn hw_gpio_set_limiter(enabled: bool) -> Result<(), HalStatus> {
    HalStatus::from_raw(ffi::hw_gpio_set_limiter(enabled)).into_result()
}

/// Toggle DIN MIDI THRU switch `MIDI_PASS` (`GPIO1_IO05` / `"MIDI_PASS"`) via `GPIO_V2`.
#[inline]
pub fn hw_gpio_set_midi_pass(enabled: bool) -> Result<(), HalStatus> {
    HalStatus::from_raw(ffi::hw_gpio_set_midi_pass(enabled)).into_result()
}

/// Reset `MIDI_PASS` to `0` and release held `GPIO_V2` output line descriptors cleanly on exit.
#[inline]
pub fn hw_gpio_release_all() {
    ffi::hw_gpio_release_all();
}

/// Pure `/proc/asound/cards` buffer parser matching `[card_name]` strictly.
pub fn hw_alsa_parse_cards_buf(cards_text: &str, card_name: &str) -> Option<i32> {
    let mut name_buf = [0u8; MAX_STACK_TOKEN_LEN + 1];
    let name_len = copy_cstr(card_name, &mut name_buf)?;
    let idx = ffi::hw_alsa_parse_cards_buf(cards_text.as_bytes(), &name_buf[..name_len]);
    if idx >= 0 {
        Some(idx)
    } else {
        None
    }
}

/// Resolve an ALSA card index by exact card ID from `/proc/asound/cards`.
pub fn hw_alsa_find_card_by_name(card_name: &str) -> Option<i32> {
    let mut name_buf = [0u8; MAX_STACK_TOKEN_LEN + 1];
    let name_len = copy_cstr(card_name, &mut name_buf)?;
    let idx = ffi::hw_alsa_find_card_by_name_cstr(&name_buf[..name_len]);
    if idx >= 0 {
        Some(idx)
    } else {
        None
    }
}

/// Set `pwm-backlight*` sysfs brightness using calibrated step `1..=5` (`INV-MS-BL`).
pub fn hw_backlight_set_step(dir_path: &str, step: u8) -> Result<(), HalStatus> {
    let mut path_buf = [0u8; MAX_STACK_PATH_LEN + 1];
    let Some(len) = copy_cstr(dir_path, &mut path_buf) else {
        return Err(HalStatus::InvalidArg);
    };
    HalStatus::from_raw(ffi::hw_backlight_set_step_cstr(&path_buf[..len], step)).into_result()
}

/// Set calling thread scheduling policy to `SCHED_FIFO` with priority `prio` (`1..=99`).
#[inline]
pub fn hw_rt_set_fifo(prio: i32) -> Result<(), HalStatus> {
    HalStatus::from_raw(ffi::hw_rt_set_fifo(prio)).into_result()
}

/// Sleep for `us` microseconds using `CLOCK_MONOTONIC` (`clock_nanosleep`).
#[inline]
pub fn hw_sleep_us(us: u32) -> Result<(), HalStatus> {
    HalStatus::from_raw(ffi::hw_sleep_us(us)).into_result()
}

/// Best-effort release of the kernel boot display hold (`boot_display_hold_ms=0`).
pub fn release_boot_display_hold() -> Result<(), HalStatus> {
    HalStatus::from_raw(ffi::release_boot_display_hold()).into_result()
}

/// Pure parser for Linux thermal sysfs strings, auto-scaling degrees C (`|v| < 1000`) to
/// millidegrees C within `[-50_000, 150_000]`.
pub fn hw_parse_thermal_millic_buf(text: &str) -> Result<i32, HalStatus> {
    let (rc, millic) = ffi::hw_parse_thermal_millic_buf(text.as_bytes());
    HalStatus::from_raw(rc).into_result()?;
    Ok(millic)
}

/// Read SoC temperature in millidegrees C from `/sys/class/thermal/thermal_zone0/temp`
/// (or custom `sysfs_path`), auto-scaling degrees vs millidegrees.
pub fn hw_read_thermal_millic(sysfs_path: Option<&str>) -> Result<i32, HalStatus> {
    let mut path_buf = [0u8; MAX_STACK_PATH_LEN + 1];
    let path_len = validate_optional_path(sysfs_path, &mut path_buf)?;
    let path_slice = path_len.map(|n| &path_buf[..n]);
    let (rc, millic) = ffi::hw_read_thermal_millic_cstr(path_slice);
    HalStatus::from_raw(rc).into_result()?;
    Ok(millic)
}

/// Passive `GPIO_V2` read of `USBPWR_OC` (`GPIO4_IO14` / `"USBPWR_OC"`, active-LOW).
/// Returns `Ok(true)` when USB-A over-current fault is asserted.
pub fn hw_read_usb_overcurrent(gpiochip_path: Option<&str>, line: u32) -> Result<bool, HalStatus> {
    let mut path_buf = [0u8; MAX_STACK_PATH_LEN + 1];
    let path_len = validate_optional_path(gpiochip_path, &mut path_buf)?;
    let Ok(line_i32) = i32::try_from(line) else {
        return Err(HalStatus::InvalidArg);
    };
    if gpio_line_is_forbidden_for_chip(gpiochip_path, line_i32) {
        return Err(HalStatus::ForbiddenPath);
    }
    let path_slice = path_len.map(|n| &path_buf[..n]);
    let (rc, fault) = ffi::hw_read_usb_overcurrent_cstr(path_slice, line);
    HalStatus::from_raw(rc).into_result()?;
    Ok(fault)
}

/// RAII handle around POSIX `dlopen`/`dlsym`/`dlclose` (zero external crate dependencies).
pub struct SysDynLib {
    inner: ffi::SysDynLibHandle,
}

impl SysDynLib {
    /// Load a shared library (`RTLD_NOW | (RTLD_GLOBAL | RTLD_LOCAL)`), rejecting forbidden paths.
    pub fn open(path: &str, global_syms: bool) -> Result<Self, HalStatus> {
        if path.is_empty() {
            return Err(HalStatus::InvalidArg);
        }
        if is_forbidden_device_path(path) {
            return Err(HalStatus::ForbiddenPath);
        }
        let mut path_buf = [0u8; MAX_STACK_PATH_LEN + 1];
        let Some(len) = copy_cstr(path, &mut path_buf) else {
            return Err(HalStatus::InvalidArg);
        };
        ffi::SysDynLibHandle::open(&path_buf[..len], global_syms)
            .map(|inner| Self { inner })
            .ok_or(HalStatus::SysError)
    }

    /// Resolve a symbol by NUL-free ASCII name via `dlsym`.
    pub fn symbol(&self, name: &str) -> Option<core::ptr::NonNull<core::ffi::c_void>> {
        let mut sym_buf = [0u8; MAX_STACK_TOKEN_LEN + 1];
        let len = copy_cstr(name, &mut sym_buf)?;
        self.inner.symbol(&sym_buf[..len])
    }

    /// Explicitly unload the dynamic library (`dlclose`).
    #[inline]
    pub fn close(self) {
        drop(self);
    }
}

/// Available and total filesystem capacity reported by `statvfs(2)`.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct FsSpaceStats {
    pub avail_bytes: u64,
    pub total_bytes: u64,
}

/// Query filesystem available and total capacity in bytes via `statvfs(2)`.
pub fn sys_statvfs(path: &str) -> Result<FsSpaceStats, HalStatus> {
    if path.is_empty() {
        return Err(HalStatus::InvalidArg);
    }
    if is_forbidden_device_path(path) {
        return Err(HalStatus::ForbiddenPath);
    }
    let mut path_buf = [0u8; MAX_STACK_PATH_LEN + 1];
    let Some(len) = copy_cstr(path, &mut path_buf) else {
        return Err(HalStatus::InvalidArg);
    };
    let (rc, avail_bytes, total_bytes) = ffi::sys_statvfs_bytes_cstr(&path_buf[..len]);
    HalStatus::from_raw(rc).into_result()?;
    Ok(FsSpaceStats {
        avail_bytes,
        total_bytes,
    })
}

/// Outcome returned by `sys_futex_wait`.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum FutexWaitOutcome {
    /// Woken by `sys_futex_wake` (or `EINTR`).
    Woken,
    /// Atomic word no longer matched `expected` (`EAGAIN`) before sleeping.
    ValueChanged,
    /// Wait exceeded `timeout_us` (`ETIMEDOUT`).
    TimedOut,
}

/// Block on `word` while `*word == expected` via Linux `FUTEX_WAIT_PRIVATE`.
/// Pass `timeout_us = None` (or `Some(0)`) to wait without a timeout.
pub fn sys_futex_wait(
    word: &core::sync::atomic::AtomicU32,
    expected: u32,
    timeout_us: Option<u32>,
) -> Result<FutexWaitOutcome, HalStatus> {
    let rc = ffi::sys_futex_wait(word, expected, timeout_us.unwrap_or(0));
    match rc {
        0 => Ok(FutexWaitOutcome::Woken),
        1 => Ok(FutexWaitOutcome::ValueChanged),
        2 => Ok(FutexWaitOutcome::TimedOut),
        err => Err(HalStatus::from_raw(err)),
    }
}

/// Wake up to `max_waiters` threads sleeping on `word` via Linux `FUTEX_WAKE_PRIVATE`.
pub fn sys_futex_wake(
    word: &core::sync::atomic::AtomicU32,
    max_waiters: u32,
) -> Result<u32, HalStatus> {
    let rc = ffi::sys_futex_wake(word, max_waiters);
    if rc >= 0 {
        Ok(rc as u32)
    } else {
        Err(HalStatus::from_raw(rc))
    }
}

/// Set calling thread scheduling policy to `SCHED_FIFO` with priority `prio` (`1..=99`).
#[inline]
pub fn sys_sched_set_fifo(prio: i32) -> Result<(), HalStatus> {
    HalStatus::from_raw(ffi::sys_sched_set_fifo(prio)).into_result()
}

/// Reset calling thread scheduling policy to `SCHED_OTHER` (`priority = 0`).
#[inline]
pub fn sys_sched_set_other() -> Result<(), HalStatus> {
    HalStatus::from_raw(ffi::sys_sched_set_other()).into_result()
}

/// Flush all dirty kernel filesystem caches via Linux `sync(2)`.
#[inline]
pub fn sys_sync_all() -> Result<(), HalStatus> {
    HalStatus::from_raw(ffi::sys_sync_all()).into_result()
}

/// Remount `mountpoint` read-only via `mount(NULL, mountpoint, NULL, MS_REMOUNT | MS_RDONLY, NULL)`.
pub fn sys_remount_readonly(mountpoint: &str) -> Result<(), HalStatus> {
    let mut path_buf = [0u8; MAX_STACK_PATH_LEN + 1];
    let Some(len) = copy_cstr(mountpoint, &mut path_buf) else {
        return Err(HalStatus::InvalidArg);
    };
    HalStatus::from_raw(ffi::sys_remount_readonly_cstr(&path_buf[..len])).into_result()
}

/// Remount `mountpoint` read-write via `mount(NULL, mountpoint, NULL, MS_REMOUNT, NULL)`.
pub fn sys_remount_readwrite(mountpoint: &str) -> Result<(), HalStatus> {
    let mut path_buf = [0u8; MAX_STACK_PATH_LEN + 1];
    let Some(len) = copy_cstr(mountpoint, &mut path_buf) else {
        return Err(HalStatus::InvalidArg);
    };
    HalStatus::from_raw(ffi::sys_remount_readwrite_cstr(&path_buf[..len])).into_result()
}

/// Cleanly unmount `mountpoint` via `umount2(mountpoint, 0)` (NEVER lazy detach).
pub fn sys_umount_clean(mountpoint: &str) -> Result<(), HalStatus> {
    let mut path_buf = [0u8; MAX_STACK_PATH_LEN + 1];
    let Some(len) = copy_cstr(mountpoint, &mut path_buf) else {
        return Err(HalStatus::InvalidArg);
    };
    HalStatus::from_raw(ffi::sys_umount_clean_cstr(&path_buf[..len])).into_result()
}

/// Bind or unbind a USB Mass Storage gadget LUN backing file (`lun_file`), strictly enforcing
/// partition-only backing (`/dev/mmcblk<d>p<1..=15>`, `/dev/sd<a..=z><1..=15>`, or `""` to unbind)
/// and rejecting raw disks (`/dev/mmcblk0`), `boot0`/`boot1`/`rpmb`, `/dev/mtd*`, `/dev/ubi*`, `/dev/mem`.
pub fn sys_usb_gadget_set_lun(lun_file: &str, backing_partition: &str) -> Result<(), HalStatus> {
    let mut lun_buf = [0u8; MAX_STACK_PATH_LEN + 1];
    let Some(lun_len) = copy_cstr(lun_file, &mut lun_buf) else {
        return Err(HalStatus::InvalidArg);
    };
    let mut backing_buf = [0u8; MAX_STACK_TOKEN_LEN + 1];
    let backing_slice: &[u8] = if backing_partition.is_empty() {
        &[0u8]
    } else {
        let Some(blen) = copy_cstr(backing_partition, &mut backing_buf) else {
            return Err(HalStatus::ForbiddenPath);
        };
        &backing_buf[..blen]
    };
    HalStatus::from_raw(ffi::sys_usb_gadget_set_lun_cstr(
        &lun_buf[..lun_len],
        backing_slice,
    ))
    .into_result()
}

/// GC320 2D blitter context (ETNA_PIPE_2D, DRM/etnaviv). RAII closes the DRM fd on drop.
pub struct Gc320Blitter {
    ctx: ffi::Sp16Gc320Ctx,
    closed: bool,
}

impl Gc320Blitter {
    /// Probe `/dev/dri/renderD128..129,card0..1` for an `etnaviv` GC320 (`0x320`).
    /// Returns `Err(Unsupported)` when no GC320 is present.
    pub fn open(mask_way: u8, whole_step: u8) -> Result<Self, HalStatus> {
        let (rc, ctx) = ffi::gc320_open(mask_way, whole_step);
        match rc {
            0 => Ok(Self { ctx, closed: false }),
            other => {
                let _ = ctx;
                Err(HalStatus::from_raw(other))
            }
        }
    }

    /// Update calibration (`mask_way <= 2`, `whole_step <= 1`).
    pub fn set_calibration(&mut self, mask_way: u8, whole_step: u8) -> Result<(), HalStatus> {
        HalStatus::from_raw(ffi::gc320_set_calibration(
            &mut self.ctx,
            mask_way,
            whole_step,
        ))
        .into_result()
    }

    /// Record a job proof (submitted vs observed seq). Returns `Err(SysError)` on hung mismatch.
    pub fn record_job_proof(
        &mut self,
        submitted_seq: u32,
        observed_seq: u32,
    ) -> Result<(), HalStatus> {
        HalStatus::from_raw(ffi::gc320_record_job_proof(
            &mut self.ctx,
            submitted_seq,
            observed_seq,
        ))
        .into_result()
    }

    /// GPU model (`0x320` when available).
    pub fn gpu_model(&self) -> u32 {
        self.ctx.gpu_model
    }

    /// Whether a GC320 device was successfully probed.
    pub fn is_available(&self) -> bool {
        self.ctx.available
    }

    /// Jobs submitted counter.
    pub fn jobs_submitted(&self) -> u32 {
        self.ctx.jobs_submitted
    }

    /// Jobs proven counter (saturated at `u32::MAX`).
    pub fn jobs_proven(&self) -> u32 {
        self.ctx.jobs_proven
    }

    /// Hung/error counter (saturated at `u32::MAX`).
    pub fn hung_errors(&self) -> u32 {
        self.ctx.hung_errors
    }

    /// Explicit close.
    pub fn close(mut self) {
        self.close_inner();
    }

    fn close_inner(&mut self) {
        if !self.closed {
            ffi::gc320_close(&mut self.ctx);
            self.closed = true;
        }
    }
}

impl Drop for Gc320Blitter {
    fn drop(&mut self) {
        self.close_inner();
    }
}

/// Validate GC320 surface geometry (width/height <= 8192, width%8==0, bpp 2|4, stride aligned).
pub fn gc320_validate_surface_geometry(
    width: u32,
    height: u32,
    stride: u32,
    bpp: u8,
) -> Result<(), HalStatus> {
    HalStatus::from_raw(ffi::gc320_validate_surface_geometry(
        width, height, stride, bpp,
    ))
    .into_result()
}

/// Pioneer PU power stats snapshot from `/sys/kernel/debug/pioneer_PU_stats` (read-only).
#[derive(Copy, Clone, Eq, PartialEq, Debug, Default)]
pub struct PuPowerStats {
    pub on_count: u64,
    pub off_count: u64,
    pub pdn_timeouts: u64,
    pub is_on: bool,
    pub available: bool,
}

/// Read Pioneer PU stats from the default debugfs path or a safe test override.
pub fn read_pu_stats(path_override: Option<&str>) -> Result<PuPowerStats, HalStatus> {
    let (rc, out) = match path_override {
        None => ffi::read_pu_stats(None),
        Some(p) => {
            let mut buf = [0u8; MAX_STACK_PATH_LEN + 1];
            let Some(len) = copy_cstr(p, &mut buf) else {
                return Err(HalStatus::InvalidArg);
            };
            ffi::read_pu_stats(Some(&buf[..len]))
        }
    };
    HalStatus::from_raw(rc).into_result()?;
    Ok(PuPowerStats {
        on_count: out.on_count,
        off_count: out.off_count,
        pdn_timeouts: out.pdn_timeouts,
        is_on: out.is_on,
        available: out.available,
    })
}

/// Display color preset matching screen-color semantics (DRM CTM).
#[repr(i32)]
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum DisplayColorPreset {
    Normal = 0,
    Dim = 1,
    Warm = 2,
    Night = 3,
    Grey = 4,
}

/// Return fixed-point S31.32 DRM CTM 3x3 matrix (row-major) for a color preset.
pub fn color_preset_ctm_matrix(preset: DisplayColorPreset) -> Result<[i64; 9], HalStatus> {
    let (rc, m) = ffi::color_preset_ctm_matrix(preset as i32);
    HalStatus::from_raw(rc).into_result()?;
    Ok(m)
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::ffi;
    use super::*;

    #[test]
    fn zero_flash_and_hardware_forbidden_paths_are_rejected() {
        let forbidden = [
            "",
            "/dev/mtd0",
            "/dev/mtdblock0",
            "/dev/./mtd0",
            "/dev/foo/../ubi0",
            "/dev/ubi_ctrl",
            "/dev/mmcblk0",
            "/dev/mmcblk0p1",
            "/dev/mmcblk0boot0",
            "/dev/mmcblk0boot1",
            "/dev/mmcblk0rpmb",
            "/dev/mmcblk1boot0",
            "boot0",
            "boot1",
            "rpmb",
            "/dev/subucom_spi0.0",
            "/dev/ttymxc1",
            "/dev/watchdog",                             // safety-guard-literal
            "/dev/watchdog0",                            // safety-guard-literal
            "/sys/class/backlight/backlight/brightness", // safety-guard-literal
            "/dev/mem",
            "/dev/kmem",
            "/dev/port",
            "/dev/./port",
            "/dev/gpiodrv", // safety-guard-literal
            "/dev/foo/../gpiodrv",
            "/dev/subucom_spi0.1\0/dev/mtd0",
        ];

        for path in forbidden {
            assert!(is_forbidden_device_path(path));
        }

        let allowed = [
            "/dev/spidev0.1",
            "/dev/subucom_spi0.1",
            "/dev/spidev2.0",
            "/dev/spidev4.0",
            "/dev/dri/card0",
            "/dev/dri/renderD128",
            "/sys/class/backlight/pwm-backlight.1/brightness",
            "/mnt/sp16/apps/sp16live/app.ini",
        ];

        for path in allowed {
            assert!(!is_forbidden_device_path(path));
            assert_eq!(validate_device_path(path), Ok(()));
        }
    }

    #[test]
    fn led_dimmer_dac_and_crc_match_silicon_contract() {
        assert_eq!(clamp_led_rgb(-5), 0);
        assert_eq!(clamp_led_rgb(74), 74);
        assert_eq!(clamp_led_rgb(255), 74);

        assert_eq!(clamp_dimmer(0), 1);
        assert_eq!(clamp_dimmer(3), 3);
        assert_eq!(clamp_dimmer(9), 4);

        assert_eq!(dac7811_encode_word_and_be(0), (0x1004, [0x10, 0x04]));
        assert_eq!(dac7811_encode_word_and_be(4095), (0x1CCC, [0x1C, 0xCC]));
        assert_eq!(dac7811_encode_be(1000), [0x13, 0xE8]);

        assert_eq!(crc16_x25(b"123456789"), 0x906E);
    }

    #[test]
    fn backlight_steps_and_paths_enforce_inv_ms_bl() {
        assert_eq!(backlight_step_to_pwm(0), 0x13);
        assert_eq!(backlight_step_to_pwm(1), 0x13);
        assert_eq!(backlight_step_to_pwm(2), 0x2C);
        assert_eq!(backlight_step_to_pwm(3), 0x5B);
        assert_eq!(backlight_step_to_pwm(4), 0x9E);
        assert_eq!(backlight_step_to_pwm(5), 0xF8);
        assert_eq!(backlight_step_to_pwm(6), 0xF8);
        assert_eq!(backlight_step_to_pwm(255), 0xF8);

        assert!(is_valid_backlight_path(
            "/sys/class/backlight/pwm-backlight/brightness"
        ));
        assert!(is_valid_backlight_path(
            "/sys/class/backlight/pwm-backlight.1/brightness"
        ));
        assert!(is_valid_backlight_path(
            "/sys/class/backlight/pwm-backlight-0/brightness"
        ));

        let invalid = [
            "",
            "/sys/class/backlight/backlight/brightness", // safety-guard-literal
            "/sys/class/backlight/backlight.0/brightness", // safety-guard-literal
            "/sys/class/backlight/pwm-backlight.1/../backlight/brightness",
            "/sys/class/backlight/pwm-backlight..1/brightness",
            "/sys/class/backlight/pwm-backlight.1/max_brightness",
            "/sys/class/backlight/pwm-backlight.1/brightness/extra",
            "/sys/class/backlight/pwm-backlight.1/./brightness",
            "/sys/class/backlight/pwm-backlight.1/brightness\0",
        ];
        for path in invalid {
            assert!(!is_valid_backlight_path(path));
        }
    }

    #[test]
    fn gpio_h05_and_err11_guards() {
        assert!(gpio_line_is_forbidden(None, 93));
        assert!(gpio_line_is_forbidden(Some("GPIO3_IO29"), -1));
        assert!(gpio_line_is_forbidden(Some("gpio3_io29"), 0));
        assert!(gpio_line_is_forbidden(Some("SABRESD_POWER_OFF"), -1));
        assert!(gpio_line_is_forbidden(Some("sabresd_power_off"), 12));
        assert!(gpio_line_is_forbidden(Some("bad\0name"), 1));

        assert!(!gpio_line_is_forbidden(None, 133));
        assert!(!gpio_line_is_forbidden(Some("SEL_xDSF_THRU"), 133));
        assert!(!gpio_line_is_forbidden(Some("LMT_xOFF_ON"), 134));
        assert!(!gpio_line_is_forbidden(Some("MIDI_PASS"), 5));

        assert!(gpio_sel_dsf_thru_allowed_value(0));
        assert!(!gpio_sel_dsf_thru_allowed_value(1));
        assert!(!gpio_sel_dsf_thru_allowed_value(255));
    }

    #[test]
    fn dac7811_lut_and_slew_enforce_silicon_limits() {
        for raw in 0u16..=56 {
            assert_eq!(dac7811_lut_code(raw), 4);
        }
        assert_eq!(dac7811_lut_code(1023), 3276);
        assert_eq!(dac7811_lut_code(2048), 3276);

        let mut prev = 0u16;
        for raw in 0u16..=1023 {
            let cur = dac7811_lut_code(raw);
            assert!((4..=3276).contains(&cur));
            assert!(cur >= prev);
            prev = cur;
        }
        // Exponential shape check: midpoint sits far below linear midpoint (~1640)
        let mid = dac7811_lut_code(540);
        assert!((51..300).contains(&mid));

        // Slew enforces minimum 50.0 ms time constant
        let s_fast = dac7811_slew_step(4.0, 3276.0, 3.0, 1.0);
        let s_min = dac7811_slew_step(4.0, 3276.0, 3.0, 50.0);
        assert!((s_fast - s_min).abs() < 1e-4);
        let expected_3ms = 4.0 + (3.0 / 50.0) * (3276.0 - 4.0);
        assert!((s_min - expected_3ms).abs() < 1e-3);

        // Slower slew (100 ms) moves half as fast as 50 ms
        let s_slow = dac7811_slew_step(4.0, 3276.0, 3.0, 100.0);
        assert!(s_slow > 4.0 && s_slow < s_min);

        // Clamps out-of-range and scrubs non-finite inputs
        assert_eq!(dac7811_slew_step(0.0, 5000.0, 50.0, 50.0), 3276.0);
        assert_eq!(dac7811_slew_step(5000.0, -10.0, 50.0, 50.0), 4.0);
        assert_eq!(dac7811_slew_step(100.0, 200.0, 0.0, 50.0), 100.0);
        assert_eq!(dac7811_slew_step(100.0, 200.0, -5.0, 50.0), 100.0);
        assert_eq!(dac7811_slew_step(f32::NAN, 500.0, 50.0, 50.0), 500.0);
        assert_eq!(dac7811_slew_step(100.0, f32::NAN, 50.0, 50.0), 100.0);
        assert_eq!(dac7811_slew_step(100.0, f32::INFINITY, 50.0, 50.0), 100.0);
    }

    #[test]
    fn ad7147_wire_encoding_decoding_and_cdc_spi_32_guard() {
        assert_eq!(ad7147_encode_write(0x0005, 0xABCD), 0xE005_ABCD);
        assert_eq!(ad7147_encode_write(0xFFFF, 0x1234), 0xE3FF_1234);
        assert_eq!(ad7147_encode_read(0x000B), 0xE40B_0000);
        assert_eq!(ad7147_encode_read(0xFFFF), 0xE7FF_0000);

        let forbidden_req = 0x4001_7000u32 | 0x6u32;
        assert!(ad7147_is_forbidden_ioctl(forbidden_req));
        assert!(!ad7147_is_forbidden_ioctl(forbidden_req - 1));
        assert!(!ad7147_is_forbidden_ioctl(forbidden_req + 1));

        assert_eq!(ad7147_decode_pos(0x00, 0x80), (0x7F, true));
        assert_eq!(ad7147_decode_pos(0x7F, 0x00), (0x00, false));
        assert_eq!(ad7147_decode_pos(0x20, 0xFF), (0x5F, true));
        assert_eq!(ad7147_decode_pos(0x20, 0x7F), (0x5F, false));
    }

    #[test]
    fn swab32_inplace_round_trips_and_preserves_tail() {
        let mut buf = [0x01, 0x02, 0x03, 0x04, 0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF];
        let orig = buf;
        swab32_inplace(&mut buf);
        assert_eq!(
            buf,
            [0x04, 0x03, 0x02, 0x01, 0xDD, 0xCC, 0xBB, 0xAA, 0xEE, 0xFF]
        );
        swab32_inplace(&mut buf);
        assert_eq!(buf, orig);
    }

    #[test]
    fn boot_contract_next_target_validation_and_atomic_write() {
        assert!(is_valid_next_target("menu"));
        assert!(is_valid_next_target("poweroff"));
        assert!(is_valid_next_target("sp16live"));
        assert!(is_valid_next_target("app_01-beta"));
        assert!(is_valid_next_target("a2345678901234567890123456789012"));

        let invalid = [
            "",
            "a23456789012345678901234567890123",
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "menu/sub",
            "../menu",
            "menu.txt",
            "MENU",
            "menu\n",
            "menu\0",
            "menu ",
        ];
        for bad in invalid {
            assert!(!is_valid_next_target(bad));
        }

        assert_eq!(
            write_next_target("/dev/mtd0", "menu"),
            Err(HalStatus::ForbiddenPath)
        );
        assert_eq!(
            write_next_target("/tmp/sp16-next-invalid", "../bad"),
            Err(HalStatus::InvalidArg)
        );

        let pid = std::process::id();
        let dir = std::env::temp_dir().join(std::format!("sp16_hal_next_{pid}"));
        let mk_ok = std::fs::create_dir_all(&dir).is_ok();
        assert!(mk_ok);

        let target_path = dir.join("sp16-next");
        let tmp_path = dir.join("sp16-next.tmp");
        let path_str = target_path.to_str();
        assert!(path_str.is_some());
        if let Some(p) = path_str {
            assert_eq!(write_next_target(p, "menu"), Ok(()));
            assert!(!tmp_path.exists());
            let content = std::fs::read_to_string(&target_path);
            assert!(matches!(content.as_deref(), Ok("menu\n")));

            assert_eq!(write_next_target(p, "poweroff"), Ok(()));
            assert!(!tmp_path.exists());
            let content2 = std::fs::read_to_string(&target_path);
            assert!(matches!(content2.as_deref(), Ok("poweroff\n")));
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_next_target_rejects_symlink_parent_dir() {
        use std::os::unix::fs::symlink;

        let pid = std::process::id();
        let base = std::env::temp_dir().join(std::format!("sp16_hal_symlink_parent_{pid}"));
        let _ = std::fs::remove_dir_all(&base);
        assert!(std::fs::create_dir_all(&base).is_ok());

        let real_dir = base.join("real");
        assert!(std::fs::create_dir_all(&real_dir).is_ok());

        let symlink_dir = base.join("link");
        let _ = std::fs::remove_file(&symlink_dir);
        assert!(symlink(&real_dir, &symlink_dir).is_ok());

        let target_path = symlink_dir.join("sp16-next");
        let path_str = target_path.to_string_lossy();

        assert_eq!(
            write_next_target(&path_str, "menu"),
            Err(HalStatus::SysError)
        );
        assert!(!real_dir.join("sp16-next").exists());
        assert!(!real_dir.join("sp16-next.tmp").exists());

        let _ = std::fs::remove_file(&symlink_dir);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn write_next_target_recovers_stale_regular_tmp_file() {
        let pid = std::process::id();
        let dir = std::env::temp_dir().join(std::format!("sp16_hal_stale_tmp_{pid}"));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(std::fs::create_dir_all(&dir).is_ok());

        let target_path = dir.join("sp16-next");
        let tmp_path = dir.join("sp16-next.tmp");
        assert!(std::fs::write(&tmp_path, "stale-partial").is_ok());

        let path_str = target_path.to_string_lossy().into_owned();
        assert_eq!(write_next_target(&path_str, "poweroff"), Ok(()));
        assert!(!tmp_path.exists());
        assert!(matches!(
            std::fs::read_to_string(&target_path).as_deref(),
            Ok("poweroff\n")
        ));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_next_target_rejects_symlink_tmp_file() {
        use std::os::unix::fs::symlink;

        let pid = std::process::id();
        let dir = std::env::temp_dir().join(std::format!("sp16_hal_symlink_tmp_{pid}"));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(std::fs::create_dir_all(&dir).is_ok());

        let target_path = dir.join("sp16-next");
        let tmp_path = dir.join("sp16-next.tmp");
        let victim_path = dir.join("victim");
        assert!(std::fs::write(&victim_path, "sentinel").is_ok());
        assert!(symlink(&victim_path, &tmp_path).is_ok());

        let path_str = target_path.to_string_lossy().into_owned();
        assert_eq!(
            write_next_target(&path_str, "menu"),
            Err(HalStatus::SysError)
        );
        assert!(!target_path.exists());
        assert!(matches!(
            std::fs::read_to_string(&victim_path).as_deref(),
            Ok("sentinel")
        ));
        assert!(std::fs::symlink_metadata(&tmp_path).is_ok());

        let _ = std::fs::remove_file(&tmp_path);
        let _ = std::fs::remove_file(&victim_path);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn alsa_teardown_order_matches_red_09() {
        let order = alsa_teardown_order();
        assert_eq!(
            order,
            [
                "hw:ak4452audio,1c",
                "hw:ak4452audio,1p",
                "hw:ak4452audio,0c",
                "hw:ak4452audio,0p",
                "hw:ak4458audio,0p",
            ]
        );
    }

    #[test]
    fn crash_guard_hard_mute_summary_and_install() {
        let plain = crash_guard_build_hard_mute_frame(false);
        assert_eq!(plain[0], 0x02);
        for &led in &plain[1..=96] {
            assert_eq!(led, 0);
        }
        assert_eq!(plain[102], 1);
        assert_eq!(plain[103], 0);
        assert_eq!(plain[110], 1);
        assert_eq!(plain[119], 0xAA);
        let expected_crc = crc16_x25(&plain[..124]);
        let stored_crc = u16::from_le_bytes([plain[124], plain[125]]);
        assert_eq!(stored_crc, expected_crc);

        let mut swabbed = crash_guard_build_hard_mute_frame(true);
        assert_ne!(swabbed, plain);
        swab32_inplace(&mut swabbed);
        assert_eq!(swabbed, plain);

        let mut buf = [0u8; 256];
        let len = crash_guard_format_summary(11, 3, 0x0123_4567_89ab_cdef, 1_048_576, &mut buf);
        assert!((1..=512).contains(&len));
        assert_eq!(
            core::str::from_utf8(&buf[..len]),
            Ok("SP16_CRASH sig=11 phase=3 clap=0x0123456789abcdef budget=1048576\n")
        );

        let mut tiny = [0xFFu8; 12];
        let tiny_len = crash_guard_format_summary(6, 0, 0, 0, &mut tiny);
        assert_eq!(tiny_len, 11);
        assert_eq!(tiny[11], 0);
        assert_eq!(core::str::from_utf8(&tiny[..tiny_len]), Ok("SP16_CRASH "));

        let mut empty = [0u8; 0];
        assert_eq!(crash_guard_format_summary(6, 0, 0, 0, &mut empty), 0);

        assert_eq!(crash_guard_register_fds(-1, -1, None), Ok(()));
        assert_eq!(
            crash_guard_register_fds(-1, -1, Some("/dev/mtd0")),
            Err(HalStatus::ForbiddenPath)
        );
        assert_eq!(crash_guard_install(), Ok(()));
    }

    #[allow(unsafe_code)]
    #[test]
    fn crash_guard_thread_altstack_and_timeout_status() {
        assert_eq!(HalStatus::from_raw(-5), HalStatus::Timeout);
        assert_eq!(HalStatus::Timeout as i32, -5);

        // SAFETY: each buffer lives in this test thread and is no longer needed after
        // the call; the empty/small buffers are rejected before installation.
        unsafe {
            assert_eq!(
                crash_guard_install_thread_altstack(&mut []),
                Err(HalStatus::InvalidArg)
            );
        }
        let mut small = [0u8; 1024];
        // SAFETY: `small` is a live stack buffer in this test thread and is rejected
        // for being below MINSIGSTKSZ.
        unsafe {
            assert_eq!(
                crash_guard_install_thread_altstack(&mut small),
                Err(HalStatus::InvalidArg)
            );
        }
        let mut stack = [0u8; 16384];
        // SAFETY: `stack` lives until the end of this test function, which is the lifetime
        // of the current thread.
        unsafe {
            assert_eq!(crash_guard_install_thread_altstack(&mut stack), Ok(()));
        }
    }

    #[test]
    fn backlight_adaptive_sysfs_mapping_handles_newkernel_and_raw_tables() {
        // newkernel imx6q-pioneer-cwx4352.dtsi: max_brightness == 5 (table indices 1..=5)
        assert_eq!(backlight_step_to_sysfs_value(0, 5), 1);
        assert_eq!(backlight_step_to_sysfs_value(1, 5), 1);
        assert_eq!(backlight_step_to_sysfs_value(2, 5), 2);
        assert_eq!(backlight_step_to_sysfs_value(3, 5), 3);
        assert_eq!(backlight_step_to_sysfs_value(4, 5), 4);
        assert_eq!(backlight_step_to_sysfs_value(5, 5), 5);
        assert_eq!(backlight_step_to_sysfs_value(6, 5), 5);
        assert_eq!(backlight_step_to_sysfs_value(255, 5), 5);

        // Raw 0..255 (or >= 248) scale uses exact calibrated PWM values
        for max_b in [248u32, 255u32, 4095u32] {
            assert_eq!(backlight_step_to_sysfs_value(0, max_b), 0x13);
            assert_eq!(backlight_step_to_sysfs_value(1, max_b), 0x13);
            assert_eq!(backlight_step_to_sysfs_value(2, max_b), 0x2C);
            assert_eq!(backlight_step_to_sysfs_value(3, max_b), 0x5B);
            assert_eq!(backlight_step_to_sysfs_value(4, max_b), 0x9E);
            assert_eq!(backlight_step_to_sysfs_value(5, max_b), 0xF8);
            assert_eq!(backlight_step_to_sysfs_value(6, max_b), 0xF8);
        }

        // Degenerate max_brightness == 0 returns 0
        for step in [0u8, 1, 3, 5, 255] {
            assert_eq!(backlight_step_to_sysfs_value(step, 0), 0);
        }

        // Intermediate DT tables scale proportionally and clamp to 1..=max_brightness
        assert_eq!(backlight_step_to_sysfs_value(1, 1), 1);
        assert_eq!(backlight_step_to_sysfs_value(5, 1), 1);

        assert_eq!(backlight_step_to_sysfs_value(1, 10), 1);
        assert_eq!(backlight_step_to_sysfs_value(5, 10), 9);

        assert_eq!(backlight_step_to_sysfs_value(1, 100), 7);
        assert_eq!(backlight_step_to_sysfs_value(2, 100), 17);
        assert_eq!(backlight_step_to_sysfs_value(3, 100), 35);
        assert_eq!(backlight_step_to_sysfs_value(4, 100), 61);
        assert_eq!(backlight_step_to_sysfs_value(5, 100), 97);

        assert_eq!(backlight_step_to_sysfs_value(1, 247), 18);
        assert_eq!(backlight_step_to_sysfs_value(5, 247), 240);
    }

    #[test]
    fn rt_sleep_guard_enforces_sp16_wdog_window() {
        assert!(!is_safe_rt_sleep_us(0));
        assert!(!is_safe_rt_sleep_us(1));
        assert!(!is_safe_rt_sleep_us(499));
        assert!(is_safe_rt_sleep_us(500));
        assert!(is_safe_rt_sleep_us(3_000));
        assert!(is_safe_rt_sleep_us(10_000));
        assert!(!is_safe_rt_sleep_us(10_001));
        assert!(!is_safe_rt_sleep_us(15_000_000));
        assert!(!is_safe_rt_sleep_us(u32::MAX));
    }

    #[test]
    fn hw_alsa_cards_parser_matches_sp16_cards_strictly() {
        let proc_cards = "\
 0 [ak4458audio    ]: ak4458-audio - ak4458-audio\n\
                      ak4458-audio\n\
 1 [ak4452audio    ]: ak4452-audio - ak4452-audio\n\
                      ak4452-audio\n\
12 [usbmidi        ]: USB-Audio - Pioneer TSP-16\n\
                      Pioneer TSP-16 at usb\n";

        assert_eq!(HwAlsa::parse_cards_buf(proc_cards, "ak4458audio"), Some(0));
        assert_eq!(HwAlsa::parse_cards_buf(proc_cards, "ak4452audio"), Some(1));
        assert_eq!(HwAlsa::parse_cards_buf(proc_cards, "usbmidi"), Some(12));

        // Strict boundary checks: prefixes, superstrings, description text, and empty inputs must not match.
        assert_eq!(HwAlsa::parse_cards_buf(proc_cards, "ak4458"), None);
        assert_eq!(HwAlsa::parse_cards_buf(proc_cards, "ak4458audio2"), None);
        assert_eq!(HwAlsa::parse_cards_buf(proc_cards, "ak4458-audio"), None);
        assert_eq!(HwAlsa::parse_cards_buf(proc_cards, ""), None);
        assert_eq!(HwAlsa::parse_cards_buf(proc_cards, "ak4458audio\0"), None);
        assert_eq!(HwAlsa::parse_cards_buf("", "ak4458audio"), None);
        assert_eq!(
            HwAlsa::parse_cards_buf(
                "not a valid line\n 2 malformed_no_brackets\n",
                "ak4458audio"
            ),
            None
        );

        // On host/QEMU without physical SP-16 audio cards, lookup safely returns None.
        assert_eq!(hw_alsa_find_card_by_name("ak4458audio"), None);
        assert_eq!(hw_alsa_find_card_by_name(""), None);
    }

    #[test]
    fn hw_drivers_reject_forbidden_paths_and_missing_nodes_safely() {
        // Display: forbidden paths, empty paths, and absent device nodes fail safely.
        assert!(matches!(
            HwDisplay::open(Some("/dev/mtd0"), Some("/dev/fb0")),
            Err(HalStatus::ForbiddenPath)
        ));
        assert!(matches!(
            HwDisplay::open(Some("/dev/dri/card0"), Some("/dev/mmcblk0")),
            Err(HalStatus::ForbiddenPath)
        ));
        assert!(matches!(
            HwDisplay::open(Some(""), None),
            Err(HalStatus::InvalidArg)
        ));
        assert!(matches!(
            HwDisplay::open(
                Some("/dev/sp16_nonexistent_drm0"),
                Some("/dev/sp16_nonexistent_fb0")
            ),
            Err(HalStatus::SysError)
        ));

        // Front panel SPI + XREADY2 GPIO_V2: forbidden paths, H-05 pin 93, and missing nodes fail safely.
        assert!(matches!(
            HwPanel::open(Some("/dev/subucom_spi0.0"), Some("/dev/gpiochip4"), 31),
            Err(HalStatus::ForbiddenPath)
        ));
        assert!(matches!(
            HwPanel::open(Some("/dev/spidev0.1"), Some("/dev/gpiodrv"), 31), // safety-guard-literal
            Err(HalStatus::ForbiddenPath)
        ));
        assert!(matches!(
            HwPanel::open(Some("/dev/spidev0.1"), Some("/dev/gpiochip4"), 93),
            Err(HalStatus::ForbiddenPath)
        ));
        assert!(matches!(
            HwPanel::open(
                Some("/dev/sp16_nonexistent_spi01"),
                Some("/dev/gpiochip2"),
                29
            ),
            Err(HalStatus::ForbiddenPath)
        ));
        assert!(matches!(
            HwPanel::open(
                Some("/dev/sp16_nonexistent_spi01"),
                Some("/dev/sp16_nonexistent_gpio4"),
                31
            ),
            Err(HalStatus::SysError)
        ));

        // AD7147 Touch Strip: forbidden path and absent node fail safely.
        assert!(matches!(
            HwStrip::open(Some("/dev/mem")),
            Err(HalStatus::ForbiddenPath)
        ));
        assert!(matches!(
            HwStrip::open(Some("/dev/sp16_nonexistent_strip20")),
            Err(HalStatus::SysError)
        ));

        // DAC7811 + SEL_xDSF_THRU: forbidden path, H-05 pin 93, and absent node fail safely.
        assert!(matches!(
            HwDac::open(Some("/dev/mtdblock0"), Some("/dev/gpiochip4"), 5),
            Err(HalStatus::ForbiddenPath)
        ));
        assert!(matches!(
            HwDac::open(Some("/dev/spidev4.0"), Some("/dev/gpiochip4"), 93),
            Err(HalStatus::ForbiddenPath)
        ));
        assert!(matches!(
            HwDac::open(Some("/dev/spidev4.0"), Some("/dev/gpiochip2"), 29),
            Err(HalStatus::ForbiddenPath)
        ));
        assert!(matches!(
            HwDac::open(
                Some("/dev/sp16_nonexistent_dac40"),
                Some("/dev/sp16_nonexistent_gpio4"),
                5
            ),
            Err(HalStatus::SysError)
        ));

        // Triple-SSI ALSA TDM16: invalid args and absent ak4458audio card fail safely.
        assert!(matches!(
            HwAlsa::open_tdm16(0, 64, 4),
            Err(HalStatus::InvalidArg)
        ));
        assert!(matches!(
            HwAlsa::open_tdm16(44_100, 0, 4),
            Err(HalStatus::InvalidArg)
        ));
        assert!(matches!(
            HwAlsa::open_tdm16(44_100, 64, 1),
            Err(HalStatus::InvalidArg)
        ));
        assert!(matches!(
            HwAlsa::open_tdm16(44_100, 64, 4),
            Err(HalStatus::SysError)
        ));

        // Backlight sysfs: unsafe legacy path, traversal, and absent pwm-backlight fail safely.
        assert_eq!(
            hw_backlight_set_step("/sys/class/backlight/backlight", 3), // safety-guard-literal
            Err(HalStatus::ForbiddenPath)
        );
        assert_eq!(
            hw_backlight_set_step("/sys/class/backlight/pwm-backlight.1/../backlight", 3),
            Err(HalStatus::ForbiddenPath)
        );
        assert_eq!(
            hw_backlight_set_step("/tmp/not-a-backlight", 3),
            Err(HalStatus::InvalidArg)
        );
        assert_eq!(hw_backlight_set_step("", 3), Err(HalStatus::InvalidArg));
        assert_eq!(
            hw_backlight_set_step("/sys/class/backlight/pwm-backlight.99", 3),
            Err(HalStatus::SysError)
        );

        // RT SCHED_FIFO and monotonic microsecond sleep.
        assert_eq!(hw_rt_set_fifo(0), Err(HalStatus::InvalidArg));
        assert_eq!(hw_rt_set_fifo(-1), Err(HalStatus::InvalidArg));
        assert_eq!(hw_rt_set_fifo(100), Err(HalStatus::InvalidArg));
        let fifo_res = hw_rt_set_fifo(50);
        assert!(matches!(fifo_res, Ok(()) | Err(HalStatus::SysError)));

        assert_eq!(hw_sleep_us(0), Ok(()));
        assert_eq!(hw_sleep_us(500), Ok(()));
    }

    #[test]
    fn shutdown_frame_preserves_standby_ack_and_sigterm_flag_api_works() {
        let mute_only = build_shutdown_frame(false, false);
        assert_eq!(mute_only, crash_guard_build_hard_mute_frame(false));
        assert_eq!(mute_only[102], 1);
        assert_eq!(mute_only[103], 0);
        assert_eq!(mute_only[119], 0xAA);

        let standby = build_shutdown_frame(true, false);
        assert_eq!(standby[0], 0x02);
        assert_eq!(standby[102], 1);
        assert_eq!(standby[103], 1);
        assert_eq!(standby[110], 1);
        assert_eq!(standby[119], 0xAA);
        let crc = u16::from_le_bytes([standby[124], standby[125]]);
        assert_eq!(crc, crc16_x25(&standby[..124]));

        let mut standby_swab = build_shutdown_frame(true, true);
        swab32_inplace(&mut standby_swab);
        assert_eq!(standby_swab, standby);

        shutdown_clear();
        assert!(!shutdown_requested());
        assert_eq!(shutdown_signal(), 0);
    }

    #[test]
    fn gpio_v2_limiter_midi_and_usb_oc_enforce_h05_and_err11() {
        // H-05: pin 93 / gpiochip2 line 29 strictly rejected.
        assert_eq!(
            hw_gpio_set_output_line("/dev/gpiochip2", 29, false),
            Err(HalStatus::ForbiddenPath)
        );
        assert_eq!(
            hw_gpio_set_output_line("/dev/gpiochip4", 93, false),
            Err(HalStatus::ForbiddenPath)
        );
        // ERR-11: SEL_xDSF_THRU (gpiochip4 line 5 / pin 133) rejects high=true!
        assert_eq!(
            hw_gpio_set_output_line("/dev/gpiochip4", 5, true),
            Err(HalStatus::ForbiddenPath)
        );
        assert_eq!(
            hw_gpio_set_output_line("/dev/gpiochip0", 133, true),
            Err(HalStatus::ForbiddenPath)
        );
        // ZERO-FLASH / legacy gpiodrv rejected.
        assert_eq!(
            hw_gpio_set_output_line("/dev/gpiodrv", 6, true), // safety-guard-literal
            Err(HalStatus::ForbiddenPath)
        );
        assert_eq!(
            hw_gpio_set_output_line("/dev/mtd0", 6, false),
            Err(HalStatus::ForbiddenPath)
        );
        assert_eq!(
            hw_gpio_set_output_line("", 6, false),
            Err(HalStatus::InvalidArg)
        );

        // On host without physical gpiochip4/gpiochip0, limiter & MIDI pass fail gracefully.
        let _ = hw_gpio_set_limiter(false);
        let _ = hw_gpio_set_midi_pass(false);
        hw_gpio_release_all();

        // USB over-current probe enforces H-05 and forbidden paths.
        assert_eq!(
            hw_read_usb_overcurrent(Some("/dev/gpiochip2"), 29),
            Err(HalStatus::ForbiddenPath)
        );
        assert_eq!(
            hw_read_usb_overcurrent(Some("/dev/mtd0"), 14),
            Err(HalStatus::ForbiddenPath)
        );
        assert_eq!(
            hw_read_usb_overcurrent(Some("/dev/sp16_nonexistent_gpio3"), 14),
            Err(HalStatus::SysError)
        );
    }

    #[test]
    fn thermal_parser_auto_scales_deg_and_millideg_and_reads_sysfs_file() {
        assert_eq!(hw_parse_thermal_millic_buf("43400\n"), Ok(43_400));
        assert_eq!(hw_parse_thermal_millic_buf("  52100 \r\n"), Ok(52_100));
        assert_eq!(hw_parse_thermal_millic_buf("43\n"), Ok(43_000));
        assert_eq!(hw_parse_thermal_millic_buf("-5\n"), Ok(-5_000));
        assert_eq!(hw_parse_thermal_millic_buf("-12500"), Ok(-12_500));
        assert_eq!(hw_parse_thermal_millic_buf("0"), Ok(0));

        assert_eq!(hw_parse_thermal_millic_buf(""), Err(HalStatus::InvalidArg));
        assert_eq!(
            hw_parse_thermal_millic_buf("abc"),
            Err(HalStatus::InvalidArg)
        );
        assert_eq!(
            hw_parse_thermal_millic_buf("43400C"),
            Err(HalStatus::InvalidArg)
        );
        assert_eq!(
            hw_parse_thermal_millic_buf("200000"),
            Err(HalStatus::InvalidArg)
        );

        assert_eq!(
            hw_read_thermal_millic(Some("/dev/mtd0")),
            Err(HalStatus::ForbiddenPath)
        );

        let pid = std::process::id();
        let temp_file = std::env::temp_dir().join(std::format!("sp16_thermal_test_{pid}.txt"));
        assert!(std::fs::write(&temp_file, "46750\n").is_ok());
        if let Some(p) = temp_file.to_str() {
            assert_eq!(hw_read_thermal_millic(Some(p)), Ok(46_750));
        }
        let _ = std::fs::remove_file(&temp_file);
    }

    #[test]
    fn sys_os_helpers_dlopen_statvfs_futex_and_sched_work() {
        // 1. statvfs(2) on "/" reports non-zero capacity and rejects forbidden paths.
        assert_eq!(sys_statvfs(""), Err(HalStatus::InvalidArg));
        assert_eq!(sys_statvfs("/dev/mtd0"), Err(HalStatus::ForbiddenPath));
        let root_stats = sys_statvfs("/");
        assert!(root_stats.is_ok());
        if let Ok(stats) = root_stats {
            assert!(stats.total_bytes > 0);
            assert!(stats.avail_bytes <= stats.total_bytes);
        }

        // 2. dlopen/dlsym/dlclose rejects forbidden/missing paths and resolves libc symbol.
        assert!(matches!(
            SysDynLib::open("", false),
            Err(HalStatus::InvalidArg)
        ));
        assert!(matches!(
            SysDynLib::open("/dev/mtd0", false),
            Err(HalStatus::ForbiddenPath)
        ));
        assert!(matches!(
            SysDynLib::open("/nonexistent/libsp16_missing.so", false),
            Err(HalStatus::SysError)
        ));
        let libc = SysDynLib::open("libc.so.6", false);
        assert!(libc.is_ok());
        if let Ok(lib) = libc {
            assert!(lib.symbol("getpid").is_some());
            assert!(lib.symbol("sp16_nonexistent_symbol_xyz").is_none());
            lib.close();
        }

        // 3. Futex wait/wake: EAGAIN on mismatch, ETIMEDOUT on timeout, and cross-thread wake.
        let word = core::sync::atomic::AtomicU32::new(7);
        assert_eq!(
            sys_futex_wait(&word, 99, Some(1_000)),
            Ok(FutexWaitOutcome::ValueChanged)
        );
        let wait_start = std::time::Instant::now();
        assert_eq!(
            sys_futex_wait(&word, 7, Some(10_000)),
            Ok(FutexWaitOutcome::TimedOut)
        );
        assert!(wait_start.elapsed() >= std::time::Duration::from_millis(4));
        assert_eq!(sys_futex_wake(&word, 1), Ok(0));

        let shared = std::sync::Arc::new(core::sync::atomic::AtomicU32::new(0));
        let waiter_word = std::sync::Arc::clone(&shared);
        let handle = std::thread::spawn(move || {
            let mut outcome = Ok(FutexWaitOutcome::TimedOut);
            for _ in 0..20 {
                outcome = sys_futex_wait(&waiter_word, 0, Some(50_000));
                if waiter_word.load(core::sync::atomic::Ordering::Acquire) != 0 {
                    break;
                }
            }
            outcome
        });
        let _ = hw_sleep_us(2_000);
        shared.store(1, core::sync::atomic::Ordering::Release);
        let _ = sys_futex_wake(&shared, 1);
        let joined = handle.join();
        assert!(joined.is_ok());
        if let Ok(res) = joined {
            assert!(matches!(
                res,
                Ok(FutexWaitOutcome::Woken | FutexWaitOutcome::ValueChanged)
            ));
        }

        // 4. sched helpers validate bounds and allow SCHED_OTHER.
        assert_eq!(sys_sched_set_fifo(0), Err(HalStatus::InvalidArg));
        assert_eq!(sys_sched_set_fifo(100), Err(HalStatus::InvalidArg));
        assert_eq!(sys_sched_set_other(), Ok(()));
    }

    #[test]
    fn ad7147_devid_and_ambient_delta_centroid_reject_faults_and_baseline_bias() {
        // DEVID check: only 0x1470..=0x147F are valid AD7147 silicon revisions.
        assert!(ad7147_is_valid_devid(0x1470));
        assert!(ad7147_is_valid_devid(0x1471));
        assert!(ad7147_is_valid_devid(0x147F));
        assert!(!ad7147_is_valid_devid(0x0000));
        assert!(!ad7147_is_valid_devid(0xFFFF));
        assert!(!ad7147_is_valid_devid(0x1460));
        assert!(!ad7147_is_valid_devid(0x1480));

        // Floating-HIGH MISO (0xFFFF or reserved bits 15:12 set) fails closed!
        let zeros = [0u16; 12];
        assert_eq!(
            ad7147_compute_centroid(0xFFFF, &zeros, &zeros),
            Err(HalStatus::SysError)
        );
        assert_eq!(
            ad7147_compute_centroid(0x1001, &zeros, &zeros),
            Err(HalStatus::SysError)
        );

        // No contact when mask == 0.
        assert_eq!(
            ad7147_compute_centroid(0x0000, &zeros, &zeros),
            Ok((0, false))
        );

        // Large ambient baseline (~32000) with small touch delta (+500 on stage 7, +100 on stage 6):
        // Positive delta centroid must sit near stage 7 (pos near 127, NOT crushed to midpoint ~55!).
        let ambient = [32_000u16; 12];
        let mut results = [32_000u16; 12];
        results[0] = 32_000;
        results[6] = 32_100;
        results[7] = 32_500;
        let top_res = ad7147_compute_centroid(0x00C0, &results, &ambient);
        assert!(matches!(top_res, Ok((pos, true)) if pos >= 120));

        // Touch strictly on stage 0 (bottom) -> pos == 0 (no bogus 0x7F - pos inversion!).
        let mut bottom_results = [32_000u16; 12];
        bottom_results[0] = 32_800;
        assert_eq!(
            ad7147_compute_centroid(0x0001, &bottom_results, &ambient),
            Ok((0, true))
        );

        // Touch strictly on stage 7 (top of 8-stage strip) -> pos == 127.
        let mut single_top = [32_000u16; 12];
        single_top[7] = 32_800;
        assert_eq!(
            ad7147_compute_centroid(0x0080, &single_top, &ambient),
            Ok((127, true))
        );
    }

    #[test]
    fn gpio_find_line_enforces_h05_and_storage_usb_lun_helpers_work() {
        let mut chip_buf = [0u8; 64];
        // H-05 strictly rejected before scanning any gpiochip.
        assert_eq!(
            hw_gpio_find_line(Some("SABRESD_POWER_OFF"), None, 0, &mut chip_buf),
            Err(HalStatus::ForbiddenPath)
        );
        assert_eq!(
            hw_gpio_find_line(Some("GPIO3_IO29"), None, 0, &mut chip_buf),
            Err(HalStatus::ForbiddenPath)
        );
        assert_eq!(
            hw_gpio_find_line(None, Some("20a4000.gpio"), 29, &mut chip_buf),
            Err(HalStatus::ForbiddenPath)
        );
        assert_eq!(
            hw_gpio_find_line(None, Some("20ac000.gpio"), 93, &mut chip_buf),
            Err(HalStatus::ForbiddenPath)
        );
        assert_eq!(
            hw_gpio_find_line(None, None, 5, &mut chip_buf),
            Err(HalStatus::InvalidArg)
        );

        // HwDirtyRect ABI size check (4 x u16 = 8 bytes).
        assert_eq!(core::mem::size_of::<HwDirtyRect>(), 8);

        // Real sync(2) succeeds cleanly.
        assert_eq!(sys_sync_all(), Ok(()));

        // Remount / clean-umount reject forbidden paths and invalid arguments fail-closed.
        assert_eq!(sys_remount_readonly(""), Err(HalStatus::InvalidArg));
        assert_eq!(
            sys_remount_readonly("relative/path"),
            Err(HalStatus::InvalidArg)
        );
        assert_eq!(
            sys_remount_readonly("/mnt/../etc"),
            Err(HalStatus::InvalidArg)
        );
        assert_eq!(
            sys_remount_readonly("/dev/mtd0"),
            Err(HalStatus::ForbiddenPath)
        );
        assert_eq!(
            sys_remount_readwrite("/dev/mmcblk0"),
            Err(HalStatus::ForbiddenPath)
        );
        assert_eq!(sys_umount_clean("/dev/ubi0"), Err(HalStatus::ForbiddenPath));

        // USB Mass Storage LUN backing validator & file writer.
        assert!(is_valid_usb_lun_backing(""));
        assert!(is_valid_usb_lun_backing("/dev/mmcblk0p1"));
        assert!(is_valid_usb_lun_backing("/dev/mmcblk1p2"));
        assert!(is_valid_usb_lun_backing("/dev/sda1"));
        assert!(is_valid_usb_lun_backing("/dev/sdb15"));

        for bad in [
            "/dev/mmcblk0",
            "/dev/mmcblk0p0",
            "/dev/mmcblk0p16",
            "/dev/mmcblk0boot0",
            "/dev/mmcblk0boot1",
            "/dev/mmcblk0rpmb",
            "/dev/sda",
            "/dev/sda0",
            "/dev/mtd0",
            "/dev/ubi0",
            "/dev/mem",
            "/dev/watchdog", // safety-guard-literal
            "/dev/../dev/mmcblk0p1",
        ] {
            assert!(
                !is_valid_usb_lun_backing(bad),
                "expected USB LUN backing '{bad}' to be rejected"
            );
        }

        // Test real file write & unbind against a temporary LUN file.
        let pid = std::process::id();
        let lun_path = std::env::temp_dir().join(std::format!("sp16_usb_lun_test_{pid}.txt"));
        assert!(std::fs::write(&lun_path, "").is_ok());
        if let Some(p) = lun_path.to_str() {
            // Forbidden raw whole-disk export is rejected BEFORE writing!
            assert_eq!(
                sys_usb_gadget_set_lun(p, "/dev/mmcblk0"),
                Err(HalStatus::ForbiddenPath)
            );
            assert_eq!(
                sys_usb_gadget_set_lun(p, "/dev/mmcblk0boot0"),
                Err(HalStatus::ForbiddenPath)
            );
            assert_eq!(
                sys_usb_gadget_set_lun("/dev/mtd0", "/dev/mmcblk0p1"),
                Err(HalStatus::ForbiddenPath)
            );

            // Valid partition bind writes exact partition path + newline.
            assert_eq!(sys_usb_gadget_set_lun(p, "/dev/mmcblk0p1"), Ok(()));
            assert_eq!(
                std::fs::read_to_string(&lun_path).ok().as_deref(),
                Some("/dev/mmcblk0p1\n")
            );

            // Empty string unbinds LUN cleanly ("\n").
            assert_eq!(sys_usb_gadget_set_lun(p, ""), Ok(()));
            assert_eq!(
                std::fs::read_to_string(&lun_path).ok().as_deref(),
                Some("\n")
            );
        }
        let _ = std::fs::remove_file(&lun_path);
    }

    #[test]
    fn wave_h2_gc320_blitter_and_pu_stats_full_branch_coverage() {
        // Synthetic context with drm_fd < 0 exercises the device-error branch.
        let mut blitter = Gc320Blitter {
            ctx: ffi::Sp16Gc320Ctx {
                drm_fd: -1,
                gpu_model: 0x320,
                mask_way: 0,
                whole_step: 0,
                _pad: [0; 2],
                jobs_submitted: 0,
                jobs_proven: 0,
                hung_errors: 0,
                available: true,
                _pad2: [0; 3],
            },
            closed: false,
        };

        assert!(blitter.is_available());
        assert_eq!(blitter.gpu_model(), 0x320);
        assert_eq!(blitter.jobs_submitted(), 0);
        assert_eq!(blitter.jobs_proven(), 0);
        assert_eq!(blitter.hung_errors(), 0);

        assert_eq!(blitter.set_calibration(1, 1), Ok(()));
        assert!(blitter.set_calibration(3, 0).is_err());
        assert!(blitter.set_calibration(0, 2).is_err());

        // Device-unavailable path returns Err without mutating hung counter.
        assert!(blitter.record_job_proof(1, 1).is_err());
        assert_eq!(blitter.hung_errors(), 0);

        drop(blitter);

        // Synthetic available context exercises Ok + mismatch + hung counter.
        let mut blitter = Gc320Blitter {
            ctx: ffi::Sp16Gc320Ctx {
                drm_fd: 100000,
                gpu_model: 0x320,
                mask_way: 0,
                whole_step: 0,
                _pad: [0; 2],
                jobs_submitted: 0,
                jobs_proven: 0,
                hung_errors: 0,
                available: true,
                _pad2: [0; 3],
            },
            closed: false,
        };
        assert_eq!(blitter.record_job_proof(1, 1), Ok(()));
        assert!(blitter.record_job_proof(2, 99).is_err());
        assert_eq!(blitter.hung_errors(), 1);

        // read_pu_stats branches.
        let _ = read_pu_stats(None);
        assert!(read_pu_stats(Some("/tmp/nonexistent_sp16_pu_stats_xyz")).is_err());
        assert!(read_pu_stats(Some("/dev/mem")).is_err());

        // gc320_validate_surface_geometry edges.
        assert!(gc320_validate_surface_geometry(800, 480, 3200, 4).is_ok());
        assert!(gc320_validate_surface_geometry(801, 480, 1600, 2).is_err());
        assert!(gc320_validate_surface_geometry(0, 480, 1600, 2).is_err());
        assert!(gc320_validate_surface_geometry(8200, 480, 1600, 2).is_err());
        assert!(gc320_validate_surface_geometry(800, 480, 1600, 1).is_err());
        assert!(gc320_validate_surface_geometry(800, 480, 1600, 3).is_err());
        assert!(gc320_validate_surface_geometry(800, 480, 1601, 2).is_err());
        assert!(gc320_validate_surface_geometry(800, 480, 0, 2).is_err());

        // color_preset_ctm_matrix all variants.
        for preset in [
            DisplayColorPreset::Normal,
            DisplayColorPreset::Dim,
            DisplayColorPreset::Warm,
            DisplayColorPreset::Night,
            DisplayColorPreset::Grey,
        ] {
            let _ = color_preset_ctm_matrix(preset);
        }

        drop(blitter);
    }

    #[test]
    fn gc320_open_maps_einval_to_invalid_arg() {
        assert!(matches!(
            Gc320Blitter::open(3, 0),
            Err(HalStatus::InvalidArg)
        ));
    }

    #[test]
    fn gc320_returns_canonical_invalid_arg_and_sys_error_statuses() {
        assert_eq!(Gc320Blitter::open(3, 0).err(), Some(HalStatus::InvalidArg));
        assert_eq!(Gc320Blitter::open(0, 2).err(), Some(HalStatus::InvalidArg));
        assert_eq!(
            gc320_validate_surface_geometry(801, 480, 1600, 2),
            Err(HalStatus::InvalidArg)
        );
        assert_eq!(gc320_validate_surface_geometry(800, 480, 3200, 4), Ok(()));

        let mut blitter = Gc320Blitter {
            ctx: ffi::Sp16Gc320Ctx {
                drm_fd: 100000,
                gpu_model: 0x320,
                mask_way: 0,
                whole_step: 0,
                _pad: [0; 2],
                jobs_submitted: 0,
                jobs_proven: 0,
                hung_errors: 0,
                available: true,
                _pad2: [0; 3],
            },
            closed: false,
        };
        assert_eq!(blitter.set_calibration(3, 0), Err(HalStatus::InvalidArg));
        let proof_result = blitter.record_job_proof(1, 2);
        assert_eq!(proof_result, Err(HalStatus::SysError));
        assert_ne!(proof_result, Err(HalStatus::Timeout));
        assert_eq!(blitter.hung_errors(), 1);
        drop(blitter);

        let mut unavailable = Gc320Blitter {
            ctx: ffi::Sp16Gc320Ctx {
                drm_fd: -1,
                gpu_model: 0x320,
                mask_way: 0,
                whole_step: 0,
                _pad: [0; 2],
                jobs_submitted: 0,
                jobs_proven: 0,
                hung_errors: 0,
                available: true,
                _pad2: [0; 3],
            },
            closed: false,
        };
        assert_eq!(
            unavailable.record_job_proof(1, 1),
            Err(HalStatus::Unsupported)
        );
        drop(unavailable);
    }

    #[test]
    fn gc320_job_proof_counters_saturate_at_u32_max() {
        let mut blitter = Gc320Blitter {
            ctx: ffi::Sp16Gc320Ctx {
                drm_fd: 100000,
                gpu_model: 0x320,
                mask_way: 0,
                whole_step: 0,
                _pad: [0; 2],
                jobs_submitted: u32::MAX,
                jobs_proven: u32::MAX,
                hung_errors: u32::MAX,
                available: true,
                _pad2: [0; 3],
            },
            closed: false,
        };

        assert_eq!(blitter.record_job_proof(7, 7), Ok(()));
        assert_eq!(blitter.jobs_proven(), u32::MAX);
        assert_eq!(blitter.jobs_submitted(), u32::MAX);
        assert_eq!(blitter.hung_errors(), u32::MAX);

        assert_eq!(blitter.record_job_proof(8, 9), Err(HalStatus::SysError));
        assert_eq!(blitter.hung_errors(), u32::MAX);
        assert_eq!(blitter.jobs_proven(), u32::MAX);
        assert_eq!(blitter.jobs_submitted(), u32::MAX);

        drop(blitter);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn panel_xready2_gate_checks_standby_ack_bit_zero() {
        use std::os::unix::io::AsRawFd;

        let null_file = std::fs::File::open("/dev/null");
        assert!(null_file.is_ok());
        if let Ok(null_file) = null_file {
            let fd = null_file.as_raw_fd();
            let mut rx = [0u8; 128];

            let mut tx_zero = [0u8; 128];
            tx_zero[103] = 0x00;
            let rc_zero = ffi::test_panel_xfer_timed_with_fds(fd, fd, &tx_zero, &mut rx);
            assert_eq!(HalStatus::from_raw(rc_zero), HalStatus::Timeout);

            let mut tx_upper = [0u8; 128];
            tx_upper[103] = 0x02;
            let rc_upper = ffi::test_panel_xfer_timed_with_fds(fd, fd, &tx_upper, &mut rx);
            assert_eq!(HalStatus::from_raw(rc_upper), HalStatus::Timeout);

            let mut tx_upper_more = [0u8; 128];
            tx_upper_more[103] = 0xFE;
            let rc_upper_more =
                ffi::test_panel_xfer_timed_with_fds(fd, fd, &tx_upper_more, &mut rx);
            assert_eq!(HalStatus::from_raw(rc_upper_more), HalStatus::Timeout);

            let mut tx_ack = [0u8; 128];
            tx_ack[103] = 0x01;
            let rc_ack = ffi::test_panel_xfer_timed_with_fds(fd, fd, &tx_ack, &mut rx);
            assert_eq!(HalStatus::from_raw(rc_ack), HalStatus::SysError);

            let mut tx_ack_upper = [0u8; 128];
            tx_ack_upper[103] = 0x03;
            let rc_ack_upper = ffi::test_panel_xfer_timed_with_fds(fd, fd, &tx_ack_upper, &mut rx);
            assert_eq!(HalStatus::from_raw(rc_ack_upper), HalStatus::SysError);
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn gpio_output_chip_open_uses_read_write_for_gpio_v2_output() {
        use core::sync::atomic::{AtomicU32, Ordering};
        use std::sync::mpsc;
        use std::time::Duration;

        static SEQ: AtomicU32 = AtomicU32::new(1);
        let pid = std::process::id();
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let fifo = std::env::temp_dir().join(std::format!("sp16_hal_gpio_rdwr_{pid}_{seq}"));
        let _ = std::fs::remove_file(&fifo);

        let fifo_str_opt = fifo.to_str();
        assert!(fifo_str_opt.is_some());
        if let Some(fifo_str) = fifo_str_opt {
            let fifo_owned = std::string::String::from(fifo_str);
            let bytes = fifo_owned.as_bytes();
            let mut path_nul = [0u8; 512];
            assert!(bytes.len() < path_nul.len());
            path_nul[..bytes.len()].copy_from_slice(bytes);
            assert!(ffi::test_mkfifo(&path_nul[..=bytes.len()], 0o600));

            let (tx, rx) = mpsc::channel();
            let spawned = std::thread::Builder::new()
                .name(std::string::String::from("sp16-gpio-rdwr"))
                .spawn(move || {
                    let res = hw_gpio_set_output_line(&fifo_owned, 6, false);
                    let _ = tx.send(res);
                });
            assert!(spawned.is_ok());
            let outcome = rx.recv_timeout(Duration::from_secs(2));
            let _ = std::fs::remove_file(&fifo);
            assert!(matches!(outcome, Ok(Err(HalStatus::SysError))));
        }
    }

    #[test]
    fn raw_scsi_disk_nodes_are_forbidden_partitions_remain_allowed() {
        assert!(is_forbidden_device_path("/dev/sda"));
        assert!(is_forbidden_device_path("/dev/sdb"));
        assert!(is_forbidden_device_path("/dev/sdaa"));
        assert!(!is_forbidden_device_path("/dev/sda1"));
        assert!(is_valid_usb_lun_backing("/dev/sda1"));
    }

    #[test]
    fn hw_open_rejects_symlink_paths_via_o_nofollow() {
        use std::os::unix::fs::symlink;

        let pid = std::process::id();
        let dir = std::env::temp_dir().join(std::format!("sp16_symlink_o_nofollow_{pid}"));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(std::fs::create_dir_all(&dir).is_ok());

        let target = dir.join("target");
        assert!(std::fs::write(&target, "").is_ok());

        let spi_link = dir.join("spi_link");
        let gpio_link = dir.join("gpio_link");
        let _ = std::fs::remove_file(&spi_link);
        let _ = std::fs::remove_file(&gpio_link);
        assert!(symlink(&target, &spi_link).is_ok());
        assert!(symlink(&target, &gpio_link).is_ok());

        let spi = spi_link.to_string_lossy();
        let gpio = gpio_link.to_string_lossy();

        // Symlinked spi/gpiochip paths must be rejected by O_NOFOLLOW.
        assert!(matches!(
            HwPanel::open(Some(&*spi), Some(&*gpio), 31),
            Err(HalStatus::SysError)
        ));
        assert!(matches!(
            HwDac::open(Some(&*spi), Some(&*gpio), 5),
            Err(HalStatus::SysError)
        ));

        let _ = std::fs::remove_file(&spi_link);
        let _ = std::fs::remove_file(&gpio_link);
        let _ = std::fs::remove_file(&target);
        let _ = std::fs::remove_dir(&dir);
    }

    #[test]
    fn gc320_open_invalid_calibration_preserves_live_ctx() {
        let mut ctx = ffi::Sp16Gc320Ctx {
            drm_fd: 4242,
            gpu_model: 0x320,
            mask_way: 1,
            whole_step: 1,
            _pad: [0; 2],
            jobs_submitted: 5,
            jobs_proven: 3,
            hung_errors: 2,
            available: true,
            _pad2: [0; 3],
        };

        assert_eq!(
            HalStatus::from_raw(ffi::gc320_open_into(&mut ctx, 3, 0)),
            HalStatus::InvalidArg
        );
        assert_eq!(
            HalStatus::from_raw(ffi::gc320_open_into(&mut ctx, 0, 2)),
            HalStatus::InvalidArg
        );
        assert_eq!(
            HalStatus::from_raw(ffi::gc320_open_into(&mut ctx, 255, 255)),
            HalStatus::InvalidArg
        );

        assert_eq!(ctx.drm_fd, 4242);
        assert_eq!(ctx.gpu_model, 0x320);
        assert_eq!(ctx.mask_way, 1);
        assert_eq!(ctx.whole_step, 1);
        assert_eq!(ctx.jobs_submitted, 5);
        assert_eq!(ctx.jobs_proven, 3);
        assert_eq!(ctx.hung_errors, 2);
        assert!(ctx.available);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn pu_stats_empty_file_unavailable_valid_file_available() {
        use core::sync::atomic::{AtomicU32, Ordering};

        static SEQ: AtomicU32 = AtomicU32::new(1);
        let pid = std::process::id();
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let empty_path = std::path::PathBuf::from(std::format!("/tmp/sp16_pu_empty_{pid}_{seq}"));
        let valid_path =
            std::path::PathBuf::from(std::format!("/tmp/sp16_pu_valid_{pid}_{}", seq + 1));
        let _ = std::fs::remove_file(&empty_path);
        let _ = std::fs::remove_file(&valid_path);

        assert!(std::fs::write(&empty_path, "").is_ok());
        assert!(std::fs::write(
            &valid_path,
            "on_count: 42\noff_count: 7\npdn_timeouts: 3\nis_on: 1\n"
        )
        .is_ok());

        let empty_str_opt = empty_path.to_str();
        let valid_str_opt = valid_path.to_str();
        assert!(empty_str_opt.is_some());
        assert!(valid_str_opt.is_some());

        if let Some(empty_str) = empty_str_opt {
            let empty_result = read_pu_stats(Some(empty_str));
            assert!(empty_result.is_ok());
            if let Ok(empty_stats) = empty_result {
                assert!(!empty_stats.available);
                assert_eq!(empty_stats.on_count, 0);
                assert_eq!(empty_stats.off_count, 0);
                assert_eq!(empty_stats.pdn_timeouts, 0);
                assert!(!empty_stats.is_on);
            }
        }
        if let Some(valid_str) = valid_str_opt {
            let valid_result = read_pu_stats(Some(valid_str));
            assert!(valid_result.is_ok());
            if let Ok(valid_stats) = valid_result {
                assert!(valid_stats.available);
                assert_eq!(valid_stats.on_count, 42);
                assert_eq!(valid_stats.off_count, 7);
                assert_eq!(valid_stats.pdn_timeouts, 3);
                assert!(valid_stats.is_on);
            }
        }

        let _ = std::fs::remove_file(&empty_path);
        let _ = std::fs::remove_file(&valid_path);
    }
}
