//! Global platform configuration (`config/sp16live.cbor`), canonical CBOR v2
//! serialization, and crash-safe single-file atomic persistence.
//!
//! Strictly enforces:
//! - PRD §1.2 & §7.10 unit-wide platform settings (`backlight_level`, `led_dimmer`,
//!   `touch_calibration`, `buffer_frames`, `analog_limiter`, `midi_pass`,
//!   `header_telemetry`).
//! - Threat Model §2.3 single-file atomic commit (`<target>.tmp-<pid>-<seq>` with
//!   `create_new(true)` -> `write_all` -> `sync_all` -> close -> `rename` -> `fsync(parent)`).
//! - Threat Model §3.3 bounded CBOR decoding (`<= 4096` bytes for config/touchcal)
//!   and `ZERO-FLASH` path validation.

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use sp16_core::{TouchCalError, TouchCalibration, SPI_DIMMER_MAX, SPI_DIMMER_MIN};

use crate::cbor::{decode_cbor_with_limits, encode_cbor, CborError, CborLimits, CborValue};

pub const CONFIG_SCHEMA_VERSION: u64 = 2;
pub const MIN_BACKLIGHT_LEVEL: u8 = 1;
pub const MAX_BACKLIGHT_LEVEL: u8 = 5;
pub const DEFAULT_BACKLIGHT_LEVEL: u8 = 5;
pub const MIN_LED_DIMMER: u8 = SPI_DIMMER_MIN;
pub const MAX_LED_DIMMER: u8 = SPI_DIMMER_MAX;
pub const DEFAULT_LED_DIMMER: u8 = SPI_DIMMER_MAX;
pub const MAX_CONFIG_FILE_BYTES: usize = 4_096;
pub const MAX_UNKNOWN_CONFIG_FIELDS: usize = 64;

/// Calibrated `pwm-backlight.1` hardware brightness steps for levels `1..=5`
/// (`PRD §2.2`, `§7.10`).
pub const BACKLIGHT_PWM_STEPS: [u8; 5] = [0x13, 0x2c, 0x5b, 0x9e, 0xf8];

static ATOMIC_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum HeaderTelemetryMode {
    Off,
    #[default]
    Dsp,
    Cpu,
}

impl HeaderTelemetryMode {
    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Dsp => "dsp",
            Self::Cpu => "cpu",
        }
    }

    #[inline]
    pub fn from_token(token: &str) -> Option<Self> {
        match token {
            "off" => Some(Self::Off),
            "dsp" => Some(Self::Dsp),
            "cpu" => Some(Self::Cpu),
            _ => None,
        }
    }
}

#[repr(u16)]
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum AlsaBufferFrames {
    #[default]
    F64 = 64,
    F128 = 128,
    F256 = 256,
}

impl AlsaBufferFrames {
    #[inline]
    pub const fn frames(self) -> u16 {
        self as u16
    }

    #[inline]
    pub const fn from_frames(frames: u16) -> Option<Self> {
        match frames {
            64 => Some(Self::F64),
            128 => Some(Self::F128),
            256 => Some(Self::F256),
            _ => None,
        }
    }
}

#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum UtilityTab {
    #[default]
    Audio,
    Display,
    TouchCal,
    MidiSync,
    StorageUsb,
    PluginsClap,
    SystemPower,
}

impl UtilityTab {
    pub const ALL: [Self; 7] = [
        Self::Audio,
        Self::Display,
        Self::TouchCal,
        Self::MidiSync,
        Self::StorageUsb,
        Self::PluginsClap,
        Self::SystemPower,
    ];

    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Audio => "AUDIO",
            Self::Display => "DISPLAY",
            Self::TouchCal => "TOUCH CAL",
            Self::MidiSync => "MIDI & SYNC",
            Self::StorageUsb => "STORAGE & USB",
            Self::PluginsClap => "PLUGINS (CLAP)",
            Self::SystemPower => "SYSTEM & POWER",
        }
    }
}

