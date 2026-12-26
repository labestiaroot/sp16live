#![allow(unsafe_code)]

use core::ffi::{c_char, c_int};

extern "C" {
    fn sp16_hal_is_forbidden_device_path(path: *const c_char) -> bool;
    fn sp16_hal_clamp_led_rgb(level: i32) -> u8;
    fn sp16_hal_clamp_dimmer(level: i32) -> u8;
    fn sp16_hal_dac7811_encode_be(code: i32, out_be: *mut u8) -> u16;
    fn sp16_hal_mlock_current_only() -> c_int;
    fn sp16_hal_crc16_x25(data: *const u8, len: usize) -> u16;
    fn sp16_hal_rt_set_cpu_affinity(cpu_index: u32) -> c_int;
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

pub(crate) fn dac7811_encode_be(code: i32) -> (u16, [u8; 2]) {
    let mut out = [0u8; 2];
    // SAFETY: out points to 2 writable stack bytes as required by sp16_hal_dac7811_encode_be.
    let word = unsafe { sp16_hal_dac7811_encode_be(code, out.as_mut_ptr()) };
    (word, out)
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
