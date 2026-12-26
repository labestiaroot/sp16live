#![no_std]
#![deny(unsafe_code)]

mod ffi;

const MAX_STACK_PATH_LEN: usize = 511;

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
}

/// Fail-closed check against forbidden SP-16 flash, bootloader, watchdog,
/// unsafe backlight sysfs, and raw memory device nodes (`ZERO-FLASH`).
pub fn is_forbidden_device_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    if bytes.is_empty() || bytes.len() > MAX_STACK_PATH_LEN {
        return true;
    }
    if bytes.contains(&0) {
        return true;
    }
    let mut stack_buf = [0u8; MAX_STACK_PATH_LEN + 1];
    stack_buf[..bytes.len()].copy_from_slice(bytes);
    stack_buf[bytes.len()] = 0;
    ffi::is_forbidden_cstr(&stack_buf[..=bytes.len()])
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

/// Lock current process mappings into RAM (`mlockall(MCL_CURRENT)` only; `ERR-12`).
#[inline]
pub fn mlock_current_only() -> Result<(), HalStatus> {
    match HalStatus::from_raw(ffi::mlock_current_only()) {
        HalStatus::Ok => Ok(()),
        err => Err(err),
    }
}

/// Compute front-panel CRC-16/X-25 (`poly 0x8408` reflected, init `0xFFFF`, final `~crc`).
#[inline]
pub fn crc16_x25(data: &[u8]) -> u16 {
    ffi::crc16_x25(data)
}

/// Pin the calling thread to a single CPU core index.
#[inline]
pub fn rt_set_cpu_affinity(cpu_index: u32) -> Result<(), HalStatus> {
    match HalStatus::from_raw(ffi::rt_set_cpu_affinity(cpu_index)) {
        HalStatus::Ok => Ok(()),
        err => Err(err),
    }
}

#[cfg(test)]
mod tests {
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
}
