//! Atomic User FX & CLAP `.preset` Store (`Threat Model §3.3`, `PRD §7.3`).
//!
//! Stores user presets for Stock FX, Studio FX, and CLAP plugins as deterministic
//! CBOR `.preset` files using atomic write (`<name>.preset.tmp` -> `fsync(file)` ->
//! `rename` -> `fsync(dir)`), rejecting symlinks, path traversal, and non-finite floats.

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::cbor::{
    decode_cbor_with_limits, encode_cbor, CborError, CborLimits, CborValue, DEFAULT_MAX_INPUT_BYTES,
};
use crate::project::{finite_clamp, FxDescriptorId, FxSlotState, DEFAULT_FX_PARAM, FX_PARAM_COUNT};

pub const PRESET_SCHEMA_VERSION: u64 = 1;
pub const PRESET_MAGIC: &str = "SP16PRESET1";
pub const MAX_PRESET_FILE_BYTES: usize = DEFAULT_MAX_INPUT_BYTES;
pub const MAX_PRESET_OPAQUE_STATE_BYTES: usize = 1024 * 1024;
pub const MAX_PRESET_NAME_LEN: usize = 64;
pub const MAX_PRESET_PLUGIN_ID_LEN: usize = 128;
pub const MAX_PRESET_LIST_ENTRIES: usize = 1_024;

/// Errors produced by [`PresetStore`].
#[derive(Clone, Eq, PartialEq, Debug)]
pub enum PresetError {
    InvalidPath,
    SymlinkNotAllowed,
    FileTooLarge,
    InvalidMagic,
    UnsupportedVersion(u64),
    InvalidField(&'static str),
    Cbor(CborError),
    Io(ErrorKind),
}

impl fmt::Display for PresetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPath => write!(f, "invalid or unsafe preset path"),
            Self::SymlinkNotAllowed => write!(f, "symlinks are forbidden in preset store"),
            Self::FileTooLarge => write!(f, "preset file exceeds maximum byte ceiling"),
            Self::InvalidMagic => write!(f, "invalid .preset file magic"),
            Self::UnsupportedVersion(v) => write!(f, "unsupported .preset schema version: {v}"),
            Self::InvalidField(field) => write!(f, "invalid or missing preset field: {field}"),
            Self::Cbor(err) => write!(f, "preset CBOR error: {err}"),
            Self::Io(kind) => write!(f, "preset I/O error: {kind:?}"),
        }
    }
}

impl std::error::Error for PresetError {}

impl From<CborError> for PresetError {
    fn from(err: CborError) -> Self {
        Self::Cbor(err)
    }
}

impl From<std::io::Error> for PresetError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err.kind())
    }
}

/// Complete user preset for any Stock FX, Studio FX, or CLAP plugin slot.
#[derive(Clone, PartialEq, Debug)]
pub struct FxPreset {
    pub name: String,
    pub category: String,
    pub descriptor: FxDescriptorId,
    pub params: [f32; FX_PARAM_COUNT],
    pub plugin_id: Option<String>,
    pub opaque_state: Vec<u8>,
    pub created_unix_ms: u64,
}

impl FxPreset {
    pub fn new(
        name: impl Into<String>,
        category: impl Into<String>,
        descriptor: FxDescriptorId,
        params: [f32; FX_PARAM_COUNT],
    ) -> Self {
        let mut clean_params = [DEFAULT_FX_PARAM; FX_PARAM_COUNT];
        for (dst, &v) in clean_params.iter_mut().zip(params.iter()) {
            *dst = finite_clamp(v, 0.0, 1.0, DEFAULT_FX_PARAM);
        }
        Self {
            name: name.into(),
            category: category.into(),
            descriptor,
            params: clean_params,
            plugin_id: None,
            opaque_state: Vec::new(),
            created_unix_ms: 0,
        }
    }

    pub fn with_clap_state(mut self, plugin_id: impl Into<String>, opaque_state: Vec<u8>) -> Self {
        self.plugin_id = Some(plugin_id.into());
        self.opaque_state = opaque_state;
        self
    }

    pub fn encode_cbor_bytes(&self) -> Result<Vec<u8>, PresetError> {
        if self.name.is_empty() || self.name.len() > MAX_PRESET_NAME_LEN || self.name.contains('\0')
        {
            return Err(PresetError::InvalidField("name"));
        }
        if let Some(ref pid) = self.plugin_id {
            if pid.is_empty() || pid.len() > MAX_PRESET_PLUGIN_ID_LEN || pid.contains('\0') {
                return Err(PresetError::InvalidField("plugin_id"));
            }
        }
        if self.opaque_state.len() > MAX_PRESET_OPAQUE_STATE_BYTES {
            return Err(PresetError::FileTooLarge);
        }

        let params_arr = CborValue::Array(
            self.params
                .iter()
                .map(|&v| {
                    CborValue::Float64(f64::from(finite_clamp(v, 0.0, 1.0, DEFAULT_FX_PARAM)))
                })
                .collect(),
        );

        let mut entries = vec![
            (
                CborValue::Text("magic".to_owned()),
                CborValue::Text(PRESET_MAGIC.to_owned()),
            ),
            (
                CborValue::Text("version".to_owned()),
                CborValue::Unsigned(PRESET_SCHEMA_VERSION),
            ),
            (
                CborValue::Text("name".to_owned()),
                CborValue::Text(self.name.clone()),
            ),
            (
                CborValue::Text("category".to_owned()),
                CborValue::Text(self.category.clone()),
            ),
            (
                CborValue::Text("descriptor".to_owned()),
                CborValue::Unsigned(u64::from(self.descriptor.raw())),
            ),
            (CborValue::Text("params".to_owned()), params_arr),
            (
                CborValue::Text("created_unix_ms".to_owned()),
                CborValue::Unsigned(self.created_unix_ms),
            ),
        ];

        if let Some(ref pid) = self.plugin_id {
            entries.push((
                CborValue::Text("plugin_id".to_owned()),
                CborValue::Text(pid.clone()),
            ));
        }
        if !self.opaque_state.is_empty() {
            entries.push((
                CborValue::Text("opaque_state".to_owned()),
                CborValue::Bytes(self.opaque_state.clone()),
            ));
        }

        let encoded = encode_cbor(&CborValue::Map(entries))?;
        if encoded.len() > MAX_PRESET_FILE_BYTES {
            return Err(PresetError::FileTooLarge);
        }
        Ok(encoded)
    }

