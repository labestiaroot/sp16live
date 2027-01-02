#![allow(unsafe_code)]

use core::ffi::{c_char, c_int, c_void, CStr};
use core::ptr::{self, NonNull};
use core::sync::atomic::AtomicU32;

#[repr(C)]
pub(crate) struct Sp16HwDisplayRaw {
    _private: [u8; 0],
}

#[repr(C)]
pub(crate) struct Sp16HwPanelRaw {
    _private: [u8; 0],
}

#[repr(C)]
pub(crate) struct Sp16HwStripRaw {
    _private: [u8; 0],
}

#[repr(C)]
pub(crate) struct Sp16HwDacRaw {
    _private: [u8; 0],
}

#[repr(C)]
pub(crate) struct Sp16HwAlsaRaw {
    _private: [u8; 0],
}

#[repr(C)]
pub(crate) struct Sp16HwGles2Raw {
    _private: [u8; 0],
}

#[repr(C)]
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct Sp16Gc320Ctx {
    pub drm_fd: i32,
    pub gpu_model: u32,
    pub mask_way: u8,
    pub whole_step: u8,
    pub _pad: [u8; 2],
    pub jobs_submitted: u32,
    pub jobs_proven: u32,
    pub hung_errors: u32,
    pub available: bool,
    pub _pad2: [u8; 3],
}

#[repr(C)]
#[derive(Copy, Clone, Eq, PartialEq, Debug, Default)]
pub struct Sp16PuStats {
    pub on_count: u64,
    pub off_count: u64,
    pub pdn_timeouts: u64,
    pub is_on: bool,
    pub available: bool,
    pub _pad: [u8; 6],
}

#[repr(C)]
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct HwDirtyRect {
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
}

#[repr(C)]
#[derive(Copy, Clone, Eq, PartialEq, Debug, Default)]
pub struct Gles2DrawRunC {
    pub pipeline: u32,
    pub first_vertex: u32,
    pub vertex_count: u32,
    pub scissor_x: i32,
    pub scissor_y: i32,
    pub scissor_w: i32,
    pub scissor_h: i32,
    pub has_scissor: u32,
}