#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum ConfigError {
    InvalidPath,
    ForbiddenPath,
    SymlinkNotAllowed,
    NotARegularFile,
    FileTooLarge,
    UnsupportedSchemaVersion(u64),
    MissingField(&'static str),
    InvalidFieldType(&'static str),
    InvalidBacklightLevel(u8),
    InvalidLedDimmer(u8),
    InvalidBufferFrames(u64),
    InvalidHeaderTelemetry,
    InvalidTouchCalibration(TouchCalError),
    TooManyUnknownFields,
    Cbor(CborError),
    Io(ErrorKind),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPath => write!(f, "invalid config path"),
            Self::ForbiddenPath => write!(f, "forbidden device/system path"),
            Self::SymlinkNotAllowed => write!(f, "symlinks are not allowed for config files"),
            Self::NotARegularFile => write!(f, "config path is not a regular file"),
            Self::FileTooLarge => write!(
                f,
                "config file exceeds {MAX_CONFIG_FILE_BYTES}-byte ceiling"
            ),
            Self::UnsupportedSchemaVersion(v) => {
                write!(f, "unsupported config schema version: {v}")
            }
            Self::MissingField(name) => write!(f, "missing config field: {name}"),
            Self::InvalidFieldType(name) => write!(f, "invalid type for config field: {name}"),
            Self::InvalidBacklightLevel(v) => {
                write!(f, "backlight_level out of range 1..=5: {v}")
            }
            Self::InvalidLedDimmer(v) => write!(f, "led_dimmer out of range 1..=4: {v}"),
            Self::InvalidBufferFrames(v) => {
                write!(f, "buffer_frames must be 64, 128, or 256: {v}")
            }
            Self::InvalidHeaderTelemetry => write!(f, "invalid header_telemetry value"),
            Self::InvalidTouchCalibration(err) => {
                write!(f, "invalid touch calibration matrix: {err:?}")
            }
            Self::TooManyUnknownFields => write!(f, "too many unknown fields in config map"),
            Self::Cbor(err) => write!(f, "CBOR codec error: {err}"),
            Self::Io(kind) => write!(f, "I/O error: {kind:?}"),
        }
    }
}

impl std::error::Error for ConfigError {}

impl From<CborError> for ConfigError {
    fn from(err: CborError) -> Self {
        Self::Cbor(err)
    }
}

impl From<std::io::Error> for ConfigError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err.kind())
    }
}

#[derive(Copy, Clone, PartialEq, Debug)]
pub struct PlatformConfig {
    pub backlight_level: u8,
    pub led_dimmer: u8,
    pub touch_calibration: TouchCalibration,
    pub buffer_frames: AlsaBufferFrames,
    pub analog_limiter: bool,
    pub midi_pass: bool,
    pub header_telemetry: HeaderTelemetryMode,
}

impl PlatformConfig {
    pub const fn new() -> Self {
        Self {
            backlight_level: DEFAULT_BACKLIGHT_LEVEL,
            led_dimmer: DEFAULT_LED_DIMMER,
            touch_calibration: TouchCalibration::factory_default(),
            buffer_frames: AlsaBufferFrames::F64,
            analog_limiter: false,
            midi_pass: false,
            header_telemetry: HeaderTelemetryMode::Dsp,
        }
    }

    #[inline]
    pub const fn backlight_pwm(&self) -> u8 {
        let clamped = if self.backlight_level < MIN_BACKLIGHT_LEVEL {
            MIN_BACKLIGHT_LEVEL
        } else if self.backlight_level > MAX_BACKLIGHT_LEVEL {
            MAX_BACKLIGHT_LEVEL
        } else {
            self.backlight_level
        };
        BACKLIGHT_PWM_STEPS[(clamped - 1) as usize]
    }

    /// Validates all platform config invariants before encoding or persistence.
    pub fn validate(&self) -> Result<(), ConfigError> {
        if !(MIN_BACKLIGHT_LEVEL..=MAX_BACKLIGHT_LEVEL).contains(&self.backlight_level) {
            return Err(ConfigError::InvalidBacklightLevel(self.backlight_level));
        }
        if !(MIN_LED_DIMMER..=MAX_LED_DIMMER).contains(&self.led_dimmer) {
            return Err(ConfigError::InvalidLedDimmer(self.led_dimmer));
        }
        let _ = TouchCalibration::from_matrix(self.touch_calibration.matrix())
            .map_err(ConfigError::InvalidTouchCalibration)?;
        Ok(())
    }

