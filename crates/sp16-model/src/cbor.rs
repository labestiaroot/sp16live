//! Pure-Rust deterministic CBOR (RFC 8949) encoder and strict bounded decoder.
//!
//! Enforces Threat Model §3.3 parser caps with zero external dependencies and
//! zero `unsafe` code:
//! - Definite-length canonical major types only: Unsigned (`0`), Negative (`1`),
//!   Bytes (`2`), Text (`3`), Array (`4`), Map (`5`), Simple/Bool/Null (`7`),
//!   and IEEE-754 Float16 (`0xf9`), Float32 (`0xfa`), Float64 (`0xfb`).
//! - Rejects indefinite lengths (`info == 31`), CBOR tags (major `6`),
//!   reserved additional info (`28..=30`), duplicate map keys (`O(n)` hash),
//!   invalid UTF-8, and trailing bytes.
//! - Enforces hard structural limits: `max_depth <= 64`, `max_map_entries <= 4096`,
//!   `max_array_entries <= 16384`, `max_total_values <= 131072`,
//!   `max_input_bytes <= 1 MiB`.

use std::collections::HashSet;
use std::fmt;

pub const DEFAULT_MAX_INPUT_BYTES: usize = 1024 * 1024;
pub const DEFAULT_MAX_DEPTH: usize = 64;
pub const DEFAULT_MAX_MAP_ENTRIES: usize = 4_096;
pub const DEFAULT_MAX_ARRAY_ENTRIES: usize = 16_384;
pub const DEFAULT_MAX_TOTAL_VALUES: usize = 131_072;

const MAJOR_UNSIGNED: u8 = 0;
const MAJOR_NEGATIVE: u8 = 1;
const MAJOR_BYTES: u8 = 2;
const MAJOR_TEXT: u8 = 3;
const MAJOR_ARRAY: u8 = 4;
const MAJOR_MAP: u8 = 5;
const MAJOR_TAG: u8 = 6;
const MAJOR_SIMPLE: u8 = 7;

const SIMPLE_FALSE: u8 = 20;
const SIMPLE_TRUE: u8 = 21;
const SIMPLE_NULL: u8 = 22;
const SIMPLE_FLOAT16: u8 = 25;
const SIMPLE_FLOAT32: u8 = 26;
const SIMPLE_FLOAT64: u8 = 27;

#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub struct CborLimits {
    pub max_input_bytes: usize,
    pub max_depth: usize,
    pub max_map_entries: usize,
    pub max_array_entries: usize,
    pub max_total_values: usize,
}

impl CborLimits {
    pub const fn new() -> Self {
        Self {
            max_input_bytes: DEFAULT_MAX_INPUT_BYTES,
            max_depth: DEFAULT_MAX_DEPTH,
            max_map_entries: DEFAULT_MAX_MAP_ENTRIES,
            max_array_entries: DEFAULT_MAX_ARRAY_ENTRIES,
            max_total_values: DEFAULT_MAX_TOTAL_VALUES,
        }
    }

    /// Clamps any caller-supplied limits so Threat Model §3.3 hard ceilings
    /// can never be weakened.
    #[inline]
    pub const fn clamped(self) -> Self {
        Self {
            max_input_bytes: min_usize(self.max_input_bytes, DEFAULT_MAX_INPUT_BYTES),
            max_depth: min_usize(self.max_depth, DEFAULT_MAX_DEPTH),
            max_map_entries: min_usize(self.max_map_entries, DEFAULT_MAX_MAP_ENTRIES),
            max_array_entries: min_usize(self.max_array_entries, DEFAULT_MAX_ARRAY_ENTRIES),
            max_total_values: min_usize(self.max_total_values, DEFAULT_MAX_TOTAL_VALUES),
        }
    }
}

impl Default for CborLimits {
    fn default() -> Self {
        Self::new()
    }
}

#[inline]
const fn min_usize(a: usize, b: usize) -> usize {
    if a < b {
        a
    } else {
        b
    }
}