    pub fn decode_cbor_bytes(bytes: &[u8]) -> Result<Self, PresetError> {
        if bytes.len() > MAX_PRESET_FILE_BYTES {
            return Err(PresetError::FileTooLarge);
        }
        let val = decode_cbor_with_limits(bytes, CborLimits::default())?;
        if val.as_map().is_none() {
            return Err(PresetError::InvalidField("root"));
        }

        let magic = val
            .map_get_text("magic")
            .and_then(CborValue::as_text)
            .ok_or(PresetError::InvalidMagic)?;
        if magic != PRESET_MAGIC {
            return Err(PresetError::InvalidMagic);
        }

        let version = val
            .map_get_text("version")
            .and_then(CborValue::as_u64)
            .ok_or(PresetError::InvalidField("version"))?;
        if version != PRESET_SCHEMA_VERSION {
            return Err(PresetError::UnsupportedVersion(version));
        }

        let name = val
            .map_get_text("name")
            .and_then(CborValue::as_text)
            .ok_or(PresetError::InvalidField("name"))?;
        if name.is_empty() || name.len() > MAX_PRESET_NAME_LEN || name.contains('\0') {
            return Err(PresetError::InvalidField("name"));
        }

        let category = val
            .map_get_text("category")
            .and_then(CborValue::as_text)
            .unwrap_or("User")
            .to_owned();

        let desc_u64 = val
            .map_get_text("descriptor")
            .and_then(CborValue::as_u64)
            .ok_or(PresetError::InvalidField("descriptor"))?;
        let desc_u32 =
            u32::try_from(desc_u64).map_err(|_| PresetError::InvalidField("descriptor"))?;

        let params_arr = val
            .map_get_text("params")
            .and_then(CborValue::as_array)
            .ok_or(PresetError::InvalidField("params"))?;
        if params_arr.len() != FX_PARAM_COUNT {
            return Err(PresetError::InvalidField("params"));
        }
        let mut params = [DEFAULT_FX_PARAM; FX_PARAM_COUNT];
        for (dst, item) in params.iter_mut().zip(params_arr.iter()) {
            let f = item.as_f64().ok_or(PresetError::InvalidField("params"))?;
            *dst = finite_clamp(f as f32, 0.0, 1.0, DEFAULT_FX_PARAM);
        }

        let plugin_id = val
            .map_get_text("plugin_id")
            .and_then(CborValue::as_text)
            .map(str::to_owned);
        if let Some(pid) = plugin_id.as_deref() {
            if pid.is_empty() || pid.len() > MAX_PRESET_PLUGIN_ID_LEN || pid.contains('\0') {
                return Err(PresetError::InvalidField("plugin_id"));
            }
        }

        let opaque_state = val
            .map_get_text("opaque_state")
            .and_then(CborValue::as_bytes)
            .map(<[u8]>::to_vec)
            .unwrap_or_default();
        if opaque_state.len() > MAX_PRESET_OPAQUE_STATE_BYTES {
            return Err(PresetError::FileTooLarge);
        }

        let created_unix_ms = val
            .map_get_text("created_unix_ms")
            .and_then(CborValue::as_u64)
            .unwrap_or(0);

        Ok(Self {
            name: name.to_owned(),
            category,
            descriptor: FxDescriptorId::new(desc_u32),
            params,
            plugin_id,
            opaque_state,
            created_unix_ms,
        })
    }
}

/// Lightweight directory listing item surfaced in `AppModel` / `AppSnapshot` for UI preset browsers.
#[derive(Clone, Eq, PartialEq, Hash, Debug)]
pub struct PresetEntry {
    pub filename: String,
    pub name: String,
    pub category: String,
    pub descriptor: FxDescriptorId,
    pub plugin_id: Option<String>,
}

/// Pure-safe atomic `.preset` filesystem store.
#[derive(Copy, Clone, Eq, PartialEq, Debug, Default)]
pub struct PresetStore;

#[cfg(unix)]
const PRESET_O_NONBLOCK_FLAG: i32 = crate::O_NONBLOCK_FLAG;

static PRESET_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

fn unique_preset_tmp_path(dir: &Path, filename: &str) -> Result<PathBuf, PresetError> {
    const MAX_PROBES: u32 = 64;
    let pid = std::process::id();
    for _ in 0..MAX_PROBES {
        let seq = PRESET_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let candidate = dir.join(format!("{filename}.{pid}.{seq}.tmp"));
        match fs::symlink_metadata(&candidate) {
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(candidate),
            Ok(_) => continue,
            Err(err) => return Err(PresetError::from(err)),
        }
    }
    Err(PresetError::Io(ErrorKind::AlreadyExists))
}

#[cfg(unix)]
fn open_preset_tmp_no_follow(path: &Path) -> std::io::Result<File> {
    if let Ok(meta) = fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() {
            return Err(std::io::Error::from_raw_os_error(crate::ELOOP_CODE));
        }
    }
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .custom_flags(crate::O_NOFOLLOW_FLAG | PRESET_O_NONBLOCK_FLAG)
        .open(path)
}

#[cfg(not(unix))]
fn open_preset_tmp_no_follow(path: &Path) -> std::io::Result<File> {
    OpenOptions::new().write(true).create_new(true).open(path)
}

fn open_preset_tmp_no_follow_checked(path: &Path) -> Result<File, PresetError> {
    open_preset_tmp_no_follow(path).map_err(|err| {
        if crate::is_symlink_loop_error(&err) {
            PresetError::SymlinkNotAllowed
        } else {
            PresetError::from(err)
        }
    })
}

#[cfg(unix)]
fn open_preset_read_no_follow(path: &Path) -> std::io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(crate::O_NOFOLLOW_FLAG | crate::O_NONBLOCK_FLAG)
        .open(path)
}

#[cfg(not(unix))]
fn open_preset_read_no_follow(path: &Path) -> std::io::Result<File> {
    OpenOptions::new().read(true).open(path)
}