extern "C" {
    fn sp16_hal_is_forbidden_device_path(path: *const c_char) -> bool;
    fn sp16_hal_clamp_led_rgb(level: i32) -> u8;
    fn sp16_hal_clamp_dimmer(level: i32) -> u8;
    fn sp16_hal_backlight_step_to_pwm(step: u8) -> u8;
    fn sp16_hal_backlight_step_to_sysfs_value(step: u8, max_brightness: u32) -> u8;
    fn sp16_hal_is_valid_backlight_path(path: *const c_char) -> bool;
    fn sp16_hal_gpio_line_is_forbidden(line_name: *const c_char, pin_num: i32) -> bool;
    fn sp16_hal_gpio_sel_dsf_thru_allowed_value(val: u8) -> bool;
    fn sp16_hal_dac7811_encode_be(code: i32, out_be: *mut u8) -> u16;
    fn sp16_hal_dac7811_lut_code(raw_pot_10bit: u16) -> u16;
    fn sp16_hal_dac7811_slew_step(current: f32, target: f32, dt_ms: f32, slew_ms: f32) -> f32;
    fn sp16_hal_ad7147_encode_write(addr: u16, data: u16) -> u32;
    fn sp16_hal_ad7147_encode_read(addr: u16) -> u32;
    fn sp16_hal_ad7147_is_forbidden_ioctl(req: u32) -> bool;
    fn sp16_hal_ad7147_decode_pos(b0: u8, b1: u8, out_contact: *mut bool) -> u8;
    fn sp16_hal_ad7147_is_valid_devid(devid: u16) -> bool;
    fn sp16_hal_ad7147_compute_centroid(
        high_int: u16,
        cdc_results: *const u16,
        ambient: *const u16,
        out_pos: *mut u8,
        out_contact: *mut bool,
    ) -> c_int;
    fn sp16_hal_is_valid_usb_lun_backing(backing_partition: *const c_char) -> bool;
    fn sp16_hal_swab32_inplace(buf: *mut u8, len_bytes: usize);
    fn sp16_hal_is_valid_next_target(target: *const c_char) -> bool;
    fn sp16_hal_write_next_target(path: *const c_char, target: *const c_char) -> c_int;
    fn sp16_hal_alsa_teardown_order(out_names: *mut *const c_char) -> usize;
    fn sp16_hal_alsa_advance_ptr(cur: u64, delta: u64, boundary: u64) -> u64;
    fn sp16_hal_build_shutdown_frame(out_128: *mut u8, standby_ack: bool, swab32: bool);
    fn sp16_hal_crash_guard_build_hard_mute_frame(out_128: *mut u8, swab32: bool);
    fn sp16_hal_crash_guard_register_fds(
        panel_spi_fd: i32,
        drm_card_fd: i32,
        crash_log_path: *const c_char,
    );
    fn sp16_hal_crash_guard_install() -> c_int;
    fn sp16_hal_crash_guard_install_thread_altstack(
        stack_buf: *mut u8,
        stack_bytes: usize,
    ) -> c_int;
    fn sp16_hal_shutdown_requested() -> bool;
    fn sp16_hal_shutdown_signal() -> i32;
    fn sp16_hal_shutdown_clear();
    fn sp16_hal_crash_guard_format_summary(
        sig: i32,
        phase: u32,
        clap_hash: u64,
        budget_bytes: u64,
        out_buf: *mut c_char,
        out_cap: usize,
    );
    fn sp16_hal_mlock_current_only() -> c_int;
    fn sp16_hal_crc16_x25(data: *const u8, len: usize) -> u16;
    fn sp16_hal_rt_set_cpu_affinity(cpu_index: u32) -> c_int;
    fn sp16_hal_is_safe_rt_sleep_us(sleep_us: u32) -> bool;

    /* Live Linux 6.12 hardware drivers (sp16_hal_hw_612.c) */
    fn sp16_hw_display_open(
        drm_path: *const c_char,
        fb_path: *const c_char,
    ) -> *mut Sp16HwDisplayRaw;
    fn sp16_hw_display_present_rgba8888(
        disp: *mut Sp16HwDisplayRaw,
        rgba: *const u8,
        len: usize,
    ) -> c_int;
    fn sp16_hw_display_present_rgba8888_dirty(
        disp: *mut Sp16HwDisplayRaw,
        rgba: *const u8,
        len: usize,
        rects: *const HwDirtyRect,
        rect_count: usize,
    ) -> c_int;
    fn sp16_hw_display_fd(disp: *const Sp16HwDisplayRaw) -> i32;
    fn sp16_hw_display_close(disp: *mut Sp16HwDisplayRaw);

    fn sp16_hw_gles2_open(
        disp: *mut Sp16HwDisplayRaw,
        width: u32,
        height: u32,
        atlas_alpha: *const u8,
        atlas_w: u32,
        atlas_h: u32,
    ) -> *mut Sp16HwGles2Raw;
    fn sp16_hw_gles2_present(
        ctx: *mut Sp16HwGles2Raw,
        vertices_xyuvrgba: *const f32,
        vertex_count: u32,
        runs: *const Gles2DrawRunC,
        run_count: u32,
        damage_rects_xywh: *const i32,
        damage_count: u32,
        vbo_slot: u32,
    ) -> c_int;
    fn sp16_hw_gles2_read_rgba8888(
        ctx: *mut Sp16HwGles2Raw,
        out_rgba: *mut u8,
        byte_len: u32,
    ) -> c_int;
    fn sp16_hw_gles2_close(ctx: *mut Sp16HwGles2Raw);

    fn sp16_hw_panel_open(
        spidev_path: *const c_char,
        gpiochip_path: *const c_char,
        xready2_line: u32,
    ) -> *mut Sp16HwPanelRaw;
    fn sp16_hw_panel_xfer(panel: *mut Sp16HwPanelRaw, tx_in: *const u8, rx_out: *mut u8) -> c_int;
    fn sp16_hw_panel_xfer_timed(
        panel: *mut Sp16HwPanelRaw,
        tx_in: *const u8,
        rx_out: *mut u8,
        out_elapsed_us: *mut u32,
    ) -> c_int;
    fn sp16_hw_panel_fd(panel: *const Sp16HwPanelRaw) -> i32;
    fn sp16_hw_panel_set_standby_on_close(panel: *mut Sp16HwPanelRaw, standby_ack: bool);
    fn sp16_hw_panel_close(panel: *mut Sp16HwPanelRaw);

    fn sp16_hw_strip_open(spidev_path: *const c_char) -> *mut Sp16HwStripRaw;
    fn sp16_hw_strip_read_pos(
        strip: *mut Sp16HwStripRaw,
        out_pos: *mut u8,
        out_contact: *mut bool,
    ) -> c_int;
    fn sp16_hw_strip_fd(strip: *const Sp16HwStripRaw) -> i32;
    fn sp16_hw_strip_close(strip: *mut Sp16HwStripRaw);

    fn sp16_hw_dac_open(
        spidev_path: *const c_char,
        gpiochip_path: *const c_char,
        sel_dsf_thru_line: u32,
    ) -> *mut Sp16HwDacRaw;
    fn sp16_hw_dac_write_code(dac: *mut Sp16HwDacRaw, code: i32) -> c_int;
    fn sp16_hw_dac_fd(dac: *const Sp16HwDacRaw) -> i32;
    fn sp16_hw_dac_close(dac: *mut Sp16HwDacRaw);

    fn sp16_hw_gpio_find_line(
        line_name: *const c_char,
        fallback_label: *const c_char,
        fallback_offset: u32,
        out_chip_path: *mut c_char,
        out_chip_cap: usize,
        out_offset: *mut u32,
    ) -> c_int;
    fn sp16_hw_gpio_set_output_line(
        gpiochip_path: *const c_char,
        line: u32,
        high: bool,
        in_out_fd: *mut i32,
    ) -> c_int;
    fn sp16_hw_gpio_set_limiter(enabled: bool) -> c_int;
    fn sp16_hw_gpio_set_midi_pass(enabled: bool) -> c_int;
    fn sp16_hw_gpio_release_all();

    fn sp16_hw_alsa_parse_cards_buf(
        buf: *const c_char,
        len: usize,
        card_name: *const c_char,
    ) -> i32;
    fn sp16_hw_alsa_find_card_by_name(card_name: *const c_char) -> i32;
    fn sp16_hw_alsa_open_tdm16(
        rate_hz: u32,
        period_frames: u32,
        periods: u32,
    ) -> *mut Sp16HwAlsaRaw;
    fn sp16_hw_alsa_open_ak4452_streams(
        alsa: *mut Sp16HwAlsaRaw,
        open_master_0p: bool,
        open_master_0c: bool,
        open_slave_1p: bool,
        open_slave_1c: bool,
    ) -> c_int;
    fn sp16_hw_alsa_start_streams(alsa: *mut Sp16HwAlsaRaw) -> c_int;
    fn sp16_hw_alsa_forward_capture(
        alsa: *mut Sp16HwAlsaRaw,
        capture_stream_idx: u32,
        max_lag_periods: u32,
        out_skipped_frames: *mut u32,
    ) -> c_int;
    fn sp16_hw_alsa_write_tdm16(
        alsa: *mut Sp16HwAlsaRaw,
        interleaved: *const i16,
        frames: u32,
        out_xruns: *mut u32,
    ) -> c_int;
    fn sp16_hw_alsa_write_ak4452_phones(
        alsa: *mut Sp16HwAlsaRaw,
        interleaved_s24: *const i32,
        frames: u32,
        out_xruns: *mut u32,
    ) -> c_int;
    fn sp16_hw_alsa_read_ak4452_linein(
        alsa: *mut Sp16HwAlsaRaw,
        interleaved_s24: *mut i32,
        frames: u32,
        out_xruns: *mut u32,
    ) -> c_int;
    fn sp16_hw_alsa_write_ak4452_p6_send(
        alsa: *mut Sp16HwAlsaRaw,
        interleaved_s24: *const i32,
        frames: u32,
        out_xruns: *mut u32,
    ) -> c_int;
    fn sp16_hw_alsa_read_ak4452_p6_return(
        alsa: *mut Sp16HwAlsaRaw,
        interleaved_s24: *mut i32,
        frames: u32,
        out_xruns: *mut u32,
    ) -> c_int;
    fn sp16_hw_alsa_fd(alsa: *const Sp16HwAlsaRaw) -> i32;
    fn sp16_hw_alsa_close(alsa: *mut Sp16HwAlsaRaw);

    fn sp16_hw_backlight_set_step(dir_path: *const c_char, step: u8) -> c_int;
    fn sp16_hw_rt_set_fifo(prio: i32) -> c_int;
    fn sp16_hw_sleep_us(us: u32) -> c_int;
    fn sp16_hal_release_boot_display_hold() -> c_int;
    fn sp16_hw_parse_thermal_millic_buf(
        buf: *const c_char,
        len: usize,
        out_millic: *mut i32,
    ) -> c_int;
    fn sp16_hw_read_thermal_millic(sysfs_path: *const c_char, out_millic: *mut i32) -> c_int;
    fn sp16_hw_read_usb_overcurrent(
        gpiochip_path: *const c_char,
        line: u32,
        out_fault: *mut bool,
    ) -> c_int;

    fn sp16_gc320_open(ctx: *mut Sp16Gc320Ctx, mask_way: u8, whole_step: u8) -> c_int;
    fn sp16_gc320_close(ctx: *mut Sp16Gc320Ctx);
    fn sp16_gc320_set_calibration(ctx: *mut Sp16Gc320Ctx, mask_way: u8, whole_step: u8) -> c_int;
    fn sp16_gc320_validate_surface_geometry(width: u32, height: u32, stride: u32, bpp: u8)
        -> c_int;
    fn sp16_gc320_record_job_proof(
        ctx: *mut Sp16Gc320Ctx,
        submitted_seq: u32,
        observed_seq: u32,
    ) -> c_int;

    fn sp16_hal_read_pu_stats(path_override: *const c_char, out: *mut Sp16PuStats) -> c_int;
    fn sp16_hal_color_preset_ctm_matrix(preset: c_int, out_ctm_3x3: *mut i64) -> c_int;

    fn sp16_sys_dlopen(path: *const c_char, global_syms: bool) -> *mut c_void;
    fn sp16_sys_dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn sp16_sys_dlclose(handle: *mut c_void) -> c_int;
    fn sp16_sys_statvfs_bytes(
        path: *const c_char,
        out_avail_bytes: *mut u64,
        out_total_bytes: *mut u64,
    ) -> c_int;
    fn sp16_sys_futex_wait(word: *const u32, expected: u32, timeout_us: u32) -> i32;
    fn sp16_sys_futex_wake(word: *const u32, max_waiters: u32) -> i32;
    fn sp16_sys_sched_set_fifo(prio: i32) -> c_int;
    fn sp16_sys_sched_set_other() -> c_int;
    fn sp16_sys_sync_all() -> c_int;
    fn sp16_sys_remount_readonly(mountpoint: *const c_char) -> c_int;
    fn sp16_sys_remount_readwrite(mountpoint: *const c_char) -> c_int;
    fn sp16_sys_umount_clean(mountpoint: *const c_char) -> c_int;
    fn sp16_sys_usb_gadget_set_lun(
        lun_file: *const c_char,
        backing_partition: *const c_char,
    ) -> c_int;
}

