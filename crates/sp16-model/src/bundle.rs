//! Canonical `.sixteen` CBOR v2 project bundle codec and FAT32 6-phase `B.commit` WAL
//! (`AtomicFs`) strictly implementing:
//! - `PRD §8.1` (`manifest.cbor`, `project.cbor`, `scene-01.cbor..scene-16.cbor`,
//!   `samples/`, `plugins/`, `source/`).
//! - `Threat Model §2` (FAT32 6-phase `B.commit` WAL, pre-read `recover()` before
//!   `carry_over()`, `B.orphan-*` preservation, `rack-*.cbor` `SchemaConflict` hard ban,
//!   `>= 256 MiB` `FreeSpaceGuard`, read-only mount check, symlink & traversal jail).
//! - `Threat Model §3.3` (bounded CBOR parser limits, finite-checked floats, strict bounds).

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::Command as ProcessCommand;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use sp16_core::{RackId, TrackId, RACK_COUNT, TRACK_COUNT};

use crate::cbor::{
    decode_cbor_with_limits, encode_cbor, CborError, CborLimits, CborValue, DEFAULT_MAX_INPUT_BYTES,
};
use crate::hash::{crc32c, sha256_hex};
use crate::project::{
    finite_clamp, FxDescriptorId, FxSlotState, GlobalBusesModel, MixerLevel, OutputRoute,
    PatternLaunchScope, RackModel, TrackModel, DEFAULT_FX_PARAM, DEFAULT_PAN, DEFAULT_SEND,
    DEFAULT_VOLUME, FX_PARAM_COUNT, MASTER_FX_SLOT_COUNT, MAX_CHOKE_GROUP, MAX_PAN,
    MAX_PATTERN_INDEX, MAX_PATTERN_LENGTH, MAX_SEND, MAX_VOLUME, MIN_PAN, MIN_PATTERN_LENGTH,
    MIN_SEND, MIN_VOLUME, RACK_FX_SLOT_COUNT, SEND_FX_SLOT_COUNT, TRACK_FX_SLOT_COUNT,
};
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

const BUNDLE_SUBDIRS: [&str; 3] = ["samples", "plugins", "source"];

static ORPHAN_SEQ: AtomicU64 = AtomicU64::new(1);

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

/// Pure-safe OS free-space checker using `stat -f` with POSIX `df -k -P` fallback.
#[derive(Copy, Clone, Eq, PartialEq, Debug, Default)]
pub struct SystemFreeSpaceChecker;

impl FreeSpaceChecker for SystemFreeSpaceChecker {
    fn available_bytes(&self, path: &Path) -> Result<u64, BundleError> {
        let probe_dir = existing_ancestor_dir(path)?;
        if let Some(bytes) = query_free_bytes_via_stat(&probe_dir) {
            return Ok(bytes);
        }
        if let Some(bytes) = query_free_bytes_via_df(&probe_dir) {
            return Ok(bytes);
        }
        Err(BundleError::Io(ErrorKind::Unsupported))
    }
}

fn existing_ancestor_dir(path: &Path) -> Result<PathBuf, BundleError> {
    let mut cur = path;
    loop {
        if cur.exists() {
            let meta = fs::symlink_metadata(cur)?;
            if meta.file_type().is_dir() {
                return Ok(cur.to_path_buf());
            }
            if let Some(parent) = cur.parent() {
                if !parent.as_os_str().is_empty() {
                    cur = parent;
                    continue;
                }
            }
            return Ok(PathBuf::from("."));
        }
        match cur.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => cur = parent,
            _ => return Ok(PathBuf::from(".")),
        }
    }
}

fn query_free_bytes_via_stat(dir: &Path) -> Option<u64> {
    let out = ProcessCommand::new("stat")
        .arg("-f")
        .arg("-c")
        .arg("%a %S")
        .arg(dir)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = core::str::from_utf8(&out.stdout).ok()?.trim();
    let mut parts = text.split_whitespace();
    let blocks = parts.next()?.parse::<u64>().ok()?;
    let block_size = parts.next()?.parse::<u64>().ok()?;
    blocks.checked_mul(block_size)
}