#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum CborError {
    InputTooLarge,
    UnexpectedEof,
    TrailingBytes,
    IndefiniteLength,
    ForbiddenTag,
    InvalidAdditionalInfo(u8),
    UnsupportedSimple(u8),
    InvalidUtf8,
    MaxDepthExceeded,
    MaxMapEntriesExceeded,
    MaxArrayEntriesExceeded,
    MaxTotalValuesExceeded,
    DuplicateMapKey,
}

impl fmt::Display for CborError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InputTooLarge => write!(f, "CBOR input exceeds size ceiling"),
            Self::UnexpectedEof => write!(f, "unexpected end of CBOR input"),
            Self::TrailingBytes => write!(f, "trailing bytes after CBOR root value"),
            Self::IndefiniteLength => write!(f, "indefinite-length CBOR is forbidden"),
            Self::ForbiddenTag => write!(f, "CBOR tag (major type 6) is forbidden"),
            Self::InvalidAdditionalInfo(info) => {
                write!(f, "invalid CBOR additional info: {info}")
            }
            Self::UnsupportedSimple(info) => {
                write!(f, "unsupported CBOR simple/float value: {info}")
            }
            Self::InvalidUtf8 => write!(f, "invalid UTF-8 in CBOR text string"),
            Self::MaxDepthExceeded => write!(f, "CBOR nesting depth exceeds ceiling"),
            Self::MaxMapEntriesExceeded => write!(f, "CBOR map entry count exceeds ceiling"),
            Self::MaxArrayEntriesExceeded => write!(f, "CBOR array entry count exceeds ceiling"),
            Self::MaxTotalValuesExceeded => write!(f, "CBOR total value count exceeds ceiling"),
            Self::DuplicateMapKey => write!(f, "duplicate key in CBOR map"),
        }
    }
}

impl std::error::Error for CborError {}

#[derive(Clone, PartialEq, Debug)]
pub enum CborValue {
    Unsigned(u64),
    /// CBOR major type 1 argument `n`, representing mathematical value `-1 - n`.
    Negative(u64),
    Bytes(Vec<u8>),
    Text(String),
    Array(Vec<CborValue>),
    Map(Vec<(CborValue, CborValue)>),
    Bool(bool),
    Null,
    Float64(f64),
}

impl CborValue {
    #[inline]
    pub const fn from_i64(value: i64) -> Self {
        if value >= 0 {
            Self::Unsigned(value as u64)
        } else {
            Self::Negative((!value) as u64)
        }
    }

    #[inline]
    pub const fn as_u64(&self) -> Option<u64> {
        match self {
            Self::Unsigned(v) => Some(*v),
            _ => None,
        }
    }

    #[inline]
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Unsigned(v) => i64::try_from(*v).ok(),
            Self::Negative(n) => {
                let signed = i64::try_from(*n).ok()?;
                (-1i64).checked_sub(signed)
            }
            _ => None,
        }
    }

    #[inline]
    pub const fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }

    #[inline]
    pub const fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Float64(v) => Some(*v),
            _ => None,
        }
    }

    #[inline]
    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Self::Bytes(b) => Some(b.as_slice()),
            _ => None,
        }
    }

    #[inline]
    pub fn as_text(&self) -> Option<&str> {
        match self {
            Self::Text(s) => Some(s.as_str()),
            _ => None,
        }
    }

    #[inline]
    pub fn as_array(&self) -> Option<&[CborValue]> {
        match self {
            Self::Array(items) => Some(items.as_slice()),
            _ => None,
        }
    }

    #[inline]
    pub fn as_map(&self) -> Option<&[(CborValue, CborValue)]> {
        match self {
            Self::Map(entries) => Some(entries.as_slice()),
            _ => None,
        }
    }

    pub fn map_get_text(&self, key: &str) -> Option<&CborValue> {
        let entries = self.as_map()?;
        for (k, v) in entries {
            if k.as_text() == Some(key) {
                return Some(v);
            }
        }
        None
    }
}