fn open_preset_read_no_follow_checked(path: &Path) -> Result<File, PresetError> {
    open_preset_read_no_follow(path).map_err(|err| {
        if crate::is_symlink_loop_error(&err) {
            PresetError::SymlinkNotAllowed
        } else {
            PresetError::from(err)
        }
    })
}

impl PresetStore {
    /// Sanitizes a user preset name into a safe FAT32 filename `<slug>.preset`.
    pub fn safe_filename(preset_name: &str) -> Result<String, PresetError> {
        let mut slug = String::new();
        for ch in preset_name.trim().chars() {
            if slug.len() >= 48 {
                break;
            }
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                slug.push(ch);
            } else if ch == ' ' && !slug.ends_with('_') && !slug.is_empty() {
                slug.push('_');
            }
        }
        let slug = slug.trim_matches('_').to_owned();
        if slug.is_empty() || slug == "." || slug == ".." {
            return Err(PresetError::InvalidField("name"));
        }
        Ok(format!("{slug}.preset"))
    }

    /// Saves `preset` atomically into `dir/<slug>.preset` (`.tmp` -> `fsync(file)` -> `rename` -> `fsync(dir)`).
    pub fn save_preset(dir: &Path, preset: &FxPreset) -> Result<PathBuf, PresetError> {
        validate_preset_path(dir)?;
        if let Ok(meta) = fs::symlink_metadata(dir) {
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err(PresetError::SymlinkNotAllowed);
            }
        } else {
            fs::create_dir_all(dir)?;
        }

        let filename = Self::safe_filename(&preset.name)?;
        let final_path = dir.join(&filename);
        let tmp_path = dir.join(format!("{filename}.tmp"));

        if let Ok(meta) = fs::symlink_metadata(&final_path) {
            if meta.file_type().is_symlink() {
                return Err(PresetError::SymlinkNotAllowed);
            }
        }
        if let Ok(meta) = fs::symlink_metadata(&tmp_path) {
            if meta.file_type().is_symlink() {
                return Err(PresetError::SymlinkNotAllowed);
            }
        }

        let bytes = preset.encode_cbor_bytes()?;
        let mut chosen_tmp: Option<(PathBuf, File)> = None;
        for _ in 0..64 {
            let candidate = unique_preset_tmp_path(dir, &filename)?;
            match open_preset_tmp_no_follow_checked(&candidate) {
                Ok(file) => {
                    chosen_tmp = Some((candidate, file));
                    break;
                }
                Err(PresetError::Io(ErrorKind::AlreadyExists)) => continue,
                Err(err) => return Err(err),
            }
        }
        let Some((unique_tmp_path, mut file)) = chosen_tmp else {
            return Err(PresetError::Io(ErrorKind::AlreadyExists));
        };
        let write_result = match file.write_all(&bytes) {
            Ok(()) => file.sync_all(),
            Err(err) => Err(err),
        };
        drop(file);
        if let Err(err) = write_result {
            let _ = fs::remove_file(&unique_tmp_path);
            return Err(PresetError::from(err));
        }
        if let Err(err) = fs::rename(&unique_tmp_path, &final_path) {
            let _ = fs::remove_file(&unique_tmp_path);
            return Err(PresetError::from(err));
        }
        let dir_handle = File::open(dir)?;
        dir_handle.sync_all()?;
        Ok(final_path)
    }

    /// Loads and strictly validates a `.preset` file from disk.
    pub fn load_preset(path: &Path) -> Result<FxPreset, PresetError> {
        validate_preset_path(path)?;
        let meta = fs::symlink_metadata(path)?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(PresetError::SymlinkNotAllowed);
        }
        if meta.len() > MAX_PRESET_FILE_BYTES as u64 {
            return Err(PresetError::FileTooLarge);
        }
        let mut file = open_preset_read_no_follow_checked(path)?;
        if !file.metadata()?.is_file() {
            return Err(PresetError::SymlinkNotAllowed);
        }
        let mut buf = Vec::with_capacity((meta.len() as usize).min(65_536));
        let mut chunk = [0u8; 8_192];
        loop {
            let n = file.read(&mut chunk)?;
            if n == 0 {
                break;
            }
            if buf.len().saturating_add(n) > MAX_PRESET_FILE_BYTES {
                return Err(PresetError::FileTooLarge);
            }
            buf.extend_from_slice(&chunk[..n]);
        }
        FxPreset::decode_cbor_bytes(&buf)
    }

    /// Lists all valid `.preset` files inside `dir` sorted deterministically by filename.
    pub fn list_presets(dir: &Path) -> Result<Vec<PresetEntry>, PresetError> {
        validate_preset_path(dir)?;
        let meta = match fs::symlink_metadata(dir) {
            Ok(m) => m,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => return Err(PresetError::from(err)),
        };
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(PresetError::SymlinkNotAllowed);
        }

        let mut filenames: Vec<String> = Vec::new();
        for entry_res in fs::read_dir(dir)? {
            let entry = entry_res?;
            let fname = entry.file_name().to_string_lossy().into_owned();
            if !fname.ends_with(".preset") {
                continue;
            }
            let path = entry.path();
            if let Ok(m) = fs::symlink_metadata(&path) {
                if m.file_type().is_symlink() || !m.is_file() {
                    continue;
                }
            }
            filenames.push(fname);
            if filenames.len() >= MAX_PRESET_LIST_ENTRIES {
                break;
            }
        }
        filenames.sort();

        let mut out = Vec::with_capacity(filenames.len());
        for fname in filenames {
            if let Ok(preset) = Self::load_preset(&dir.join(&fname)) {
                out.push(PresetEntry {
                    filename: fname,
                    name: preset.name,
                    category: preset.category,
                    descriptor: preset.descriptor,
                    plugin_id: preset.plugin_id,
                });
            }
        }
        Ok(out)
    }

    /// Deletes a `.preset` file safely inside `dir` (no traversal, no symlinks).
    pub fn delete_preset(dir: &Path, filename: &str) -> Result<(), PresetError> {
        validate_preset_path(dir)?;
        match fs::symlink_metadata(dir) {
            Ok(meta) => {
                if meta.file_type().is_symlink() || !meta.is_dir() {
                    return Err(PresetError::SymlinkNotAllowed);
                }
            }
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            Err(err) => return Err(PresetError::from(err)),
        }
        if filename.is_empty()
            || filename.contains('/')
            || filename.contains('\\')
            || filename.contains('\0')
            || filename == "."
            || filename == ".."
            || !filename.ends_with(".preset")
        {
            return Err(PresetError::InvalidPath);
        }
        let path = dir.join(filename);
        let meta = fs::symlink_metadata(&path)?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(PresetError::SymlinkNotAllowed);
        }
        fs::remove_file(&path)?;
        let dir_handle = File::open(dir)?;
        dir_handle.sync_all()?;
        Ok(())
    }

    /// Renames an existing preset file in `dir` to a new safe filename derived from
    /// `new_name`, updating the stored preset `name` field atomically.
    pub fn rename_preset(
        dir: &Path,
        old_filename: &str,
        new_name: &str,
    ) -> Result<PathBuf, PresetError> {
        validate_preset_path(dir)?;
        if old_filename.is_empty()
            || old_filename.contains('/')
            || old_filename.contains('\\')
            || old_filename.contains('\0')
            || old_filename == "."
            || old_filename == ".."
            || !old_filename.ends_with(".preset")
        {
            return Err(PresetError::InvalidPath);
        }
        let old_path = dir.join(old_filename);
        let mut preset = Self::load_preset(&old_path)?;
        preset.name = new_name.to_owned();
        let new_path = Self::save_preset(dir, &preset)?;
        let new_filename = new_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        let should_remove_old = if !new_filename.eq_ignore_ascii_case(old_filename) {
            true
        } else if new_filename != old_filename {
            // Case-only rename (e.g. "bass.preset" -> "Bass.preset"):
            // On case-insensitive FAT32/vfat, old_path and new_path alias the same
            // directory entry/inode, so unlinking old_path would delete the newly
            // saved preset. Only unlink on case-sensitive Unix filesystems when
            // symlink_metadata confirms distinct files (different dev/ino).
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                match (
                    fs::symlink_metadata(&old_path),
                    fs::symlink_metadata(&new_path),
                ) {
                    (Ok(old_meta), Ok(new_meta)) => {
                        !old_meta.file_type().is_symlink()
                            && (old_meta.dev() != new_meta.dev()
                                || old_meta.ino() != new_meta.ino())
                    }
                    _ => false,
                }
            }
            #[cfg(not(unix))]
            {
                false
            }
        } else {
            false
        };
        if should_remove_old {
            let _ = fs::remove_file(&old_path);
            if let Ok(dh) = File::open(dir) {
                let _ = dh.sync_all();
            }
        }
        Ok(new_path)
    }
}

