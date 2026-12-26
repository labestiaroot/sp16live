use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use sp16_core::{
    FocusContext, PadMode, RackId, RackLayer, RawTouchSample, ScreenId, TouchCalError,
    TouchCalibration, TrackId,
};
use sp16_model::config::MAX_UNKNOWN_CONFIG_FIELDS;
use sp16_model::{
    decode_cbor, decode_cbor_with_limits, encode_cbor, validate_config_path, AlsaBufferFrames,
    AppModel, CborError, CborLimits, CborValue, Command, ConfigError, ExitRequest,
    HeaderTelemetryMode, KnobParam, ModalSnapshot, PlatformConfig, ReversibleOp, TouchCalState,
    UndoError, UndoLog, UtilityTab, BACKLIGHT_PWM_STEPS, CONFIG_SCHEMA_VERSION,
    DEFAULT_BACKLIGHT_LEVEL, DEFAULT_BPM_X100, DEFAULT_HOME_KNOBS, DEFAULT_LED_DIMMER,
    DEFAULT_MAX_ARRAY_ENTRIES, DEFAULT_MAX_INPUT_BYTES, DEFAULT_MAX_MAP_ENTRIES, DEFAULT_SWING_PCT,
    DEFAULT_TRACK_GAIN_MILLI, KNOB_COUNT, MAX_BACKLIGHT_LEVEL, MAX_BPM_X100, MAX_CONFIG_FILE_BYTES,
    MAX_LED_DIMMER, MAX_SWING_PCT, MAX_TRACK_GAIN_MILLI, MAX_UNDO_GROUPS, MIN_BACKLIGHT_LEVEL,
    MIN_BPM_X100, MIN_LED_DIMMER, SWING_KNOB_COL, TOUCH_CAL_TARGETS,
};

static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

fn make_temp_dir(tag: &str) -> Result<PathBuf, std::io::Error> {
    let pid = std::process::id();
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("sp16_model_qa_{tag}_{pid}_{seq}"));
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn valid_config_map() -> Vec<(CborValue, CborValue)> {
    vec![
        (
            CborValue::Text("schema_version".to_owned()),
            CborValue::Unsigned(CONFIG_SCHEMA_VERSION),
        ),
        (
            CborValue::Text("backlight_level".to_owned()),
            CborValue::Unsigned(4),
        ),
        (
            CborValue::Text("led_dimmer".to_owned()),
            CborValue::Unsigned(3),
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
            CborValue::Text("dsp".to_owned()),
        ),
    ]
}

// ---------------------------------------------------------------------------
// 1. Canonical CBOR v2 Codec (`cbor.rs`)
// ---------------------------------------------------------------------------

#[test]
fn cbor_all_major_types_arg_widths_accessors_and_canonical_map_sort() -> Result<(), CborError> {
    // Verify CborLimits::clamped never weakens Threat Model §3.3 ceilings, yet allows tightening.
    let bloated = CborLimits {
        max_input_bytes: usize::MAX,
        max_depth: usize::MAX,
        max_map_entries: usize::MAX,
        max_array_entries: usize::MAX,
        max_total_values: usize::MAX,
    };
    assert_eq!(bloated.clamped(), CborLimits::default());

    let tight = CborLimits {
        max_input_bytes: 128,
        max_depth: 4,
        max_map_entries: 8,
        max_array_entries: 16,
        max_total_values: 32,
    };
    assert_eq!(tight.clamped(), tight);

    // Every CborError variant formats a non-empty Display string.
    let all_errs = [
        CborError::InputTooLarge,
        CborError::UnexpectedEof,
        CborError::TrailingBytes,
        CborError::IndefiniteLength,
        CborError::ForbiddenTag,
        CborError::InvalidAdditionalInfo(29),
        CborError::UnsupportedSimple(25),
        CborError::InvalidUtf8,
        CborError::MaxDepthExceeded,
        CborError::MaxMapEntriesExceeded,
        CborError::MaxArrayEntriesExceeded,
        CborError::MaxTotalValuesExceeded,
        CborError::DuplicateMapKey,
    ];
    for err in all_errs {
        assert!(!err.to_string().is_empty());
    }

    // Unsigned / Negative boundary widths (0, 23, 24, 255, 256, 65535, 65536, u32::MAX, u32::MAX+1, u64::MAX).
    let width_cases: [(u64, usize); 10] = [
        (0, 1),
        (23, 1),
        (24, 2),
        (255, 2),
        (256, 3),
        (u16::MAX as u64, 3),
        (u16::MAX as u64 + 1, 5),
        (u32::MAX as u64, 5),
        (u32::MAX as u64 + 1, 9),
        (u64::MAX, 9),
    ];
    for (val, expected_len) in width_cases {
        let enc_u = encode_cbor(&CborValue::Unsigned(val))?;
        assert_eq!(enc_u.len(), expected_len);
        assert_eq!(decode_cbor(&enc_u)?, CborValue::Unsigned(val));

        let enc_n = encode_cbor(&CborValue::Negative(val))?;
        assert_eq!(enc_n.len(), expected_len);
        assert_eq!(decode_cbor(&enc_n)?, CborValue::Negative(val));
    }

    // CborValue accessors (matching and non-matching variants).
    assert_eq!(CborValue::from_i64(0), CborValue::Unsigned(0));
    assert_eq!(
        CborValue::from_i64(i64::MAX),
        CborValue::Unsigned(i64::MAX as u64)
    );
    assert_eq!(CborValue::from_i64(-1), CborValue::Negative(0));
    assert_eq!(CborValue::from_i64(-2), CborValue::Negative(1));
    assert_eq!(
        CborValue::from_i64(i64::MIN),
        CborValue::Negative(i64::MAX as u64)
    );

    assert_eq!(CborValue::Unsigned(42).as_u64(), Some(42));
    assert_eq!(CborValue::Negative(0).as_u64(), None);
    assert_eq!(
        CborValue::Unsigned(i64::MAX as u64).as_i64(),
        Some(i64::MAX)
    );
    assert_eq!(CborValue::Unsigned(u64::MAX).as_i64(), None);
    assert_eq!(CborValue::Negative(0).as_i64(), Some(-1));
    assert_eq!(
        CborValue::Negative(i64::MAX as u64).as_i64(),
        Some(i64::MIN)
    );
    assert_eq!(CborValue::Negative(u64::MAX).as_i64(), None);
    assert_eq!(CborValue::Null.as_i64(), None);

    assert_eq!(CborValue::Bool(true).as_bool(), Some(true));
    assert_eq!(CborValue::Null.as_bool(), None);
    assert_eq!(CborValue::Float64(1.5).as_f64(), Some(1.5));
    assert_eq!(CborValue::Null.as_f64(), None);
    assert_eq!(CborValue::Bytes(vec![1, 2]).as_bytes(), Some(&[1u8, 2][..]));
    assert_eq!(CborValue::Null.as_bytes(), None);
    assert_eq!(CborValue::Text("hi".to_owned()).as_text(), Some("hi"));
    assert_eq!(CborValue::Null.as_text(), None);
    assert_eq!(CborValue::Array(vec![]).as_array(), Some(&[][..]));
    assert_eq!(CborValue::Null.as_array(), None);
    assert_eq!(CborValue::Map(vec![]).as_map(), Some(&[][..]));
    assert_eq!(CborValue::Null.as_map(), None);
    assert_eq!(CborValue::Null.map_get_text("x"), None);

    // Canonical RFC 8949 map sorting: two maps with different insertion order encode identically.
    let m1 = CborValue::Map(vec![
        (CborValue::Text("aa".to_owned()), CborValue::Unsigned(3)),
        (CborValue::Text("b".to_owned()), CborValue::Unsigned(2)),
        (CborValue::Text("a".to_owned()), CborValue::Unsigned(1)),
        (CborValue::Unsigned(100), CborValue::Bool(false)),
        (CborValue::Unsigned(1), CborValue::Null),
    ]);
    let m2 = CborValue::Map(vec![
        (CborValue::Unsigned(1), CborValue::Null),
        (CborValue::Text("a".to_owned()), CborValue::Unsigned(1)),
        (CborValue::Unsigned(100), CborValue::Bool(false)),
        (CborValue::Text("aa".to_owned()), CborValue::Unsigned(3)),
        (CborValue::Text("b".to_owned()), CborValue::Unsigned(2)),
    ]);
    let b1 = encode_cbor(&m1)?;
    let b2 = encode_cbor(&m2)?;
    assert_eq!(b1, b2);

    let decoded = decode_cbor_with_limits(&b1, CborLimits::default())?;
    assert_eq!(decoded.map_get_text("a"), Some(&CborValue::Unsigned(1)));
    assert_eq!(decoded.map_get_text("missing"), None);
    let map_entries = decoded.as_map();
    assert!(map_entries.is_some());
    if let Some(entries) = map_entries {
        assert_eq!(entries[0].0, CborValue::Unsigned(1));
        assert_eq!(entries[1].0, CborValue::Unsigned(100));
        assert_eq!(entries[2].0, CborValue::Text("a".to_owned()));
        assert_eq!(entries[3].0, CborValue::Text("b".to_owned()));
        assert_eq!(entries[4].0, CborValue::Text("aa".to_owned()));
    }

    Ok(())
}