fn query_free_bytes_via_df(dir: &Path) -> Option<u64> {
    let out = ProcessCommand::new("df")
        .arg("-k")
        .arg("-P")
        .arg(dir)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = core::str::from_utf8(&out.stdout).ok()?;
    let data_line = text.lines().nth(1)?;
    let avail_kib = data_line.split_whitespace().nth(3)?.parse::<u64>().ok()?;
    avail_kib.checked_mul(1024)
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
/// and `ZERO-FLASH` / system prefixes (`/dev`, `/sys`, `/proc`).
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
    for comp in path.components() {
        match comp {
            Component::ParentDir => return Err(BundleError::InvalidPath),
            Component::RootDir => is_root = true,
            Component::Normal(seg) => {
                if is_root && !first_normal_checked {
                    first_normal_checked = true;
                    if seg == "dev" || seg == "sys" || seg == "proc" {
                        return Err(BundleError::ForbiddenPath);
                    }
                }
            }
            Component::CurDir | Component::Prefix(_) => {}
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
                let mut outcome = RecoveryOutcome::QuarantinedStaging;
                if old_exists {
                    fs::rename(&paths.old, &paths.live)?;
                    outcome = RecoveryOutcome::RestoredFromOld;
                }
                let _ = fs::remove_file(&paths.commit_marker);
                sync_dir(&paths.parent)?;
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
                let _ = fs::remove_file(&paths.commit_marker);
                if old_exists {
                    if verify_bundle_dir(&paths.live).is_ok() {
                        let _ = fs::remove_dir_all(&paths.old);
                    } else {
                        let old_orphan = paths.next_orphan_path()?;
                        fs::rename(&paths.old, &old_orphan)?;
                        orphan_paths.push(old_orphan);
                    }
                }
                sync_dir(&paths.parent)?;
                return Ok(RecoveryReport {
                    outcome: RecoveryOutcome::CleanedAfterCommit,
                    orphan_paths,
                    needs_disk_check,
                });
            }

            // !staging_exists && !live_exists
            if old_exists {
                fs::rename(&paths.old, &paths.live)?;
                let _ = fs::remove_file(&paths.commit_marker);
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

    /// Saves `model` into `<bundle_path>` with an optional deterministic `FaultHook` for
    /// power-cut crash recovery testing.
    pub fn save_bundle_with_fault(
        &self,
        model: &AppModel,
        bundle_path: &Path,
        fault: FaultHook,
    ) -> Result<BundleManifest, BundleError> {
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

        // Encode all canonical CBOR chunks in memory before touching disk.
        let now_ms = now_unix_ms();
        let created_ms = if model.created_unix_ms() > 0 {
            model.created_unix_ms()
        } else {
            now_ms
        };
        let saved_ms = now_ms.max(created_ms);

        let project_bytes = encode_project_cbor(model)?;
        let mut scene_files: Vec<(String, Vec<u8>)> = Vec::with_capacity(RACK_COUNT);
        for rack_idx in 0..RACK_COUNT {
            let fname = scene_filename(rack_idx);
            let bytes = encode_scene_cbor(rack_idx, &model.racks()[rack_idx])?;
            scene_files.push((fname, bytes));
        }

        let mut chunks: Vec<ChunkDigest> = Vec::with_capacity(1 + RACK_COUNT);
        chunks.push(ChunkDigest {
            path: "project.cbor".to_owned(),
            bytes: project_bytes.len() as u64,
            crc32c: crc32c(&project_bytes),
            sha256: sha256_hex(&project_bytes),
        });
        for (fname, bytes) in &scene_files {
            chunks.push(ChunkDigest {
                path: fname.clone(),
                bytes: bytes.len() as u64,
                crc32c: crc32c(bytes),
                sha256: sha256_hex(bytes),
            });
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

        // Compute total staged size (CBOR chunks + carried-over subdirs) and enforce FreeSpaceGuard.
        let carry_over_bytes = if live_exists {
            measure_carry_over_bytes(&paths.live)?
        } else {
            0
        };
        let cbor_bytes: u64 = (manifest_bytes.len() as u64)
            .saturating_add(project_bytes.len() as u64)
            .saturating_add(
                scene_files
                    .iter()
                    .map(|(_, b)| b.len() as u64)
                    .fold(0u64, u64::saturating_add),
            );
        let staged_bytes = cbor_bytes.saturating_add(carry_over_bytes);
        let _ = self
            .guard
            .check(&paths.parent, staged_bytes, self.checker.as_ref())?;

        // -------------------------------------------------------------------
        // Phase 1: STAGE into <name>.sixteen.staging + carry_over subdirs
        // -------------------------------------------------------------------
        fs::create_dir(&paths.staging)?;
        for sub in BUNDLE_SUBDIRS {
            fs::create_dir(paths.staging.join(sub))?;
        }

        let mut written_files: Vec<PathBuf> = Vec::with_capacity(2 + RACK_COUNT);
        let project_dst = paths.staging.join("project.cbor");
        write_new_file(&project_dst, &project_bytes)?;
        written_files.push(project_dst);

        for (fname, bytes) in &scene_files {
            let dst = paths.staging.join(fname);
            write_new_file(&dst, bytes)?;
            written_files.push(dst);
        }

        let manifest_dst = paths.staging.join("manifest.cbor");
        write_new_file(&manifest_dst, &manifest_bytes)?;
        written_files.push(manifest_dst);

        if live_exists {
            carry_over_subdirs(&paths.live, &paths.staging, &mut written_files)?;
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

        Ok(manifest)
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

        // Hard schema guard: reject ANY legacy rack-*.cbor immediately.
        check_no_legacy_rack_files(&paths.live)?;

        let manifest_path = paths.live.join("manifest.cbor");
        let manifest_bytes = read_regular_file_capped(&manifest_path, MAX_MANIFEST_BYTES)?;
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
        let project_data = decode_project_cbor(project_raw)?;

        let mut racks_vec: Vec<RackModel> = Vec::with_capacity(RACK_COUNT);
        for rack_idx in 0..RACK_COUNT {
            let scene_raw = &verified_chunks[1 + rack_idx].1;
            let rack = decode_scene_cbor(rack_idx, scene_raw)?;
            racks_vec.push(rack);
        }

        let model = AppModel::from_loaded_bundle(
            manifest.project_name.clone(),
            manifest.created_unix_ms,
            manifest.saved_unix_ms,
            project_data,
            racks_vec,
        );

        Ok(LoadedBundle {
            model,
            manifest,
            recovery,
        })
    }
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

    let file = File::open(path)?;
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
            let data = fs::read(&src_path)?;
            let src_crc = crc32c(&data);
            write_new_file(&dst_path, &data)?;
            let verify_data = fs::read(&dst_path)?;
            if verify_data.len() != data.len() || crc32c(&verify_data) != src_crc {
                return Err(BundleError::ChecksumMismatch { path: name });
            }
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
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)?;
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
    CborValue::Map(vec![
        (CborValue::Text("descriptor".to_owned()), desc_val),
        (
            CborValue::Text("bypassed".to_owned()),
            CborValue::Bool(slot.bypassed),
        ),
        (CborValue::Text("params".to_owned()), params_arr),
    ])
}

fn decode_fx_slot_cbor(val: &CborValue) -> Result<FxSlotState, BundleError> {
    let Some(entries) = val.as_map() else {
        return Err(BundleError::InvalidFieldType("fx_slot"));
    };
    let mut descriptor: Option<Option<FxDescriptorId>> = None;
    let mut bypassed: Option<bool> = None;
    let mut params: Option<[f32; FX_PARAM_COUNT]> = None;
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
            _ => {
                unknown = unknown.saturating_add(1);
                if unknown > MAX_UNKNOWN_BUNDLE_FIELDS {
                    return Err(BundleError::TooManyUnknownFields);
                }
            }
        }
    }

    Ok(FxSlotState {
        descriptor: descriptor.ok_or(BundleError::MissingField("fx_slot.descriptor"))?,
        bypassed: bypassed.ok_or(BundleError::MissingField("fx_slot.bypassed"))?,
        params: params.ok_or(BundleError::MissingField("fx_slot.params"))?,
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

#[derive(Clone, Debug)]
pub(crate) struct DecodedProjectData {
    pub bpm_x100: u16,
    pub swing_pct: u8,
    pub focused_rack: RackId,
    pub selected_track: TrackId,
    pub pattern_launch_scope: PatternLaunchScope,
    pub mixer_level: MixerLevel,
    pub global_buses: GlobalBusesModel,
}

fn encode_project_cbor(model: &AppModel) -> Result<Vec<u8>, BundleError> {
    let buses = model.global_buses();
    let (mixer_mode, mixer_rack) = match model.mixer_level() {
        MixerLevel::Racks1To16 => ("racks", 0u64),
        MixerLevel::RackTracks(r) => ("rack_tracks", r.get() as u64),
    };

    let root = CborValue::Map(vec![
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
    ]);
    Ok(encode_cbor(&root)?)
}

fn decode_project_cbor(bytes: &[u8]) -> Result<DecodedProjectData, BundleError> {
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
            _ => {
                unknown = unknown.saturating_add(1);
                if unknown > MAX_UNKNOWN_BUNDLE_FIELDS {
                    return Err(BundleError::TooManyUnknownFields);
                }
            }
        }
    }

    let _ = schema_version.ok_or(BundleError::MissingField("schema_version"))?;
    let mixer_level = match mixer_mode.as_deref() {
        Some("rack_tracks") => MixerLevel::RackTracks(mixer_rack.unwrap_or(RackId::ZERO)),
        _ => MixerLevel::Racks1To16,
    };

    Ok(DecodedProjectData {
        bpm_x100: bpm_x100.unwrap_or(DEFAULT_BPM_X100),
        swing_pct: swing_pct.unwrap_or(DEFAULT_SWING_PCT),
        focused_rack: focused_rack.ok_or(BundleError::MissingField("focused_rack"))?,
        selected_track: selected_track.ok_or(BundleError::MissingField("selected_track"))?,
        pattern_launch_scope: scope.ok_or(BundleError::MissingField("pattern_launch_scope"))?,
        mixer_level,
        global_buses: GlobalBusesModel {
            send_a_return: send_a_return.ok_or(BundleError::MissingField("send_a_return"))?,
            send_a_fx: send_a_fx.ok_or(BundleError::MissingField("send_a_fx"))?,
            send_b_return: send_b_return.ok_or(BundleError::MissingField("send_b_return"))?,
            send_b_fx: send_b_fx.ok_or(BundleError::MissingField("send_b_fx"))?,
            master_volume: master_volume.ok_or(BundleError::MissingField("master_volume"))?,
            master_fx: master_fx.ok_or(BundleError::MissingField("master_fx"))?,
        },
    })
}

fn encode_track_cbor(track_idx: usize, track: &TrackModel) -> CborValue {
    let sample_val = match &track.sample_id {
        Some(s) => CborValue::Text(s.clone()),
        None => CborValue::Null,
    };
    CborValue::Map(vec![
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
    ])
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
            _ => {
                unknown = unknown.saturating_add(1);
                if unknown > MAX_UNKNOWN_BUNDLE_FIELDS {
                    return Err(BundleError::TooManyUnknownFields);
                }
            }
        }
    }

    let _ = track_index.ok_or(BundleError::MissingField("track.track_index"))?;
    Ok(TrackModel {
        name: name.ok_or(BundleError::MissingField("track.name"))?,
        sample_id: sample_id.ok_or(BundleError::MissingField("track.sample_id"))?,
        volume: volume.ok_or(BundleError::MissingField("track.volume"))?,
        pan: pan.ok_or(BundleError::MissingField("track.pan"))?,
        send_a: send_a.ok_or(BundleError::MissingField("track.send_a"))?,
        send_b: send_b.ok_or(BundleError::MissingField("track.send_b"))?,
        output_route: output_route.ok_or(BundleError::MissingField("track.output_route"))?,
        mute: mute.ok_or(BundleError::MissingField("track.mute"))?,
        solo: solo.ok_or(BundleError::MissingField("track.solo"))?,
        choke_group: choke_group.ok_or(BundleError::MissingField("track.choke_group"))?,
        pattern_length: pattern_length.ok_or(BundleError::MissingField("track.pattern_length"))?,
        fx_slots: fx_slots.ok_or(BundleError::MissingField("track.fx_slots"))?,
        selected_fx_slot: selected_fx_slot
            .ok_or(BundleError::MissingField("track.selected_fx_slot"))?,
    })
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
            .map(|(i, t)| encode_track_cbor(i, t))
            .collect(),
    );
    let root = CborValue::Map(vec![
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
    ]);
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
    let mut tracks_vec: Option<Vec<TrackModel>> = None;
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
            _ => {
                unknown = unknown.saturating_add(1);
                if unknown > MAX_UNKNOWN_BUNDLE_FIELDS {
                    return Err(BundleError::TooManyUnknownFields);
                }
            }
        }
    }

    let _ = schema_version.ok_or(BundleError::MissingField("scene.schema_version"))?;
    let _ = rack_index.ok_or(BundleError::MissingField("scene.rack_index"))?;
    let parsed_tracks = tracks_vec.ok_or(BundleError::MissingField("scene.tracks"))?;
    let Ok(tracks_arr): Result<[TrackModel; TRACK_COUNT], _> = parsed_tracks.try_into() else {
        return Err(BundleError::InvalidFieldValue("scene.tracks"));
    };

    Ok(RackModel {
        name: name.ok_or(BundleError::MissingField("scene.name"))?,
        volume: volume.ok_or(BundleError::MissingField("scene.volume"))?,
        mute: mute.ok_or(BundleError::MissingField("scene.mute"))?,
        solo: solo.ok_or(BundleError::MissingField("scene.solo"))?,
        active_pattern: active_pattern.ok_or(BundleError::MissingField("scene.active_pattern"))?,
        queued_pattern: queued_pattern.ok_or(BundleError::MissingField("scene.queued_pattern"))?,
        fx_slots: fx_slots.ok_or(BundleError::MissingField("scene.fx_slots"))?,
        tracks: tracks_arr,
    })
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
    fn bundle_save_and_load_roundtrips_full_16x16_state_and_carry_over_assets() {
        let Ok(root) = make_temp_dir("roundtrip") else {
            return;
        };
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
    }

    #[test]
    fn hard_schema_guard_rejects_legacy_rack_cbor_and_detects_checksum_tamper() {
        let Ok(root) = make_temp_dir("schema_guard") else {
            return;
        };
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
    }

    #[test]
    fn free_space_guard_blocks_writes_below_256_mib_floor() {
        let Ok(root) = make_temp_dir("free_space") else {
            return;
        };
        let bundle_path = root.join("lowspace.sixteen");
        let afs = make_fs_with_space(EMMC_MIN_FREE_BYTES - 1);
        let model = AppModel::new();

        let err = afs.save_bundle(&model, &bundle_path).err();
        assert!(matches!(err, Some(BundleError::InsufficientSpace { .. })));
        assert!(!bundle_path.exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn power_cut_fault_hooks_recover_cleanly_at_every_phase_and_preserve_orphans() {
        let hooks = [
            (FaultHook::FailAfterPhase1Stage, 12_000u16, true),
            (FaultHook::FailAfterPhase2Sync, 12_000u16, true),
            (FaultHook::FailAfterPhase3CommitMarker, 14_000u16, false),
            (FaultHook::FailAfterPhase4RenameOld, 14_000u16, false),
            (FaultHook::FailAfterPhase5RenameNew, 14_000u16, false),
        ];

        for (idx, (hook, expected_bpm, expect_orphan)) in hooks.into_iter().enumerate() {
            let Ok(root) = make_temp_dir(&format!("fault_{idx}")) else {
                return;
            };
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
    }

    #[test]
    fn torn_rename_quarantines_without_deleting_and_guards_reject_bad_paths_and_symlinks() {
        let Ok(root) = make_temp_dir("torn_and_sec") else {
            return;
        };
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
    }
}