pub(crate) fn is_forbidden_cstr(nul_terminated: &[u8]) -> bool {
    // SAFETY: Caller guarantees nul_terminated ends with a trailing NUL byte.
    unsafe { sp16_hal_is_forbidden_device_path(nul_terminated.as_ptr().cast::<c_char>()) }
}

pub(crate) fn clamp_led_rgb(level: i32) -> u8 {
    // SAFETY: Pure value-based C11 function with no pointer dereferences.
    unsafe { sp16_hal_clamp_led_rgb(level) }
}

pub(crate) fn clamp_dimmer(level: i32) -> u8 {
    // SAFETY: Pure value-based C11 function with no pointer dereferences.
    unsafe { sp16_hal_clamp_dimmer(level) }
}

pub(crate) fn backlight_step_to_pwm(step: u8) -> u8 {
    // SAFETY: Pure value-based C11 function with no pointer dereferences.
    unsafe { sp16_hal_backlight_step_to_pwm(step) }
}

pub(crate) fn backlight_step_to_sysfs_value(step: u8, max_brightness: u32) -> u8 {
    // SAFETY: Pure value-based C11 function with no pointer dereferences.
    unsafe { sp16_hal_backlight_step_to_sysfs_value(step, max_brightness) }
}

pub(crate) fn is_valid_backlight_cstr(nul_terminated: &[u8]) -> bool {
    // SAFETY: Caller guarantees nul_terminated ends with a trailing NUL byte.
    unsafe { sp16_hal_is_valid_backlight_path(nul_terminated.as_ptr().cast::<c_char>()) }
}

pub(crate) fn gpio_line_is_forbidden_cstr(line_name: Option<&[u8]>, pin_num: i32) -> bool {
    let name_ptr = match line_name {
        Some(bytes) => bytes.as_ptr().cast::<c_char>(),
        None => ptr::null(),
    };
    // SAFETY: name_ptr is either NULL or points to a caller-guaranteed NUL-terminated buffer.
    unsafe { sp16_hal_gpio_line_is_forbidden(name_ptr, pin_num) }
}

pub(crate) fn gpio_sel_dsf_thru_allowed_value(val: u8) -> bool {
    // SAFETY: Pure value-based C11 function with no pointer dereferences.
    unsafe { sp16_hal_gpio_sel_dsf_thru_allowed_value(val) }
}

pub(crate) fn dac7811_encode_be(code: i32) -> (u16, [u8; 2]) {
    let mut out = [0u8; 2];
    // SAFETY: out points to 2 writable stack bytes as required by sp16_hal_dac7811_encode_be.
    let word = unsafe { sp16_hal_dac7811_encode_be(code, out.as_mut_ptr()) };
    (word, out)
}

pub(crate) fn dac7811_lut_code(raw_pot_10bit: u16) -> u16 {
    // SAFETY: Pure value-based C11 function with no pointer dereferences.
    unsafe { sp16_hal_dac7811_lut_code(raw_pot_10bit) }
}

pub(crate) fn dac7811_slew_step(current: f32, target: f32, dt_ms: f32, slew_ms: f32) -> f32 {
    // SAFETY: Pure value-based C11 function with no pointer dereferences.
    unsafe { sp16_hal_dac7811_slew_step(current, target, dt_ms, slew_ms) }
}

pub(crate) fn ad7147_encode_write(addr: u16, data: u16) -> u32 {
    // SAFETY: Pure value-based C11 function with no pointer dereferences.
    unsafe { sp16_hal_ad7147_encode_write(addr, data) }
}

pub(crate) fn ad7147_encode_read(addr: u16) -> u32 {
    // SAFETY: Pure value-based C11 function with no pointer dereferences.
    unsafe { sp16_hal_ad7147_encode_read(addr) }
}

pub(crate) fn ad7147_is_forbidden_ioctl(req: u32) -> bool {
    // SAFETY: Pure value-based C11 function with no pointer dereferences.
    unsafe { sp16_hal_ad7147_is_forbidden_ioctl(req) }
}

pub(crate) fn ad7147_decode_pos(b0: u8, b1: u8) -> (u8, bool) {
    let mut contact = false;
    // SAFETY: &mut contact is a valid writable bool pointer for the duration of the call.
    let pos = unsafe { sp16_hal_ad7147_decode_pos(b0, b1, &mut contact) };
    (pos, contact)
}

pub(crate) fn ad7147_is_valid_devid(devid: u16) -> bool {
    // SAFETY: Pure value-based C11 function with no pointer dereferences.
    unsafe { sp16_hal_ad7147_is_valid_devid(devid) }
}

pub(crate) fn ad7147_compute_centroid(
    high_int: u16,
    cdc_results: &[u16; 12],
    ambient: &[u16; 12],
) -> (c_int, u8, bool) {
    let mut pos = 0u8;
    let mut contact = false;
    // SAFETY: cdc_results and ambient are 12-element slices; pos and contact are stack-allocated.
    let rc = unsafe {
        sp16_hal_ad7147_compute_centroid(
            high_int,
            cdc_results.as_ptr(),
            ambient.as_ptr(),
            &mut pos,
            &mut contact,
        )
    };
    (rc, pos, contact)
}

pub(crate) fn is_valid_usb_lun_backing_cstr(nul_terminated: &[u8]) -> bool {
    // SAFETY: Caller guarantees nul_terminated ends with a trailing NUL byte.
    unsafe { sp16_hal_is_valid_usb_lun_backing(nul_terminated.as_ptr().cast::<c_char>()) }
}

pub(crate) fn swab32_inplace(buf: &mut [u8]) {
    // SAFETY: buf.as_mut_ptr() is valid for buf.len() writable bytes.
    unsafe { sp16_hal_swab32_inplace(buf.as_mut_ptr(), buf.len()) }
}

pub(crate) fn is_valid_next_target_cstr(nul_terminated: &[u8]) -> bool {
    // SAFETY: Caller guarantees nul_terminated ends with a trailing NUL byte.
    unsafe { sp16_hal_is_valid_next_target(nul_terminated.as_ptr().cast::<c_char>()) }
}

pub(crate) fn write_next_target_cstr(path_nul: &[u8], target_nul: &[u8]) -> c_int {
    // SAFETY: Both slices are caller-guaranteed NUL-terminated byte buffers.
    unsafe {
        sp16_hal_write_next_target(
            path_nul.as_ptr().cast::<c_char>(),
            target_nul.as_ptr().cast::<c_char>(),
        )
    }
}