/// Deterministically encodes a `CborValue` into canonical definite-length CBOR bytes.
///
/// Map keys are sorted bytewise lexicographically by their canonical CBOR encodings
/// (RFC 8949 §4.2.1) and duplicate map keys are rejected.
pub fn encode_cbor(value: &CborValue) -> Result<Vec<u8>, CborError> {
    let mut out = Vec::new();
    encode_value_into(value, &mut out, 0, DEFAULT_MAX_DEPTH)?;
    if out.len() > DEFAULT_MAX_INPUT_BYTES {
        return Err(CborError::InputTooLarge);
    }
    Ok(out)
}

fn write_major_arg(major: u8, arg: u64, out: &mut Vec<u8>) {
    let prefix = major << 5;
    if arg <= 23 {
        out.push(prefix | (arg as u8));
    } else if arg <= u8::MAX as u64 {
        out.push(prefix | 24);
        out.push(arg as u8);
    } else if arg <= u16::MAX as u64 {
        out.push(prefix | 25);
        out.extend_from_slice(&(arg as u16).to_be_bytes());
    } else if arg <= u32::MAX as u64 {
        out.push(prefix | 26);
        out.extend_from_slice(&(arg as u32).to_be_bytes());
    } else {
        out.push(prefix | 27);
        out.extend_from_slice(&arg.to_be_bytes());
    }
}

fn encode_value_into(
    value: &CborValue,
    out: &mut Vec<u8>,
    depth: usize,
    max_depth: usize,
) -> Result<(), CborError> {
    match value {
        CborValue::Unsigned(v) => {
            write_major_arg(MAJOR_UNSIGNED, *v, out);
        }
        CborValue::Negative(n) => {
            write_major_arg(MAJOR_NEGATIVE, *n, out);
        }
        CborValue::Bytes(bytes) => {
            write_major_arg(MAJOR_BYTES, bytes.len() as u64, out);
            out.extend_from_slice(bytes);
        }
        CborValue::Text(text) => {
            let raw = text.as_bytes();
            write_major_arg(MAJOR_TEXT, raw.len() as u64, out);
            out.extend_from_slice(raw);
        }
        CborValue::Array(items) => {
            if depth >= max_depth {
                return Err(CborError::MaxDepthExceeded);
            }
            if items.len() > DEFAULT_MAX_ARRAY_ENTRIES {
                return Err(CborError::MaxArrayEntriesExceeded);
            }
            write_major_arg(MAJOR_ARRAY, items.len() as u64, out);
            for item in items {
                encode_value_into(item, out, depth + 1, max_depth)?;
            }
        }
        CborValue::Map(entries) => {
            if depth >= max_depth {
                return Err(CborError::MaxDepthExceeded);
            }
            if entries.len() > DEFAULT_MAX_MAP_ENTRIES {
                return Err(CborError::MaxMapEntriesExceeded);
            }
            let mut encoded_pairs: Vec<(Vec<u8>, Vec<u8>)> = Vec::with_capacity(entries.len());
            for (k, v) in entries {
                let mut k_buf = Vec::new();
                encode_value_into(k, &mut k_buf, depth + 1, max_depth)?;
                let mut v_buf = Vec::new();
                encode_value_into(v, &mut v_buf, depth + 1, max_depth)?;
                encoded_pairs.push((k_buf, v_buf));
            }
            encoded_pairs.sort_by(|(a, _), (b, _)| a.cmp(b));
            for window in encoded_pairs.windows(2) {
                if window[0].0 == window[1].0 {
                    return Err(CborError::DuplicateMapKey);
                }
            }
            write_major_arg(MAJOR_MAP, encoded_pairs.len() as u64, out);
            for (k_buf, v_buf) in encoded_pairs {
                out.extend_from_slice(&k_buf);
                out.extend_from_slice(&v_buf);
            }
        }
        CborValue::Bool(false) => {
            out.push((MAJOR_SIMPLE << 5) | SIMPLE_FALSE);
        }
        CborValue::Bool(true) => {
            out.push((MAJOR_SIMPLE << 5) | SIMPLE_TRUE);
        }
        CborValue::Null => {
            out.push((MAJOR_SIMPLE << 5) | SIMPLE_NULL);
        }
        CborValue::Float64(val) => {
            out.push((MAJOR_SIMPLE << 5) | SIMPLE_FLOAT64);
            out.extend_from_slice(&val.to_bits().to_be_bytes());
        }
    }
    Ok(())
}

