#![allow(dead_code)]
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Component, Path};

use crate::cbor::{decode_cbor, encode_cbor, CborValue};

#[derive(Copy, Clone, Eq, PartialEq, Debug, Default)]
pub enum PadResponseCurve {
    #[default]
    Linear,
    Log,
    Exp,
    Fixed,
}

#[derive(Copy, Clone, Debug, PartialEq)]
pub struct PadResponse {
    pub curve: PadResponseCurve,
    pub threshold: u8,
    pub sensitivity: f32,
    pub fixed_velocity: u8,
    pub pad_trim: [i8; 16],
}

impl Default for PadResponse {
    fn default() -> Self {
        Self {
            curve: PadResponseCurve::Linear,
            threshold: 1,
            sensitivity: 8.0,
            fixed_velocity: 100,
            pad_trim: [0; 16],
        }
    }
}

impl PadResponse {
    pub fn map_velocity(&self, pad: usize, raw_vel: u8) -> u8 {
        let threshold = self.threshold.clamp(1, 16) as i32;
        let raw = i32::from(raw_vel);
        if raw < (threshold - 1) * 4 {
            return 0;
        }
        let sensitivity = if self.sensitivity.is_finite() {
            self.sensitivity
        } else {
            8.0
        };
        let sensitivity = sensitivity.clamp(1.0, 16.0);
        let trim = if pad < 16 {
            i32::from(self.pad_trim[pad])
        } else {
            0
        };

        match self.curve {
            PadResponseCurve::Fixed => {
                let fixed = i32::from(self.fixed_velocity.clamp(1, 127));
                (fixed + trim).clamp(0, 127) as u8
            }
            _ => {
                if raw == 0 {
                    return 0;
                }
                let exponent = match self.curve {
                    PadResponseCurve::Linear => 1.0f64,
                    PadResponseCurve::Log => 0.5f64,
                    PadResponseCurve::Exp => 2.0f64,
                    PadResponseCurve::Fixed => 1.0f64,
                };
                let x = (raw as f64 / 127.0 * (sensitivity as f64 / 8.0)).min(1.0);
                let out = (x.powf(exponent) * 127.0).round() as i32;
                (out + trim).clamp(1, 127) as u8
            }
        }
    }
}

#[derive(Copy, Clone, Eq, PartialEq, Debug, Default)]
pub enum RelativeEncoderMode {
    #[default]
    Absolute,
    TwosComplement,
    BinaryOffset,
}