fn validate_preset_path(path: &Path) -> Result<(), PresetError> {
    if path.as_os_str().is_empty() || path.as_os_str().as_encoded_bytes().contains(&0) {
        return Err(PresetError::InvalidPath);
    }
    let mut is_root = false;
    let mut checked = false;
    for comp in path.components() {
        match comp {
            Component::ParentDir => return Err(PresetError::InvalidPath),
            Component::RootDir => is_root = true,
            Component::Normal(seg) => {
                if is_root && !checked {
                    checked = true;
                    if seg == "dev" || seg == "sys" || seg == "proc" {
                        return Err(PresetError::InvalidPath);
                    }
                }
            }
            Component::CurDir | Component::Prefix(_) => {}
        }
    }

    validate_preset_no_symlink_ancestors(path)?;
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

fn validate_preset_no_symlink_ancestors(path: &Path) -> Result<(), PresetError> {
    let Some(parent) = path.parent() else {
        return Ok(());
    };
    let mut prefix = PathBuf::new();
    for comp in parent.components() {
        match comp {
            Component::RootDir | Component::Prefix(_) => prefix.push(comp.as_os_str()),
            Component::CurDir => continue,
            Component::ParentDir => return Err(PresetError::InvalidPath),
            Component::Normal(seg) => {
                prefix.push(seg);
                match fs::symlink_metadata(&prefix) {
                    Ok(meta) => {
                        if meta.file_type().is_symlink() {
                            if !is_allowed_system_symlink_ancestor(&prefix) {
                                return Err(PresetError::SymlinkNotAllowed);
                            }
                            let target = fs::canonicalize(&prefix)
                                .map_err(|_| PresetError::SymlinkNotAllowed)?;
                            if is_forbidden_system_prefix(&target) {
                                return Err(PresetError::InvalidPath);
                            }
                        }
                    }
                    Err(err) if err.kind() == ErrorKind::NotFound => return Ok(()),
                    Err(err) => return Err(PresetError::from(err)),
                }
            }
        }
    }
    Ok(())
}

pub const FX_FACTORY_FAMILIES: [&str; 12] = [
    "Filter",
    "Delay",
    "Reverb",
    "Chorus",
    "Phaser",
    "Flanger",
    "Drive",
    "LoFi",
    "Compressor",
    "EQ",
    "Pitch",
    "Limiter",
];

#[derive(Copy, Clone, PartialEq, Debug)]
pub struct FxFactoryPreset {
    pub name: &'static str,
    pub family: &'static str,
    pub descriptor: FxDescriptorId,
    pub params: [f32; FX_PARAM_COUNT],
}

impl FxFactoryPreset {
    pub const fn new(
        name: &'static str,
        family: &'static str,
        descriptor: FxDescriptorId,
        params: [f32; FX_PARAM_COUNT],
    ) -> Self {
        Self {
            name,
            family,
            descriptor,
            params,
        }
    }

    pub fn to_fx_preset(self) -> FxPreset {
        FxPreset::new(self.name, self.family, self.descriptor, self.params)
    }
}

pub const FX_FACTORY_PRESETS: &[FxFactoryPreset] = &[
    FxFactoryPreset::new(
        "Warm LP 12dB",
        "Filter",
        FxDescriptorId::STOCK_FILTER,
        [0.46, 0.24, 0.18, 0.32, 0.85, 0.72],
    ),
    FxFactoryPreset::new(
        "Resonant Sweep",
        "Filter",
        FxDescriptorId::STOCK_AUTO_FILTER,
        [0.28, 0.76, 0.55, 0.68, 0.92, 0.70],
    ),
    FxFactoryPreset::new(
        "Subtle HP Tilt",
        "Filter",
        FxDescriptorId::STOCK_FILTER,
        [0.74, 0.12, 0.08, 0.20, 0.95, 0.80],
    ),
    FxFactoryPreset::new(
        "Ping Pong Quarter",
        "Delay",
        FxDescriptorId::STOCK_DELAY,
        [0.50, 0.34, 0.48, 0.30, 0.62, 0.75],
    ),
    FxFactoryPreset::new(
        "Worn Tape Echo",
        "Delay",
        FxDescriptorId::STOCK_TAPE_DELAY,
        [0.62, 0.52, 0.58, 0.44, 0.38, 0.68],
    ),
    FxFactoryPreset::new(
        "Triple Dotted Mesh",
        "Delay",
        FxDescriptorId::STUDIO_MULTI_DELAY,
        [0.38, 0.64, 0.42, 0.72, 0.55, 0.70],
    ),
    FxFactoryPreset::new(
        "Small Room Plate",
        "Reverb",
        FxDescriptorId::STOCK_REVERB,
        [0.42, 0.36, 0.55, 0.64, 0.28, 0.78],
    ),
    FxFactoryPreset::new(
        "Cavernous Hall",
        "Reverb",
        FxDescriptorId::STUDIO_MULTI_REVERB,
        [0.78, 0.58, 0.40, 0.72, 0.22, 0.66],
    ),
    FxFactoryPreset::new(
        "Gated Drum Tail",
        "Reverb",
        FxDescriptorId::STOCK_REVERB,
        [0.55, 0.28, 0.70, 0.18, 0.85, 0.82],
    ),
    FxFactoryPreset::new(
        "Lush Ensemble",
        "Chorus",
        FxDescriptorId::STOCK_CHORUS,
        [0.32, 0.64, 0.48, 0.26, 0.74, 0.78],
    ),
    FxFactoryPreset::new(
        "Wide Pad Shimmer",
        "Chorus",
        FxDescriptorId::STOCK_CHORUS,
        [0.18, 0.82, 0.60, 0.44, 0.88, 0.72],
    ),
    FxFactoryPreset::new(
        "Subtle Vocal Thick",
        "Chorus",
        FxDescriptorId::STOCK_CHORUS,
        [0.45, 0.30, 0.22, 0.18, 0.90, 0.85],
    ),
    FxFactoryPreset::new(
        "Slow Vintage Vibe",
        "Phaser",
        FxDescriptorId::STOCK_PHASER,
        [0.22, 0.68, 0.40, 0.34, 0.72, 0.76],
    ),
    FxFactoryPreset::new(
        "Deep 12-Stage Wing",
        "Phaser",
        FxDescriptorId::STOCK_PHASER,
        [0.36, 0.88, 0.62, 0.58, 0.84, 0.70],
    ),
    FxFactoryPreset::new(
        "Fast Funk Sweep",
        "Phaser",
        FxDescriptorId::STOCK_PHASER,
        [0.74, 0.56, 0.30, 0.80, 0.68, 0.80],
    ),
    FxFactoryPreset::new(
        "Classic Jet Sweep",
        "Flanger",
        FxDescriptorId::STOCK_FLANGER,
        [0.28, 0.72, 0.46, 0.38, 0.76, 0.74],
    ),
    FxFactoryPreset::new(
        "Metallic Through-Zero",
        "Flanger",
        FxDescriptorId::STOCK_FLANGER,
        [0.52, 0.90, 0.68, 0.62, 0.80, 0.66],
    ),
    FxFactoryPreset::new(
        "Soft Tape Flange",
        "Flanger",
        FxDescriptorId::STOCK_FLANGER,
        [0.18, 0.36, 0.24, 0.22, 0.92, 0.84],
    ),
    FxFactoryPreset::new(
        "Warm Tube Push",
        "Drive",
        FxDescriptorId::STOCK_DRIVE,
        [0.42, 0.24, 0.60, 0.30, 0.88, 0.72],
    ),
    FxFactoryPreset::new(
        "Saturated Tape",
        "Drive",
        FxDescriptorId::STUDIO_SATURATOR,
        [0.58, 0.48, 0.72, 0.40, 0.76, 0.68],
    ),
    FxFactoryPreset::new(
        "Fuzz Riot",
        "Drive",
        FxDescriptorId::STOCK_DRIVE,
        [0.82, 0.70, 0.88, 0.64, 0.60, 0.58],
    ),
    FxFactoryPreset::new(
        "Crushed 8-Bit",
        "LoFi",
        FxDescriptorId::STOCK_BITCRUSHER,
        [0.78, 0.84, 0.32, 0.26, 0.90, 0.64],
    ),
    FxFactoryPreset::new(
        "Dusty Vinyl Loop",
        "LoFi",
        FxDescriptorId::STOCK_LOFI_VINYL,
        [0.34, 0.62, 0.48, 0.70, 0.82, 0.70],
    ),
    FxFactoryPreset::new(
        "Degraded Cassette",
        "LoFi",
        FxDescriptorId::STOCK_BITCRUSHER,
        [0.46, 0.40, 0.58, 0.52, 0.72, 0.74],
    ),
    FxFactoryPreset::new(
        "Gentle Bus Glue",
        "Compressor",
        FxDescriptorId::STUDIO_COMP,
        [0.28, 0.42, 0.36, 0.55, 0.88, 0.76],
    ),
    FxFactoryPreset::new(
        "Punchy Drum Clamp",
        "Compressor",
        FxDescriptorId::STUDIO_COMP,
        [0.52, 0.72, 0.22, 0.78, 0.92, 0.68],
    ),
    FxFactoryPreset::new(
        "Multiband Smooth",
        "Compressor",
        FxDescriptorId::STOCK_MULTIBAND_COMP,
        [0.40, 0.50, 0.62, 0.44, 0.84, 0.78],
    ),
    FxFactoryPreset::new(
        "Warm Low Shelf",
        "EQ",
        FxDescriptorId::STUDIO_EQ,
        [0.26, 0.62, 0.50, 0.48, 0.50, 0.82],
    ),
    FxFactoryPreset::new(
        "Airy High Lift",
        "EQ",
        FxDescriptorId::STUDIO_EQ,
        [0.78, 0.58, 0.50, 0.46, 0.64, 0.80],
    ),
    FxFactoryPreset::new(
        "Mid-Side Clarity",
        "EQ",
        FxDescriptorId::STOCK_MID_SIDE_EQ,
        [0.44, 0.54, 0.38, 0.72, 0.56, 0.76],
    ),
    FxFactoryPreset::new(
        "Detuned Harmony",
        "Pitch",
        FxDescriptorId::STOCK_VINTAGE_PITCH,
        [0.48, 0.36, 0.42, 0.58, 0.84, 0.74],
    ),
    FxFactoryPreset::new(
        "Octave Down Thick",
        "Pitch",
        FxDescriptorId::STOCK_VINTAGE_PITCH,
        [0.22, 0.64, 0.50, 0.30, 0.72, 0.68],
    ),
    FxFactoryPreset::new(
        "Tape Wow Drift",
        "Pitch",
        FxDescriptorId::STOCK_VINTAGE_PITCH,
        [0.54, 0.28, 0.66, 0.76, 0.88, 0.80],
    ),
    FxFactoryPreset::new(
        "Transparent Ceiling",
        "Limiter",
        FxDescriptorId::STOCK_LIMITER,
        [0.88, 0.16, 0.24, 0.12, 0.96, 0.80],
    ),
    FxFactoryPreset::new(
        "Master Brickwall",
        "Limiter",
        FxDescriptorId::STUDIO_LIMITER,
        [0.94, 0.10, 0.18, 0.08, 1.00, 0.78],
    ),
    FxFactoryPreset::new(
        "Soft Clip Safety",
        "Limiter",
        FxDescriptorId::STOCK_LIMITER,
        [0.80, 0.32, 0.46, 0.26, 0.92, 0.74],
    ),
];

pub fn factory_fx_presets() -> &'static [FxFactoryPreset] {
    FX_FACTORY_PRESETS
}