#[test]
fn cbor_rejects_malformed_truncated_reserved_and_limit_violations() {
    // Truncated multi-byte arguments and payloads -> UnexpectedEof.
    for truncated in [
        &[][..],
        &[0x18][..],                      // u8 missing byte
        &[0x19, 0x01][..],                // u16 missing byte
        &[0x1a, 0x00, 0x01, 0x02][..],    // u32 missing byte
        &[0x1b, 0, 0, 0, 0, 0, 0, 1][..], // u64 missing byte
        &[0x42, 0xAA][..],                // bytes(2) with only 1 byte
        &[0x63, b'a', b'b'][..],          // text(3) with only 2 bytes
        &[0x82, 0x00][..],                // array(2) with only 1 item
        &[0xa2, 0x00, 0x01, 0x02][..],    // map(2) missing 2nd value
        &[0xfb, 0, 0, 0, 0, 0, 0, 0][..], // float64 missing 1 byte
    ] {
        assert_eq!(decode_cbor(truncated), Err(CborError::UnexpectedEof));
    }

    // Reserved additional info 28..=30 on major 0 and major 7.
    for info in 28..=30u8 {
        assert_eq!(
            decode_cbor(&[info]),
            Err(CborError::InvalidAdditionalInfo(info))
        );
        assert_eq!(
            decode_cbor(&[(7u8 << 5) | info]),
            Err(CborError::InvalidAdditionalInfo(info))
        );
    }

    // Unsupported simple values (0, 19, 23, 24, 25 float16, 26 float32).
    for info in [0u8, 19, 23, 24, 25, 26] {
        assert_eq!(
            decode_cbor(&[(7u8 << 5) | info]),
            Err(CborError::UnsupportedSimple(info))
        );
    }

    // Tag 6 rejected across tag values.
    assert_eq!(decode_cbor(&[0xc1, 0x00]), Err(CborError::ForbiddenTag));
    assert_eq!(
        decode_cbor(&[0xd8, 0x20, 0x60]),
        Err(CborError::ForbiddenTag)
    );

    // Indefinite lengths rejected across major types 2, 3, 4, 5, 7.
    for prefix in [0x5fu8, 0x7f, 0x9f, 0xbf, 0xff] {
        assert_eq!(decode_cbor(&[prefix]), Err(CborError::IndefiniteLength));
    }

    // Invalid UTF-8.
    assert_eq!(
        decode_cbor(&[0x62, 0xC3, 0x28]),
        Err(CborError::InvalidUtf8)
    );

    // Trailing bytes.
    assert_eq!(decode_cbor(&[0xf5, 0x00]), Err(CborError::TrailingBytes));

    // Duplicate map keys (encoded & decoded).
    assert_eq!(
        decode_cbor(&[0xa2, 0x61, b'k', 0x01, 0x61, b'k', 0x02]),
        Err(CborError::DuplicateMapKey)
    );

    // Map nesting depth cap in both encoder and decoder.
    let mut deep_map_bytes = Vec::new();
    for _ in 0..65 {
        deep_map_bytes.push(0xa1);
        deep_map_bytes.push(0x00);
    }
    deep_map_bytes.push(0x00);
    assert_eq!(
        decode_cbor(&deep_map_bytes),
        Err(CborError::MaxDepthExceeded)
    );

    let mut deep_val = CborValue::Unsigned(0);
    for _ in 0..65 {
        deep_val = CborValue::Array(vec![deep_val]);
    }
    assert_eq!(encode_cbor(&deep_val), Err(CborError::MaxDepthExceeded));

    let mut deep_map_val = CborValue::Unsigned(0);
    for _ in 0..65 {
        deep_map_val = CborValue::Map(vec![(CborValue::Unsigned(0), deep_map_val)]);
    }
    assert_eq!(encode_cbor(&deep_map_val), Err(CborError::MaxDepthExceeded));

    // Encoder array & map entry caps and 1 MiB output size cap.
    let too_many_items = CborValue::Array(vec![CborValue::Null; 16_385]);
    assert_eq!(
        encode_cbor(&too_many_items),
        Err(CborError::MaxArrayEntriesExceeded)
    );
    let too_many_entries = CborValue::Map(
        (0..4_097u64)
            .map(|i| (CborValue::Unsigned(i), CborValue::Null))
            .collect(),
    );
    assert_eq!(
        encode_cbor(&too_many_entries),
        Err(CborError::MaxMapEntriesExceeded)
    );
    let oversized_bytes = CborValue::Bytes(vec![0u8; 1024 * 1024 + 1]);
    assert_eq!(encode_cbor(&oversized_bytes), Err(CborError::InputTooLarge));
}

// ---------------------------------------------------------------------------
// 2. PlatformConfig & Atomic File Persistence (`config.rs`)
// ---------------------------------------------------------------------------

