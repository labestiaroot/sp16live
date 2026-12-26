#![allow(unsafe_code)]

use core::ffi::{c_char, c_int, CStr};
use core::ptr::{self, NonNull};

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
    fn sp16_hw_display_fd(disp: *const Sp16HwDisplayRaw) -> i32;
    fn sp16_hw_display_close(disp: *mut Sp16HwDisplayRaw);

    fn sp16_hw_panel_open(
        spidev_path: *const c_char,
        gpiochip_path: *const c_char,
        xready2_line: u32,
    ) -> *mut Sp16HwPanelRaw;
    fn sp16_hw_panel_xfer(panel: *mut Sp16HwPanelRaw, tx_in: *const u8, rx_out: *mut u8) -> c_int;
    fn sp16_hw_panel_fd(panel: *const Sp16HwPanelRaw) -> i32;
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
    fn sp16_hw_alsa_write_tdm16(
        alsa: *mut Sp16HwAlsaRaw,
        interleaved: *const i16,
        frames: u32,
        out_xruns: *mut u32,
    ) -> c_int;
    fn sp16_hw_alsa_fd(alsa: *const Sp16HwAlsaRaw) -> i32;
    fn sp16_hw_alsa_close(alsa: *mut Sp16HwAlsaRaw);

    fn sp16_hw_backlight_set_step(dir_path: *const c_char, step: u8) -> c_int;
    fn sp16_hw_rt_set_fifo(prio: i32) -> c_int;
    fn sp16_hw_sleep_us(us: u32) -> c_int;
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

    pub(crate) fn fd(&self) -> i32 {
        // SAFETY: self.ptr is a live handle.
        unsafe { sp16_hw_display_fd(self.ptr.as_ptr()) }
    }
}

impl Drop for HwDisplayHandle {
    fn drop(&mut self) {
        // SAFETY: self.ptr is uniquely owned and closed exactly once on Drop.
        unsafe { sp16_hw_display_close(self.ptr.as_ptr()) }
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

    pub(crate) fn fd(&self) -> i32 {
        // SAFETY: self.ptr is a live handle.
        unsafe { sp16_hw_panel_fd(self.ptr.as_ptr()) }
    }
}

impl Drop for HwPanelHandle {
    fn drop(&mut self) {
        // SAFETY: self.ptr is uniquely owned and sends HardMute + closes exactly once.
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

    pub(crate) fn write_tdm16(&mut self, interleaved: &[i16], frames: u32) -> (c_int, u32) {
        let mut xruns = 0u32;
        // SAFETY: Caller verified interleaved.len() >= frames * 16; xruns is writable.
        let rc = unsafe {
            sp16_hw_alsa_write_tdm16(self.ptr.as_ptr(), interleaved.as_ptr(), frames, &mut xruns)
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