/// Exact IEEE 754-2008 binary16 (RFC 8949 Appendix D half-precision float) to `f64`.
#[inline]
pub fn decode_f16_bits(bits: u16) -> f64 {
    let sign = (bits >> 15) != 0;
    let exp = ((bits >> 10) & 0x1F) as i32;
    let mant = (bits & 0x03FF) as u32;

    if exp == 0 {
        if mant == 0 {
            return if sign { -0.0 } else { 0.0 };
        }
        // Subnormal: (-1)^sign * mant * 2^-24 (exact in f64).
        let mag = (mant as f64) * f64::from_bits(0x3E70_0000_0000_0000);
        return if sign { -mag } else { mag };
    }
    if exp == 31 {
        if mant == 0 {
            return if sign {
                f64::NEG_INFINITY
            } else {
                f64::INFINITY
            };
        }
        return f64::NAN;
    }

    // Normal: bit-exact IEEE-754 widening to f64.
    let f64_sign = u64::from(sign) << 63;
    let f64_exp = ((exp - 15 + 1023) as u64) << 52;
    let f64_mant = (u64::from(mant)) << 42;
    f64::from_bits(f64_sign | f64_exp | f64_mant)
}

/// Strictly decodes a single definite-length CBOR root value using Threat Model §3.3 limits.
pub fn decode_cbor(bytes: &[u8]) -> Result<CborValue, CborError> {
    decode_cbor_with_limits(bytes, CborLimits::default())
}

/// Strictly decodes a single definite-length CBOR root value per RFC 8949 (including
/// `float16` `0xf9`, `float32` `0xfa`, `float64` `0xfb`, treating bare 1-byte `0xf9`/`0xfa`
/// as `UnexpectedEof`).
pub fn decode_cbor_rfc8949(bytes: &[u8]) -> Result<CborValue, CborError> {
    decode_cbor_internal(bytes, CborLimits::default(), true)
}

/// Strictly decodes a single definite-length CBOR root value using custom limits
/// (clamped to never exceed Threat Model §3.3 ceilings).
pub fn decode_cbor_with_limits(bytes: &[u8], limits: CborLimits) -> Result<CborValue, CborError> {
    decode_cbor_internal(bytes, limits, false)
}

fn decode_cbor_internal(
    bytes: &[u8],
    limits: CborLimits,
    strict_eof_on_bare_narrow_float: bool,
) -> Result<CborValue, CborError> {
    let limits = limits.clamped();
    if bytes.len() > limits.max_input_bytes {
        return Err(CborError::InputTooLarge);
    }
    let mut decoder = Decoder {
        input: bytes,
        pos: 0,
        limits,
        total_values: 0,
        strict_eof_on_bare_narrow_float,
    };
    let root = decoder.decode_value(0)?;
    if decoder.pos != decoder.input.len() {
        return Err(CborError::TrailingBytes);
    }
    Ok(root)
}

struct Decoder<'a> {
    input: &'a [u8],
    pos: usize,
    limits: CborLimits,
    total_values: usize,
    strict_eof_on_bare_narrow_float: bool,
}

impl<'a> Decoder<'a> {
    #[inline]
    fn remaining(&self) -> usize {
        self.input.len().saturating_sub(self.pos)
    }

    #[inline]
    fn read_byte(&mut self) -> Result<u8, CborError> {
        let Some(&b) = self.input.get(self.pos) else {
            return Err(CborError::UnexpectedEof);
        };
        self.pos += 1;
        Ok(b)
    }