#[test]
fn platform_config_validates_every_field_boundary_and_cbor_errors() {
    // Enum helpers & UtilityTab labels.
    assert_eq!(HeaderTelemetryMode::Off.as_str(), "off");
    assert_eq!(HeaderTelemetryMode::Dsp.as_str(), "dsp");
    assert_eq!(HeaderTelemetryMode::Cpu.as_str(), "cpu");
    assert_eq!(
        HeaderTelemetryMode::from_token("off"),
        Some(HeaderTelemetryMode::Off)
    );
    assert_eq!(
        HeaderTelemetryMode::from_token("dsp"),
        Some(HeaderTelemetryMode::Dsp)
    );
    assert_eq!(
        HeaderTelemetryMode::from_token("cpu"),
        Some(HeaderTelemetryMode::Cpu)
    );
    assert_eq!(HeaderTelemetryMode::from_token("gpu"), None);

    assert_eq!(AlsaBufferFrames::F64.frames(), 64);
    assert_eq!(AlsaBufferFrames::F128.frames(), 128);
    assert_eq!(AlsaBufferFrames::F256.frames(), 256);
    assert_eq!(
        AlsaBufferFrames::from_frames(64),
        Some(AlsaBufferFrames::F64)
    );
    assert_eq!(
        AlsaBufferFrames::from_frames(128),
        Some(AlsaBufferFrames::F128)
    );
    assert_eq!(
        AlsaBufferFrames::from_frames(256),
        Some(AlsaBufferFrames::F256)
    );
    assert_eq!(AlsaBufferFrames::from_frames(32), None);
    assert_eq!(AlsaBufferFrames::from_frames(96), None);
    assert_eq!(AlsaBufferFrames::from_frames(512), None);

    assert_eq!(UtilityTab::ALL.len(), 7);
    for tab in UtilityTab::ALL {
        assert!(!tab.label().is_empty());
    }

    // Backlight PWM steps for 0 (clamped->1), 1..=5, 6 (clamped->5).
    for (lvl, expected_pwm) in [
        (0u8, BACKLIGHT_PWM_STEPS[0]),
        (1, 0x13),
        (2, 0x2c),
        (3, 0x5b),
        (4, 0x9e),
        (5, 0xf8),
        (6, BACKLIGHT_PWM_STEPS[4]),
    ] {
        let cfg = PlatformConfig {
            backlight_level: lvl,
            ..PlatformConfig::default()
        };
        assert_eq!(cfg.backlight_pwm(), expected_pwm);
    }

    // ConfigError Display coverage.
    let cfg_errs = [
        ConfigError::InvalidPath,
        ConfigError::ForbiddenPath,
        ConfigError::SymlinkNotAllowed,
        ConfigError::NotARegularFile,
        ConfigError::FileTooLarge,
        ConfigError::UnsupportedSchemaVersion(1),
        ConfigError::MissingField("schema_version"),
        ConfigError::InvalidFieldType("root"),
        ConfigError::InvalidBacklightLevel(0),
        ConfigError::InvalidLedDimmer(0),
        ConfigError::InvalidBufferFrames(96),
        ConfigError::InvalidHeaderTelemetry,
        ConfigError::InvalidTouchCalibration(TouchCalError::SingularMatrix),
        ConfigError::TooManyUnknownFields,
        ConfigError::Cbor(CborError::TrailingBytes),
        ConfigError::Io(ErrorKind::NotFound),
    ];
    for e in cfg_errs {
        assert!(!e.to_string().is_empty());
    }

    // Oversized CBOR slice rejected immediately.
    assert_eq!(
        PlatformConfig::from_cbor_bytes(&vec![0u8; MAX_CONFIG_FILE_BYTES + 1]),
        Err(ConfigError::FileTooLarge)
    );

    // Non-map root & non-text map key.
    if let Ok(arr_bytes) = encode_cbor(&CborValue::Array(vec![])) {
        assert_eq!(
            PlatformConfig::from_cbor_bytes(&arr_bytes),
            Err(ConfigError::InvalidFieldType("root"))
        );
    }
    if let Ok(int_key_bytes) = encode_cbor(&CborValue::Map(vec![(
        CborValue::Unsigned(1),
        CborValue::Null,
    )])) {
        assert_eq!(
            PlatformConfig::from_cbor_bytes(&int_key_bytes),
            Err(ConfigError::InvalidFieldType("map_key"))
        );
    }

    // Missing each required field one by one.
    let required_fields = [
        "schema_version",
        "backlight_level",
        "led_dimmer",
        "touch_calibration",
        "buffer_frames",
        "analog_limiter",
        "midi_pass",
        "header_telemetry",
    ];
    for missing in required_fields {
        let filtered: Vec<_> = valid_config_map()
            .into_iter()
            .filter(|(k, _)| k.as_text() != Some(missing))
            .collect();
        if let Ok(bytes) = encode_cbor(&CborValue::Map(filtered)) {
            assert_eq!(
                PlatformConfig::from_cbor_bytes(&bytes),
                Err(ConfigError::MissingField(missing))
            );
        }
    }

    // Helper to replace one field in a valid config map and assert expected error.
    let check_field_err = |field: &str, replacement: CborValue, expected: ConfigError| {
        let mut entries = valid_config_map();
        for (k, v) in &mut entries {
            if k.as_text() == Some(field) {
                *v = replacement.clone();
            }
        }
        let encoded = encode_cbor(&CborValue::Map(entries));
        assert!(encoded.is_ok());
        if let Ok(bytes) = encoded {
            assert_eq!(PlatformConfig::from_cbor_bytes(&bytes), Err(expected));
        }
    };

    check_field_err(
        "schema_version",
        CborValue::Unsigned(1),
        ConfigError::UnsupportedSchemaVersion(1),
    );
    check_field_err(
        "schema_version",
        CborValue::Text("2".to_owned()),
        ConfigError::InvalidFieldType("schema_version"),
    );
    check_field_err(
        "backlight_level",
        CborValue::Unsigned(0),
        ConfigError::InvalidBacklightLevel(0),
    );
    check_field_err(
        "backlight_level",
        CborValue::Unsigned(6),
        ConfigError::InvalidBacklightLevel(6),
    );
    check_field_err(
        "backlight_level",
        CborValue::Unsigned(300),
        ConfigError::InvalidBacklightLevel(u8::MAX),
    );
    check_field_err(
        "backlight_level",
        CborValue::Bool(true),
        ConfigError::InvalidFieldType("backlight_level"),
    );
    check_field_err(
        "led_dimmer",
        CborValue::Unsigned(0),
        ConfigError::InvalidLedDimmer(0),
    );
    check_field_err(
        "led_dimmer",
        CborValue::Unsigned(5),
        ConfigError::InvalidLedDimmer(5),
    );
    check_field_err(
        "led_dimmer",
        CborValue::Unsigned(500),
        ConfigError::InvalidLedDimmer(u8::MAX),
    );
    check_field_err(
        "led_dimmer",
        CborValue::Null,
        ConfigError::InvalidFieldType("led_dimmer"),
    );
    check_field_err(
        "touch_calibration",
        CborValue::Null,
        ConfigError::InvalidFieldType("touch_calibration"),
    );
    check_field_err(
        "touch_calibration",
        CborValue::Array(vec![CborValue::Float64(1.0); 5]),
        ConfigError::InvalidFieldType("touch_calibration"),
    );
    check_field_err(
        "touch_calibration",
        CborValue::Array(vec![CborValue::Unsigned(1); 6]),
        ConfigError::InvalidFieldType("touch_calibration"),
    );
    check_field_err(
        "touch_calibration",
        CborValue::Array(vec![
            CborValue::Float64(f64::NAN),
            CborValue::Float64(0.0),
            CborValue::Float64(0.0),
            CborValue::Float64(0.0),
            CborValue::Float64(1.0),
            CborValue::Float64(0.0),
        ]),
        ConfigError::InvalidTouchCalibration(TouchCalError::NonFiniteInput),
    );
    // f64 value > f32::MAX overflows to f32::INFINITY -> NonFiniteInput.
    check_field_err(
        "touch_calibration",
        CborValue::Array(vec![
            CborValue::Float64(1e300),
            CborValue::Float64(0.0),
            CborValue::Float64(0.0),
            CborValue::Float64(0.0),
            CborValue::Float64(1.0),
            CborValue::Float64(0.0),
        ]),
        ConfigError::InvalidTouchCalibration(TouchCalError::NonFiniteInput),
    );
    check_field_err(
        "buffer_frames",
        CborValue::Bool(false),
        ConfigError::InvalidFieldType("buffer_frames"),
    );
    check_field_err(
        "buffer_frames",
        CborValue::Unsigned(96),
        ConfigError::InvalidBufferFrames(96),
    );
    check_field_err(
        "analog_limiter",
        CborValue::Unsigned(1),
        ConfigError::InvalidFieldType("analog_limiter"),
    );
    check_field_err(
        "midi_pass",
        CborValue::Unsigned(0),
        ConfigError::InvalidFieldType("midi_pass"),
    );
    check_field_err(
        "header_telemetry",
        CborValue::Unsigned(0),
        ConfigError::InvalidFieldType("header_telemetry"),
    );
    check_field_err(
        "header_telemetry",
        CborValue::Text("invalid".to_owned()),
        ConfigError::InvalidHeaderTelemetry,
    );

    // Unknown fields: 64 allowed (forward compatibility), 65 rejected.
    let mut with_64 = valid_config_map();
    for i in 0..MAX_UNKNOWN_CONFIG_FIELDS {
        with_64.push((
            CborValue::Text(format!("u{i}")),
            CborValue::Unsigned(i as u64),
        ));
    }
    if let Ok(bytes) = encode_cbor(&CborValue::Map(with_64.clone())) {
        assert!(PlatformConfig::from_cbor_bytes(&bytes).is_ok());
    }
    with_64.push((CborValue::Text("u_extra".to_owned()), CborValue::Null));
    if let Ok(bytes) = encode_cbor(&CborValue::Map(with_64)) {
        assert_eq!(
            PlatformConfig::from_cbor_bytes(&bytes),
            Err(ConfigError::TooManyUnknownFields)
        );
    }
}

