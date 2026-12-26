#![no_std]
#![deny(unsafe_code)]

mod ffi;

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
}

impl HalStatus {
    #[inline]
    pub const fn from_raw(code: i32) -> Self {
        match code {
            0 => Self::Ok,
            -1 => Self::InvalidArg,
            -2 => Self::ForbiddenPath,
            -3 => Self::Unsupported,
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

/// Decode `AD7147` touch-strip position (`(0x7F - b0) & 0x7F`) and contact flag (`(b1 >> 7) & 1`).
#[inline]
pub fn ad7147_decode_pos(b0: u8, b1: u8) -> (u8, bool) {
    ffi::ad7147_decode_pos(b0, b1)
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

/// Install the 64 KiB static `sigaltstack` and async-signal-safe `CrashGuard` handlers.
#[inline]
pub fn crash_guard_install() -> Result<(), HalStatus> {
    HalStatus::from_raw(ffi::crash_guard_install()).into_result()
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

#[cfg(test)]
mod tests {
    extern crate std;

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
}