pub fn factory_fx_presets_for_family(family: &str) -> Vec<FxFactoryPreset> {
    FX_FACTORY_PRESETS
        .iter()
        .copied()
        .filter(|preset| preset.family.eq_ignore_ascii_case(family))
        .collect()
}

pub fn apply_fx_preset(
    slot: &mut FxSlotState,
    preset: &FxFactoryPreset,
) -> Result<(), PresetError> {
    for &value in &preset.params {
        if !value.is_finite() || !(0.0..=1.0).contains(&value) {
            return Err(PresetError::InvalidField("params"));
        }
    }
    slot.descriptor = Some(preset.descriptor);
    slot.bypassed = false;
    slot.params = preset.params;
    slot.tape_mode = preset.descriptor == FxDescriptorId::STOCK_TAPE_DELAY;
    Ok(())
}

/// Where a bundled/user preset lives (`plugin`-native or on-disk `.preset` file).
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum PresetLocationKind {
    #[default]
    Plugin,
    File,
}

impl PresetLocationKind {
    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Plugin => "plugin",
            Self::File => "file",
        }
    }

    #[inline]
    pub fn from_token(token: &str) -> Option<Self> {
        match token {
            "plugin" => Some(Self::Plugin),
            "file" => Some(Self::File),
            _ => None,
        }
    }
}

