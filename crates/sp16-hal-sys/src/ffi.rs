#![allow(unsafe_code)]

use core::ffi::{c_char, c_int, CStr};
use core::ptr;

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
    fn sp16_hal_swab32_inplace(buf: *mut u8, len_bytes: usize);
    fn sp16_hal_is_valid_next_target(target: *const c_char) -> bool;
    fn sp16_hal_write_next_target(path: *const c_char, target: *const c_char) -> c_int;
    fn sp16_hal_alsa_teardown_order(out_names: *mut *const c_char) -> usize;
    fn sp16_hal_crash_guard_build_hard_mute_frame(out_128: *mut u8, swab32: bool);
    fn sp16_hal_crash_guard_register_fds(
        panel_spi_fd: i32,
        drm_card_fd: i32,
        crash_log_path: *const c_char,
    );
    fn sp16_hal_crash_guard_install() -> c_int;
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