#[test]
fn platform_config_path_validation_and_atomic_file_roundtrip(
) -> Result<(), Box<dyn std::error::Error>> {
    // Path validation guards.
    assert_eq!(
        validate_config_path(Path::new("")),
        Err(ConfigError::InvalidPath)
    );
    assert_eq!(
        validate_config_path(Path::new("/")),
        Err(ConfigError::InvalidPath)
    );
    assert_eq!(
        validate_config_path(Path::new("../sp16live.cbor")),
        Err(ConfigError::InvalidPath)
    );
    assert_eq!(
        validate_config_path(Path::new("/tmp/a/../sp16live.cbor")),
        Err(ConfigError::InvalidPath)
    );
    assert_eq!(
        validate_config_path(Path::new("/tmp/bad\0.cbor")),
        Err(ConfigError::InvalidPath)
    );
    assert_eq!(
        validate_config_path(Path::new("/dev/mtd0")),
        Err(ConfigError::ForbiddenPath)
    );
    assert_eq!(
        validate_config_path(Path::new("/sys/class/backlight/backlight/brightness")), // safety-guard-literal
        Err(ConfigError::ForbiddenPath)
    );
    assert_eq!(
        validate_config_path(Path::new("/proc/self/mem")),
        Err(ConfigError::ForbiddenPath)
    );
    assert_eq!(
        validate_config_path(Path::new("config/sp16live.cbor")),
        Ok(())
    );
    assert_eq!(
        validate_config_path(Path::new("/tmp/sp16live.cbor")),
        Ok(())
    );

    let dir = make_temp_dir("roundtrip")?;
    let file_path = dir.join("sp16live.cbor");

    let cfg1 = PlatformConfig {
        backlight_level: 1,
        led_dimmer: 1,
        touch_calibration: TouchCalibration::factory_default(),
        buffer_frames: AlsaBufferFrames::F256,
        analog_limiter: true,
        midi_pass: false,
        header_telemetry: HeaderTelemetryMode::Off,
    };
    cfg1.save_atomic(&file_path)?;
    assert_eq!(PlatformConfig::load_from_file(&file_path)?, cfg1);

    // Overwrite existing file atomically and confirm new values & zero stray tmp files.
    let cfg2 = PlatformConfig {
        backlight_level: 5,
        led_dimmer: 4,
        touch_calibration: TouchCalibration::from_matrix([-0.8, 0.01, 750.0, 0.02, 0.5, 25.0])
            .unwrap_or_else(|_| TouchCalibration::factory_default()),
        buffer_frames: AlsaBufferFrames::F64,
        analog_limiter: false,
        midi_pass: true,
        header_telemetry: HeaderTelemetryMode::Cpu,
    };
    cfg2.save_atomic(&file_path)?;
    assert_eq!(PlatformConfig::load_from_file(&file_path)?, cfg2);

    let names: Vec<String> = fs::read_dir(&dir)?
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec!["sp16live.cbor".to_owned()]);

    // Directory target rejected as NotARegularFile on both save and load.
    assert_eq!(cfg2.save_atomic(&dir), Err(ConfigError::NotARegularFile));
    assert_eq!(
        PlatformConfig::load_from_file(&dir),
        Err(ConfigError::NotARegularFile)
    );

    // Symlink rejected as SymlinkNotAllowed on both save and load.
    #[cfg(unix)]
    {
        let link_path = dir.join("link.cbor");
        std::os::unix::fs::symlink(&file_path, &link_path)?;
        assert_eq!(
            cfg2.save_atomic(&link_path),
            Err(ConfigError::SymlinkNotAllowed)
        );
        assert_eq!(
            PlatformConfig::load_from_file(&link_path),
            Err(ConfigError::SymlinkNotAllowed)
        );
    }

    // Oversized file rejected as FileTooLarge.
    let big_path = dir.join("big.cbor");
    fs::write(&big_path, vec![0x00u8; MAX_CONFIG_FILE_BYTES + 1])?;
    assert_eq!(
        PlatformConfig::load_from_file(&big_path),
        Err(ConfigError::FileTooLarge)
    );

    // Non-existent file -> Io(NotFound).
    assert_eq!(
        PlatformConfig::load_from_file(&dir.join("missing.cbor")),
        Err(ConfigError::Io(ErrorKind::NotFound))
    );

    let _ = fs::remove_dir_all(&dir);
    Ok(())
}

// ---------------------------------------------------------------------------
// 3. UndoLog, TouchCalState, KnobParam, and AppModel (`lib.rs`)
// ---------------------------------------------------------------------------