/// One indexed preset entry (plugin-native or file-backed) addressable by a stable ref.
#[derive(Clone, Eq, PartialEq, Hash, Debug)]
pub struct BundledPresetEntry {
    pub plugin_id: String,
    pub name: String,
    pub category: String,
    pub location: String,
    pub kind: PresetLocationKind,
}

/// Formats a stable preset reference string: `<kind>:<plugin_id>:<location>`.
pub fn format_preset_ref(kind: PresetLocationKind, plugin_id: &str, location: &str) -> String {
    let mut out =
        String::with_capacity(kind.as_str().len() + 1 + plugin_id.len() + 1 + location.len());
    out.push_str(kind.as_str());
    out.push(':');
    out.push_str(plugin_id);
    out.push(':');
    out.push_str(location);
    out
}

/// Parses a stable preset reference produced by [`format_preset_ref`].
///
/// Returns `None` for malformed refs or unknown kind tokens.
pub fn parse_preset_ref(s: &str) -> Option<(PresetLocationKind, String, String)> {
    let (kind_token, rest) = s.split_once(':')?;
    let kind = PresetLocationKind::from_token(kind_token)?;
    let (plugin_id, location) = rest.split_once(':')?;
    if plugin_id.is_empty() || location.is_empty() {
        return None;
    }
    Some((kind, plugin_id.to_owned(), location.to_owned()))
}

/// In-memory index of bundled/plugin presets, keyed by formatted preset ref.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BundledPresets {
    entries: Vec<BundledPresetEntry>,
}

impl BundledPresets {
    #[inline]
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    /// Registers an entry if its computed ref is non-empty and not already present.
    pub fn register(&mut self, entry: BundledPresetEntry) {
        if entry.plugin_id.is_empty() || entry.location.is_empty() || entry.name.is_empty() {
            return;
        }
        let new_ref = format_preset_ref(entry.kind, &entry.plugin_id, &entry.location);
        let exists = self
            .entries
            .iter()
            .any(|e| format_preset_ref(e.kind, &e.plugin_id, &e.location) == new_ref);
        if !exists {
            self.entries.push(entry);
        }
    }

    /// Returns all entries for `plugin_id`, preserving registration order.
    pub fn for_plugin(&self, plugin_id: &str) -> Vec<&BundledPresetEntry> {
        self.entries
            .iter()
            .filter(|e| e.plugin_id == plugin_id)
            .collect()
    }