pub(crate) fn alsa_teardown_order() -> [&'static str; 5] {
    let mut ptrs: [*const c_char; 5] = [ptr::null(); 5];
    // SAFETY: ptrs provides 5 writable pointer slots; C populates static NUL-terminated literals.
    let count = unsafe { sp16_hal_alsa_teardown_order(ptrs.as_mut_ptr()) };
    let mut out = [""; 5];
    let limit = if count < 5 { count } else { 5 };
    let mut i = 0;
    while i < limit {
        let p = ptrs[i];
        if !p.is_null() {
            // SAFETY: sp16_hal_alsa_teardown_order returns pointers to static immutable C strings.
            let cstr = unsafe { CStr::from_ptr(p) };
            if let Ok(s) = cstr.to_str() {
                out[i] = s;
            }
        }
        i += 1;
    }
    out
}

pub(crate) fn alsa_advance_ptr(cur: u64, delta: u64, boundary: u64) -> u64 {
    // SAFETY: Pure value-based C11 modular arithmetic with no pointer dereferences.
    unsafe { sp16_hal_alsa_advance_ptr(cur, delta, boundary) }
}

pub(crate) fn build_shutdown_frame(standby_ack: bool, swab32: bool) -> [u8; 128] {
    let mut frame = [0u8; 128];
    // SAFETY: frame provides 128 writable stack bytes.
    unsafe { sp16_hal_build_shutdown_frame(frame.as_mut_ptr(), standby_ack, swab32) };
    frame
}

pub(crate) fn crash_guard_build_hard_mute_frame(swab32: bool) -> [u8; 128] {
    let mut frame = [0u8; 128];
    // SAFETY: frame provides 128 writable stack bytes.
    unsafe { sp16_hal_crash_guard_build_hard_mute_frame(frame.as_mut_ptr(), swab32) };
    frame
}

pub(crate) fn crash_guard_register_fds(
    panel_spi_fd: i32,
    drm_card_fd: i32,
    crash_log_path_nul: Option<&[u8]>,
) {
    let path_ptr = match crash_log_path_nul {
        Some(bytes) => bytes.as_ptr().cast::<c_char>(),
        None => ptr::null(),
    };
    // SAFETY: path_ptr is NULL or points to a caller-guaranteed NUL-terminated buffer.
    unsafe { sp16_hal_crash_guard_register_fds(panel_spi_fd, drm_card_fd, path_ptr) }
}

pub(crate) fn crash_guard_install() -> c_int {
    // SAFETY: Installs static 64 KiB sigaltstack and async-signal-safe signal handlers.
    unsafe { sp16_hal_crash_guard_install() }
}

/// # Safety
///
/// `stack` must remain valid, writable, and at a fixed memory address for the entire
/// lifetime of the calling thread, or until the alternate stack is disabled via
/// `sigaltstack` with `SS_DISABLE`. Moving, freeing, or reusing the backing buffer while
/// it is installed can cause undefined behavior if a crash signal is delivered.
pub(crate) unsafe fn crash_guard_install_thread_altstack(stack: &mut [u8]) -> c_int {
    // SAFETY: stack is valid for stack.len() writable bytes; C validates pointer and size.
    unsafe { sp16_hal_crash_guard_install_thread_altstack(stack.as_mut_ptr(), stack.len()) }
}

pub(crate) fn shutdown_requested() -> bool {
    // SAFETY: Reads volatile sig_atomic_t flag.
    unsafe { sp16_hal_shutdown_requested() }
}

pub(crate) fn shutdown_signal() -> i32 {
    // SAFETY: Reads volatile sig_atomic_t signal number.
    unsafe { sp16_hal_shutdown_signal() }
}

pub(crate) fn shutdown_clear() {
    // SAFETY: Clears volatile sig_atomic_t shutdown flag.
    unsafe { sp16_hal_shutdown_clear() }
}

pub(crate) fn crash_guard_format_summary(
    sig: i32,
    phase: u32,
    clap_hash: u64,
    budget_bytes: u64,
    out_buf: &mut [u8],
) -> usize {
    if out_buf.is_empty() {
        return 0;
    }
    // SAFETY: out_buf.as_mut_ptr() is valid for out_buf.len() writable bytes.
    unsafe {
        sp16_hal_crash_guard_format_summary(
            sig,
            phase,
            clap_hash,
            budget_bytes,
            out_buf.as_mut_ptr().cast::<c_char>(),
            out_buf.len(),
        );
    }
    out_buf
        .iter()
        .position(|&b| b == 0)
        .unwrap_or(out_buf.len())
}

pub(crate) fn mlock_current_only() -> c_int {
    // SAFETY: Calls Linux mlockall(MCL_CURRENT) only; no raw pointers passed.
    unsafe { sp16_hal_mlock_current_only() }
}

pub(crate) fn crc16_x25(data: &[u8]) -> u16 {
    // SAFETY: data.as_ptr() is valid for data.len() readable bytes.
    unsafe { sp16_hal_crc16_x25(data.as_ptr(), data.len()) }
}

pub(crate) fn rt_set_cpu_affinity(cpu_index: u32) -> c_int {
    // SAFETY: Calls sched_setaffinity on the calling thread after bounds check.
    unsafe { sp16_hal_rt_set_cpu_affinity(cpu_index) }
}

pub(crate) fn is_safe_rt_sleep_us(sleep_us: u32) -> bool {
    // SAFETY: Pure value-based C11 function with no pointer dereferences.
    unsafe { sp16_hal_is_safe_rt_sleep_us(sleep_us) }
}

fn opt_cstr_ptr(opt: Option<&[u8]>) -> *const c_char {
    match opt {
        Some(bytes) => bytes.as_ptr().cast::<c_char>(),
        None => ptr::null(),
    }
}

pub(crate) struct HwDisplayHandle {
    ptr: NonNull<Sp16HwDisplayRaw>,
}

// SAFETY: HwDisplayHandle exclusively owns the underlying OS DRM/FB descriptors;
// all mutating operations require &mut self.
unsafe impl Send for HwDisplayHandle {}

impl HwDisplayHandle {
    pub(crate) fn open(drm_path_nul: Option<&[u8]>, fb_path_nul: Option<&[u8]>) -> Option<Self> {
        // SAFETY: Paths are either NULL or caller-guaranteed NUL-terminated byte buffers.
        let raw =
            unsafe { sp16_hw_display_open(opt_cstr_ptr(drm_path_nul), opt_cstr_ptr(fb_path_nul)) };
        NonNull::new(raw).map(|ptr| Self { ptr })
    }

    pub(crate) fn present_rgba8888(&mut self, rgba: &[u8]) -> c_int {
        // SAFETY: self.ptr is a live handle and rgba is valid for rgba.len() readable bytes.
        unsafe { sp16_hw_display_present_rgba8888(self.ptr.as_ptr(), rgba.as_ptr(), rgba.len()) }
    }

    pub(crate) fn present_rgba8888_dirty(&mut self, rgba: &[u8], rects: &[HwDirtyRect]) -> c_int {
        let rects_ptr = if rects.is_empty() {
            ptr::null()
        } else {
            rects.as_ptr()
        };
        // SAFETY: self.ptr is live, rgba is valid for rgba.len(), and rects_ptr is NULL or valid for rects.len().
        unsafe {
            sp16_hw_display_present_rgba8888_dirty(
                self.ptr.as_ptr(),
                rgba.as_ptr(),
                rgba.len(),
                rects_ptr,
                rects.len(),
            )
        }
    }