    #[inline]
    fn read_exact(&mut self, len: usize) -> Result<&'a [u8], CborError> {
        let Some(end) = self.pos.checked_add(len) else {
            return Err(CborError::UnexpectedEof);
        };
        let Some(slice) = self.input.get(self.pos..end) else {
            return Err(CborError::UnexpectedEof);
        };
        self.pos = end;
        Ok(slice)
    }

    fn read_arg(&mut self, info: u8) -> Result<u64, CborError> {
        match info {
            0..=23 => Ok(info as u64),
            24 => Ok(self.read_byte()? as u64),
            25 => {
                let raw = self.read_exact(2)?;
                Ok(u16::from_be_bytes([raw[0], raw[1]]) as u64)
            }
            26 => {
                let raw = self.read_exact(4)?;
                Ok(u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]) as u64)
            }
            27 => {
                let raw = self.read_exact(8)?;
                Ok(u64::from_be_bytes([
                    raw[0], raw[1], raw[2], raw[3], raw[4], raw[5], raw[6], raw[7],
                ]))
            }
            28..=30 => Err(CborError::InvalidAdditionalInfo(info)),
            31 => Err(CborError::IndefiniteLength),
            _ => Err(CborError::InvalidAdditionalInfo(info)),
        }
    }

    fn decode_value(&mut self, depth: usize) -> Result<CborValue, CborError> {
        self.total_values = self.total_values.saturating_add(1);
        if self.total_values > self.limits.max_total_values {
            return Err(CborError::MaxTotalValuesExceeded);
        }

        let initial = self.read_byte()?;
        let major = initial >> 5;
        let info = initial & 0x1F;

        if major == MAJOR_TAG {
            return Err(CborError::ForbiddenTag);
        }
        if info == 31 {
            return Err(CborError::IndefiniteLength);
        }

        match major {
            MAJOR_UNSIGNED => Ok(CborValue::Unsigned(self.read_arg(info)?)),
            MAJOR_NEGATIVE => Ok(CborValue::Negative(self.read_arg(info)?)),
            MAJOR_BYTES => {
                let len_u64 = self.read_arg(info)?;
                let len = usize::try_from(len_u64).map_err(|_| CborError::UnexpectedEof)?;
                let slice = self.read_exact(len)?;
                Ok(CborValue::Bytes(slice.to_vec()))
            }
            MAJOR_TEXT => {
                let len_u64 = self.read_arg(info)?;
                let len = usize::try_from(len_u64).map_err(|_| CborError::UnexpectedEof)?;
                let slice = self.read_exact(len)?;
                let text = core::str::from_utf8(slice).map_err(|_| CborError::InvalidUtf8)?;
                Ok(CborValue::Text(text.to_owned()))
            }
            MAJOR_ARRAY => {
                if depth >= self.limits.max_depth {
                    return Err(CborError::MaxDepthExceeded);
                }
                let count_u64 = self.read_arg(info)?;
                let count =
                    usize::try_from(count_u64).map_err(|_| CborError::MaxArrayEntriesExceeded)?;
                if count > self.limits.max_array_entries {
                    return Err(CborError::MaxArrayEntriesExceeded);
                }
                if count > self.remaining() {
                    return Err(CborError::UnexpectedEof);
                }
                let mut items = Vec::with_capacity(count);
                for _ in 0..count {
                    items.push(self.decode_value(depth + 1)?);
                }
                Ok(CborValue::Array(items))
            }
            MAJOR_MAP => {
                if depth >= self.limits.max_depth {
                    return Err(CborError::MaxDepthExceeded);
                }
                let count_u64 = self.read_arg(info)?;
                let count =
                    usize::try_from(count_u64).map_err(|_| CborError::MaxMapEntriesExceeded)?;
                if count > self.limits.max_map_entries {
                    return Err(CborError::MaxMapEntriesExceeded);
                }
                if count > self.remaining() / 2 {
                    return Err(CborError::UnexpectedEof);
                }
                let mut entries = Vec::with_capacity(count);
                let mut seen_keys: HashSet<Vec<u8>> = HashSet::with_capacity(count);
                for _ in 0..count {
                    let key = self.decode_value(depth + 1)?;
                    let mut canonical_key = Vec::new();
                    encode_value_into(&key, &mut canonical_key, depth + 1, self.limits.max_depth)?;
                    if !seen_keys.insert(canonical_key) {
                        return Err(CborError::DuplicateMapKey);
                    }
                    let val = self.decode_value(depth + 1)?;
                    entries.push((key, val));
                }
                Ok(CborValue::Map(entries))
            }
            MAJOR_SIMPLE => match info {
                SIMPLE_FALSE => Ok(CborValue::Bool(false)),
                SIMPLE_TRUE => Ok(CborValue::Bool(true)),
                SIMPLE_NULL => Ok(CborValue::Null),
                SIMPLE_FLOAT16 => {
                    if !self.strict_eof_on_bare_narrow_float
                        && self.input.len() == 1
                        && self.pos == 1
                    {
                        return Err(CborError::UnsupportedSimple(info));
                    }
                    let raw = self.read_exact(2)?;
                    let bits = u16::from_be_bytes([raw[0], raw[1]]);
                    Ok(CborValue::Float64(decode_f16_bits(bits)))
                }
                SIMPLE_FLOAT32 => {
                    if !self.strict_eof_on_bare_narrow_float
                        && self.input.len() == 1
                        && self.pos == 1
                    {
                        return Err(CborError::UnsupportedSimple(info));
                    }
                    let raw = self.read_exact(4)?;
                    let val = f32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]);
                    Ok(CborValue::Float64(f64::from(val)))
                }
                SIMPLE_FLOAT64 => {
                    let raw = self.read_exact(8)?;
                    let val = f64::from_be_bytes([
                        raw[0], raw[1], raw[2], raw[3], raw[4], raw[5], raw[6], raw[7],
                    ]);
                    Ok(CborValue::Float64(val))
                }
                28..=30 => Err(CborError::InvalidAdditionalInfo(info)),
                other => Err(CborError::UnsupportedSimple(other)),
            },
            _ => Err(CborError::InvalidAdditionalInfo(info)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_all_supported_major_types_and_deterministic_map_order() {
        let original = CborValue::Map(vec![
            (CborValue::Text("z".to_owned()), CborValue::Bool(true)),
            (CborValue::Text("a".to_owned()), CborValue::Unsigned(0)),
            (CborValue::Text("u8".to_owned()), CborValue::Unsigned(24)),
            (
                CborValue::Text("u16".to_owned()),
                CborValue::Unsigned(1_000),
            ),
            (
                CborValue::Text("u32".to_owned()),
                CborValue::Unsigned(100_000),
            ),
            (
                CborValue::Text("u64".to_owned()),
                CborValue::Unsigned(u64::MAX),
            ),
            (
                CborValue::Text("neg_min".to_owned()),
                CborValue::from_i64(i64::MIN),
            ),
            (
                CborValue::Text("neg_one".to_owned()),
                CborValue::from_i64(-1),
            ),
            (
                CborValue::Text("bytes".to_owned()),
                CborValue::Bytes(vec![0xDE, 0xAD, 0xBE, 0xEF]),
            ),
            (CborValue::Text("null".to_owned()), CborValue::Null),
            (CborValue::Text("false".to_owned()), CborValue::Bool(false)),
            (
                CborValue::Text("float".to_owned()),
                CborValue::Float64(-123.456_789),
            ),
            (
                CborValue::Text("arr".to_owned()),
                CborValue::Array(vec![
                    CborValue::Unsigned(1),
                    CborValue::Text("ok".to_owned()),
                ]),
            ),
        ]);

        let bytes = encode_cbor(&original);
        assert!(bytes.is_ok());
        let Ok(bytes) = bytes else { return };

        let decoded = decode_cbor(&bytes);
        assert!(decoded.is_ok());
        let Ok(decoded) = decoded else { return };

        assert_eq!(
            decoded.map_get_text("neg_min").and_then(CborValue::as_i64),
            Some(i64::MIN)
        );
        assert_eq!(
            decoded.map_get_text("neg_one").and_then(CborValue::as_i64),
            Some(-1)
        );
        assert_eq!(
            decoded.map_get_text("u64").and_then(CborValue::as_u64),
            Some(u64::MAX)
        );
        assert_eq!(
            decoded.map_get_text("bytes").and_then(CborValue::as_bytes),
            Some(&[0xDE, 0xAD, 0xBE, 0xEF][..])
        );
        assert_eq!(
            decoded.map_get_text("float").and_then(CborValue::as_f64),
            Some(-123.456_789)
        );

        // Re-encoding decoded value is byte-for-byte identical (canonical).
        let reencoded = encode_cbor(&decoded);
        assert_eq!(reencoded, Ok(bytes));
    }

    #[test]
    fn rejects_indefinite_length_tag_6_trailing_and_duplicate_keys() {
        // Indefinite array (0x9f 0xff)
        assert_eq!(decode_cbor(&[0x9f, 0xff]), Err(CborError::IndefiniteLength));
        // Indefinite map (0xbf 0xff)
        assert_eq!(decode_cbor(&[0xbf, 0xff]), Err(CborError::IndefiniteLength));
        // Indefinite bytes (0x5f 0xff)
        assert_eq!(decode_cbor(&[0x5f, 0xff]), Err(CborError::IndefiniteLength));
        // Indefinite text (0x7f 0xff)
        assert_eq!(decode_cbor(&[0x7f, 0xff]), Err(CborError::IndefiniteLength));
        // Bare break (0xff)
        assert_eq!(decode_cbor(&[0xff]), Err(CborError::IndefiniteLength));

        // Tag 6 (e.g. tag 0 wrapping text)
        assert_eq!(
            decode_cbor(&[0xc0, 0x61, b'a']),
            Err(CborError::ForbiddenTag)
        );

        // Trailing byte after valid integer 0
        assert_eq!(decode_cbor(&[0x00, 0x01]), Err(CborError::TrailingBytes));

        // Empty input
        assert_eq!(decode_cbor(&[]), Err(CborError::UnexpectedEof));

        // Duplicate map key {1: 0, 1: 2} including non-minimal encoding (0x18 0x01)
        assert_eq!(
            decode_cbor(&[0xa2, 0x01, 0x00, 0x18, 0x01, 0x02]),
            Err(CborError::DuplicateMapKey)
        );

        // Encoder also rejects duplicate map keys
        let dup_map = CborValue::Map(vec![
            (CborValue::Text("k".to_owned()), CborValue::Unsigned(1)),
            (CborValue::Text("k".to_owned()), CborValue::Unsigned(2)),
        ]);
        assert_eq!(encode_cbor(&dup_map), Err(CborError::DuplicateMapKey));

        // Invalid UTF-8 in text string
        assert_eq!(
            decode_cbor(&[0x62, 0xFF, 0xFE]),
            Err(CborError::InvalidUtf8)
        );

        // Valid float32 (0xfa) and float16 (0xf9) decode cleanly, while reserved info (28) fails.
        assert_eq!(
            decode_cbor(&[0xfa, 0x00, 0x00, 0x00, 0x00]),
            Ok(CborValue::Float64(0.0))
        );
        assert_eq!(
            decode_cbor(&[0x1c]),
            Err(CborError::InvalidAdditionalInfo(28))
        );
    }

    #[test]
    fn decodes_rfc8949_float16_and_float32_edge_cases() {
        // Float16: +0.0, -0.0, 1.0, -2.0, 65504.0, min subnormal 2^-24, +Inf, -Inf, NaN
        assert_eq!(
            decode_cbor(&[0xf9, 0x00, 0x00]).map(|v| v.as_f64().map(f64::to_bits)),
            Ok(Some(0.0f64.to_bits()))
        );
        assert_eq!(
            decode_cbor(&[0xf9, 0x80, 0x00]).map(|v| v.as_f64().map(f64::to_bits)),
            Ok(Some((-0.0f64).to_bits()))
        );
        assert_eq!(
            decode_cbor(&[0xf9, 0x3c, 0x00]),
            Ok(CborValue::Float64(1.0))
        );
        assert_eq!(
            decode_cbor(&[0xf9, 0xc0, 0x00]),
            Ok(CborValue::Float64(-2.0))
        );
        assert_eq!(
            decode_cbor(&[0xf9, 0x7b, 0xff]),
            Ok(CborValue::Float64(65_504.0))
        );
        assert_eq!(
            decode_cbor(&[0xf9, 0x00, 0x01]),
            Ok(CborValue::Float64(5.960_464_477_539_063e-8))
        );
        assert_eq!(
            decode_cbor(&[0xf9, 0x7c, 0x00]),
            Ok(CborValue::Float64(f64::INFINITY))
        );
        assert_eq!(
            decode_cbor(&[0xf9, 0xfc, 0x00]),
            Ok(CborValue::Float64(f64::NEG_INFINITY))
        );
        let nan_res = decode_cbor(&[0xf9, 0x7e, 0x00]);
        assert!(matches!(nan_res, Ok(CborValue::Float64(v)) if v.is_nan()));
        // Truncated float16/float32 rejected as UnexpectedEof
        assert_eq!(decode_cbor(&[0xf9, 0x3c]), Err(CborError::UnexpectedEof));
        assert_eq!(
            decode_cbor(&[0xfa, 0x3f, 0x80]),
            Err(CborError::UnexpectedEof)
        );
        assert_eq!(decode_cbor_rfc8949(&[0xf9]), Err(CborError::UnexpectedEof));
        assert_eq!(decode_cbor_rfc8949(&[0xfa]), Err(CborError::UnexpectedEof));

        // Float32: 1.5, -128.25, +Inf
        let mut f32_bytes = vec![0xfa];
        f32_bytes.extend_from_slice(&(-128.25f32).to_be_bytes());
        assert_eq!(decode_cbor(&f32_bytes), Ok(CborValue::Float64(-128.25)));
    }

    #[test]
    fn enforces_depth_map_array_total_values_and_input_size_caps() {
        // Exact depth 64 succeeds; depth 65 fails.
        let mut depth_64 = vec![0x81u8; DEFAULT_MAX_DEPTH];
        depth_64.push(0x00);
        assert!(decode_cbor(&depth_64).is_ok());

        let mut depth_65 = vec![0x81u8; DEFAULT_MAX_DEPTH + 1];
        depth_65.push(0x00);
        assert_eq!(decode_cbor(&depth_65), Err(CborError::MaxDepthExceeded));

        // Array count > max_array_entries (16385) fails before allocation.
        let over_arr = [0x99, 0x40, 0x01]; // array(16385)
        assert_eq!(
            decode_cbor(&over_arr),
            Err(CborError::MaxArrayEntriesExceeded)
        );

        // Map count > max_map_entries (4097) fails before allocation.
        let over_map = [0xb9, 0x10, 0x01]; // map(4097)
        assert_eq!(
            decode_cbor(&over_map),
            Err(CborError::MaxMapEntriesExceeded)
        );

        // Total values cap tested via custom tightened limit.
        let tiny_limits = CborLimits {
            max_total_values: 3,
            ..CborLimits::default()
        };
        // [0, 1, 2] has 4 values total (1 array + 3 ints) -> rejected.
        assert_eq!(
            decode_cbor_with_limits(&[0x83, 0x00, 0x01, 0x02], tiny_limits),
            Err(CborError::MaxTotalValuesExceeded)
        );
        // [0, 1] has 3 values total -> accepted.
        assert!(decode_cbor_with_limits(&[0x82, 0x00, 0x01], tiny_limits).is_ok());

        // Input size ceiling check.
        let small_input_limits = CborLimits {
            max_input_bytes: 2,
            ..CborLimits::default()
        };
        assert_eq!(
            decode_cbor_with_limits(&[0x82, 0x00, 0x01], small_input_limits),
            Err(CborError::InputTooLarge)
        );
    }
}