    /// Encodes `PlatformConfig` to canonical definite-length CBOR bytes.
    pub fn to_cbor_bytes(&self) -> Result<Vec<u8>, ConfigError> {
        self.validate()?;

        let matrix = self.touch_calibration.matrix();
        let cal_arr = CborValue::Array(
            matrix
                .iter()
                .map(|&coeff| CborValue::Float64(coeff as f64))
                .collect(),
        );

        let root = CborValue::Map(vec![
            (
                CborValue::Text("schema_version".to_owned()),
                CborValue::Unsigned(CONFIG_SCHEMA_VERSION),
            ),
            (
                CborValue::Text("backlight_level".to_owned()),
                CborValue::Unsigned(self.backlight_level as u64),
            ),
            (
                CborValue::Text("led_dimmer".to_owned()),
                CborValue::Unsigned(self.led_dimmer as u64),
            ),
            (CborValue::Text("touch_calibration".to_owned()), cal_arr),
            (
                CborValue::Text("buffer_frames".to_owned()),
                CborValue::Unsigned(self.buffer_frames.frames() as u64),
            ),
            (
                CborValue::Text("analog_limiter".to_owned()),
                CborValue::Bool(self.analog_limiter),
            ),
            (
                CborValue::Text("midi_pass".to_owned()),
                CborValue::Bool(self.midi_pass),
            ),
            (
                CborValue::Text("header_telemetry".to_owned()),
                CborValue::Text(self.header_telemetry.as_str().to_owned()),
            ),
        ]);

        let bytes = encode_cbor(&root)?;
        if bytes.len() > MAX_CONFIG_FILE_BYTES {
            return Err(ConfigError::FileTooLarge);
        }
        Ok(bytes)
    }