    pub(crate) fn fd(&self) -> i32 {
        // SAFETY: self.ptr is a live handle.
        unsafe { sp16_hw_display_fd(self.ptr.as_ptr()) }
    }

    pub(crate) fn raw_ptr(&self) -> *mut Sp16HwDisplayRaw {
        self.ptr.as_ptr()
    }
}

impl Drop for HwDisplayHandle {
    fn drop(&mut self) {
        // SAFETY: self.ptr is uniquely owned and closed exactly once on Drop.
        unsafe { sp16_hw_display_close(self.ptr.as_ptr()) }
    }
}

pub(crate) struct HwGles2Handle {
    ptr: NonNull<Sp16HwGles2Raw>,
}

// SAFETY: HwGles2Handle uniquely owns the GLES2 presenter and its EGL/GBM/DRM
// objects; all mutating operations require &mut self.
unsafe impl Send for HwGles2Handle {}

impl HwGles2Handle {
    pub(crate) fn open(
        display: &HwDisplayHandle,
        width: u32,
        height: u32,
        atlas_alpha: &[u8],
        atlas_w: u32,
        atlas_h: u32,
    ) -> Option<Self> {
        if width == 0 || height == 0 || atlas_w == 0 || atlas_h == 0 {
            return None;
        }
        let required = (atlas_w as usize).checked_mul(atlas_h as usize)?;
        if atlas_alpha.len() < required {
            return None;
        }
        // SAFETY: display owns a live DRM handle; atlas_alpha is readable for at
        // least atlas_w * atlas_h bytes; the C side copies all data before return.
        let raw = unsafe {
            sp16_hw_gles2_open(
                display.raw_ptr(),
                width,
                height,
                atlas_alpha.as_ptr(),
                atlas_w,
                atlas_h,
            )
        };
        NonNull::new(raw).map(|ptr| Self { ptr })
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn present(
        &mut self,
        vertices_xyuvrgba: &[f32],
        vertex_count: u32,
        runs: &[Gles2DrawRunC],
        run_count: u32,
        damage_rects_xywh: &[i32],
        damage_count: u32,
        vbo_slot: u32,
    ) -> c_int {
        let vertices_ptr = if vertices_xyuvrgba.is_empty() {
            ptr::null()
        } else {
            vertices_xyuvrgba.as_ptr()
        };
        let runs_ptr = if runs.is_empty() {
            ptr::null()
        } else {
            runs.as_ptr()
        };
        let damage_ptr = if damage_rects_xywh.is_empty() {
            ptr::null()
        } else {
            damage_rects_xywh.as_ptr()
        };
        // SAFETY: self.ptr is a live handle; optional pointers are NULL when the
        // corresponding count is zero and valid for their counts otherwise.
        unsafe {
            sp16_hw_gles2_present(
                self.ptr.as_ptr(),
                vertices_ptr,
                vertex_count,
                runs_ptr,
                run_count,
                damage_ptr,
                damage_count,
                vbo_slot,
            )
        }
    }

    pub(crate) fn read_rgba8888(&mut self, out_rgba: &mut [u8], byte_len: u32) -> c_int {
        let out_ptr = if out_rgba.is_empty() {
            ptr::null_mut()
        } else {
            out_rgba.as_mut_ptr()
        };
        // SAFETY: self.ptr is a live handle; out_ptr is NULL or writable for
        // byte_len bytes as validated by the safe wrapper before calling.
        unsafe { sp16_hw_gles2_read_rgba8888(self.ptr.as_ptr(), out_ptr, byte_len) }
    }
}

impl Drop for HwGles2Handle {
    fn drop(&mut self) {
        // SAFETY: self.ptr is uniquely owned and closed exactly once on Drop.
        unsafe { sp16_hw_gles2_close(self.ptr.as_ptr()) }
    }
}

pub(crate) struct HwPanelHandle {
    ptr: NonNull<Sp16HwPanelRaw>,
}

// SAFETY: HwPanelHandle exclusively owns the SPI and GPIO_V2 descriptors;
// all transfers require &mut self.
unsafe impl Send for HwPanelHandle {}

impl HwPanelHandle {
    pub(crate) fn open(
        spidev_path_nul: Option<&[u8]>,
        gpiochip_path_nul: Option<&[u8]>,
        xready2_line: u32,
    ) -> Option<Self> {
        // SAFETY: Paths are either NULL or caller-guaranteed NUL-terminated byte buffers.
        let raw = unsafe {
            sp16_hw_panel_open(
                opt_cstr_ptr(spidev_path_nul),
                opt_cstr_ptr(gpiochip_path_nul),
                xready2_line,
            )
        };
        NonNull::new(raw).map(|ptr| Self { ptr })
    }

    pub(crate) fn xfer(&mut self, tx_in: &[u8; 128], rx_out: &mut [u8; 128]) -> c_int {
        // SAFETY: self.ptr is a live handle; tx_in and rx_out are 128-byte buffers.
        unsafe { sp16_hw_panel_xfer(self.ptr.as_ptr(), tx_in.as_ptr(), rx_out.as_mut_ptr()) }
    }

    pub(crate) fn xfer_timed(&mut self, tx_in: &[u8; 128], rx_out: &mut [u8; 128]) -> (c_int, u32) {
        let mut elapsed_us = 0u32;
        // SAFETY: self.ptr is live; tx_in/rx_out are 128-byte buffers; elapsed_us is stack-allocated.
        let rc = unsafe {
            sp16_hw_panel_xfer_timed(
                self.ptr.as_ptr(),
                tx_in.as_ptr(),
                rx_out.as_mut_ptr(),
                &mut elapsed_us,
            )
        };
        (rc, elapsed_us)
    }

    pub(crate) fn fd(&self) -> i32 {
        // SAFETY: self.ptr is a live handle.
        unsafe { sp16_hw_panel_fd(self.ptr.as_ptr()) }
    }

    pub(crate) fn set_standby_on_close(&mut self, standby_ack: bool) {
        // SAFETY: self.ptr is a live handle.
        unsafe { sp16_hw_panel_set_standby_on_close(self.ptr.as_ptr(), standby_ack) }
    }
}

impl Drop for HwPanelHandle {
    fn drop(&mut self) {
        // SAFETY: self.ptr is uniquely owned and sends HardMute (+ optional standby_ack) + closes once.
        unsafe { sp16_hw_panel_close(self.ptr.as_ptr()) }
    }
}

pub(crate) struct HwStripHandle {
    ptr: NonNull<Sp16HwStripRaw>,
}

// SAFETY: HwStripHandle exclusively owns the AD7147 spidev descriptor.
unsafe impl Send for HwStripHandle {}

impl HwStripHandle {
    pub(crate) fn open(spidev_path_nul: Option<&[u8]>) -> Option<Self> {
        // SAFETY: Path is either NULL or a caller-guaranteed NUL-terminated byte buffer.
        let raw = unsafe { sp16_hw_strip_open(opt_cstr_ptr(spidev_path_nul)) };
        NonNull::new(raw).map(|ptr| Self { ptr })
    }

    pub(crate) fn read_pos(&mut self) -> (c_int, u8, bool) {
        let mut pos = 0u8;
        let mut contact = false;
        // SAFETY: self.ptr is live; pos and contact are valid writable stack locations.
        let rc = unsafe { sp16_hw_strip_read_pos(self.ptr.as_ptr(), &mut pos, &mut contact) };
        (rc, pos, contact)
    }

