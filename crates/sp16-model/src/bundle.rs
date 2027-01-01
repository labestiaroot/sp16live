//! Canonical `.sixteen` CBOR v2 project bundle codec and FAT32 6-phase `B.commit` WAL
//! (`AtomicFs`) strictly implementing:
//! - `PRD §8.1` (`manifest.cbor`, `project.cbor`, `scene-01.cbor..scene-16.cbor`,
//!   `samples/`, `plugins/`, `source/`).
//! - `Threat Model §2` (FAT32 6-phase `B.commit` WAL, pre-read `recover()` before
//!   `carry_over()`, `B.orphan-*` preservation, `rack-*.cbor` `SchemaConflict` hard ban,
//!   `>= 256 MiB` `FreeSpaceGuard`, read-only mount check, symlink & traversal jail).
//! - `Threat Model §3.3` (bounded CBOR parser limits, finite-checked floats, strict bounds).

use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Component, Path, PathBuf};
use std::process::Command as ProcessCommand;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use sp16_core::{
    LockSlot, RackId, TrackId, XyFxParams, XyFxTarget, PATTERN_COUNT, RACK_COUNT, TRACK_COUNT,
};

use crate::arranger::{
    ArrangerSection, ArrangerState, MAX_ARRANGER_SECTIONS, MAX_SECTION_BARS, MIN_SECTION_BARS,
};
use crate::cbor::{
    decode_cbor_with_limits, encode_cbor, CborError, CborLimits, CborValue, DEFAULT_MAX_INPUT_BYTES,
};
use crate::clap::{
    ClapSlotRecord, CLAP_REMOTE_CONTROL_COUNT, MAX_CLAP_INLINE_CBOR_STATE_BYTES,
    MAX_CLAP_OPAQUE_STATE_BYTES,
};
use crate::hash::{crc32c, sha256, sha256_hex, Crc32cHasher};
use crate::pioneer_prj::{LaunchMode, PRJ_MAX_INFLATE_BYTES};
use crate::project::{
    bus_vol_u8_to_linear, finite_clamp, linear_to_bus_vol_u8, AdsrConfig, AfsSettings,
    FxDescriptorId, FxSlotState, FxSlotTarget, GlobalBusesModel, LfoConfig, LfoDest, LfoMode,
    LfoShape, MixerLevel, ModMatrixSlot, ModSource, ModelStepLock, MuteMode, OfflineRenderConfig,
    OutputRoute, PatternLaunchScope, PluginInstrumentConfig, RackModel, RenderBitDepth, RenderMode,
    RenderTailMode, SampleRef, ScaleAssignConfig, SliceSettings, StepData, StepKind,
    TouchStripConfig, TouchStripMode, TouchStripTarget, TrackModel, TrackPatternData,
    TrackSeqSettings, TrigCondition, DEFAULT_FX_PARAM, DEFAULT_PAN, DEFAULT_PATTERN_LENGTH,
    DEFAULT_PROJECT_NAME, DEFAULT_SEND, DEFAULT_SOURCE_BPM_X100, DEFAULT_STRETCH_RATIO,
    DEFAULT_VOLUME, FX_PARAM_COUNT, MASTER_FX_SLOT_COUNT, MAX_BUS_VOL, MAX_CHOKE_GROUP, MAX_PAN,
    MAX_PATTERN_INDEX, MAX_PATTERN_LENGTH, MAX_SEND, MAX_STRETCH_RATIO, MAX_VOLUME, MIN_PAN,
    MIN_PATTERN_LENGTH, MIN_SEND, MIN_STRETCH_RATIO, MIN_VOLUME, MOD_MATRIX_SLOT_COUNT,
    MOTION_LANE_COUNT, PLOCK_COUNT, RACK_FX_SLOT_COUNT, SEND_FX_SLOT_COUNT, STEPS_PER_PATTERN,
    TOUCH_STRIP_USER_TARGET_COUNT, TRACK_FX_SLOT_COUNT,
};
use crate::prophet6::{
    Prophet6CalState, Prophet6Owner, Prophet6State, DEFAULT_PROPHET6_CUTOFF,
    DEFAULT_PROPHET6_DRIVE, DEFAULT_PROPHET6_HPF, DEFAULT_PROPHET6_LAG_SAMPLES,
    DEFAULT_PROPHET6_RESONANCE, MAX_PROPHET6_LAG_SAMPLES,
};
use crate::sync::{
    ChordMode, MidiControllerProfile, MidiTrackConfig, ProDjLinkConfig, ScaleChordConfig,
    ScaleType, MIDI_TRACK_CC_SLOTS,
};
use crate::wave_edit::{StretchMode, WaveEditState};
use crate::{
    AppModel, DEFAULT_BPM_X100, DEFAULT_SWING_PCT, MAX_BPM_X100, MAX_SWING_PCT, MIN_BPM_X100,
};

pub const BUNDLE_FORMAT_VERSION: u64 = 2;
pub const BUNDLE_MAGIC: &str = "SP16V3";
pub const EMMC_MIN_FREE_BYTES: u64 = 256 * 1024 * 1024; // 268_435_456 B (256 MiB)
pub const MAX_MANIFEST_BYTES: usize = DEFAULT_MAX_INPUT_BYTES;
pub const MAX_CHUNK_BYTES: usize = DEFAULT_MAX_INPUT_BYTES;
pub const MAX_COMMIT_MARKER_BYTES: usize = 4_096;
pub const MAX_UNKNOWN_BUNDLE_FIELDS: usize = 64;
pub const MAX_CRASH_LOOP_COUNT: u32 = 3;

const BUNDLE_SUBDIRS: [&str; 3] = ["samples", "plugins", "source"];

static ORPHAN_SEQ: AtomicU64 = AtomicU64::new(1);
static STATVFS_HOOK: OnceLock<StatvfsHook> = OnceLock::new();

/// Safe `statvfs` callback registered by `sp16-app` (via `sp16-hal-sys`) so `sp16-model`
/// remains `#![forbid(unsafe_code)]` with zero external crate deps and zero subprocess forks.
pub type StatvfsHook = fn(&Path) -> Result<u64, BundleError>;

/// Registers a process-wide zero-fork `statvfs` hook used by [`SystemFreeSpaceChecker`].
/// Returns `true` if registered, or `false` if a hook was already installed.
pub fn register_statvfs_hook(hook: StatvfsHook) -> bool {
    STATVFS_HOOK.set(hook).is_ok()
}

/// Deterministic fault injection hooks for power-cut recovery testing (`Threat Model §2.3 / VG-FS-01`).
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum FaultHook {
    #[default]
    None,
    FailAfterPhase1Stage,
    FailAfterPhase2Sync,
    FailAfterPhase3CommitMarker,
    FailAfterPhase4RenameOld,
    FailAfterPhase5RenameNew,
}

/// Errors produced by `.sixteen` CBOR v2 bundle validation, recovery, save, or load.
#[derive(Clone, Eq, PartialEq, Debug)]
pub enum BundleError {
    InvalidPath,
    ForbiddenPath,
    SymlinkNotAllowed,
    NotADirectory,
    NotARegularFile,
    SchemaConflict(String),
    UnsupportedFormatVersion(u64),
    InvalidMagic,
    MissingFile(String),
    MissingField(&'static str),
    InvalidFieldType(&'static str),
    InvalidFieldValue(&'static str),
    TooManyUnknownFields,
    ChecksumMismatch { path: String },
    FileTooLarge(String),
    InsufficientSpace { available: u64, required: u64 },
    ReadOnlyFilesystem,
    StageLockActive,
    InvalidCommitMarker,
    InjectedFault(FaultHook),
    Cbor(CborError),
    Io(ErrorKind),
}

impl fmt::Display for BundleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPath => write!(f, "invalid bundle path"),
            Self::ForbiddenPath => write!(f, "forbidden device or system path"),
            Self::SymlinkNotAllowed => write!(f, "symlinks are forbidden inside .sixteen bundles"),
            Self::NotADirectory => write!(f, "bundle path is not a directory"),
            Self::NotARegularFile => write!(f, "expected a regular file inside bundle"),
            Self::SchemaConflict(file) => {
                write!(f, "legacy rack-*.cbor schema conflict rejected: {file}")
            }
            Self::UnsupportedFormatVersion(v) => {
                write!(f, "unsupported .sixteen bundle format_version: {v}")
            }
            Self::InvalidMagic => write!(f, "invalid .sixteen manifest magic"),
            Self::MissingFile(file) => write!(f, "missing required bundle file: {file}"),
            Self::MissingField(field) => write!(f, "missing required CBOR field: {field}"),
            Self::InvalidFieldType(field) => write!(f, "invalid CBOR type for field: {field}"),
            Self::InvalidFieldValue(field) => write!(f, "out-of-range value for field: {field}"),
            Self::TooManyUnknownFields => write!(f, "unknown field count exceeds cap"),
            Self::ChecksumMismatch { path } => write!(f, "integrity checksum mismatch for {path}"),
            Self::FileTooLarge(path) => write!(f, "bundle file exceeds byte ceiling: {path}"),
            Self::InsufficientSpace {
                available,
                required,
            } => write!(
                f,
                "insufficient free space: available={available} B < required={required} B"
            ),
            Self::ReadOnlyFilesystem => write!(f, "target filesystem is mounted read-only"),
            Self::StageLockActive => {
                write!(f, "stage_lock is active: project load/overwrite blocked")
            }
            Self::InvalidCommitMarker => write!(f, "corrupted or unsafe B.commit WAL marker"),
            Self::InjectedFault(hook) => write!(f, "injected WAL fault hook triggered: {hook:?}"),
            Self::Cbor(err) => write!(f, "CBOR error: {err}"),
            Self::Io(kind) => write!(f, "I/O error: {kind:?}"),
        }
    }
}

impl std::error::Error for BundleError {}

impl From<CborError> for BundleError {
    fn from(err: CborError) -> Self {
        Self::Cbor(err)
    }
}

impl From<std::io::Error> for BundleError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err.kind())
    }
}

/// Injectable free-space query abstraction (`#![forbid(unsafe_code)]`).
pub trait FreeSpaceChecker {
    fn available_bytes(&self, path: &Path) -> Result<u64, BundleError>;
}

/// Free-space checker backed directly by a caller-supplied `statvfs` hook (zero subprocesses).
#[derive(Copy, Clone)]
pub struct HookFreeSpaceChecker(pub StatvfsHook);

impl FreeSpaceChecker for HookFreeSpaceChecker {
    fn available_bytes(&self, path: &Path) -> Result<u64, BundleError> {
        let probe_dir = existing_ancestor_dir(path)?;
        (self.0)(&probe_dir)
    }
}

/// Pure-safe OS free-space checker (fails closed if no source succeeds):
/// 1. Uses a registered zero-fork [`StatvfsHook`] (`sp16-hal-sys`) when installed.
/// 2. Uses absolute-path `/usr/bin/stat` or `/bin/stat` (never searching untrusted `$PATH`) for
///    exact kernel `f_bavail * f_frsize` after the read-only mount check.
/// 3. Falls back to zero-fork `/proc/self/mountinfo` + `/proc/meminfo` for `tmpfs`/`ramfs` mounts.
#[derive(Copy, Clone, Eq, PartialEq, Debug, Default)]
pub struct SystemFreeSpaceChecker;

impl FreeSpaceChecker for SystemFreeSpaceChecker {
    fn available_bytes(&self, path: &Path) -> Result<u64, BundleError> {
        let probe_dir = existing_ancestor_dir(path)?;
        if let Some(mount) = find_mount_info(&probe_dir) {
            if mount.read_only {
                return Err(BundleError::ReadOnlyFilesystem);
            }
        }
        if let Some(hook) = STATVFS_HOOK.get() {
            return hook(&probe_dir);
        }
        if let Some(bytes) = query_free_bytes_via_absolute_stat(&probe_dir) {
            return Ok(bytes);
        }
        if let Some(bytes) = query_free_bytes_via_proc_tmpfs(&probe_dir)? {
            return Ok(bytes);
        }
        Err(BundleError::Io(ErrorKind::Unsupported))
    }
}

fn existing_ancestor_dir(path: &Path) -> Result<PathBuf, BundleError> {
    let mut cur = path;
    loop {
        match fs::symlink_metadata(cur) {
            Ok(meta) if meta.file_type().is_dir() => return Ok(cur.to_path_buf()),
            Ok(_) => {}
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(BundleError::Io(e.kind())),
        }
        match cur.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => cur = parent,
            _ => return Ok(PathBuf::from(".")),
        }
    }
}

struct MountInfoMatch {
    fstype: String,
    read_only: bool,
    super_opts: String,
}

fn find_mount_info(dir: &Path) -> Option<MountInfoMatch> {
    let mountinfo = fs::read_to_string("/proc/self/mountinfo").ok()?;
    let canon = fs::canonicalize(dir).ok()?;
    find_mount_info_in(&mountinfo, &canon)
}

fn find_mount_info_in(mountinfo: &str, canon: &Path) -> Option<MountInfoMatch> {
    let mut best_len = 0usize;
    let mut best: Option<MountInfoMatch> = None;

    for line in mountinfo.lines() {
        let Some((pre, post)) = line.split_once(" - ") else {
            continue;
        };
        let pre_parts: Vec<&str> = pre.split_whitespace().collect();
        let post_parts: Vec<&str> = post.split_whitespace().collect();
        if pre_parts.len() < 6 || post_parts.len() < 3 {
            continue;
        }
        let mount_point = pre_parts[4].replace("\\040", " ");
        if canon.starts_with(Path::new(&mount_point)) && mount_point.len() >= best_len {
            best_len = mount_point.len();
            let ro = pre_parts[5].split(',').any(|o| o == "ro");
            best = Some(MountInfoMatch {
                fstype: post_parts[0].to_owned(),
                read_only: ro,
                super_opts: post_parts[2].to_owned(),
            });
        }
    }
    best
}

fn parse_meminfo_bytes(text: &str, key: &str) -> Option<u64> {
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix(key) {
            let kib = rest.split_whitespace().next()?.parse::<u64>().ok()?;
            return kib.checked_mul(1024);
        }
    }
    None
}

fn parse_mount_size_bytes(raw: &str) -> Option<u64> {
    let last = raw.as_bytes().last().copied();
    let (digits, mult) = match last {
        Some(b'k' | b'K') => (raw.get(..raw.len().saturating_sub(1))?, 1024u64),
        Some(b'm' | b'M') => (raw.get(..raw.len().saturating_sub(1))?, 1024u64 * 1024),
        Some(b'g' | b'G') => (
            raw.get(..raw.len().saturating_sub(1))?,
            1024u64 * 1024 * 1024,
        ),
        _ => (raw, 1u64),
    };
    digits.parse::<u64>().ok().and_then(|v| v.checked_mul(mult))
}

fn parse_mount_size_cap(raw: &str, mem_total: Option<u64>) -> Option<u64> {
    if let Some(pct_raw) = raw.strip_suffix('%') {
        let pct = pct_raw.parse::<u64>().ok()?;
        let total = mem_total?;
        return total.checked_mul(pct.min(100)).map(|v| v / 100);
    }
    parse_mount_size_bytes(raw)
}

fn query_free_bytes_from_proc(super_opts: &str, meminfo: &str) -> Option<u64> {
    let mem_avail = parse_meminfo_bytes(meminfo, "MemAvailable:");
    let mem_total = parse_meminfo_bytes(meminfo, "MemTotal:");
    let shmem = parse_meminfo_bytes(meminfo, "Shmem:").unwrap_or(0);
    let mut size_cap: Option<u64> = None;
    let mut has_size_opt = false;
    for opt in super_opts.split(',') {
        if let Some(raw_size) = opt.strip_prefix("size=") {
            has_size_opt = true;
            size_cap = parse_mount_size_cap(raw_size, mem_total);
        }
    }
    if !has_size_opt {
        size_cap = mem_total.map(|total| total / 2);
    }
    let capped = size_cap.map(|cap| cap.saturating_sub(shmem));
    match (mem_avail, capped) {
        (Some(a), Some(cap)) => Some(a.min(cap)),
        (Some(a), None) => Some(a),
        (None, Some(cap)) => Some(cap),
        (None, None) => None,
    }
}

fn query_free_bytes_via_proc_tmpfs(dir: &Path) -> Result<Option<u64>, BundleError> {
    let Some(m) = find_mount_info(dir) else {
        return Ok(None);
    };
    if m.read_only {
        return Err(BundleError::ReadOnlyFilesystem);
    }
    if m.fstype != "tmpfs" && m.fstype != "ramfs" {
        return Ok(None);
    }
    let meminfo = fs::read_to_string("/proc/meminfo").unwrap_or_default();
    Ok(query_free_bytes_from_proc(&m.super_opts, &meminfo))
}

fn query_free_bytes_via_absolute_stat(dir: &Path) -> Option<u64> {
    for bin in ["/usr/bin/stat", "/bin/stat"] {
        if !Path::new(bin).is_file() {
            continue;
        }
        let Ok(out) = ProcessCommand::new(bin)
            .arg("-f")
            .arg("-c")
            .arg("%a %S")
            .arg("--")
            .arg(dir)
            .output()
        else {
            continue;
        };
        if !out.status.success() {
            continue;
        }
        let text = core::str::from_utf8(&out.stdout).ok()?.trim();
        let mut parts = text.split_whitespace();
        let blocks = parts.next()?.parse::<u64>().ok()?;
        let block_size = parts.next()?.parse::<u64>().ok()?;
        if let Some(total) = blocks.checked_mul(block_size) {
            return Some(total);
        }
    }
    None
}

/// Deterministic mock free-space checker for unit and chaos tests.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct FixedFreeSpaceChecker {
    pub available_bytes: u64,
}

impl FixedFreeSpaceChecker {
    #[inline]
    pub const fn new(available_bytes: u64) -> Self {
        Self { available_bytes }
    }
}

impl FreeSpaceChecker for FixedFreeSpaceChecker {
    fn available_bytes(&self, _path: &Path) -> Result<u64, BundleError> {
        Ok(self.available_bytes)
    }
}

/// Enforces the `>= 256 MiB` (`EMMC_MIN_FREE_BYTES`) storage floor before any write (`Threat Model §2.3`).
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct FreeSpaceGuard {
    pub min_free_bytes: u64,
}

impl FreeSpaceGuard {
    #[inline]
    pub const fn new(min_free_bytes: u64) -> Self {
        Self { min_free_bytes }
    }

    pub fn check(
        &self,
        path: &Path,
        staged_bytes: u64,
        checker: &dyn FreeSpaceChecker,
    ) -> Result<u64, BundleError> {
        let available = checker.available_bytes(path)?;
        let required = self.min_free_bytes.saturating_add(staged_bytes);
        if available < required {
            return Err(BundleError::InsufficientSpace {
                available,
                required,
            });
        }
        Ok(available)
    }
}

impl Default for FreeSpaceGuard {
    fn default() -> Self {
        Self::new(EMMC_MIN_FREE_BYTES)
    }
}

/// Per-chunk integrity metadata stored in `manifest.cbor`.
#[derive(Clone, Eq, PartialEq, Debug)]
pub struct ChunkDigest {
    pub path: String,
    pub bytes: u64,
    pub crc32c: u32,
    pub sha256: String,
}

/// Canonical `.sixteen` CBOR v2 bundle manifest (`manifest.cbor`).
#[derive(Clone, Eq, PartialEq, Debug)]
pub struct BundleManifest {
    pub format_version: u64,
    pub project_name: String,
    pub created_unix_ms: u64,
    pub saved_unix_ms: u64,
    pub chunks: Vec<ChunkDigest>,
    pub sha256_tree: String,
}

/// Outcome of pre-read WAL recovery (`AtomicFs::recover`).
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum RecoveryOutcome {
    NoAction,
    RolledForward,
    CleanedAfterCommit,
    QuarantinedStaging,
    RestoredFromOld,
    TornRenameQuarantined,
}

/// Structured report from `AtomicFs::recover`.
#[derive(Clone, Eq, PartialEq, Debug)]
pub struct RecoveryReport {
    pub outcome: RecoveryOutcome,
    pub orphan_paths: Vec<PathBuf>,
    pub needs_disk_check: bool,
}

/// Result of `AtomicFs::load_bundle`.
#[derive(Clone, Debug)]
pub struct LoadedBundle {
    pub model: AppModel,
    pub manifest: BundleManifest,
    pub recovery: RecoveryReport,
}

#[derive(Clone, Eq, PartialEq, Debug)]
struct CommitMarker {
    manifest_crc32c: u32,
    manifest_sha256: String,
}

#[derive(Clone, Debug)]
struct BundlePaths {
    parent: PathBuf,
    live: PathBuf,
    staging: PathBuf,
    old: PathBuf,
    commit_marker: PathBuf,
}

impl BundlePaths {
    fn from_live(bundle_path: &Path) -> Result<Self, BundleError> {
        validate_bundle_path(bundle_path)?;
        let parent = match bundle_path.parent() {
            Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
            _ => PathBuf::from("."),
        };
        let Some(base_name) = bundle_path.file_name() else {
            return Err(BundleError::InvalidPath);
        };
        let mut staging_name = base_name.to_os_string();
        staging_name.push(".staging");
        let mut old_name = base_name.to_os_string();
        old_name.push(".old");
        let mut commit_name = base_name.to_os_string();
        commit_name.push(".B.commit");

        Ok(Self {
            staging: parent.join(staging_name),
            old: parent.join(old_name),
            commit_marker: parent.join(commit_name),
            live: bundle_path.to_path_buf(),
            parent,
        })
    }

    fn next_orphan_path(&self) -> Result<PathBuf, BundleError> {
        let Some(base_name) = self.live.file_name() else {
            return Err(BundleError::InvalidPath);
        };
        let ts = now_unix_ms();
        for _ in 0..1024u32 {
            let seq = ORPHAN_SEQ.fetch_add(1, Ordering::Relaxed);
            let mut orphan_name = base_name.to_os_string();
            orphan_name.push(format!(".B.orphan-{ts}-{seq:04}"));
            let candidate = self.parent.join(orphan_name);
            if fs::symlink_metadata(&candidate).is_err() {
                return Ok(candidate);
            }
        }
        Err(BundleError::Io(ErrorKind::AlreadyExists))
    }
}

/// Validates a bundle path against traversal (`..`), NUL bytes, missing filenames,
/// symlinks, stock Pioneer directories, and `ZERO-FLASH` / system prefixes (`/dev`, `/sys`, `/proc`).
pub fn validate_bundle_path(path: &Path) -> Result<(), BundleError> {
    if path.as_os_str().is_empty() {
        return Err(BundleError::InvalidPath);
    }
    if path.as_os_str().as_encoded_bytes().contains(&0) {
        return Err(BundleError::InvalidPath);
    }
    if path.file_name().is_none() {
        return Err(BundleError::InvalidPath);
    }

    let mut is_root = false;
    let mut first_normal_checked = false;
    let mut prefix = PathBuf::new();
    let mut deepest_existing: Option<PathBuf> = None;

    for comp in path.components() {
        match comp {
            Component::ParentDir => return Err(BundleError::InvalidPath),
            Component::RootDir => {
                is_root = true;
                prefix.push(comp.as_os_str());
            }
            Component::Normal(seg) => {
                if is_root && !first_normal_checked {
                    first_normal_checked = true;
                    if seg == "dev" || seg == "sys" || seg == "proc" {
                        return Err(BundleError::ForbiddenPath);
                    }
                }
                let lower = seg.to_string_lossy().to_ascii_lowercase();
                if lower == "pioneer dj sampler" || lower.starts_with("pione~") {
                    return Err(BundleError::ForbiddenPath);
                }
                prefix.push(seg);
                if let Ok(meta) = fs::symlink_metadata(&prefix) {
                    if meta.file_type().is_symlink() {
                        return Err(BundleError::SymlinkNotAllowed);
                    }
                    deepest_existing = Some(prefix.clone());
                }
            }
            Component::CurDir | Component::Prefix(_) => {
                prefix.push(comp.as_os_str());
            }
        }
    }

    if let Some(ancestor) = deepest_existing {
        if let Ok(canon) = fs::canonicalize(&ancestor) {
            if canon.starts_with("/dev") || canon.starts_with("/sys") || canon.starts_with("/proc")
            {
                return Err(BundleError::ForbiddenPath);
            }
            for comp in canon.components() {
                if let Component::Normal(seg) = comp {
                    let lower = seg.to_string_lossy().to_ascii_lowercase();
                    if lower == "pioneer dj sampler" || lower.starts_with("pione~") {
                        return Err(BundleError::ForbiddenPath);
                    }
                }
            }
        }
    }

    Ok(())
}

/// Validates a plain single filename segment (no traversal, separators, or NUL).
fn is_plain_segment(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains('\0')
}

/// Validates a relative sample/asset path stored inside project metadata.
pub fn is_safe_rel_asset_path(path: &str) -> bool {
    if path.is_empty()
        || path.len() > 512
        || path.starts_with('/')
        || path.starts_with('\\')
        || path.contains('\0')
        || path.contains('\\')
    {
        return false;
    }
    for seg in path.split('/') {
        if !is_plain_segment(seg) {
            return false;
        }
    }
    true
}

/// Rejects any bundle directory containing legacy `rack-*.cbor` files (`SchemaConflict`).
pub fn check_no_legacy_rack_files(dir: &Path) -> Result<(), BundleError> {
    let entries = fs::read_dir(dir)?;
    for entry_res in entries {
        let entry = entry_res?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let lower = name.to_ascii_lowercase();
        if lower.starts_with("rack-") && lower.ends_with(".cbor") {
            return Err(BundleError::SchemaConflict(name));
        }
    }
    Ok(())
}

/// Checks `/proc/self/mountinfo` (when available on Linux) to refuse writes to read-only mounts.
pub fn check_not_readonly_mount(path: &Path) -> Result<(), BundleError> {
    let Ok(mountinfo) = fs::read_to_string("/proc/self/mountinfo") else {
        return Ok(());
    };
    let Ok(anchor) = existing_ancestor_dir(path) else {
        return Ok(());
    };
    let Ok(canon) = fs::canonicalize(&anchor) else {
        return Ok(());
    };

    let mut best_len: usize = 0;
    let mut best_ro = false;
    for line in mountinfo.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 6 {
            continue;
        }
        let mount_point = parts[4].replace("\\040", " ");
        let mount_path = Path::new(&mount_point);
        if canon.starts_with(mount_path) {
            let len = mount_point.len();
            if len >= best_len {
                best_len = len;
                let opts = parts[5];
                best_ro = opts.split(',').any(|opt| opt == "ro");
            }
        }
    }

    if best_ro {
        Err(BundleError::ReadOnlyFilesystem)
    } else {
        Ok(())
    }
}

/// FAT32-safe 6-phase `B.commit` WAL controller for `.sixteen` CBOR v2 bundles.
pub struct AtomicFs {
    guard: FreeSpaceGuard,
    checker: Box<dyn FreeSpaceChecker>,
}

impl fmt::Debug for AtomicFs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AtomicFs")
            .field("guard", &self.guard)
            .finish()
    }
}

impl Default for AtomicFs {
    fn default() -> Self {
        Self::new()
    }
}

impl AtomicFs {
    pub fn new() -> Self {
        Self {
            guard: FreeSpaceGuard::default(),
            checker: Box::new(SystemFreeSpaceChecker),
        }
    }

    pub fn with_checker(guard: FreeSpaceGuard, checker: Box<dyn FreeSpaceChecker>) -> Self {
        Self { guard, checker }
    }

    /// Pre-read WAL recovery (`Threat Model §2.4`): MUST execute BEFORE `carry_over()`
    /// and BEFORE `load_bundle()`.
    ///
    /// - If `B.commit` exists, completes the committed transition (or quarantines any
    ///   torn/corrupted `.staging` to `B.orphan-*` without deleting live clusters).
    /// - If `B.commit` does not exist, quarantines any partial `.staging` or stray `.old`
    ///   to `B.orphan-*` (NEVER silently deleting user artifacts) and restores `.old` -> live
    ///   if live is missing.
    pub fn recover(bundle_path: &Path) -> Result<RecoveryReport, BundleError> {
        let paths = BundlePaths::from_live(bundle_path)?;
        let commit_exists = path_exists_no_symlink(&paths.commit_marker)?;
        let staging_exists = path_exists_no_symlink(&paths.staging)?;
        let live_exists = path_exists_no_symlink(&paths.live)?;
        let old_exists = path_exists_no_symlink(&paths.old)?;

        let mut orphan_paths = Vec::new();
        let mut needs_disk_check = false;

        if commit_exists {
            let marker = read_and_parse_commit_marker(&paths.commit_marker);
            let marker_ok = marker.as_ref().ok();

            if staging_exists && !live_exists {
                let staging_matches = marker_ok
                    .is_some_and(|m| verify_bundle_dir_matches_marker(&paths.staging, m).is_ok());
                if staging_matches {
                    fs::rename(&paths.staging, &paths.live)?;
                    sync_dir(&paths.parent)?;
                    let _ = fs::remove_file(&paths.commit_marker);
                    if old_exists {
                        let _ = fs::remove_dir_all(&paths.old);
                    }
                    sync_dir(&paths.parent)?;
                    return Ok(RecoveryReport {
                        outcome: RecoveryOutcome::RolledForward,
                        orphan_paths,
                        needs_disk_check,
                    });
                }

                // Corrupted or mismatched staging: quarantine (never delete) and restore .old.
                let orphan = paths.next_orphan_path()?;
                fs::rename(&paths.staging, &orphan)?;
                orphan_paths.push(orphan);
                remove_commit_marker_and_sync(&paths)?;
                let mut outcome = RecoveryOutcome::QuarantinedStaging;
                if old_exists {
                    fs::rename(&paths.old, &paths.live)?;
                    sync_dir(&paths.parent)?;
                    outcome = RecoveryOutcome::RestoredFromOld;
                }
                return Ok(RecoveryReport {
                    outcome,
                    orphan_paths,
                    needs_disk_check,
                });
            }

            if staging_exists && live_exists {
                let live_matches = marker_ok
                    .is_some_and(|m| verify_bundle_dir_matches_marker(&paths.live, m).is_ok());
                let staging_matches = marker_ok
                    .is_some_and(|m| verify_bundle_dir_matches_marker(&paths.staging, m).is_ok());

                if live_matches {
                    // FAT32 torn rename on Phase 5: BOTH staging and live exist with new manifest!
                    // NEVER call remove_dir_all on staging (shared cluster chain risk).
                    let orphan = paths.next_orphan_path()?;
                    fs::rename(&paths.staging, &orphan)?;
                    orphan_paths.push(orphan);
                    needs_disk_check = true;
                    if old_exists {
                        let old_orphan = paths.next_orphan_path()?;
                        fs::rename(&paths.old, &old_orphan)?;
                        orphan_paths.push(old_orphan);
                    }
                    let _ = fs::remove_file(&paths.commit_marker);
                    sync_dir(&paths.parent)?;
                    return Ok(RecoveryReport {
                        outcome: RecoveryOutcome::TornRenameQuarantined,
                        orphan_paths,
                        needs_disk_check,
                    });
                }

                if staging_matches {
                    if old_exists {
                        // Torn rename on Phase 4: both live and old exist! Rename-only quarantine.
                        let live_orphan = paths.next_orphan_path()?;
                        fs::rename(&paths.live, &live_orphan)?;
                        orphan_paths.push(live_orphan);
                        fs::rename(&paths.staging, &paths.live)?;
                        let old_orphan = paths.next_orphan_path()?;
                        fs::rename(&paths.old, &old_orphan)?;
                        orphan_paths.push(old_orphan);
                        needs_disk_check = true;
                        let _ = fs::remove_file(&paths.commit_marker);
                        sync_dir(&paths.parent)?;
                        return Ok(RecoveryReport {
                            outcome: RecoveryOutcome::TornRenameQuarantined,
                            orphan_paths,
                            needs_disk_check,
                        });
                    }
                    // Clean interrupt right after Phase 3 (B.commit synced, before Phase 4 rename).
                    fs::rename(&paths.live, &paths.old)?;
                    sync_dir(&paths.parent)?;
                    fs::rename(&paths.staging, &paths.live)?;
                    sync_dir(&paths.parent)?;
                    let _ = fs::remove_file(&paths.commit_marker);
                    let _ = fs::remove_dir_all(&paths.old);
                    sync_dir(&paths.parent)?;
                    return Ok(RecoveryReport {
                        outcome: RecoveryOutcome::RolledForward,
                        orphan_paths,
                        needs_disk_check,
                    });
                }

                // Neither matches: quarantine staging to orphan and preserve live.
                let orphan = paths.next_orphan_path()?;
                fs::rename(&paths.staging, &orphan)?;
                orphan_paths.push(orphan);
                let _ = fs::remove_file(&paths.commit_marker);
                sync_dir(&paths.parent)?;
                return Ok(RecoveryReport {
                    outcome: RecoveryOutcome::QuarantinedStaging,
                    orphan_paths,
                    needs_disk_check,
                });
            }

            if !staging_exists && live_exists {
                // Clean interrupt after Phase 5 (live installed, B.commit/.old still present).
                // ALWAYS verify live against the B.commit marker BEFORE deleting B.commit or .old.
                let live_matches_marker = marker_ok
                    .is_some_and(|m| verify_bundle_dir_matches_marker(&paths.live, m).is_ok());
                if live_matches_marker {
                    let _ = fs::remove_file(&paths.commit_marker);
                    if old_exists {
                        let _ = fs::remove_dir_all(&paths.old);
                    }
                    sync_dir(&paths.parent)?;
                    return Ok(RecoveryReport {
                        outcome: RecoveryOutcome::CleanedAfterCommit,
                        orphan_paths,
                        needs_disk_check,
                    });
                }

                // Live failed B.commit marker verification: quarantine the corrupt live tree
                // (never delete live clusters) and restore valid `.old` if present.
                let live_orphan = paths.next_orphan_path()?;
                fs::rename(&paths.live, &live_orphan)?;
                orphan_paths.push(live_orphan);
                needs_disk_check = true;
                remove_commit_marker_and_sync(&paths)?;
                let outcome = if old_exists {
                    fs::rename(&paths.old, &paths.live)?;
                    sync_dir(&paths.parent)?;
                    RecoveryOutcome::RestoredFromOld
                } else {
                    RecoveryOutcome::QuarantinedStaging
                };
                return Ok(RecoveryReport {
                    outcome,
                    orphan_paths,
                    needs_disk_check,
                });
            }

            // !staging_exists && !live_exists
            if old_exists {
                remove_commit_marker_and_sync(&paths)?;
                fs::rename(&paths.old, &paths.live)?;
                sync_dir(&paths.parent)?;
                return Ok(RecoveryReport {
                    outcome: RecoveryOutcome::RestoredFromOld,
                    orphan_paths,
                    needs_disk_check,
                });
            }

            let _ = fs::remove_file(&paths.commit_marker);
            sync_dir(&paths.parent)?;
            return Ok(RecoveryReport {
                outcome: RecoveryOutcome::CleanedAfterCommit,
                orphan_paths,
                needs_disk_check,
            });
        }

        // No B.commit marker present: any leftover .staging is uncommitted -> quarantine to B.orphan-*!
        let mut outcome = RecoveryOutcome::NoAction;
        if staging_exists {
            let orphan = paths.next_orphan_path()?;
            fs::rename(&paths.staging, &orphan)?;
            orphan_paths.push(orphan);
            outcome = RecoveryOutcome::QuarantinedStaging;
        }
        if !live_exists && old_exists {
            fs::rename(&paths.old, &paths.live)?;
            outcome = RecoveryOutcome::RestoredFromOld;
        } else if live_exists && old_exists {
            let old_orphan = paths.next_orphan_path()?;
            fs::rename(&paths.old, &old_orphan)?;
            orphan_paths.push(old_orphan);
            if outcome == RecoveryOutcome::NoAction {
                outcome = RecoveryOutcome::QuarantinedStaging;
            }
        }
        if outcome != RecoveryOutcome::NoAction {
            sync_dir(&paths.parent)?;
        }

        Ok(RecoveryReport {
            outcome,
            orphan_paths,
            needs_disk_check,
        })
    }

    /// Saves `model` into `<bundle_path>` using the full 6-phase `B.commit` WAL protocol.
    pub fn save_bundle(
        &self,
        model: &AppModel,
        bundle_path: &Path,
    ) -> Result<BundleManifest, BundleError> {
        self.save_bundle_with_fault(model, bundle_path, FaultHook::None)
    }

    /// Saves `model` into `<bundle_path>` and records the saved bundle origin (canonical path +
    /// `manifest.cbor` SHA-256) on `model`, clearing `dirty_scenes_mask` so subsequent saves to
    /// this exact unmodified bundle can safely reuse clean `scene-XX.cbor` chunks.
    pub fn save_bundle_and_mark(
        &self,
        model: &mut AppModel,
        bundle_path: &Path,
    ) -> Result<BundleManifest, BundleError> {
        let saved_state_id = model.undo_log().state_id();
        let (manifest, manifest_sha) =
            self.save_bundle_with_fault_inner(model, bundle_path, FaultHook::None)?;
        model.mark_saved_bundle_at(bundle_path, manifest_sha, saved_state_id);
        Ok(manifest)
    }

    /// Saves `model` into `<bundle_path>` with an optional deterministic `FaultHook` for
    /// power-cut crash recovery testing.
    pub fn save_bundle_with_fault(
        &self,
        model: &AppModel,
        bundle_path: &Path,
        fault: FaultHook,
    ) -> Result<BundleManifest, BundleError> {
        self.save_bundle_with_fault_inner(model, bundle_path, fault)
            .map(|(manifest, _)| manifest)
    }

    fn save_bundle_with_fault_inner(
        &self,
        model: &AppModel,
        bundle_path: &Path,
        fault: FaultHook,
    ) -> Result<(BundleManifest, [u8; 32]), BundleError> {
        if model.pro_dj_link().stage_lock {
            return Err(BundleError::StageLockActive);
        }
        let paths = BundlePaths::from_live(bundle_path)?;

        // Check parent dir exists and is not read-only.
        if !paths.parent.exists() {
            fs::create_dir_all(&paths.parent)?;
        }
        check_not_readonly_mount(&paths.parent)?;

        // Step 0: MANDATORY pre-read recover() BEFORE any carry_over() or staging!
        let _ = Self::recover(&paths.live)?;

        // Verify live path (if present) is a real directory, not a symlink or regular file,
        // and does not contain forbidden legacy rack-*.cbor files.
        let live_exists = path_exists_no_symlink(&paths.live)?;
        if live_exists {
            let meta = fs::symlink_metadata(&paths.live)?;
            if !meta.file_type().is_dir() {
                return Err(BundleError::NotADirectory);
            }
            check_no_legacy_rack_files(&paths.live)?;
        }

        // Load existing live manifest + exact SHA-256 digest (when present).
        // Council #48 P0-2: ONLY permit incremental scene hardlink reuse when `model`'s
        // `loaded_bundle_origin` matches BOTH the canonical destination path AND the exact
        // destination `manifest.cbor` SHA-256! Otherwise force writing ALL 16 scenes (`0xFFFF`).
        let (prev_manifest, prev_manifest_sha): (Option<BundleManifest>, Option<[u8; 32]>) =
            if live_exists {
                match read_regular_file_capped(
                    &paths.live.join("manifest.cbor"),
                    MAX_MANIFEST_BYTES,
                ) {
                    Ok(raw) => match decode_manifest_cbor(&raw) {
                        Ok(m) => (Some(m), Some(sha256(&raw))),
                        Err(_) => (None, None),
                    },
                    Err(_) => (None, None),
                }
            } else {
                (None, None)
            };

        let origin_matches = if live_exists {
            match (model.loaded_bundle_origin(), prev_manifest_sha) {
                (Some((origin_path, origin_sha)), Some(dest_sha)) => {
                    let dest_canon =
                        fs::canonicalize(&paths.live).unwrap_or_else(|_| paths.live.clone());
                    dest_canon == origin_path && dest_sha == origin_sha
                }
                _ => false,
            }
        } else {
            false
        };

        // Encode all canonical CBOR chunks in memory before touching disk (reusing clean scenes
        // strictly when origin matches destination bundle + manifest digest).
        let now_ms = now_unix_ms();
        let created_ms = if model.created_unix_ms() > 0 {
            model.created_unix_ms()
        } else {
            now_ms
        };
        let saved_ms = now_ms.max(created_ms);
        let effective_dirty_mask = if origin_matches {
            model.dirty_scenes_mask()
        } else {
            u16::MAX
        };

        let project_bytes = encode_project_cbor(model)?;
        let external_clap_states = collect_external_clap_states(model)?;

        enum SceneStagePlan {
            Fresh {
                fname: String,
                bytes: Vec<u8>,
                digest: ChunkDigest,
            },
            ReuseClean {
                fname: String,
                src_path: PathBuf,
                digest: ChunkDigest,
            },
        }

        let mut scene_plans: Vec<SceneStagePlan> = Vec::with_capacity(RACK_COUNT);
        for rack_idx in 0..RACK_COUNT {
            let fname = scene_filename(rack_idx);
            let is_clean = (effective_dirty_mask & (1u16 << rack_idx)) == 0;
            let reused = if is_clean && live_exists && origin_matches {
                prev_manifest
                    .as_ref()
                    .and_then(|m| m.chunks.iter().find(|c| c.path == fname))
                    .and_then(|digest| {
                        let src_path = paths.live.join(&fname);
                        let raw = read_regular_file_capped(&src_path, MAX_CHUNK_BYTES).ok()?;
                        if raw.len() as u64 == digest.bytes
                            && crc32c(&raw) == digest.crc32c
                            && sha256_hex(&raw) == digest.sha256
                        {
                            Some((src_path, digest.clone()))
                        } else {
                            None
                        }
                    })
            } else {
                None
            };

            if let Some((src_path, digest)) = reused {
                scene_plans.push(SceneStagePlan::ReuseClean {
                    fname,
                    src_path,
                    digest,
                });
            } else {
                let bytes = encode_scene_cbor(rack_idx, &model.racks()[rack_idx])?;
                let digest = ChunkDigest {
                    path: fname.clone(),
                    bytes: bytes.len() as u64,
                    crc32c: crc32c(&bytes),
                    sha256: sha256_hex(&bytes),
                };
                scene_plans.push(SceneStagePlan::Fresh {
                    fname,
                    bytes,
                    digest,
                });
            }
        }

        let mut chunks: Vec<ChunkDigest> = Vec::with_capacity(1 + RACK_COUNT);
        chunks.push(ChunkDigest {
            path: "project.cbor".to_owned(),
            bytes: project_bytes.len() as u64,
            crc32c: crc32c(&project_bytes),
            sha256: sha256_hex(&project_bytes),
        });
        for plan in &scene_plans {
            match plan {
                SceneStagePlan::Fresh { digest, .. }
                | SceneStagePlan::ReuseClean { digest, .. } => chunks.push(digest.clone()),
            }
        }

        let sha256_tree = compute_sha256_tree(&chunks);
        let manifest = BundleManifest {
            format_version: BUNDLE_FORMAT_VERSION,
            project_name: model.project_name().to_owned(),
            created_unix_ms: created_ms,
            saved_unix_ms: saved_ms,
            chunks,
            sha256_tree,
        };
        let manifest_bytes = encode_manifest_cbor(&manifest)?;
        let manifest_sha_bytes = sha256(&manifest_bytes);

        // Compute total staged size (CBOR chunks + carried-over subdirs + source .prj) and enforce FreeSpaceGuard.
        let carry_over_bytes = if live_exists {
            measure_carry_over_bytes(&paths.live)?
        } else {
            0
        };
        let source_prj_bytes = model
            .source_prj_bytes()
            .map(|b| b.len() as u64)
            .unwrap_or(0);
        let cbor_bytes: u64 = (manifest_bytes.len() as u64)
            .saturating_add(project_bytes.len() as u64)
            .saturating_add(
                scene_plans
                    .iter()
                    .map(|p| match p {
                        SceneStagePlan::Fresh { digest, .. }
                        | SceneStagePlan::ReuseClean { digest, .. } => digest.bytes,
                    })
                    .fold(0u64, u64::saturating_add),
            );
        let external_clap_bytes = external_clap_states
            .values()
            .map(|bytes| bytes.len() as u64)
            .fold(0u64, u64::saturating_add);
        let staged_bytes = cbor_bytes
            .saturating_add(carry_over_bytes)
            .saturating_add(source_prj_bytes)
            .saturating_add(external_clap_bytes);
        let _ = self
            .guard
            .check(&paths.parent, staged_bytes, self.checker.as_ref())?;

        // -------------------------------------------------------------------
        // Phase 1: STAGE into <name>.sixteen.staging + hardlink/copy carry_over
        // -------------------------------------------------------------------
        fs::create_dir(&paths.staging)?;
        for sub in BUNDLE_SUBDIRS {
            fs::create_dir(paths.staging.join(sub))?;
        }

        let mut written_files: Vec<PathBuf> = Vec::with_capacity(2 + RACK_COUNT);
        let project_dst = paths.staging.join("project.cbor");
        write_new_file(&project_dst, &project_bytes)?;
        written_files.push(project_dst);

        for plan in &scene_plans {
            match plan {
                SceneStagePlan::Fresh { fname, bytes, .. } => {
                    let dst = paths.staging.join(fname);
                    write_new_file(&dst, bytes)?;
                    written_files.push(dst);
                }
                SceneStagePlan::ReuseClean {
                    fname, src_path, ..
                } => {
                    let dst = paths.staging.join(fname);
                    hardlink_or_copy_verified(src_path, &dst, fname)?;
                    written_files.push(dst);
                }
            }
        }

        let manifest_dst = paths.staging.join("manifest.cbor");
        write_new_file(&manifest_dst, &manifest_bytes)?;
        written_files.push(manifest_dst);

        if live_exists {
            carry_over_subdirs(&paths.live, &paths.staging, &mut written_files)?;
        }
        for (fname, &bytes) in &external_clap_states {
            let dst = paths.staging.join("plugins").join(fname);
            match fs::symlink_metadata(&dst) {
                Ok(meta) => {
                    if meta.file_type().is_symlink() {
                        return Err(BundleError::SymlinkNotAllowed);
                    }
                    if !meta.file_type().is_file() {
                        return Err(BundleError::NotARegularFile);
                    }
                    let existing = read_regular_file_capped(&dst, MAX_CLAP_OPAQUE_STATE_BYTES)?;
                    if existing != bytes {
                        fs::remove_file(&dst)?;
                        write_new_file(&dst, bytes)?;
                    }
                }
                Err(err) if err.kind() == ErrorKind::NotFound => {
                    write_new_file(&dst, bytes)?;
                }
                Err(err) => return Err(BundleError::from(err)),
            }
            written_files.push(dst);
        }

        // Preserve original imported Pioneer `.prj` under `source/original.prj`.
        if let Some(raw_prj) = model.source_prj_bytes() {
            let src_prj_dst = paths.staging.join("source").join("original.prj");
            if path_exists_no_symlink(&src_prj_dst)? {
                if !origin_matches {
                    fs::remove_file(&src_prj_dst)?;
                    write_new_file(&src_prj_dst, raw_prj)?;
                    written_files.push(src_prj_dst);
                }
            } else {
                write_new_file(&src_prj_dst, raw_prj)?;
                written_files.push(src_prj_dst);
            }
        }

        if fault == FaultHook::FailAfterPhase1Stage {
            return Err(BundleError::InjectedFault(FaultHook::FailAfterPhase1Stage));
        }

        // -------------------------------------------------------------------
        // Phase 2: SYNC every staged file + staging subdirs + staging dir + parent
        // -------------------------------------------------------------------
        for file_path in &written_files {
            let f = File::open(file_path)?;
            f.sync_all()?;
        }
        for sub in BUNDLE_SUBDIRS {
            sync_tree_dirs(&paths.staging.join(sub))?;
        }
        sync_dir(&paths.staging)?;
        sync_dir(&paths.parent)?;

        if fault == FaultHook::FailAfterPhase2Sync {
            return Err(BundleError::InjectedFault(FaultHook::FailAfterPhase2Sync));
        }

        // -------------------------------------------------------------------
        // Phase 3: Write & fsync <name>.sixteen.B.commit marker
        // -------------------------------------------------------------------
        let marker = CommitMarker {
            manifest_crc32c: crc32c(&manifest_bytes),
            manifest_sha256: sha256_hex(&manifest_bytes),
        };
        write_commit_marker(&paths.commit_marker, &marker)?;
        sync_dir(&paths.parent)?;

        if fault == FaultHook::FailAfterPhase3CommitMarker {
            return Err(BundleError::InjectedFault(
                FaultHook::FailAfterPhase3CommitMarker,
            ));
        }

        // -------------------------------------------------------------------
        // Phase 4: Rename live <name>.sixteen -> <name>.sixteen.old
        // -------------------------------------------------------------------
        if live_exists {
            fs::rename(&paths.live, &paths.old)?;
            sync_dir(&paths.parent)?;
        }

        if fault == FaultHook::FailAfterPhase4RenameOld {
            return Err(BundleError::InjectedFault(
                FaultHook::FailAfterPhase4RenameOld,
            ));
        }

        // -------------------------------------------------------------------
        // Phase 5: Rename <name>.sixteen.staging -> <name>.sixteen + fsync(parent)
        // -------------------------------------------------------------------
        fs::rename(&paths.staging, &paths.live)?;
        sync_dir(&paths.parent)?;

        if fault == FaultHook::FailAfterPhase5RenameNew {
            return Err(BundleError::InjectedFault(
                FaultHook::FailAfterPhase5RenameNew,
            ));
        }

        // -------------------------------------------------------------------
        // Phase 6: Verify live manifest, remove B.commit + remove .old
        // -------------------------------------------------------------------
        verify_bundle_dir_matches_marker(&paths.live, &marker)?;
        fs::remove_file(&paths.commit_marker)?;
        if path_exists_no_symlink(&paths.old)? {
            fs::remove_dir_all(&paths.old)?;
        }
        sync_dir(&paths.parent)?;

        Ok((manifest, manifest_sha_bytes))
    }

    /// Recovers any pending WAL state and strictly loads & verifies a `.sixteen` CBOR v2 bundle.
    pub fn load_bundle(bundle_path: &Path) -> Result<LoadedBundle, BundleError> {
        let paths = BundlePaths::from_live(bundle_path)?;

        // Mandatory pre-read recovery BEFORE reading any bundle files.
        let recovery = Self::recover(&paths.live)?;

        if !path_exists_no_symlink(&paths.live)? {
            return Err(BundleError::Io(ErrorKind::NotFound));
        }
        let meta = fs::symlink_metadata(&paths.live)?;
        if !meta.file_type().is_dir() {
            return Err(BundleError::NotADirectory);
        }

        let manifest_path = paths.live.join("manifest.cbor");
        let manifest_bytes = read_regular_file_capped(&manifest_path, MAX_MANIFEST_BYTES)?;
        let manifest_sha256 = sha256(&manifest_bytes);

        // Detect legacy `.sixteen` CBOR v1 bundle (format_version == 1) and migrate read-only.
        if let Err(BundleError::UnsupportedFormatVersion(1)) = decode_manifest_cbor(&manifest_bytes)
        {
            let v1_manifest = decode_v1_manifest_cbor(&manifest_bytes, &paths.live)?;
            let mut model = import_v1_bundle_readonly(&paths.live)?;
            model.mark_all_scenes_dirty();
            let manifest = BundleManifest {
                format_version: 1,
                project_name: v1_manifest.project_name.clone(),
                created_unix_ms: v1_manifest.created_unix_ms,
                saved_unix_ms: v1_manifest.saved_unix_ms,
                chunks: Vec::new(),
                sha256_tree: String::new(),
            };
            return Ok(LoadedBundle {
                model,
                manifest,
                recovery,
            });
        }

        // v2 path: strict schema guard rejects ANY legacy rack-*.cbor.
        check_no_legacy_rack_files(&paths.live)?;

        let manifest = decode_manifest_cbor(&manifest_bytes)?;

        // Verify required chunk coverage (project.cbor + scene-01..16.cbor) and integrity digests.
        let mut expected_paths: Vec<String> = Vec::with_capacity(1 + RACK_COUNT);
        expected_paths.push("project.cbor".to_owned());
        for r in 0..RACK_COUNT {
            expected_paths.push(scene_filename(r));
        }

        let mut verified_chunks: Vec<(String, Vec<u8>)> = Vec::with_capacity(expected_paths.len());
        for expected in &expected_paths {
            let Some(digest) = manifest.chunks.iter().find(|c| &c.path == expected) else {
                return Err(BundleError::MissingFile(expected.clone()));
            };
            let chunk_path = paths.live.join(expected);
            let raw = read_regular_file_capped(&chunk_path, MAX_CHUNK_BYTES)?;
            if raw.len() as u64 != digest.bytes
                || crc32c(&raw) != digest.crc32c
                || sha256_hex(&raw) != digest.sha256
            {
                return Err(BundleError::ChecksumMismatch {
                    path: expected.clone(),
                });
            }
            verified_chunks.push((expected.clone(), raw));
        }

        // Verify manifest tree digest matches chunk list.
        if compute_sha256_tree(&manifest.chunks) != manifest.sha256_tree {
            return Err(BundleError::ChecksumMismatch {
                path: "manifest.cbor".to_owned(),
            });
        }

        // Decode project.cbor and scene-01.cbor..scene-16.cbor into AppModel.
        let project_raw = &verified_chunks[0].1;
        let mut project_data = decode_project_cbor_with_dir(project_raw, Some(&paths.live))?;

        // Restore preserved `source/original.prj` if present (non-symlink, <= 64 MiB).
        let src_prj = paths.live.join("source").join("original.prj");
        if path_exists_no_symlink(&src_prj)? {
            let meta = fs::symlink_metadata(&src_prj)?;
            if meta.file_type().is_file() {
                let raw = read_regular_file_capped(&src_prj, PRJ_MAX_INFLATE_BYTES)?;
                project_data.source_prj_bytes = Some(raw);
            }
        }

        let mut racks_vec: Vec<RackModel> = Vec::with_capacity(RACK_COUNT);
        for rack_idx in 0..RACK_COUNT {
            let scene_raw = &verified_chunks[1 + rack_idx].1;
            let rack = decode_scene_cbor(rack_idx, scene_raw)?;
            racks_vec.push(rack);
        }

        let mut model = AppModel::from_loaded_bundle(
            manifest.project_name.clone(),
            manifest.created_unix_ms,
            manifest.saved_unix_ms,
            project_data,
            racks_vec,
        );
        let canon_live = fs::canonicalize(&paths.live).unwrap_or_else(|_| paths.live.clone());
        model.set_loaded_bundle_origin(Some((canon_live, manifest_sha256)));

        Ok(LoadedBundle {
            model,
            manifest,
            recovery,
        })
    }

    /// Loads a `.sixteen` CBOR v2 bundle into `model`, refusing with `BundleError::StageLockActive`
    /// if `model.pro_dj_link().stage_lock == true` before touching disk or mutating `model`.
    pub fn load_bundle_into(
        model: &mut AppModel,
        bundle_path: &Path,
    ) -> Result<LoadedBundle, BundleError> {
        if model.pro_dj_link().stage_lock {
            return Err(BundleError::StageLockActive);
        }
        let loaded = Self::load_bundle(bundle_path)?;
        model
            .try_replace_project(loaded.model.clone())
            .map_err(|_| BundleError::StageLockActive)?;
        Ok(loaded)
    }

    /// Strictly read-only migration import of a legacy `.sixteen` CBOR v1 bundle (`format_version == 1`).
    pub fn import_v1_bundle_readonly(dir: &Path) -> Result<AppModel, BundleError> {
        import_v1_bundle_readonly(dir)
    }
}

// ===========================================================================
// Crash-Loop `ResumeState` Quarantine (`resuming/` + `crashed/`)
// ===========================================================================

/// Persisted crash-loop guard record stored at `<state_root>/resuming/resume.cbor`.
#[derive(Clone, Eq, PartialEq, Debug)]
pub struct ResumeState {
    pub project_path: String,
    pub crash_count: u32,
    pub started_unix_ms: u64,
}

/// Decision returned by [`ResumeGuard::begin_session`] on startup.
#[derive(Clone, Eq, PartialEq, Debug)]
pub enum ResumeDecision {
    /// Clean start (first launch or previous session called [`ResumeGuard::mark_healthy`]).
    CleanStart,
    /// Previous session exited early `crash_count` time(s) (`< MAX_CRASH_LOOP_COUNT`);
    /// safe to attempt resume once more while tracking crashes.
    ResumeProject {
        project_path: PathBuf,
        crash_count: u32,
    },
    /// Early-exit crash loop threshold (`>= MAX_CRASH_LOOP_COUNT`) reached:
    /// offending project quarantined under `<state_root>/crashed/` and resume cleared.
    Quarantined {
        original: PathBuf,
        quarantined_to: PathBuf,
        crash_count: u32,
    },
}

/// Fail-closed crash-loop quarantine manager (`resuming/` + early-exit counter + `crashed/`).
#[derive(Copy, Clone, Eq, PartialEq, Debug, Default)]
pub struct ResumeGuard;

impl ResumeGuard {
    fn resume_marker_path(state_root: &Path) -> PathBuf {
        state_root.join("resuming").join("resume.cbor")
    }

    /// Reads the current `resuming/resume.cbor` record if present.
    pub fn read_state(state_root: &Path) -> Result<Option<ResumeState>, BundleError> {
        validate_bundle_path(state_root)?;
        let resuming_dir = state_root.join("resuming");
        if !path_exists_no_symlink(&resuming_dir)? {
            return Ok(None);
        }
        let marker = Self::resume_marker_path(state_root);
        if !path_exists_no_symlink(&marker)? {
            return Ok(None);
        }
        let raw = read_regular_file_capped(&marker, MAX_COMMIT_MARKER_BYTES)?;
        let val = decode_cbor_with_limits(&raw, CborLimits::default())?;
        let project_path = val
            .map_get_text("project_path")
            .and_then(CborValue::as_text)
            .ok_or(BundleError::MissingField("resume.project_path"))?
            .to_owned();
        let crash_count = val
            .map_get_text("crash_count")
            .and_then(CborValue::as_u64)
            .ok_or(BundleError::MissingField("resume.crash_count"))?;
        let started_unix_ms = val
            .map_get_text("started_unix_ms")
            .and_then(CborValue::as_u64)
            .unwrap_or(0);
        Ok(Some(ResumeState {
            project_path,
            crash_count: crash_count.min(u32::MAX as u64) as u32,
            started_unix_ms,
        }))
    }

    fn write_state(state_root: &Path, state: &ResumeState) -> Result<(), BundleError> {
        let resuming_dir = state_root.join("resuming");
        if !path_exists_no_symlink(&resuming_dir)? {
            fs::create_dir_all(&resuming_dir)?;
        }
        let cbor = encode_cbor(&CborValue::Map(vec![
            (
                CborValue::Text("project_path".to_owned()),
                CborValue::Text(state.project_path.clone()),
            ),
            (
                CborValue::Text("crash_count".to_owned()),
                CborValue::Unsigned(u64::from(state.crash_count)),
            ),
            (
                CborValue::Text("started_unix_ms".to_owned()),
                CborValue::Unsigned(state.started_unix_ms),
            ),
        ]))?;
        let tmp = resuming_dir.join("resume.cbor.tmp");
        let dst = resuming_dir.join("resume.cbor");
        match fs::symlink_metadata(&tmp) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return Err(BundleError::SymlinkNotAllowed);
                }
                fs::remove_file(&tmp)?;
            }
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            Err(err) => return Err(BundleError::from(err)),
        }
        {
            let mut f = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
            f.write_all(&cbor)?;
            f.sync_all()?;
        }
        fs::rename(&tmp, &dst)?;
        sync_dir(&resuming_dir)?;
        Ok(())
    }

    /// Registers session startup for `project_path`.
    ///
    /// If an uncleaned `resuming/resume.cbor` exists from a prior early-exit crash on the same
    /// project, increments `crash_count`. Once `crash_count >= MAX_CRASH_LOOP_COUNT (3)`, moves
    /// (or records) the offending bundle into `<state_root>/crashed/` and clears `resuming/` so
    /// the device boots cleanly into a safe default project instead of crash-looping.
    pub fn begin_session(
        state_root: &Path,
        project_path: &Path,
        now_unix_ms: u64,
    ) -> Result<ResumeDecision, BundleError> {
        validate_bundle_path(state_root)?;
        validate_bundle_path(project_path)?;
        let project_str = project_path.to_string_lossy().into_owned();

        let prev = Self::read_state(state_root)?;
        if let Some(prev_state) = prev {
            if prev_state.project_path == project_str {
                let next_count = prev_state.crash_count.saturating_add(1);
                if next_count >= MAX_CRASH_LOOP_COUNT {
                    let crashed_dir = state_root.join("crashed");
                    if !path_exists_no_symlink(&crashed_dir)? {
                        fs::create_dir_all(&crashed_dir)?;
                    }
                    let base = project_path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "project.sixteen".to_owned());
                    let seq = ORPHAN_SEQ.fetch_add(1, Ordering::Relaxed);
                    let quarantine_dst =
                        crashed_dir.join(format!("{base}.crash-{now_unix_ms}-{seq:04}"));

                    if path_exists_no_symlink(project_path)? {
                        fs::rename(project_path, &quarantine_dst)?;
                    } else {
                        fs::create_dir(&quarantine_dst)?;
                    }
                    sync_dir(&crashed_dir)?;
                    let _ = Self::mark_healthy(state_root);

                    return Ok(ResumeDecision::Quarantined {
                        original: project_path.to_path_buf(),
                        quarantined_to: quarantine_dst,
                        crash_count: next_count,
                    });
                }

                Self::write_state(
                    state_root,
                    &ResumeState {
                        project_path: project_str,
                        crash_count: next_count,
                        started_unix_ms: now_unix_ms,
                    },
                )?;
                return Ok(ResumeDecision::ResumeProject {
                    project_path: project_path.to_path_buf(),
                    crash_count: next_count,
                });
            }
        }

        Self::write_state(
            state_root,
            &ResumeState {
                project_path: project_str,
                crash_count: 0,
                started_unix_ms: now_unix_ms,
            },
        )?;
        Ok(ResumeDecision::CleanStart)
    }

    /// Marks the active session healthy (called after stable runtime >= `GOOD_SEC`),
    /// clearing `resuming/resume.cbor` so subsequent boots start with `crash_count == 0`.
    pub fn mark_healthy(state_root: &Path) -> Result<(), BundleError> {
        validate_bundle_path(state_root)?;
        let resuming_dir = state_root.join("resuming");
        if !path_exists_no_symlink(&resuming_dir)? {
            return Ok(());
        }
        let marker = Self::resume_marker_path(state_root);
        if path_exists_no_symlink(&marker)? {
            fs::remove_file(&marker)?;
            sync_dir(&resuming_dir)?;
        }
        Ok(())
    }
}

/// Strictly read-only `.sixteen` CBOR v1 (`format_version == 1`) migration import (`PRD §8.2`, `INV-V3-16`).
///
/// Detects `format_version == 1`, migrates racks, tracks, patterns, and legacy 2-slot FX (`FX1`/`FX2`)
/// into a v2 `AppModel` WITHOUT writing, renaming, creating, or deleting any file inside `dir`.
/// Meanwhile v2 `AtomicFs::load_bundle()` continues to strictly reject `rack-*.cbor` with `SchemaConflict`.
pub fn import_v1_bundle_readonly(dir: &Path) -> Result<AppModel, BundleError> {
    validate_bundle_path(dir)?;
    let meta = match fs::symlink_metadata(dir) {
        Ok(m) => m,
        Err(err) => return Err(BundleError::from(err)),
    };
    if meta.file_type().is_symlink() {
        return Err(BundleError::SymlinkNotAllowed);
    }
    if !meta.file_type().is_dir() {
        return Err(BundleError::NotADirectory);
    }

    // Read manifest.cbor strictly read-only and verify format_version == 1.
    let manifest_bytes = read_regular_file_capped(&dir.join("manifest.cbor"), MAX_MANIFEST_BYTES)?;
    let v1_manifest = decode_v1_manifest_cbor(&manifest_bytes, dir)?;

    // Verify any chunk digests declared in the v1 manifest (read-only).
    for digest in &v1_manifest.chunks {
        let chunk_path = dir.join(&digest.path);
        let raw = read_regular_file_capped(&chunk_path, MAX_CHUNK_BYTES)?;
        if let Some(expected_len) = digest.bytes {
            if raw.len() as u64 != expected_len {
                return Err(BundleError::ChecksumMismatch {
                    path: digest.path.clone(),
                });
            }
        }
        if let Some(expected_crc) = digest.crc32c {
            if crc32c(&raw) != expected_crc {
                return Err(BundleError::ChecksumMismatch {
                    path: digest.path.clone(),
                });
            }
        }
        if let Some(ref expected_sha) = digest.sha256 {
            if sha256_hex(&raw) != *expected_sha {
                return Err(BundleError::ChecksumMismatch {
                    path: digest.path.clone(),
                });
            }
        }
    }

    // Decode project.cbor (if present; required in standard v1 bundles).
    let project_bytes = read_regular_file_capped(&dir.join("project.cbor"), MAX_CHUNK_BYTES)?;
    let project_data = decode_v1_project_cbor(&project_bytes)?;

    // Determine whether this v1 bundle uses scene-01..16.cbor or legacy rack-01..16.cbor.
    // Reject ambiguous mixed bundles containing BOTH conventions simultaneously.
    let mut has_scene_files = false;
    let mut has_rack_files = false;
    let mut first_rack_name: Option<String> = None;
    for entry_res in fs::read_dir(dir)? {
        let entry = entry_res?;
        let fname = entry.file_name().to_string_lossy().into_owned();
        let lower = fname.to_ascii_lowercase();
        if lower.starts_with("scene-") && lower.ends_with(".cbor") {
            has_scene_files = true;
        } else if lower.starts_with("rack-") && lower.ends_with(".cbor") {
            has_rack_files = true;
            if first_rack_name.is_none() {
                first_rack_name = Some(fname);
            }
        }
    }
    if has_scene_files && has_rack_files {
        return Err(BundleError::SchemaConflict(
            first_rack_name.unwrap_or_else(|| "rack-01.cbor".to_owned()),
        ));
    }
    if !has_scene_files && !has_rack_files {
        return Err(BundleError::MissingFile("scene-01.cbor".to_owned()));
    }

    let mut racks_vec: Vec<RackModel> = Vec::with_capacity(RACK_COUNT);
    for rack_idx in 0..RACK_COUNT {
        let fname = if has_scene_files {
            scene_filename(rack_idx)
        } else {
            format!("rack-{:02}.cbor", rack_idx + 1)
        };
        let path = dir.join(&fname);
        if path_exists_no_symlink(&path)? {
            let raw = read_regular_file_capped(&path, MAX_CHUNK_BYTES)?;
            let rack = decode_v1_scene_cbor(rack_idx, &raw)?;
            racks_vec.push(rack);
        } else {
            racks_vec.push(RackModel::new(rack_idx));
        }
    }

    let mut model = AppModel::from_loaded_bundle(
        v1_manifest.project_name,
        v1_manifest.created_unix_ms,
        v1_manifest.saved_unix_ms,
        project_data,
        racks_vec,
    );
    model.mark_all_scenes_dirty();
    Ok(model)
}

#[inline]
pub fn scene_filename(rack_idx: usize) -> String {
    format!("scene-{:02}.cbor", rack_idx + 1)
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis().min(u64::MAX as u128) as u64)
        .unwrap_or(0)
}

fn path_exists_no_symlink(path: &Path) -> Result<bool, BundleError> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(BundleError::SymlinkNotAllowed);
            }
            Ok(true)
        }
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(false),
        Err(err) => Err(BundleError::from(err)),
    }
}

fn write_new_file(path: &Path, bytes: &[u8]) -> Result<(), BundleError> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    file.write_all(bytes)?;
    Ok(())
}

fn sync_dir(dir: &Path) -> Result<(), BundleError> {
    let d = File::open(dir)?;
    d.sync_all()?;
    Ok(())
}

fn remove_commit_marker_and_sync(paths: &BundlePaths) -> Result<(), BundleError> {
    match fs::remove_file(&paths.commit_marker) {
        Ok(()) => {}
        Err(err) if err.kind() == ErrorKind::NotFound => {}
        Err(err) => return Err(BundleError::from(err)),
    }
    sync_dir(&paths.parent)?;
    Ok(())
}

fn sync_tree_dirs(dir: &Path) -> Result<(), BundleError> {
    let meta = fs::symlink_metadata(dir)?;
    if meta.file_type().is_symlink() {
        return Err(BundleError::SymlinkNotAllowed);
    }
    if meta.file_type().is_dir() {
        for entry_res in fs::read_dir(dir)? {
            let entry = entry_res?;
            let path = entry.path();
            let emeta = fs::symlink_metadata(&path)?;
            if emeta.file_type().is_symlink() {
                return Err(BundleError::SymlinkNotAllowed);
            }
            if emeta.file_type().is_dir() {
                sync_tree_dirs(&path)?;
            }
        }
        sync_dir(dir)?;
    }
    Ok(())
}

fn open_readonly_no_follow(path: &Path) -> Result<File, std::io::Error> {
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    opts.custom_flags(crate::O_NOFOLLOW_FLAG | crate::O_NONBLOCK_FLAG);
    opts.open(path)
}

fn open_readonly_no_follow_checked(path: &Path) -> Result<File, BundleError> {
    match open_readonly_no_follow(path) {
        Ok(file) => Ok(file),
        Err(err) if crate::is_symlink_loop_error(&err) => Err(BundleError::SymlinkNotAllowed),
        Err(err) => Err(BundleError::from(err)),
    }
}

fn read_regular_file_capped(path: &Path, max_bytes: usize) -> Result<Vec<u8>, BundleError> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(err) if err.kind() == ErrorKind::NotFound => {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            return Err(BundleError::MissingFile(name));
        }
        Err(err) => return Err(BundleError::from(err)),
    };
    if meta.file_type().is_symlink() {
        return Err(BundleError::SymlinkNotAllowed);
    }
    if !meta.file_type().is_file() {
        return Err(BundleError::NotARegularFile);
    }
    if meta.len() > max_bytes as u64 {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        return Err(BundleError::FileTooLarge(name));
    }

    let file = open_readonly_no_follow_checked(path)?;
    if !file.metadata()?.is_file() {
        return Err(BundleError::NotARegularFile);
    }
    let mut buf = Vec::with_capacity((meta.len() as usize).min(max_bytes));
    file.take((max_bytes as u64) + 1).read_to_end(&mut buf)?;
    if buf.len() > max_bytes {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        return Err(BundleError::FileTooLarge(name));
    }
    Ok(buf)
}

fn measure_carry_over_bytes(live_dir: &Path) -> Result<u64, BundleError> {
    let mut total = 0u64;
    for sub in BUNDLE_SUBDIRS {
        let sub_path = live_dir.join(sub);
        if path_exists_no_symlink(&sub_path)? {
            let meta = fs::symlink_metadata(&sub_path)?;
            if !meta.file_type().is_dir() {
                return Err(BundleError::NotADirectory);
            }
            measure_dir_recursive(&sub_path, &mut total)?;
        }
    }
    Ok(total)
}

fn measure_dir_recursive(dir: &Path, total: &mut u64) -> Result<(), BundleError> {
    for entry_res in fs::read_dir(dir)? {
        let entry = entry_res?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !is_plain_segment(&name) {
            return Err(BundleError::InvalidPath);
        }
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)?;
        if meta.file_type().is_symlink() {
            return Err(BundleError::SymlinkNotAllowed);
        }
        if meta.file_type().is_dir() {
            measure_dir_recursive(&path, total)?;
        } else if meta.file_type().is_file() {
            *total = total.saturating_add(meta.len());
        }
    }
    Ok(())
}

fn carry_over_subdirs(
    live_dir: &Path,
    staging_dir: &Path,
    written_files: &mut Vec<PathBuf>,
) -> Result<(), BundleError> {
    for sub in BUNDLE_SUBDIRS {
        let src_sub = live_dir.join(sub);
        let dst_sub = staging_dir.join(sub);
        if path_exists_no_symlink(&src_sub)? {
            let meta = fs::symlink_metadata(&src_sub)?;
            if !meta.file_type().is_dir() {
                return Err(BundleError::NotADirectory);
            }
            copy_dir_verified(&src_sub, &dst_sub, written_files)?;
        }
    }
    Ok(())
}

const STREAM_COPY_CHUNK_BYTES: usize = 64 * 1024;

fn copy_file_chunked_verified(
    src_path: &Path,
    dst_path: &Path,
    display_name: &str,
) -> Result<(), BundleError> {
    let mut src = open_readonly_no_follow_checked(src_path)?;
    let mut dst = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dst_path)?;
    let mut buf = vec![0u8; STREAM_COPY_CHUNK_BYTES];
    let mut src_hasher = Crc32cHasher::new();
    let mut src_len: u64 = 0;

    loop {
        let n = src.read(&mut buf)?;
        if n == 0 {
            break;
        }
        src_hasher.update(&buf[..n]);
        dst.write_all(&buf[..n])?;
        src_len = src_len.saturating_add(n as u64);
    }
    dst.flush()?;
    dst.sync_all()?;
    drop(dst);
    drop(src);

    let src_crc = src_hasher.finalize();
    let mut verify = File::open(dst_path)?;
    let mut dst_hasher = Crc32cHasher::new();
    let mut dst_len: u64 = 0;

    loop {
        let n = verify.read(&mut buf)?;
        if n == 0 {
            break;
        }
        dst_hasher.update(&buf[..n]);
        dst_len = dst_len.saturating_add(n as u64);
    }

    if dst_len != src_len || dst_hasher.finalize() != src_crc {
        let _ = fs::remove_file(dst_path);
        return Err(BundleError::ChecksumMismatch {
            path: display_name.to_owned(),
        });
    }
    Ok(())
}

fn hardlink_or_copy_verified(
    src_path: &Path,
    dst_path: &Path,
    display_name: &str,
) -> Result<(), BundleError> {
    if fs::hard_link(src_path, dst_path).is_ok() {
        return Ok(());
    }
    copy_file_chunked_verified(src_path, dst_path, display_name)
}

fn copy_dir_verified(
    src_dir: &Path,
    dst_dir: &Path,
    written_files: &mut Vec<PathBuf>,
) -> Result<(), BundleError> {
    for entry_res in fs::read_dir(src_dir)? {
        let entry = entry_res?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !is_plain_segment(&name) {
            return Err(BundleError::InvalidPath);
        }
        let src_path = entry.path();
        let dst_path = dst_dir.join(&name);
        let meta = fs::symlink_metadata(&src_path)?;
        if meta.file_type().is_symlink() {
            return Err(BundleError::SymlinkNotAllowed);
        }
        if meta.file_type().is_dir() {
            fs::create_dir(&dst_path)?;
            copy_dir_verified(&src_path, &dst_path, written_files)?;
        } else if meta.file_type().is_file() {
            hardlink_or_copy_verified(&src_path, &dst_path, &name)?;
            written_files.push(dst_path);
        }
    }
    Ok(())
}

fn write_commit_marker(path: &Path, marker: &CommitMarker) -> Result<(), BundleError> {
    let payload = format!(
        "v1\nstep=commit\nmanifest_crc32c={:08x}\nmanifest_sha256={}\n",
        marker.manifest_crc32c, marker.manifest_sha256
    );
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(BundleError::SymlinkNotAllowed);
            }
            if !meta.file_type().is_file() {
                return Err(BundleError::NotARegularFile);
            }
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {}
        Err(err) => return Err(BundleError::from(err)),
    }
    let mut opts = OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        opts.custom_flags(crate::O_NOFOLLOW_FLAG | crate::O_NONBLOCK_FLAG);
    }
    let mut file = opts.open(path).map_err(|err| {
        if crate::is_symlink_loop_error(&err) {
            BundleError::SymlinkNotAllowed
        } else {
            BundleError::from(err)
        }
    })?;
    if !file.metadata()?.is_file() {
        return Err(BundleError::NotARegularFile);
    }
    file.write_all(payload.as_bytes())?;
    file.sync_all()?;
    Ok(())
}

fn read_and_parse_commit_marker(path: &Path) -> Result<CommitMarker, BundleError> {
    let raw = read_regular_file_capped(path, MAX_COMMIT_MARKER_BYTES)?;
    if raw.contains(&0) {
        return Err(BundleError::InvalidCommitMarker);
    }
    let text = core::str::from_utf8(&raw).map_err(|_| BundleError::InvalidCommitMarker)?;
    if text.contains("..") || text.contains('/') || text.contains('\\') {
        return Err(BundleError::InvalidCommitMarker);
    }

    let mut lines = text.lines();
    if lines.next() != Some("v1") {
        return Err(BundleError::InvalidCommitMarker);
    }
    let mut step_ok = false;
    let mut crc_opt: Option<u32> = None;
    let mut sha_opt: Option<String> = None;

    for line in lines {
        if line.is_empty() {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            return Err(BundleError::InvalidCommitMarker);
        };
        match k {
            "step" => {
                if v != "commit" {
                    return Err(BundleError::InvalidCommitMarker);
                }
                step_ok = true;
            }
            "manifest_crc32c" => {
                if v.len() != 8 {
                    return Err(BundleError::InvalidCommitMarker);
                }
                let parsed =
                    u32::from_str_radix(v, 16).map_err(|_| BundleError::InvalidCommitMarker)?;
                crc_opt = Some(parsed);
            }
            "manifest_sha256" => {
                if v.len() != 64 || !v.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err(BundleError::InvalidCommitMarker);
                }
                sha_opt = Some(v.to_ascii_lowercase());
            }
            _ => return Err(BundleError::InvalidCommitMarker),
        }
    }

    if !step_ok {
        return Err(BundleError::InvalidCommitMarker);
    }
    let Some(manifest_crc32c) = crc_opt else {
        return Err(BundleError::InvalidCommitMarker);
    };
    let Some(manifest_sha256) = sha_opt else {
        return Err(BundleError::InvalidCommitMarker);
    };
    Ok(CommitMarker {
        manifest_crc32c,
        manifest_sha256,
    })
}

fn verify_bundle_dir_matches_marker(dir: &Path, marker: &CommitMarker) -> Result<(), BundleError> {
    let manifest_bytes = read_regular_file_capped(&dir.join("manifest.cbor"), MAX_MANIFEST_BYTES)?;
    if crc32c(&manifest_bytes) != marker.manifest_crc32c
        || sha256_hex(&manifest_bytes) != marker.manifest_sha256
    {
        return Err(BundleError::ChecksumMismatch {
            path: "manifest.cbor".to_owned(),
        });
    }
    verify_bundle_dir(dir)
}

fn verify_bundle_dir(dir: &Path) -> Result<(), BundleError> {
    let meta = fs::symlink_metadata(dir)?;
    if meta.file_type().is_symlink() {
        return Err(BundleError::SymlinkNotAllowed);
    }
    if !meta.file_type().is_dir() {
        return Err(BundleError::NotADirectory);
    }
    check_no_legacy_rack_files(dir)?;

    let manifest_bytes = read_regular_file_capped(&dir.join("manifest.cbor"), MAX_MANIFEST_BYTES)?;
    let manifest = decode_manifest_cbor(&manifest_bytes)?;
    if compute_sha256_tree(&manifest.chunks) != manifest.sha256_tree {
        return Err(BundleError::ChecksumMismatch {
            path: "manifest.cbor".to_owned(),
        });
    }

    let mut expected_paths: Vec<String> = Vec::with_capacity(1 + RACK_COUNT);
    expected_paths.push("project.cbor".to_owned());
    for r in 0..RACK_COUNT {
        expected_paths.push(scene_filename(r));
    }
    for expected in &expected_paths {
        let Some(digest) = manifest.chunks.iter().find(|c| &c.path == expected) else {
            return Err(BundleError::MissingFile(expected.clone()));
        };
        let raw = read_regular_file_capped(&dir.join(expected), MAX_CHUNK_BYTES)?;
        if raw.len() as u64 != digest.bytes
            || crc32c(&raw) != digest.crc32c
            || sha256_hex(&raw) != digest.sha256
        {
            return Err(BundleError::ChecksumMismatch {
                path: expected.clone(),
            });
        }
    }
    Ok(())
}

fn compute_sha256_tree(chunks: &[ChunkDigest]) -> String {
    let mut sorted: Vec<&ChunkDigest> = chunks.iter().collect();
    sorted.sort_by(|a, b| a.path.cmp(&b.path));
    let mut buf = Vec::with_capacity(sorted.len() * 96);
    for c in sorted {
        buf.extend_from_slice(c.path.as_bytes());
        buf.push(b':');
        buf.extend_from_slice(&c.bytes.to_be_bytes());
        buf.extend_from_slice(&c.crc32c.to_be_bytes());
        buf.extend_from_slice(c.sha256.as_bytes());
        buf.push(b'\n');
    }
    sha256_hex(&buf)
}

// ---------------------------------------------------------------------------
// CBOR v2 Codecs: Manifest, Project, Scene-01..16
// ---------------------------------------------------------------------------

fn encode_manifest_cbor(manifest: &BundleManifest) -> Result<Vec<u8>, BundleError> {
    let chunks_cbor: Vec<CborValue> = manifest
        .chunks
        .iter()
        .map(|c| {
            CborValue::Map(vec![
                (
                    CborValue::Text("path".to_owned()),
                    CborValue::Text(c.path.clone()),
                ),
                (
                    CborValue::Text("bytes".to_owned()),
                    CborValue::Unsigned(c.bytes),
                ),
                (
                    CborValue::Text("crc32c".to_owned()),
                    CborValue::Unsigned(c.crc32c as u64),
                ),
                (
                    CborValue::Text("sha256".to_owned()),
                    CborValue::Text(c.sha256.clone()),
                ),
            ])
        })
        .collect();

    let root = CborValue::Map(vec![
        (
            CborValue::Text("magic".to_owned()),
            CborValue::Text(BUNDLE_MAGIC.to_owned()),
        ),
        (
            CborValue::Text("format_version".to_owned()),
            CborValue::Unsigned(manifest.format_version),
        ),
        (
            CborValue::Text("project_name".to_owned()),
            CborValue::Text(manifest.project_name.clone()),
        ),
        (
            CborValue::Text("created_unix_ms".to_owned()),
            CborValue::Unsigned(manifest.created_unix_ms),
        ),
        (
            CborValue::Text("saved_unix_ms".to_owned()),
            CborValue::Unsigned(manifest.saved_unix_ms),
        ),
        (
            CborValue::Text("chunks".to_owned()),
            CborValue::Array(chunks_cbor),
        ),
        (
            CborValue::Text("sha256_tree".to_owned()),
            CborValue::Text(manifest.sha256_tree.clone()),
        ),
    ]);
    Ok(encode_cbor(&root)?)
}

fn decode_manifest_cbor(bytes: &[u8]) -> Result<BundleManifest, BundleError> {
    let root = decode_cbor_with_limits(bytes, CborLimits::default())?;
    let Some(entries) = root.as_map() else {
        return Err(BundleError::InvalidFieldType("manifest"));
    };

    let mut magic_ok = false;
    let mut format_version: Option<u64> = None;
    let mut project_name: Option<String> = None;
    let mut created_unix_ms: Option<u64> = None;
    let mut saved_unix_ms: Option<u64> = None;
    let mut chunks: Option<Vec<ChunkDigest>> = None;
    let mut sha256_tree: Option<String> = None;
    let mut unknown = 0usize;

    for (k, v) in entries {
        let Some(key) = k.as_text() else {
            return Err(BundleError::InvalidFieldType("manifest_key"));
        };
        match key {
            "magic" => {
                let Some(s) = v.as_text() else {
                    return Err(BundleError::InvalidFieldType("magic"));
                };
                if s != BUNDLE_MAGIC {
                    return Err(BundleError::InvalidMagic);
                }
                magic_ok = true;
            }
            "format_version" => {
                let Some(ver) = v.as_u64() else {
                    return Err(BundleError::InvalidFieldType("format_version"));
                };
                if ver != BUNDLE_FORMAT_VERSION {
                    return Err(BundleError::UnsupportedFormatVersion(ver));
                }
                format_version = Some(ver);
            }
            "project_name" => {
                let Some(s) = v.as_text() else {
                    return Err(BundleError::InvalidFieldType("project_name"));
                };
                if s.len() > 128 || s.contains('\0') {
                    return Err(BundleError::InvalidFieldValue("project_name"));
                }
                project_name = Some(s.to_owned());
            }
            "created_unix_ms" => {
                let Some(ms) = v.as_u64() else {
                    return Err(BundleError::InvalidFieldType("created_unix_ms"));
                };
                created_unix_ms = Some(ms);
            }
            "saved_unix_ms" => {
                let Some(ms) = v.as_u64() else {
                    return Err(BundleError::InvalidFieldType("saved_unix_ms"));
                };
                saved_unix_ms = Some(ms);
            }
            "sha256_tree" => {
                let Some(hex) = v.as_text() else {
                    return Err(BundleError::InvalidFieldType("sha256_tree"));
                };
                if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err(BundleError::InvalidFieldValue("sha256_tree"));
                }
                sha256_tree = Some(hex.to_ascii_lowercase());
            }
            "chunks" => {
                let Some(items) = v.as_array() else {
                    return Err(BundleError::InvalidFieldType("chunks"));
                };
                let mut parsed = Vec::with_capacity(items.len());
                for item in items {
                    parsed.push(decode_chunk_digest_cbor(item)?);
                }
                chunks = Some(parsed);
            }
            _ => {
                unknown = unknown.saturating_add(1);
                if unknown > MAX_UNKNOWN_BUNDLE_FIELDS {
                    return Err(BundleError::TooManyUnknownFields);
                }
            }
        }
    }

    if !magic_ok {
        return Err(BundleError::MissingField("magic"));
    }
    Ok(BundleManifest {
        format_version: format_version.ok_or(BundleError::MissingField("format_version"))?,
        project_name: project_name.ok_or(BundleError::MissingField("project_name"))?,
        created_unix_ms: created_unix_ms.ok_or(BundleError::MissingField("created_unix_ms"))?,
        saved_unix_ms: saved_unix_ms.ok_or(BundleError::MissingField("saved_unix_ms"))?,
        chunks: chunks.ok_or(BundleError::MissingField("chunks"))?,
        sha256_tree: sha256_tree.ok_or(BundleError::MissingField("sha256_tree"))?,
    })
}

fn decode_chunk_digest_cbor(val: &CborValue) -> Result<ChunkDigest, BundleError> {
    let Some(entries) = val.as_map() else {
        return Err(BundleError::InvalidFieldType("chunk"));
    };
    let mut path: Option<String> = None;
    let mut bytes: Option<u64> = None;
    let mut crc: Option<u32> = None;
    let mut sha: Option<String> = None;
    let mut unknown = 0usize;

    for (k, v) in entries {
        let Some(key) = k.as_text() else {
            return Err(BundleError::InvalidFieldType("chunk_key"));
        };
        match key {
            "path" => {
                let Some(p) = v.as_text() else {
                    return Err(BundleError::InvalidFieldType("chunk.path"));
                };
                if !is_plain_segment(p) {
                    return Err(BundleError::InvalidFieldValue("chunk.path"));
                }
                let lower = p.to_ascii_lowercase();
                if lower.starts_with("rack-") && lower.ends_with(".cbor") {
                    return Err(BundleError::SchemaConflict(p.to_owned()));
                }
                path = Some(p.to_owned());
            }
            "bytes" => {
                let Some(n) = v.as_u64() else {
                    return Err(BundleError::InvalidFieldType("chunk.bytes"));
                };
                bytes = Some(n);
            }
            "crc32c" => {
                let Some(raw) = v.as_u64() else {
                    return Err(BundleError::InvalidFieldType("chunk.crc32c"));
                };
                let Ok(val) = u32::try_from(raw) else {
                    return Err(BundleError::InvalidFieldValue("chunk.crc32c"));
                };
                crc = Some(val);
            }
            "sha256" => {
                let Some(hex) = v.as_text() else {
                    return Err(BundleError::InvalidFieldType("chunk.sha256"));
                };
                if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err(BundleError::InvalidFieldValue("chunk.sha256"));
                }
                sha = Some(hex.to_ascii_lowercase());
            }
            _ => {
                unknown = unknown.saturating_add(1);
                if unknown > MAX_UNKNOWN_BUNDLE_FIELDS {
                    return Err(BundleError::TooManyUnknownFields);
                }
            }
        }
    }

    Ok(ChunkDigest {
        path: path.ok_or(BundleError::MissingField("chunk.path"))?,
        bytes: bytes.ok_or(BundleError::MissingField("chunk.bytes"))?,
        crc32c: crc.ok_or(BundleError::MissingField("chunk.crc32c"))?,
        sha256: sha.ok_or(BundleError::MissingField("chunk.sha256"))?,
    })
}

fn encode_fx_slot_cbor(slot: &FxSlotState) -> CborValue {
    let desc_val = match slot.descriptor {
        Some(id) => CborValue::Unsigned(id.raw() as u64),
        None => CborValue::Null,
    };
    let params_arr = CborValue::Array(
        slot.params
            .iter()
            .map(|&p| CborValue::Float64(finite_clamp(p, 0.0, 1.0, DEFAULT_FX_PARAM) as f64))
            .collect(),
    );
    let mut fields = vec![
        (CborValue::Text("descriptor".to_owned()), desc_val),
        (
            CborValue::Text("bypassed".to_owned()),
            CborValue::Bool(slot.bypassed),
        ),
        (CborValue::Text("params".to_owned()), params_arr),
    ];
    if slot.tempo_sync {
        fields.push((
            CborValue::Text("tempo_sync".to_owned()),
            CborValue::Bool(true),
        ));
    }
    if slot.tape_mode {
        fields.push((
            CborValue::Text("tape_mode".to_owned()),
            CborValue::Bool(true),
        ));
    }
    CborValue::Map(fields)
}

fn decode_fx_slot_cbor(val: &CborValue) -> Result<FxSlotState, BundleError> {
    let Some(entries) = val.as_map() else {
        return Err(BundleError::InvalidFieldType("fx_slot"));
    };
    let mut descriptor: Option<Option<FxDescriptorId>> = None;
    let mut bypassed: Option<bool> = None;
    let mut params: Option<[f32; FX_PARAM_COUNT]> = None;
    let mut tempo_sync = false;
    let mut tape_mode: Option<bool> = None;
    let mut unknown = 0usize;

    for (k, v) in entries {
        let Some(key) = k.as_text() else {
            return Err(BundleError::InvalidFieldType("fx_slot_key"));
        };
        match key {
            "descriptor" => match v {
                CborValue::Null => descriptor = Some(None),
                CborValue::Unsigned(raw) => {
                    let Ok(id) = u32::try_from(*raw) else {
                        return Err(BundleError::InvalidFieldValue("fx_slot.descriptor"));
                    };
                    descriptor = Some(Some(FxDescriptorId::new(id)));
                }
                _ => return Err(BundleError::InvalidFieldType("fx_slot.descriptor")),
            },
            "bypassed" => {
                let Some(b) = v.as_bool() else {
                    return Err(BundleError::InvalidFieldType("fx_slot.bypassed"));
                };
                bypassed = Some(b);
            }
            "params" => {
                let Some(arr) = v.as_array() else {
                    return Err(BundleError::InvalidFieldType("fx_slot.params"));
                };
                if arr.len() != FX_PARAM_COUNT {
                    return Err(BundleError::InvalidFieldValue("fx_slot.params"));
                }
                let mut out = [DEFAULT_FX_PARAM; FX_PARAM_COUNT];
                for (i, item) in arr.iter().enumerate() {
                    let f = decode_finite_f32(item, 0.0, 1.0, "fx_slot.params")?;
                    out[i] = f;
                }
                params = Some(out);
            }
            "tempo_sync" => {
                let Some(b) = v.as_bool() else {
                    return Err(BundleError::InvalidFieldType("fx_slot.tempo_sync"));
                };
                tempo_sync = b;
            }
            "tape_mode" => {
                let Some(b) = v.as_bool() else {
                    return Err(BundleError::InvalidFieldType("fx_slot.tape_mode"));
                };
                tape_mode = Some(b);
            }
            _ => {
                unknown = unknown.saturating_add(1);
                if unknown > MAX_UNKNOWN_BUNDLE_FIELDS {
                    return Err(BundleError::TooManyUnknownFields);
                }
            }
        }
    }

    let resolved_desc = descriptor.ok_or(BundleError::MissingField("fx_slot.descriptor"))?;
    let resolved_tape =
        tape_mode.unwrap_or_else(|| resolved_desc == Some(FxDescriptorId::STOCK_TAPE_DELAY));
    Ok(FxSlotState {
        descriptor: resolved_desc,
        bypassed: bypassed.ok_or(BundleError::MissingField("fx_slot.bypassed"))?,
        params: params.ok_or(BundleError::MissingField("fx_slot.params"))?,
        tempo_sync,
        tape_mode: resolved_tape,
    })
}

fn decode_fx_slots_array<const N: usize>(
    val: &CborValue,
    field: &'static str,
) -> Result<[FxSlotState; N], BundleError> {
    let Some(items) = val.as_array() else {
        return Err(BundleError::InvalidFieldType(field));
    };
    if items.len() != N {
        return Err(BundleError::InvalidFieldValue(field));
    }
    let mut out = [FxSlotState::empty(); N];
    for (idx, item) in items.iter().enumerate() {
        out[idx] = decode_fx_slot_cbor(item)?;
    }
    Ok(out)
}

fn decode_finite_f32(
    val: &CborValue,
    min: f32,
    max: f32,
    field: &'static str,
) -> Result<f32, BundleError> {
    let Some(raw) = val.as_f64() else {
        return Err(BundleError::InvalidFieldType(field));
    };
    if !raw.is_finite() {
        return Err(BundleError::InvalidFieldValue(field));
    }
    let f = raw as f32;
    if !f.is_finite() || f < min || f > max {
        return Err(BundleError::InvalidFieldValue(field));
    }
    Ok(f)
}

fn decode_u8_range(
    val: &CborValue,
    min: u8,
    max: u8,
    field: &'static str,
) -> Result<u8, BundleError> {
    let Some(raw) = val.as_u64() else {
        return Err(BundleError::InvalidFieldType(field));
    };
    let value = u8::try_from(raw).map_err(|_| BundleError::InvalidFieldValue(field))?;
    if value < min || value > max {
        return Err(BundleError::InvalidFieldValue(field));
    }
    Ok(value)
}

fn decode_i8_field(val: &CborValue, field: &'static str) -> Result<i8, BundleError> {
    let Some(raw) = val.as_i64() else {
        return Err(BundleError::InvalidFieldType(field));
    };
    i8::try_from(raw).map_err(|_| BundleError::InvalidFieldValue(field))
}

#[derive(Clone, Debug)]
pub(crate) struct DecodedProjectData {
    pub bpm_x100: u16,
    pub swing_pct: u8,
    pub focused_rack: RackId,
    pub selected_track: TrackId,
    pub pattern_launch_scope: PatternLaunchScope,
    pub mixer_level: MixerLevel,
    pub global_buses: GlobalBusesModel,
    pub send_a_vol: u8,
    pub send_b_vol: u8,
    pub master_vol: u8,
    pub send_a_post: bool,
    pub send_b_post: bool,
    pub arranger: ArrangerState,
    pub prophet6: Prophet6State,
    pub xy_fx: XyFxParams,
    pub clap_slots: BTreeMap<FxSlotTarget, ClapSlotRecord>,
    pub launch_mode: LaunchMode,
    pub touch_strip: TouchStripConfig,
    pub scale_chord: ScaleChordConfig,
    pub midi_profile: MidiControllerProfile,
    pub pro_dj_link: ProDjLinkConfig,
    pub afs: AfsSettings,
    pub soft_limiter: bool,
    pub play_arrangement: bool,
    pub pattern_quantize: u8,
    pub pad_quantize: u8,
    pub rec_quantize: u8,
    pub pad_starts_sequence: bool,
    pub headphone_volume: f32,
    pub monitor_volume: f32,
    pub sample_pool: Vec<SampleRef>,
    pub offline_render: OfflineRenderConfig,
    pub unknown_fields: Vec<(String, CborValue)>,
    pub source_prj_bytes: Option<Vec<u8>>,
}

fn encode_arranger_cbor(arranger: &ArrangerState) -> CborValue {
    let sections_arr = CborValue::Array(
        arranger
            .sections
            .iter()
            .map(|sec| {
                let tempo_val = match sec.tempo_override_x100 {
                    Some(bpm) => CborValue::Unsigned(bpm as u64),
                    None => CborValue::Null,
                };
                let patterns_arr = CborValue::Array(
                    sec.rack_patterns
                        .iter()
                        .map(|&p| CborValue::Unsigned(p.min(MAX_PATTERN_INDEX) as u64))
                        .collect(),
                );
                CborValue::Map(vec![
                    (
                        CborValue::Text("name".to_owned()),
                        CborValue::Text(sec.name.clone()),
                    ),
                    (
                        CborValue::Text("bars".to_owned()),
                        CborValue::Unsigned(ArrangerSection::clamp_bars(sec.bars) as u64),
                    ),
                    (
                        CborValue::Text("repeat_count".to_owned()),
                        CborValue::Unsigned(u64::from(sec.repeat_count.max(1))),
                    ),
                    (
                        CborValue::Text("rack_mask".to_owned()),
                        CborValue::Unsigned(sec.rack_mask as u64),
                    ),
                    (CborValue::Text("rack_patterns".to_owned()), patterns_arr),
                    (CborValue::Text("tempo_override_x100".to_owned()), tempo_val),
                ])
            })
            .collect(),
    );
    CborValue::Map(vec![
        (CborValue::Text("sections".to_owned()), sections_arr),
        (
            CborValue::Text("active_section".to_owned()),
            CborValue::Unsigned(arranger.active_section as u64),
        ),
        (
            CborValue::Text("playing_song".to_owned()),
            CborValue::Bool(arranger.playing_song),
        ),
    ])
}

fn decode_arranger_cbor(val: &CborValue) -> Result<ArrangerState, BundleError> {
    let Some(entries) = val.as_map() else {
        return Err(BundleError::InvalidFieldType("arranger"));
    };
    let mut sections: Vec<ArrangerSection> = Vec::new();
    let mut active_section: usize = 0;
    let mut playing_song = false;
    let mut unknown = 0usize;

    for (k, v) in entries {
        let Some(key) = k.as_text() else {
            return Err(BundleError::InvalidFieldType("arranger_key"));
        };
        match key {
            "sections" => {
                let Some(items) = v.as_array() else {
                    return Err(BundleError::InvalidFieldType("arranger.sections"));
                };
                if items.len() > MAX_ARRANGER_SECTIONS {
                    return Err(BundleError::InvalidFieldValue("arranger.sections"));
                }
                for item in items {
                    let Some(m) = item.as_map() else {
                        return Err(BundleError::InvalidFieldType("arranger.section"));
                    };
                    let mut name = String::new();
                    let mut bars = MIN_SECTION_BARS;
                    let mut repeat_count: u8 = 1;
                    let mut rack_mask: u16 = 0;
                    let mut rack_patterns = [0u8; RACK_COUNT];
                    let mut tempo_override_x100: Option<u32> = None;
                    for (sk, sv) in m {
                        let Some(skey) = sk.as_text() else {
                            return Err(BundleError::InvalidFieldType("arranger.section_key"));
                        };
                        match skey {
                            "name" => {
                                let Some(s) = sv.as_text() else {
                                    return Err(BundleError::InvalidFieldType("arranger.name"));
                                };
                                if s.len() > 64 || s.contains('\0') {
                                    return Err(BundleError::InvalidFieldValue("arranger.name"));
                                }
                                name = s.to_owned();
                            }
                            "bars" => {
                                let Some(raw) = sv.as_u64() else {
                                    return Err(BundleError::InvalidFieldType("arranger.bars"));
                                };
                                let Ok(b) = u8::try_from(raw) else {
                                    return Err(BundleError::InvalidFieldValue("arranger.bars"));
                                };
                                if !(MIN_SECTION_BARS..=MAX_SECTION_BARS).contains(&b) {
                                    return Err(BundleError::InvalidFieldValue("arranger.bars"));
                                }
                                bars = b;
                            }
                            "repeat_count" => {
                                let Some(raw) = sv.as_u64() else {
                                    return Err(BundleError::InvalidFieldType(
                                        "arranger.repeat_count",
                                    ));
                                };
                                let Ok(r) = u8::try_from(raw) else {
                                    return Err(BundleError::InvalidFieldValue(
                                        "arranger.repeat_count",
                                    ));
                                };
                                if !(1..=99).contains(&r) {
                                    return Err(BundleError::InvalidFieldValue(
                                        "arranger.repeat_count",
                                    ));
                                }
                                repeat_count = r;
                            }
                            "rack_mask" => {
                                let Some(raw) = sv.as_u64() else {
                                    return Err(BundleError::InvalidFieldType(
                                        "arranger.rack_mask",
                                    ));
                                };
                                let Ok(mask) = u16::try_from(raw) else {
                                    return Err(BundleError::InvalidFieldValue(
                                        "arranger.rack_mask",
                                    ));
                                };
                                rack_mask = mask;
                            }
                            "rack_patterns" => {
                                let Some(arr) = sv.as_array() else {
                                    return Err(BundleError::InvalidFieldType(
                                        "arranger.rack_patterns",
                                    ));
                                };
                                if arr.len() != RACK_COUNT {
                                    return Err(BundleError::InvalidFieldValue(
                                        "arranger.rack_patterns",
                                    ));
                                }
                                for (i, pv) in arr.iter().enumerate() {
                                    let Some(raw) = pv.as_u64() else {
                                        return Err(BundleError::InvalidFieldType(
                                            "arranger.rack_patterns",
                                        ));
                                    };
                                    let Ok(p) = u8::try_from(raw) else {
                                        return Err(BundleError::InvalidFieldValue(
                                            "arranger.rack_patterns",
                                        ));
                                    };
                                    if p > MAX_PATTERN_INDEX {
                                        return Err(BundleError::InvalidFieldValue(
                                            "arranger.rack_patterns",
                                        ));
                                    }
                                    rack_patterns[i] = p;
                                }
                            }
                            "tempo_override_x100" => match sv {
                                CborValue::Null => tempo_override_x100 = None,
                                CborValue::Unsigned(raw) => {
                                    let Ok(bpm) = u32::try_from(*raw) else {
                                        return Err(BundleError::InvalidFieldValue(
                                            "arranger.tempo_override_x100",
                                        ));
                                    };
                                    tempo_override_x100 =
                                        Some(ArrangerSection::clamp_tempo_override(bpm));
                                }
                                _ => {
                                    return Err(BundleError::InvalidFieldType(
                                        "arranger.tempo_override_x100",
                                    ));
                                }
                            },
                            _ => {}
                        }
                    }
                    sections.push(ArrangerSection {
                        name,
                        bars,
                        repeat_count,
                        rack_mask,
                        rack_patterns,
                        tempo_override_x100,
                    });
                }
            }
            "active_section" => {
                let Some(raw) = v.as_u64() else {
                    return Err(BundleError::InvalidFieldType("arranger.active_section"));
                };
                active_section = usize::try_from(raw)
                    .map_err(|_| BundleError::InvalidFieldValue("arranger.active_section"))?;
            }
            "playing_song" => {
                playing_song = v
                    .as_bool()
                    .ok_or(BundleError::InvalidFieldType("arranger.playing_song"))?;
            }
            _ => {
                unknown = unknown.saturating_add(1);
                if unknown > MAX_UNKNOWN_BUNDLE_FIELDS {
                    return Err(BundleError::TooManyUnknownFields);
                }
            }
        }
    }

    if !sections.is_empty() {
        active_section = active_section.min(sections.len() - 1);
    } else {
        active_section = 0;
    }

    Ok(ArrangerState {
        sections,
        active_section,
        playing_song,
    })
}

fn encode_prophet6_cbor(p6: &Prophet6State) -> CborValue {
    let (owner_kind, owner_rack, owner_track) = match p6.owner {
        Prophet6Owner::None => ("none", 0u64, 0u64),
        Prophet6Owner::Master => ("master", 0u64, 0u64),
        Prophet6Owner::Rack(r) => ("rack", r.get() as u64, 0u64),
        Prophet6Owner::Track(r, t) => ("track", r.get() as u64, t.get() as u64),
    };
    let mut fields = vec![
        (
            CborValue::Text("owner_kind".to_owned()),
            CborValue::Text(owner_kind.to_owned()),
        ),
        (
            CborValue::Text("owner_rack".to_owned()),
            CborValue::Unsigned(owner_rack),
        ),
        (
            CborValue::Text("owner_track".to_owned()),
            CborValue::Unsigned(owner_track),
        ),
        (
            CborValue::Text("cutoff".to_owned()),
            CborValue::Float64(finite_clamp(p6.cutoff, 0.0, 1.0, DEFAULT_PROPHET6_CUTOFF) as f64),
        ),
        (
            CborValue::Text("resonance".to_owned()),
            CborValue::Float64(
                finite_clamp(p6.resonance, 0.0, 1.0, DEFAULT_PROPHET6_RESONANCE) as f64,
            ),
        ),
        (
            CborValue::Text("drive".to_owned()),
            CborValue::Float64(finite_clamp(p6.drive, 0.0, 1.0, DEFAULT_PROPHET6_DRIVE) as f64),
        ),
        (
            CborValue::Text("hpf".to_owned()),
            CborValue::Float64(finite_clamp(p6.hpf, 0.0, 1.0, DEFAULT_PROPHET6_HPF) as f64),
        ),
        (
            CborValue::Text("bypassed".to_owned()),
            CborValue::Bool(p6.bypassed),
        ),
        (
            CborValue::Text("pin133_locked_zero".to_owned()),
            CborValue::Bool(true),
        ),
    ];
    if p6.calibration != Prophet6CalState::new() {
        fields.push((
            CborValue::Text("calibration".to_owned()),
            CborValue::Map(vec![
                (
                    CborValue::Text("calibrated".to_owned()),
                    CborValue::Bool(p6.calibration.calibrated),
                ),
                (
                    CborValue::Text("measured_lag_samples".to_owned()),
                    CborValue::Unsigned(
                        p6.calibration
                            .measured_lag_samples
                            .min(MAX_PROPHET6_LAG_SAMPLES) as u64,
                    ),
                ),
                (
                    CborValue::Text("signed_correlation".to_owned()),
                    CborValue::Float64(finite_clamp(
                        p6.calibration.signed_correlation,
                        -1.0,
                        1.0,
                        0.0,
                    ) as f64),
                ),
                (
                    CborValue::Text("inverted_polarity_ok".to_owned()),
                    CborValue::Bool(p6.calibration.inverted_polarity_ok),
                ),
                (
                    CborValue::Text("last_run_epoch".to_owned()),
                    CborValue::Unsigned(p6.calibration.last_run_epoch),
                ),
            ]),
        ));
    }
    CborValue::Map(fields)
}

fn decode_prophet6_cal_cbor(val: &CborValue) -> Result<Prophet6CalState, BundleError> {
    let Some(entries) = val.as_map() else {
        return Err(BundleError::InvalidFieldType("prophet6.calibration"));
    };
    let mut calibrated = false;
    let mut measured_lag_samples = DEFAULT_PROPHET6_LAG_SAMPLES;
    let mut signed_correlation = 0.0f32;
    let mut inverted_polarity_ok = false;
    let mut last_run_epoch = 0u64;
    let mut unknown = 0usize;

    for (k, v) in entries {
        let Some(key) = k.as_text() else {
            return Err(BundleError::InvalidFieldType("prophet6.calibration_key"));
        };
        match key {
            "calibrated" => {
                calibrated = v
                    .as_bool()
                    .ok_or(BundleError::InvalidFieldType("prophet6.cal.calibrated"))?;
            }
            "measured_lag_samples" => {
                let raw = v
                    .as_u64()
                    .ok_or(BundleError::InvalidFieldType("prophet6.cal.lag"))?;
                let lag = u16::try_from(raw)
                    .map_err(|_| BundleError::InvalidFieldValue("prophet6.cal.lag"))?;
                if lag > MAX_PROPHET6_LAG_SAMPLES {
                    return Err(BundleError::InvalidFieldValue("prophet6.cal.lag"));
                }
                measured_lag_samples = lag;
            }
            "signed_correlation" => {
                signed_correlation = decode_finite_f32(v, -1.0, 1.0, "prophet6.cal.corr")?;
            }
            "inverted_polarity_ok" => {
                inverted_polarity_ok = v
                    .as_bool()
                    .ok_or(BundleError::InvalidFieldType("prophet6.cal.polarity_ok"))?;
            }
            "last_run_epoch" => {
                last_run_epoch = v
                    .as_u64()
                    .ok_or(BundleError::InvalidFieldType("prophet6.cal.epoch"))?;
            }
            _ => {
                unknown = unknown.saturating_add(1);
                if unknown > MAX_UNKNOWN_BUNDLE_FIELDS {
                    return Err(BundleError::TooManyUnknownFields);
                }
            }
        }
    }

    let polarity_verified = inverted_polarity_ok && signed_correlation < 0.0;
    Ok(Prophet6CalState {
        calibrated: calibrated && polarity_verified,
        measured_lag_samples,
        signed_correlation,
        inverted_polarity_ok: polarity_verified,
        last_run_epoch,
    })
}

fn decode_prophet6_cbor(val: &CborValue) -> Result<Prophet6State, BundleError> {
    let Some(entries) = val.as_map() else {
        return Err(BundleError::InvalidFieldType("prophet6"));
    };
    let mut owner_kind = "none";
    let mut owner_rack = RackId::ZERO;
    let mut owner_track = TrackId::ZERO;
    let mut cutoff = DEFAULT_PROPHET6_CUTOFF;
    let mut resonance = DEFAULT_PROPHET6_RESONANCE;
    let mut drive = DEFAULT_PROPHET6_DRIVE;
    let mut hpf = DEFAULT_PROPHET6_HPF;
    let mut bypassed = false;
    let mut calibration = Prophet6CalState::new();
    let mut unknown = 0usize;

    for (k, v) in entries {
        let Some(key) = k.as_text() else {
            return Err(BundleError::InvalidFieldType("prophet6_key"));
        };
        match key {
            "owner_kind" => {
                let Some(s) = v.as_text() else {
                    return Err(BundleError::InvalidFieldType("prophet6.owner_kind"));
                };
                owner_kind = match s {
                    "none" => "none",
                    "master" => "master",
                    "rack" => "rack",
                    "track" => "track",
                    _ => return Err(BundleError::InvalidFieldValue("prophet6.owner_kind")),
                };
            }
            "owner_rack" => {
                let Some(raw) = v.as_u64() else {
                    return Err(BundleError::InvalidFieldType("prophet6.owner_rack"));
                };
                owner_rack = u8::try_from(raw)
                    .ok()
                    .and_then(RackId::new)
                    .ok_or(BundleError::InvalidFieldValue("prophet6.owner_rack"))?;
            }
            "owner_track" => {
                let Some(raw) = v.as_u64() else {
                    return Err(BundleError::InvalidFieldType("prophet6.owner_track"));
                };
                owner_track = u8::try_from(raw)
                    .ok()
                    .and_then(TrackId::new)
                    .ok_or(BundleError::InvalidFieldValue("prophet6.owner_track"))?;
            }
            "cutoff" => cutoff = decode_finite_f32(v, 0.0, 1.0, "prophet6.cutoff")?,
            "resonance" => resonance = decode_finite_f32(v, 0.0, 1.0, "prophet6.resonance")?,
            "drive" => drive = decode_finite_f32(v, 0.0, 1.0, "prophet6.drive")?,
            "hpf" => hpf = decode_finite_f32(v, 0.0, 1.0, "prophet6.hpf")?,
            "bypassed" => {
                bypassed = v
                    .as_bool()
                    .ok_or(BundleError::InvalidFieldType("prophet6.bypassed"))?;
            }
            "pin133_locked_zero" => {
                // ERR-11: pin133_locked_zero MUST always remain true regardless of untrusted input.
                let _ = v
                    .as_bool()
                    .ok_or(BundleError::InvalidFieldType("prophet6.pin133_locked_zero"))?;
            }
            "calibration" => {
                calibration = decode_prophet6_cal_cbor(v)?;
            }
            _ => {
                unknown = unknown.saturating_add(1);
                if unknown > MAX_UNKNOWN_BUNDLE_FIELDS {
                    return Err(BundleError::TooManyUnknownFields);
                }
            }
        }
    }

    let owner = match owner_kind {
        "master" => Prophet6Owner::Master,
        "rack" => Prophet6Owner::Rack(owner_rack),
        "track" => Prophet6Owner::Track(owner_rack, owner_track),
        _ => Prophet6Owner::None,
    };

    Ok(Prophet6State {
        owner,
        cutoff,
        resonance,
        drive,
        hpf,
        bypassed,
        pin133_locked_zero: true,
        calibration,
    })
}

fn encode_clap_slots_cbor(
    slots: &BTreeMap<FxSlotTarget, ClapSlotRecord>,
) -> Result<CborValue, BundleError> {
    let mut items = Vec::with_capacity(slots.len());
    for (&target, rec) in slots {
        let (scope, rack, track, slot) = match target {
            FxSlotTarget::Track { rack, track, slot } => {
                ("track", rack.get() as u64, track.get() as u64, slot as u64)
            }
            FxSlotTarget::Rack { rack, slot } => ("rack", rack.get() as u64, 0u64, slot as u64),
            FxSlotTarget::SendA { slot } => ("send_a", 0u64, 0u64, slot as u64),
            FxSlotTarget::SendB { slot } => ("send_b", 0u64, 0u64, slot as u64),
            FxSlotTarget::Master { slot } => ("master", 0u64, 0u64, slot as u64),
        };
        let remote_arr = CborValue::Array(
            rec.remote_values
                .iter()
                .map(|&v| CborValue::Float64(finite_clamp(v, 0.0, 1.0, DEFAULT_FX_PARAM) as f64))
                .collect(),
        );
        let mut fields = vec![
            (
                CborValue::Text("scope".to_owned()),
                CborValue::Text(scope.to_owned()),
            ),
            (
                CborValue::Text("rack".to_owned()),
                CborValue::Unsigned(rack),
            ),
            (
                CborValue::Text("track".to_owned()),
                CborValue::Unsigned(track),
            ),
            (
                CborValue::Text("slot".to_owned()),
                CborValue::Unsigned(slot),
            ),
            (
                CborValue::Text("plugin_id".to_owned()),
                CborValue::Text(rec.plugin_id.clone()),
            ),
            (
                CborValue::Text("missing".to_owned()),
                CborValue::Bool(rec.missing),
            ),
            (
                CborValue::Text("quarantined".to_owned()),
                CborValue::Bool(rec.quarantined),
            ),
            (
                CborValue::Text("auto_bypassed".to_owned()),
                CborValue::Bool(rec.auto_bypassed),
            ),
            (CborValue::Text("remote_values".to_owned()), remote_arr),
        ];
        if rec.opaque_state.len() > MAX_CLAP_INLINE_CBOR_STATE_BYTES {
            if rec.opaque_state.len() > MAX_CLAP_OPAQUE_STATE_BYTES {
                return Err(BundleError::InvalidFieldValue("clap_slot.opaque_state"));
            }
            let sha = sha256_hex(&rec.opaque_state);
            fields.push((
                CborValue::Text("opaque_state_file".to_owned()),
                CborValue::Text(format!("plugins/{sha}.clapstate")),
            ));
        } else {
            fields.push((
                CborValue::Text("opaque_state".to_owned()),
                CborValue::Bytes(rec.opaque_state.clone()),
            ));
        }
        items.push(CborValue::Map(fields));
    }
    Ok(CborValue::Array(items))
}

fn collect_external_clap_states(model: &AppModel) -> Result<BTreeMap<String, &[u8]>, BundleError> {
    let mut out = BTreeMap::new();
    for rec in model.clap_slots().values() {
        if rec.opaque_state.len() > MAX_CLAP_INLINE_CBOR_STATE_BYTES {
            if rec.opaque_state.len() > MAX_CLAP_OPAQUE_STATE_BYTES {
                return Err(BundleError::InvalidFieldValue("clap_slot.opaque_state"));
            }
            let sha = sha256_hex(&rec.opaque_state);
            out.insert(format!("{sha}.clapstate"), rec.opaque_state.as_slice());
        }
    }
    Ok(out)
}

fn is_valid_clap_state_ref(path_ref: &str) -> Option<&str> {
    let rest = path_ref.strip_prefix("plugins/")?;
    let hash = rest.strip_suffix(".clapstate")?;
    if hash.len() != 64 || !hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return None;
    }
    Some(hash)
}

fn load_external_clap_state(
    bundle_dir: Option<&Path>,
    file_ref: &str,
) -> Result<Vec<u8>, BundleError> {
    let Some(expected_sha) = is_valid_clap_state_ref(file_ref) else {
        return Err(BundleError::InvalidFieldValue(
            "clap_slot.opaque_state_file",
        ));
    };
    let Some(bundle_dir) = bundle_dir else {
        return Err(BundleError::MissingFile(file_ref.to_owned()));
    };
    let plugins_dir = bundle_dir.join("plugins");
    let meta = match fs::symlink_metadata(&plugins_dir) {
        Ok(m) => m,
        Err(err) if err.kind() == ErrorKind::NotFound => {
            return Err(BundleError::MissingFile(file_ref.to_owned()));
        }
        Err(err) => return Err(BundleError::from(err)),
    };
    if meta.file_type().is_symlink() {
        return Err(BundleError::SymlinkNotAllowed);
    }
    if !meta.file_type().is_dir() {
        return Err(BundleError::NotADirectory);
    }
    let fname = &file_ref["plugins/".len()..];
    let bytes = read_regular_file_capped(&plugins_dir.join(fname), MAX_CLAP_OPAQUE_STATE_BYTES)?;
    if sha256_hex(&bytes) != expected_sha {
        return Err(BundleError::ChecksumMismatch {
            path: file_ref.to_owned(),
        });
    }
    Ok(bytes)
}

fn decode_clap_slots_cbor(
    val: &CborValue,
    bundle_dir: Option<&Path>,
) -> Result<BTreeMap<FxSlotTarget, ClapSlotRecord>, BundleError> {
    let Some(items) = val.as_array() else {
        return Err(BundleError::InvalidFieldType("clap_slots"));
    };
    let mut out = BTreeMap::new();
    for item in items {
        let Some(entries) = item.as_map() else {
            return Err(BundleError::InvalidFieldType("clap_slot"));
        };
        let mut scope: Option<&str> = None;
        let mut rack = RackId::ZERO;
        let mut track = TrackId::ZERO;
        let mut slot: u8 = 0;
        let mut plugin_id: Option<String> = None;
        let mut opaque_state: Vec<u8> = Vec::new();
        let mut has_inline_state = false;
        let mut opaque_state_file: Option<String> = None;
        let mut missing = false;
        let mut quarantined = false;
        let mut auto_bypassed = false;
        let mut remote_values = [DEFAULT_FX_PARAM; CLAP_REMOTE_CONTROL_COUNT];

        for (k, v) in entries {
            let Some(key) = k.as_text() else {
                return Err(BundleError::InvalidFieldType("clap_slot_key"));
            };
            match key {
                "scope" => {
                    let Some(s) = v.as_text() else {
                        return Err(BundleError::InvalidFieldType("clap_slot.scope"));
                    };
                    scope = Some(match s {
                        "track" => "track",
                        "rack" => "rack",
                        "send_a" => "send_a",
                        "send_b" => "send_b",
                        "master" => "master",
                        _ => return Err(BundleError::InvalidFieldValue("clap_slot.scope")),
                    });
                }
                "rack" => {
                    let Some(raw) = v.as_u64() else {
                        return Err(BundleError::InvalidFieldType("clap_slot.rack"));
                    };
                    rack = u8::try_from(raw)
                        .ok()
                        .and_then(RackId::new)
                        .ok_or(BundleError::InvalidFieldValue("clap_slot.rack"))?;
                }
                "track" => {
                    let Some(raw) = v.as_u64() else {
                        return Err(BundleError::InvalidFieldType("clap_slot.track"));
                    };
                    track = u8::try_from(raw)
                        .ok()
                        .and_then(TrackId::new)
                        .ok_or(BundleError::InvalidFieldValue("clap_slot.track"))?;
                }
                "slot" => {
                    let Some(raw) = v.as_u64() else {
                        return Err(BundleError::InvalidFieldType("clap_slot.slot"));
                    };
                    let Ok(s) = u8::try_from(raw) else {
                        return Err(BundleError::InvalidFieldValue("clap_slot.slot"));
                    };
                    slot = s;
                }
                "plugin_id" => {
                    let Some(s) = v.as_text() else {
                        return Err(BundleError::InvalidFieldType("clap_slot.plugin_id"));
                    };
                    if s.is_empty() || s.len() > 128 || s.contains('\0') {
                        return Err(BundleError::InvalidFieldValue("clap_slot.plugin_id"));
                    }
                    plugin_id = Some(s.to_owned());
                }
                "opaque_state" => {
                    let Some(bytes) = v.as_bytes() else {
                        return Err(BundleError::InvalidFieldType("clap_slot.opaque_state"));
                    };
                    if bytes.len() > MAX_CLAP_INLINE_CBOR_STATE_BYTES {
                        return Err(BundleError::InvalidFieldValue("clap_slot.opaque_state"));
                    }
                    opaque_state = bytes.to_vec();
                    has_inline_state = true;
                }
                "opaque_state_file" => {
                    let Some(s) = v.as_text() else {
                        return Err(BundleError::InvalidFieldType("clap_slot.opaque_state_file"));
                    };
                    if is_valid_clap_state_ref(s).is_none() {
                        return Err(BundleError::InvalidFieldValue(
                            "clap_slot.opaque_state_file",
                        ));
                    }
                    opaque_state_file = Some(s.to_owned());
                }
                "missing" => {
                    missing = v
                        .as_bool()
                        .ok_or(BundleError::InvalidFieldType("clap_slot.missing"))?;
                }
                "quarantined" => {
                    quarantined = v
                        .as_bool()
                        .ok_or(BundleError::InvalidFieldType("clap_slot.quarantined"))?;
                }
                "auto_bypassed" => {
                    auto_bypassed = v
                        .as_bool()
                        .ok_or(BundleError::InvalidFieldType("clap_slot.auto_bypassed"))?;
                }
                "remote_values" => {
                    let Some(arr) = v.as_array() else {
                        return Err(BundleError::InvalidFieldType("clap_slot.remote_values"));
                    };
                    if arr.len() != CLAP_REMOTE_CONTROL_COUNT {
                        return Err(BundleError::InvalidFieldValue("clap_slot.remote_values"));
                    }
                    for (i, rv) in arr.iter().enumerate() {
                        remote_values[i] =
                            decode_finite_f32(rv, 0.0, 1.0, "clap_slot.remote_values")?;
                    }
                }
                _ => {}
            }
        }

        let target = match scope.ok_or(BundleError::MissingField("clap_slot.scope"))? {
            "track" => FxSlotTarget::Track { rack, track, slot },
            "rack" => FxSlotTarget::Rack { rack, slot },
            "send_a" => FxSlotTarget::SendA { slot },
            "send_b" => FxSlotTarget::SendB { slot },
            "master" => FxSlotTarget::Master { slot },
            _ => return Err(BundleError::InvalidFieldValue("clap_slot.scope")),
        };
        if !target.is_valid_slot() {
            return Err(BundleError::InvalidFieldValue("clap_slot.slot"));
        }
        let pid = plugin_id.ok_or(BundleError::MissingField("clap_slot.plugin_id"))?;
        if let Some(file_ref) = opaque_state_file {
            if has_inline_state {
                return Err(BundleError::InvalidFieldValue("clap_slot.opaque_state"));
            }
            opaque_state = load_external_clap_state(bundle_dir, &file_ref)?;
        }
        out.insert(
            target,
            ClapSlotRecord {
                plugin_id: pid,
                opaque_state,
                missing,
                quarantined,
                auto_bypassed: auto_bypassed || missing || quarantined,
                remote_values,
            },
        );
    }
    Ok(out)
}

fn encode_project_cbor(model: &AppModel) -> Result<Vec<u8>, BundleError> {
    let buses = model.global_buses();
    let (mixer_mode, mixer_rack) = match model.mixer_level() {
        MixerLevel::Racks1To16 => ("racks", 0u64),
        MixerLevel::RackTracks(r) => ("rack_tracks", r.get() as u64),
    };

    let mut fields = vec![
        (
            CborValue::Text("schema_version".to_owned()),
            CborValue::Unsigned(BUNDLE_FORMAT_VERSION),
        ),
        (
            CborValue::Text("bpm_x100".to_owned()),
            CborValue::Unsigned(model.bpm_x100() as u64),
        ),
        (
            CborValue::Text("swing_pct".to_owned()),
            CborValue::Unsigned(model.swing_pct() as u64),
        ),
        (
            CborValue::Text("focused_rack".to_owned()),
            CborValue::Unsigned(model.focus().focused_rack.get() as u64),
        ),
        (
            CborValue::Text("selected_track".to_owned()),
            CborValue::Unsigned(model.focus().selected_track.get() as u64),
        ),
        (
            CborValue::Text("pattern_launch_scope".to_owned()),
            CborValue::Text(model.pattern_launch_scope().as_str().to_owned()),
        ),
        (
            CborValue::Text("mixer_mode".to_owned()),
            CborValue::Text(mixer_mode.to_owned()),
        ),
        (
            CborValue::Text("mixer_rack".to_owned()),
            CborValue::Unsigned(mixer_rack),
        ),
        (
            CborValue::Text("send_a_return".to_owned()),
            CborValue::Float64(finite_clamp(
                buses.send_a_return,
                MIN_VOLUME,
                MAX_VOLUME,
                DEFAULT_VOLUME,
            ) as f64),
        ),
        (
            CborValue::Text("send_a_fx".to_owned()),
            CborValue::Array(buses.send_a_fx.iter().map(encode_fx_slot_cbor).collect()),
        ),
        (
            CborValue::Text("send_b_return".to_owned()),
            CborValue::Float64(finite_clamp(
                buses.send_b_return,
                MIN_VOLUME,
                MAX_VOLUME,
                DEFAULT_VOLUME,
            ) as f64),
        ),
        (
            CborValue::Text("send_b_fx".to_owned()),
            CborValue::Array(buses.send_b_fx.iter().map(encode_fx_slot_cbor).collect()),
        ),
        (
            CborValue::Text("master_volume".to_owned()),
            CborValue::Float64(finite_clamp(
                buses.master_volume,
                MIN_VOLUME,
                MAX_VOLUME,
                DEFAULT_VOLUME,
            ) as f64),
        ),
        (
            CborValue::Text("master_fx".to_owned()),
            CborValue::Array(buses.master_fx.iter().map(encode_fx_slot_cbor).collect()),
        ),
        (
            CborValue::Text("send_a_vol".to_owned()),
            CborValue::Unsigned(u64::from(model.send_a_vol().min(MAX_BUS_VOL))),
        ),
        (
            CborValue::Text("send_b_vol".to_owned()),
            CborValue::Unsigned(u64::from(model.send_b_vol().min(MAX_BUS_VOL))),
        ),
        (
            CborValue::Text("master_vol".to_owned()),
            CborValue::Unsigned(u64::from(model.master_vol().min(MAX_BUS_VOL))),
        ),
        (
            CborValue::Text("send_a_post".to_owned()),
            CborValue::Bool(model.send_a_post()),
        ),
        (
            CborValue::Text("send_b_post".to_owned()),
            CborValue::Bool(model.send_b_post()),
        ),
    ];

    if !model.arranger().sections.is_empty() || model.arranger().playing_song {
        fields.push((
            CborValue::Text("arranger".to_owned()),
            encode_arranger_cbor(model.arranger()),
        ));
    }
    if *model.prophet6() != Prophet6State::new() {
        fields.push((
            CborValue::Text("prophet6".to_owned()),
            encode_prophet6_cbor(model.prophet6()),
        ));
    }
    if !model.clap_slots().is_empty() {
        fields.push((
            CborValue::Text("clap_slots".to_owned()),
            encode_clap_slots_cbor(model.clap_slots())?,
        ));
    }
    if model.launch_mode() != LaunchMode::Concurrent {
        fields.push((
            CborValue::Text("launch_mode".to_owned()),
            CborValue::Text(model.launch_mode().as_str().to_owned()),
        ));
    }
    if *model.touch_strip() != TouchStripConfig::new() {
        fields.push((
            CborValue::Text("touch_strip".to_owned()),
            encode_touch_strip_cbor(model.touch_strip()),
        ));
    }
    if *model.scale_chord() != ScaleChordConfig::new() {
        fields.push((
            CborValue::Text("scale_chord".to_owned()),
            encode_scale_chord_cbor(model.scale_chord()),
        ));
    }
    if *model.xy_fx() != XyFxParams::default() {
        fields.push((
            CborValue::Text("xy_fx".to_owned()),
            encode_xy_fx_cbor(model.xy_fx()),
        ));
    }
    if *model.midi_profile() != MidiControllerProfile::default() {
        fields.push((
            CborValue::Text("midi_profile".to_owned()),
            encode_midi_profile_cbor(model.midi_profile()),
        ));
    }
    if *model.pro_dj_link() != ProDjLinkConfig::new() {
        fields.push((
            CborValue::Text("pro_dj_link".to_owned()),
            encode_pro_dj_link_cbor(model.pro_dj_link()),
        ));
    }
    if *model.offline_render() != OfflineRenderConfig::new() {
        fields.push((
            CborValue::Text("offline_render".to_owned()),
            encode_offline_render_cbor(model.offline_render()),
        ));
    }

    // B2-12 project settings (always encoded for deterministic roundtrip).
    fields.push((
        CborValue::Text("afs".to_owned()),
        CborValue::Map(vec![
            (
                CborValue::Text("enabled".to_owned()),
                CborValue::Bool(model.afs().enabled),
            ),
            (
                CborValue::Text("route_mode".to_owned()),
                CborValue::Unsigned(u64::from(model.afs().route_mode)),
            ),
            (
                CborValue::Text("send_mode".to_owned()),
                CborValue::Unsigned(u64::from(model.afs().send_mode)),
            ),
            (
                CborValue::Text("send_track".to_owned()),
                CborValue::from_i64(i64::from(model.afs().send_track)),
            ),
            (
                CborValue::Text("target_kind".to_owned()),
                CborValue::Unsigned(u64::from(model.afs().target_kind)),
            ),
            (
                CborValue::Text("target_rack".to_owned()),
                CborValue::Unsigned(u64::from(model.afs().target_rack)),
            ),
        ]),
    ));
    if model.soft_limiter() {
        fields.push((
            CborValue::Text("soft_limiter".to_owned()),
            CborValue::Bool(true),
        ));
    }
    if model.play_arrangement() {
        fields.push((
            CborValue::Text("play_arrangement".to_owned()),
            CborValue::Bool(true),
        ));
    }
    fields.push((
        CborValue::Text("pattern_quantize".to_owned()),
        CborValue::Unsigned(u64::from(model.pattern_quantize())),
    ));
    fields.push((
        CborValue::Text("pad_quantize".to_owned()),
        CborValue::Unsigned(u64::from(model.pad_quantize())),
    ));
    fields.push((
        CborValue::Text("rec_quantize".to_owned()),
        CborValue::Unsigned(u64::from(model.rec_quantize())),
    ));
    if model.pad_starts_sequence() {
        fields.push((
            CborValue::Text("pad_starts_sequence".to_owned()),
            CborValue::Bool(true),
        ));
    }
    fields.push((
        CborValue::Text("headphone_volume".to_owned()),
        CborValue::Float64(f64::from(model.headphone_volume())),
    ));
    fields.push((
        CborValue::Text("monitor_volume".to_owned()),
        CborValue::Float64(f64::from(model.monitor_volume())),
    ));
    if !model.sample_pool().is_empty() {
        let arr: Vec<CborValue> = model
            .sample_pool()
            .iter()
            .map(|s| {
                CborValue::Map(vec![
                    (
                        CborValue::Text("id".to_owned()),
                        CborValue::Text(s.id.clone()),
                    ),
                    (
                        CborValue::Text("path".to_owned()),
                        CborValue::Text(s.path.clone()),
                    ),
                    (
                        CborValue::Text("name".to_owned()),
                        CborValue::Text(s.name.clone()),
                    ),
                ])
            })
            .collect();
        fields.push((
            CborValue::Text("sample_pool".to_owned()),
            CborValue::Array(arr),
        ));
    }

    // Preserve forward-compatible unknown CBOR keys without colliding with known keys.
    for (k, v) in model
        .unknown_project_fields()
        .iter()
        .take(MAX_UNKNOWN_BUNDLE_FIELDS)
    {
        let already = fields
            .iter()
            .any(|(ek, _)| ek.as_text() == Some(k.as_str()));
        if !already {
            fields.push((CborValue::Text(k.clone()), v.clone()));
        }
    }

    let root = CborValue::Map(fields);
    Ok(encode_cbor(&root)?)
}

fn encode_xy_fx_target_cbor(t: &XyFxTarget) -> CborValue {
    match t {
        XyFxTarget::Master => CborValue::Text("master".to_owned()),
        XyFxTarget::Rack(r) => CborValue::Map(vec![
            (
                CborValue::Text("kind".to_owned()),
                CborValue::Text("rack".to_owned()),
            ),
            (
                CborValue::Text("rack".to_owned()),
                CborValue::Unsigned(*r as u64),
            ),
        ]),
        XyFxTarget::SendA => CborValue::Text("send_a".to_owned()),
        XyFxTarget::SendB => CborValue::Text("send_b".to_owned()),
        XyFxTarget::Track { rack, track } => CborValue::Map(vec![
            (
                CborValue::Text("kind".to_owned()),
                CborValue::Text("track".to_owned()),
            ),
            (
                CborValue::Text("rack".to_owned()),
                CborValue::Unsigned(*rack as u64),
            ),
            (
                CborValue::Text("track".to_owned()),
                CborValue::Unsigned(*track as u64),
            ),
        ]),
    }
}

fn decode_xy_fx_target_cbor(val: &CborValue) -> Result<XyFxTarget, BundleError> {
    if let Some(tok) = val.as_text() {
        return match tok {
            "master" => Ok(XyFxTarget::Master),
            "send_a" => Ok(XyFxTarget::SendA),
            "send_b" => Ok(XyFxTarget::SendB),
            _ => Err(BundleError::InvalidFieldValue("xy_fx.target")),
        };
    }
    let Some(map) = val.as_map() else {
        return Err(BundleError::InvalidFieldType("xy_fx.target"));
    };
    let mut kind = None;
    let mut rack = None;
    let mut track = None;
    for (k, v) in map {
        let Some(key) = k.as_text() else {
            continue;
        };
        match key {
            "kind" => {
                let Some(t) = v.as_text() else {
                    return Err(BundleError::InvalidFieldType("xy_fx.target.kind"));
                };
                kind = Some(t.to_owned());
            }
            "rack" => {
                let Some(n) = v.as_u64() else {
                    return Err(BundleError::InvalidFieldType("xy_fx.target.rack"));
                };
                if n >= RACK_COUNT as u64 {
                    return Err(BundleError::InvalidFieldValue("xy_fx.target.rack"));
                }
                rack = Some(n as u8);
            }
            "track" => {
                let Some(n) = v.as_u64() else {
                    return Err(BundleError::InvalidFieldType("xy_fx.target.track"));
                };
                if n >= TRACK_COUNT as u64 {
                    return Err(BundleError::InvalidFieldValue("xy_fx.target.track"));
                }
                track = Some(n as u8);
            }
            _ => {}
        }
    }
    match kind.as_deref() {
        Some("rack") => {
            let rack = rack.ok_or(BundleError::InvalidFieldValue("xy_fx.target.rack"))?;
            Ok(XyFxTarget::Rack(rack))
        }
        Some("track") => {
            let rack = rack.ok_or(BundleError::InvalidFieldValue("xy_fx.target.rack"))?;
            let track = track.ok_or(BundleError::InvalidFieldValue("xy_fx.target.track"))?;
            Ok(XyFxTarget::Track { rack, track })
        }
        _ => Err(BundleError::InvalidFieldValue("xy_fx.target")),
    }
}

fn encode_xy_fx_cbor(xf: &XyFxParams) -> CborValue {
    CborValue::Map(vec![
        (
            CborValue::Text("mode".to_owned()),
            CborValue::Unsigned(xf.mode as u8 as u64),
        ),
        (
            CborValue::Text("x".to_owned()),
            CborValue::Float64(xf.x as f64),
        ),
        (
            CborValue::Text("y".to_owned()),
            CborValue::Float64(xf.y as f64),
        ),
        (
            CborValue::Text("touch".to_owned()),
            CborValue::Bool(xf.touch),
        ),
        (CborValue::Text("hold".to_owned()), CborValue::Bool(xf.hold)),
        (
            CborValue::Text("latch".to_owned()),
            CborValue::Bool(xf.latch),
        ),
        (
            CborValue::Text("mix".to_owned()),
            CborValue::Float64(xf.mix as f64),
        ),
        (
            CborValue::Text("strip_enabled".to_owned()),
            CborValue::Bool(xf.strip_enabled),
        ),
        (
            CborValue::Text("target".to_owned()),
            encode_xy_fx_target_cbor(&xf.target),
        ),
        (
            CborValue::Text("bypass".to_owned()),
            CborValue::Bool(xf.bypass),
        ),
        (
            CborValue::Text("release_ms".to_owned()),
            CborValue::Float64(xf.release_ms as f64),
        ),
        (
            CborValue::Text("reverse".to_owned()),
            CborValue::Bool(xf.reverse),
        ),
        (
            CborValue::Text("limiter".to_owned()),
            CborValue::Bool(xf.limiter),
        ),
        (
            CborValue::Text("looper_speed".to_owned()),
            CborValue::Float64(xf.looper_speed as f64),
        ),
        (
            CborValue::Text("track_mask".to_owned()),
            CborValue::Unsigned(xf.track_mask as u64),
        ),
    ])
}

fn encode_touch_strip_cbor(ts: &TouchStripConfig) -> CborValue {
    let targets = CborValue::Array(
        ts.user_targets
            .iter()
            .map(|t| {
                CborValue::Map(vec![
                    (
                        CborValue::Text("enabled".to_owned()),
                        CborValue::Bool(t.enabled),
                    ),
                    (
                        CborValue::Text("rack".to_owned()),
                        CborValue::Unsigned(u64::from(t.rack.get())),
                    ),
                    (
                        CborValue::Text("track".to_owned()),
                        CborValue::Unsigned(u64::from(t.track.get())),
                    ),
                    (
                        CborValue::Text("dest".to_owned()),
                        CborValue::Unsigned(u64::from(t.dest.as_u8())),
                    ),
                    (
                        CborValue::Text("min".to_owned()),
                        CborValue::Float64(f64::from(finite_clamp(t.min, 0.0, 1.0, 0.0))),
                    ),
                    (
                        CborValue::Text("max".to_owned()),
                        CborValue::Float64(f64::from(finite_clamp(t.max, 0.0, 1.0, 1.0))),
                    ),
                    (
                        CborValue::Text("label".to_owned()),
                        CborValue::Text(t.label.clone()),
                    ),
                ])
            })
            .collect(),
    );
    CborValue::Map(vec![
        (
            CborValue::Text("mode".to_owned()),
            CborValue::Unsigned(u64::from(ts.mode.as_u8())),
        ),
        (CborValue::Text("hold".to_owned()), CborValue::Bool(ts.hold)),
        (
            CborValue::Text("position".to_owned()),
            CborValue::Float64(f64::from(finite_clamp(ts.position, 0.0, 1.0, 0.5))),
        ),
        (CborValue::Text("user_targets".to_owned()), targets),
    ])
}

fn decode_xy_fx_cbor(val: &CborValue) -> Result<XyFxParams, BundleError> {
    let Some(map) = val.as_map() else {
        return Err(BundleError::InvalidFieldType("xy_fx"));
    };
    let mut out = XyFxParams::default();
    for (k, v) in map {
        let Some(key) = k.as_text() else {
            continue;
        };
        match key {
            "mode" => {
                if let Some(n) = v.as_u64() {
                    let mode_u8 = u8::try_from(n)
                        .map_err(|_| BundleError::InvalidFieldValue("xy_fx.mode"))?;
                    if let Some(m) = sp16_core::XyFxMode::from_u8(mode_u8) {
                        out.mode = m;
                    }
                }
            }
            "x" => out.x = decode_finite_f32(v, 0.0, 1.0, "xy_fx.x")?,
            "y" => out.y = decode_finite_f32(v, 0.0, 1.0, "xy_fx.y")?,
            "touch" => {
                if let Some(b) = v.as_bool() {
                    out.touch = b;
                }
            }
            "hold" => {
                if let Some(b) = v.as_bool() {
                    out.hold = b;
                }
            }
            "latch" => {
                if let Some(b) = v.as_bool() {
                    out.latch = b;
                }
            }
            "mix" => out.mix = decode_finite_f32(v, 0.0, 1.0, "xy_fx.mix")?,
            "strip_enabled" => {
                if let Some(b) = v.as_bool() {
                    out.strip_enabled = b;
                }
            }
            "target" => out.target = decode_xy_fx_target_cbor(v)?,
            "bypass" => {
                if let Some(b) = v.as_bool() {
                    out.bypass = b;
                }
            }
            "release_ms" => {
                out.release_ms = decode_finite_f32(v, 0.0, 2000.0, "xy_fx.release_ms")?;
            }
            "reverse" => {
                if let Some(b) = v.as_bool() {
                    out.reverse = b;
                }
            }
            "limiter" => {
                if let Some(b) = v.as_bool() {
                    out.limiter = b;
                }
            }
            "looper_speed" => {
                out.looper_speed = decode_finite_f32(v, 0.25, 2.0, "xy_fx.looper_speed")?;
            }
            "track_mask" => {
                if let Some(n) = v.as_u64() {
                    out.track_mask = u16::try_from(n)
                        .map_err(|_| BundleError::InvalidFieldValue("xy_fx.track_mask"))?;
                }
            }
            _ => {}
        }
    }
    Ok(out)
}

fn decode_touch_strip_cbor(val: &CborValue) -> Result<TouchStripConfig, BundleError> {
    if val.as_map().is_none() {
        return Err(BundleError::InvalidFieldType("touch_strip"));
    }
    let mut ts = TouchStripConfig::new();
    if let Some(m) = val.map_get_text("mode").and_then(CborValue::as_u64) {
        ts.mode = TouchStripMode::from_u8(m.min(4) as u8);
    }
    if let Some(h) = val.map_get_text("hold").and_then(CborValue::as_bool) {
        ts.hold = h;
    }
    if let Some(p) = val.map_get_text("position").and_then(CborValue::as_f64) {
        ts.position = finite_clamp(p as f32, 0.0, 1.0, 0.5);
    }
    if let Some(arr) = val
        .map_get_text("user_targets")
        .and_then(CborValue::as_array)
    {
        for (i, item) in arr.iter().take(TOUCH_STRIP_USER_TARGET_COUNT).enumerate() {
            let mut tgt = TouchStripTarget::empty(i);
            if let Some(b) = item.map_get_text("enabled").and_then(CborValue::as_bool) {
                tgt.enabled = b;
            }
            if let Some(r) = item.map_get_text("rack").and_then(CborValue::as_u64) {
                tgt.rack = RackId::clamped(r.min(15) as u8);
            }
            if let Some(t) = item.map_get_text("track").and_then(CborValue::as_u64) {
                tgt.track = TrackId::clamped(t.min(15) as u8);
            }
            if let Some(d) = item.map_get_text("dest").and_then(CborValue::as_u64) {
                tgt.dest = LfoDest::from_u8(d.min(9) as u8);
            }
            if let Some(mn) = item.map_get_text("min").and_then(CborValue::as_f64) {
                tgt.min = mn as f32;
            }
            if let Some(mx) = item.map_get_text("max").and_then(CborValue::as_f64) {
                tgt.max = mx as f32;
            }
            if let Some(l) = item.map_get_text("label").and_then(CborValue::as_text) {
                tgt.label = l.to_owned();
            }
            ts.user_targets[i] = tgt.sanitized();
        }
    }
    Ok(ts)
}

fn encode_scale_chord_cbor(sc: &ScaleChordConfig) -> CborValue {
    CborValue::Map(vec![
        (
            CborValue::Text("enabled".to_owned()),
            CborValue::Bool(sc.enabled),
        ),
        (
            CborValue::Text("root_note".to_owned()),
            CborValue::Unsigned(u64::from(sc.root_note % 12)),
        ),
        (
            CborValue::Text("scale".to_owned()),
            CborValue::Text(sc.scale.as_str().to_owned()),
        ),
        (
            CborValue::Text("chord_mode".to_owned()),
            CborValue::Text(sc.chord_mode.as_str().to_owned()),
        ),
        (
            CborValue::Text("octave".to_owned()),
            CborValue::from_i64(i64::from(sc.octave)),
        ),
    ])
}

fn decode_scale_chord_cbor(val: &CborValue) -> Result<ScaleChordConfig, BundleError> {
    if val.as_map().is_none() {
        return Err(BundleError::InvalidFieldType("scale_chord"));
    }
    let mut sc = ScaleChordConfig::new();
    if let Some(b) = val.map_get_text("enabled").and_then(CborValue::as_bool) {
        sc.enabled = b;
    }
    if let Some(r) = val.map_get_text("root_note").and_then(CborValue::as_u64) {
        sc.root_note = (r % 12) as u8;
    }
    if let Some(tok) = val.map_get_text("scale").and_then(CborValue::as_text) {
        if let Some(s) = ScaleType::from_token(tok) {
            sc.scale = s;
        }
    }
    if let Some(tok) = val.map_get_text("chord_mode").and_then(CborValue::as_text) {
        if let Some(c) = ChordMode::from_token(tok) {
            sc.chord_mode = c;
        }
    }
    if let Some(oct) = val.map_get_text("octave").and_then(CborValue::as_i64) {
        sc.octave = oct.clamp(-2, 6) as i8;
    }
    Ok(sc.sanitized())
}

fn encode_midi_profile_cbor(mp: &MidiControllerProfile) -> CborValue {
    let assigns = CborValue::Array(
        mp.cc_assignments
            .iter()
            .map(|(cc, target)| {
                CborValue::Array(vec![
                    CborValue::Unsigned(u64::from(*cc)),
                    CborValue::Text(target.clone()),
                ])
            })
            .collect(),
    );
    CborValue::Map(vec![
        (
            CborValue::Text("name".to_owned()),
            CborValue::Text(mp.name.clone()),
        ),
        (
            CborValue::Text("midi_channel".to_owned()),
            CborValue::Unsigned(u64::from(mp.midi_channel)),
        ),
        (CborValue::Text("cc_assignments".to_owned()), assigns),
    ])
}

fn decode_midi_profile_cbor(val: &CborValue) -> Result<MidiControllerProfile, BundleError> {
    if val.as_map().is_none() {
        return Err(BundleError::InvalidFieldType("midi_profile"));
    }
    let mut mp = MidiControllerProfile::default();
    if let Some(name) = val.map_get_text("name").and_then(CborValue::as_text) {
        mp.name = name.to_owned();
    }
    if let Some(ch) = val.map_get_text("midi_channel").and_then(CborValue::as_u64) {
        mp.midi_channel = ch.clamp(1, 16) as u8;
    }
    if let Some(arr) = val
        .map_get_text("cc_assignments")
        .and_then(CborValue::as_array)
    {
        for item in arr {
            if let Some(pair) = item.as_array() {
                if pair.len() == 2 {
                    if let (Some(cc), Some(tgt)) = (pair[0].as_u64(), pair[1].as_text()) {
                        mp.cc_assignments.push((cc.min(127) as u8, tgt.to_owned()));
                    }
                }
            }
        }
    }
    Ok(mp.sanitized())
}

fn encode_pro_dj_link_cbor(cfg: &ProDjLinkConfig) -> CborValue {
    CborValue::Map(vec![
        (
            CborValue::Text("enabled".to_owned()),
            CborValue::Bool(cfg.enabled),
        ),
        (
            CborValue::Text("sync_guard".to_owned()),
            CborValue::Bool(cfg.sync_guard),
        ),
        (
            CborValue::Text("audio_beat_sync_enabled".to_owned()),
            CborValue::Bool(cfg.audio_beat_sync_enabled),
        ),
    ])
}

fn decode_pro_dj_link_cbor(val: &CborValue) -> Result<ProDjLinkConfig, BundleError> {
    if val.as_map().is_none() {
        return Err(BundleError::InvalidFieldType("pro_dj_link"));
    }
    let mut cfg = ProDjLinkConfig::new();
    if let Some(enabled) = val.map_get_text("enabled").and_then(CborValue::as_bool) {
        cfg.enabled = enabled;
    }
    if let Some(sync_guard) = val.map_get_text("sync_guard").and_then(CborValue::as_bool) {
        cfg.sync_guard = sync_guard;
    }
    if let Some(audio_beat_sync_enabled) = val
        .map_get_text("audio_beat_sync_enabled")
        .and_then(CborValue::as_bool)
    {
        cfg.audio_beat_sync_enabled = audio_beat_sync_enabled;
    }
    cfg.stage_lock = false;
    Ok(cfg.sanitized())
}

fn encode_offline_render_cbor(rc: &OfflineRenderConfig) -> CborValue {
    let (tail_kind, tail_secs) = match rc.tail_mode {
        RenderTailMode::CutAtEnd => (0u64, 0u64),
        RenderTailMode::LeaveTail { max_tail_secs } => (1u64, u64::from(max_tail_secs)),
        RenderTailMode::WrapAround => (2u64, 0u64),
    };
    CborValue::Map(vec![
        (
            CborValue::Text("bit_depth".to_owned()),
            CborValue::Unsigned(u64::from(rc.bit_depth.as_u8())),
        ),
        (
            CborValue::Text("mode".to_owned()),
            CborValue::Unsigned(u64::from(rc.mode.as_u8())),
        ),
        (
            CborValue::Text("tail_kind".to_owned()),
            CborValue::Unsigned(tail_kind),
        ),
        (
            CborValue::Text("tail_secs".to_owned()),
            CborValue::Unsigned(tail_secs),
        ),
        (
            CborValue::Text("normalize".to_owned()),
            CborValue::Bool(rc.normalize),
        ),
        (
            CborValue::Text("start_bar".to_owned()),
            CborValue::Unsigned(u64::from(rc.start_bar)),
        ),
        (
            CborValue::Text("end_bar".to_owned()),
            CborValue::Unsigned(u64::from(rc.end_bar)),
        ),
        (
            CborValue::Text("output_name".to_owned()),
            CborValue::Text(rc.output_name.clone()),
        ),
    ])
}

fn decode_offline_render_cbor(val: &CborValue) -> Result<OfflineRenderConfig, BundleError> {
    if val.as_map().is_none() {
        return Err(BundleError::InvalidFieldType("offline_render"));
    }
    let mut rc = OfflineRenderConfig::new();
    if let Some(bd) = val.map_get_text("bit_depth").and_then(CborValue::as_u64) {
        rc.bit_depth = RenderBitDepth::from_u8(bd.min(255) as u8);
    }
    if let Some(m) = val.map_get_text("mode").and_then(CborValue::as_u64) {
        rc.mode = RenderMode::from_u8(m.min(255) as u8);
    }
    let tk = val
        .map_get_text("tail_kind")
        .and_then(CborValue::as_u64)
        .unwrap_or(1);
    let ts = val
        .map_get_text("tail_secs")
        .and_then(CborValue::as_u64)
        .unwrap_or(4);
    rc.tail_mode = match tk {
        0 => RenderTailMode::CutAtEnd,
        2 => RenderTailMode::WrapAround,
        _ => RenderTailMode::LeaveTail {
            max_tail_secs: ts.clamp(1, 30) as u8,
        },
    };
    if let Some(n) = val.map_get_text("normalize").and_then(CborValue::as_bool) {
        rc.normalize = n;
    }
    if let Some(sb) = val.map_get_text("start_bar").and_then(CborValue::as_u64) {
        rc.start_bar = sb.clamp(1, 999) as u16;
    }
    if let Some(eb) = val.map_get_text("end_bar").and_then(CborValue::as_u64) {
        rc.end_bar = eb.clamp(1, 999) as u16;
    }
    if let Some(name) = val.map_get_text("output_name").and_then(CborValue::as_text) {
        rc.output_name = name.to_owned();
    }
    Ok(rc.sanitized())
}

#[cfg(test)]
fn decode_project_cbor(bytes: &[u8]) -> Result<DecodedProjectData, BundleError> {
    decode_project_cbor_with_dir(bytes, None)
}

fn decode_project_cbor_with_dir(
    bytes: &[u8],
    bundle_dir: Option<&Path>,
) -> Result<DecodedProjectData, BundleError> {
    let root = decode_cbor_with_limits(bytes, CborLimits::default())?;
    let Some(entries) = root.as_map() else {
        return Err(BundleError::InvalidFieldType("project"));
    };

    let mut schema_version: Option<u64> = None;
    let mut bpm_x100: Option<u16> = None;
    let mut swing_pct: Option<u8> = None;
    let mut focused_rack: Option<RackId> = None;
    let mut selected_track: Option<TrackId> = None;
    let mut scope: Option<PatternLaunchScope> = None;
    let mut mixer_mode: Option<String> = None;
    let mut mixer_rack: Option<RackId> = None;
    let mut send_a_return: Option<f32> = None;
    let mut send_a_fx: Option<[FxSlotState; SEND_FX_SLOT_COUNT]> = None;
    let mut send_b_return: Option<f32> = None;
    let mut send_b_fx: Option<[FxSlotState; SEND_FX_SLOT_COUNT]> = None;
    let mut master_volume: Option<f32> = None;
    let mut master_fx: Option<[FxSlotState; MASTER_FX_SLOT_COUNT]> = None;
    let mut send_a_vol: Option<u8> = None;
    let mut send_b_vol: Option<u8> = None;
    let mut master_vol: Option<u8> = None;
    let mut send_a_post = true;
    let mut send_b_post = true;
    let mut arranger = ArrangerState::new();
    let mut prophet6 = Prophet6State::new();
    let mut xy_fx: Option<XyFxParams> = None;
    let mut clap_slots: BTreeMap<FxSlotTarget, ClapSlotRecord> = BTreeMap::new();
    let mut launch_mode = LaunchMode::Concurrent;
    let mut touch_strip = TouchStripConfig::new();
    let mut scale_chord = ScaleChordConfig::new();
    let mut midi_profile = MidiControllerProfile::default();
    let mut pro_dj_link = ProDjLinkConfig::new();
    let mut afs = AfsSettings::new();
    let mut soft_limiter = false;
    let mut play_arrangement = false;
    let mut pattern_quantize = 0u8;
    let mut pad_quantize = 1u8;
    let mut rec_quantize = 0u8;
    let mut pad_starts_sequence = false;
    let mut headphone_volume = 1.0f32;
    let mut monitor_volume = 1.0f32;
    let mut sample_pool: Vec<SampleRef> = Vec::new();
    let mut offline_render = OfflineRenderConfig::new();
    let mut unknown_fields: Vec<(String, CborValue)> = Vec::new();
    let mut unknown = 0usize;

    for (k, v) in entries {
        let Some(key) = k.as_text() else {
            return Err(BundleError::InvalidFieldType("project_key"));
        };
        match key {
            "schema_version" => {
                let Some(ver) = v.as_u64() else {
                    return Err(BundleError::InvalidFieldType("schema_version"));
                };
                if ver != BUNDLE_FORMAT_VERSION {
                    return Err(BundleError::UnsupportedFormatVersion(ver));
                }
                schema_version = Some(ver);
            }
            "bpm_x100" => {
                let Some(raw) = v.as_u64() else {
                    return Err(BundleError::InvalidFieldType("bpm_x100"));
                };
                let Ok(val) = u16::try_from(raw) else {
                    return Err(BundleError::InvalidFieldValue("bpm_x100"));
                };
                if !(MIN_BPM_X100..=MAX_BPM_X100).contains(&val) {
                    return Err(BundleError::InvalidFieldValue("bpm_x100"));
                }
                bpm_x100 = Some(val);
            }
            "swing_pct" => {
                let Some(raw) = v.as_u64() else {
                    return Err(BundleError::InvalidFieldType("swing_pct"));
                };
                let Ok(val) = u8::try_from(raw) else {
                    return Err(BundleError::InvalidFieldValue("swing_pct"));
                };
                if val > MAX_SWING_PCT {
                    return Err(BundleError::InvalidFieldValue("swing_pct"));
                }
                swing_pct = Some(val);
            }
            "focused_rack" => {
                let Some(raw) = v.as_u64() else {
                    return Err(BundleError::InvalidFieldType("focused_rack"));
                };
                let rack = u8::try_from(raw)
                    .ok()
                    .and_then(RackId::new)
                    .ok_or(BundleError::InvalidFieldValue("focused_rack"))?;
                focused_rack = Some(rack);
            }
            "selected_track" => {
                let Some(raw) = v.as_u64() else {
                    return Err(BundleError::InvalidFieldType("selected_track"));
                };
                let track = u8::try_from(raw)
                    .ok()
                    .and_then(TrackId::new)
                    .ok_or(BundleError::InvalidFieldValue("selected_track"))?;
                selected_track = Some(track);
            }
            "pattern_launch_scope" => {
                let Some(tok) = v.as_text() else {
                    return Err(BundleError::InvalidFieldType("pattern_launch_scope"));
                };
                let parsed = PatternLaunchScope::from_token(tok)
                    .ok_or(BundleError::InvalidFieldValue("pattern_launch_scope"))?;
                scope = Some(parsed);
            }
            "mixer_mode" => {
                let Some(tok) = v.as_text() else {
                    return Err(BundleError::InvalidFieldType("mixer_mode"));
                };
                if tok != "racks" && tok != "rack_tracks" {
                    return Err(BundleError::InvalidFieldValue("mixer_mode"));
                }
                mixer_mode = Some(tok.to_owned());
            }
            "mixer_rack" => {
                let Some(raw) = v.as_u64() else {
                    return Err(BundleError::InvalidFieldType("mixer_rack"));
                };
                let rack = u8::try_from(raw)
                    .ok()
                    .and_then(RackId::new)
                    .ok_or(BundleError::InvalidFieldValue("mixer_rack"))?;
                mixer_rack = Some(rack);
            }
            "send_a_return" => {
                send_a_return = Some(decode_finite_f32(
                    v,
                    MIN_VOLUME,
                    MAX_VOLUME,
                    "send_a_return",
                )?);
            }
            "send_a_fx" => {
                send_a_fx = Some(decode_fx_slots_array::<SEND_FX_SLOT_COUNT>(v, "send_a_fx")?);
            }
            "send_b_return" => {
                send_b_return = Some(decode_finite_f32(
                    v,
                    MIN_VOLUME,
                    MAX_VOLUME,
                    "send_b_return",
                )?);
            }
            "send_b_fx" => {
                send_b_fx = Some(decode_fx_slots_array::<SEND_FX_SLOT_COUNT>(v, "send_b_fx")?);
            }
            "master_volume" => {
                master_volume = Some(decode_finite_f32(
                    v,
                    MIN_VOLUME,
                    MAX_VOLUME,
                    "master_volume",
                )?);
            }
            "master_fx" => {
                master_fx = Some(decode_fx_slots_array::<MASTER_FX_SLOT_COUNT>(
                    v,
                    "master_fx",
                )?);
            }
            "send_a_vol" => {
                let Some(raw) = v.as_u64() else {
                    return Err(BundleError::InvalidFieldType("send_a_vol"));
                };
                send_a_vol = Some(raw.min(u64::from(MAX_BUS_VOL)) as u8);
            }
            "send_b_vol" => {
                let Some(raw) = v.as_u64() else {
                    return Err(BundleError::InvalidFieldType("send_b_vol"));
                };
                send_b_vol = Some(raw.min(u64::from(MAX_BUS_VOL)) as u8);
            }
            "master_vol" => {
                let Some(raw) = v.as_u64() else {
                    return Err(BundleError::InvalidFieldType("master_vol"));
                };
                master_vol = Some(raw.min(u64::from(MAX_BUS_VOL)) as u8);
            }
            "send_a_post" => {
                send_a_post = v
                    .as_bool()
                    .ok_or(BundleError::InvalidFieldType("send_a_post"))?;
            }
            "send_b_post" => {
                send_b_post = v
                    .as_bool()
                    .ok_or(BundleError::InvalidFieldType("send_b_post"))?;
            }
            "arranger" => {
                arranger = decode_arranger_cbor(v)?;
            }
            "prophet6" => {
                prophet6 = decode_prophet6_cbor(v)?;
            }
            "clap_slots" => {
                clap_slots = decode_clap_slots_cbor(v, bundle_dir)?;
            }
            "launch_mode" => {
                let Some(tok) = v.as_text() else {
                    return Err(BundleError::InvalidFieldType("launch_mode"));
                };
                launch_mode = LaunchMode::from_token(tok)
                    .ok_or(BundleError::InvalidFieldValue("launch_mode"))?;
            }
            "touch_strip" => {
                touch_strip = decode_touch_strip_cbor(v)?;
            }
            "scale_chord" => {
                scale_chord = decode_scale_chord_cbor(v)?;
            }
            "xy_fx" => {
                xy_fx = Some(decode_xy_fx_cbor(v)?);
            }
            "midi_profile" => {
                midi_profile = decode_midi_profile_cbor(v)?;
            }
            "pro_dj_link" => {
                pro_dj_link = decode_pro_dj_link_cbor(v)?;
            }
            "offline_render" => {
                offline_render = decode_offline_render_cbor(v)?;
            }
            "afs" => {
                if v.as_map().is_some() {
                    if let Some(item) = v.map_get_text("enabled") {
                        afs.enabled = item
                            .as_bool()
                            .ok_or(BundleError::InvalidFieldType("afs.enabled"))?;
                    }
                    if let Some(item) = v.map_get_text("route_mode") {
                        afs.route_mode = decode_u8_range(item, 0, 2, "afs.route_mode")?;
                    }
                    if let Some(item) = v.map_get_text("send_mode") {
                        afs.send_mode = decode_u8_range(item, 0, 2, "afs.send_mode")?;
                    }
                    if let Some(item) = v.map_get_text("send_track") {
                        afs.send_track = decode_i8_field(item, "afs.send_track")?;
                    }
                    if let Some(item) = v.map_get_text("target_kind") {
                        afs.target_kind = decode_u8_range(item, 0, 2, "afs.target_kind")?;
                    }
                    if let Some(item) = v.map_get_text("target_rack") {
                        afs.target_rack = decode_u8_range(item, 0, 15, "afs.target_rack")?;
                    }
                }
            }
            "soft_limiter" => {
                if let Some(b) = v.as_bool() {
                    soft_limiter = b;
                }
            }
            "play_arrangement" => {
                if let Some(b) = v.as_bool() {
                    play_arrangement = b;
                }
            }
            "pattern_quantize" => {
                pattern_quantize = decode_u8_range(v, 0, 5, "pattern_quantize")?;
            }
            "pad_quantize" => {
                pad_quantize = decode_u8_range(v, 0, 5, "pad_quantize")?;
            }
            "rec_quantize" => {
                rec_quantize = decode_u8_range(v, 0, 5, "rec_quantize")?;
            }
            "pad_starts_sequence" => {
                if let Some(b) = v.as_bool() {
                    pad_starts_sequence = b;
                }
            }
            "headphone_volume" => {
                headphone_volume =
                    decode_finite_f32(v, MIN_VOLUME, MAX_VOLUME, "headphone_volume")?;
            }
            "monitor_volume" => {
                monitor_volume = decode_finite_f32(v, MIN_VOLUME, MAX_VOLUME, "monitor_volume")?;
            }
            "sample_pool" => {
                if let Some(arr) = v.as_array() {
                    for item in arr {
                        if item.as_map().is_some() {
                            let id = item
                                .map_get_text("id")
                                .and_then(CborValue::as_text)
                                .unwrap_or("")
                                .to_owned();
                            let path = item
                                .map_get_text("path")
                                .and_then(CborValue::as_text)
                                .unwrap_or("")
                                .to_owned();
                            let name = item
                                .map_get_text("name")
                                .and_then(CborValue::as_text)
                                .unwrap_or("")
                                .to_owned();
                            sample_pool.push(SampleRef { id, path, name });
                        }
                    }
                }
            }
            _ => {
                unknown = unknown.saturating_add(1);
                if unknown > MAX_UNKNOWN_BUNDLE_FIELDS {
                    return Err(BundleError::TooManyUnknownFields);
                }
                unknown_fields.push((key.to_owned(), v.clone()));
            }
        }
    }

    let _ = schema_version.ok_or(BundleError::MissingField("schema_version"))?;
    let mixer_level = match mixer_mode.as_deref() {
        Some("rack_tracks") => MixerLevel::RackTracks(mixer_rack.unwrap_or(RackId::ZERO)),
        _ => MixerLevel::Racks1To16,
    };

    let raw_send_a_ret = send_a_return.ok_or(BundleError::MissingField("send_a_return"))?;
    let raw_send_b_ret = send_b_return.ok_or(BundleError::MissingField("send_b_return"))?;
    let raw_master_vol = master_volume.ok_or(BundleError::MissingField("master_volume"))?;
    let resolved_send_a_vol = send_a_vol.unwrap_or_else(|| linear_to_bus_vol_u8(raw_send_a_ret));
    let resolved_send_b_vol = send_b_vol.unwrap_or_else(|| linear_to_bus_vol_u8(raw_send_b_ret));
    let resolved_master_vol = master_vol.unwrap_or_else(|| linear_to_bus_vol_u8(raw_master_vol));

    Ok(DecodedProjectData {
        bpm_x100: bpm_x100.unwrap_or(DEFAULT_BPM_X100),
        swing_pct: swing_pct.unwrap_or(DEFAULT_SWING_PCT),
        focused_rack: focused_rack.ok_or(BundleError::MissingField("focused_rack"))?,
        selected_track: selected_track.ok_or(BundleError::MissingField("selected_track"))?,
        pattern_launch_scope: scope.ok_or(BundleError::MissingField("pattern_launch_scope"))?,
        mixer_level,
        global_buses: GlobalBusesModel {
            send_a_return: if send_a_vol.is_some() {
                bus_vol_u8_to_linear(resolved_send_a_vol)
            } else {
                raw_send_a_ret
            },
            send_a_fx: send_a_fx.ok_or(BundleError::MissingField("send_a_fx"))?,
            send_b_return: if send_b_vol.is_some() {
                bus_vol_u8_to_linear(resolved_send_b_vol)
            } else {
                raw_send_b_ret
            },
            send_b_fx: send_b_fx.ok_or(BundleError::MissingField("send_b_fx"))?,
            master_volume: if master_vol.is_some() {
                bus_vol_u8_to_linear(resolved_master_vol)
            } else {
                raw_master_vol
            },
            master_fx: master_fx.ok_or(BundleError::MissingField("master_fx"))?,
        },
        send_a_vol: resolved_send_a_vol,
        send_b_vol: resolved_send_b_vol,
        master_vol: resolved_master_vol,
        send_a_post,
        send_b_post,
        arranger,
        prophet6,
        xy_fx: xy_fx.unwrap_or_default(),
        clap_slots,
        launch_mode,
        touch_strip,
        scale_chord,
        midi_profile,
        pro_dj_link,
        afs,
        soft_limiter,
        play_arrangement,
        pattern_quantize,
        pad_quantize,
        rec_quantize,
        pad_starts_sequence,
        headphone_volume,
        monitor_volume,
        sample_pool,
        offline_render,
        unknown_fields,
        source_prj_bytes: None,
    })
}

fn encode_scale_assign_cbor(v: ScaleAssignConfig) -> CborValue {
    CborValue::Map(vec![
        (
            CborValue::Text("scale_type".to_owned()),
            CborValue::Unsigned(u64::from(v.scale_type)),
        ),
        (
            CborValue::Text("key_shift".to_owned()),
            CborValue::from_i64(i64::from(v.key_shift)),
        ),
        (
            CborValue::Text("window_offset".to_owned()),
            CborValue::from_i64(i64::from(v.window_offset)),
        ),
        (
            CborValue::Text("position".to_owned()),
            CborValue::Unsigned(u64::from(v.position)),
        ),
        (
            CborValue::Text("root_note".to_owned()),
            CborValue::Unsigned(u64::from(v.root_note)),
        ),
    ])
}

fn encode_track_cbor(track_idx: usize, track: &TrackModel, active_pattern: u8) -> CborValue {
    let sample_val = match &track.sample_id {
        Some(s) => CborValue::Text(s.clone()),
        None => CborValue::Null,
    };
    let mut fields = vec![
        (
            CborValue::Text("track_index".to_owned()),
            CborValue::Unsigned(track_idx as u64),
        ),
        (
            CborValue::Text("name".to_owned()),
            CborValue::Text(track.name.clone()),
        ),
        (CborValue::Text("sample_id".to_owned()), sample_val),
        (
            CborValue::Text("volume".to_owned()),
            CborValue::Float64(
                finite_clamp(track.volume, MIN_VOLUME, MAX_VOLUME, DEFAULT_VOLUME) as f64,
            ),
        ),
        (
            CborValue::Text("pan".to_owned()),
            CborValue::Float64(finite_clamp(track.pan, MIN_PAN, MAX_PAN, DEFAULT_PAN) as f64),
        ),
        (
            CborValue::Text("send_a".to_owned()),
            CborValue::Float64(finite_clamp(track.send_a, MIN_SEND, MAX_SEND, DEFAULT_SEND) as f64),
        ),
        (
            CborValue::Text("send_b".to_owned()),
            CborValue::Float64(finite_clamp(track.send_b, MIN_SEND, MAX_SEND, DEFAULT_SEND) as f64),
        ),
        (
            CborValue::Text("output_route".to_owned()),
            CborValue::Text(track.output_route.as_str().to_owned()),
        ),
        (
            CborValue::Text("mute".to_owned()),
            CborValue::Bool(track.mute),
        ),
        (
            CborValue::Text("solo".to_owned()),
            CborValue::Bool(track.solo),
        ),
        (
            CborValue::Text("choke_group".to_owned()),
            CborValue::Unsigned(track.choke_group.min(MAX_CHOKE_GROUP) as u64),
        ),
        (
            CborValue::Text("pattern_length".to_owned()),
            CborValue::Unsigned(
                track
                    .pattern_length
                    .clamp(MIN_PATTERN_LENGTH, MAX_PATTERN_LENGTH) as u64,
            ),
        ),
        (
            CborValue::Text("selected_fx_slot".to_owned()),
            CborValue::Unsigned(
                (track.selected_fx_slot as usize).min(TRACK_FX_SLOT_COUNT - 1) as u64,
            ),
        ),
        (
            CborValue::Text("fx_slots".to_owned()),
            CborValue::Array(track.fx_slots.iter().map(encode_fx_slot_cbor).collect()),
        ),
    ];

    // Sparse optional fields for full Wave 1 musician domain state:
    let active_pat = active_pattern.min(MAX_PATTERN_INDEX);
    let synced_active_len = track
        .pattern_length
        .clamp(MIN_PATTERN_LENGTH, MAX_PATTERN_LENGTH);
    let mut encoded_patterns = Vec::new();
    for pat_idx in 0..PATTERN_COUNT {
        let is_active = pat_idx as u8 == active_pat;
        if let Some(pat) = track.pattern(pat_idx as u8) {
            let mut pat_eff = pat.clone();
            if is_active {
                pat_eff.length = synced_active_len;
            }
            if !pat_eff.is_default_empty() {
                encoded_patterns.push(encode_track_pattern_cbor(pat_idx as u8, &pat_eff));
            }
        } else if is_active && synced_active_len != DEFAULT_PATTERN_LENGTH {
            let mut pat_eff = TrackPatternData::new();
            pat_eff.length = synced_active_len;
            encoded_patterns.push(encode_track_pattern_cbor(pat_idx as u8, &pat_eff));
        }
    }
    if !encoded_patterns.is_empty() {
        fields.push((
            CborValue::Text("patterns".to_owned()),
            CborValue::Array(encoded_patterns),
        ));
    }
    if !track.slice_markers.is_empty() {
        fields.push((
            CborValue::Text("slice_markers".to_owned()),
            CborValue::Array(
                track
                    .slice_markers
                    .iter()
                    .map(|&m| CborValue::Unsigned(m as u64))
                    .collect(),
            ),
        ));
    }
    if !track.waveform_peaks.is_empty() {
        let mut raw = Vec::with_capacity(track.waveform_peaks.len() * 2);
        for &(lo, hi) in &track.waveform_peaks {
            raw.push(lo as u8);
            raw.push(hi as u8);
        }
        fields.push((
            CborValue::Text("waveform_peaks".to_owned()),
            CborValue::Bytes(raw),
        ));
    }
    if track.loop_start > 0 || track.loop_end > 0 {
        fields.push((
            CborValue::Text("loop_start".to_owned()),
            CborValue::Unsigned(track.loop_start as u64),
        ));
        fields.push((
            CborValue::Text("loop_end".to_owned()),
            CborValue::Unsigned(track.loop_end as u64),
        ));
    }
    if track.reverse {
        fields.push((CborValue::Text("reverse".to_owned()), CborValue::Bool(true)));
    }
    if track.stretch_mode != StretchMode::Off {
        fields.push((
            CborValue::Text("stretch_mode".to_owned()),
            CborValue::Text(track.stretch_mode.as_str().to_owned()),
        ));
    }
    let clean_ratio = finite_clamp(
        track.stretch_ratio,
        MIN_STRETCH_RATIO,
        MAX_STRETCH_RATIO,
        DEFAULT_STRETCH_RATIO,
    );
    if (clean_ratio - DEFAULT_STRETCH_RATIO).abs() > 1e-6 {
        fields.push((
            CborValue::Text("stretch_ratio".to_owned()),
            CborValue::Float64(f64::from(clean_ratio)),
        ));
    }
    let clean_src_bpm = track.source_bpm_x100.clamp(MIN_BPM_X100, MAX_BPM_X100);
    if clean_src_bpm != DEFAULT_SOURCE_BPM_X100 {
        fields.push((
            CborValue::Text("source_bpm_x100".to_owned()),
            CborValue::Unsigned(u64::from(clean_src_bpm)),
        ));
    }
    if let Some((sc_r, sc_t)) = track.sidechain_source {
        fields.push((
            CborValue::Text("sidechain_source".to_owned()),
            CborValue::Array(vec![
                CborValue::Unsigned(u64::from(sc_r.min((RACK_COUNT - 1) as u8))),
                CborValue::Unsigned(u64::from(sc_t.min((TRACK_COUNT - 1) as u8))),
            ]),
        ));
    }
    if track.sampler_sinc16 {
        fields.push((
            CborValue::Text("sampler_sinc16".to_owned()),
            CborValue::Bool(true),
        ));
    }
    if track.adsr != AdsrConfig::new() {
        fields.push((
            CborValue::Text("adsr".to_owned()),
            CborValue::Map(vec![
                (
                    CborValue::Text("attack_ms".to_owned()),
                    CborValue::Float64(f64::from(track.adsr.attack_ms)),
                ),
                (
                    CborValue::Text("hold_ms".to_owned()),
                    CborValue::Float64(f64::from(track.adsr.hold_ms)),
                ),
                (
                    CborValue::Text("decay_ms".to_owned()),
                    CborValue::Float64(f64::from(track.adsr.decay_ms)),
                ),
                (
                    CborValue::Text("sustain".to_owned()),
                    CborValue::Float64(f64::from(track.adsr.sustain)),
                ),
                (
                    CborValue::Text("release_ms".to_owned()),
                    CborValue::Float64(f64::from(track.adsr.release_ms)),
                ),
                (
                    CborValue::Text("curve".to_owned()),
                    CborValue::Float64(f64::from(track.adsr.curve)),
                ),
                (
                    CborValue::Text("velocity_sensitive".to_owned()),
                    CborValue::Bool(track.adsr.velocity_sensitive),
                ),
                (
                    CborValue::Text("retrigger".to_owned()),
                    CborValue::Bool(track.adsr.retrigger),
                ),
                (
                    CborValue::Text("attack_curve".to_owned()),
                    CborValue::Float64(f64::from(track.adsr.attack_curve)),
                ),
                (
                    CborValue::Text("release_curve".to_owned()),
                    CborValue::Float64(f64::from(track.adsr.release_curve)),
                ),
                (
                    CborValue::Text("tempo_sync".to_owned()),
                    CborValue::Bool(track.adsr.tempo_sync),
                ),
                (
                    CborValue::Text("bypass".to_owned()),
                    CborValue::Bool(track.adsr.bypass),
                ),
            ]),
        ));
    }
    if track.lfo != LfoConfig::new() {
        fields.push((
            CborValue::Text("lfo".to_owned()),
            CborValue::Map(vec![
                (
                    CborValue::Text("shape".to_owned()),
                    CborValue::Unsigned(u64::from(track.lfo.shape.as_u8())),
                ),
                (
                    CborValue::Text("mode".to_owned()),
                    CborValue::Unsigned(u64::from(track.lfo.mode.as_u8())),
                ),
                (
                    CborValue::Text("sync".to_owned()),
                    CborValue::Bool(track.lfo.sync),
                ),
                (
                    CborValue::Text("rate_hz".to_owned()),
                    CborValue::Float64(f64::from(track.lfo.rate_hz)),
                ),
                (
                    CborValue::Text("sync_div".to_owned()),
                    CborValue::Unsigned(u64::from(track.lfo.sync_div)),
                ),
                (
                    CborValue::Text("depth".to_owned()),
                    CborValue::Float64(f64::from(track.lfo.depth)),
                ),
                (
                    CborValue::Text("dest".to_owned()),
                    CborValue::Unsigned(u64::from(track.lfo.dest.as_u8())),
                ),
                (
                    CborValue::Text("phase_deg".to_owned()),
                    CborValue::Unsigned(u64::from(track.lfo.phase_deg)),
                ),
                (
                    CborValue::Text("extra_targets".to_owned()),
                    CborValue::Array(
                        track
                            .lfo
                            .extra_targets
                            .iter()
                            .map(|&x| CborValue::Unsigned(u64::from(x)))
                            .collect(),
                    ),
                ),
                (
                    CborValue::Text("trigger_on".to_owned()),
                    CborValue::Bool(track.lfo.trigger_on),
                ),
                (
                    CborValue::Text("random_seed_count".to_owned()),
                    CborValue::Unsigned(u64::from(track.lfo.random_seed_count)),
                ),
                (
                    CborValue::Text("bypass".to_owned()),
                    CborValue::Bool(track.lfo.bypass),
                ),
                (
                    CborValue::Text("sync_table".to_owned()),
                    CborValue::Unsigned(u64::from(track.lfo.sync_table)),
                ),
            ]),
        ));
    }
    if track
        .mod_matrix
        .iter()
        .any(|s| *s != ModMatrixSlot::empty())
    {
        fields.push((
            CborValue::Text("mod_matrix".to_owned()),
            CborValue::Array(
                track
                    .mod_matrix
                    .iter()
                    .map(|s| {
                        CborValue::Array(vec![
                            CborValue::Unsigned(u64::from(s.source.as_u8())),
                            CborValue::Unsigned(u64::from(s.dest.as_u8())),
                            CborValue::Float64(f64::from(finite_clamp(s.amount, -1.0, 1.0, 0.0))),
                            CborValue::Bool(s.enabled),
                        ])
                    })
                    .collect(),
            ),
        ));
    }
    if track.midi_track != MidiTrackConfig::new(track_idx) {
        fields.push((
            CborValue::Text("midi_track".to_owned()),
            CborValue::Map(vec![
                (
                    CborValue::Text("is_midi".to_owned()),
                    CborValue::Bool(track.midi_track.is_midi_track),
                ),
                (
                    CborValue::Text("channel".to_owned()),
                    CborValue::Unsigned(u64::from(track.midi_track.midi_channel)),
                ),
                (
                    CborValue::Text("program".to_owned()),
                    match track.midi_track.program_change {
                        Some(v) => CborValue::Unsigned(u64::from(v)),
                        None => CborValue::Null,
                    },
                ),
                (
                    CborValue::Text("bank_msb".to_owned()),
                    match track.midi_track.bank_msb {
                        Some(v) => CborValue::Unsigned(u64::from(v)),
                        None => CborValue::Null,
                    },
                ),
                (
                    CborValue::Text("bank_lsb".to_owned()),
                    match track.midi_track.bank_lsb {
                        Some(v) => CborValue::Unsigned(u64::from(v)),
                        None => CborValue::Null,
                    },
                ),
                (
                    CborValue::Text("cc_map".to_owned()),
                    CborValue::Array(
                        track
                            .midi_track
                            .cc_map
                            .iter()
                            .map(|&c| CborValue::Unsigned(u64::from(c)))
                            .collect(),
                    ),
                ),
                (
                    CborValue::Text("notes".to_owned()),
                    CborValue::Array(
                        track
                            .midi_track
                            .notes
                            .iter()
                            .map(|&n| CborValue::Unsigned(u64::from(n)))
                            .collect(),
                    ),
                ),
                (
                    CborValue::Text("velocity".to_owned()),
                    CborValue::Unsigned(u64::from(track.midi_track.velocity)),
                ),
                (
                    CborValue::Text("note_length".to_owned()),
                    CborValue::Unsigned(u64::from(track.midi_track.note_length)),
                ),
                (
                    CborValue::Text("note_bypass".to_owned()),
                    CborValue::Bool(track.midi_track.note_bypass),
                ),
                (
                    CborValue::Text("pitch_bend".to_owned()),
                    CborValue::from_i64(i64::from(track.midi_track.pitch_bend)),
                ),
                (
                    CborValue::Text("aftertouch".to_owned()),
                    CborValue::Unsigned(u64::from(track.midi_track.aftertouch)),
                ),
                (
                    CborValue::Text("cc_bank2".to_owned()),
                    CborValue::Array(
                        track
                            .midi_track
                            .cc_bank2
                            .iter()
                            .map(|&c| CborValue::Unsigned(u64::from(c)))
                            .collect(),
                    ),
                ),
            ]),
        ));
    }

    // B2-02.. track settings
    if track.seq_settings != TrackSeqSettings::new() {
        fields.push((
            CborValue::Text("seq_settings".to_owned()),
            CborValue::Map(vec![
                (
                    CborValue::Text("retrigger_count".to_owned()),
                    CborValue::Unsigned(u64::from(track.seq_settings.retrigger_count)),
                ),
                (
                    CborValue::Text("retrigger_speed_idx".to_owned()),
                    CborValue::Unsigned(u64::from(track.seq_settings.retrigger_speed_idx)),
                ),
                (
                    CborValue::Text("offset".to_owned()),
                    CborValue::from_i64(i64::from(track.seq_settings.offset)),
                ),
                (
                    CborValue::Text("step_shift_area".to_owned()),
                    CborValue::Unsigned(u64::from(track.seq_settings.step_shift_area)),
                ),
                (
                    CborValue::Text("transpose".to_owned()),
                    CborValue::from_i64(i64::from(track.seq_settings.transpose)),
                ),
                (
                    CborValue::Text("step_prob".to_owned()),
                    CborValue::Unsigned(u64::from(track.seq_settings.step_prob)),
                ),
                (
                    CborValue::Text("step_mute".to_owned()),
                    CborValue::Bool(track.seq_settings.step_mute),
                ),
            ]),
        ));
    }
    if track.slice_settings != SliceSettings::new() {
        fields.push((
            CborValue::Text("slice_settings".to_owned()),
            CborValue::Map(vec![
                (
                    CborValue::Text("grid_count".to_owned()),
                    CborValue::Unsigned(u64::from(track.slice_settings.grid_count)),
                ),
                (
                    CborValue::Text("window_offset".to_owned()),
                    CborValue::from_i64(i64::from(track.slice_settings.window_offset)),
                ),
                (
                    CborValue::Text("colour_scheme".to_owned()),
                    CborValue::Unsigned(u64::from(track.slice_settings.colour_scheme)),
                ),
            ]),
        ));
    }
    if track.pad_scale != ScaleAssignConfig::new() {
        fields.push((
            CborValue::Text("pad_scale".to_owned()),
            encode_scale_assign_cbor(track.pad_scale),
        ));
    }
    if track.midi_scale != ScaleAssignConfig::new() {
        fields.push((
            CborValue::Text("midi_scale".to_owned()),
            encode_scale_assign_cbor(track.midi_scale),
        ));
    }
    if track.send_a_pre_fader {
        fields.push((
            CborValue::Text("send_a_pre_fader".to_owned()),
            CborValue::Bool(true),
        ));
    }
    if track.send_b_pre_fader {
        fields.push((
            CborValue::Text("send_b_pre_fader".to_owned()),
            CborValue::Bool(true),
        ));
    }
    if track.send_channel != 0 {
        fields.push((
            CborValue::Text("send_channel".to_owned()),
            CborValue::Unsigned(u64::from(track.send_channel)),
        ));
    }
    if let Some(pi) = &track.plugin_instrument {
        fields.push((
            CborValue::Text("plugin_instrument".to_owned()),
            CborValue::Map(vec![
                (
                    CborValue::Text("id".to_owned()),
                    CborValue::Text(pi.id.clone()),
                ),
                (
                    CborValue::Text("name".to_owned()),
                    CborValue::Text(pi.name.clone()),
                ),
                (
                    CborValue::Text("state".to_owned()),
                    CborValue::Text(pi.state.clone()),
                ),
                (
                    CborValue::Text("bypass".to_owned()),
                    CborValue::Bool(pi.bypass),
                ),
                (
                    CborValue::Text("preset".to_owned()),
                    CborValue::Text(pi.preset.clone()),
                ),
            ]),
        ));
    }
    if track.motion_rec {
        fields.push((
            CborValue::Text("motion_rec".to_owned()),
            CborValue::Bool(true),
        ));
    }
    if track.mute_mode != MuteMode::Sound {
        fields.push((
            CborValue::Text("mute_mode".to_owned()),
            CborValue::Unsigned(if matches!(track.mute_mode, MuteMode::Steps) {
                1
            } else {
                0
            }),
        ));
    }
    if track.colour != 0 {
        fields.push((
            CborValue::Text("colour".to_owned()),
            CborValue::Unsigned(u64::from(track.colour)),
        ));
    }
    if track.category != 0 {
        fields.push((
            CborValue::Text("category".to_owned()),
            CborValue::Unsigned(u64::from(track.category)),
        ));
    }
    if track.input_source != 0 {
        fields.push((
            CborValue::Text("input_source".to_owned()),
            CborValue::Unsigned(u64::from(track.input_source)),
        ));
    }
    if track.thru_bypass {
        fields.push((
            CborValue::Text("thru_bypass".to_owned()),
            CborValue::Bool(true),
        ));
    }

    for (uk, uv) in track
        .unknown_cbor_fields
        .iter()
        .take(MAX_UNKNOWN_BUNDLE_FIELDS)
    {
        if !fields.iter().any(|(k, _)| k.as_text() == Some(uk.as_str())) {
            fields.push((CborValue::Text(uk.clone()), uv.clone()));
        }
    }

    CborValue::Map(fields)
}

fn encode_track_pattern_cbor(pat_idx: u8, pat: &TrackPatternData) -> CborValue {
    let mut steps_arr = Vec::new();
    for (idx, st) in pat.steps.iter().enumerate() {
        if st.is_default_empty() {
            continue;
        }
        let (ck, cn, cd) = st.condition.to_code();
        let plocks_arr = CborValue::Array(
            st.p_locks
                .iter()
                .map(|opt| match opt {
                    Some(v) => {
                        CborValue::Float64(f64::from(finite_clamp(*v, 0.0, 1.0, DEFAULT_FX_PARAM)))
                    }
                    None => CborValue::Null,
                })
                .collect(),
        );
        steps_arr.push(CborValue::Map(vec![
            (
                CborValue::Text("i".to_owned()),
                CborValue::Unsigned(idx as u64),
            ),
            (CborValue::Text("a".to_owned()), CborValue::Bool(st.active)),
            (
                CborValue::Text("k".to_owned()),
                CborValue::Unsigned(u64::from(st.kind.as_u8())),
            ),
            (
                CborValue::Text("v".to_owned()),
                CborValue::Unsigned(u64::from(st.velocity)),
            ),
            (
                CborValue::Text("pr".to_owned()),
                CborValue::Unsigned(u64::from(st.probability)),
            ),
            (
                CborValue::Text("m".to_owned()),
                CborValue::from_i64(i64::from(st.micro_offset)),
            ),
            (
                CborValue::Text("r".to_owned()),
                CborValue::Unsigned(u64::from(st.ratchet)),
            ),
            (
                CborValue::Text("pt".to_owned()),
                CborValue::from_i64(i64::from(st.pitch)),
            ),
            (
                CborValue::Text("g".to_owned()),
                CborValue::Unsigned(u64::from(st.gate_ticks)),
            ),
            (
                CborValue::Text("ck".to_owned()),
                CborValue::Unsigned(u64::from(ck)),
            ),
            (
                CborValue::Text("cn".to_owned()),
                CborValue::Unsigned(u64::from(cn)),
            ),
            (
                CborValue::Text("cd".to_owned()),
                CborValue::Unsigned(u64::from(cd)),
            ),
            (CborValue::Text("pl".to_owned()), plocks_arr),
        ]));
    }
    let mut motion_arr = Vec::new();
    for lane in 0..MOTION_LANE_COUNT {
        if pat.motion_enabled[lane] {
            motion_arr.push(CborValue::Array(vec![
                CborValue::Unsigned(lane as u64),
                CborValue::Bytes(pat.motion_lanes[lane].to_vec()),
            ]));
        }
    }
    let mut map = vec![
        (
            CborValue::Text("index".to_owned()),
            CborValue::Unsigned(u64::from(pat_idx)),
        ),
        (
            CborValue::Text("length".to_owned()),
            CborValue::Unsigned(u64::from(pat.length)),
        ),
        (
            CborValue::Text("steps".to_owned()),
            CborValue::Array(steps_arr),
        ),
    ];
    if let Some(sw) = pat.swing_pct {
        map.push((
            CborValue::Text("swing_pct".to_owned()),
            CborValue::Unsigned(u64::from(sw)),
        ));
    }
    if !motion_arr.is_empty() {
        map.push((
            CborValue::Text("motion".to_owned()),
            CborValue::Array(motion_arr),
        ));
    }
    if !pat.step_locks.is_empty() {
        let locks: Vec<CborValue> = pat
            .step_locks
            .iter()
            .map(|l| {
                CborValue::Map(vec![
                    (
                        CborValue::Text("step".to_owned()),
                        CborValue::Unsigned(u64::from(l.step)),
                    ),
                    (
                        CborValue::Text("slot".to_owned()),
                        CborValue::Unsigned(u64::from(l.slot as u16)),
                    ),
                    (
                        CborValue::Text("value".to_owned()),
                        CborValue::Float64(f64::from(l.value)),
                    ),
                    (
                        CborValue::Text("change".to_owned()),
                        CborValue::Unsigned(u64::from(l.change as u8)),
                    ),
                ])
            })
            .collect();
        map.push((
            CborValue::Text("step_locks".to_owned()),
            CborValue::Array(locks),
        ));
    }
    CborValue::Map(map)
}

fn decode_track_pattern_cbor(
    val: &CborValue,
) -> Result<Option<(u8, TrackPatternData)>, BundleError> {
    let Some(idx) = val.map_get_text("index").and_then(CborValue::as_u64) else {
        return Ok(None);
    };
    if idx >= PATTERN_COUNT as u64 {
        return Ok(None);
    }
    let mut pat = TrackPatternData::new();
    if let Some(len) = val.map_get_text("length").and_then(CborValue::as_u64) {
        pat.length = len.clamp(u64::from(MIN_PATTERN_LENGTH), u64::from(MAX_PATTERN_LENGTH)) as u8;
    }
    if let Some(sw) = val.map_get_text("swing_pct").and_then(CborValue::as_u64) {
        pat.swing_pct = Some(sw.min(u64::from(MAX_SWING_PCT)) as u8);
    }
    if let Some(steps) = val.map_get_text("steps").and_then(CborValue::as_array) {
        for item in steps {
            let Some(si) = item.map_get_text("i").and_then(CborValue::as_u64) else {
                continue;
            };
            if si >= STEPS_PER_PATTERN as u64 {
                continue;
            }
            let mut st = StepData::empty();
            if let Some(a) = item.map_get_text("a").and_then(CborValue::as_bool) {
                st.active = a;
            }
            if let Some(k) = item.map_get_text("k").and_then(CborValue::as_u64) {
                st.kind = StepKind::from_u8(k.min(4) as u8);
            }
            if let Some(v) = item.map_get_text("v").and_then(CborValue::as_u64) {
                st.velocity = v.clamp(1, 127) as u8;
            }
            if let Some(pr) = item.map_get_text("pr").and_then(CborValue::as_u64) {
                st.probability = pr.min(100) as u8;
            }
            if let Some(m) = item.map_get_text("m").and_then(CborValue::as_i64) {
                st.micro_offset = m.clamp(-24, 24) as i8;
            }
            if let Some(r) = item.map_get_text("r").and_then(CborValue::as_u64) {
                st.ratchet = r.clamp(1, 8) as u8;
            }
            if let Some(pt) = item.map_get_text("pt").and_then(CborValue::as_i64) {
                st.pitch = pt.clamp(-24, 24) as i8;
            }
            if let Some(g) = item.map_get_text("g").and_then(CborValue::as_u64) {
                st.gate_ticks = g.clamp(1, 3_840) as u16;
            }
            let ck = item
                .map_get_text("ck")
                .and_then(CborValue::as_u64)
                .unwrap_or(0)
                .min(8) as u8;
            let cn = item
                .map_get_text("cn")
                .and_then(CborValue::as_u64)
                .unwrap_or(1)
                .clamp(1, 8) as u8;
            let cd = item
                .map_get_text("cd")
                .and_then(CborValue::as_u64)
                .unwrap_or(1)
                .clamp(1, 8) as u8;
            st.condition = TrigCondition::from_code(ck, cn, cd);
            if let Some(pl) = item.map_get_text("pl").and_then(CborValue::as_array) {
                for (pi, pv) in pl.iter().take(PLOCK_COUNT).enumerate() {
                    if let Some(f) = pv.as_f64() {
                        st.p_locks[pi] = Some(finite_clamp(f as f32, 0.0, 1.0, DEFAULT_FX_PARAM));
                    }
                }
            }
            let Some(si_idx) = usize::try_from(si).ok() else {
                continue;
            };
            if si_idx >= STEPS_PER_PATTERN {
                continue;
            }
            pat.steps[si_idx] = st.sanitized();
        }
    }
    if let Some(motion) = val.map_get_text("motion").and_then(CborValue::as_array) {
        for item in motion {
            if let Some(pair) = item.as_array() {
                if pair.len() == 2 {
                    if let (Some(lane), Some(raw)) = (pair[0].as_u64(), pair[1].as_bytes()) {
                        let Some(l) = usize::try_from(lane).ok() else {
                            continue;
                        };
                        if l < MOTION_LANE_COUNT {
                            let n = raw.len().min(STEPS_PER_PATTERN);
                            pat.motion_lanes[l][..n].copy_from_slice(&raw[..n]);
                            pat.motion_enabled[l] = true;
                        }
                    }
                }
            }
        }
    }
    if let Some(locks) = val.map_get_text("step_locks").and_then(CborValue::as_array) {
        for item in locks {
            let Some(step) = item.map_get_text("step").and_then(CborValue::as_u64) else {
                continue;
            };
            let Some(slot_u) = item.map_get_text("slot").and_then(CborValue::as_u64) else {
                continue;
            };
            let Ok(step_u8) = u8::try_from(step) else {
                return Err(BundleError::InvalidFieldValue("track.pattern.step_locks"));
            };
            if usize::from(step_u8) >= STEPS_PER_PATTERN {
                return Err(BundleError::InvalidFieldValue("track.pattern.step_locks"));
            }
            let value = item
                .map_get_text("value")
                .and_then(CborValue::as_f64)
                .unwrap_or(0.0);
            if !value.is_finite() || !(0.0..=1.0).contains(&value) {
                return Err(BundleError::InvalidFieldValue("track.pattern.step_locks"));
            }
            let change_raw = item
                .map_get_text("change")
                .and_then(CborValue::as_u64)
                .unwrap_or(0);
            let Ok(change) = u8::try_from(change_raw) else {
                return Err(BundleError::InvalidFieldValue("track.pattern.step_locks"));
            };
            let Some(slot) = usize::try_from(slot_u).ok().and_then(LockSlot::from_index) else {
                continue;
            };
            let lock = ModelStepLock {
                step: step_u8,
                slot,
                value: value as f32,
                change: sp16_seq::LockChange::from_u8(change),
            };
            pat.set_step_lock(lock);
        }
    }
    let Ok(pat_idx) = u8::try_from(idx) else {
        return Ok(None);
    };
    Ok(Some((pat_idx, pat)))
}

fn decode_scale_assign_cbor(
    val: &CborValue,
    field: &'static str,
) -> Result<ScaleAssignConfig, BundleError> {
    let mut out = ScaleAssignConfig::new();
    if let Some(u) = val.map_get_text("scale_type").and_then(CborValue::as_u64) {
        out.scale_type = u8::try_from(u).map_err(|_| BundleError::InvalidFieldValue(field))?;
    }
    if let Some(i) = val.map_get_text("key_shift").and_then(CborValue::as_i64) {
        out.key_shift = i8::try_from(i).map_err(|_| BundleError::InvalidFieldValue(field))?;
    }
    if let Some(i) = val
        .map_get_text("window_offset")
        .and_then(CborValue::as_i64)
    {
        out.window_offset = i8::try_from(i).map_err(|_| BundleError::InvalidFieldValue(field))?;
    }
    if let Some(u) = val.map_get_text("position").and_then(CborValue::as_u64) {
        out.position = u8::try_from(u).map_err(|_| BundleError::InvalidFieldValue(field))?;
    }
    if let Some(u) = val.map_get_text("root_note").and_then(CborValue::as_u64) {
        out.root_note = u8::try_from(u).map_err(|_| BundleError::InvalidFieldValue(field))?;
    }
    Ok(out)
}

fn decode_track_cbor(expected_idx: usize, val: &CborValue) -> Result<TrackModel, BundleError> {
    let Some(entries) = val.as_map() else {
        return Err(BundleError::InvalidFieldType("track"));
    };

    let mut track_index: Option<usize> = None;
    let mut name: Option<String> = None;
    let mut sample_id: Option<Option<String>> = None;
    let mut volume: Option<f32> = None;
    let mut pan: Option<f32> = None;
    let mut send_a: Option<f32> = None;
    let mut send_b: Option<f32> = None;
    let mut output_route: Option<OutputRoute> = None;
    let mut mute: Option<bool> = None;
    let mut solo: Option<bool> = None;
    let mut choke_group: Option<u8> = None;
    let mut pattern_length: Option<u8> = None;
    let mut selected_fx_slot: Option<u8> = None;
    let mut fx_slots: Option<[FxSlotState; TRACK_FX_SLOT_COUNT]> = None;
    let mut base = TrackModel::new(expected_idx);
    let mut unknown = 0usize;

    for (k, v) in entries {
        let Some(key) = k.as_text() else {
            return Err(BundleError::InvalidFieldType("track_key"));
        };
        match key {
            "track_index" => {
                let Some(raw) = v.as_u64() else {
                    return Err(BundleError::InvalidFieldType("track.track_index"));
                };
                if raw != expected_idx as u64 {
                    return Err(BundleError::InvalidFieldValue("track.track_index"));
                }
                track_index = Some(expected_idx);
            }
            "name" => {
                let Some(s) = v.as_text() else {
                    return Err(BundleError::InvalidFieldType("track.name"));
                };
                if s.len() > 64 || s.contains('\0') {
                    return Err(BundleError::InvalidFieldValue("track.name"));
                }
                name = Some(s.to_owned());
            }
            "sample_id" => match v {
                CborValue::Null => sample_id = Some(None),
                CborValue::Text(s) => {
                    if !is_safe_rel_asset_path(s) {
                        return Err(BundleError::InvalidFieldValue("track.sample_id"));
                    }
                    sample_id = Some(Some(s.clone()));
                }
                _ => return Err(BundleError::InvalidFieldType("track.sample_id")),
            },
            "volume" => {
                volume = Some(decode_finite_f32(
                    v,
                    MIN_VOLUME,
                    MAX_VOLUME,
                    "track.volume",
                )?);
            }
            "pan" => {
                pan = Some(decode_finite_f32(v, MIN_PAN, MAX_PAN, "track.pan")?);
            }
            "send_a" => {
                send_a = Some(decode_finite_f32(v, MIN_SEND, MAX_SEND, "track.send_a")?);
            }
            "send_b" => {
                send_b = Some(decode_finite_f32(v, MIN_SEND, MAX_SEND, "track.send_b")?);
            }
            "output_route" => {
                let Some(tok) = v.as_text() else {
                    return Err(BundleError::InvalidFieldType("track.output_route"));
                };
                let parsed = OutputRoute::from_token(tok)
                    .ok_or(BundleError::InvalidFieldValue("track.output_route"))?;
                output_route = Some(parsed);
            }
            "mute" => {
                mute = Some(
                    v.as_bool()
                        .ok_or(BundleError::InvalidFieldType("track.mute"))?,
                );
            }
            "solo" => {
                solo = Some(
                    v.as_bool()
                        .ok_or(BundleError::InvalidFieldType("track.solo"))?,
                );
            }
            "choke_group" => {
                let Some(raw) = v.as_u64() else {
                    return Err(BundleError::InvalidFieldType("track.choke_group"));
                };
                let Ok(cg) = u8::try_from(raw) else {
                    return Err(BundleError::InvalidFieldValue("track.choke_group"));
                };
                if cg > MAX_CHOKE_GROUP {
                    return Err(BundleError::InvalidFieldValue("track.choke_group"));
                }
                choke_group = Some(cg);
            }
            "pattern_length" => {
                let Some(raw) = v.as_u64() else {
                    return Err(BundleError::InvalidFieldType("track.pattern_length"));
                };
                let Ok(len) = u8::try_from(raw) else {
                    return Err(BundleError::InvalidFieldValue("track.pattern_length"));
                };
                if !(MIN_PATTERN_LENGTH..=MAX_PATTERN_LENGTH).contains(&len) {
                    return Err(BundleError::InvalidFieldValue("track.pattern_length"));
                }
                pattern_length = Some(len);
            }
            "selected_fx_slot" => {
                let Some(raw) = v.as_u64() else {
                    return Err(BundleError::InvalidFieldType("track.selected_fx_slot"));
                };
                let Ok(slot) = u8::try_from(raw) else {
                    return Err(BundleError::InvalidFieldValue("track.selected_fx_slot"));
                };
                if slot as usize >= TRACK_FX_SLOT_COUNT {
                    return Err(BundleError::InvalidFieldValue("track.selected_fx_slot"));
                }
                selected_fx_slot = Some(slot);
            }
            "fx_slots" => {
                fx_slots = Some(decode_fx_slots_array::<TRACK_FX_SLOT_COUNT>(
                    v,
                    "track.fx_slots",
                )?);
            }
            "patterns" => {
                if let Some(arr) = v.as_array() {
                    for item in arr {
                        if let Some((pat_idx, pat)) = decode_track_pattern_cbor(item)? {
                            *base.pattern_mut(pat_idx) = pat;
                        }
                    }
                }
            }
            "slice_markers" => {
                if let Some(arr) = v.as_array() {
                    let markers: Vec<usize> = arr
                        .iter()
                        .filter_map(|x| x.as_u64().and_then(|u| usize::try_from(u).ok()))
                        .collect();
                    base.slice_markers = WaveEditState::sanitize_slice_markers(markers, 0);
                }
            }
            "waveform_peaks" => {
                if let Some(raw) = v.as_bytes() {
                    let peaks: Vec<(i8, i8)> = raw
                        .chunks_exact(2)
                        .map(|c| (c[0] as i8, c[1] as i8))
                        .collect();
                    base.waveform_peaks = WaveEditState::sanitize_waveform_peaks(peaks);
                }
            }
            "loop_start" => {
                if let Some(u) = v.as_u64().and_then(|x| usize::try_from(x).ok()) {
                    base.loop_start = u;
                }
            }
            "loop_end" => {
                if let Some(u) = v.as_u64().and_then(|x| usize::try_from(x).ok()) {
                    base.loop_end = u;
                }
            }
            "reverse" => {
                if let Some(b) = v.as_bool() {
                    base.reverse = b;
                }
            }
            "stretch_mode" => {
                if let Some(tok) = v.as_text().and_then(StretchMode::from_token) {
                    base.stretch_mode = tok;
                }
            }
            "stretch_ratio" => {
                base.stretch_ratio = decode_finite_f32(
                    v,
                    MIN_STRETCH_RATIO,
                    MAX_STRETCH_RATIO,
                    "track.stretch_ratio",
                )?;
            }
            "source_bpm_x100" => {
                let Some(raw) = v.as_u64() else {
                    return Err(BundleError::InvalidFieldType("track.source_bpm_x100"));
                };
                if raw < u64::from(MIN_BPM_X100) || raw > u64::from(MAX_BPM_X100) {
                    return Err(BundleError::InvalidFieldValue("track.source_bpm_x100"));
                }
                base.source_bpm_x100 = raw as u16;
            }
            "sidechain_source" => match v {
                CborValue::Null => base.sidechain_source = None,
                CborValue::Array(pair) if pair.len() == 2 => {
                    let Some(r_u64) = pair[0].as_u64() else {
                        return Err(BundleError::InvalidFieldType("track.sidechain_source"));
                    };
                    let Some(t_u64) = pair[1].as_u64() else {
                        return Err(BundleError::InvalidFieldType("track.sidechain_source"));
                    };
                    if r_u64 >= RACK_COUNT as u64 || t_u64 >= TRACK_COUNT as u64 {
                        return Err(BundleError::InvalidFieldValue("track.sidechain_source"));
                    }
                    base.sidechain_source = Some((r_u64 as u8, t_u64 as u8));
                }
                _ => return Err(BundleError::InvalidFieldType("track.sidechain_source")),
            },
            "sampler_sinc16" => {
                let Some(b) = v.as_bool() else {
                    return Err(BundleError::InvalidFieldType("track.sampler_sinc16"));
                };
                base.sampler_sinc16 = b;
            }
            "adsr" => {
                let mut adsr = AdsrConfig::new();
                if let Some(arr) = v.as_array() {
                    if arr.len() >= 6 {
                        if let Some(f) = arr[0].as_f64() {
                            adsr.attack_ms = f as f32;
                        }
                        if let Some(f) = arr[1].as_f64() {
                            adsr.hold_ms = f as f32;
                        }
                        if let Some(f) = arr[2].as_f64() {
                            adsr.decay_ms = f as f32;
                        }
                        if let Some(f) = arr[3].as_f64() {
                            adsr.sustain = f as f32;
                        }
                        if let Some(f) = arr[4].as_f64() {
                            adsr.release_ms = f as f32;
                        }
                        if let Some(f) = arr[5].as_f64() {
                            adsr.curve = f as f32;
                        }
                        if arr.len() >= 12 {
                            if let Some(b) = arr[6].as_bool() {
                                adsr.velocity_sensitive = b;
                            }
                            if let Some(b) = arr[7].as_bool() {
                                adsr.retrigger = b;
                            }
                            if let Some(f) = arr[8].as_f64() {
                                adsr.attack_curve = f as f32;
                            }
                            if let Some(f) = arr[9].as_f64() {
                                adsr.release_curve = f as f32;
                            }
                            if let Some(b) = arr[10].as_bool() {
                                adsr.tempo_sync = b;
                            }
                            if let Some(b) = arr[11].as_bool() {
                                adsr.bypass = b;
                            }
                        }
                    }
                } else if v.as_map().is_some() {
                    if let Some(f) = v.map_get_text("attack_ms").and_then(CborValue::as_f64) {
                        adsr.attack_ms = f as f32;
                    }
                    if let Some(f) = v.map_get_text("hold_ms").and_then(CborValue::as_f64) {
                        adsr.hold_ms = f as f32;
                    }
                    if let Some(f) = v.map_get_text("decay_ms").and_then(CborValue::as_f64) {
                        adsr.decay_ms = f as f32;
                    }
                    if let Some(f) = v.map_get_text("sustain").and_then(CborValue::as_f64) {
                        adsr.sustain = f as f32;
                    }
                    if let Some(f) = v.map_get_text("release_ms").and_then(CborValue::as_f64) {
                        adsr.release_ms = f as f32;
                    }
                    if let Some(f) = v.map_get_text("curve").and_then(CborValue::as_f64) {
                        adsr.curve = f as f32;
                    }
                    if let Some(b) = v
                        .map_get_text("velocity_sensitive")
                        .and_then(CborValue::as_bool)
                    {
                        adsr.velocity_sensitive = b;
                    }
                    if let Some(b) = v.map_get_text("retrigger").and_then(CborValue::as_bool) {
                        adsr.retrigger = b;
                    }
                    if let Some(f) = v.map_get_text("attack_curve").and_then(CborValue::as_f64) {
                        adsr.attack_curve = f as f32;
                    }
                    if let Some(f) = v.map_get_text("release_curve").and_then(CborValue::as_f64) {
                        adsr.release_curve = f as f32;
                    }
                    if let Some(b) = v.map_get_text("tempo_sync").and_then(CborValue::as_bool) {
                        adsr.tempo_sync = b;
                    }
                    if let Some(b) = v.map_get_text("bypass").and_then(CborValue::as_bool) {
                        adsr.bypass = b;
                    }
                }
                base.adsr = adsr.sanitized();
            }
            "lfo" => {
                let mut lfo = LfoConfig::new();
                if let Some(u) = v.map_get_text("shape").and_then(CborValue::as_u64) {
                    lfo.shape = LfoShape::from_u8(u.min(7) as u8);
                }
                if let Some(u) = v.map_get_text("mode").and_then(CborValue::as_u64) {
                    lfo.mode = LfoMode::from_u8(u.min(3) as u8);
                }
                if let Some(b) = v.map_get_text("sync").and_then(CborValue::as_bool) {
                    lfo.sync = b;
                }
                if let Some(f) = v.map_get_text("rate_hz").and_then(CborValue::as_f64) {
                    lfo.rate_hz = f as f32;
                }
                if let Some(u) = v.map_get_text("sync_div").and_then(CborValue::as_u64) {
                    lfo.sync_div = u.min(15) as u8;
                }
                if let Some(f) = v.map_get_text("depth").and_then(CborValue::as_f64) {
                    lfo.depth = f as f32;
                }
                if let Some(u) = v.map_get_text("dest").and_then(CborValue::as_u64) {
                    lfo.dest = LfoDest::from_u8(u.min(9) as u8);
                }
                if let Some(u) = v.map_get_text("phase_deg").and_then(CborValue::as_u64) {
                    lfo.phase_deg = (u % 360) as u16;
                }
                if let Some(arr) = v
                    .map_get_text("extra_targets")
                    .and_then(CborValue::as_array)
                {
                    for (i, item) in arr.iter().take(3).enumerate() {
                        if let Some(u) = item.as_u64() {
                            lfo.extra_targets[i] = u as u8;
                        }
                    }
                }
                if let Some(b) = v.map_get_text("trigger_on").and_then(CborValue::as_bool) {
                    lfo.trigger_on = b;
                }
                if let Some(u) = v
                    .map_get_text("random_seed_count")
                    .and_then(CborValue::as_u64)
                {
                    lfo.random_seed_count = u8::try_from(u).map_err(|_| {
                        BundleError::InvalidFieldValue("track.lfo.random_seed_count")
                    })?;
                }
                if let Some(b) = v.map_get_text("bypass").and_then(CborValue::as_bool) {
                    lfo.bypass = b;
                }
                if let Some(u) = v.map_get_text("sync_table").and_then(CborValue::as_u64) {
                    lfo.sync_table = u8::try_from(u)
                        .map_err(|_| BundleError::InvalidFieldValue("track.lfo.sync_table"))?;
                }
                base.lfo = lfo.sanitized();
            }
            "mod_matrix" => {
                if let Some(arr) = v.as_array() {
                    for (i, item) in arr.iter().take(MOD_MATRIX_SLOT_COUNT).enumerate() {
                        if let Some(quad) = item.as_array() {
                            if quad.len() >= 4 {
                                let src = quad[0].as_u64().unwrap_or(0).min(7) as u8;
                                let dst = quad[1].as_u64().unwrap_or(0).min(9) as u8;
                                let amt = quad[2].as_f64().unwrap_or(0.0) as f32;
                                let en = quad[3].as_bool().unwrap_or(false);
                                base.mod_matrix[i] = ModMatrixSlot {
                                    source: ModSource::from_u8(src),
                                    dest: LfoDest::from_u8(dst),
                                    amount: amt,
                                    enabled: en,
                                }
                                .sanitized();
                            }
                        }
                    }
                }
            }
            "seq_settings" => {
                let mut ss = TrackSeqSettings::new();
                if let Some(u) = v
                    .map_get_text("retrigger_count")
                    .and_then(CborValue::as_u64)
                {
                    ss.retrigger_count = u8::try_from(u).map_err(|_| {
                        BundleError::InvalidFieldValue("track.seq_settings.retrigger_count")
                    })?;
                }
                if let Some(u) = v
                    .map_get_text("retrigger_speed_idx")
                    .and_then(CborValue::as_u64)
                {
                    ss.retrigger_speed_idx = u8::try_from(u).map_err(|_| {
                        BundleError::InvalidFieldValue("track.seq_settings.retrigger_speed_idx")
                    })?;
                }
                if let Some(i) = v.map_get_text("offset").and_then(CborValue::as_i64) {
                    ss.offset = i8::try_from(i)
                        .map_err(|_| BundleError::InvalidFieldValue("track.seq_settings.offset"))?;
                }
                if let Some(u) = v
                    .map_get_text("step_shift_area")
                    .and_then(CborValue::as_u64)
                {
                    ss.step_shift_area = u8::try_from(u).map_err(|_| {
                        BundleError::InvalidFieldValue("track.seq_settings.step_shift_area")
                    })?;
                }
                if let Some(i) = v.map_get_text("transpose").and_then(CborValue::as_i64) {
                    ss.transpose = i8::try_from(i).map_err(|_| {
                        BundleError::InvalidFieldValue("track.seq_settings.transpose")
                    })?;
                }
                if let Some(u) = v.map_get_text("step_prob").and_then(CborValue::as_u64) {
                    ss.step_prob = u8::try_from(u).map_err(|_| {
                        BundleError::InvalidFieldValue("track.seq_settings.step_prob")
                    })?;
                }
                if let Some(b) = v.map_get_text("step_mute").and_then(CborValue::as_bool) {
                    ss.step_mute = b;
                }
                base.seq_settings = ss;
            }
            "slice_settings" => {
                let mut sl = SliceSettings::new();
                if let Some(u) = v.map_get_text("grid_count").and_then(CborValue::as_u64) {
                    sl.grid_count = u8::try_from(u).map_err(|_| {
                        BundleError::InvalidFieldValue("track.slice_settings.grid_count")
                    })?;
                }
                if let Some(i) = v.map_get_text("window_offset").and_then(CborValue::as_i64) {
                    sl.window_offset = i32::try_from(i).map_err(|_| {
                        BundleError::InvalidFieldValue("track.slice_settings.window_offset")
                    })?;
                }
                if let Some(u) = v.map_get_text("colour_scheme").and_then(CborValue::as_u64) {
                    sl.colour_scheme = u8::try_from(u).map_err(|_| {
                        BundleError::InvalidFieldValue("track.slice_settings.colour_scheme")
                    })?;
                }
                base.slice_settings = sl;
            }
            "pad_scale" => {
                base.pad_scale = decode_scale_assign_cbor(v, "track.pad_scale")?;
            }
            "midi_scale" => {
                base.midi_scale = decode_scale_assign_cbor(v, "track.midi_scale")?;
            }
            "send_a_pre_fader" => {
                if let Some(b) = v.as_bool() {
                    base.send_a_pre_fader = b;
                }
            }
            "send_b_pre_fader" => {
                if let Some(b) = v.as_bool() {
                    base.send_b_pre_fader = b;
                }
            }
            "send_channel" => {
                if let Some(u) = v.as_u64() {
                    base.send_channel = u8::try_from(u)
                        .map_err(|_| BundleError::InvalidFieldValue("track.send_channel"))?;
                }
            }
            "plugin_instrument" => {
                let mut pi = PluginInstrumentConfig::default();
                if let Some(s) = v.map_get_text("id").and_then(CborValue::as_text) {
                    pi.id = s.to_owned();
                }
                if let Some(s) = v.map_get_text("name").and_then(CborValue::as_text) {
                    pi.name = s.to_owned();
                }
                if let Some(s) = v.map_get_text("state").and_then(CborValue::as_text) {
                    pi.state = s.to_owned();
                }
                if let Some(b) = v.map_get_text("bypass").and_then(CborValue::as_bool) {
                    pi.bypass = b;
                }
                if let Some(s) = v.map_get_text("preset").and_then(CborValue::as_text) {
                    pi.preset = s.to_owned();
                }
                base.plugin_instrument = Some(pi);
            }
            "motion_rec" => {
                if let Some(b) = v.as_bool() {
                    base.motion_rec = b;
                }
            }
            "mute_mode" => {
                if let Some(u) = v.as_u64() {
                    base.mute_mode = if u == 1 {
                        MuteMode::Steps
                    } else {
                        MuteMode::Sound
                    };
                }
            }
            "colour" => {
                if let Some(u) = v.as_u64() {
                    base.colour = u as u8;
                }
            }
            "category" => {
                if let Some(u) = v.as_u64() {
                    base.category = u as u8;
                }
            }
            "input_source" => {
                if let Some(u) = v.as_u64() {
                    base.input_source = u as u8;
                }
            }
            "thru_bypass" => {
                if let Some(b) = v.as_bool() {
                    base.thru_bypass = b;
                }
            }
            "midi_track" => {
                let mut mt = MidiTrackConfig::new(expected_idx);
                if let Some(b) = v.map_get_text("is_midi").and_then(CborValue::as_bool) {
                    mt.is_midi_track = b;
                }
                if let Some(u) = v.map_get_text("channel").and_then(CborValue::as_u64) {
                    mt.midi_channel = u.clamp(1, 16) as u8;
                }
                if let Some(u) = v.map_get_text("program").and_then(CborValue::as_u64) {
                    mt.program_change = Some(u.min(127) as u8);
                }
                if let Some(u) = v.map_get_text("bank_msb").and_then(CborValue::as_u64) {
                    mt.bank_msb = Some(u.min(127) as u8);
                }
                if let Some(u) = v.map_get_text("bank_lsb").and_then(CborValue::as_u64) {
                    mt.bank_lsb = Some(u.min(127) as u8);
                }
                if let Some(arr) = v.map_get_text("cc_map").and_then(CborValue::as_array) {
                    for (i, item) in arr.iter().take(MIDI_TRACK_CC_SLOTS).enumerate() {
                        if let Some(u) = item.as_u64() {
                            mt.cc_map[i] = u.min(127) as u8;
                        }
                    }
                }
                if let Some(arr) = v.map_get_text("notes").and_then(CborValue::as_array) {
                    for (i, item) in arr.iter().take(4).enumerate() {
                        if let Some(u) = item.as_u64() {
                            mt.notes[i] = u8::try_from(u).map_err(|_| {
                                BundleError::InvalidFieldValue("track.midi_track.notes")
                            })?;
                        }
                    }
                }
                if let Some(u) = v.map_get_text("velocity").and_then(CborValue::as_u64) {
                    mt.velocity = u8::try_from(u)
                        .map_err(|_| BundleError::InvalidFieldValue("track.midi_track.velocity"))?;
                }
                if let Some(u) = v.map_get_text("note_length").and_then(CborValue::as_u64) {
                    mt.note_length = u8::try_from(u).map_err(|_| {
                        BundleError::InvalidFieldValue("track.midi_track.note_length")
                    })?;
                }
                if let Some(b) = v.map_get_text("note_bypass").and_then(CborValue::as_bool) {
                    mt.note_bypass = b;
                }
                if let Some(i) = v.map_get_text("pitch_bend").and_then(CborValue::as_i64) {
                    mt.pitch_bend = i16::try_from(i).map_err(|_| {
                        BundleError::InvalidFieldValue("track.midi_track.pitch_bend")
                    })?;
                }
                if let Some(u) = v.map_get_text("aftertouch").and_then(CborValue::as_u64) {
                    mt.aftertouch = u8::try_from(u).map_err(|_| {
                        BundleError::InvalidFieldValue("track.midi_track.aftertouch")
                    })?;
                }
                if let Some(arr) = v.map_get_text("cc_bank2").and_then(CborValue::as_array) {
                    for (i, item) in arr.iter().take(6).enumerate() {
                        if let Some(u) = item.as_u64() {
                            mt.cc_bank2[i] = u8::try_from(u).map_err(|_| {
                                BundleError::InvalidFieldValue("track.midi_track.cc_bank2")
                            })?;
                        }
                    }
                }
                base.midi_track = mt.sanitized();
            }
            _ => {
                unknown = unknown.saturating_add(1);
                if unknown > MAX_UNKNOWN_BUNDLE_FIELDS {
                    return Err(BundleError::TooManyUnknownFields);
                }
                base.unknown_cbor_fields.push((key.to_owned(), v.clone()));
            }
        }
    }

    let _ = track_index.ok_or(BundleError::MissingField("track.track_index"))?;
    base.name = name.ok_or(BundleError::MissingField("track.name"))?;
    base.sample_id = sample_id.ok_or(BundleError::MissingField("track.sample_id"))?;
    base.volume = volume.ok_or(BundleError::MissingField("track.volume"))?;
    base.pan = pan.ok_or(BundleError::MissingField("track.pan"))?;
    base.send_a = send_a.ok_or(BundleError::MissingField("track.send_a"))?;
    base.send_b = send_b.ok_or(BundleError::MissingField("track.send_b"))?;
    base.output_route = output_route.ok_or(BundleError::MissingField("track.output_route"))?;
    base.mute = mute.ok_or(BundleError::MissingField("track.mute"))?;
    base.solo = solo.ok_or(BundleError::MissingField("track.solo"))?;
    base.choke_group = choke_group.ok_or(BundleError::MissingField("track.choke_group"))?;
    base.pattern_length =
        pattern_length.ok_or(BundleError::MissingField("track.pattern_length"))?;
    base.fx_slots = fx_slots.ok_or(BundleError::MissingField("track.fx_slots"))?;
    base.selected_fx_slot =
        selected_fx_slot.ok_or(BundleError::MissingField("track.selected_fx_slot"))?;
    Ok(base)
}

fn encode_scene_cbor(rack_idx: usize, rack: &RackModel) -> Result<Vec<u8>, BundleError> {
    let queued_val = match rack.queued_pattern {
        Some(p) => CborValue::Unsigned(p.min(MAX_PATTERN_INDEX) as u64),
        None => CborValue::Null,
    };
    let tracks_arr = CborValue::Array(
        rack.tracks
            .iter()
            .enumerate()
            .map(|(i, t)| encode_track_cbor(i, t, rack.active_pattern))
            .collect(),
    );
    let mut fields = vec![
        (
            CborValue::Text("schema_version".to_owned()),
            CborValue::Unsigned(BUNDLE_FORMAT_VERSION),
        ),
        (
            CborValue::Text("rack_index".to_owned()),
            CborValue::Unsigned(rack_idx as u64),
        ),
        (
            CborValue::Text("name".to_owned()),
            CborValue::Text(rack.name.clone()),
        ),
        (
            CborValue::Text("volume".to_owned()),
            CborValue::Float64(
                finite_clamp(rack.volume, MIN_VOLUME, MAX_VOLUME, DEFAULT_VOLUME) as f64,
            ),
        ),
        (
            CborValue::Text("mute".to_owned()),
            CborValue::Bool(rack.mute),
        ),
        (
            CborValue::Text("solo".to_owned()),
            CborValue::Bool(rack.solo),
        ),
        (
            CborValue::Text("active_pattern".to_owned()),
            CborValue::Unsigned(rack.active_pattern.min(MAX_PATTERN_INDEX) as u64),
        ),
        (CborValue::Text("queued_pattern".to_owned()), queued_val),
        (
            CborValue::Text("fx_slots".to_owned()),
            CborValue::Array(rack.fx_slots.iter().map(encode_fx_slot_cbor).collect()),
        ),
        (CborValue::Text("tracks".to_owned()), tracks_arr),
    ];

    fields.push((
        CborValue::Text("pan".to_owned()),
        CborValue::Float64(f64::from(finite_clamp(
            rack.pan,
            MIN_PAN,
            MAX_PAN,
            DEFAULT_PAN,
        ))),
    ));
    fields.push((
        CborValue::Text("send_a".to_owned()),
        CborValue::Float64(f64::from(finite_clamp(
            rack.send_a,
            MIN_SEND,
            MAX_SEND,
            DEFAULT_SEND,
        ))),
    ));
    fields.push((
        CborValue::Text("send_b".to_owned()),
        CborValue::Float64(f64::from(finite_clamp(
            rack.send_b,
            MIN_SEND,
            MAX_SEND,
            DEFAULT_SEND,
        ))),
    ));
    fields.push((
        CborValue::Text("send_a_pre_fader".to_owned()),
        CborValue::Bool(rack.send_a_pre_fader),
    ));
    fields.push((
        CborValue::Text("send_b_pre_fader".to_owned()),
        CborValue::Bool(rack.send_b_pre_fader),
    ));
    fields.push((
        CborValue::Text("output_assign".to_owned()),
        CborValue::Unsigned(u64::from(rack.output_assign)),
    ));
    fields.push((
        CborValue::Text("launch_quantize".to_owned()),
        CborValue::Unsigned(u64::from(rack.launch_quantize)),
    ));
    fields.push((
        CborValue::Text("launch_mode".to_owned()),
        CborValue::Unsigned(u64::from(rack.launch_mode)),
    ));
    fields.push((
        CborValue::Text("colour".to_owned()),
        CborValue::Unsigned(u64::from(rack.colour)),
    ));

    // Preserve forward-compatible unknown CBOR keys on scene chunks.
    for (k, v) in rack
        .unknown_cbor_fields
        .iter()
        .take(MAX_UNKNOWN_BUNDLE_FIELDS)
    {
        let already = fields
            .iter()
            .any(|(ek, _)| ek.as_text() == Some(k.as_str()));
        if !already {
            fields.push((CborValue::Text(k.clone()), v.clone()));
        }
    }

    let root = CborValue::Map(fields);
    Ok(encode_cbor(&root)?)
}

fn decode_scene_cbor(expected_rack_idx: usize, bytes: &[u8]) -> Result<RackModel, BundleError> {
    let root = decode_cbor_with_limits(bytes, CborLimits::default())?;
    let Some(entries) = root.as_map() else {
        return Err(BundleError::InvalidFieldType("scene"));
    };

    let mut schema_version: Option<u64> = None;
    let mut rack_index: Option<usize> = None;
    let mut name: Option<String> = None;
    let mut volume: Option<f32> = None;
    let mut mute: Option<bool> = None;
    let mut solo: Option<bool> = None;
    let mut active_pattern: Option<u8> = None;
    let mut queued_pattern: Option<Option<u8>> = None;
    let mut fx_slots: Option<[FxSlotState; RACK_FX_SLOT_COUNT]> = None;
    let mut pan: Option<f32> = None;
    let mut send_a: Option<f32> = None;
    let mut send_b: Option<f32> = None;
    let mut send_a_pre_fader = false;
    let mut send_b_pre_fader = false;
    let mut output_assign: Option<u8> = None;
    let mut launch_quantize: Option<u8> = None;
    let mut launch_mode: Option<u8> = None;
    let mut colour: Option<u8> = None;
    let mut tracks_vec: Option<Vec<TrackModel>> = None;
    let mut unknown_cbor_fields: Vec<(String, CborValue)> = Vec::new();
    let mut unknown = 0usize;

    for (k, v) in entries {
        let Some(key) = k.as_text() else {
            return Err(BundleError::InvalidFieldType("scene_key"));
        };
        match key {
            "schema_version" => {
                let Some(ver) = v.as_u64() else {
                    return Err(BundleError::InvalidFieldType("scene.schema_version"));
                };
                if ver != BUNDLE_FORMAT_VERSION {
                    return Err(BundleError::UnsupportedFormatVersion(ver));
                }
                schema_version = Some(ver);
            }
            "rack_index" => {
                let Some(raw) = v.as_u64() else {
                    return Err(BundleError::InvalidFieldType("scene.rack_index"));
                };
                if raw != expected_rack_idx as u64 {
                    return Err(BundleError::InvalidFieldValue("scene.rack_index"));
                }
                rack_index = Some(expected_rack_idx);
            }
            "name" => {
                let Some(s) = v.as_text() else {
                    return Err(BundleError::InvalidFieldType("scene.name"));
                };
                if s.len() > 64 || s.contains('\0') {
                    return Err(BundleError::InvalidFieldValue("scene.name"));
                }
                name = Some(s.to_owned());
            }
            "volume" => {
                volume = Some(decode_finite_f32(
                    v,
                    MIN_VOLUME,
                    MAX_VOLUME,
                    "scene.volume",
                )?);
            }
            "mute" => {
                mute = Some(
                    v.as_bool()
                        .ok_or(BundleError::InvalidFieldType("scene.mute"))?,
                );
            }
            "solo" => {
                solo = Some(
                    v.as_bool()
                        .ok_or(BundleError::InvalidFieldType("scene.solo"))?,
                );
            }
            "active_pattern" => {
                let Some(raw) = v.as_u64() else {
                    return Err(BundleError::InvalidFieldType("scene.active_pattern"));
                };
                let Ok(p) = u8::try_from(raw) else {
                    return Err(BundleError::InvalidFieldValue("scene.active_pattern"));
                };
                if p > MAX_PATTERN_INDEX {
                    return Err(BundleError::InvalidFieldValue("scene.active_pattern"));
                }
                active_pattern = Some(p);
            }
            "queued_pattern" => match v {
                CborValue::Null => queued_pattern = Some(None),
                CborValue::Unsigned(raw) => {
                    let Ok(p) = u8::try_from(*raw) else {
                        return Err(BundleError::InvalidFieldValue("scene.queued_pattern"));
                    };
                    if p > MAX_PATTERN_INDEX {
                        return Err(BundleError::InvalidFieldValue("scene.queued_pattern"));
                    }
                    queued_pattern = Some(Some(p));
                }
                _ => return Err(BundleError::InvalidFieldType("scene.queued_pattern")),
            },
            "fx_slots" => {
                fx_slots = Some(decode_fx_slots_array::<RACK_FX_SLOT_COUNT>(
                    v,
                    "scene.fx_slots",
                )?);
            }
            "tracks" => {
                let Some(items) = v.as_array() else {
                    return Err(BundleError::InvalidFieldType("scene.tracks"));
                };
                if items.len() != TRACK_COUNT {
                    return Err(BundleError::InvalidFieldValue("scene.tracks"));
                }
                let mut parsed = Vec::with_capacity(TRACK_COUNT);
                for (t_idx, item) in items.iter().enumerate() {
                    parsed.push(decode_track_cbor(t_idx, item)?);
                }
                tracks_vec = Some(parsed);
            }
            "pan" => {
                pan = Some(decode_finite_f32(v, MIN_PAN, MAX_PAN, "scene.pan")?);
            }
            "send_a" => {
                send_a = Some(decode_finite_f32(v, MIN_SEND, MAX_SEND, "scene.send_a")?);
            }
            "send_b" => {
                send_b = Some(decode_finite_f32(v, MIN_SEND, MAX_SEND, "scene.send_b")?);
            }
            "send_a_pre_fader" => {
                send_a_pre_fader = v
                    .as_bool()
                    .ok_or(BundleError::InvalidFieldType("scene.send_a_pre_fader"))?;
            }
            "send_b_pre_fader" => {
                send_b_pre_fader = v
                    .as_bool()
                    .ok_or(BundleError::InvalidFieldType("scene.send_b_pre_fader"))?;
            }
            "output_assign" => {
                let Some(u) = v.as_u64() else {
                    return Err(BundleError::InvalidFieldType("scene.output_assign"));
                };
                output_assign = Some(
                    u8::try_from(u)
                        .map_err(|_| BundleError::InvalidFieldValue("scene.output_assign"))?,
                );
            }
            "launch_quantize" => {
                let Some(u) = v.as_u64() else {
                    return Err(BundleError::InvalidFieldType("scene.launch_quantize"));
                };
                launch_quantize = Some(
                    u8::try_from(u)
                        .map_err(|_| BundleError::InvalidFieldValue("scene.launch_quantize"))?,
                );
            }
            "launch_mode" => {
                let Some(u) = v.as_u64() else {
                    return Err(BundleError::InvalidFieldType("scene.launch_mode"));
                };
                launch_mode = Some(
                    u8::try_from(u)
                        .map_err(|_| BundleError::InvalidFieldValue("scene.launch_mode"))?,
                );
            }
            "colour" => {
                let Some(u) = v.as_u64() else {
                    return Err(BundleError::InvalidFieldType("scene.colour"));
                };
                colour = Some(
                    u8::try_from(u).map_err(|_| BundleError::InvalidFieldValue("scene.colour"))?,
                );
            }
            _ => {
                unknown = unknown.saturating_add(1);
                if unknown > MAX_UNKNOWN_BUNDLE_FIELDS {
                    return Err(BundleError::TooManyUnknownFields);
                }
                unknown_cbor_fields.push((key.to_owned(), v.clone()));
            }
        }
    }

    let _ = schema_version.ok_or(BundleError::MissingField("scene.schema_version"))?;
    let _ = rack_index.ok_or(BundleError::MissingField("scene.rack_index"))?;
    let mut parsed_tracks = tracks_vec.ok_or(BundleError::MissingField("scene.tracks"))?;
    let active_pat = active_pattern.ok_or(BundleError::MissingField("scene.active_pattern"))?;
    for trk in &mut parsed_tracks {
        if let Some(pat) = trk.pattern(active_pat) {
            trk.pattern_length = pat.length;
        } else if trk.pattern_length != DEFAULT_PATTERN_LENGTH {
            trk.pattern_mut(active_pat).length = trk.pattern_length;
        }
    }
    let Ok(tracks_arr): Result<[TrackModel; TRACK_COUNT], _> = parsed_tracks.try_into() else {
        return Err(BundleError::InvalidFieldValue("scene.tracks"));
    };

    Ok(RackModel {
        name: name.ok_or(BundleError::MissingField("scene.name"))?,
        volume: volume.ok_or(BundleError::MissingField("scene.volume"))?,
        mute: mute.ok_or(BundleError::MissingField("scene.mute"))?,
        solo: solo.ok_or(BundleError::MissingField("scene.solo"))?,
        active_pattern: active_pat,
        queued_pattern: queued_pattern.ok_or(BundleError::MissingField("scene.queued_pattern"))?,
        fx_slots: fx_slots.ok_or(BundleError::MissingField("scene.fx_slots"))?,
        tracks: tracks_arr,
        pan: pan.unwrap_or(DEFAULT_PAN),
        send_a: send_a.unwrap_or(DEFAULT_SEND),
        send_b: send_b.unwrap_or(DEFAULT_SEND),
        send_a_pre_fader,
        send_b_pre_fader,
        output_assign: output_assign.unwrap_or(0),
        launch_quantize: launch_quantize.unwrap_or(0),
        launch_mode: launch_mode.unwrap_or(0),
        colour: colour.unwrap_or(0),
        unknown_cbor_fields,
    })
}

// ---------------------------------------------------------------------------
// Read-Only `.sixteen` CBOR v1 Migration Decoders (`PRD §8.2`, `INV-V3-16`)
// ---------------------------------------------------------------------------

const V1_BUNDLE_FORMAT_VERSION: u64 = 1;

struct V1ChunkDigest {
    path: String,
    bytes: Option<u64>,
    crc32c: Option<u32>,
    sha256: Option<String>,
}

struct V1Manifest {
    project_name: String,
    created_unix_ms: u64,
    saved_unix_ms: u64,
    chunks: Vec<V1ChunkDigest>,
}

fn decode_v1_manifest_cbor(bytes: &[u8], dir: &Path) -> Result<V1Manifest, BundleError> {
    let root = decode_cbor_with_limits(bytes, CborLimits::default())?;
    let Some(entries) = root.as_map() else {
        return Err(BundleError::InvalidFieldType("v1.manifest"));
    };

    let mut format_version: Option<u64> = None;
    let mut project_name: Option<String> = None;
    let mut created_unix_ms: u64 = 0;
    let mut saved_unix_ms: u64 = 0;
    let mut chunks: Vec<V1ChunkDigest> = Vec::new();
    let mut unknown = 0usize;

    for (k, v) in entries {
        let Some(key) = k.as_text() else {
            return Err(BundleError::InvalidFieldType("v1.manifest_key"));
        };
        match key {
            "format_version" | "bundleSchema" => {
                let Some(ver) = v.as_u64() else {
                    return Err(BundleError::InvalidFieldType("format_version"));
                };
                if ver != V1_BUNDLE_FORMAT_VERSION {
                    return Err(BundleError::UnsupportedFormatVersion(ver));
                }
                format_version = Some(ver);
            }
            "magic" => {
                let Some(s) = v.as_text() else {
                    return Err(BundleError::InvalidFieldType("magic"));
                };
                if s.is_empty() || s.len() > 32 || s.contains('\0') {
                    return Err(BundleError::InvalidMagic);
                }
            }
            "project_name" | "name" => {
                let Some(s) = v.as_text() else {
                    return Err(BundleError::InvalidFieldType("project_name"));
                };
                if s.len() > 128 || s.contains('\0') {
                    return Err(BundleError::InvalidFieldValue("project_name"));
                }
                project_name = Some(s.to_owned());
            }
            "created_unix_ms" => {
                created_unix_ms = v
                    .as_u64()
                    .ok_or(BundleError::InvalidFieldType("created_unix_ms"))?;
            }
            "saved_unix_ms" => {
                saved_unix_ms = v
                    .as_u64()
                    .ok_or(BundleError::InvalidFieldType("saved_unix_ms"))?;
            }
            "chunks" => {
                let Some(items) = v.as_array() else {
                    return Err(BundleError::InvalidFieldType("chunks"));
                };
                for item in items {
                    chunks.push(decode_v1_chunk_digest_cbor(item)?);
                }
            }
            _ => {
                unknown = unknown.saturating_add(1);
                if unknown > MAX_UNKNOWN_BUNDLE_FIELDS {
                    return Err(BundleError::TooManyUnknownFields);
                }
            }
        }
    }

    let _ = format_version.ok_or(BundleError::MissingField("format_version"))?;
    let fallback_name = dir
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty() && s.len() <= 128 && !s.contains('\0'))
        .unwrap_or_else(|| DEFAULT_PROJECT_NAME.to_owned());

    Ok(V1Manifest {
        project_name: project_name.unwrap_or(fallback_name),
        created_unix_ms,
        saved_unix_ms,
        chunks,
    })
}

fn decode_v1_chunk_digest_cbor(val: &CborValue) -> Result<V1ChunkDigest, BundleError> {
    let Some(entries) = val.as_map() else {
        return Err(BundleError::InvalidFieldType("v1.chunk"));
    };
    let mut path: Option<String> = None;
    let mut bytes: Option<u64> = None;
    let mut crc: Option<u32> = None;
    let mut sha: Option<String> = None;
    let mut unknown = 0usize;

    for (k, v) in entries {
        let Some(key) = k.as_text() else {
            return Err(BundleError::InvalidFieldType("v1.chunk_key"));
        };
        match key {
            "path" => {
                let Some(p) = v.as_text() else {
                    return Err(BundleError::InvalidFieldType("v1.chunk.path"));
                };
                if !is_plain_segment(p) {
                    return Err(BundleError::InvalidFieldValue("v1.chunk.path"));
                }
                path = Some(p.to_owned());
            }
            "bytes" => {
                bytes = Some(
                    v.as_u64()
                        .ok_or(BundleError::InvalidFieldType("v1.chunk.bytes"))?,
                );
            }
            "crc32c" => {
                let raw = v
                    .as_u64()
                    .ok_or(BundleError::InvalidFieldType("v1.chunk.crc32c"))?;
                let Ok(val) = u32::try_from(raw) else {
                    return Err(BundleError::InvalidFieldValue("v1.chunk.crc32c"));
                };
                crc = Some(val);
            }
            "sha256" => {
                let Some(hex) = v.as_text() else {
                    return Err(BundleError::InvalidFieldType("v1.chunk.sha256"));
                };
                if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err(BundleError::InvalidFieldValue("v1.chunk.sha256"));
                }
                sha = Some(hex.to_ascii_lowercase());
            }
            _ => {
                unknown = unknown.saturating_add(1);
                if unknown > MAX_UNKNOWN_BUNDLE_FIELDS {
                    return Err(BundleError::TooManyUnknownFields);
                }
            }
        }
    }

    Ok(V1ChunkDigest {
        path: path.ok_or(BundleError::MissingField("v1.chunk.path"))?,
        bytes,
        crc32c: crc,
        sha256: sha,
    })
}

fn decode_v1_fx_slot_cbor(val: &CborValue) -> Result<FxSlotState, BundleError> {
    if matches!(val, CborValue::Null) {
        return Ok(FxSlotState::empty());
    }
    let Some(entries) = val.as_map() else {
        return Err(BundleError::InvalidFieldType("v1.fx_slot"));
    };
    let mut descriptor: Option<FxDescriptorId> = None;
    let mut bypassed = false;
    let mut params = [DEFAULT_FX_PARAM; FX_PARAM_COUNT];
    let mut unknown = 0usize;

    for (k, v) in entries {
        let Some(key) = k.as_text() else {
            return Err(BundleError::InvalidFieldType("v1.fx_slot_key"));
        };
        match key {
            "descriptor" => match v {
                CborValue::Null => descriptor = None,
                CborValue::Unsigned(raw) => {
                    let Ok(id) = u32::try_from(*raw) else {
                        return Err(BundleError::InvalidFieldValue("v1.fx_slot.descriptor"));
                    };
                    descriptor = Some(FxDescriptorId::new(id));
                }
                _ => return Err(BundleError::InvalidFieldType("v1.fx_slot.descriptor")),
            },
            "bypassed" => {
                bypassed = v
                    .as_bool()
                    .ok_or(BundleError::InvalidFieldType("v1.fx_slot.bypassed"))?;
            }
            "params" => {
                let Some(arr) = v.as_array() else {
                    return Err(BundleError::InvalidFieldType("v1.fx_slot.params"));
                };
                if arr.len() > FX_PARAM_COUNT {
                    return Err(BundleError::InvalidFieldValue("v1.fx_slot.params"));
                }
                for (i, item) in arr.iter().enumerate() {
                    params[i] = decode_finite_f32(item, 0.0, 1.0, "v1.fx_slot.params")?;
                }
            }
            _ => {
                unknown = unknown.saturating_add(1);
                if unknown > MAX_UNKNOWN_BUNDLE_FIELDS {
                    return Err(BundleError::TooManyUnknownFields);
                }
            }
        }
    }

    Ok(FxSlotState {
        descriptor,
        bypassed,
        params,
        tempo_sync: false,
        tape_mode: descriptor == Some(FxDescriptorId::STOCK_TAPE_DELAY),
    })
}

fn decode_v1_fx_slots_padded<const N: usize>(
    val: &CborValue,
    field: &'static str,
) -> Result<[FxSlotState; N], BundleError> {
    let Some(items) = val.as_array() else {
        return Err(BundleError::InvalidFieldType(field));
    };
    if items.len() > N {
        return Err(BundleError::InvalidFieldValue(field));
    }
    let mut out = [FxSlotState::empty(); N];
    for (idx, item) in items.iter().enumerate() {
        out[idx] = decode_v1_fx_slot_cbor(item)?;
    }
    Ok(out)
}

fn decode_v1_project_cbor(bytes: &[u8]) -> Result<DecodedProjectData, BundleError> {
    let root = decode_cbor_with_limits(bytes, CborLimits::default())?;
    let Some(entries) = root.as_map() else {
        return Err(BundleError::InvalidFieldType("v1.project"));
    };

    let mut bpm_x100 = DEFAULT_BPM_X100;
    let mut swing_pct = DEFAULT_SWING_PCT;
    let mut focused_rack = RackId::ZERO;
    let mut selected_track = TrackId::ZERO;
    let mut scope = PatternLaunchScope::All;
    let mut mixer_level = MixerLevel::Racks1To16;
    let mut global_buses = GlobalBusesModel::new();
    let mut unknown = 0usize;

    for (k, v) in entries {
        let Some(key) = k.as_text() else {
            return Err(BundleError::InvalidFieldType("v1.project_key"));
        };
        match key {
            "schema_version" | "projectSchema" => {
                let Some(ver) = v.as_u64() else {
                    return Err(BundleError::InvalidFieldType("v1.schema_version"));
                };
                if ver != V1_BUNDLE_FORMAT_VERSION {
                    return Err(BundleError::UnsupportedFormatVersion(ver));
                }
            }
            "bpm_x100" => {
                let Some(raw) = v.as_u64() else {
                    return Err(BundleError::InvalidFieldType("v1.bpm_x100"));
                };
                let Ok(val) = u16::try_from(raw) else {
                    return Err(BundleError::InvalidFieldValue("v1.bpm_x100"));
                };
                bpm_x100 = val.clamp(MIN_BPM_X100, MAX_BPM_X100);
            }
            "bpm" => {
                let raw = decode_finite_f32(v, 20.0, 300.0, "v1.bpm")?;
                bpm_x100 = ((raw * 100.0).round() as u16).clamp(MIN_BPM_X100, MAX_BPM_X100);
            }
            "swing_pct" | "swing" => {
                let Some(raw) = v.as_u64() else {
                    return Err(BundleError::InvalidFieldType("v1.swing_pct"));
                };
                let Ok(val) = u8::try_from(raw) else {
                    return Err(BundleError::InvalidFieldValue("v1.swing_pct"));
                };
                swing_pct = val.min(MAX_SWING_PCT);
            }
            "focused_rack" | "active_rack" => {
                let Some(raw) = v.as_u64() else {
                    return Err(BundleError::InvalidFieldType("v1.focused_rack"));
                };
                focused_rack = u8::try_from(raw)
                    .ok()
                    .and_then(RackId::new)
                    .ok_or(BundleError::InvalidFieldValue("v1.focused_rack"))?;
            }
            "selected_track" | "active_track" => {
                let Some(raw) = v.as_u64() else {
                    return Err(BundleError::InvalidFieldType("v1.selected_track"));
                };
                selected_track = u8::try_from(raw)
                    .ok()
                    .and_then(TrackId::new)
                    .ok_or(BundleError::InvalidFieldValue("v1.selected_track"))?;
            }
            "pattern_launch_scope" => {
                if let Some(tok) = v.as_text() {
                    if let Some(parsed) = PatternLaunchScope::from_token(tok) {
                        scope = parsed;
                    }
                }
            }
            "mixer_mode" => {
                if let Some(tok) = v.as_text() {
                    if tok == "rack_tracks" {
                        mixer_level = MixerLevel::RackTracks(focused_rack);
                    }
                }
            }
            "send_a_return" => {
                global_buses.send_a_return =
                    decode_finite_f32(v, MIN_VOLUME, MAX_VOLUME, "v1.send_a_return")?;
            }
            "send_a_fx" => {
                global_buses.send_a_fx =
                    decode_v1_fx_slots_padded::<SEND_FX_SLOT_COUNT>(v, "v1.send_a_fx")?;
            }
            "send_b_return" => {
                global_buses.send_b_return =
                    decode_finite_f32(v, MIN_VOLUME, MAX_VOLUME, "v1.send_b_return")?;
            }
            "send_b_fx" => {
                global_buses.send_b_fx =
                    decode_v1_fx_slots_padded::<SEND_FX_SLOT_COUNT>(v, "v1.send_b_fx")?;
            }
            "master_volume" => {
                global_buses.master_volume =
                    decode_finite_f32(v, MIN_VOLUME, MAX_VOLUME, "v1.master_volume")?;
            }
            "master_fx" => {
                global_buses.master_fx =
                    decode_v1_fx_slots_padded::<MASTER_FX_SLOT_COUNT>(v, "v1.master_fx")?;
            }
            _ => {
                unknown = unknown.saturating_add(1);
                if unknown > MAX_UNKNOWN_BUNDLE_FIELDS {
                    return Err(BundleError::TooManyUnknownFields);
                }
            }
        }
    }

    let send_a_vol = linear_to_bus_vol_u8(global_buses.send_a_return);
    let send_b_vol = linear_to_bus_vol_u8(global_buses.send_b_return);
    let master_vol = linear_to_bus_vol_u8(global_buses.master_volume);

    Ok(DecodedProjectData {
        bpm_x100,
        swing_pct,
        focused_rack,
        selected_track,
        pattern_launch_scope: scope,
        mixer_level,
        global_buses,
        send_a_vol,
        send_b_vol,
        master_vol,
        send_a_post: true,
        send_b_post: true,
        arranger: ArrangerState::new(),
        prophet6: Prophet6State::new(),
        xy_fx: XyFxParams::default(),
        clap_slots: BTreeMap::new(),
        launch_mode: LaunchMode::Concurrent,
        touch_strip: TouchStripConfig::new(),
        scale_chord: ScaleChordConfig::new(),
        midi_profile: MidiControllerProfile::default(),
        pro_dj_link: ProDjLinkConfig::new(),
        afs: AfsSettings::new(),
        soft_limiter: false,
        play_arrangement: false,
        pattern_quantize: 0,
        pad_quantize: 1,
        rec_quantize: 0,
        pad_starts_sequence: false,
        headphone_volume: 1.0,
        monitor_volume: 1.0,
        sample_pool: Vec::new(),
        offline_render: OfflineRenderConfig::new(),
        unknown_fields: Vec::new(),
        source_prj_bytes: None,
    })
}

fn decode_v1_track_cbor(track_idx: usize, val: &CborValue) -> Result<TrackModel, BundleError> {
    let Some(entries) = val.as_map() else {
        return Err(BundleError::InvalidFieldType("v1.track"));
    };
    let mut track = TrackModel::new(track_idx);
    let mut unknown = 0usize;

    for (k, v) in entries {
        let Some(key) = k.as_text() else {
            return Err(BundleError::InvalidFieldType("v1.track_key"));
        };
        match key {
            "track_index" => {
                let raw = v
                    .as_u64()
                    .ok_or(BundleError::InvalidFieldType("v1.track.track_index"))?;
                if raw != track_idx as u64 {
                    return Err(BundleError::InvalidFieldValue("v1.track.track_index"));
                }
            }
            "name" => {
                let Some(s) = v.as_text() else {
                    return Err(BundleError::InvalidFieldType("v1.track.name"));
                };
                if s.len() > 64 || s.contains('\0') {
                    return Err(BundleError::InvalidFieldValue("v1.track.name"));
                }
                track.name = s.to_owned();
            }
            "sample_id" => match v {
                CborValue::Null => track.sample_id = None,
                CborValue::Text(s) => {
                    if !is_safe_rel_asset_path(s) {
                        return Err(BundleError::InvalidFieldValue("v1.track.sample_id"));
                    }
                    track.sample_id = Some(s.clone());
                }
                _ => return Err(BundleError::InvalidFieldType("v1.track.sample_id")),
            },
            "volume" => {
                track.volume = decode_finite_f32(v, MIN_VOLUME, MAX_VOLUME, "v1.track.volume")?;
            }
            "pan" => {
                track.pan = decode_finite_f32(v, MIN_PAN, MAX_PAN, "v1.track.pan")?;
            }
            "send_a" => {
                track.send_a = decode_finite_f32(v, MIN_SEND, MAX_SEND, "v1.track.send_a")?;
            }
            "send_b" => {
                track.send_b = decode_finite_f32(v, MIN_SEND, MAX_SEND, "v1.track.send_b")?;
            }
            "output_route" => {
                let Some(tok) = v.as_text() else {
                    return Err(BundleError::InvalidFieldType("v1.track.output_route"));
                };
                track.output_route = OutputRoute::from_token(tok)
                    .ok_or(BundleError::InvalidFieldValue("v1.track.output_route"))?;
            }
            "mute" => {
                track.mute = v
                    .as_bool()
                    .ok_or(BundleError::InvalidFieldType("v1.track.mute"))?;
            }
            "solo" => {
                track.solo = v
                    .as_bool()
                    .ok_or(BundleError::InvalidFieldType("v1.track.solo"))?;
            }
            "choke_group" => {
                let raw = v
                    .as_u64()
                    .ok_or(BundleError::InvalidFieldType("v1.track.choke_group"))?;
                let Ok(cg) = u8::try_from(raw) else {
                    return Err(BundleError::InvalidFieldValue("v1.track.choke_group"));
                };
                track.choke_group = cg.min(MAX_CHOKE_GROUP);
            }
            "pattern_length" => {
                let raw = v
                    .as_u64()
                    .ok_or(BundleError::InvalidFieldType("v1.track.pattern_length"))?;
                let Ok(len) = u8::try_from(raw) else {
                    return Err(BundleError::InvalidFieldValue("v1.track.pattern_length"));
                };
                track.pattern_length = len.clamp(MIN_PATTERN_LENGTH, MAX_PATTERN_LENGTH);
            }
            "selected_fx_slot" => {
                let raw = v
                    .as_u64()
                    .ok_or(BundleError::InvalidFieldType("v1.track.selected_fx_slot"))?;
                let Ok(slot) = u8::try_from(raw) else {
                    return Err(BundleError::InvalidFieldValue("v1.track.selected_fx_slot"));
                };
                track.selected_fx_slot = (slot as usize).min(TRACK_FX_SLOT_COUNT - 1) as u8;
            }
            "fx_slots" => {
                // PRD §8.2: legacy v1 may store 1..=3 slots (FX1/FX2); trailing FX3 defaults empty.
                track.fx_slots =
                    decode_v1_fx_slots_padded::<TRACK_FX_SLOT_COUNT>(v, "v1.track.fx_slots")?;
            }
            "fx1" => {
                track.fx_slots[0] = decode_v1_fx_slot_cbor(v)?;
            }
            "fx2" => {
                track.fx_slots[1] = decode_v1_fx_slot_cbor(v)?;
            }
            _ => {
                unknown = unknown.saturating_add(1);
                if unknown > MAX_UNKNOWN_BUNDLE_FIELDS {
                    return Err(BundleError::TooManyUnknownFields);
                }
            }
        }
    }

    if track.pattern_length == 0 {
        track.pattern_length = DEFAULT_PATTERN_LENGTH;
    }
    Ok(track)
}

fn decode_v1_scene_cbor(rack_idx: usize, bytes: &[u8]) -> Result<RackModel, BundleError> {
    let root = decode_cbor_with_limits(bytes, CborLimits::default())?;
    let Some(entries) = root.as_map() else {
        return Err(BundleError::InvalidFieldType("v1.scene"));
    };

    let mut rack = RackModel::new(rack_idx);
    let mut unknown = 0usize;

    for (k, v) in entries {
        let Some(key) = k.as_text() else {
            return Err(BundleError::InvalidFieldType("v1.scene_key"));
        };
        match key {
            "schema_version" | "sceneSchema" => {
                let Some(ver) = v.as_u64() else {
                    return Err(BundleError::InvalidFieldType("v1.scene.schema_version"));
                };
                if ver != V1_BUNDLE_FORMAT_VERSION {
                    return Err(BundleError::UnsupportedFormatVersion(ver));
                }
            }
            "rack_index" | "scene_index" => {
                let raw = v
                    .as_u64()
                    .ok_or(BundleError::InvalidFieldType("v1.scene.rack_index"))?;
                if raw != rack_idx as u64 {
                    return Err(BundleError::InvalidFieldValue("v1.scene.rack_index"));
                }
            }
            "name" => {
                let Some(s) = v.as_text() else {
                    return Err(BundleError::InvalidFieldType("v1.scene.name"));
                };
                if s.len() > 64 || s.contains('\0') {
                    return Err(BundleError::InvalidFieldValue("v1.scene.name"));
                }
                rack.name = s.to_owned();
            }
            "volume" => {
                rack.volume = decode_finite_f32(v, MIN_VOLUME, MAX_VOLUME, "v1.scene.volume")?;
            }
            "mute" => {
                rack.mute = v
                    .as_bool()
                    .ok_or(BundleError::InvalidFieldType("v1.scene.mute"))?;
            }
            "solo" => {
                rack.solo = v
                    .as_bool()
                    .ok_or(BundleError::InvalidFieldType("v1.scene.solo"))?;
            }
            "active_pattern" => {
                let raw = v
                    .as_u64()
                    .ok_or(BundleError::InvalidFieldType("v1.scene.active_pattern"))?;
                let Ok(p) = u8::try_from(raw) else {
                    return Err(BundleError::InvalidFieldValue("v1.scene.active_pattern"));
                };
                rack.active_pattern = p.min(MAX_PATTERN_INDEX);
            }
            "queued_pattern" => match v {
                CborValue::Null => rack.queued_pattern = None,
                CborValue::Unsigned(raw) => {
                    let Ok(p) = u8::try_from(*raw) else {
                        return Err(BundleError::InvalidFieldValue("v1.scene.queued_pattern"));
                    };
                    rack.queued_pattern = Some(p.min(MAX_PATTERN_INDEX));
                }
                _ => return Err(BundleError::InvalidFieldType("v1.scene.queued_pattern")),
            },
            "fx_slots" => {
                rack.fx_slots =
                    decode_v1_fx_slots_padded::<RACK_FX_SLOT_COUNT>(v, "v1.scene.fx_slots")?;
            }
            "tracks" => {
                let Some(items) = v.as_array() else {
                    return Err(BundleError::InvalidFieldType("v1.scene.tracks"));
                };
                if items.len() > TRACK_COUNT {
                    return Err(BundleError::InvalidFieldValue("v1.scene.tracks"));
                }
                for (t_idx, item) in items.iter().enumerate() {
                    rack.tracks[t_idx] = decode_v1_track_cbor(t_idx, item)?;
                }
            }
            _ => {
                unknown = unknown.saturating_add(1);
                if unknown > MAX_UNKNOWN_BUNDLE_FIELDS {
                    return Err(BundleError::TooManyUnknownFields);
                }
            }
        }
    }

    Ok(rack)
}

/// Summary of a `.sixteen` project bundle found under a root directory.
#[derive(Clone, Eq, PartialEq, Debug)]
pub struct ProjectBundleSummary {
    pub name: String,
    pub path: PathBuf,
    pub modified_secs: u64,
}

fn validate_project_bundle_base_name(name: &str) -> Result<&str, BundleError> {
    if name.is_empty() || name.len() > 128 {
        return Err(BundleError::InvalidFieldValue("project_bundle.name"));
    }
    if name == "." || name == ".." {
        return Err(BundleError::InvalidFieldValue("project_bundle.name"));
    }
    if name
        .as_bytes()
        .iter()
        .any(|b| matches!(*b, b'/' | b'\\' | 0))
    {
        return Err(BundleError::InvalidFieldValue("project_bundle.name"));
    }
    if name.contains("..") {
        return Err(BundleError::InvalidFieldValue("project_bundle.name"));
    }
    if name.starts_with('.') {
        return Err(BundleError::InvalidFieldValue("project_bundle.name"));
    }
    Ok(name)
}

fn normalize_bundle_base_name(name: &str) -> Result<String, BundleError> {
    let trimmed = name.trim();
    let base = trimmed.strip_suffix(".sixteen").unwrap_or(trimmed);
    let validated = validate_project_bundle_base_name(base)?;
    Ok(validated.to_owned())
}

fn bundle_dir_name(base: &str) -> String {
    let mut out = String::with_capacity(base.len() + ".sixteen".len());
    out.push_str(base);
    out.push_str(".sixteen");
    out
}

fn ensure_safe_root_dir(root: &Path) -> Result<(), BundleError> {
    validate_bundle_path(root)?;
    let meta = fs::symlink_metadata(root)?;
    let ft = meta.file_type();
    if ft.is_symlink() {
        return Err(BundleError::SymlinkNotAllowed);
    }
    if !ft.is_dir() {
        return Err(BundleError::NotADirectory);
    }
    Ok(())
}

fn modified_secs_for(path: &Path) -> u64 {
    let meta = match fs::metadata(path) {
        Ok(m) => m,
        Err(_) => return 0,
    };
    let modified = match meta.modified() {
        Ok(t) => t,
        Err(_) => return 0,
    };
    match modified.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_secs(),
        Err(_) => 0,
    }
}

/// Lists `*.sixteen` project bundle directories under `root`.
///
/// Skips symlinks, hidden entries, and non-directories. Results are sorted
/// alphabetically by bundle base name.
pub fn list_project_bundles(root: &Path) -> Result<Vec<ProjectBundleSummary>, BundleError> {
    ensure_safe_root_dir(root)?;
    let mut out: Vec<ProjectBundleSummary> = Vec::new();
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let file_name = entry.file_name();
        let Some(name_os) = file_name.to_str() else {
            continue;
        };
        if name_os.starts_with('.') {
            continue;
        }
        if !name_os.ends_with(".sixteen") {
            continue;
        }
        let ft = entry.file_type()?;
        if ft.is_symlink() || !ft.is_dir() {
            continue;
        }
        let base = match name_os.strip_suffix(".sixteen") {
            Some(b) if !b.is_empty() => b,
            _ => continue,
        };
        if validate_project_bundle_base_name(base).is_err() {
            continue;
        }
        let path = entry.path();
        let modified_secs = modified_secs_for(&path);
        out.push(ProjectBundleSummary {
            name: base.to_owned(),
            path,
            modified_secs,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

/// Atomically renames `<old>.sixteen` to `<new>.sixteen` under `root`.
///
/// Validates safe bundle names, refuses symlinks/traversal, refuses overwriting
/// an existing target, and fsyncs the parent directory after rename.
pub fn rename_project_bundle(
    root: &Path,
    old_name: &str,
    new_name: &str,
) -> Result<PathBuf, BundleError> {
    ensure_safe_root_dir(root)?;
    let old_base = normalize_bundle_base_name(old_name)?;
    let new_base = normalize_bundle_base_name(new_name)?;
    if old_base == new_base {
        return Err(BundleError::InvalidFieldValue("project_bundle.name"));
    }
    let old_path = root.join(bundle_dir_name(&old_base));
    let new_path = root.join(bundle_dir_name(&new_base));

    let old_meta = fs::symlink_metadata(&old_path)?;
    if old_meta.file_type().is_symlink() {
        return Err(BundleError::SymlinkNotAllowed);
    }
    if !old_meta.file_type().is_dir() {
        return Err(BundleError::NotADirectory);
    }

    let case_only = bundle_dir_name(&old_base).eq_ignore_ascii_case(&bundle_dir_name(&new_base));

    if case_only {
        // Case-only rename (e.g. "MySong.sixteen" -> "MYSONG.sixteen"):
        // On case-insensitive FAT32/vfat old_path and new_path may alias the same
        // directory entry. Refuse only when a *distinct* target entry exists
        // (different dev/ino on Unix), and otherwise use a two-step rename through
        // a unique temporary directory so the case change actually takes effect.
        match fs::symlink_metadata(&new_path) {
            Ok(new_meta) => {
                if new_meta.file_type().is_symlink() {
                    return Err(BundleError::SymlinkNotAllowed);
                }
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt;
                    let distinct = !old_meta.file_type().is_symlink()
                        && (old_meta.dev() != new_meta.dev() || old_meta.ino() != new_meta.ino());
                    if distinct {
                        return Err(BundleError::InvalidFieldValue("project_bundle.exists"));
                    }
                }
                #[cfg(not(unix))]
                {
                    let _ = (&old_path, &new_path);
                }
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(BundleError::Io(e.kind())),
        }

        // Two-step unique temp directory rename.
        let mut temp_path: Option<PathBuf> = None;
        for i in 0..1024u64 {
            let cand = root.join(format!(".sp16_rename_tmp_{}_{}", std::process::id(), i));
            if fs::symlink_metadata(&cand).is_err() {
                temp_path = Some(cand);
                break;
            }
        }
        let temp_path = temp_path.ok_or(BundleError::Io(ErrorKind::AlreadyExists))?;

        fs::rename(&old_path, &temp_path)?;
        sync_dir(root)?;
        fs::rename(&temp_path, &new_path)?;
        sync_dir(root)?;
        Ok(new_path)
    } else {
        match fs::symlink_metadata(&new_path) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return Err(BundleError::SymlinkNotAllowed);
                }
                return Err(BundleError::InvalidFieldValue("project_bundle.exists"));
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(BundleError::Io(e.kind())),
        }

        fs::rename(&old_path, &new_path)?;
        sync_dir(root)?;
        Ok(new_path)
    }
}

fn copy_dir_recursive_no_symlinks(src: &Path, dst: &Path) -> Result<(), BundleError> {
    let meta = fs::symlink_metadata(src)?;
    let ft = meta.file_type();
    if ft.is_symlink() {
        return Err(BundleError::SymlinkNotAllowed);
    }
    if !ft.is_dir() {
        return Err(BundleError::NotADirectory);
    }
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        if file_type.is_symlink() {
            return Err(BundleError::SymlinkNotAllowed);
        }
        let src_path = entry.path();
        let dst_path = dst.join(entry.file_name());
        if file_type.is_dir() {
            copy_dir_recursive_no_symlinks(&src_path, &dst_path)?;
        } else if file_type.is_file() {
            let mut reader = open_readonly_no_follow_checked(&src_path)?;
            if !reader.metadata()?.is_file() {
                return Err(BundleError::NotARegularFile);
            }
            let mut writer = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&dst_path)?;
            let mut buf = [0u8; 16 * 1024];
            loop {
                let n = reader.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                writer.write_all(&buf[..n])?;
            }
            writer.sync_all()?;
        } else {
            return Err(BundleError::NotARegularFile);
        }
    }
    sync_dir(dst)?;
    Ok(())
}

fn unique_tmp_path(root: &Path, base: &str, suffix: &str) -> PathBuf {
    let pid = std::process::id();
    for i in 0u32..1024 {
        let seq = ORPHAN_SEQ.fetch_add(1, Ordering::Relaxed);
        let mut name = String::new();
        name.push_str(".tmp-");
        name.push_str(base);
        name.push('-');
        name.push_str(&pid.to_string());
        name.push('-');
        name.push_str(&seq.to_string());
        name.push('-');
        name.push_str(&i.to_string());
        name.push_str(suffix);
        let candidate = root.join(name);
        if std::fs::symlink_metadata(&candidate).is_err() {
            return candidate;
        }
    }
    root.join(format!(".tmp-{base}-{pid}-overflow{suffix}"))
}

/// Duplicates `<src>.sixteen` into `<dst>.sixteen` under `root`.
///
/// Performs a safe recursive copy (skipping symlinks) into a temp directory
/// then atomically renames into place. Refuses overwrite of existing target.
pub fn duplicate_project_bundle(
    root: &Path,
    src_name: &str,
    dst_name: &str,
) -> Result<PathBuf, BundleError> {
    ensure_safe_root_dir(root)?;
    let src_base = normalize_bundle_base_name(src_name)?;
    let dst_base = normalize_bundle_base_name(dst_name)?;
    if src_base == dst_base {
        return Err(BundleError::InvalidFieldValue("project_bundle.name"));
    }
    let src_path = root.join(bundle_dir_name(&src_base));
    let dst_path = root.join(bundle_dir_name(&dst_base));

    let src_meta = fs::symlink_metadata(&src_path)?;
    if src_meta.file_type().is_symlink() {
        return Err(BundleError::SymlinkNotAllowed);
    }
    if !src_meta.file_type().is_dir() {
        return Err(BundleError::NotADirectory);
    }
    match fs::symlink_metadata(&dst_path) {
        Ok(_) => return Err(BundleError::InvalidFieldValue("project_bundle.exists")),
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(BundleError::Io(e.kind())),
    }

    let tmp_path = unique_tmp_path(root, &dst_base, ".sixteen.tmpdup");
    if let Err(e) = copy_dir_recursive_no_symlinks(&src_path, &tmp_path) {
        let _ = fs::remove_dir_all(&tmp_path);
        return Err(e);
    }
    match fs::symlink_metadata(&dst_path) {
        Ok(_) => {
            let _ = fs::remove_dir_all(&tmp_path);
            return Err(BundleError::InvalidFieldValue("project_bundle.exists"));
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => {
            let _ = fs::remove_dir_all(&tmp_path);
            return Err(BundleError::Io(e.kind()));
        }
    }
    if let Err(e) = fs::rename(&tmp_path, &dst_path) {
        let _ = fs::remove_dir_all(&tmp_path);
        return Err(BundleError::Io(e.kind()));
    }
    sync_dir(root)?;
    Ok(dst_path)
}

/// Quarantines `<name>.sixteen` under `root/.trash/` instead of deleting it.
///
/// Refuses traversal/symlinks. Returns the quarantine destination path.
pub fn delete_project_bundle(root: &Path, name: &str) -> Result<PathBuf, BundleError> {
    ensure_safe_root_dir(root)?;
    let base = normalize_bundle_base_name(name)?;
    let bundle_path = root.join(bundle_dir_name(&base));

    let meta = fs::symlink_metadata(&bundle_path)?;
    if meta.file_type().is_symlink() {
        return Err(BundleError::SymlinkNotAllowed);
    }
    if !meta.file_type().is_dir() {
        return Err(BundleError::NotADirectory);
    }

    let trash_dir = root.join(".trash");
    match fs::symlink_metadata(&trash_dir) {
        Ok(m) => {
            if m.file_type().is_symlink() {
                return Err(BundleError::SymlinkNotAllowed);
            }
            if !m.file_type().is_dir() {
                return Err(BundleError::NotADirectory);
            }
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {
            fs::create_dir_all(&trash_dir)?;
            sync_dir(root)?;
        }
        Err(e) => return Err(BundleError::Io(e.kind())),
    }

    let epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let mut quarantine_name = String::new();
    quarantine_name.push_str(&base);
    quarantine_name.push('.');
    quarantine_name.push_str(&epoch.to_string());
    quarantine_name.push_str(".sixteen");
    let mut dest = trash_dir.join(&quarantine_name);
    if dest.exists() {
        let seq = ORPHAN_SEQ.fetch_add(1, Ordering::Relaxed);
        let mut alt = String::new();
        alt.push_str(&base);
        alt.push('.');
        alt.push_str(&epoch.to_string());
        alt.push('-');
        alt.push_str(&seq.to_string());
        alt.push_str(".sixteen");
        dest = trash_dir.join(alt);
    }

    fs::rename(&bundle_path, &dest)?;
    sync_dir(&trash_dir)?;
    sync_dir(root)?;
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::FxSlotTarget;
    use crate::Command;

    static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(1);

    fn make_temp_dir(tag: &str) -> Result<PathBuf, std::io::Error> {
        let pid = std::process::id();
        let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("sp16_bundle_{tag}_{pid}_{seq}"));
        fs::create_dir_all(&dir)?;
        Ok(dir)
    }

    fn make_fs_with_space(avail: u64) -> AtomicFs {
        AtomicFs::with_checker(
            FreeSpaceGuard::default(),
            Box::new(FixedFreeSpaceChecker::new(avail)),
        )
    }

    #[test]
    fn bundle_save_and_load_roundtrips_full_16x16_state_and_carry_over_assets() -> Result<(), String>
    {
        let root = make_temp_dir("roundtrip").map_err(|err| format!("make_temp_dir: {err}"))?;
        let bundle_path = root.join("live_set.sixteen");
        let afs = make_fs_with_space(EMMC_MIN_FREE_BYTES * 4);

        let mut model = AppModel::new();
        model.dispatch(Command::SetProjectName("ClubSet01".to_owned()));
        model.dispatch(Command::SetBpmX100(12_850));
        let r3 = RackId::from_const(3);
        let t7 = TrackId::from_const(7);
        model.dispatch(Command::SetRackName {
            rack: r3,
            name: "DRUMS".to_owned(),
        });
        model.dispatch(Command::RackVolume {
            rack: r3,
            volume: 1.25,
        });
        model.dispatch(Command::RackMute {
            rack: r3,
            muted: true,
        });
        model.dispatch(Command::SetTrackName {
            rack: r3,
            track: t7,
            name: "KICK909".to_owned(),
        });
        model.dispatch(Command::SetTrackSample {
            rack: r3,
            track: t7,
            sample_id: Some("samples/kick909.wav".to_owned()),
        });
        model.dispatch(Command::TrackVolume {
            rack: r3,
            track: t7,
            volume: 0.85,
        });
        model.dispatch(Command::TrackPan {
            rack: r3,
            track: t7,
            pan: -0.35,
        });
        model.dispatch(Command::TrackSendA {
            rack: r3,
            track: t7,
            send_a: 0.4,
        });
        model.dispatch(Command::TrackSendB {
            rack: r3,
            track: t7,
            send_b: 0.6,
        });
        model.dispatch(Command::TrackOutputRoute {
            rack: r3,
            track: t7,
            route: OutputRoute::Out34,
        });
        model.dispatch(Command::SetTrackChokeGroup {
            rack: r3,
            track: t7,
            choke_group: 4,
        });
        model.dispatch(Command::SetTrackPatternLength {
            rack: r3,
            track: t7,
            len: 12,
        });
        model.dispatch(Command::AssignFxSlot {
            target: FxSlotTarget::Track {
                rack: r3,
                track: t7,
                slot: 2,
            },
            descriptor: FxDescriptorId::STOCK_DELAY,
        });
        model.dispatch(Command::AssignFxSlot {
            target: FxSlotTarget::Master { slot: 3 },
            descriptor: FxDescriptorId::STUDIO_LIMITER,
        });
        model.dispatch(Command::SetMixerLevel(MixerLevel::RackTracks(r3)));
        model.dispatch(Command::SetPatternLaunchScope(PatternLaunchScope::Rack));

        let saved = afs.save_bundle(&model, &bundle_path);
        assert!(saved.is_ok());

        // Verify exact canonical layout exists.
        assert!(bundle_path.join("manifest.cbor").is_file());
        assert!(bundle_path.join("project.cbor").is_file());
        for idx in 0..RACK_COUNT {
            assert!(bundle_path.join(scene_filename(idx)).is_file());
        }
        for sub in BUNDLE_SUBDIRS {
            assert!(bundle_path.join(sub).is_dir());
        }

        // Put a real asset inside samples/ and re-save to verify carry_over preserves it.
        let sample_file = bundle_path.join("samples").join("kick909.wav");
        assert!(fs::write(&sample_file, b"RIFF_TEST_WAV_PAYLOAD").is_ok());
        model.dispatch(Command::SetBpmX100(13_100));
        assert!(afs.save_bundle(&model, &bundle_path).is_ok());
        assert_eq!(
            fs::read(&sample_file).ok().as_deref(),
            Some(&b"RIFF_TEST_WAV_PAYLOAD"[..])
        );

        let loaded = AtomicFs::load_bundle(&bundle_path);
        assert!(loaded.is_ok());
        if let Ok(loaded) = loaded {
            assert_eq!(loaded.manifest.format_version, 2);
            assert_eq!(loaded.manifest.project_name, "ClubSet01");
            assert_eq!(loaded.model.bpm_x100(), 13_100);
            assert_eq!(loaded.model.mixer_level(), MixerLevel::RackTracks(r3));
            assert_eq!(
                loaded.model.pattern_launch_scope(),
                PatternLaunchScope::Rack
            );
            let rack = loaded.model.rack(r3);
            assert_eq!(rack.name, "DRUMS");
            assert!(rack.mute);
            let trk = loaded.model.track(r3, t7);
            assert_eq!(trk.name, "KICK909");
            assert_eq!(trk.sample_id.as_deref(), Some("samples/kick909.wav"));
            assert_eq!(trk.output_route, OutputRoute::Out34);
            assert_eq!(trk.choke_group, 4);
            assert_eq!(trk.pattern_length, 12);
            assert_eq!(trk.fx_slots[0].descriptor, None);
            assert_eq!(
                trk.fx_slots[2].descriptor,
                Some(FxDescriptorId::STOCK_DELAY)
            );
            assert_eq!(
                loaded.model.global_buses().master_fx[3].descriptor,
                Some(FxDescriptorId::STUDIO_LIMITER)
            );
        }

        let _ = fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn hard_schema_guard_rejects_legacy_rack_cbor_and_detects_checksum_tamper() -> Result<(), String>
    {
        let root = make_temp_dir("schema_guard").map_err(|err| format!("make_temp_dir: {err}"))?;
        let bundle_path = root.join("guarded.sixteen");
        let afs = make_fs_with_space(EMMC_MIN_FREE_BYTES * 2);

        let model = AppModel::new();
        assert!(afs.save_bundle(&model, &bundle_path).is_ok());

        // Inject legacy rack-01.cbor -> load_bundle MUST reject with SchemaConflict.
        let legacy = bundle_path.join("rack-01.cbor");
        assert!(fs::write(&legacy, b"legacy").is_ok());
        assert_eq!(
            AtomicFs::load_bundle(&bundle_path).err(),
            Some(BundleError::SchemaConflict("rack-01.cbor".to_owned()))
        );
        let _ = fs::remove_file(&legacy);

        // Tamper with scene-02.cbor -> must fail with ChecksumMismatch.
        let scene2 = bundle_path.join("scene-02.cbor");
        if let Ok(mut raw) = fs::read(&scene2) {
            if let Some(last) = raw.last_mut() {
                *last ^= 0xFF;
            }
            assert!(fs::write(&scene2, &raw).is_ok());
        }
        assert_eq!(
            AtomicFs::load_bundle(&bundle_path).err(),
            Some(BundleError::ChecksumMismatch {
                path: "scene-02.cbor".to_owned()
            })
        );

        let _ = fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn free_space_guard_blocks_writes_below_256_mib_floor() -> Result<(), String> {
        let root = make_temp_dir("free_space").map_err(|err| format!("make_temp_dir: {err}"))?;
        let bundle_path = root.join("lowspace.sixteen");
        let afs = make_fs_with_space(EMMC_MIN_FREE_BYTES - 1);
        let model = AppModel::new();

        let err = afs.save_bundle(&model, &bundle_path).err();
        assert!(matches!(err, Some(BundleError::InsufficientSpace { .. })));
        assert!(!bundle_path.exists());

        let _ = fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn power_cut_fault_hooks_recover_cleanly_at_every_phase_and_preserve_orphans(
    ) -> Result<(), String> {
        let hooks = [
            (FaultHook::FailAfterPhase1Stage, 12_000u16, true),
            (FaultHook::FailAfterPhase2Sync, 12_000u16, true),
            (FaultHook::FailAfterPhase3CommitMarker, 14_000u16, false),
            (FaultHook::FailAfterPhase4RenameOld, 14_000u16, false),
            (FaultHook::FailAfterPhase5RenameNew, 14_000u16, false),
        ];

        for (idx, (hook, expected_bpm, expect_orphan)) in hooks.into_iter().enumerate() {
            let root = make_temp_dir(&format!("fault_{idx}"))
                .map_err(|err| format!("make_temp_dir: {err}"))?;
            let bundle_path = root.join("cut.sixteen");
            let afs = make_fs_with_space(EMMC_MIN_FREE_BYTES * 4);

            // Commit initial v1 (120.00 BPM).
            let mut v1 = AppModel::new();
            v1.dispatch(Command::SetBpmX100(12_000));
            assert!(afs.save_bundle(&v1, &bundle_path).is_ok());

            // Attempt v2 (140.00 BPM) interrupted at `hook`.
            let mut v2 = AppModel::new();
            v2.dispatch(Command::SetBpmX100(14_000));
            let res = afs.save_bundle_with_fault(&v2, &bundle_path, hook);
            assert_eq!(res.err(), Some(BundleError::InjectedFault(hook)));

            // Pre-read recovery on load_bundle restores a 100% verified bundle.
            let loaded = AtomicFs::load_bundle(&bundle_path);
            assert!(loaded.is_ok());
            if let Ok(loaded) = loaded {
                assert_eq!(loaded.model.bpm_x100(), expected_bpm);
                if expect_orphan {
                    assert!(!loaded.recovery.orphan_paths.is_empty());
                    assert!(loaded.recovery.orphan_paths[0].exists());
                }
            }

            let _ = fs::remove_dir_all(&root);
        }
        Ok(())
    }

    #[test]
    fn recover_verifies_live_against_commit_marker_and_restores_valid_old_on_corrupt_live(
    ) -> Result<(), String> {
        let root = make_temp_dir("recover_corrupt_live_old")
            .map_err(|err| format!("make_temp_dir: {err}"))?;
        let bundle_path = root.join("corrupt_live.sixteen");
        let afs = make_fs_with_space(EMMC_MIN_FREE_BYTES * 4);

        // Commit a valid v1 (120.00 BPM).
        let mut v1 = AppModel::new();
        v1.dispatch(Command::SetBpmX100(12_000));
        assert!(afs.save_bundle(&v1, &bundle_path).is_ok());

        // Attempt v2 (140.00 BPM) and power-cut right after Phase 5 rename:
        // live == v2, old == v1, B.commit == v2 marker, staging absent.
        let mut v2 = AppModel::new();
        v2.dispatch(Command::SetBpmX100(14_000));
        assert_eq!(
            afs.save_bundle_with_fault(&v2, &bundle_path, FaultHook::FailAfterPhase5RenameNew)
                .err(),
            Some(BundleError::InjectedFault(
                FaultHook::FailAfterPhase5RenameNew
            ))
        );

        // Corrupt the installed live manifest while preserving B.commit marker.
        assert!(fs::write(bundle_path.join("manifest.cbor"), b"corrupt_live_manifest").is_ok());

        // Recovery MUST NOT keep corrupt live: quarantine live to B.orphan-* and restore `.old`.
        let recovery = AtomicFs::recover(&bundle_path);
        assert!(recovery.is_ok());
        if let Ok(report) = recovery {
            assert_eq!(report.outcome, RecoveryOutcome::RestoredFromOld);
            assert!(report.needs_disk_check);
            assert_eq!(report.orphan_paths.len(), 1);
            assert!(report.orphan_paths[0].exists());
            assert!(report.orphan_paths[0]
                .file_name()
                .map(|n| n.to_string_lossy().contains(".B.orphan-"))
                .unwrap_or(false));
        }
        assert!(!root.join("corrupt_live.sixteen.B.commit").exists());
        assert!(!root.join("corrupt_live.sixteen.old").exists());

        // Restored `.old` loads cleanly with v1 BPM content.
        let loaded = AtomicFs::load_bundle(&bundle_path);
        assert!(loaded.is_ok());
        if let Ok(loaded) = loaded {
            assert_eq!(loaded.model.bpm_x100(), 12_000);
        }

        let _ = fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn recover_restores_old_after_removing_commit_marker_for_all_rollback_branches(
    ) -> Result<(), String> {
        let orphan_names = |root: &Path| -> Vec<String> {
            let mut names = Vec::new();
            if let Ok(entries) = fs::read_dir(root) {
                for entry in entries.flatten() {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if name.contains(".B.orphan-") {
                        names.push(name);
                    }
                }
            }
            names.sort();
            names
        };

        for branch in 0..3usize {
            let root = make_temp_dir(&format!("restore_no_stale_commit_{branch}"))
                .map_err(|err| format!("make_temp_dir: {err}"))?;
            let bundle_path = root.join("restore.sixteen");
            let afs = make_fs_with_space(EMMC_MIN_FREE_BYTES * 4);

            let mut v1 = AppModel::new();
            v1.dispatch(Command::SetBpmX100(12_000));
            assert!(afs.save_bundle(&v1, &bundle_path).is_ok());

            let mut v2 = AppModel::new();
            v2.dispatch(Command::SetBpmX100(14_000));

            if branch == 0 {
                // Corrupt-staging rollback: live is missing, old is valid, staging is corrupt.
                assert_eq!(
                    afs.save_bundle_with_fault(
                        &v2,
                        &bundle_path,
                        FaultHook::FailAfterPhase4RenameOld
                    )
                    .err(),
                    Some(BundleError::InjectedFault(
                        FaultHook::FailAfterPhase4RenameOld
                    ))
                );
                let staging = root.join("restore.sixteen.staging");
                assert!(fs::write(staging.join("manifest.cbor"), b"corrupt_staging").is_ok());
            } else if branch == 1 {
                // Corrupt-live rollback: live v2 fails marker verification, old v1 is valid.
                assert_eq!(
                    afs.save_bundle_with_fault(
                        &v2,
                        &bundle_path,
                        FaultHook::FailAfterPhase5RenameNew
                    )
                    .err(),
                    Some(BundleError::InjectedFault(
                        FaultHook::FailAfterPhase5RenameNew
                    ))
                );
                assert!(fs::write(bundle_path.join("manifest.cbor"), b"corrupt_live").is_ok());
            } else {
                // Missing-live rollback: no live, no staging, old v1 is valid.
                assert_eq!(
                    afs.save_bundle_with_fault(
                        &v2,
                        &bundle_path,
                        FaultHook::FailAfterPhase4RenameOld
                    )
                    .err(),
                    Some(BundleError::InjectedFault(
                        FaultHook::FailAfterPhase4RenameOld
                    ))
                );
                let staging = root.join("restore.sixteen.staging");
                assert!(fs::remove_dir_all(&staging).is_ok());
            }

            assert!(root.join("restore.sixteen.B.commit").exists());

            let recovery = AtomicFs::recover(&bundle_path);
            assert!(recovery.is_ok());
            if let Ok(report) = recovery {
                assert_eq!(report.outcome, RecoveryOutcome::RestoredFromOld);
            }
            assert!(!root.join("restore.sixteen.B.commit").exists());
            assert!(bundle_path.join("manifest.cbor").is_file());

            let orphans_after_restore = orphan_names(&root);

            let loaded = AtomicFs::load_bundle(&bundle_path);
            assert!(loaded.is_ok());
            if let Ok(loaded) = loaded {
                assert_eq!(loaded.model.bpm_x100(), 12_000);
            }

            let second_recovery = AtomicFs::recover(&bundle_path);
            assert!(second_recovery.is_ok());
            if let Ok(report) = second_recovery {
                assert_eq!(report.outcome, RecoveryOutcome::NoAction);
                assert!(report.orphan_paths.is_empty());
            }
            assert_eq!(orphan_names(&root), orphans_after_restore);
            assert!(bundle_path.join("manifest.cbor").is_file());
            assert!(!root.join("restore.sixteen.B.commit").exists());

            let _ = fs::remove_dir_all(&root);
        }
        Ok(())
    }

    #[test]
    fn euclidean_pattern_length_survives_bundle_roundtrip_atomically() -> Result<(), String> {
        let root =
            make_temp_dir("euclid_roundtrip").map_err(|err| format!("make_temp_dir: {err}"))?;
        let bundle_path = root.join("euclid.sixteen");
        let afs = make_fs_with_space(EMMC_MIN_FREE_BYTES * 4);
        let r0 = RackId::from_const(0);
        let t0 = TrackId::from_const(0);

        let mut model = AppModel::new();
        model.dispatch(Command::ApplyEuclideanPattern {
            rack: r0,
            track: t0,
            pattern: 0,
            pulses: 5,
            steps: 12,
            rotation: 1,
            velocity: 112,
        });
        assert_eq!(model.track(r0, t0).pattern_length, 12);
        assert_eq!(model.track(r0, t0).pattern_or_default(0).length, 12);

        assert!(afs.save_bundle(&model, &bundle_path).is_ok());
        let loaded = AtomicFs::load_bundle(&bundle_path);
        assert!(loaded.is_ok());
        if let Ok(loaded) = loaded {
            let trk = loaded.model.track(r0, t0);
            assert_eq!(trk.pattern_length, 12);
            let pat = trk.pattern_or_default(0);
            assert_eq!(pat.length, 12);
            assert_eq!(pat.active_step_count(), 5);
        }
        let _ = fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn torn_rename_quarantines_without_deleting_and_guards_reject_bad_paths_and_symlinks(
    ) -> Result<(), String> {
        let root = make_temp_dir("torn_and_sec").map_err(|err| format!("make_temp_dir: {err}"))?;
        let bundle_path = root.join("torn.sixteen");
        let afs = make_fs_with_space(EMMC_MIN_FREE_BYTES * 4);

        let mut v1 = AppModel::new();
        v1.dispatch(Command::SetBpmX100(12_500));
        assert!(afs.save_bundle(&v1, &bundle_path).is_ok());

        // Simulate FAT32 torn rename on Phase 5: both `torn.sixteen` and `torn.sixteen.staging`
        // exist with the exact manifest recorded in `torn.sixteen.B.commit`.
        let manifest_raw = fs::read(bundle_path.join("manifest.cbor")).unwrap_or_default();
        let marker = CommitMarker {
            manifest_crc32c: crc32c(&manifest_raw),
            manifest_sha256: sha256_hex(&manifest_raw),
        };
        let staging_path = root.join("torn.sixteen.staging");
        assert!(fs::create_dir_all(&staging_path).is_ok());
        assert!(fs::write(staging_path.join("manifest.cbor"), &manifest_raw).is_ok());
        assert!(write_commit_marker(&root.join("torn.sixteen.B.commit"), &marker).is_ok());

        let loaded = AtomicFs::load_bundle(&bundle_path);
        assert!(loaded.is_ok());
        if let Ok(loaded) = loaded {
            assert_eq!(
                loaded.recovery.outcome,
                RecoveryOutcome::TornRenameQuarantined
            );
            assert!(loaded.recovery.needs_disk_check);
            assert_eq!(loaded.recovery.orphan_paths.len(), 1);
            assert!(loaded.recovery.orphan_paths[0].exists());
            assert_eq!(loaded.model.bpm_x100(), 12_500);
        }

        // SystemFreeSpaceChecker works safely without unsafe code.
        let sys_bytes = SystemFreeSpaceChecker.available_bytes(&root);
        assert!(matches!(sys_bytes, Ok(n) if n > 0));

        // Forbidden / traversal paths rejected.
        assert_eq!(
            validate_bundle_path(Path::new("../escape.sixteen")),
            Err(BundleError::InvalidPath)
        );
        assert_eq!(
            validate_bundle_path(Path::new("/dev/mtd0")),
            Err(BundleError::ForbiddenPath)
        );
        assert_eq!(
            validate_bundle_path(Path::new("/proc/self/mem")),
            Err(BundleError::ForbiddenPath)
        );

        #[cfg(unix)]
        {
            let link_bundle = root.join("symlink.sixteen");
            assert!(std::os::unix::fs::symlink(&bundle_path, &link_bundle).is_ok());
            assert_eq!(
                AtomicFs::load_bundle(&link_bundle).err(),
                Some(BundleError::SymlinkNotAllowed)
            );
        }

        let _ = fs::remove_dir_all(&root);
        Ok(())
    }

    fn snapshot_dir_digests(dir: &Path) -> Vec<(String, String)> {
        let mut out = Vec::new();
        if let Ok(entries) = fs::read_dir(dir) {
            for entry_res in entries.flatten() {
                let name = entry_res.file_name().to_string_lossy().into_owned();
                let path = entry_res.path();
                if let Ok(bytes) = fs::read(&path) {
                    out.push((name, sha256_hex(&bytes)));
                } else {
                    out.push((name, "<dir>".to_owned()));
                }
            }
        }
        out.sort();
        out
    }

    #[test]
    fn import_v1_bundle_readonly_migrates_cleanly_without_modifying_v1_dir() -> Result<(), String> {
        let root = make_temp_dir("v1_import").map_err(|err| format!("make_temp_dir: {err}"))?;
        let v1_dir = root.join("legacy_live.sixteen");
        assert!(fs::create_dir_all(&v1_dir).is_ok());

        // Construct a canonical v1 manifest + project + scene-01 (with 2-slot FX1/FX2) + scene-02.
        let project_cbor = CborValue::Map(vec![
            (
                CborValue::Text("schema_version".to_owned()),
                CborValue::Unsigned(1),
            ),
            (
                CborValue::Text("bpm_x100".to_owned()),
                CborValue::Unsigned(12_650),
            ),
            (
                CborValue::Text("swing_pct".to_owned()),
                CborValue::Unsigned(56),
            ),
            (
                CborValue::Text("focused_rack".to_owned()),
                CborValue::Unsigned(1),
            ),
            (
                CborValue::Text("selected_track".to_owned()),
                CborValue::Unsigned(2),
            ),
        ]);
        let project_bytes =
            encode_cbor(&project_cbor).map_err(|err| format!("encode_cbor: {err}"))?;

        let track0_cbor = CborValue::Map(vec![
            (
                CborValue::Text("track_index".to_owned()),
                CborValue::Unsigned(0),
            ),
            (
                CborValue::Text("name".to_owned()),
                CborValue::Text("V1_KICK".to_owned()),
            ),
            (
                CborValue::Text("sample_id".to_owned()),
                CborValue::Text("samples/v1_kick.wav".to_owned()),
            ),
            (
                CborValue::Text("pattern_length".to_owned()),
                CborValue::Unsigned(12),
            ),
            (
                CborValue::Text("fx_slots".to_owned()),
                CborValue::Array(vec![
                    encode_fx_slot_cbor(&FxSlotState::with_descriptor(
                        FxDescriptorId::STOCK_FILTER,
                    )),
                    encode_fx_slot_cbor(&FxSlotState::with_descriptor(FxDescriptorId::STOCK_DELAY)),
                ]),
            ),
        ]);
        let scene01_cbor = CborValue::Map(vec![
            (
                CborValue::Text("schema_version".to_owned()),
                CborValue::Unsigned(1),
            ),
            (
                CborValue::Text("rack_index".to_owned()),
                CborValue::Unsigned(0),
            ),
            (
                CborValue::Text("name".to_owned()),
                CborValue::Text("DRUMS_V1".to_owned()),
            ),
            (
                CborValue::Text("active_pattern".to_owned()),
                CborValue::Unsigned(4),
            ),
            (
                CborValue::Text("tracks".to_owned()),
                CborValue::Array(vec![track0_cbor]),
            ),
        ]);
        let scene01_bytes =
            encode_cbor(&scene01_cbor).map_err(|err| format!("encode_cbor: {err}"))?;

        let manifest_cbor = CborValue::Map(vec![
            (
                CborValue::Text("magic".to_owned()),
                CborValue::Text("SP16V1".to_owned()),
            ),
            (
                CborValue::Text("format_version".to_owned()),
                CborValue::Unsigned(1),
            ),
            (
                CborValue::Text("project_name".to_owned()),
                CborValue::Text("LegacyV1Set".to_owned()),
            ),
            (
                CborValue::Text("chunks".to_owned()),
                CborValue::Array(vec![
                    CborValue::Map(vec![
                        (
                            CborValue::Text("path".to_owned()),
                            CborValue::Text("project.cbor".to_owned()),
                        ),
                        (
                            CborValue::Text("bytes".to_owned()),
                            CborValue::Unsigned(project_bytes.len() as u64),
                        ),
                        (
                            CborValue::Text("crc32c".to_owned()),
                            CborValue::Unsigned(crc32c(&project_bytes) as u64),
                        ),
                        (
                            CborValue::Text("sha256".to_owned()),
                            CborValue::Text(sha256_hex(&project_bytes)),
                        ),
                    ]),
                    CborValue::Map(vec![
                        (
                            CborValue::Text("path".to_owned()),
                            CborValue::Text("scene-01.cbor".to_owned()),
                        ),
                        (
                            CborValue::Text("bytes".to_owned()),
                            CborValue::Unsigned(scene01_bytes.len() as u64),
                        ),
                        (
                            CborValue::Text("crc32c".to_owned()),
                            CborValue::Unsigned(crc32c(&scene01_bytes) as u64),
                        ),
                        (
                            CborValue::Text("sha256".to_owned()),
                            CborValue::Text(sha256_hex(&scene01_bytes)),
                        ),
                    ]),
                ]),
            ),
        ]);
        let manifest_bytes =
            encode_cbor(&manifest_cbor).map_err(|err| format!("encode_cbor: {err}"))?;

        assert!(fs::write(v1_dir.join("manifest.cbor"), &manifest_bytes).is_ok());
        assert!(fs::write(v1_dir.join("project.cbor"), &project_bytes).is_ok());
        assert!(fs::write(v1_dir.join("scene-01.cbor"), &scene01_bytes).is_ok());

        let before_digests = snapshot_dir_digests(&v1_dir);
        let imported = import_v1_bundle_readonly(&v1_dir);
        assert!(imported.is_ok());
        if let Ok(model) = imported {
            assert_eq!(model.project_name(), "LegacyV1Set");
            assert_eq!(model.bpm_x100(), 12_650);
            assert_eq!(model.swing_pct(), 56);
            assert_eq!(model.focus().focused_rack, RackId::from_const(1));
            assert_eq!(model.focus().selected_track, TrackId::from_const(2));
            let r0 = RackId::from_const(0);
            let t0 = TrackId::from_const(0);
            assert_eq!(model.rack(r0).name, "DRUMS_V1");
            assert_eq!(model.rack(r0).active_pattern, 4);
            assert_eq!(model.track(r0, t0).name, "V1_KICK");
            assert_eq!(
                model.track(r0, t0).sample_id.as_deref(),
                Some("samples/v1_kick.wav")
            );
            assert_eq!(model.track(r0, t0).pattern_length, 12);
            assert_eq!(
                model.track(r0, t0).fx_slots[0].descriptor,
                Some(FxDescriptorId::STOCK_FILTER)
            );
            assert_eq!(
                model.track(r0, t0).fx_slots[1].descriptor,
                Some(FxDescriptorId::STOCK_DELAY)
            );
            assert_eq!(model.track(r0, t0).fx_slots[2].descriptor, None);
        }

        // Strict read-only invariant: every file and digest inside v1_dir is byte-identical!
        let after_digests = snapshot_dir_digests(&v1_dir);
        assert_eq!(before_digests, after_digests);

        // v2 AtomicFs::load_bundle MUST still reject v1 bundles!
        assert_eq!(
            AtomicFs::load_bundle(&v1_dir).err(),
            Some(BundleError::InvalidMagic)
        );

        // Also test a legacy rack-01.cbor v1 bundle: v1 import succeeds read-only, while v2 rejects with SchemaConflict!
        let v1_rack_dir = root.join("legacy_rack.sixteen");
        assert!(fs::create_dir_all(&v1_rack_dir).is_ok());
        let rack_manifest = CborValue::Map(vec![
            (
                CborValue::Text("format_version".to_owned()),
                CborValue::Unsigned(1),
            ),
            (
                CborValue::Text("project_name".to_owned()),
                CborValue::Text("RackV1".to_owned()),
            ),
        ]);
        if let Ok(rm_bytes) = encode_cbor(&rack_manifest) {
            assert!(fs::write(v1_rack_dir.join("manifest.cbor"), &rm_bytes).is_ok());
            assert!(fs::write(v1_rack_dir.join("project.cbor"), &project_bytes).is_ok());
            assert!(fs::write(v1_rack_dir.join("rack-01.cbor"), &scene01_bytes).is_ok());
            let before_rack = snapshot_dir_digests(&v1_rack_dir);
            let res = import_v1_bundle_readonly(&v1_rack_dir);
            assert!(res.is_ok());
            if let Ok(m) = res {
                assert_eq!(m.project_name(), "RackV1");
                assert_eq!(m.rack(RackId::from_const(0)).name, "DRUMS_V1");
            }
            assert_eq!(before_rack, snapshot_dir_digests(&v1_rack_dir));
            // Successful read-only v1 import (rack-*.cbor convention).
            let imported_rack = import_v1_bundle_readonly(&v1_rack_dir);
            assert!(imported_rack.is_ok());
            if let Ok(m) = imported_rack {
                assert_ne!(m.dirty_scenes_mask(), 0);
                // Subsequent save writes the canonical v2 layout.
                let v2_dir = root.join("migrated_rack.sixteen");
                let afs = AtomicFs::new();
                assert!(afs.save_bundle(&m, &v2_dir).is_ok());
                assert!(v2_dir.join("scene-01.cbor").is_file());
                assert!(!v2_dir.join("rack-01.cbor").exists());
                let reloaded = AtomicFs::load_bundle(&v2_dir);
                assert!(reloaded.is_ok());
            }
        }

        let _ = fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn m2_v2_bundle_roundtrips_arranger_prophet6_clap_slots_and_enforces_stage_lock(
    ) -> Result<(), String> {
        let root = make_temp_dir("m2_roundtrip").map_err(|err| format!("make_temp_dir: {err}"))?;
        let bundle_path = root.join("m2_stage.sixteen");
        let afs = AtomicFs::with_checker(
            FreeSpaceGuard::default(),
            Box::new(FixedFreeSpaceChecker::new(512 * 1024 * 1024)),
        );

        let mut model = AppModel::new();
        let r2 = RackId::from_const(2);
        let t3 = TrackId::from_const(3);
        let target = FxSlotTarget::Track {
            rack: r2,
            track: t3,
            slot: 1,
        };
        model.dispatch(Command::SetProjectName("M2Stage".to_owned()));
        model.dispatch(Command::ArrangerAddSection);
        model.dispatch(Command::ArrangerToggleRackMask {
            section: 0,
            rack: r2,
        });
        model.dispatch(Command::ArrangerSetSectionBars {
            section: 0,
            bars: 8,
        });
        model.dispatch(Command::Prophet6Claim(Prophet6Owner::Rack(r2)));
        model.dispatch(Command::Prophet6SetParam {
            index: crate::PROPHET6_PARAM_CUTOFF,
            value: 0.42,
        });
        model.dispatch(Command::SetClapSlotOpaqueState {
            target,
            plugin_id: "org.sp16.fx.cloud".to_owned(),
            state: vec![10, 20, 30, 40],
            missing: true,
        });

        assert!(afs.save_bundle(&model, &bundle_path).is_ok());

        // Passing a v2 bundle to import_v1_bundle_readonly returns UnsupportedFormatVersion(2).
        assert_eq!(
            import_v1_bundle_readonly(&bundle_path).err(),
            Some(BundleError::UnsupportedFormatVersion(2))
        );

        // Reload v2 bundle and verify all M2 state survived byte-for-byte.
        let loaded = AtomicFs::load_bundle(&bundle_path);
        assert!(loaded.is_ok());
        if let Ok(b) = loaded {
            assert_eq!(b.model.arranger().sections.len(), 1);
            assert!(b.model.arranger().sections[0].is_rack_enabled(r2));
            assert_eq!(b.model.arranger().sections[0].bars, 8);
            assert_eq!(b.model.prophet6().owner, Prophet6Owner::Rack(r2));
            assert!((b.model.prophet6().cutoff - 0.42).abs() < 1e-6);
            assert!(b.model.prophet6().pin133_locked_zero);
            let rec = b.model.clap_slot(target);
            assert!(rec.is_some());
            if let Some(r) = rec {
                assert_eq!(r.plugin_id, "org.sp16.fx.cloud");
                assert_eq!(r.opaque_state, vec![10, 20, 30, 40]);
                assert!(r.missing);
                assert!(r.auto_bypassed);
            }
        }

        // Enabling stage_lock blocks both save_bundle and load_bundle_into with StageLockActive!
        model.dispatch(Command::SetStageLock(true));
        assert_eq!(
            afs.save_bundle(&model, &bundle_path).err(),
            Some(BundleError::StageLockActive)
        );
        assert_eq!(
            AtomicFs::load_bundle_into(&mut model, &bundle_path).err(),
            Some(BundleError::StageLockActive)
        );

        let _ = fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn wave1_dirty_scene_save_source_prj_unknown_keys_and_resume_quarantine() -> Result<(), String>
    {
        let root = make_temp_dir("wave1_full").map_err(|err| format!("make_temp_dir: {err}"))?;
        let bundle_path = root.join("wave1.sixteen");
        let afs = AtomicFs::with_checker(
            FreeSpaceGuard::default(),
            Box::new(HookFreeSpaceChecker(|_| Ok(1024 * 1024 * 1024))),
        );

        let mut model = AppModel::new();
        let r0 = RackId::from_const(0);
        let r2 = RackId::from_const(2);
        let t0 = TrackId::from_const(0);
        model.dispatch(Command::SetProjectName("Wave1Full".to_owned()));
        model.dispatch(Command::ApplyEuclideanPattern {
            rack: r0,
            track: t0,
            pattern: 3,
            pulses: 4,
            steps: 16,
            rotation: 0,
            velocity: 120,
        });
        model.dispatch(Command::SetStepPLock {
            rack: r0,
            track: t0,
            pattern: 3,
            step: 0,
            param_idx: 1,
            value: Some(0.33),
        });
        model.dispatch(Command::SetMotionLaneStep {
            rack: r0,
            track: t0,
            pattern: 3,
            lane: 2,
            step: 4,
            value: 200,
        });
        model.dispatch(Command::SetTrackSlices {
            rack: r0,
            track: t0,
            markers: vec![0, 2205, 4410],
        });
        model.dispatch(Command::SetTrackWaveformPeaks {
            rack: r0,
            track: t0,
            peaks: vec![(-100, 100), (-50, 60)],
        });
        model.dispatch(Command::SetTrackStretchMode {
            rack: r0,
            track: t0,
            mode: StretchMode::Wsola,
        });
        model.dispatch(Command::SetTouchStripMode(TouchStripMode::User1));
        model.dispatch(Command::SetTouchStripHold(true));
        model.dispatch(Command::SetScaleChordConfig(ScaleChordConfig {
            enabled: true,
            root_note: 5,
            scale: ScaleType::Dorian,
            chord_mode: ChordMode::Seventh,
            octave: 4,
        }));
        model.set_source_prj_bytes(Some(b"ORIGINAL_PRJ_RAW_ARCHIVE".to_vec()));

        // Initial save writes all 16 scenes + source/original.prj.
        assert!(afs.save_bundle(&model, &bundle_path).is_ok());
        assert!(bundle_path.join("source").join("original.prj").is_file());

        // Incremental save: mark clean, edit ONLY Rack 2, save again -> clean scenes reused cleanly.
        model.mark_saved();
        assert_eq!(model.dirty_scenes_mask(), 0);
        model.dispatch(Command::RackVolume {
            rack: r2,
            volume: 0.77,
        });
        assert_eq!(model.dirty_scenes_mask(), 1u16 << 2);
        assert!(afs.save_bundle(&model, &bundle_path).is_ok());

        // Inject a forward-compatible unknown CBOR key into project.cbor & scene-01.cbor, re-seal manifest, load -> save -> load!
        let loaded = AtomicFs::load_bundle(&bundle_path);
        assert!(loaded.is_ok());
        if let Ok(b) = loaded {
            assert_eq!(
                b.model.source_prj_bytes(),
                Some(&b"ORIGINAL_PRJ_RAW_ARCHIVE"[..])
            );
            let trk = b.model.track(r0, t0);
            assert_eq!(trk.pattern_or_default(3).active_step_count(), 4);
            assert_eq!(trk.pattern_or_default(3).steps[0].p_locks[1], Some(0.33));
            assert_eq!(trk.pattern_or_default(3).motion_lanes[2][4], 200);
            assert_eq!(trk.slice_markers, vec![0, 2205, 4410]);
            assert_eq!(trk.waveform_peaks, vec![(-100, 100), (-50, 60)]);
            assert_eq!(trk.stretch_mode, StretchMode::Wsola);
            assert_eq!(b.model.touch_strip().mode, TouchStripMode::User1);
            assert!(b.model.touch_strip().hold);
            assert_eq!(b.model.scale_chord().scale, ScaleType::Dorian);
            assert!((b.model.rack(r2).volume - 0.77).abs() < 1e-4);
        }

        // Verify unknown CBOR key round-trip directly on decode_project_cbor / decode_scene_cbor.
        let mut proj_map = decode_cbor_with_limits(
            &fs::read(bundle_path.join("project.cbor")).unwrap_or_default(),
            CborLimits::default(),
        )
        .ok()
        .and_then(|v| v.as_map().map(<[(CborValue, CborValue)]>::to_vec))
        .unwrap_or_default();
        proj_map.push((
            CborValue::Text("future_v4_flag".to_owned()),
            CborValue::Unsigned(42),
        ));
        if let Ok(raw_with_unknown) = encode_cbor(&CborValue::Map(proj_map)) {
            if let Ok(decoded_proj) = decode_project_cbor(&raw_with_unknown) {
                assert!(decoded_proj
                    .unknown_fields
                    .iter()
                    .any(|(k, v)| k == "future_v4_flag" && *v == CborValue::Unsigned(42)));
            }
        }

        // Crash-loop ResumeGuard quarantine after 3 consecutive uncleaned crashes.
        let state_root = root.join("resume_state");
        assert_eq!(
            ResumeGuard::begin_session(&state_root, &bundle_path, 1_000),
            Ok(ResumeDecision::CleanStart)
        );
        assert!(matches!(
            ResumeGuard::begin_session(&state_root, &bundle_path, 2_000),
            Ok(ResumeDecision::ResumeProject { crash_count: 1, .. })
        ));
        assert!(matches!(
            ResumeGuard::begin_session(&state_root, &bundle_path, 3_000),
            Ok(ResumeDecision::ResumeProject { crash_count: 2, .. })
        ));
        let quarantined = ResumeGuard::begin_session(&state_root, &bundle_path, 4_000);
        assert!(matches!(
            quarantined,
            Ok(ResumeDecision::Quarantined { crash_count: 3, .. })
        ));
        if let Ok(ResumeDecision::Quarantined { quarantined_to, .. }) = quarantined {
            assert!(quarantined_to.is_dir());
            assert!(!bundle_path.exists());
        }
        // After quarantine, resume marker is cleared and healthy boot resets cleanly.
        assert_eq!(ResumeGuard::read_state(&state_root), Ok(None));
        let fresh_proj = root.join("fresh.sixteen");
        assert_eq!(
            ResumeGuard::begin_session(&state_root, &fresh_proj, 5_000),
            Ok(ResumeDecision::CleanStart)
        );
        assert_eq!(ResumeGuard::mark_healthy(&state_root), Ok(()));
        assert_eq!(
            ResumeGuard::begin_session(&state_root, &fresh_proj, 6_000),
            Ok(ResumeDecision::CleanStart)
        );

        let _ = fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn decode_project_cbor_backwards_compat_missing_u8_bus_vols() -> Result<(), String> {
        let mut model = AppModel::new();
        model.dispatch(crate::Command::SetGlobalBusVolume {
            bus_idx: 0,
            volume: 64,
        });
        model.dispatch(crate::Command::SetGlobalBusVolume {
            bus_idx: 1,
            volume: 127,
        });
        model.dispatch(crate::Command::SetGlobalBusVolume {
            bus_idx: 2,
            volume: 85,
        });

        let raw_bytes =
            encode_project_cbor(&model).map_err(|err| format!("encode_project_cbor: {err:?}"))?;
        let parsed = decode_cbor_with_limits(&raw_bytes, CborLimits::default())
            .map_err(|err| format!("decode_cbor: {err:?}"))?;
        let CborValue::Map(entries) = parsed else {
            return Err("project CBOR root must be a map".to_owned());
        };
        let filtered: Vec<(CborValue, CborValue)> = entries
            .into_iter()
            .filter(|(k, _)| {
                !matches!(
                    k.as_text(),
                    Some("send_a_vol" | "send_b_vol" | "master_vol")
                )
            })
            .collect();
        let bytes_res = encode_cbor(&CborValue::Map(filtered));
        assert!(bytes_res.is_ok());
        if let Ok(bytes) = bytes_res {
            let decoded = decode_project_cbor(&bytes);
            assert!(decoded.is_ok());
            if let Ok(proj) = decoded {
                assert_eq!(proj.send_a_vol, 64);
                assert_eq!(proj.send_b_vol, 127);
                assert_eq!(proj.master_vol, 85);
            }
        }
        Ok(())
    }

    #[test]
    fn cross_project_save_never_corrupts_scenes_and_same_origin_reuses_clean_inodes(
    ) -> Result<(), String> {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;

        let root =
            make_temp_dir("cross_proj_origin").map_err(|err| format!("make_temp_dir: {err}"))?;
        let afs = AtomicFs::with_checker(
            FreeSpaceGuard::default(),
            Box::new(FixedFreeSpaceChecker::new(2 * 1024 * 1024 * 1024)),
        );

        let autosave = root.join("autosave.sixteen");
        let project_b_path = root.join("ProjectB.sixteen");

        // Save Project A into autosave.sixteen
        let mut proj_a = AppModel::new();
        proj_a.dispatch(crate::Command::SetProjectName("ProjectA".to_owned()));
        proj_a.dispatch(crate::Command::SetTrackSample {
            rack: RackId::from_const(0),
            track: TrackId::from_const(0),
            sample_id: Some("samples/a_kick.wav".to_owned()),
        });
        proj_a.dispatch(crate::Command::SetTrackSample {
            rack: RackId::from_const(7),
            track: TrackId::from_const(3),
            sample_id: Some("samples/a_r7_lead.wav".to_owned()),
        });
        assert!(afs.save_bundle(&proj_a, &autosave).is_ok());

        // Save Project B into ProjectB.sixteen
        let mut proj_b = AppModel::new();
        proj_b.dispatch(crate::Command::SetProjectName("ProjectB".to_owned()));
        proj_b.dispatch(crate::Command::SetTrackSample {
            rack: RackId::from_const(0),
            track: TrackId::from_const(0),
            sample_id: Some("samples/b_kick.wav".to_owned()),
        });
        proj_b.dispatch(crate::Command::SetTrackSample {
            rack: RackId::from_const(7),
            track: TrackId::from_const(3),
            sample_id: Some("samples/b_r7_bass.wav".to_owned()),
        });
        assert!(afs.save_bundle(&proj_b, &project_b_path).is_ok());

        // Load Project B -> dirty_scenes_mask == 0, loaded_bundle_origin == ProjectB.sixteen
        let mut b_bundle = AtomicFs::load_bundle(&project_b_path)
            .map_err(|err| format!("load_bundle: {err:?}"))?;
        assert_eq!(b_bundle.model.dirty_scenes_mask(), 0);
        assert!(b_bundle.model.loaded_bundle_origin().is_some());

        // Cross-project save (Project B -> autosave.sixteen which holds Project A!) MUST write ALL 16 scenes!
        assert!(afs.save_bundle(&b_bundle.model, &autosave).is_ok());
        let reloaded_auto = AtomicFs::load_bundle(&autosave);
        assert!(reloaded_auto.is_ok());
        if let Ok(auto) = reloaded_auto {
            assert_eq!(auto.model.project_name(), "ProjectB");
            assert_eq!(
                auto.model
                    .track(RackId::from_const(0), TrackId::from_const(0))
                    .sample_id
                    .as_deref(),
                Some("samples/b_kick.wav")
            );
            assert_eq!(
                auto.model
                    .track(RackId::from_const(7), TrackId::from_const(3))
                    .sample_id
                    .as_deref(),
                Some("samples/b_r7_bass.wav")
            );
        }

        // Same-origin incremental save: mutate ONLY Rack 2 on ProjectB -> untouched scene-01 keeps its inode!
        #[cfg(unix)]
        let scene01_ino_before = fs::metadata(project_b_path.join("scene-01.cbor"))
            .map(|m| m.ino())
            .ok();
        #[cfg(unix)]
        let scene03_ino_before = fs::metadata(project_b_path.join("scene-03.cbor"))
            .map(|m| m.ino())
            .ok();

        b_bundle.model.dispatch(crate::Command::RackVolume {
            rack: RackId::from_const(2),
            volume: 0.65,
        });
        assert_eq!(b_bundle.model.dirty_scenes_mask(), 1u16 << 2);
        assert!(afs
            .save_bundle_and_mark(&mut b_bundle.model, &project_b_path)
            .is_ok());
        assert_eq!(b_bundle.model.dirty_scenes_mask(), 0);

        #[cfg(unix)]
        {
            let scene01_ino_after = fs::metadata(project_b_path.join("scene-01.cbor"))
                .map(|m| m.ino())
                .ok();
            let scene03_ino_after = fs::metadata(project_b_path.join("scene-03.cbor"))
                .map(|m| m.ino())
                .ok();
            assert_eq!(
                scene01_ino_before, scene01_ino_after,
                "clean scene-01.cbor should hardlink-reuse when bundle origin + manifest digest match"
            );
            assert_ne!(
                scene03_ino_before, scene03_ino_after,
                "dirty scene-03.cbor must be freshly written"
            );
        }

        let _ = fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn chunked_64kib_streaming_copy_verifies_multi_chunk_payloads() -> Result<(), String> {
        let root =
            make_temp_dir("stream_copy_64k").map_err(|err| format!("make_temp_dir: {err}"))?;
        let src = root.join("large_sample.wav");
        let dst = root.join("large_sample_copy.wav");

        // 210 KiB (> 3x STREAM_COPY_CHUNK_BYTES) to exercise multi-chunk loop + streaming CRC-32C.
        let mut payload = Vec::with_capacity(210_000);
        for i in 0..210_000u32 {
            payload.push((i.wrapping_mul(131).wrapping_add(7) & 0xFF) as u8);
        }
        assert!(fs::write(&src, &payload).is_ok());
        assert_eq!(
            copy_file_chunked_verified(&src, &dst, "large_sample.wav"),
            Ok(())
        );
        let copied = fs::read(&dst);
        assert_eq!(copied.ok(), Some(payload));

        let _ = fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn track_unknown_cbor_keys_and_new_stretch_sidechain_fx_fields_roundtrip() -> Result<(), String>
    {
        let root = make_temp_dir("track_unknown_and_r1a_fields")
            .map_err(|err| format!("make_temp_dir: {err}"))?;
        let afs = AtomicFs::with_checker(
            FreeSpaceGuard::default(),
            Box::new(FixedFreeSpaceChecker::new(2 * 1024 * 1024 * 1024)),
        );
        let bundle_path = root.join("r1a_fields.sixteen");

        let mut trk = TrackModel::new(0);
        trk.stretch_ratio = 1.35;
        trk.source_bpm_x100 = 12_850;
        trk.sidechain_source = Some((2, 4));
        trk.sampler_sinc16 = true;
        trk.fx_slots[0] = FxSlotState {
            descriptor: Some(FxDescriptorId::STOCK_TAPE_DELAY),
            bypassed: false,
            params: [0.3, 0.4, 0.5, 0.6, 0.7, 0.8],
            tempo_sync: true,
            tape_mode: true,
        };
        trk.unknown_cbor_fields.push((
            "future_track_v4_ext".to_owned(),
            CborValue::Text("preserved".to_owned()),
        ));

        let encoded_val = encode_track_cbor(0, &trk, 0);
        let decoded_res = decode_track_cbor(0, &encoded_val);
        assert!(decoded_res.is_ok());
        if let Ok(decoded) = decoded_res {
            assert!((decoded.stretch_ratio - 1.35).abs() < 1e-5);
            assert_eq!(decoded.source_bpm_x100, 12_850);
            assert_eq!(decoded.sidechain_source, Some((2, 4)));
            assert!(decoded.sampler_sinc16);
            assert!(decoded.fx_slots[0].tempo_sync);
            assert!(decoded.fx_slots[0].tape_mode);
            assert!(decoded
                .unknown_cbor_fields
                .iter()
                .any(|(k, v)| k == "future_track_v4_ext"
                    && *v == CborValue::Text("preserved".to_owned())));
        }

        // Verify full bundle save/load round-trip via AppModel commands.
        let mut model = AppModel::new();
        let r0 = RackId::from_const(0);
        let t0 = TrackId::from_const(0);
        model.dispatch(crate::Command::SetTrackStretchRatio {
            rack: r0,
            track: t0,
            ratio: 0.75,
            source_bpm_x100: Some(14_000),
        });
        model.dispatch(crate::Command::SetTrackSidechainSource {
            rack: r0,
            track: t0,
            source: Some((1, 5)),
        });
        model.dispatch(crate::Command::SetTrackSamplerQuality {
            rack: r0,
            track: t0,
            sinc16: true,
        });
        model.dispatch(crate::Command::AssignFxSlot {
            target: FxSlotTarget::Track {
                rack: r0,
                track: t0,
                slot: 0,
            },
            descriptor: FxDescriptorId::STOCK_DELAY,
        });
        model.dispatch(crate::Command::SetFxTempoSync {
            target: FxSlotTarget::Track {
                rack: r0,
                track: t0,
                slot: 0,
            },
            enabled: true,
        });
        model.dispatch(crate::Command::SetFxDelayMode {
            target: FxSlotTarget::Track {
                rack: r0,
                track: t0,
                slot: 0,
            },
            tape_mode: true,
        });
        assert!(afs.save_bundle(&model, &bundle_path).is_ok());

        let loaded = AtomicFs::load_bundle(&bundle_path);
        assert!(loaded.is_ok());
        if let Ok(b) = loaded {
            let loaded_trk = b.model.track(r0, t0);
            assert!((loaded_trk.stretch_ratio - 0.75).abs() < 1e-5);
            assert_eq!(loaded_trk.source_bpm_x100, 14_000);
            assert_eq!(loaded_trk.sidechain_source, Some((1, 5)));
            assert!(loaded_trk.sampler_sinc16);
            assert!(loaded_trk.fx_slots[0].tempo_sync);
            assert!(loaded_trk.fx_slots[0].tape_mode);
        }

        let _ = fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn pro_dj_link_audio_beat_sync_roundtrips_project_cbor_without_stage_lock() -> Result<(), String>
    {
        let mut model = AppModel::new();
        model.dispatch(crate::Command::SetProDjLinkConfig(ProDjLinkConfig {
            enabled: true,
            sync_guard: false,
            stage_lock: true,
            audio_beat_sync_enabled: false,
            ..ProDjLinkConfig::new()
        }));
        let bytes =
            encode_project_cbor(&model).map_err(|err| format!("encode_project_cbor: {err:?}"))?;
        let project =
            decode_project_cbor(&bytes).map_err(|err| format!("decode_project_cbor: {err:?}"))?;
        assert!(project.pro_dj_link.enabled);
        assert!(!project.pro_dj_link.sync_guard);
        assert!(!project.pro_dj_link.audio_beat_sync_enabled);
        assert!(!project.pro_dj_link.stage_lock);
        Ok(())
    }

    #[test]
    fn project_store_list_rename_duplicate_delete_roundtrip() -> Result<(), String> {
        let root = make_temp_dir("project_store_roundtrip").map_err(|e| format!("tmp: {e}"))?;
        let a = root.join("Alpha.sixteen");
        let b = root.join("Beta.sixteen");
        fs::create_dir_all(&a).map_err(|e| format!("mkdir a: {e}"))?;
        fs::create_dir_all(&b).map_err(|e| format!("mkdir b: {e}"))?;
        fs::write(a.join("project.cbor"), b"alpha").map_err(|e| format!("write a: {e}"))?;

        let listed = list_project_bundles(&root).map_err(|e| format!("list: {e:?}"))?;
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].name, "Alpha");
        assert_eq!(listed[1].name, "Beta");

        let renamed =
            rename_project_bundle(&root, "Alpha", "Gamma").map_err(|e| format!("rename: {e:?}"))?;
        assert!(renamed.ends_with("Gamma.sixteen"));
        assert!(!a.exists());
        assert!(renamed.is_dir());

        let dup = duplicate_project_bundle(&root, "Gamma", "GammaCopy")
            .map_err(|e| format!("dup: {e:?}"))?;
        assert!(dup.ends_with("GammaCopy.sixteen"));
        assert!(dup.join("project.cbor").is_file());
        let orig = fs::read(renamed.join("project.cbor")).map_err(|e| format!("read orig: {e}"))?;
        let copied = fs::read(dup.join("project.cbor")).map_err(|e| format!("read copy: {e}"))?;
        assert_eq!(orig, copied);

        let trashed = delete_project_bundle(&root, "Beta").map_err(|e| format!("delete: {e:?}"))?;
        assert!(trashed.starts_with(root.join(".trash")));
        assert!(!root.join("Beta.sixteen").exists());
        assert!(trashed.is_dir());

        let listed2 = list_project_bundles(&root).map_err(|e| format!("list2: {e:?}"))?;
        let names: Vec<String> = listed2.into_iter().map(|s| s.name).collect();
        assert!(names.iter().any(|n| n == "Gamma"));
        assert!(names.iter().any(|n| n == "GammaCopy"));
        assert!(!names.iter().any(|n| n == "Beta"));

        let _ = fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn project_store_rejects_unsafe_names_and_overwrite() -> Result<(), String> {
        let root = make_temp_dir("project_store_safe").map_err(|e| format!("tmp: {e}"))?;
        let a = root.join("A.sixteen");
        let b = root.join("B.sixteen");
        fs::create_dir_all(&a).map_err(|e| format!("mkdir a: {e}"))?;
        fs::create_dir_all(&b).map_err(|e| format!("mkdir b: {e}"))?;

        assert!(matches!(
            rename_project_bundle(&root, "A", "../evil"),
            Err(BundleError::InvalidFieldValue("project_bundle.name"))
        ));
        assert!(matches!(
            rename_project_bundle(&root, "A", "B"),
            Err(BundleError::InvalidFieldValue("project_bundle.exists"))
        ));
        assert!(matches!(
            duplicate_project_bundle(&root, "A", "B"),
            Err(BundleError::InvalidFieldValue("project_bundle.exists"))
        ));
        assert!(matches!(
            delete_project_bundle(&root, "../A"),
            Err(BundleError::InvalidFieldValue("project_bundle.name"))
        ));
        assert!(matches!(
            duplicate_project_bundle(&root, "A", ".hidden"),
            Err(BundleError::InvalidFieldValue("project_bundle.name"))
        ));

        let listed = list_project_bundles(&root).map_err(|e| format!("list: {e:?}"))?;
        assert_eq!(listed.len(), 2);

        let _ = fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn rename_project_bundle_case_only_preserves_contents() -> Result<(), String> {
        let root = make_temp_dir("rb_caseonly").map_err(|e| format!("tmp: {e}"))?;
        let src = root.join("MySong.sixteen");
        fs::create_dir_all(&src).map_err(|e| format!("mkdir: {e}"))?;
        fs::write(src.join("project.cbor"), b"payload").map_err(|e| format!("write: {e}"))?;

        let renamed = rename_project_bundle(&root, "MySong", "MYSONG")
            .map_err(|e| format!("rename: {e:?}"))?;
        assert!(renamed.ends_with("MYSONG.sixteen"));
        assert!(renamed.is_dir());
        let data = fs::read(renamed.join("project.cbor")).map_err(|e| format!("read: {e}"))?;
        assert_eq!(data, b"payload");

        let _ = fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn rename_project_bundle_collision_distinct_returns_exists() -> Result<(), String> {
        let root = make_temp_dir("rb_coll").map_err(|e| format!("tmp: {e}"))?;
        let a = root.join("A.sixteen");
        let b = root.join("B.sixteen");
        fs::create_dir_all(&a).map_err(|e| format!("mkdir a: {e}"))?;
        fs::create_dir_all(&b).map_err(|e| format!("mkdir b: {e}"))?;

        assert!(matches!(
            rename_project_bundle(&root, "A", "B"),
            Err(BundleError::InvalidFieldValue("project_bundle.exists"))
        ));

        let _ = fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn rename_project_bundle_identical_name_returns_name() -> Result<(), String> {
        let root = make_temp_dir("rb_ident").map_err(|e| format!("tmp: {e}"))?;
        let a = root.join("A.sixteen");
        fs::create_dir_all(&a).map_err(|e| format!("mkdir a: {e}"))?;

        assert!(matches!(
            rename_project_bundle(&root, "A", "A"),
            Err(BundleError::InvalidFieldValue("project_bundle.name"))
        ));

        let _ = fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn rename_project_bundle_symlink_source_rejected() -> Result<(), String> {
        let root = make_temp_dir("rb_symlink").map_err(|e| format!("tmp: {e}"))?;
        let target = root.join("real.sixteen");
        fs::create_dir_all(&target).map_err(|e| format!("mkdir: {e}"))?;
        let link = root.join("link.sixteen");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&target, &link).map_err(|e| format!("symlink: {e}"))?;

        assert!(matches!(
            rename_project_bundle(&root, "link", "Renamed"),
            Err(BundleError::SymlinkNotAllowed)
        ));

        let _ = fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn c04_read_regular_file_capped_uses_o_nofollow_and_rejects_symlink() -> Result<(), String> {
        let root = make_temp_dir("c04_nofollow").map_err(|e| format!("tmp: {e}"))?;
        let real = root.join("real.bin");
        fs::write(&real, b"abc").map_err(|e| format!("write: {e}"))?;

        let bytes = read_regular_file_capped(&real, 16).map_err(|e| format!("read: {e}"))?;
        assert_eq!(bytes, b"abc".to_vec());
        assert!(matches!(
            read_regular_file_capped(&real, 2),
            Err(BundleError::FileTooLarge(_))
        ));
        assert!(matches!(
            read_regular_file_capped(&root.join("missing.bin"), 16),
            Err(BundleError::MissingFile(_))
        ));

        #[cfg(unix)]
        {
            let link = root.join("link.bin");
            std::os::unix::fs::symlink(&real, &link).map_err(|e| format!("symlink: {e}"))?;
            assert!(matches!(
                read_regular_file_capped(&link, 16),
                Err(BundleError::SymlinkNotAllowed)
            ));

            let raw_err = open_readonly_no_follow(&link);
            assert!(raw_err.is_err());
            if let Err(err) = raw_err {
                assert!(crate::is_symlink_loop_error(&err));
            }
            assert!(matches!(
                open_readonly_no_follow_checked(&link),
                Err(BundleError::SymlinkNotAllowed)
            ));
            assert!(matches!(
                open_readonly_no_follow_checked(&root.join("missing.bin")),
                Err(BundleError::Io(ErrorKind::NotFound))
            ));
        }

        let _ = fs::remove_dir_all(&root);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn write_commit_marker_rejects_symlink_at_b_commit_and_writes_regular_file(
    ) -> Result<(), String> {
        let root = make_temp_dir("c32_commit_symlink").map_err(|e| format!("tmp: {e}"))?;
        let marker = CommitMarker {
            manifest_crc32c: 0x1234_abcd,
            manifest_sha256: "a".repeat(64),
        };
        let marker_path = root.join("real.sixteen.B.commit");
        write_commit_marker(&marker_path, &marker).map_err(|e| format!("write: {e}"))?;
        let written = fs::read_to_string(&marker_path).map_err(|e| format!("read back: {e}"))?;
        assert!(written.contains("step=commit"));

        let victim = root.join("victim.txt");
        fs::write(&victim, b"keep-me").map_err(|e| format!("write victim: {e}"))?;
        let link_path = root.join("link.sixteen.B.commit");
        std::os::unix::fs::symlink(&victim, &link_path).map_err(|e| format!("symlink: {e}"))?;
        assert!(matches!(
            write_commit_marker(&link_path, &marker),
            Err(BundleError::SymlinkNotAllowed)
        ));
        let victim_after = fs::read_to_string(&victim).map_err(|e| format!("read victim: {e}"))?;
        assert_eq!(victim_after, "keep-me");

        let _ = fs::remove_dir_all(&root);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn copy_dir_recursive_no_symlinks_copies_regular_and_rejects_symlink_files(
    ) -> Result<(), String> {
        let root = make_temp_dir("c32_copy_dir").map_err(|e| format!("tmp: {e}"))?;
        let src = root.join("src");
        fs::create_dir_all(&src).map_err(|e| format!("mkdir: {e}"))?;
        fs::write(src.join("a.bin"), b"hello").map_err(|e| format!("write: {e}"))?;
        let dst = root.join("dst");
        copy_dir_recursive_no_symlinks(&src, &dst).map_err(|e| format!("copy: {e}"))?;
        let copied = fs::read_to_string(dst.join("a.bin")).map_err(|e| format!("read: {e}"))?;
        assert_eq!(copied, "hello");

        let victim = root.join("victim.bin");
        fs::write(&victim, b"secret").map_err(|e| format!("write victim: {e}"))?;
        std::os::unix::fs::symlink(&victim, src.join("link.bin"))
            .map_err(|e| format!("symlink: {e}"))?;
        let dst2 = root.join("dst2");
        assert!(matches!(
            copy_dir_recursive_no_symlinks(&src, &dst2),
            Err(BundleError::SymlinkNotAllowed)
        ));

        let _ = fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn step_locks_reject_out_of_range_and_non_finite_fields() -> Result<(), String> {
        let make_pat = |step: u64, value: f64, change: u64| -> CborValue {
            CborValue::Map(vec![
                (CborValue::Text("index".to_owned()), CborValue::Unsigned(0)),
                (
                    CborValue::Text("step_locks".to_owned()),
                    CborValue::Array(vec![CborValue::Map(vec![
                        (
                            CborValue::Text("step".to_owned()),
                            CborValue::Unsigned(step),
                        ),
                        (CborValue::Text("slot".to_owned()), CborValue::Unsigned(0)),
                        (
                            CborValue::Text("value".to_owned()),
                            CborValue::Float64(value),
                        ),
                        (
                            CborValue::Text("change".to_owned()),
                            CborValue::Unsigned(change),
                        ),
                    ])]),
                ),
            ])
        };

        assert!(matches!(
            decode_track_pattern_cbor(&make_pat(STEPS_PER_PATTERN as u64, 0.5, 1)),
            Err(BundleError::InvalidFieldValue(_))
        ));
        assert!(matches!(
            decode_track_pattern_cbor(&make_pat(0, 0.5, 256)),
            Err(BundleError::InvalidFieldValue(_))
        ));
        assert!(matches!(
            decode_track_pattern_cbor(&make_pat(0, f64::NAN, 1)),
            Err(BundleError::InvalidFieldValue(_))
        ));
        assert!(matches!(
            decode_track_pattern_cbor(&make_pat(0, 1.5, 1)),
            Err(BundleError::InvalidFieldValue(_))
        ));
        assert!(matches!(
            decode_track_pattern_cbor(&make_pat(0, 0.5, 1)),
            Ok(Some((0, _)))
        ));
        Ok(())
    }

    #[test]
    fn out_of_range_cbor_integers_rejected_cleanly() -> Result<(), String> {
        let bad_scale = CborValue::Map(vec![(
            CborValue::Text("scale_type".to_owned()),
            CborValue::Unsigned(300),
        )]);
        assert!(matches!(
            decode_scale_assign_cbor(&bad_scale, "track.pad_scale"),
            Err(BundleError::InvalidFieldValue(_))
        ));

        let mut track_seq = encode_track_cbor(0, &TrackModel::new(0), 0);
        let mut mutated = false;
        if let CborValue::Map(ref mut fields) = track_seq {
            fields.push((
                CborValue::Text("seq_settings".to_owned()),
                CborValue::Map(vec![(
                    CborValue::Text("retrigger_count".to_owned()),
                    CborValue::Unsigned(256),
                )]),
            ));
            mutated = true;
        }
        assert!(mutated);
        assert!(matches!(
            decode_track_cbor(0, &track_seq),
            Err(BundleError::InvalidFieldValue(_))
        ));

        let mut track_slice = encode_track_cbor(0, &TrackModel::new(0), 0);
        let mut mutated_slice = false;
        if let CborValue::Map(ref mut fields) = track_slice {
            fields.push((
                CborValue::Text("slice_settings".to_owned()),
                CborValue::Map(vec![(
                    CborValue::Text("window_offset".to_owned()),
                    CborValue::from_i64(i64::from(i32::MAX) + 1),
                )]),
            ));
            mutated_slice = true;
        }
        assert!(mutated_slice);
        assert!(matches!(
            decode_track_cbor(0, &track_slice),
            Err(BundleError::InvalidFieldValue(_))
        ));

        let scene_bytes = encode_scene_cbor(0, &RackModel::new(0))
            .map_err(|err| format!("encode scene: {err}"))?;
        let mut scene_val = decode_cbor_with_limits(&scene_bytes, CborLimits::default())
            .map_err(|err| format!("decode scene: {err}"))?;
        let mut mutated_scene = false;
        if let CborValue::Map(ref mut fields) = scene_val {
            for (k, v) in fields.iter_mut() {
                if k.as_text() == Some("output_assign") {
                    *v = CborValue::Unsigned(300);
                    mutated_scene = true;
                }
            }
        }
        assert!(mutated_scene);
        let bad_scene_bytes =
            encode_cbor(&scene_val).map_err(|err| format!("encode bad scene: {err}"))?;
        assert!(matches!(
            decode_scene_cbor(0, &bad_scene_bytes),
            Err(BundleError::InvalidFieldValue(_))
        ));
        Ok(())
    }

    #[test]
    fn unchecked_cbor_integer_casts_reject_out_of_range_values() {
        let bad_xy_mode = CborValue::Map(vec![(
            CborValue::Text("mode".to_owned()),
            CborValue::Unsigned(256),
        )]);
        assert!(matches!(
            decode_xy_fx_cbor(&bad_xy_mode),
            Err(BundleError::InvalidFieldValue("xy_fx.mode"))
        ));
        let bad_xy_mask = CborValue::Map(vec![(
            CborValue::Text("track_mask".to_owned()),
            CborValue::Unsigned(70_000),
        )]);
        assert!(matches!(
            decode_xy_fx_cbor(&bad_xy_mask),
            Err(BundleError::InvalidFieldValue("xy_fx.track_mask"))
        ));

        let track_with_field = |key: &str, val: CborValue| -> CborValue {
            let mut encoded = encode_track_cbor(0, &TrackModel::new(0), 0);
            if let CborValue::Map(ref mut fields) = encoded {
                if let Some(pos) = fields.iter().position(|(k, _)| k.as_text() == Some(key)) {
                    fields[pos].1 = val;
                } else {
                    fields.push((CborValue::Text(key.to_owned()), val));
                }
            }
            encoded
        };

        let bad_lfo_random = track_with_field(
            "lfo",
            CborValue::Map(vec![(
                CborValue::Text("random_seed_count".to_owned()),
                CborValue::Unsigned(256),
            )]),
        );
        assert!(matches!(
            decode_track_cbor(0, &bad_lfo_random),
            Err(BundleError::InvalidFieldValue(
                "track.lfo.random_seed_count"
            ))
        ));

        let bad_lfo_sync = track_with_field(
            "lfo",
            CborValue::Map(vec![(
                CborValue::Text("sync_table".to_owned()),
                CborValue::Unsigned(256),
            )]),
        );
        assert!(matches!(
            decode_track_cbor(0, &bad_lfo_sync),
            Err(BundleError::InvalidFieldValue("track.lfo.sync_table"))
        ));

        let bad_send_channel = track_with_field("send_channel", CborValue::Unsigned(256));
        assert!(matches!(
            decode_track_cbor(0, &bad_send_channel),
            Err(BundleError::InvalidFieldValue("track.send_channel"))
        ));

        let midi_cases: Vec<(CborValue, &'static str)> = vec![
            (
                CborValue::Map(vec![(
                    CborValue::Text("notes".to_owned()),
                    CborValue::Array(vec![CborValue::Unsigned(256)]),
                )]),
                "track.midi_track.notes",
            ),
            (
                CborValue::Map(vec![(
                    CborValue::Text("velocity".to_owned()),
                    CborValue::Unsigned(256),
                )]),
                "track.midi_track.velocity",
            ),
            (
                CborValue::Map(vec![(
                    CborValue::Text("note_length".to_owned()),
                    CborValue::Unsigned(256),
                )]),
                "track.midi_track.note_length",
            ),
            (
                CborValue::Map(vec![(
                    CborValue::Text("pitch_bend".to_owned()),
                    CborValue::from_i64(40_000),
                )]),
                "track.midi_track.pitch_bend",
            ),
            (
                CborValue::Map(vec![(
                    CborValue::Text("aftertouch".to_owned()),
                    CborValue::Unsigned(256),
                )]),
                "track.midi_track.aftertouch",
            ),
            (
                CborValue::Map(vec![(
                    CborValue::Text("cc_bank2".to_owned()),
                    CborValue::Array(vec![CborValue::Unsigned(256)]),
                )]),
                "track.midi_track.cc_bank2",
            ),
        ];
        for (midi_val, field) in midi_cases {
            let track = track_with_field("midi_track", midi_val);
            assert!(matches!(
                decode_track_cbor(0, &track),
                Err(BundleError::InvalidFieldValue(name)) if name == field
            ));
        }
    }

    #[cfg(unix)]
    #[test]
    fn read_regular_file_capped_rejects_non_regular_after_open_guard() {
        assert!(matches!(
            read_regular_file_capped(Path::new("/dev/null"), 64),
            Err(BundleError::NotARegularFile)
        ));
    }
}

#[cfg(test)]
mod convergence_c41_tmpfs_tests {
    use super::*;

    #[test]
    fn tmpfs_size_percent_and_shmem_subtraction_never_overestimate() {
        let meminfo =
            "MemTotal:       1000000 kB\nMemAvailable:    800000 kB\nShmem:            4096 kB\n";
        let avail = query_free_bytes_from_proc("rw,size=50%", meminfo);
        assert_eq!(avail, Some(507_805_696));
    }

    #[test]
    fn tmpfs_shmem_larger_than_cap_saturates_to_zero() {
        let meminfo = "MemTotal: 1000 kB\nMemAvailable: 1024000 kB\nShmem: 2000 kB\n";
        assert_eq!(query_free_bytes_from_proc("size=50%", meminfo), Some(0));
    }

    #[test]
    fn tmpfs_explicit_size_units_shmem_and_mem_available_cap() {
        let meminfo = "MemAvailable: 100000 kB\nMemTotal: 1000000 kB\nShmem: 1000 kB\n";
        assert_eq!(
            query_free_bytes_from_proc("size=1G", meminfo),
            Some(100_000 * 1024)
        );
        assert_eq!(
            query_free_bytes_from_proc("rw,size=1M,nodev", meminfo),
            Some(24_576)
        );
        assert_eq!(
            query_free_bytes_from_proc("rw", meminfo),
            Some(100_000 * 1024)
        );
    }

    #[test]
    fn tmpfs_size_percent_without_mem_total_falls_back_to_mem_available() {
        let meminfo = "MemAvailable: 100000 kB\n";
        assert_eq!(
            query_free_bytes_from_proc("size=50%", meminfo),
            Some(100_000 * 1024)
        );
    }

    #[test]
    fn tmpfs_omitted_size_defaults_to_half_mem_total_minus_shmem() {
        // Kernel default tmpfs size = 50% of MemTotal.
        let meminfo = "MemTotal: 1000000 kB\nMemAvailable: 600000 kB\nShmem: 100000 kB\n";
        let expected_cap = (1_000_000u64 * 1024 / 2) - 100_000 * 1024;
        assert_eq!(
            query_free_bytes_from_proc("rw,nodev", meminfo),
            Some(expected_cap)
        );
        // MemAvailable still caps the default when it is lower than the shrunk tmpfs cap.
        let tight = "MemTotal: 1000000 kB\nMemAvailable: 200000 kB\nShmem: 100000 kB\n";
        assert_eq!(
            query_free_bytes_from_proc("rw", tight),
            Some(200_000 * 1024)
        );
        // Shmem larger than the default cap saturates to zero.
        let full = "MemTotal: 1000000 kB\nMemAvailable: 900000 kB\nShmem: 600000 kB\n";
        assert_eq!(query_free_bytes_from_proc("rw", full), Some(0));
    }
}