    /// Decodes and strictly validates `PlatformConfig` from canonical CBOR bytes.
    pub fn from_cbor_bytes(bytes: &[u8]) -> Result<Self, ConfigError> {
        if bytes.len() > MAX_CONFIG_FILE_BYTES {
            return Err(ConfigError::FileTooLarge);
        }
        let limits = CborLimits {
            max_input_bytes: MAX_CONFIG_FILE_BYTES,
            ..CborLimits::default()
        };
        let root = decode_cbor_with_limits(bytes, limits)?;
        let Some(entries) = root.as_map() else {
            return Err(ConfigError::InvalidFieldType("root"));
        };

        let mut schema_version: Option<u64> = None;
        let mut backlight_level: Option<u8> = None;
        let mut led_dimmer: Option<u8> = None;
        let mut touch_calibration: Option<TouchCalibration> = None;
        let mut buffer_frames: Option<AlsaBufferFrames> = None;
        let mut analog_limiter: Option<bool> = None;
        let mut midi_pass: Option<bool> = None;
        let mut header_telemetry: Option<HeaderTelemetryMode> = None;
        let mut unknown_fields: usize = 0;

        for (k, v) in entries {
            let Some(key) = k.as_text() else {
                return Err(ConfigError::InvalidFieldType("map_key"));
            };
            match key {
                "schema_version" => {
                    let Some(ver) = v.as_u64() else {
                        return Err(ConfigError::InvalidFieldType("schema_version"));
                    };
                    if ver != CONFIG_SCHEMA_VERSION {
                        return Err(ConfigError::UnsupportedSchemaVersion(ver));
                    }
                    schema_version = Some(ver);
                }
                "backlight_level" => {
                    let Some(raw) = v.as_u64() else {
                        return Err(ConfigError::InvalidFieldType("backlight_level"));
                    };
                    let Ok(val) = u8::try_from(raw) else {
                        return Err(ConfigError::InvalidBacklightLevel(u8::MAX));
                    };
                    if !(MIN_BACKLIGHT_LEVEL..=MAX_BACKLIGHT_LEVEL).contains(&val) {
                        return Err(ConfigError::InvalidBacklightLevel(val));
                    }
                    backlight_level = Some(val);
                }
                "led_dimmer" => {
                    let Some(raw) = v.as_u64() else {
                        return Err(ConfigError::InvalidFieldType("led_dimmer"));
                    };
                    let Ok(val) = u8::try_from(raw) else {
                        return Err(ConfigError::InvalidLedDimmer(u8::MAX));
                    };
                    if !(MIN_LED_DIMMER..=MAX_LED_DIMMER).contains(&val) {
                        return Err(ConfigError::InvalidLedDimmer(val));
                    }
                    led_dimmer = Some(val);
                }
                "touch_calibration" => {
                    let Some(items) = v.as_array() else {
                        return Err(ConfigError::InvalidFieldType("touch_calibration"));
                    };
                    if items.len() != 6 {
                        return Err(ConfigError::InvalidFieldType("touch_calibration"));
                    }
                    let mut matrix = [0.0f32; 6];
                    for (idx, item) in items.iter().enumerate() {
                        let Some(val_f64) = item.as_f64() else {
                            return Err(ConfigError::InvalidFieldType("touch_calibration"));
                        };
                        if !val_f64.is_finite() {
                            return Err(ConfigError::InvalidTouchCalibration(
                                TouchCalError::NonFiniteInput,
                            ));
                        }
                        let val_f32 = val_f64 as f32;
                        if !val_f32.is_finite() {
                            return Err(ConfigError::InvalidTouchCalibration(
                                TouchCalError::NonFiniteInput,
                            ));
                        }
                        matrix[idx] = val_f32;
                    }
                    let cal = TouchCalibration::from_matrix(matrix)
                        .map_err(ConfigError::InvalidTouchCalibration)?;
                    touch_calibration = Some(cal);
                }
                "buffer_frames" => {
                    let Some(raw) = v.as_u64() else {
                        return Err(ConfigError::InvalidFieldType("buffer_frames"));
                    };
                    let frames = u16::try_from(raw)
                        .ok()
                        .and_then(AlsaBufferFrames::from_frames)
                        .ok_or(ConfigError::InvalidBufferFrames(raw))?;
                    buffer_frames = Some(frames);
                }
                "analog_limiter" => {
                    let Some(flag) = v.as_bool() else {
                        return Err(ConfigError::InvalidFieldType("analog_limiter"));
                    };
                    analog_limiter = Some(flag);
                }
                "midi_pass" => {
                    let Some(flag) = v.as_bool() else {
                        return Err(ConfigError::InvalidFieldType("midi_pass"));
                    };
                    midi_pass = Some(flag);
                }
                "header_telemetry" => {
                    let Some(token) = v.as_text() else {
                        return Err(ConfigError::InvalidFieldType("header_telemetry"));
                    };
                    let mode = HeaderTelemetryMode::from_token(token)
                        .ok_or(ConfigError::InvalidHeaderTelemetry)?;
                    header_telemetry = Some(mode);
                }
                _ => {
                    unknown_fields = unknown_fields.saturating_add(1);
                    if unknown_fields > MAX_UNKNOWN_CONFIG_FIELDS {
                        return Err(ConfigError::TooManyUnknownFields);
                    }
                }
            }
        }

        let _ = schema_version.ok_or(ConfigError::MissingField("schema_version"))?;
        let cfg = Self {
            backlight_level: backlight_level.ok_or(ConfigError::MissingField("backlight_level"))?,
            led_dimmer: led_dimmer.ok_or(ConfigError::MissingField("led_dimmer"))?,
            touch_calibration: touch_calibration
                .ok_or(ConfigError::MissingField("touch_calibration"))?,
            buffer_frames: buffer_frames.ok_or(ConfigError::MissingField("buffer_frames"))?,
            analog_limiter: analog_limiter.ok_or(ConfigError::MissingField("analog_limiter"))?,
            midi_pass: midi_pass.ok_or(ConfigError::MissingField("midi_pass"))?,
            header_telemetry: header_telemetry
                .ok_or(ConfigError::MissingField("header_telemetry"))?,
        };
        cfg.validate()?;
        Ok(cfg)
    }