    pub(crate) fn fd(&self) -> i32 {
        // SAFETY: self.ptr is a live handle.
        unsafe { sp16_hw_strip_fd(self.ptr.as_ptr()) }
    }
}

impl Drop for HwStripHandle {
    fn drop(&mut self) {
        // SAFETY: self.ptr is uniquely owned and closed exactly once on Drop.
        unsafe { sp16_hw_strip_close(self.ptr.as_ptr()) }
    }
}

pub(crate) struct HwDacHandle {
    ptr: NonNull<Sp16HwDacRaw>,
}

// SAFETY: HwDacHandle exclusively owns the DAC7811 SPI and SEL_xDSF_THRU GPIO_V2 descriptors.
unsafe impl Send for HwDacHandle {}

impl HwDacHandle {
    pub(crate) fn open(
        spidev_path_nul: Option<&[u8]>,
        gpiochip_path_nul: Option<&[u8]>,
        sel_dsf_thru_line: u32,
    ) -> Option<Self> {
        // SAFETY: Paths are either NULL or caller-guaranteed NUL-terminated byte buffers.
        let raw = unsafe {
            sp16_hw_dac_open(
                opt_cstr_ptr(spidev_path_nul),
                opt_cstr_ptr(gpiochip_path_nul),
                sel_dsf_thru_line,
            )
        };
        NonNull::new(raw).map(|ptr| Self { ptr })
    }

    pub(crate) fn write_code(&mut self, code: i32) -> c_int {
        // SAFETY: self.ptr is a live handle.
        unsafe { sp16_hw_dac_write_code(self.ptr.as_ptr(), code) }
    }

    pub(crate) fn fd(&self) -> i32 {
        // SAFETY: self.ptr is a live handle.
        unsafe { sp16_hw_dac_fd(self.ptr.as_ptr()) }
    }
}

impl Drop for HwDacHandle {
    fn drop(&mut self) {
        // SAFETY: self.ptr is uniquely owned and closed exactly once on Drop.
        unsafe { sp16_hw_dac_close(self.ptr.as_ptr()) }
    }
}

pub(crate) struct HwAlsaHandle {
    ptr: NonNull<Sp16HwAlsaRaw>,
}

// SAFETY: HwAlsaHandle exclusively owns the Triple-SSI ALSA PCM file descriptors.
unsafe impl Send for HwAlsaHandle {}

impl HwAlsaHandle {
    pub(crate) fn open_tdm16(rate_hz: u32, period_frames: u32, periods: u32) -> Option<Self> {
        // SAFETY: Pure value arguments; returns static slot pointer or NULL.
        let raw = unsafe { sp16_hw_alsa_open_tdm16(rate_hz, period_frames, periods) };
        NonNull::new(raw).map(|ptr| Self { ptr })
    }

    pub(crate) fn open_ak4452_streams(
        &mut self,
        open_master_0p: bool,
        open_master_0c: bool,
        open_slave_1p: bool,
        open_slave_1c: bool,
    ) -> c_int {
        // SAFETY: self.ptr is a live handle.
        unsafe {
            sp16_hw_alsa_open_ak4452_streams(
                self.ptr.as_ptr(),
                open_master_0p,
                open_master_0c,
                open_slave_1p,
                open_slave_1c,
            )
        }
    }

    pub(crate) fn start_streams(&mut self) -> c_int {
        // SAFETY: self.ptr is a live handle.
        unsafe { sp16_hw_alsa_start_streams(self.ptr.as_ptr()) }
    }

    pub(crate) fn forward_capture(
        &mut self,
        capture_stream_idx: u32,
        max_lag_periods: u32,
    ) -> (c_int, u32) {
        let mut skipped = 0u32;
        // SAFETY: self.ptr is a live handle; skipped is stack-allocated.
        let rc = unsafe {
            sp16_hw_alsa_forward_capture(
                self.ptr.as_ptr(),
                capture_stream_idx,
                max_lag_periods,
                &mut skipped,
            )
        };
        (rc, skipped)
    }

    pub(crate) fn write_tdm16(&mut self, interleaved: &[i16], frames: u32) -> (c_int, u32) {
        let mut xruns = 0u32;
        // SAFETY: Caller verified interleaved.len() >= frames * 16; xruns is writable.
        let rc = unsafe {
            sp16_hw_alsa_write_tdm16(self.ptr.as_ptr(), interleaved.as_ptr(), frames, &mut xruns)
        };
        (rc, xruns)
    }

    pub(crate) fn write_ak4452_phones(
        &mut self,
        interleaved_s24: &[i32],
        frames: u32,
    ) -> (c_int, u32) {
        let mut xruns = 0u32;
        // SAFETY: Caller verified interleaved_s24.len() >= frames * 2; xruns is writable.
        let rc = unsafe {
            sp16_hw_alsa_write_ak4452_phones(
                self.ptr.as_ptr(),
                interleaved_s24.as_ptr(),
                frames,
                &mut xruns,
            )
        };
        (rc, xruns)
    }

    pub(crate) fn read_ak4452_linein(
        &mut self,
        interleaved_s24: &mut [i32],
        frames: u32,
    ) -> (c_int, u32) {
        let mut xruns = 0u32;
        // SAFETY: Caller verified interleaved_s24.len() >= frames * 2; xruns is writable.
        let rc = unsafe {
            sp16_hw_alsa_read_ak4452_linein(
                self.ptr.as_ptr(),
                interleaved_s24.as_mut_ptr(),
                frames,
                &mut xruns,
            )
        };
        (rc, xruns)
    }

    pub(crate) fn write_ak4452_p6_send(
        &mut self,
        interleaved_s24: &[i32],
        frames: u32,
    ) -> (c_int, u32) {
        let mut xruns = 0u32;
        // SAFETY: Caller verified interleaved_s24.len() >= frames * 2; xruns is writable.
        let rc = unsafe {
            sp16_hw_alsa_write_ak4452_p6_send(
                self.ptr.as_ptr(),
                interleaved_s24.as_ptr(),
                frames,
                &mut xruns,
            )
        };
        (rc, xruns)
    }

    pub(crate) fn read_ak4452_p6_return(
        &mut self,
        interleaved_s24: &mut [i32],
        frames: u32,
    ) -> (c_int, u32) {
        let mut xruns = 0u32;
        // SAFETY: Caller verified interleaved_s24.len() >= frames * 2; xruns is writable.
        let rc = unsafe {
            sp16_hw_alsa_read_ak4452_p6_return(
                self.ptr.as_ptr(),
                interleaved_s24.as_mut_ptr(),
                frames,
                &mut xruns,
            )
        };
        (rc, xruns)
    }