pub fn decode_relative_cc(mode: RelativeEncoderMode, cc_val: u8) -> i8 {
    match mode {
        RelativeEncoderMode::Absolute => cc_val as i8,
        RelativeEncoderMode::TwosComplement => {
            if cc_val < 64 {
                cc_val as i8
            } else {
                (cc_val as i16 - 128) as i8
            }
        }
        RelativeEncoderMode::BinaryOffset => (i16::from(cc_val) - 64) as i8,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum PrefValue {
    Str(String),
    List(Vec<String>),
}

impl Default for PrefValue {
    fn default() -> Self {
        Self::Str(String::new())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MachinePrefsStore {
    entries: BTreeMap<String, PrefValue>,
    dirty: bool,
    revision: u64,
    dirty_since_ms: Option<u64>,
    last_flush_ms: u64,
}

impl MachinePrefsStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        match self.entries.get(key) {
            Some(PrefValue::Str(v)) => Some(v.as_str()),
            _ => None,
        }
    }

    pub fn set(&mut self, key: impl Into<String>, value: impl Into<String>) {
        let key = key.into();
        let value = value.into();
        if let Some(PrefValue::Str(existing)) = self.entries.get(&key) {
            if existing == &value {
                return;
            }
        }
        self.entries.insert(key, PrefValue::Str(value));
        self.dirty = true;
        self.revision = self.revision.wrapping_add(1);
        if self.dirty_since_ms.is_none() {
            self.dirty_since_ms = Some(0);
        }
    }

    pub fn get_list(&self, key: &str) -> Option<Vec<String>> {
        match self.entries.get(key) {
            Some(PrefValue::List(v)) => Some(v.clone()),
            _ => None,
        }
    }

    pub fn set_list(
        &mut self,
        key: impl Into<String>,
        values: impl IntoIterator<Item = impl Into<String>>,
    ) {
        let key = key.into();
        let values: Vec<String> = values.into_iter().map(Into::into).collect();
        if let Some(PrefValue::List(existing)) = self.entries.get(&key) {
            if existing == &values {
                return;
            }
        }
        self.entries.insert(key, PrefValue::List(values));
        self.dirty = true;
        self.revision = self.revision.wrapping_add(1);
        if self.dirty_since_ms.is_none() {
            self.dirty_since_ms = Some(0);
        }
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn should_flush(&self, now_ms: u64, interval_ms: u64) -> bool {
        if !self.dirty {
            return false;
        }
        let base = self.dirty_since_ms.unwrap_or(self.last_flush_ms);
        if interval_ms == 0 {
            return true;
        }
        now_ms.saturating_sub(base) >= interval_ms
    }

    pub fn save_atomic(&self, path: &Path) -> io::Result<()> {
        if path.as_os_str().is_empty() || path.file_name().is_none() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid path"));
        }
        for comp in path.components() {
            if matches!(comp, Component::ParentDir) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "path traversal",
                ));
            }
        }

        let mut map_entries: Vec<(CborValue, CborValue)> = Vec::new();
        for (k, v) in &self.entries {
            let key = CborValue::Text(k.clone());
            let val = match v {
                PrefValue::Str(s) => CborValue::Text(s.clone()),
                PrefValue::List(items) => {
                    CborValue::Array(items.iter().map(|s| CborValue::Text(s.clone())).collect())
                }
            };
            map_entries.push((key, val));
        }
        map_entries.push((
            CborValue::Text("__revision__".to_string()),
            CborValue::Unsigned(self.revision),
        ));
        let cbor = CborValue::Map(map_entries);
        let bytes = encode_cbor(&cbor)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;

        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent)?;
        let pid = std::process::id();
        let seq = self.revision.wrapping_add(1);
        let tmp_path = path.with_extension(format!("tmp-{pid}-{seq:08x}"));

        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;
        if let Err(e) = file.write_all(&bytes).and_then(|()| file.sync_all()) {
            drop(file);
            let _ = fs::remove_file(&tmp_path);
            return Err(e);
        }
        drop(file);

        fs::rename(&tmp_path, path).inspect_err(|_| {
            let _ = fs::remove_file(&tmp_path);
        })?;

        if let Ok(dir) = File::open(parent) {
            let _ = dir.sync_all();
        }
        Ok(())
    }

    pub fn load_from_file(path: &Path) -> io::Result<Self> {
        if path.as_os_str().is_empty() || path.file_name().is_none() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid path"));
        }
        let meta = fs::symlink_metadata(path)?;
        if meta.file_type().is_symlink() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "symlink"));
        }
        if !meta.file_type().is_file() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a file"));
        }
        let mut file = File::open(path)?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        let cbor = decode_cbor(&bytes)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
        let mut store = Self::default();
        if let Some(entries) = cbor.as_map() {
            for (k, v) in entries {
                if let Some(key) = k.as_text() {
                    if key == "__revision__" {
                        if let Some(r) = v.as_u64() {
                            store.revision = r;
                        }
                        continue;
                    }
                    if let Some(s) = v.as_text() {
                        store
                            .entries
                            .insert(key.to_string(), PrefValue::Str(s.to_string()));
                    } else if let Some(arr) = v.as_array() {
                        let mut items = Vec::new();
                        for item in arr {
                            if let Some(s) = item.as_text() {
                                items.push(s.to_string());
                            }
                        }
                        store
                            .entries
                            .insert(key.to_string(), PrefValue::List(items));
                    }
                }
            }
        }
        store.dirty = false;
        store.dirty_since_ms = None;
        Ok(store)
    }

    pub fn text(&self, key: &str) -> String {
        self.get(key).unwrap_or("").to_string()
    }

    pub fn list(&self, key: &str) -> Vec<String> {
        self.get_list(key).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn machine_prefs_store_atomic_roundtrip_dirty_revision() {
        let dir = std::env::temp_dir();
        let pid = std::process::id();
        let path = dir.join(format!("sp16_prefs_{pid}.cbor"));

        let mut store = MachinePrefsStore::new();
        store.set("name", "sp16");
        store.set_list("recent", vec!["a".to_string(), "b".to_string()]);
        assert!(store.is_dirty());
        assert_eq!(store.revision(), 2);
        assert!(store.should_flush(1000, 500));

        assert!(store.save_atomic(&path).is_ok());

        let loaded = MachinePrefsStore::load_from_file(&path);
        assert!(loaded.is_ok());
        if let Ok(loaded) = loaded {
            assert_eq!(loaded.get("name"), Some("sp16"));
            assert_eq!(
                loaded.get_list("recent"),
                Some(vec!["a".to_string(), "b".to_string()])
            );
            assert!(!loaded.is_dirty());
        }

        let _ = fs::remove_file(&path);
    }

    #[test]
    fn pad_response_curves_trim_fixed_nan() {
        let pr = PadResponse {
            curve: PadResponseCurve::Fixed,
            threshold: 1,
            sensitivity: f32::NAN,
            fixed_velocity: 200,
            pad_trim: {
                let mut t = [0i8; 16];
                t[0] = 5;
                t
            },
        };
        assert_eq!(pr.map_velocity(0, 10), 127); // fixed 200 clamped + trim 5 -> 127
        assert_eq!(pr.map_velocity(1, 0), 127);

        let linear = PadResponse::default();
        assert_eq!(linear.map_velocity(0, 0), 0);
        assert!(linear.map_velocity(0, 127) >= 120);

        // below threshold no hit
        let high_thr = PadResponse {
            threshold: 16,
            ..PadResponse::default()
        };
        assert_eq!(high_thr.map_velocity(0, 10), 0);
    }

    #[test]
    fn relative_encoder_modes_decode() {
        assert_eq!(
            decode_relative_cc(RelativeEncoderMode::TwosComplement, 1),
            1
        );
        assert_eq!(
            decode_relative_cc(RelativeEncoderMode::TwosComplement, 127),
            -1
        );
        assert_eq!(decode_relative_cc(RelativeEncoderMode::BinaryOffset, 64), 0);
        assert_eq!(decode_relative_cc(RelativeEncoderMode::BinaryOffset, 65), 1);
        assert_eq!(
            decode_relative_cc(RelativeEncoderMode::BinaryOffset, 63),
            -1
        );
        assert_eq!(decode_relative_cc(RelativeEncoderMode::Absolute, 10), 10);
    }
}