    /// Crash-safe single-file atomic commit (`Threat Model §2.3`):
    /// validates `path` (no `..`, NUL, symlinks, or forbidden device prefixes),
    /// writes `<target>.tmp-<pid>-<seq>` with `create_new(true)`, flushes data
    /// (`sync_all`), closes the file, atomically renames onto `path`, and
    /// `fsync`s the parent directory.
    pub fn save_atomic(&self, path: &Path) -> Result<(), ConfigError> {
        validate_config_path(path)?;

        match fs::symlink_metadata(path) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return Err(ConfigError::SymlinkNotAllowed);
                }
                if !meta.file_type().is_file() {
                    return Err(ConfigError::NotARegularFile);
                }
            }
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            Err(err) => return Err(ConfigError::from(err)),
        }

        let bytes = self.to_cbor_bytes()?;

        let parent = match path.parent() {
            Some(p) if !p.as_os_str().is_empty() => p,
            _ => Path::new("."),
        };
        let Some(file_name) = path.file_name() else {
            return Err(ConfigError::InvalidPath);
        };

        let pid = std::process::id();
        let seq = ATOMIC_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let mut tmp_name = file_name.to_os_string();
        tmp_name.push(format!(".tmp-{pid}-{seq:08x}"));
        let tmp_path = parent.join(tmp_name);

        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;

        if let Err(err) = file.write_all(&bytes).and_then(|()| file.sync_all()) {
            drop(file);
            let _ = fs::remove_file(&tmp_path);
            return Err(ConfigError::from(err));
        }

        drop(file);

        if let Err(err) = fs::rename(&tmp_path, path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(ConfigError::from(err));
        }

        let parent_dir = File::open(parent)?;
        parent_dir.sync_all()?;

        Ok(())
    }

    /// Reads and validates `PlatformConfig` from disk with a strict `<= 4096`-byte
    /// read ceiling and symlink/path-traversal protection.
    pub fn load_from_file(path: &Path) -> Result<Self, ConfigError> {
        validate_config_path(path)?;

        let meta = fs::symlink_metadata(path)?;
        if meta.file_type().is_symlink() {
            return Err(ConfigError::SymlinkNotAllowed);
        }
        if !meta.file_type().is_file() {
            return Err(ConfigError::NotARegularFile);
        }
        if meta.len() > MAX_CONFIG_FILE_BYTES as u64 {
            return Err(ConfigError::FileTooLarge);
        }

        let file = open_read_no_follow(path)?;
        if !file.metadata()?.is_file() {
            return Err(ConfigError::NotARegularFile);
        }
        let mut buf = Vec::with_capacity((meta.len() as usize).min(MAX_CONFIG_FILE_BYTES));
        file.take((MAX_CONFIG_FILE_BYTES as u64) + 1)
            .read_to_end(&mut buf)?;
        if buf.len() > MAX_CONFIG_FILE_BYTES {
            return Err(ConfigError::FileTooLarge);
        }

        Self::from_cbor_bytes(&buf)
    }
}

impl Default for PlatformConfig {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(unix)]
fn open_read_no_follow(path: &Path) -> Result<File, ConfigError> {
    use std::os::unix::fs::OpenOptionsExt;
    OpenOptions::new()
        .read(true)
        .custom_flags(crate::O_NOFOLLOW_FLAG | crate::O_NONBLOCK_FLAG)
        .open(path)
        .map_err(|err| {
            if crate::is_symlink_loop_error(&err) {
                ConfigError::SymlinkNotAllowed
            } else {
                ConfigError::from(err)
            }
        })
}

#[cfg(not(unix))]
fn open_read_no_follow(path: &Path) -> Result<File, ConfigError> {
    Ok(File::open(path)?)
}

/// Validates a configuration file path against traversal (`..`), NUL bytes,
/// missing filenames, and `ZERO-FLASH` / system device prefixes (`/dev`, `/sys`, `/proc`).
pub fn validate_config_path(path: &Path) -> Result<(), ConfigError> {
    if path.as_os_str().is_empty() {
        return Err(ConfigError::InvalidPath);
    }
    if path.as_os_str().as_encoded_bytes().contains(&0) {
        return Err(ConfigError::InvalidPath);
    }
    if path.file_name().is_none() {
        return Err(ConfigError::InvalidPath);
    }

    let mut is_root = false;
    let mut first_normal_checked = false;
    for comp in path.components() {
        match comp {
            Component::ParentDir => return Err(ConfigError::InvalidPath),
            Component::RootDir => {
                is_root = true;
            }
            Component::Normal(seg) => {
                if is_root && !first_normal_checked {
                    first_normal_checked = true;
                    if seg == "dev" || seg == "sys" || seg == "proc" {
                        return Err(ConfigError::ForbiddenPath);
                    }
                }
            }
            Component::CurDir | Component::Prefix(_) => {}
        }
    }

    validate_config_no_symlink_ancestors(path)?;
    Ok(())
}