#[test]
fn undo_log_transactions_errors_ordering_and_256_eviction() {
    let mut log = UndoLog::default();
    assert!(!log.has_active_tx());
    assert_eq!(log.undo_len(), 0);
    assert_eq!(log.redo_len(), 0);

    // Operations without active transaction fail cleanly.
    let op_a = ReversibleOp::BpmX100 {
        before: 12_000,
        after: 12_500,
    };
    let op_b = ReversibleOp::BpmX100 {
        before: 12_500,
        after: 13_000,
    };
    assert_eq!(log.record(op_a), Err(UndoError::NoActiveTransaction));
    assert_eq!(log.commit_tx(), Err(UndoError::NoActiveTransaction));
    assert_eq!(log.rollback_tx(), Err(UndoError::NoActiveTransaction));
    assert_eq!(log.undo(), None);
    assert_eq!(log.redo(), None);

    // Nested begin_tx fails with TransactionAlreadyOpen; undo/redo blocked while open.
    assert_eq!(log.begin_tx(1), Ok(1));
    assert!(log.has_active_tx());
    assert_eq!(log.begin_tx(2), Err(UndoError::TransactionAlreadyOpen));
    assert_eq!(log.undo(), None);
    assert_eq!(log.redo(), None);

    // Empty commit returns Ok(None) and pushes nothing.
    assert_eq!(log.commit_tx(), Ok(None));
    assert!(!log.has_active_tx());
    assert_eq!(log.undo_len(), 0);

    // Multi-op rollback returns ops in reverse order.
    assert_eq!(log.begin_tx(2), Ok(2));
    assert_eq!(log.record(op_a), Ok(()));
    assert_eq!(log.record(op_b), Ok(()));
    assert_eq!(log.rollback_tx(), Ok(vec![op_b, op_a]));
    assert!(!log.has_active_tx());
    assert_eq!(log.undo_len(), 0);

    // Commit multi-op tx -> undo reverses, redo replays forward.
    assert_eq!(log.begin_tx(3), Ok(3));
    assert_eq!(log.record(op_a), Ok(()));
    assert_eq!(log.record(op_b), Ok(()));
    assert_eq!(log.commit_tx(), Ok(Some(3)));
    assert_eq!(log.undo_len(), 1);
    assert_eq!(log.undo(), Some(vec![op_b, op_a]));
    assert_eq!(log.undo_len(), 0);
    assert_eq!(log.redo_len(), 1);
    assert_eq!(log.redo(), Some(vec![op_a, op_b]));
    assert_eq!(log.undo_len(), 1);
    assert_eq!(log.redo_len(), 0);

    // New commit clears redo stack.
    assert!(log.undo().is_some());
    assert_eq!(log.redo_len(), 1);
    assert!(log.begin_tx(4).is_ok());
    assert_eq!(log.record(op_a), Ok(()));
    assert!(log.commit_tx().is_ok());
    assert_eq!(log.redo_len(), 0);

    // with_capacity(0) clamps to capacity 1.
    let mut cap1 = UndoLog::with_capacity(0);
    assert!(cap1.begin_tx(1).is_ok());
    assert!(cap1.record(op_a).is_ok());
    assert!(cap1.commit_tx().is_ok());
    assert!(cap1.begin_tx(2).is_ok());
    assert!(cap1.record(op_b).is_ok());
    assert!(cap1.commit_tx().is_ok());
    assert_eq!(cap1.undo_len(), 1);
    assert_eq!(cap1.undo(), Some(vec![op_b]));

    // 256-group eviction boundary.
    let mut capped = UndoLog::new();
    for i in 0..(MAX_UNDO_GROUPS + 10) {
        assert!(capped.begin_tx(i as u16).is_ok());
        assert!(capped
            .record(ReversibleOp::BpmX100 {
                before: 12_000 + i as u16,
                after: 12_001 + i as u16,
            })
            .is_ok());
        assert!(capped.commit_tx().is_ok());
    }
    assert_eq!(capped.undo_len(), MAX_UNDO_GROUPS);
    // Undoing all 256 items leaves oldest 10 evicted (first remaining before = 12_010).
    let mut last_before = 0u16;
    let mut undone = 0usize;
    while let Some(ops) = capped.undo() {
        undone += 1;
        if let Some(ReversibleOp::BpmX100 { before, .. }) = ops.first() {
            last_before = *before;
        }
    }
    assert_eq!(undone, MAX_UNDO_GROUPS);
    assert_eq!(last_before, 12_010);
}

#[test]
fn knob_param_and_touch_cal_state_cover_all_branches() {
    let p = KnobParam::new("PAN", 0, -64, 64, "");
    assert_eq!(p.clamped_value(-100), -64);
    assert_eq!(p.clamped_value(-64), -64);
    assert_eq!(p.clamped_value(12), 12);
    assert_eq!(p.clamped_value(64), 64);
    assert_eq!(p.clamped_value(100), 64);

    assert_eq!(KnobParam::effective_delta(0, false), 0);
    assert_eq!(KnobParam::effective_delta(0, true), 0);
    assert_eq!(KnobParam::effective_delta(7, false), 7);
    assert_eq!(KnobParam::effective_delta(-7, false), -7);
    assert_eq!(KnobParam::effective_delta(1, true), 1);
    assert_eq!(KnobParam::effective_delta(9, true), 1);
    assert_eq!(KnobParam::effective_delta(10, true), 1);
    assert_eq!(KnobParam::effective_delta(25, true), 2);
    assert_eq!(KnobParam::effective_delta(-1, true), -1);
    assert_eq!(KnobParam::effective_delta(-9, true), -1);
    assert_eq!(KnobParam::effective_delta(-25, true), -2);

    // TouchCalState FSM
    let mut tc = TouchCalState::default();
    assert_eq!(tc.targets, TOUCH_CAL_TARGETS);
    assert!(tc.is_capturing());
    assert!(!tc.is_ready_to_save());
    assert_eq!(tc.current_target(), Some(TOUCH_CAL_TARGETS[0]));
    assert_eq!(tc.test_sample(RawTouchSample::new(500, 500)), None);

    // Singular 5-point capture fails & resets to step 0 with last_error set.
    for i in 0..4u16 {
        let res = tc.record_sample(RawTouchSample::new(100 + i * 100, 100 + i * 100));
        assert_eq!(res, Ok(None));
        assert_eq!(
            tc.current_target(),
            Some(TOUCH_CAL_TARGETS[(i + 1) as usize])
        );
    }
    assert_eq!(
        tc.record_sample(RawTouchSample::new(500, 500)),
        Err(TouchCalError::SingularMatrix)
    );
    assert_eq!(tc.step, 0);
    assert!(tc.is_capturing());
    assert!(!tc.is_ready_to_save());
    assert_eq!(tc.last_error, Some(TouchCalError::SingularMatrix));

    // Starting a new capture clears last_error on step 0.
    let valid = [
        RawTouchSample::new(920, 90),
        RawTouchSample::new(80, 90),
        RawTouchSample::new(80, 870),
        RawTouchSample::new(920, 870),
        RawTouchSample::new(500, 480),
    ];
    for (idx, s) in valid.iter().enumerate() {
        let res = tc.record_sample(*s);
        if idx == 0 {
            assert_eq!(tc.last_error, None);
        }
        if idx < 4 {
            assert_eq!(res, Ok(None));
        } else {
            assert!(matches!(res, Ok(Some(_))));
        }
    }
    assert!(!tc.is_capturing());
    assert!(tc.is_ready_to_save());
    assert_eq!(tc.current_target(), None);
    // 6th sample returns existing candidate without error.
    assert_eq!(
        tc.record_sample(RawTouchSample::new(100, 100)),
        Ok(tc.candidate)
    );
    // Live test_sample maps through candidate.
    let pt = tc.test_sample(RawTouchSample::new(500, 480));
    assert!(pt.is_some());
    assert_eq!(tc.test_point, pt);
}