    pub(crate) fn fd(&self) -> i32 {
        // SAFETY: self.ptr is a live handle.
        unsafe { sp16_hw_alsa_fd(self.ptr.as_ptr()) }
    }
}

impl Drop for HwAlsaHandle {
    fn drop(&mut self) {
        // SAFETY: self.ptr is uniquely owned and closes in RED-09 slave-first order.
        unsafe { sp16_hw_alsa_close(self.ptr.as_ptr()) }
    }
}

pub(crate) fn hw_gpio_find_line_cstr(
    line_name_nul: Option<&[u8]>,
    fallback_label_nul: Option<&[u8]>,
    fallback_offset: u32,
    out_chip_buf: &mut [u8],
) -> (c_int, usize, u32) {
    let mut offset = 0u32;
    if out_chip_buf.is_empty() {
        return (-1, 0, 0);
    }
    // SAFETY: Optional slices are NULL or NUL-terminated; out_chip_buf is writable for out_chip_buf.len().
    let rc = unsafe {
        sp16_hw_gpio_find_line(
            opt_cstr_ptr(line_name_nul),
            opt_cstr_ptr(fallback_label_nul),
            fallback_offset,
            out_chip_buf.as_mut_ptr().cast::<c_char>(),
            out_chip_buf.len(),
            &mut offset,
        )
    };
    let len = out_chip_buf
        .iter()
        .position(|&b| b == 0)
        .unwrap_or(out_chip_buf.len());
    (rc, len, offset)
}

pub(crate) fn hw_gpio_set_output_line_cstr(
    gpiochip_path_nul: &[u8],
    line: u32,
    high: bool,
) -> c_int {
    // SAFETY: gpiochip_path_nul is NUL-terminated; passing NULL fd requests/sets/closes safely.
    unsafe {
        sp16_hw_gpio_set_output_line(
            gpiochip_path_nul.as_ptr().cast::<c_char>(),
            line,
            high,
            ptr::null_mut(),
        )
    }
}

pub(crate) fn hw_gpio_set_limiter(enabled: bool) -> c_int {
    // SAFETY: Pure value-based GPIO_V2 limiter switch wrapper.
    unsafe { sp16_hw_gpio_set_limiter(enabled) }
}

pub(crate) fn hw_gpio_set_midi_pass(enabled: bool) -> c_int {
    // SAFETY: Pure value-based GPIO_V2 MIDI_PASS switch wrapper.
    unsafe { sp16_hw_gpio_set_midi_pass(enabled) }
}

pub(crate) fn hw_gpio_release_all() {
    // SAFETY: Releases owned GPIO_V2 limiter/MIDI_PASS line FDs safely.
    unsafe { sp16_hw_gpio_release_all() }
}

pub(crate) fn hw_alsa_parse_cards_buf(cards_bytes: &[u8], card_name_nul: &[u8]) -> i32 {
    // SAFETY: cards_bytes is readable for cards_bytes.len(); card_name_nul is NUL-terminated.
    unsafe {
        sp16_hw_alsa_parse_cards_buf(
            cards_bytes.as_ptr().cast::<c_char>(),
            cards_bytes.len(),
            card_name_nul.as_ptr().cast::<c_char>(),
        )
    }
}

pub(crate) fn hw_alsa_find_card_by_name_cstr(card_name_nul: &[u8]) -> i32 {
    // SAFETY: Caller guarantees card_name_nul ends with a trailing NUL byte.
    unsafe { sp16_hw_alsa_find_card_by_name(card_name_nul.as_ptr().cast::<c_char>()) }
}

pub(crate) fn hw_backlight_set_step_cstr(dir_path_nul: &[u8], step: u8) -> c_int {
    // SAFETY: Caller guarantees dir_path_nul ends with a trailing NUL byte.
    unsafe { sp16_hw_backlight_set_step(dir_path_nul.as_ptr().cast::<c_char>(), step) }
}

pub(crate) fn hw_rt_set_fifo(prio: i32) -> c_int {
    // SAFETY: Pure value-based Linux sched_setscheduler wrapper.
    unsafe { sp16_hw_rt_set_fifo(prio) }
}

pub(crate) fn hw_sleep_us(us: u32) -> c_int {
    // SAFETY: Pure value-based CLOCK_MONOTONIC sleep wrapper.
    unsafe { sp16_hw_sleep_us(us) }
}
pub(crate) fn release_boot_display_hold() -> c_int {
    // SAFETY: Best-effort sysfs write wrapper.
    unsafe { sp16_hal_release_boot_display_hold() }
}

pub(crate) fn hw_parse_thermal_millic_buf(bytes: &[u8]) -> (c_int, i32) {
    let mut millic = 0i32;
    // SAFETY: bytes is readable for bytes.len(); millic is valid writable stack storage.
    let rc = unsafe {
        sp16_hw_parse_thermal_millic_buf(bytes.as_ptr().cast::<c_char>(), bytes.len(), &mut millic)
    };
    (rc, millic)
}

pub(crate) fn hw_read_thermal_millic_cstr(sysfs_path_nul: Option<&[u8]>) -> (c_int, i32) {
    let mut millic = 0i32;
    // SAFETY: sysfs_path_nul is NULL or NUL-terminated; millic is valid writable stack storage.
    let rc = unsafe { sp16_hw_read_thermal_millic(opt_cstr_ptr(sysfs_path_nul), &mut millic) };
    (rc, millic)
}

pub(crate) fn hw_read_usb_overcurrent_cstr(
    gpiochip_path_nul: Option<&[u8]>,
    line: u32,
) -> (c_int, bool) {
    let mut fault = false;
    // SAFETY: gpiochip_path_nul is NULL or NUL-terminated; fault is valid writable stack storage.
    let rc =
        unsafe { sp16_hw_read_usb_overcurrent(opt_cstr_ptr(gpiochip_path_nul), line, &mut fault) };
    (rc, fault)
}

pub(crate) struct SysDynLibHandle {
    ptr: NonNull<c_void>,
}

// SAFETY: A dlopen handle may be transferred between threads; symbol lookups are read-only
// and dlclose runs once on Drop.
unsafe impl Send for SysDynLibHandle {}

impl SysDynLibHandle {
    pub(crate) fn open(path_nul: &[u8], global_syms: bool) -> Option<Self> {
        // SAFETY: Caller guarantees path_nul is NUL-terminated.
        let raw = unsafe { sp16_sys_dlopen(path_nul.as_ptr().cast::<c_char>(), global_syms) };
        NonNull::new(raw).map(|ptr| Self { ptr })
    }