    /// Finds the first entry whose formatted ref matches `preset_ref`.
    pub fn find_by_ref(&self, preset_ref: &str) -> Option<&BundledPresetEntry> {
        self.entries
            .iter()
            .find(|e| format_preset_ref(e.kind, &e.plugin_id, &e.location) == preset_ref)
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(1);

    fn temp_dir(label: &str) -> PathBuf {
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let d =
            std::env::temp_dir().join(format!("sp16_presets_{label}_{}_{id}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn preset_store_atomic_save_list_load_delete_roundtrip() {
        let dir = temp_dir("roundtrip");
        let preset = FxPreset::new(
            "Dub Tape Echo",
            "Delay",
            FxDescriptorId::STUDIO_MULTI_DELAY,
            [0.25, 0.60, 0.40, 0.80, 0.15, 0.50],
        )
        .with_clap_state("org.sp16.test.tape", vec![0xDE, 0xAD, 0xBE, 0xEF]);

        let saved_path = PresetStore::save_preset(&dir, &preset);
        assert!(saved_path.is_ok());
        let Ok(saved_path) = saved_path else { return };
        assert!(saved_path.is_file());

        let loaded = PresetStore::load_preset(&saved_path);
        assert_eq!(loaded, Ok(preset));

        let listed = PresetStore::list_presets(&dir);
        assert!(listed.is_ok());
        if let Ok(entries) = listed {
            assert_eq!(entries.len(), 1);
            assert_eq!(entries[0].filename, "Dub_Tape_Echo.preset");
            assert_eq!(entries[0].name, "Dub Tape Echo");
            assert_eq!(entries[0].plugin_id.as_deref(), Some("org.sp16.test.tape"));
        }

        // Delete rejects traversal
        assert_eq!(
            PresetStore::delete_preset(&dir, "../Dub_Tape_Echo.preset"),
            Err(PresetError::InvalidPath)
        );
        assert!(PresetStore::delete_preset(&dir, "Dub_Tape_Echo.preset").is_ok());
        assert_eq!(PresetStore::list_presets(&dir), Ok(Vec::new()));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn preset_ref_roundtrip_plugin_and_file() {
        let plugin_ref = format_preset_ref(PresetLocationKind::Plugin, "org.sp16.fx.tape", "init");
        assert_eq!(plugin_ref, "plugin:org.sp16.fx.tape:init");
        let parsed = parse_preset_ref(&plugin_ref);
        assert_eq!(
            parsed,
            Some((
                PresetLocationKind::Plugin,
                "org.sp16.fx.tape".to_owned(),
                "init".to_owned()
            ))
        );

        let file_ref = format_preset_ref(
            PresetLocationKind::File,
            "studio.delay",
            "/presets/a.preset",
        );
        let parsed_file = parse_preset_ref(&file_ref);
        assert_eq!(
            parsed_file,
            Some((
                PresetLocationKind::File,
                "studio.delay".to_owned(),
                "/presets/a.preset".to_owned()
            ))
        );
    }

    #[test]
    fn preset_ref_rejects_malformed() {
        assert!(parse_preset_ref("").is_none());
        assert!(parse_preset_ref("plugin:only-two").is_none());
        assert!(parse_preset_ref("unknown:plug:loc").is_none());
        assert!(parse_preset_ref("plugin::loc").is_none());
        assert!(parse_preset_ref("plugin:plug:").is_none());
    }

    #[test]
    fn bundled_presets_register_find_and_filter() {
        let mut bp = BundledPresets::new();
        assert!(bp.is_empty());
        bp.register(BundledPresetEntry {
            plugin_id: "org.sp16.fx.a".to_owned(),
            name: "Warm".to_owned(),
            category: "FX".to_owned(),
            location: "warm".to_owned(),
            kind: PresetLocationKind::Plugin,
        });
        bp.register(BundledPresetEntry {
            plugin_id: "org.sp16.fx.a".to_owned(),
            name: "Cold".to_owned(),
            category: "FX".to_owned(),
            location: "cold".to_owned(),
            kind: PresetLocationKind::Plugin,
        });
        bp.register(BundledPresetEntry {
            plugin_id: "org.sp16.fx.b".to_owned(),
            name: "Filey".to_owned(),
            category: "User".to_owned(),
            location: "user/file.preset".to_owned(),
            kind: PresetLocationKind::File,
        });
        // duplicate ref ignored
        bp.register(BundledPresetEntry {
            plugin_id: "org.sp16.fx.a".to_owned(),
            name: "Warm Dupe".to_owned(),
            category: "FX".to_owned(),
            location: "warm".to_owned(),
            kind: PresetLocationKind::Plugin,
        });

        assert_eq!(bp.len(), 3);
        assert_eq!(bp.for_plugin("org.sp16.fx.a").len(), 2);
        assert_eq!(bp.for_plugin("org.sp16.fx.b").len(), 1);
        assert!(bp.for_plugin("missing").is_empty());

        let r = format_preset_ref(PresetLocationKind::Plugin, "org.sp16.fx.a", "cold");
        let found = bp.find_by_ref(&r);
        assert!(found.is_some());
        if let Some(entry) = found {
            assert_eq!(entry.name, "Cold");
        }
        assert!(bp.find_by_ref("plugin:org.sp16.fx.a:nope").is_none());
    }

    #[test]
    fn bundled_presets_rejects_incomplete_entries() {
        let mut bp = BundledPresets::new();
        bp.register(BundledPresetEntry {
            plugin_id: String::new(),
            name: "X".to_owned(),
            category: "C".to_owned(),
            location: "loc".to_owned(),
            kind: PresetLocationKind::Plugin,
        });
        bp.register(BundledPresetEntry {
            plugin_id: "p".to_owned(),
            name: String::new(),
            category: "C".to_owned(),
            location: "loc".to_owned(),
            kind: PresetLocationKind::Plugin,
        });
        bp.register(BundledPresetEntry {
            plugin_id: "p".to_owned(),
            name: "N".to_owned(),
            category: "C".to_owned(),
            location: String::new(),
            kind: PresetLocationKind::Plugin,
        });
        assert!(bp.is_empty());
    }

    #[test]
    fn w1_c01_rename_preset_case_only_preserves_updated_preset() {
        let dir = std::env::temp_dir().join(format!("sp16_presets_w1_c01_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        assert!(fs::create_dir_all(&dir).is_ok());

        let original = FxPreset {
            name: "bass".to_owned(),
            category: "Filter".to_owned(),
            descriptor: FxDescriptorId::STOCK_FILTER,
            params: [0.25, 0.5, 0.75, 0.1, 0.9, 0.5],
            plugin_id: None,
            opaque_state: Vec::new(),
            created_unix_ms: 0,
        };
        let saved = PresetStore::save_preset(&dir, &original);
        assert!(saved.is_ok());
        if let Ok(saved_path) = saved {
            assert_eq!(
                saved_path.file_name().and_then(|n| n.to_str()),
                Some("bass.preset")
            );
        }

        let renamed = PresetStore::rename_preset(&dir, "bass.preset", "Bass");
        assert!(renamed.is_ok());
        if let Ok(new_path) = renamed {
            assert_eq!(
                new_path.file_name().and_then(|n| n.to_str()),
                Some("Bass.preset")
            );
            assert!(new_path.exists());
            let loaded = PresetStore::load_preset(&new_path);
            assert!(loaded.is_ok());
            if let Ok(preset) = loaded {
                assert_eq!(preset.name, "Bass");
                assert_eq!(preset.descriptor, FxDescriptorId::STOCK_FILTER);
            }
        }

        let list = PresetStore::list_presets(&dir);
        assert!(list.is_ok());
        if let Ok(entries) = list {
            assert_eq!(entries.len(), 1);
            assert_eq!(entries[0].filename, "Bass.preset");
            assert_eq!(entries[0].name, "Bass");
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn c_w1_05_load_preset_uses_o_nofollow() -> Result<(), String> {
        let dir = temp_dir("c_w1_05_nofollow");
        let preset = FxPreset::new(
            "Safe Read",
            "Bass",
            FxDescriptorId::STOCK_FILTER,
            [0.25, 0.5, 0.75, 0.1, 0.9, 0.5],
        );
        let saved =
            PresetStore::save_preset(&dir, &preset).map_err(|err| format!("save preset: {err}"))?;
        assert!(saved.is_file());
        match PresetStore::load_preset(&saved) {
            Ok(loaded) => assert_eq!(loaded, preset),
            Err(err) => return Err(format!("load valid preset: {err}")),
        }

        #[cfg(unix)]
        {
            let link = dir.join("Link.preset");
            std::os::unix::fs::symlink(&saved, &link)
                .map_err(|err| format!("symlink preset: {err}"))?;
            assert_eq!(
                PresetStore::load_preset(&link),
                Err(PresetError::SymlinkNotAllowed)
            );

            let raw_err = open_preset_read_no_follow(&link);
            assert!(raw_err.is_err());
            if let Err(err) = raw_err {
                assert!(crate::is_symlink_loop_error(&err));
            }
            assert!(matches!(
                open_preset_read_no_follow_checked(&link),
                Err(PresetError::SymlinkNotAllowed)
            ));
            assert!(matches!(
                open_preset_read_no_follow_checked(&dir.join("missing.preset")),
                Err(PresetError::Io(ErrorKind::NotFound))
            ));
            match open_preset_read_no_follow(&saved) {
                Ok(file) => drop(file),
                Err(err) => return Err(format!("open regular preset: {err}")),
            }
        }

        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn c04_save_preset_uses_o_nofollow_and_rejects_symlink_tmp() -> Result<(), String> {
        let dir = temp_dir("c04_nofollow");
        let preset = FxPreset::new(
            "Space Bass",
            "Bass",
            FxDescriptorId::STOCK_FILTER,
            [0.25, 0.5, 0.75, 0.1, 0.9, 0.5],
        );
        let saved =
            PresetStore::save_preset(&dir, &preset).map_err(|err| format!("save preset: {err}"))?;
        assert!(saved.is_file());

        let target = dir.join("target.txt");
        fs::write(&target, b"keep").map_err(|err| format!("write target: {err}"))?;

        #[cfg(unix)]
        {
            let link = dir.join("raw_link.tmp");
            std::os::unix::fs::symlink(&target, &link)
                .map_err(|err| format!("symlink raw: {err}"))?;
            let raw_err = open_preset_tmp_no_follow(&link);
            assert!(raw_err.is_err());
            if let Err(err) = raw_err {
                assert!(crate::is_symlink_loop_error(&err));
            }
            assert!(matches!(
                open_preset_tmp_no_follow_checked(&link),
                Err(PresetError::SymlinkNotAllowed)
            ));
            assert!(matches!(
                open_preset_tmp_no_follow_checked(&dir.join("missing_dir").join("x.tmp")),
                Err(PresetError::Io(ErrorKind::NotFound))
            ));

            let preset_tmp_link = dir.join("Blocked.preset.tmp");
            std::os::unix::fs::symlink(&target, &preset_tmp_link)
                .map_err(|err| format!("symlink preset tmp: {err}"))?;
            let blocked = FxPreset::new(
                "Blocked",
                "Bass",
                FxDescriptorId::STOCK_FILTER,
                [0.5, 0.5, 0.5, 0.5, 0.5, 0.5],
            );
            assert_eq!(
                PresetStore::save_preset(&dir, &blocked),
                Err(PresetError::SymlinkNotAllowed)
            );
            assert_eq!(fs::read(&target).ok().as_deref(), Some(&b"keep"[..]));
        }

        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn load_preset_rejects_non_regular_files() {
        let dir = temp_dir("non_regular");
        assert!(fs::create_dir_all(&dir).is_ok());
        assert_eq!(
            PresetStore::load_preset(&dir),
            Err(PresetError::SymlinkNotAllowed)
        );
        #[cfg(unix)]
        {
            let fifo_path = dir.join("Fifo.preset");
            if let Ok(status) = std::process::Command::new("mkfifo")
                .arg(&fifo_path)
                .status()
            {
                if status.success() {
                    assert_eq!(
                        PresetStore::load_preset(&fifo_path),
                        Err(PresetError::SymlinkNotAllowed)
                    );
                }
            }
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn validate_preset_path_rejects_symlink_ancestors() {
        let dir = temp_dir("symlink_ancestor");
        assert!(fs::create_dir_all(&dir).is_ok());
        let real = dir.join("real");
        assert!(fs::create_dir_all(&real).is_ok());
        let link = dir.join("linkdir");
        assert!(std::os::unix::fs::symlink(&real, &link).is_ok());
        assert_eq!(
            validate_preset_path(&link.join("x.preset")),
            Err(PresetError::SymlinkNotAllowed)
        );
        let dev_link = dir.join("devlink");
        if std::os::unix::fs::symlink("/dev", &dev_link).is_ok() {
            assert!(validate_preset_path(&dev_link.join("null")).is_err());
        }
        let _ = fs::remove_dir_all(&dir);
    }
}