#[test]
fn app_model_dispatches_all_commands_modals_knobs_and_navigation() {
    // with_config clamps out-of-range backlight and led_dimmer on both ends.
    let clamped_hi = AppModel::with_config(PlatformConfig {
        backlight_level: 99,
        led_dimmer: 0,
        ..PlatformConfig::default()
    });
    assert_eq!(clamped_hi.config().backlight_level, MAX_BACKLIGHT_LEVEL);
    assert_eq!(clamped_hi.config().led_dimmer, MIN_LED_DIMMER);

    let clamped_lo = AppModel::with_config(PlatformConfig {
        backlight_level: 0,
        led_dimmer: 99,
        ..PlatformConfig::default()
    });
    assert_eq!(clamped_lo.config().backlight_level, MIN_BACKLIGHT_LEVEL);
    assert_eq!(clamped_lo.config().led_dimmer, MAX_LED_DIMMER);

    let mut model = AppModel::default();
    assert_eq!(model.config().backlight_level, DEFAULT_BACKLIGHT_LEVEL);
    assert_eq!(model.config().led_dimmer, DEFAULT_LED_DIMMER);
    assert_eq!(model.bpm_x100(), DEFAULT_BPM_X100);
    assert_eq!(model.swing_pct(), DEFAULT_SWING_PCT);
    assert!(!model.is_playing());
    assert!(!model.shift_held());
    assert_eq!(model.toast(), None);
    assert_eq!(model.snapshot().active_modal(), None);

    // Focus commands + idempotent no-op checks + undo/redo.
    let r5 = RackId::from_const(5);
    let t9 = TrackId::from_const(9);
    model.dispatch(Command::SelectRack(r5));
    assert_eq!(model.focus().focused_rack, r5);
    let rev_before = model.snapshot().revision;
    model.dispatch(Command::SelectRack(r5)); // no-op
    assert_eq!(model.snapshot().revision, rev_before);

    model.dispatch(Command::SelectTrack(t9));
    assert_eq!(model.focus().selected_track, t9);
    model.dispatch(Command::SetPadMode(PadMode::Slice));
    assert_eq!(model.focus().pad_mode, PadMode::Slice);
    model.dispatch(Command::SetRackLayer(RackLayer::Synth));
    assert_eq!(model.focus().rack_layer, RackLayer::Synth);

    let custom_focus = FocusContext {
        focused_rack: RackId::from_const(2),
        selected_track: TrackId::from_const(4),
        pad_mode: PadMode::Chromatic,
        rack_layer: RackLayer::Fx,
        pads_captured: true,
        pads_silent: true,
        epoch: 42,
        ..FocusContext::default()
    };
    model.dispatch(Command::SetFocus(custom_focus));
    assert_eq!(*model.focus(), custom_focus);
    model.dispatch(Command::Undo);
    assert_eq!(model.focus().focused_rack, r5);
    model.dispatch(Command::Redo);
    assert_eq!(*model.focus(), custom_focus);

    // Track gain clamping & mute + BPM clamping + Transport Play/Stop.
    model.dispatch(Command::SetTrackGainMilli {
        rack: RackId::from_const(2),
        track: TrackId::from_const(4),
        gain_milli: 9_999,
    });
    assert_eq!(
        model.track_gain_milli(RackId::from_const(2), TrackId::from_const(4)),
        MAX_TRACK_GAIN_MILLI
    );
    assert_eq!(
        model.snapshot().selected_track_gain_milli,
        MAX_TRACK_GAIN_MILLI
    );
    model.dispatch(Command::Undo);
    assert_eq!(
        model.track_gain_milli(RackId::from_const(2), TrackId::from_const(4)),
        DEFAULT_TRACK_GAIN_MILLI
    );

    model.dispatch(Command::SetTrackMute {
        rack: RackId::from_const(2),
        track: TrackId::from_const(4),
        muted: true,
    });
    assert!(model.track_muted(RackId::from_const(2), TrackId::from_const(4)));
    assert!(model.snapshot().selected_track_muted);

    model.dispatch(Command::SetBpmX100(100));
    assert_eq!(model.bpm_x100(), MIN_BPM_X100);
    model.dispatch(Command::SetBpmX100(60_000));
    assert_eq!(model.bpm_x100(), MAX_BPM_X100);

    model.dispatch(Command::TogglePlay);
    assert!(model.is_playing());
    model.dispatch(Command::Stop);
    assert!(!model.is_playing());

    // Platform utility settings & shift_held.
    model.dispatch(Command::SetBufferFrames(AlsaBufferFrames::F256));
    assert_eq!(model.config().buffer_frames, AlsaBufferFrames::F256);
    model.dispatch(Command::SetAnalogLimiter(true));
    assert!(model.config().analog_limiter);
    model.dispatch(Command::SetMidiPass(true));
    assert!(model.config().midi_pass);
    model.dispatch(Command::SetShiftHeld(true));
    assert!(model.shift_held());
    model.dispatch(Command::SetUtilityTab(UtilityTab::Display));
    assert_eq!(model.utility_tab(), UtilityTab::Display);

    // Knob out-of-range col is ignored; coarse/fine/reset + undo/redo; SWING col 5 sync.
    let rev_k = model.snapshot().revision;
    model.dispatch(Command::AdjustKnob {
        col: KNOB_COUNT as u8,
        delta: 10,
        fine: false,
    });
    model.dispatch(Command::ResetKnobToDefault(KNOB_COUNT as u8));
    model.dispatch(Command::ResetKnobToDefault(0)); // already at default
    assert_eq!(model.snapshot().revision, rev_k);

    model.dispatch(Command::AdjustKnob {
        col: SWING_KNOB_COL as u8,
        delta: 30,
        fine: false,
    });
    assert_eq!(model.swing_pct(), MAX_SWING_PCT);
    model.dispatch(Command::ResetKnobToDefault(SWING_KNOB_COL as u8));
    assert_eq!(model.swing_pct(), DEFAULT_SWING_PCT);
    model.dispatch(Command::Undo);
    assert_eq!(model.swing_pct(), MAX_SWING_PCT);
    model.dispatch(Command::Redo);
    assert_eq!(model.swing_pct(), DEFAULT_SWING_PCT);

    // TouchCal abort via explicit Command::AbortTouchCal preserves previous calibration.
    let prior_cal = model.config().touch_calibration;
    model.dispatch(Command::StartTouchCal);
    assert_eq!(model.active_screen(), ScreenId::TouchCal);
    model.dispatch(Command::AbortTouchCal);
    assert_eq!(model.active_screen(), ScreenId::Utility);
    assert_eq!(model.utility_tab(), UtilityTab::TouchCal);
    assert_eq!(model.config().touch_calibration, prior_cal);

    // Toast vs PowerSheet modal priority & ClearToast.
    model.dispatch(Command::ResetTouchCalDefault);
    assert!(model.toast().is_some());
    assert!(matches!(
        model.snapshot().active_modal(),
        Some(ModalSnapshot::Toast(_))
    ));
    model.dispatch(Command::OpenPowerSheet);
    assert_eq!(
        model.snapshot().active_modal(),
        Some(ModalSnapshot::PowerSheet)
    );
    assert!(model.power_sheet().visible);
    model.dispatch(Command::ClosePowerSheet);
    assert!(!model.power_sheet().visible);
    model.dispatch(Command::ClearToast);
    assert_eq!(model.toast(), None);
    assert_eq!(model.snapshot().active_modal(), None);

    // Exit requests.
    model.dispatch(Command::RequestReturnToBootmenu);
    assert_eq!(
        model.power_sheet().pending_exit,
        Some(ExitRequest::ReturnToBootmenu)
    );
    model.dispatch(Command::RequestSafePowerOff);
    assert_eq!(
        model.power_sheet().pending_exit,
        Some(ExitRequest::SafePowerOff)
    );

    // NavigateBack precedence & empty rollback.
    model.dispatch(Command::SetScreen(ScreenId::Home));
    model.dispatch(Command::ToggleRackLayerView);
    assert!(model.rack_layer_view());
    model.dispatch(Command::NavigateBack);
    assert!(!model.rack_layer_view());

    model.dispatch(Command::SetScreen(ScreenId::Sequencer));
    model.dispatch(Command::SetScreen(ScreenId::Mixer));
    assert_eq!(model.active_screen(), ScreenId::Mixer);
    assert_eq!(model.previous_screen(), ScreenId::Sequencer);
    model.dispatch(Command::NavigateBack);
    assert_eq!(model.active_screen(), ScreenId::Sequencer);
    model.dispatch(Command::NavigateBack);
    assert_eq!(model.active_screen(), ScreenId::Home);

    // Empty transaction rollback leaves revision untouched.
    let rev_before_rb = model.snapshot().revision;
    assert!(model.begin_tx(99).is_ok());
    assert_eq!(model.rollback_tx(), Ok(()));
    assert_eq!(model.snapshot().revision, rev_before_rb);
}