    pub(crate) fn symbol(&self, sym_nul: &[u8]) -> Option<NonNull<c_void>> {
        // SAFETY: self.ptr is a live dlopen handle; sym_nul is NUL-terminated.
        let raw = unsafe { sp16_sys_dlsym(self.ptr.as_ptr(), sym_nul.as_ptr().cast::<c_char>()) };
        NonNull::new(raw)
    }
}

impl Drop for SysDynLibHandle {
    fn drop(&mut self) {
        // SAFETY: self.ptr is uniquely owned and closed exactly once on Drop.
        let _ = unsafe { sp16_sys_dlclose(self.ptr.as_ptr()) };
    }
}

pub(crate) fn sys_statvfs_bytes_cstr(path_nul: &[u8]) -> (c_int, u64, u64) {
    let mut avail = 0u64;
    let mut total = 0u64;
    // SAFETY: path_nul is NUL-terminated; avail and total are valid writable stack locations.
    let rc = unsafe {
        sp16_sys_statvfs_bytes(path_nul.as_ptr().cast::<c_char>(), &mut avail, &mut total)
    };
    (rc, avail, total)
}

pub(crate) fn sys_futex_wait(word: &AtomicU32, expected: u32, timeout_us: u32) -> i32 {
    // SAFETY: AtomicU32 has identical layout/alignment to u32 and remains alive during the wait.
    unsafe { sp16_sys_futex_wait(word.as_ptr(), expected, timeout_us) }
}

pub(crate) fn sys_futex_wake(word: &AtomicU32, max_waiters: u32) -> i32 {
    // SAFETY: AtomicU32 has identical layout/alignment to u32 and remains alive during the wake.
    unsafe { sp16_sys_futex_wake(word.as_ptr(), max_waiters) }
}

pub(crate) fn sys_sched_set_fifo(prio: i32) -> c_int {
    // SAFETY: Pure value-based Linux sched_setscheduler(SCHED_FIFO) wrapper.
    unsafe { sp16_sys_sched_set_fifo(prio) }
}

pub(crate) fn sys_sched_set_other() -> c_int {
    // SAFETY: Pure value-based Linux sched_setscheduler(SCHED_OTHER) wrapper.
    unsafe { sp16_sys_sched_set_other() }
}

pub(crate) fn sys_sync_all() -> c_int {
    // SAFETY: Pure Linux sync(2) wrapper with no pointers.
    unsafe { sp16_sys_sync_all() }
}

pub(crate) fn sys_remount_readonly_cstr(mountpoint_nul: &[u8]) -> c_int {
    // SAFETY: Caller guarantees mountpoint_nul is NUL-terminated.
    unsafe { sp16_sys_remount_readonly(mountpoint_nul.as_ptr().cast::<c_char>()) }
}

pub(crate) fn sys_remount_readwrite_cstr(mountpoint_nul: &[u8]) -> c_int {
    // SAFETY: Caller guarantees mountpoint_nul is NUL-terminated.
    unsafe { sp16_sys_remount_readwrite(mountpoint_nul.as_ptr().cast::<c_char>()) }
}

pub(crate) fn sys_umount_clean_cstr(mountpoint_nul: &[u8]) -> c_int {
    // SAFETY: Caller guarantees mountpoint_nul is NUL-terminated.
    unsafe { sp16_sys_umount_clean(mountpoint_nul.as_ptr().cast::<c_char>()) }
}

pub(crate) fn sys_usb_gadget_set_lun_cstr(lun_file_nul: &[u8], backing_nul: &[u8]) -> c_int {
    // SAFETY: Caller guarantees both slices are NUL-terminated.
    unsafe {
        sp16_sys_usb_gadget_set_lun(
            lun_file_nul.as_ptr().cast::<c_char>(),
            backing_nul.as_ptr().cast::<c_char>(),
        )
    }
}

#[cfg(all(test, target_os = "linux"))]
#[repr(C, align(8))]
struct Sp16TestPanelBuf([u8; 64]);

#[cfg(all(test, target_os = "linux"))]
pub(crate) fn test_panel_xfer_timed_with_fds(
    spi_fd: i32,
    gpio_line_fd: i32,
    tx_in: &[u8; 128],
    rx_out: &mut [u8; 128],
) -> c_int {
    let mut panel = Sp16TestPanelBuf([0u8; 64]);
    // SAFETY: Layout prefix matches struct sp16_hw_panel (atomic bool pad, two i32 fds,
    // primed=1, last_xready2=0); timeout/SPI-error paths never touch the trailing timespec.
    unsafe {
        let base = panel.0.as_mut_ptr();
        base.add(4).cast::<i32>().write_unaligned(spi_fd);
        base.add(8).cast::<i32>().write_unaligned(gpio_line_fd);
        base.add(12).write(1u8);
        base.add(14).write(0u8);
        sp16_hw_panel_xfer_timed(
            base.cast::<Sp16HwPanelRaw>(),
            tx_in.as_ptr(),
            rx_out.as_mut_ptr(),
            ptr::null_mut(),
        )
    }
}

#[cfg(all(test, target_os = "linux"))]
extern "C" {
    fn mkfifo(pathname: *const c_char, mode: u32) -> c_int;
}

#[cfg(all(test, target_os = "linux"))]
pub(crate) fn test_mkfifo(path_nul: &[u8], mode: u32) -> bool {
    // SAFETY: path_nul is NUL-terminated and mkfifo does not retain the pointer.
    unsafe { mkfifo(path_nul.as_ptr().cast::<c_char>(), mode) == 0 }
}

pub(crate) fn gc320_open(mask_way: u8, whole_step: u8) -> (c_int, Sp16Gc320Ctx) {
    let mut ctx = Sp16Gc320Ctx {
        drm_fd: -1,
        gpu_model: 0,
        mask_way: 0,
        whole_step: 0,
        _pad: [0; 2],
        jobs_submitted: 0,
        jobs_proven: 0,
        hung_errors: 0,
        available: false,
        _pad2: [0; 3],
    };
    // SAFETY: ctx is a valid stack-local zeroed-compatible struct.
    let rc = unsafe { sp16_gc320_open(&mut ctx as *mut Sp16Gc320Ctx, mask_way, whole_step) };
    (rc, ctx)
}

#[cfg(test)]
pub(crate) fn gc320_open_into(ctx: &mut Sp16Gc320Ctx, mask_way: u8, whole_step: u8) -> c_int {
    // SAFETY: ctx is a valid mutable reference to an initialized Sp16Gc320Ctx.
    unsafe { sp16_gc320_open(ctx as *mut Sp16Gc320Ctx, mask_way, whole_step) }
}

pub(crate) fn gc320_close(ctx: &mut Sp16Gc320Ctx) {
    // SAFETY: ctx is a valid mutable reference to an initialized Sp16Gc320Ctx.
    unsafe { sp16_gc320_close(ctx as *mut Sp16Gc320Ctx) }
}

pub(crate) fn gc320_set_calibration(ctx: &mut Sp16Gc320Ctx, mask_way: u8, whole_step: u8) -> c_int {
    // SAFETY: ctx is a valid mutable reference.
    unsafe { sp16_gc320_set_calibration(ctx as *mut Sp16Gc320Ctx, mask_way, whole_step) }
}

pub(crate) fn gc320_validate_surface_geometry(
    width: u32,
    height: u32,
    stride: u32,
    bpp: u8,
) -> c_int {
    // SAFETY: Pure value call.
    unsafe { sp16_gc320_validate_surface_geometry(width, height, stride, bpp) }
}

pub(crate) fn gc320_record_job_proof(
    ctx: &mut Sp16Gc320Ctx,
    submitted_seq: u32,
    observed_seq: u32,
) -> c_int {
    // SAFETY: ctx is a valid mutable reference.
    unsafe { sp16_gc320_record_job_proof(ctx as *mut Sp16Gc320Ctx, submitted_seq, observed_seq) }
}

pub(crate) fn read_pu_stats(path_nul: Option<&[u8]>) -> (c_int, Sp16PuStats) {
    let mut out = Sp16PuStats::default();
    let ptr = match path_nul {
        Some(p) => p.as_ptr().cast::<c_char>(),
        None => core::ptr::null(),
    };
    // SAFETY: ptr is NULL or a NUL-terminated buffer; out is valid writable storage.
    let rc = unsafe { sp16_hal_read_pu_stats(ptr, &mut out as *mut Sp16PuStats) };
    (rc, out)
}

pub(crate) fn color_preset_ctm_matrix(preset: c_int) -> (c_int, [i64; 9]) {
    let mut m = [0i64; 9];
    // SAFETY: m is a valid 9-element i64 buffer.
    let rc = unsafe { sp16_hal_color_preset_ctm_matrix(preset, m.as_mut_ptr()) };
    (rc, m)
}