fn is_allowed_system_symlink_ancestor(prefix: &Path) -> bool {
    matches!(
        prefix.to_str(),
        Some(
            "/bin"
                | "/etc"
                | "/home"
                | "/lib"
                | "/lib64"
                | "/run"
                | "/sbin"
                | "/tmp"
                | "/usr"
                | "/var"
                | "/var/lock"
                | "/var/run"
                | "/var/tmp"
        )
    )
}

fn is_forbidden_system_prefix(path: &Path) -> bool {
    path.starts_with("/dev") || path.starts_with("/sys") || path.starts_with("/proc")
}

fn validate_config_no_symlink_ancestors(path: &Path) -> Result<(), ConfigError> {
    let Some(parent) = path.parent() else {
        return Ok(());
    };
    let mut prefix = PathBuf::new();
    for comp in parent.components() {
        match comp {
            Component::RootDir | Component::Prefix(_) => prefix.push(comp.as_os_str()),
            Component::CurDir => continue,
            Component::ParentDir => return Err(ConfigError::InvalidPath),
            Component::Normal(seg) => {
                prefix.push(seg);
                match fs::symlink_metadata(&prefix) {
                    Ok(meta) => {
                        if meta.file_type().is_symlink() {
                            if !is_allowed_system_symlink_ancestor(&prefix) {
                                return Err(ConfigError::SymlinkNotAllowed);
                            }
                            let target = fs::canonicalize(&prefix)
                                .map_err(|_| ConfigError::SymlinkNotAllowed)?;
                            if is_forbidden_system_prefix(&target) {
                                return Err(ConfigError::ForbiddenPath);
                            }
                        }
                    }
                    Err(err) if err.kind() == ErrorKind::NotFound => return Ok(()),
                    Err(err) => return Err(ConfigError::from(err)),
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn make_temp_dir(tag: &str) -> Result<PathBuf, std::io::Error> {
        let pid = std::process::id();
        let seq = ATOMIC_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("sp16_model_cfg_{tag}_{pid}_{seq}"));
        fs::create_dir_all(&dir)?;
        Ok(dir)
    }

    #[test]
    fn default_config_cbor_roundtrip_and_backlight_steps() -> Result<(), String> {
        let cfg = PlatformConfig::default();
        assert_eq!(cfg.backlight_level, 5);
        assert_eq!(cfg.backlight_pwm(), 0xf8);
        assert_eq!(cfg.led_dimmer, 4);
        assert_eq!(cfg.buffer_frames, AlsaBufferFrames::F64);
        assert!(!cfg.analog_limiter);
        assert!(!cfg.midi_pass);
        assert_eq!(cfg.header_telemetry, HeaderTelemetryMode::Dsp);

        let bytes = cfg
            .to_cbor_bytes()
            .map_err(|err| format!("config encode failed: {err:?}"))?;
        let decoded = PlatformConfig::from_cbor_bytes(&bytes);
        assert_eq!(decoded, Ok(cfg));
        Ok(())
    }

    #[test]
    fn config_validation_rejects_out_of_range_and_malformed_cbor() -> Result<(), String> {
        let mut bad_bl = PlatformConfig {
            backlight_level: 0,
            ..PlatformConfig::default()
        };
        assert_eq!(
            bad_bl.to_cbor_bytes(),
            Err(ConfigError::InvalidBacklightLevel(0))
        );
        bad_bl.backlight_level = 6;
        assert_eq!(
            bad_bl.to_cbor_bytes(),
            Err(ConfigError::InvalidBacklightLevel(6))
        );

        let mut bad_dim = PlatformConfig {
            led_dimmer: 0,
            ..PlatformConfig::default()
        };
        assert_eq!(
            bad_dim.to_cbor_bytes(),
            Err(ConfigError::InvalidLedDimmer(0))
        );
        bad_dim.led_dimmer = 5;
        assert_eq!(
            bad_dim.to_cbor_bytes(),
            Err(ConfigError::InvalidLedDimmer(5))
        );

        // Trailing bytes after valid config CBOR must be rejected.
        let mut trailing = PlatformConfig::default()
            .to_cbor_bytes()
            .map_err(|err| format!("config encode failed: {err:?}"))?;
        trailing.push(0x00);
        assert_eq!(
            PlatformConfig::from_cbor_bytes(&trailing),
            Err(ConfigError::Cbor(CborError::TrailingBytes))
        );

        // Invalid buffer_frames (e.g. 96) must be rejected.
        let bad_buf_cbor = CborValue::Map(vec![
            (
                CborValue::Text("schema_version".to_owned()),
                CborValue::Unsigned(CONFIG_SCHEMA_VERSION),
            ),
            (
                CborValue::Text("backlight_level".to_owned()),
                CborValue::Unsigned(3),
            ),
            (
                CborValue::Text("led_dimmer".to_owned()),
                CborValue::Unsigned(2),
            ),
            (
                CborValue::Text("touch_calibration".to_owned()),
                CborValue::Array(vec![
                    CborValue::Float64(1.0),
                    CborValue::Float64(0.0),
                    CborValue::Float64(0.0),
                    CborValue::Float64(0.0),
                    CborValue::Float64(1.0),
                    CborValue::Float64(0.0),
                ]),
            ),
            (
                CborValue::Text("buffer_frames".to_owned()),
                CborValue::Unsigned(96),
            ),
            (
                CborValue::Text("analog_limiter".to_owned()),
                CborValue::Bool(false),
            ),
            (
                CborValue::Text("midi_pass".to_owned()),
                CborValue::Bool(false),
            ),
            (
                CborValue::Text("header_telemetry".to_owned()),
                CborValue::Text("cpu".to_owned()),
            ),
        ]);
        let bad_buf_bytes =
            encode_cbor(&bad_buf_cbor).map_err(|err| format!("encode_cbor failed: {err:?}"))?;
        assert_eq!(
            PlatformConfig::from_cbor_bytes(&bad_buf_bytes),
            Err(ConfigError::InvalidBufferFrames(96))
        );

        // Singular touch_calibration matrix (det = 0) must be rejected.
        let singular_cbor = CborValue::Map(vec![
            (
                CborValue::Text("schema_version".to_owned()),
                CborValue::Unsigned(CONFIG_SCHEMA_VERSION),
            ),
            (
                CborValue::Text("backlight_level".to_owned()),
                CborValue::Unsigned(3),
            ),
            (
                CborValue::Text("led_dimmer".to_owned()),
                CborValue::Unsigned(2),
            ),
            (
                CborValue::Text("touch_calibration".to_owned()),
                CborValue::Array(vec![
                    CborValue::Float64(1.0),
                    CborValue::Float64(2.0),
                    CborValue::Float64(0.0),
                    CborValue::Float64(2.0),
                    CborValue::Float64(4.0),
                    CborValue::Float64(0.0),
                ]),
            ),
            (
                CborValue::Text("buffer_frames".to_owned()),
                CborValue::Unsigned(128),
            ),
            (
                CborValue::Text("analog_limiter".to_owned()),
                CborValue::Bool(true),
            ),
            (
                CborValue::Text("midi_pass".to_owned()),
                CborValue::Bool(false),
            ),
            (
                CborValue::Text("header_telemetry".to_owned()),
                CborValue::Text("off".to_owned()),
            ),
        ]);
        let singular_bytes =
            encode_cbor(&singular_cbor).map_err(|err| format!("encode_cbor failed: {err:?}"))?;
        assert_eq!(
            PlatformConfig::from_cbor_bytes(&singular_bytes),
            Err(ConfigError::InvalidTouchCalibration(
                TouchCalError::SingularMatrix
            ))
        );
        Ok(())
    }

    #[test]
    fn save_atomic_and_load_from_file_enforce_path_and_size_guards() -> Result<(), String> {
        let dir = make_temp_dir("atomic").map_err(|err| format!("make_temp_dir: {err}"))?;
        let target = dir.join("sp16live.cbor");

        let custom = PlatformConfig {
            backlight_level: 3,
            led_dimmer: 2,
            touch_calibration: TouchCalibration::factory_default(),
            buffer_frames: AlsaBufferFrames::F128,
            analog_limiter: true,
            midi_pass: true,
            header_telemetry: HeaderTelemetryMode::Cpu,
        };

        assert_eq!(custom.save_atomic(&target), Ok(()));
        assert_eq!(PlatformConfig::load_from_file(&target), Ok(custom));

        // Verify no leftover `.tmp-*` files remain in parent directory.
        if let Ok(entries) = fs::read_dir(&dir) {
            let names: Vec<String> = entries
                .filter_map(Result::ok)
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect();
            assert_eq!(names, vec!["sp16live.cbor".to_owned()]);
        }

        // Oversized file (> 4096 bytes) must be rejected.
        let oversized = dir.join("oversized.cbor");
        assert!(fs::write(&oversized, vec![0x00u8; MAX_CONFIG_FILE_BYTES + 1]).is_ok());
        assert_eq!(
            PlatformConfig::load_from_file(&oversized),
            Err(ConfigError::FileTooLarge)
        );

        // Path traversal and forbidden device prefixes must be rejected.
        assert_eq!(
            custom.save_atomic(Path::new("../escape.cbor")),
            Err(ConfigError::InvalidPath)
        );
        assert_eq!(
            custom.save_atomic(Path::new("/tmp/bad\0name.cbor")),
            Err(ConfigError::InvalidPath)
        );
        assert_eq!(
            custom.save_atomic(Path::new("/dev/mtd0")),
            Err(ConfigError::ForbiddenPath)
        );
        assert_eq!(
            custom.save_atomic(Path::new("/dev/watchdog")), // safety-guard-literal
            Err(ConfigError::ForbiddenPath)
        );
        assert_eq!(
            custom.save_atomic(Path::new("/sys/class/backlight/backlight/brightness")), // safety-guard-literal
            Err(ConfigError::ForbiddenPath)
        );

        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn load_from_file_and_open_read_no_follow_reject_symlink_target() -> Result<(), String> {
        let dir = make_temp_dir("symlink_target").map_err(|err| format!("tmp: {err}"))?;
        let real = dir.join("real.cbor");
        PlatformConfig::default()
            .save_atomic(&real)
            .map_err(|err| format!("save: {err}"))?;
        let link = dir.join("link.cbor");
        std::os::unix::fs::symlink(&real, &link).map_err(|err| format!("symlink: {err}"))?;

        assert_eq!(
            PlatformConfig::load_from_file(&link),
            Err(ConfigError::SymlinkNotAllowed)
        );
        assert!(matches!(
            open_read_no_follow(&link),
            Err(ConfigError::SymlinkNotAllowed)
        ));
        assert!(matches!(
            open_read_no_follow(&dir.join("missing.cbor")),
            Err(ConfigError::Io(ErrorKind::NotFound))
        ));
        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn validate_config_path_rejects_symlink_ancestors() {
        let Ok(dir) = make_temp_dir("symlink_ancestor") else {
            return;
        };
        let real = dir.join("real");
        assert!(fs::create_dir_all(&real).is_ok());
        let link = dir.join("linkdir");
        assert!(std::os::unix::fs::symlink(&real, &link).is_ok());
        assert_eq!(
            validate_config_path(&link.join("sp16live.cbor")),
            Err(ConfigError::SymlinkNotAllowed)
        );
        let dev_link = dir.join("devlink");
        if std::os::unix::fs::symlink("/dev", &dev_link).is_ok() {
            assert!(matches!(
                validate_config_path(&dev_link.join("null")),
                Err(ConfigError::SymlinkNotAllowed) | Err(ConfigError::ForbiddenPath)
            ));
        }
        let _ = fs::remove_dir_all(&dir);
    }
}