#[test]
fn cbor_mutation_killers_exact_ceilings_and_map_key_depth() -> Result<(), CborError> {
    // Kills `1024 * 1024` -> `1024 + 1024` in DEFAULT_MAX_INPUT_BYTES.
    assert_eq!(DEFAULT_MAX_INPUT_BYTES, 1_048_576);
    let big_4k = encode_cbor(&CborValue::Bytes(vec![0xAB; 4096]))?;
    assert_eq!(
        decode_cbor(&big_4k)?.as_bytes().map(<[u8]>::len),
        Some(4096)
    );

    // Kills `>` -> `>=` in encode_cbor (exact 1 MiB encoded output must succeed).
    // Header for Bytes(1_048_571) is 5 bytes (0x5a + 4-byte BE length) -> total 1_048_576 bytes.
    let exact_1mib_bytes = CborValue::Bytes(vec![0u8; DEFAULT_MAX_INPUT_BYTES - 5]);
    let enc_1mib = encode_cbor(&exact_1mib_bytes)?;
    assert_eq!(enc_1mib.len(), DEFAULT_MAX_INPUT_BYTES);

    // Kills `>` -> `>=` in encode_value_into for exact DEFAULT_MAX_ARRAY_ENTRIES (16384) and DEFAULT_MAX_MAP_ENTRIES (4096).
    let exact_arr = CborValue::Array(vec![CborValue::Null; DEFAULT_MAX_ARRAY_ENTRIES]);
    assert!(encode_cbor(&exact_arr).is_ok());
    let exact_map = CborValue::Map(
        (0..DEFAULT_MAX_MAP_ENTRIES as u64)
            .map(|i| (CborValue::Unsigned(i), CborValue::Null))
            .collect(),
    );
    assert!(encode_cbor(&exact_map).is_ok());

    // Kills `+` -> `*` on map key encoding depth (`depth + 1` at depth 0):
    // Map at depth 0 with a key nested 64 arrays deep reaches depth 65 -> MaxDepthExceeded.
    let mut key_64 = CborValue::Unsigned(0);
    for _ in 0..64 {
        key_64 = CborValue::Array(vec![key_64]);
    }
    let map_deep_key = CborValue::Map(vec![(key_64, CborValue::Null)]);
    assert_eq!(encode_cbor(&map_deep_key), Err(CborError::MaxDepthExceeded));

    // Kills `>` -> `>=` in decode_cbor_with_limits for max_input_bytes, max_array_entries, max_map_entries.
    let lim_exact_bytes = CborLimits {
        max_input_bytes: 2,
        ..CborLimits::default()
    };
    assert_eq!(
        decode_cbor_with_limits(&[0x18, 0x20], lim_exact_bytes)?,
        CborValue::Unsigned(32)
    );
    let lim_exact_arr = CborLimits {
        max_array_entries: 2,
        ..CborLimits::default()
    };
    assert_eq!(
        decode_cbor_with_limits(&[0x82, 0x00, 0x01], lim_exact_arr)?,
        CborValue::Array(vec![CborValue::Unsigned(0), CborValue::Unsigned(1)])
    );
    let lim_exact_map = CborLimits {
        max_map_entries: 2,
        ..CborLimits::default()
    };
    assert!(decode_cbor_with_limits(&[0xa2, 0x00, 0x00, 0x01, 0x01], lim_exact_map).is_ok());

    // Kills `/` -> `*` in `count > self.remaining() / 2`:
    // map(2) with 2 bytes remaining where first byte is ForbiddenTag (0xc0):
    // with `/ 2`, fails fast with UnexpectedEof before parsing 0xc0; with `* 2`, returns ForbiddenTag!
    assert_eq!(
        decode_cbor(&[0xa2, 0xc0, 0x00]),
        Err(CborError::UnexpectedEof)
    );

    // Kills `+` -> `*` on map key decoding depth (`depth + 1` at depth 0):
    // max_depth = 2: map(1) at depth 0 -> key = array(1) at depth 1 -> array(1) at depth 2 -> MaxDepthExceeded.
    let lim_depth_2 = CborLimits {
        max_depth: 2,
        ..CborLimits::default()
    };
    assert_eq!(
        decode_cbor_with_limits(&[0xa1, 0x81, 0x81, 0x00, 0x00], lim_depth_2),
        Err(CborError::MaxDepthExceeded)
    );

    Ok(())
}

#[test]
fn config_mutation_killers_exact_labels_4096_boundary_and_relative_dev_path(
) -> Result<(), Box<dyn std::error::Error>> {
    // Kills UtilityTab::label -> "xyzzy".
    assert_eq!(UtilityTab::Audio.label(), "AUDIO");
    assert_eq!(UtilityTab::Display.label(), "DISPLAY");
    assert_eq!(UtilityTab::TouchCal.label(), "TOUCH CAL");
    assert_eq!(UtilityTab::MidiSync.label(), "MIDI & SYNC");
    assert_eq!(UtilityTab::StorageUsb.label(), "STORAGE & USB");
    assert_eq!(UtilityTab::PluginsClap.label(), "PLUGINS (CLAP)");
    assert_eq!(UtilityTab::SystemPower.label(), "SYSTEM & POWER");

    // Kills `&&` -> `||` in validate_config_path (`is_root && !first_normal_checked`):
    // Relative paths starting with `dev/` or `sys/` or `proc/` are NOT rooted device paths.
    assert_eq!(validate_config_path(Path::new("dev/config.cbor")), Ok(()));
    assert_eq!(validate_config_path(Path::new("sys/config.cbor")), Ok(()));
    assert_eq!(validate_config_path(Path::new("proc/config.cbor")), Ok(()));
    assert_eq!(
        validate_config_path(Path::new("/tmp/dev/config.cbor")),
        Ok(())
    );

    // Build a valid PlatformConfig CBOR payload of EXACTLY MAX_CONFIG_FILE_BYTES (4096) bytes
    // to kill `>` -> `>=` in from_cbor_bytes & load_from_file and `+` -> `-` in take(4096 + 1).
    let mut base_entries = valid_config_map();
    base_entries.push((CborValue::Text("pad".to_owned()), CborValue::Bytes(vec![])));
    let base_len = encode_cbor(&CborValue::Map(base_entries.clone()))?.len();
    // Adding >255 bytes switches the bytes header from 1 byte (0x40) to 3 bytes (0x59 + u16), adding +2 header bytes.
    let pad_len = MAX_CONFIG_FILE_BYTES - base_len - 2;
    if let Some((_, val)) = base_entries.last_mut() {
        *val = CborValue::Bytes(vec![0x55u8; pad_len]);
    }
    let exact_4096 = encode_cbor(&CborValue::Map(base_entries))?;
    assert_eq!(exact_4096.len(), MAX_CONFIG_FILE_BYTES);

    let parsed = PlatformConfig::from_cbor_bytes(&exact_4096)?;
    assert_eq!(parsed.backlight_level, 4);

    let dir = make_temp_dir("exact_4096")?;
    let exact_path = dir.join("exact4096.cbor");
    fs::write(&exact_path, &exact_4096)?;
    assert_eq!(PlatformConfig::load_from_file(&exact_path)?, parsed);

    let _ = fs::remove_dir_all(&dir);
    Ok(())
}

#[test]
fn app_model_mutation_killers_pan_min_undo_redo_and_navigation_edges() {
    // Kills delete `-` on DEFAULT_HOME_KNOBS[1] ("PAN" min = -64).
    assert_eq!(DEFAULT_HOME_KNOBS[1].name, "PAN");
    assert_eq!(DEFAULT_HOME_KNOBS[1].min, -64);
    assert_eq!(DEFAULT_HOME_KNOBS[1].max, 64);

    let mut model = AppModel::new();
    model.dispatch(Command::AdjustKnob {
        col: 1,
        delta: -30,
        fine: false,
    });
    assert_eq!(model.knobs()[1].value, -30);

    // Kills `&&` -> `||` in TouchCalState::is_ready_to_save.
    let mut half_cal = TouchCalState::new();
    half_cal.step = 5;
    half_cal.candidate = None;
    assert!(!half_cal.is_ready_to_save());
    half_cal.step = 4;
    half_cal.candidate = Some(TouchCalibration::factory_default());
    assert!(!half_cal.is_ready_to_save());

    // Kills `>=` -> `<` in UndoLog::redo (`if self.past.len() >= self.max_groups`).
    let mut log = UndoLog::with_capacity(2);
    let op1 = ReversibleOp::BpmX100 {
        before: 12_000,
        after: 12_100,
    };
    let op2 = ReversibleOp::BpmX100 {
        before: 12_100,
        after: 12_200,
    };
    assert!(log.begin_tx(1).is_ok());
    assert!(log.record(op1).is_ok());
    assert!(log.commit_tx().is_ok());
    assert!(log.begin_tx(2).is_ok());
    assert!(log.record(op2).is_ok());
    assert!(log.commit_tx().is_ok());
    assert_eq!(log.undo_len(), 2);
    assert!(log.undo().is_some());
    assert_eq!(log.undo_len(), 1);
    assert!(log.redo().is_some());
    assert_eq!(log.undo_len(), 2);

    // Kills `!=` -> `==` in StartTouchCal (`if self.active_screen != ScreenId::TouchCal`).
    model.dispatch(Command::SetScreen(ScreenId::Mixer));
    model.dispatch(Command::StartTouchCal);
    assert_eq!(model.active_screen(), ScreenId::TouchCal);
    assert_eq!(model.previous_screen(), ScreenId::Mixer);
    // Calling StartTouchCal again while already on TouchCal must keep previous_screen == Mixer.
    model.dispatch(Command::StartTouchCal);
    assert_eq!(model.previous_screen(), ScreenId::Mixer);

    // Kills `||` -> `&&` in abort_touch_cal and ResetTouchCalDefault:
    // Move to Home while touch_cal is still Some -> AbortTouchCal / ResetTouchCalDefault must still clean up & return to Utility.
    model.dispatch(Command::SetScreen(ScreenId::Home));
    assert!(model.touch_cal().is_some());
    assert_eq!(model.active_screen(), ScreenId::Home);
    model.dispatch(Command::AbortTouchCal);
    assert!(model.touch_cal().is_none());
    assert_eq!(model.active_screen(), ScreenId::Utility);

    // AbortTouchCal when on Home with touch_cal == None is a no-op (kills `==` -> `!=`).
    model.dispatch(Command::SetScreen(ScreenId::Home));
    let rev_noop = model.snapshot().revision;
    model.dispatch(Command::AbortTouchCal);
    assert_eq!(model.active_screen(), ScreenId::Home);
    assert_eq!(model.snapshot().revision, rev_noop);

    // ResetTouchCalDefault when on Home with touch_cal == None stays on Home (kills `==` -> `!=`).
    model.dispatch(Command::ResetTouchCalDefault);
    assert_eq!(model.active_screen(), ScreenId::Home);

    // ResetTouchCalDefault when touch_cal is Some on Home clears touch_cal & returns to Utility (kills `||` -> `&&`).
    model.dispatch(Command::StartTouchCal);
    model.dispatch(Command::SetScreen(ScreenId::Home));
    assert!(model.touch_cal().is_some());
    model.dispatch(Command::ResetTouchCalDefault);
    assert!(model.touch_cal().is_none());
    assert_eq!(model.active_screen(), ScreenId::Utility);

    // Kills `||` -> `&&` in navigate_back (`active_screen == TouchCal || touch_cal.is_some()`).
    model.dispatch(Command::StartTouchCal);
    model.dispatch(Command::SetScreen(ScreenId::Home));
    assert!(model.touch_cal().is_some());
    model.dispatch(Command::NavigateBack);
    assert!(model.touch_cal().is_none());
    assert_eq!(model.active_screen(), ScreenId::Utility);

    // Kills `&&` -> `||` in navigate_back (`active_screen == Home && rack_layer_view`):
    // On Mixer with rack_layer_view == true, NavigateBack must leave Mixer (to Home), NOT clear rack_layer_view on Mixer!
    model.dispatch(Command::SetScreen(ScreenId::Home));
    model.dispatch(Command::ToggleRackLayerView);
    assert!(model.rack_layer_view());
    model.dispatch(Command::SetScreen(ScreenId::Mixer));
    model.dispatch(Command::NavigateBack);
    assert_eq!(model.active_screen(), ScreenId::Home);
    assert!(model.rack_layer_view());

    // Kills `==` -> `!=` in apply_op_before (`if before == ScreenId::Home`) AND `&&` -> `||` in navigate_back:
    let mut nav = AppModel::new();
    nav.dispatch(Command::SetScreen(ScreenId::Mixer));
    nav.dispatch(Command::SetScreen(ScreenId::Sequencer));
    assert_eq!(nav.previous_screen(), ScreenId::Mixer);
    // First Undo restores Mixer; previous_screen stays Mixer (NOT reset to Home!).
    nav.dispatch(Command::Undo);
    assert_eq!(nav.active_screen(), ScreenId::Mixer);
    assert_eq!(nav.previous_screen(), ScreenId::Mixer);
    // Now active_screen == previous_screen == Mixer -> NavigateBack must fall back to Home!
    nav.dispatch(Command::NavigateBack);
    assert_eq!(nav.active_screen(), ScreenId::Home);

    // Second Undo from fresh path restores Home and resets previous_screen to Home.
    let mut nav2 = AppModel::new();
    nav2.dispatch(Command::SetScreen(ScreenId::Mixer));
    nav2.dispatch(Command::SetScreen(ScreenId::Sequencer));
    nav2.dispatch(Command::Undo);
    assert_eq!(nav2.previous_screen(), ScreenId::Mixer);
    nav2.dispatch(Command::Undo);
    assert_eq!(nav2.active_screen(), ScreenId::Home);
    assert_eq!(nav2.previous_screen(), ScreenId::Home);
}
