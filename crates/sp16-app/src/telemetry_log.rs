#![allow(dead_code)]
#![forbid(unsafe_code)]

//! Non-blocking USB/SSH live telemetry logger for SP16:LIVE v3.
//!
//! Architecture:
//! - RT Core 3 / Core 2 producers push fixed-size `TelemetryRecord` values into a
//!   preallocated bounded `TelemetryChannel` (`sync_channel(512)`). `try_push()`
//!   never blocks and never allocates on the heap; overflow records are dropped
//!   and counted atomically in `dropped_records`.
//! - Off-RT Core 0 drains records via `TelemetryWriter` into rotating JSONL files
//!   (`sp16live-0.jsonl`..`sp16live-4.jsonl`) and/or `stdout` (`--telemetry-stdout`).
//! - Strict `ZERO-FLASH` path validation refuses `/dev/mtd*`, `/dev/ubi*`,
//!   `/dev/mmcblk0*`, `/boot`, `/sys`, and `/proc`.
//! - Read-only or unmounted storage fails closed (`io_errors` incremented, zero panics).

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, ErrorKind, Write};
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

/// Linux `O_NOFOLLOW` flag value (architecture-specific: `0o100000` on ARM/AArch64,
/// `0o400000` on x86/x86_64).
#[cfg(all(unix, any(target_arch = "arm", target_arch = "aarch64")))]
const O_NOFOLLOW_FLAG: i32 = 0o100000;
#[cfg(all(unix, any(target_arch = "x86", target_arch = "x86_64")))]
const O_NOFOLLOW_FLAG: i32 = 0o400000;
#[cfg(all(
    unix,
    not(any(
        target_arch = "arm",
        target_arch = "aarch64",
        target_arch = "x86",
        target_arch = "x86_64"
    ))
))]
const O_NOFOLLOW_FLAG: i32 = 0o400000;

/// Default bounded channel capacity (preallocated ring, zero alloc on `try_push`).
pub const TELEMETRY_CHANNEL_CAP: usize = 512;
/// Default maximum bytes per rotating JSONL log file (2 MiB).
pub const DEFAULT_MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
/// Default maximum number of rotated JSONL files (`sp16live-0.jsonl`..`sp16live-4.jsonl`).
pub const DEFAULT_MAX_FILES: u32 = 5;

#[allow(dead_code)]
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum TelemetryKind {
    AudioTick,
    Xrun,
    MidiEvent,
    PanelEvent,
    ThermalRam,
    Boot,
    Crash,
    HilProbe,
}

impl fmt::Display for TelemetryKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AudioTick => f.write_str("AudioTick"),
            Self::Xrun => f.write_str("Xrun"),
            Self::MidiEvent => f.write_str("MidiEvent"),
            Self::PanelEvent => f.write_str("PanelEvent"),
            Self::ThermalRam => f.write_str("ThermalRam"),
            Self::Boot => f.write_str("Boot"),
            Self::Crash => f.write_str("Crash"),
            Self::HilProbe => f.write_str("HilProbe"),
        }
    }
}

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct TelemetryRecord {
    pub ts_us: u64,
    pub kind: TelemetryKind,
    pub dsp_load_pct: u8,
    pub xrun_count: u32,
    pub temp_mc: u32,
    pub ram_used_mib: u16,
    pub active_voices: u8,
    pub code: u32,
    pub detail: [u8; 64],
    pub detail_len: u8,
}

impl Default for TelemetryRecord {
    fn default() -> Self {
        Self {
            ts_us: 0,
            kind: TelemetryKind::AudioTick,
            dsp_load_pct: 0,
            xrun_count: 0,
            temp_mc: 0,
            ram_used_mib: 0,
            active_voices: 0,
            code: 0,
            detail: [0; 64],
            detail_len: 0,
        }
    }
}

impl TelemetryRecord {
    /// Creates a record stamped with the current UNIX microsecond clock.
    pub fn now(kind: TelemetryKind) -> Self {
        Self {
            ts_us: current_unix_us(),
            kind,
            ..Self::default()
        }
    }

    /// Copies up to 64 UTF-8 bytes into the fixed inline `detail` buffer (zero heap alloc).
    pub fn with_detail(mut self, text: &str) -> Self {
        let bytes = text.as_bytes();
        let len = bytes.len().min(self.detail.len());
        self.detail[..len].copy_from_slice(&bytes[..len]);
        self.detail_len = len as u8;
        self
    }

    /// Returns the active detail slice clamped to `0..=64`.
    pub fn detail_bytes(&self) -> &[u8] {
        let len = usize::from(self.detail_len).min(self.detail.len());
        &self.detail[..len]
    }

    /// Serializes the record as a single newline-terminated JSONL line (no serde dependency).
    #[allow(clippy::wrong_self_convention)]
    pub fn to_json_line(&self) -> String {
        let detail_raw = String::from_utf8_lossy(self.detail_bytes());
        let mut detail_escaped = String::with_capacity(detail_raw.len() + 8);
        for ch in detail_raw.chars() {
            match ch {
                '"' => detail_escaped.push_str("\\\""),
                '\\' => detail_escaped.push_str("\\\\"),
                '\n' => detail_escaped.push_str("\\n"),
                '\r' => detail_escaped.push_str("\\r"),
                '\t' => detail_escaped.push_str("\\t"),
                c if (c as u32) < 0x20 => {
                    let _ = fmt::write(&mut detail_escaped, format_args!("\\u{:04x}", c as u32));
                }
                c => detail_escaped.push(c),
            }
        }

        format!(
            "{{\"ts_us\":{},\"kind\":\"{}\",\"dsp_load_pct\":{},\"xrun_count\":{},\"temp_mc\":{},\"ram_used_mib\":{},\"active_voices\":{},\"code\":{},\"detail\":\"{}\"}}\n",
            self.ts_us,
            self.kind,
            self.dsp_load_pct,
            self.xrun_count,
            self.temp_mc,
            self.ram_used_mib,
            self.active_voices,
            self.code,
            detail_escaped,
        )
    }
}

/// Cloneable RT-safe sender half of a [`TelemetryChannel`].
#[derive(Clone, Debug)]
pub struct TelemetrySender {
    tx: SyncSender<TelemetryRecord>,
    dropped_records: Arc<AtomicU64>,
}

impl TelemetrySender {
    /// Non-blocking push. Never allocates; increments `dropped_records` on overflow.
    #[inline]
    pub fn try_push(&self, record: TelemetryRecord) -> bool {
        match self.tx.try_send(record) {
            Ok(()) => true,
            Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => {
                self.dropped_records.fetch_add(1, Ordering::Relaxed);
                false
            }
        }
    }

    /// Total number of records dropped due to channel saturation or disconnect.
    #[allow(dead_code)]
    #[inline]
    pub fn dropped_records(&self) -> u64 {
        self.dropped_records.load(Ordering::Relaxed)
    }
}

/// Off-RT receiver half of a [`TelemetryChannel`].
pub struct TelemetryReceiver {
    rx: Receiver<TelemetryRecord>,
    dropped_records: Arc<AtomicU64>,
}

impl TelemetryReceiver {
    /// Non-blocking pop of one queued record.
    #[inline]
    pub fn try_pop(&self) -> Option<TelemetryRecord> {
        match self.rx.try_recv() {
            Ok(rec) => Some(rec),
            Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => None,
        }
    }

    /// Total number of records dropped by senders.
    #[inline]
    pub fn dropped_records(&self) -> u64 {
        self.dropped_records.load(Ordering::Relaxed)
    }
}

/// Preallocated bounded telemetry channel (`sync_channel(512)`) with atomic drop tracking.
pub struct TelemetryChannel {
    tx: SyncSender<TelemetryRecord>,
    rx: Receiver<TelemetryRecord>,
    dropped_records: Arc<AtomicU64>,
}

impl TelemetryChannel {
    /// Creates a bounded channel with the default [`TELEMETRY_CHANNEL_CAP`] (`512`) slots.
    pub fn new() -> Self {
        Self::with_capacity(TELEMETRY_CHANNEL_CAP)
    }

    /// Creates a bounded channel with `capacity` preallocated slots (clamped to `>= 1`).
    pub fn with_capacity(capacity: usize) -> Self {
        let cap = capacity.max(1);
        let (tx, rx) = mpsc::sync_channel(cap);
        Self {
            tx,
            rx,
            dropped_records: Arc::new(AtomicU64::new(0)),
        }
    }

    /// Returns a cloneable RT-safe sender handle.
    #[allow(dead_code)]
    pub fn sender(&self) -> TelemetrySender {
        TelemetrySender {
            tx: self.tx.clone(),
            dropped_records: Arc::clone(&self.dropped_records),
        }
    }

    /// Splits the channel into `(TelemetrySender, TelemetryReceiver)` halves.
    pub fn split(self) -> (TelemetrySender, TelemetryReceiver) {
        let sender = TelemetrySender {
            tx: self.tx,
            dropped_records: Arc::clone(&self.dropped_records),
        };
        let receiver = TelemetryReceiver {
            rx: self.rx,
            dropped_records: self.dropped_records,
        };
        (sender, receiver)
    }

    /// Non-blocking push. Never allocates; increments `dropped_records` on overflow.
    #[allow(dead_code)]
    #[inline]
    pub fn try_push(&self, record: TelemetryRecord) -> bool {
        match self.tx.try_send(record) {
            Ok(()) => true,
            Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => {
                self.dropped_records.fetch_add(1, Ordering::Relaxed);
                false
            }
        }
    }

    /// Non-blocking pop.
    #[allow(dead_code)]
    #[inline]
    pub fn try_pop(&self) -> Option<TelemetryRecord> {
        match self.rx.try_recv() {
            Ok(rec) => Some(rec),
            Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => None,
        }
    }

    /// Total number of records dropped on overflow.
    #[allow(dead_code)]
    #[inline]
    pub fn dropped_records(&self) -> u64 {
        self.dropped_records.load(Ordering::Relaxed)
    }
}

impl Default for TelemetryChannel {
    fn default() -> Self {
        Self::new()
    }
}

/// Validates a telemetry output directory against the `ZERO-FLASH` hardware invariant.
///
/// Refuses `/dev/mtd*`, `/dev/ubi*`, `/dev/mmcblk0*`, `/dev/subucom_spi0.0`,
/// `/dev/ttymxc1`, `/dev/watchdog`, `/dev/mem`, `/boot`, `/sys`, `/proc`, empty paths,
/// any `..` (`Component::ParentDir`) traversal, any symlink in the path, and any forbidden
/// target reached through canonicalization.
pub fn validate_telemetry_dir(path: &Path) -> Result<(), &'static str> {
    if path.as_os_str().is_empty() {
        return Err("telemetry directory path is empty");
    }

    // Lexically normalize `CurDir` (`.`) and repeated separators before any forbidden-prefix
    // or symlink check so `/dev/./mtd0` and `/dev//mtd0` cannot bypass ZERO-FLASH.
    let normalized = normalize_telemetry_path(path)?;
    let Some(normalized_raw) = normalized.to_str() else {
        return Err("telemetry directory path is not valid UTF-8");
    };
    validate_telemetry_raw_path(&normalized, normalized_raw)?;

    // Reject symlinks at the target or any existing ancestor component (including dangling
    // symlinks) so symlink traversal cannot escape into `/dev/mtd*`, `/boot`, `/sys`, etc.
    let mut prefix = PathBuf::new();
    for component in normalized.components() {
        prefix.push(component.as_os_str());
        if let Ok(meta) = fs::symlink_metadata(&prefix) {
            if meta.file_type().is_symlink() {
                return Err("telemetry directory path must not traverse symlinks");
            }
        }
    }

    // Canonicalize the target when it exists and re-validate the resolved path as well.
    if let Ok(canonical) = fs::canonicalize(&normalized) {
        let Some(canonical_raw) = canonical.to_str() else {
            return Err("telemetry directory canonical path is not valid UTF-8");
        };
        validate_telemetry_raw_path(&canonical, canonical_raw)?;
    }

    Ok(())
}

fn normalize_telemetry_path(path: &Path) -> Result<PathBuf, &'static str> {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                return Err("telemetry directory path must not contain '..' traversal");
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    if normalized.as_os_str().is_empty() {
        return Err("telemetry directory path is empty");
    }
    Ok(normalized)
}

fn validate_telemetry_raw_path(path: &Path, raw: &str) -> Result<(), &'static str> {
    const FORBIDDEN_RAW_PREFIXES: &[&str] = &[
        "/dev/mtd",
        "/dev/ubi",
        "/dev/mmcblk0",
        "/dev/subucom_spi0.0",
        "/dev/ttymxc1",
        "/dev/watchdog",
        "/dev/mem",
    ];
    for prefix in FORBIDDEN_RAW_PREFIXES {
        if raw.starts_with(prefix) {
            return Err("telemetry directory violates ZERO-FLASH / forbidden device prefix");
        }
    }

    const FORBIDDEN_DIRS: &[&str] = &["/boot", "/sys", "/proc"];
    for dir in FORBIDDEN_DIRS {
        if path.starts_with(dir) {
            return Err("telemetry directory violates ZERO-FLASH (/boot, /sys, /proc forbidden)");
        }
    }
    Ok(())
}

/// Live snapshot of [`TelemetryWriter`] health and counters.
#[allow(dead_code)]
#[derive(Clone, Eq, PartialEq, Debug, Default)]
pub struct TelemetryStatus {
    pub enabled: bool,
    pub usb_ready: bool,
    pub written_records: u64,
    pub dropped_records: u64,
    pub io_errors: u64,
    pub rotated_files: u32,
    pub active_path: String,
}

/// Off-RT rotating JSONL file writer and optional live SSH stdout streamer.
pub struct TelemetryWriter {
    rx: TelemetryReceiver,
    dir: Option<PathBuf>,
    max_file_bytes: u64,
    max_files: u32,
    stdout_stream: bool,
    file: Option<BufWriter<File>>,
    current_file_bytes: u64,
    current_file_index: u32,
    usb_ready: bool,
    written_records: u64,
    io_errors: u64,
    rotated_files: u32,
    active_path: String,
}

impl TelemetryWriter {
    /// Creates a new off-RT telemetry writer.
    ///
    /// - Returns `Err` if `dir` is `Some(path)` and fails [`validate_telemetry_dir`] (`ZERO-FLASH`).
    /// - If `dir` is valid but unmounted or read-only, succeeds in fail-closed mode
    ///   (`usb_ready = false`, `io_errors = 1`, zero panics).
    pub fn new(
        rx: TelemetryReceiver,
        dir: Option<PathBuf>,
        max_file_bytes: u64,
        max_files: u32,
        stdout_stream: bool,
    ) -> Result<Self, &'static str> {
        let max_file_bytes = max_file_bytes.max(128);
        let max_files = max_files.max(1);

        if let Some(ref path) = dir {
            validate_telemetry_dir(path)?;
        }

        let mut writer = Self {
            rx,
            dir,
            max_file_bytes,
            max_files,
            stdout_stream,
            file: None,
            current_file_bytes: 0,
            current_file_index: 0,
            usb_ready: false,
            written_records: 0,
            io_errors: 0,
            rotated_files: 0,
            active_path: String::new(),
        };

        if writer.dir.is_some() && writer.open_index(0).is_err() {
            writer.usb_ready = false;
            writer.io_errors = writer.io_errors.saturating_add(1);
        }

        Ok(writer)
    }

    fn open_index(&mut self, index: u32) -> io::Result<()> {
        let Some(ref dir) = self.dir else {
            return Ok(());
        };
        fs::create_dir_all(dir)?;
        let path = dir.join(format!("sp16live-{index}.jsonl"));
        if let Ok(meta) = fs::symlink_metadata(&path) {
            if meta.file_type().is_symlink() {
                return Err(io::Error::new(
                    ErrorKind::PermissionDenied,
                    "telemetry log file must not be a symlink",
                ));
            }
        }
        let mut opts = OpenOptions::new();
        opts.create(true).write(true).truncate(true);
        #[cfg(unix)]
        opts.custom_flags(O_NOFOLLOW_FLAG);
        let file = opts.open(&path)?;
        self.file = Some(BufWriter::new(file));
        self.current_file_index = index;
        self.current_file_bytes = 0;
        self.usb_ready = true;
        self.active_path = path.to_string_lossy().into_owned();
        Ok(())
    }

    fn rotate_file(&mut self) -> io::Result<()> {
        if let Some(ref mut f) = self.file {
            let _ = f.flush();
        }
        self.file = None;
        let next_index = (self.current_file_index + 1) % self.max_files;
        self.open_index(next_index)?;
        self.rotated_files = self.rotated_files.saturating_add(1);
        Ok(())
    }

    fn write_record(&mut self, record: &TelemetryRecord) -> bool {
        let line = record.to_json_line();
        let bytes = line.as_bytes();
        let byte_len = bytes.len() as u64;
        let mut wrote_any = false;

        if self.dir.is_some() {
            if self.file.is_none() && self.open_index(self.current_file_index).is_err() {
                self.usb_ready = false;
                self.io_errors = self.io_errors.saturating_add(1);
            }

            if self.file.is_some()
                && self.current_file_bytes > 0
                && self.current_file_bytes.saturating_add(byte_len) > self.max_file_bytes
                && self.rotate_file().is_err()
            {
                self.usb_ready = false;
                self.io_errors = self.io_errors.saturating_add(1);
            }

            if let Some(ref mut f) = self.file {
                match f.write_all(bytes).and_then(|()| f.flush()) {
                    Ok(()) => {
                        self.current_file_bytes = self.current_file_bytes.saturating_add(byte_len);
                        self.usb_ready = true;
                        wrote_any = true;
                    }
                    Err(_) => {
                        self.file = None;
                        self.usb_ready = false;
                        self.io_errors = self.io_errors.saturating_add(1);
                    }
                }
            }
        }

        if self.stdout_stream {
            let stdout = io::stdout();
            let mut lock = stdout.lock();
            match lock.write_all(bytes).and_then(|()| lock.flush()) {
                Ok(()) => {
                    wrote_any = true;
                }
                Err(_) => {
                    self.io_errors = self.io_errors.saturating_add(1);
                }
            }
        }

        wrote_any
    }

    /// Drains all currently queued records off-RT. Returns the number of records written.
    pub fn drain(&mut self) -> u64 {
        let mut written_now: u64 = 0;
        while let Some(record) = self.rx.try_pop() {
            if self.write_record(&record) {
                self.written_records = self.written_records.saturating_add(1);
                written_now = written_now.saturating_add(1);
            }
        }
        written_now
    }

    /// Returns a snapshot of current telemetry writer status and counters.
    #[allow(dead_code)]
    pub fn status(&self) -> TelemetryStatus {
        TelemetryStatus {
            enabled: self.dir.is_some() || self.stdout_stream,
            usb_ready: self.usb_ready,
            written_records: self.written_records,
            dropped_records: self.rx.dropped_records(),
            io_errors: self.io_errors,
            rotated_files: self.rotated_files,
            active_path: self.active_path.clone(),
        }
    }

    /// Atomically writes a crash dump (`crash-<ts>.log`) into `dir` using a temp file + rename.
    ///
    /// Refuses `ZERO-FLASH` paths with `ErrorKind::PermissionDenied`.
    #[allow(dead_code)]
    pub fn write_crash_dump(dir: &Path, reason: &str, snapshot: &str) -> io::Result<PathBuf> {
        if let Err(msg) = validate_telemetry_dir(dir) {
            return Err(io::Error::new(ErrorKind::PermissionDenied, msg));
        }

        fs::create_dir_all(dir)?;
        let ts = current_unix_us();
        let final_path = dir.join(format!("crash-{ts}.log"));
        let tmp_path = dir.join(format!("crash-{ts}.tmp"));

        if let Ok(meta) = fs::symlink_metadata(&final_path) {
            if meta.file_type().is_symlink() {
                return Err(io::Error::new(
                    ErrorKind::PermissionDenied,
                    "crash dump target must not be a symlink",
                ));
            }
        }
        if let Ok(meta) = fs::symlink_metadata(&tmp_path) {
            if meta.file_type().is_symlink() {
                return Err(io::Error::new(
                    ErrorKind::PermissionDenied,
                    "crash dump temp file must not be a symlink",
                ));
            }
            if meta.file_type().is_file() {
                let _ = fs::remove_file(&tmp_path);
            }
        }

        {
            let mut opts = OpenOptions::new();
            opts.create_new(true).write(true);
            #[cfg(unix)]
            opts.custom_flags(O_NOFOLLOW_FLAG);
            let mut tmp_file = opts.open(&tmp_path)?;
            writeln!(tmp_file, "ts_us: {ts}")?;
            writeln!(tmp_file, "reason: {reason}")?;
            writeln!(tmp_file, "snapshot: {snapshot}")?;
            tmp_file.flush()?;
            tmp_file.sync_all()?;
        }

        fs::rename(&tmp_path, &final_path).inspect_err(|_| {
            let _ = fs::remove_file(&tmp_path);
        })?;
        Ok(final_path)
    }
}

#[allow(dead_code)]
#[derive(Copy, Clone, PartialEq, Debug, Default)]
pub struct TelemetrySnapshot {
    pub cpu_core_pct: [u8; 4],
    pub cpu_pct: u8,
    pub dsp_load_pct: u8,
    pub xruns: u64,
    pub periods: u64,
    pub period_frames: u32,
    pub rss_kb: u64,
    pub temp_c: f32,
    pub scene: u8,
    pub pattern: u8,
    pub audio_dropped: u64,
    pub midi_dropped: u64,
    pub panel_dropped: u64,
    pub sample_pool_bytes: u64,
    pub voice_dropped_events: u64,
}

#[allow(dead_code)]
impl TelemetrySnapshot {
    pub fn to_json(self) -> String {
        let temp = if self.temp_c.is_finite() {
            format!("{:.1}", self.temp_c)
        } else {
            "null".to_string()
        };
        format!(
            "{{\"cpu_core_pct\":[{},{},{},{}],\"cpu_pct\":{},\"dsp_load_pct\":{},\"xruns\":{},\"periods\":{},\"period_frames\":{},\"rss_kb\":{},\"temp_c\":{},\"scene\":{},\"pattern\":{},\"audio_dropped\":{},\"midi_dropped\":{},\"panel_dropped\":{},\"sample_pool_bytes\":{},\"voice_dropped_events\":{}}}",
            self.cpu_core_pct[0],
            self.cpu_core_pct[1],
            self.cpu_core_pct[2],
            self.cpu_core_pct[3],
            self.cpu_pct,
            self.dsp_load_pct,
            self.xruns,
            self.periods,
            self.period_frames,
            self.rss_kb,
            temp,
            self.scene,
            self.pattern,
            self.audio_dropped,
            self.midi_dropped,
            self.panel_dropped,
            self.sample_pool_bytes,
            self.voice_dropped_events,
        )
    }

    pub fn write_snapshot_atomic(&self, path: &Path) -> io::Result<()> {
        validate_snapshot_path(path)?;
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let tmp = path.with_extension("tmp");
        if let Ok(meta) = fs::symlink_metadata(path) {
            if meta.file_type().is_symlink() {
                return Err(io::Error::new(
                    ErrorKind::PermissionDenied,
                    "telemetry snapshot target must not be a symlink",
                ));
            }
        }
        if let Ok(meta) = fs::symlink_metadata(&tmp) {
            if meta.file_type().is_symlink() {
                return Err(io::Error::new(
                    ErrorKind::PermissionDenied,
                    "telemetry snapshot temp file must not be a symlink",
                ));
            }
            if meta.file_type().is_file() {
                let _ = fs::remove_file(&tmp);
            }
        }
        {
            let mut opts = OpenOptions::new();
            opts.create_new(true).write(true);
            #[cfg(unix)]
            opts.custom_flags(O_NOFOLLOW_FLAG);
            let mut f = opts.open(&tmp)?;
            f.write_all(self.to_json().as_bytes())?;
            f.sync_all()?;
        }
        fs::rename(&tmp, path).inspect_err(|_| {
            let _ = fs::remove_file(&tmp);
        })?;
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                if let Ok(dir) = File::open(parent) {
                    let _ = dir.sync_all();
                }
            }
        }
        Ok(())
    }

    #[allow(dead_code)]
    pub fn copy_snapshot_to_stick(src: &Path, stick_dir: &Path) -> io::Result<PathBuf> {
        copy_snapshot_to_stick_impl(src, stick_dir)
    }
}

pub fn copy_snapshot_to_stick(src: &Path, stick_dir: &Path) -> io::Result<PathBuf> {
    copy_snapshot_to_stick_impl(src, stick_dir)
}

#[allow(dead_code)]
fn copy_snapshot_to_stick_impl(src: &Path, stick_dir: &Path) -> io::Result<PathBuf> {
    validate_telemetry_dir(stick_dir)
        .map_err(|m| io::Error::new(io::ErrorKind::PermissionDenied, m))?;
    fs::create_dir_all(stick_dir)?;
    let dst = stick_dir.join("telemetry.json");
    let bytes = fs::read(src)?;
    let tmp = dst.with_extension("tmp");
    if let Ok(meta) = fs::symlink_metadata(&dst) {
        if meta.file_type().is_symlink() {
            return Err(io::Error::new(
                ErrorKind::PermissionDenied,
                "telemetry stick target must not be a symlink",
            ));
        }
    }
    if let Ok(meta) = fs::symlink_metadata(&tmp) {
        if meta.file_type().is_symlink() {
            return Err(io::Error::new(
                ErrorKind::PermissionDenied,
                "telemetry stick temp file must not be a symlink",
            ));
        }
        if meta.file_type().is_file() {
            let _ = fs::remove_file(&tmp);
        }
    }
    {
        let mut opts = OpenOptions::new();
        opts.create_new(true).write(true);
        #[cfg(unix)]
        opts.custom_flags(O_NOFOLLOW_FLAG);
        let mut f = opts.open(&tmp)?;
        f.write_all(&bytes)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, &dst).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })?;
    if let Ok(dir) = File::open(stick_dir) {
        let _ = dir.sync_all();
    }
    Ok(dst)
}

#[derive(Clone, Debug, PartialEq)]
pub struct AppStatusSnapshot {
    pub app: String,
    pub version: String,
    pub unit: String,
    pub screen: String,
    pub render_backend: String,
    pub audio_rate: u32,
    pub audio_period: u32,
    pub xruns: u64,
    pub ssi_faults: u64,
    pub rt_p99_us: u64,
    pub rt_max_us: u64,
    pub rss_mib: u64,
    pub budget_mib: u64,
    pub soc_temp_c: f64,
    pub uptime_s: u64,
    pub panel_crc_errors: u64,
    pub thermal_status: String,
    pub eth0_carrier: bool,
}

impl AppStatusSnapshot {
    pub fn to_json(&self) -> String {
        fn esc(s: &str) -> String {
            let mut out = String::with_capacity(s.len());
            for ch in s.chars() {
                match ch {
                    '"' => out.push_str("\\\""),
                    '\\' => out.push_str("\\\\"),
                    '\n' => out.push_str("\\n"),
                    '\r' => out.push_str("\\r"),
                    '\t' => out.push_str("\\t"),
                    c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
                    c => out.push(c),
                }
            }
            out
        }
        let temp = if self.soc_temp_c.is_finite() {
            format!("{:.1}", self.soc_temp_c)
        } else {
            "null".to_string()
        };
        format!(
            "{{\"app\":\"{}\",\"version\":\"{}\",\"unit\":\"{}\",\"screen\":\"{}\",\"render_backend\":\"{}\",\"audio_rate\":{},\"audio_period\":{},\"xruns\":{},\"ssi_faults\":{},\"rt_p99_us\":{},\"rt_max_us\":{},\"rss_mib\":{},\"budget_mib\":{},\"soc_temp_c\":{},\"uptime_s\":{},\"panel_crc_errors\":{},\"thermal_status\":\"{}\",\"eth0_carrier\":{}}}",
            esc(&self.app),
            esc(&self.version),
            esc(&self.unit),
            esc(&self.screen),
            esc(&self.render_backend),
            self.audio_rate,
            self.audio_period,
            self.xruns,
            self.ssi_faults,
            self.rt_p99_us,
            self.rt_max_us,
            self.rss_mib,
            self.budget_mib,
            temp,
            self.uptime_s,
            self.panel_crc_errors,
            esc(&self.thermal_status),
            self.eth0_carrier,
        )
    }
}

pub fn write_app_status_json(path: &Path, snap: &AppStatusSnapshot) -> io::Result<()> {
    let json = snap.to_json();
    if json.len() > 65536 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "status json too large",
        ));
    }
    validate_snapshot_path(path)?;
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let mut tmp_os = path.as_os_str().to_owned();
    tmp_os.push(".tmp");
    let tmp = std::path::PathBuf::from(tmp_os);
    if let Ok(meta) = fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() {
            return Err(io::Error::new(
                ErrorKind::PermissionDenied,
                "status json target must not be a symlink",
            ));
        }
    }
    if let Ok(meta) = fs::symlink_metadata(&tmp) {
        if meta.file_type().is_symlink() {
            return Err(io::Error::new(
                ErrorKind::PermissionDenied,
                "status json temp file must not be a symlink",
            ));
        }
        if meta.file_type().is_file() {
            let _ = fs::remove_file(&tmp);
        }
    }
    {
        let mut opts = OpenOptions::new();
        opts.create_new(true).write(true);
        #[cfg(unix)]
        opts.custom_flags(O_NOFOLLOW_FLAG);
        let mut f = opts.open(&tmp)?;
        f.write_all(json.as_bytes())?;
        f.sync_all()?;
    }
    fs::rename(&tmp, path).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })?;
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            if let Ok(dir) = File::open(parent) {
                let _ = dir.sync_all();
            }
        }
    }
    Ok(())
}

#[allow(dead_code)]
pub fn read_proc_rss_kb() -> u64 {
    read_proc_rss_kb_impl()
}

#[allow(dead_code)]
impl TelemetrySnapshot {
    pub fn read_proc_rss_kb() -> u64 {
        read_proc_rss_kb_impl()
    }
}

#[allow(dead_code)]
fn read_proc_rss_kb_impl() -> u64 {
    let Ok(content) = fs::read_to_string("/proc/self/statm") else {
        return 0;
    };
    let mut parts = content.split_whitespace();
    let _size = parts.next();
    let rss_pages: u64 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    rss_pages.saturating_mul(4096) / 1024
}

#[allow(dead_code)]
fn validate_snapshot_path(path: &Path) -> io::Result<()> {
    if path.as_os_str().is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "empty path"));
    }
    for comp in path.components() {
        if matches!(comp, Component::ParentDir) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "path traversal",
            ));
        }
    }
    let raw = path.to_string_lossy();
    if sp16_hal_sys::is_forbidden_device_path(&raw) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "forbidden path",
        ));
    }
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            let praw = parent.to_string_lossy();
            if sp16_hal_sys::is_forbidden_device_path(&praw) {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "forbidden path",
                ));
            }
        }
    }
    Ok(())
}

fn current_unix_us() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_micros().min(u128::from(u64::MAX)) as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::AtomicU64;

    static TEST_SEQ: AtomicU64 = AtomicU64::new(1);

    fn unique_temp_dir(tag: &str) -> PathBuf {
        let pid = std::process::id();
        let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!("sp16live_telemetry_{tag}_{pid}_{seq}"))
    }

    #[test]
    fn bounded_channel_push_pop_and_overflow_drop_counting() {
        let ch = TelemetryChannel::with_capacity(8);
        for i in 0..8u64 {
            let rec = TelemetryRecord {
                ts_us: i,
                kind: TelemetryKind::AudioTick,
                dsp_load_pct: (i * 10) as u8,
                ..TelemetryRecord::default()
            };
            assert!(ch.try_push(rec), "push {i} within capacity must succeed");
        }
        assert_eq!(ch.dropped_records(), 0);

        for i in 8..13u64 {
            let rec = TelemetryRecord {
                ts_us: i,
                kind: TelemetryKind::Xrun,
                ..TelemetryRecord::default()
            };
            assert!(!ch.try_push(rec), "push {i} beyond capacity must drop");
        }
        assert_eq!(ch.dropped_records(), 5);

        for expected in 0..8u64 {
            let popped = ch.try_pop();
            assert!(popped.is_some());
            if let Some(rec) = popped {
                assert_eq!(rec.ts_us, expected);
                assert_eq!(rec.kind, TelemetryKind::AudioTick);
            }
        }
        assert!(ch.try_pop().is_none());
    }

    #[test]
    fn telemetry_record_jsonl_format_and_escaping() {
        let rec = TelemetryRecord {
            ts_us: 1_234_567,
            kind: TelemetryKind::Xrun,
            dsp_load_pct: 42,
            xrun_count: 5,
            temp_mc: 45_200,
            ram_used_mib: 128,
            active_voices: 8,
            code: 0x1A2B,
            detail: [0; 64],
            detail_len: 0,
        }
        .with_detail("alsa \"ak4458\"\nrecover");

        let line = rec.to_json_line();
        assert!(line.ends_with('\n'), "JSONL line must end with newline");
        assert_eq!(
            line.matches('\n').count(),
            1,
            "JSONL must be single-line terminated"
        );
        assert!(line.contains("\"ts_us\":1234567"));
        assert!(line.contains("\"kind\":\"Xrun\""));
        assert!(line.contains("\"dsp_load_pct\":42"));
        assert!(line.contains("\"xrun_count\":5"));
        assert!(line.contains("\"temp_mc\":45200"));
        assert!(line.contains("\"ram_used_mib\":128"));
        assert!(line.contains("\"active_voices\":8"));
        assert!(line.contains("\"code\":6699"));
        assert!(line.contains("\"detail\":\"alsa \\\"ak4458\\\"\\nrecover\""));
    }

    #[test]
    fn telemetry_writer_rotates_and_caps_max_files() {
        let dir = unique_temp_dir("rotate");
        let (tx, rx) = TelemetryChannel::with_capacity(64).split();
        let writer_res = TelemetryWriter::new(rx, Some(dir.clone()), 180, 3, false);
        assert!(writer_res.is_ok());
        if let Ok(mut writer) = writer_res {
            for i in 0..20u64 {
                let rec = TelemetryRecord {
                    ts_us: 1000 + i,
                    kind: TelemetryKind::ThermalRam,
                    dsp_load_pct: 25,
                    temp_mc: 48_000,
                    ram_used_mib: 210,
                    ..TelemetryRecord::default()
                }
                .with_detail("tick");
                assert!(tx.try_push(rec));
            }

            let written = writer.drain();
            assert_eq!(written, 20);

            let st = writer.status();
            assert!(st.enabled);
            assert!(st.usb_ready);
            assert_eq!(st.written_records, 20);
            assert_eq!(st.io_errors, 0);
            assert!(
                st.rotated_files >= 3,
                "expected multiple rotations, got {}",
                st.rotated_files
            );

            let read_dir_res = fs::read_dir(&dir);
            assert!(read_dir_res.is_ok());
            if let Ok(entries) = read_dir_res {
                let files: Vec<_> = entries.filter_map(Result::ok).collect();
                assert!(
                    files.len() <= 3,
                    "file count {} must not exceed max_files=3",
                    files.len()
                );
            }
            assert!(dir.join("sp16live-0.jsonl").exists());
            assert!(dir.join("sp16live-1.jsonl").exists());
            assert!(dir.join("sp16live-2.jsonl").exists());
            assert!(!dir.join("sp16live-3.jsonl").exists());
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn zero_flash_path_rejection() {
        let mtd_base = concat!("/dev/", "mtd");
        let mtd0 = concat!("/dev/", "mtd0");
        let mtdblock0 = concat!("/dev/", "mtdblock0");
        let mtd_dot = concat!("/dev/./", "mtd0");
        let mtd_double_slash = concat!("/dev//", "mtd0");
        let ubi0 = concat!("/dev/", "ubi0");
        let mmcblk0 = concat!("/dev/", "mmcblk0");
        let mmcblk0p1 = concat!("/dev/", "mmcblk0p1");
        let boot = "/boot";
        let boot_logs = "/boot/logs";
        let boot_dot = "/boot/./logs";
        let sys_backlight = "/sys/class/backlight";
        let sys_double = "//sys//class/backlight";
        let proc_sys = "/proc/sys";
        for forbidden in [
            mtd_base,
            mtd0,
            mtdblock0,
            mtd_dot,
            mtd_double_slash,
            ubi0,
            mmcblk0,
            mmcblk0p1,
            boot,
            boot_logs,
            boot_dot,
            sys_backlight,
            sys_double,
            proc_sys,
            "",
        ] {
            assert!(
                validate_telemetry_dir(Path::new(forbidden)).is_err(),
                "forbidden path '{forbidden}' must be rejected"
            );
            let (_, rx) = TelemetryChannel::with_capacity(4).split();
            assert!(
                TelemetryWriter::new(rx, Some(PathBuf::from(forbidden)), 1024, 2, false).is_err(),
                "TelemetryWriter::new must reject '{forbidden}'"
            );
        }

        assert!(validate_telemetry_dir(Path::new("/tmp/sp16live-logs")).is_ok());
        assert!(validate_telemetry_dir(Path::new("/mnt/usb/sp16live/logs")).is_ok());
    }

    #[test]
    fn traversal_and_symlink_paths_are_rejected() {
        // Relative and absolute ParentDir traversal must never bypass ZERO-FLASH.
        let traversal_mtd_rel = concat!("../../dev/", "mtd0");
        let traversal_mtd_abs = concat!("/tmp/../dev/", "mtd0");
        for bad in [
            "..",
            traversal_mtd_rel,
            traversal_mtd_abs,
            "/tmp/logs/../../boot",
            "logs/../sys/class/backlight",
        ] {
            assert!(
                validate_telemetry_dir(Path::new(bad)).is_err(),
                "traversal path '{bad}' must be rejected"
            );
        }

        // Symlink target (dangling or live) and symlinked parent must be rejected.
        let base = unique_temp_dir("symlink");
        assert!(fs::create_dir_all(&base).is_ok());
        let evil_link = base.join("evil-device");
        let evil_dir_link = base.join("evil-dir");
        std::os::unix::fs::symlink(concat!("/dev/", "mtd0"), &evil_link).ok();
        std::os::unix::fs::symlink("/dev", &evil_dir_link).ok();
        assert!(validate_telemetry_dir(&evil_link).is_err());
        assert!(validate_telemetry_dir(&evil_dir_link.join("mtd0")).is_err());

        // A regular directory under a non-symlink temp root remains accepted.
        let ok_dir = base.join("logs");
        assert!(validate_telemetry_dir(&ok_dir).is_ok());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn read_only_dir_fails_closed_without_panic() {
        let dir = unique_temp_dir("readonly");
        assert!(fs::create_dir_all(&dir).is_ok());
        assert!(fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).is_ok());

        let (tx, rx) = TelemetryChannel::with_capacity(8).split();
        let writer_res = TelemetryWriter::new(rx, Some(dir.clone()), 1024, 2, false);
        assert!(writer_res.is_ok());
        if let Ok(mut writer) = writer_res {
            let initial = writer.status();
            assert!(!initial.usb_ready);
            assert!(initial.io_errors >= 1);

            assert!(tx.try_push(TelemetryRecord::now(TelemetryKind::Boot).with_detail("ro-test")));
            let written = writer.drain();
            assert_eq!(written, 0);

            let after = writer.status();
            assert!(!after.usb_ready);
            assert!(after.io_errors >= 2);
        }

        let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o755));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn crash_dump_writes_atomically_and_rejects_zero_flash() {
        assert!(TelemetryWriter::write_crash_dump(
            Path::new(concat!("/dev/", "mtd0")),
            "fault",
            "snap"
        )
        .is_err());

        let dir = unique_temp_dir("crash");
        let dump_res = TelemetryWriter::write_crash_dump(&dir, "SIGABRT", "dsp=44% ram=210MiB");
        assert!(dump_res.is_ok());
        if let Ok(path) = dump_res {
            assert!(path.exists());
            let name_opt = path.file_name().and_then(|n| n.to_str());
            assert!(name_opt.is_some());
            if let Some(name) = name_opt {
                assert!(name.starts_with("crash-"));
                assert!(name.ends_with(".log"));
            }

            let content_res = fs::read_to_string(&path);
            assert!(content_res.is_ok());
            if let Ok(content) = content_res {
                assert!(content.contains("reason: SIGABRT"));
                assert!(content.contains("snapshot: dsp=44% ram=210MiB"));
            }

            let read_dir_res = fs::read_dir(&dir);
            assert!(read_dir_res.is_ok());
            if let Ok(entries) = read_dir_res {
                let tmp_leftovers = entries
                    .filter_map(Result::ok)
                    .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("tmp"))
                    .count();
                assert_eq!(tmp_leftovers, 0);
            }
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn telemetry_kind_display_covers_all_variants() {
        assert_eq!(TelemetryKind::AudioTick.to_string(), "AudioTick");
        assert_eq!(TelemetryKind::Xrun.to_string(), "Xrun");
        assert_eq!(TelemetryKind::MidiEvent.to_string(), "MidiEvent");
        assert_eq!(TelemetryKind::PanelEvent.to_string(), "PanelEvent");
        assert_eq!(TelemetryKind::ThermalRam.to_string(), "ThermalRam");
        assert_eq!(TelemetryKind::Boot.to_string(), "Boot");
        assert_eq!(TelemetryKind::Crash.to_string(), "Crash");
        assert_eq!(TelemetryKind::HilProbe.to_string(), "HilProbe");
    }

    #[test]
    fn s01_15_dot_and_double_slash_paths_normalize_before_zero_flash_check() {
        let dot_mtd = concat!("/dev/./", "mtd0");
        let slash_mtd = concat!("//dev//", "mtd0");
        let nested_dot_mtd = concat!("/dev/./sub/../", "mtd0");
        let dot_boot = "/boot/./logs";
        let slash_proc = "//proc//sys";
        for bad in [dot_mtd, slash_mtd, nested_dot_mtd, dot_boot, slash_proc] {
            assert!(
                validate_telemetry_dir(Path::new(bad)).is_err(),
                "normalized traversal path '{bad}' must still be rejected"
            );
        }
        assert!(validate_telemetry_dir(Path::new("/tmp/./sp16live/logs")).is_ok());
        assert!(validate_telemetry_dir(Path::new("/tmp//sp16live//logs")).is_ok());
    }

    #[test]
    fn s01_09_telemetry_record_preserves_over_temperature_millicelsius_u32() {
        let mut rec = TelemetryRecord::now(TelemetryKind::ThermalRam);
        rec.temp_mc = 86_500;
        assert!(rec.to_json_line().contains("\"temp_mc\":86500"));
        assert!(rec.temp_mc > u32::from(u16::MAX));
    }

    #[test]
    fn telemetry_snapshot_json_and_atomic_write() {
        let snap = TelemetrySnapshot {
            cpu_core_pct: [1, 2, 3, 4],
            cpu_pct: 5,
            dsp_load_pct: 6,
            xruns: 7,
            periods: 8,
            period_frames: 9,
            rss_kb: 10,
            temp_c: 36.5,
            scene: 2,
            pattern: 3,
            audio_dropped: 11,
            midi_dropped: 12,
            panel_dropped: 13,
            sample_pool_bytes: 14,
            voice_dropped_events: 15,
        };
        let json = snap.to_json();
        assert!(json.contains("\"cpu_core_pct\":[1,2,3,4]"));
        assert!(json.contains("\"voice_dropped_events\":15"));

        let dir = unique_temp_dir("snap");
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("telemetry.json");
        assert!(snap.write_snapshot_atomic(&path).is_ok());
        assert!(path.exists());
        let content = fs::read_to_string(&path).unwrap_or_default();
        assert_eq!(content, json);

        // ZERO-FLASH rejection
        let bad = Path::new(concat!("/dev/", "mtd0"));
        assert!(snap.write_snapshot_atomic(bad).is_err());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn telemetry_snapshot_copy_to_stick_and_rss() {
        let dir = unique_temp_dir("stick");
        let _ = fs::create_dir_all(&dir);
        let src = dir.join("src.json");
        let _ = fs::write(&src, "{\"ok\":true}");
        let stick = dir.join("stick");
        let _ = fs::create_dir_all(&stick);
        let dst_res = TelemetrySnapshot::copy_snapshot_to_stick(&src, &stick);
        assert!(dst_res.is_ok());
        if let Ok(dst) = dst_res {
            assert!(dst.exists());
            assert_eq!(
                dst.file_name().and_then(|n| n.to_str()),
                Some("telemetry.json")
            );
        }

        // forbidden stick dir rejected
        let bad_stick = Path::new(concat!("/dev/", "mtd0"));
        assert!(TelemetrySnapshot::copy_snapshot_to_stick(&src, bad_stick).is_err());

        let _ = read_proc_rss_kb();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rt01_and_c1_d03_symlink_and_stale_tmp_rejection() {
        let base = unique_temp_dir("rt01_c1_d03");
        assert!(fs::create_dir_all(&base).is_ok());

        let victim = base.join("victim.txt");
        assert!(fs::write(&victim, "untouched-victim").is_ok());

        // 1. open_index (via TelemetryWriter::new / drain): symlink sp16live-0.jsonl -> victim
        let open_dir = base.join("open_idx");
        assert!(fs::create_dir_all(&open_dir).is_ok());
        assert!(std::os::unix::fs::symlink(&victim, open_dir.join("sp16live-0.jsonl")).is_ok());

        let (tx, rx) = TelemetryChannel::with_capacity(8).split();
        let writer_res = TelemetryWriter::new(rx, Some(open_dir.clone()), 1024, 2, false);
        assert!(writer_res.is_ok());
        if let Ok(mut writer) = writer_res {
            let st_init = writer.status();
            assert!(!st_init.usb_ready);
            assert!(st_init.io_errors >= 1);

            assert!(tx.try_push(TelemetryRecord::now(TelemetryKind::Boot).with_detail("sym-test")));
            assert_eq!(writer.drain(), 0);
            let st_after = writer.status();
            assert!(!st_after.usb_ready);
            assert!(st_after.io_errors >= 2);
        }
        assert_eq!(
            fs::read_to_string(&victim).ok().as_deref(),
            Some("untouched-victim")
        );

        // 2. write_crash_dump: forbidden dir, symlink dir, and happy path
        let mtd0 = Path::new(concat!("/dev/", "mtd0"));
        let crash_forbidden = TelemetryWriter::write_crash_dump(mtd0, "fault", "snap");
        assert!(crash_forbidden
            .as_ref()
            .is_err_and(|e| e.kind() == ErrorKind::PermissionDenied));

        let real_crash_dir = base.join("crash_real");
        assert!(fs::create_dir_all(&real_crash_dir).is_ok());
        let sym_crash_dir = base.join("crash_sym");
        assert!(std::os::unix::fs::symlink(&real_crash_dir, &sym_crash_dir).is_ok());
        let crash_sym = TelemetryWriter::write_crash_dump(&sym_crash_dir, "fault", "snap");
        assert!(crash_sym
            .as_ref()
            .is_err_and(|e| e.kind() == ErrorKind::PermissionDenied));

        let crash_ok = TelemetryWriter::write_crash_dump(&real_crash_dir, "OOM", "rss=832MiB");
        assert!(crash_ok.is_ok());
        if let Ok(crash_path) = crash_ok {
            assert!(crash_path.exists());
            let fname = crash_path.file_name().and_then(|n| n.to_str());
            assert!(fname.is_some_and(|n| n.starts_with("crash-") && n.ends_with(".log")));
            let body = fs::read_to_string(&crash_path).unwrap_or_default();
            assert!(body.contains("reason: OOM"));
            assert!(body.contains("snapshot: rss=832MiB"));
        }

        // 3. write_snapshot_atomic: symlink target, symlink .tmp, stale regular .tmp
        let snap = TelemetrySnapshot {
            cpu_core_pct: [10, 20, 30, 40],
            cpu_pct: 25,
            dsp_load_pct: 33,
            xruns: 1,
            periods: 42,
            period_frames: 64,
            rss_kb: 1024,
            temp_c: 42.5,
            scene: 1,
            pattern: 2,
            audio_dropped: 0,
            midi_dropped: 0,
            panel_dropped: 0,
            sample_pool_bytes: 4096,
            voice_dropped_events: 0,
        };
        let snap_dir = base.join("snap_atomic");
        assert!(fs::create_dir_all(&snap_dir).is_ok());

        let sym_snap_path = snap_dir.join("sym_target.json");
        assert!(std::os::unix::fs::symlink(&victim, &sym_snap_path).is_ok());
        assert!(snap
            .write_snapshot_atomic(&sym_snap_path)
            .as_ref()
            .is_err_and(|e| e.kind() == ErrorKind::PermissionDenied));
        assert_eq!(
            fs::read_to_string(&victim).ok().as_deref(),
            Some("untouched-victim")
        );

        let sym_tmp_target = snap_dir.join("sym_tmp.json");
        let sym_tmp_path = sym_tmp_target.with_extension("tmp");
        assert!(std::os::unix::fs::symlink(&victim, &sym_tmp_path).is_ok());
        assert!(snap
            .write_snapshot_atomic(&sym_tmp_target)
            .as_ref()
            .is_err_and(|e| e.kind() == ErrorKind::PermissionDenied));
        assert_eq!(
            fs::read_to_string(&victim).ok().as_deref(),
            Some("untouched-victim")
        );

        let stale_snap_target = snap_dir.join("stale_ok.json");
        let stale_snap_tmp = stale_snap_target.with_extension("tmp");
        assert!(fs::write(&stale_snap_tmp, "stale-tmp-data").is_ok());
        assert!(snap.write_snapshot_atomic(&stale_snap_target).is_ok());
        assert!(!stale_snap_tmp.exists());
        assert_eq!(
            fs::read_to_string(&stale_snap_target).ok().as_deref(),
            Some(snap.to_json().as_str())
        );

        // 4. write_app_status_json: forbidden path, symlink path, symlink .tmp, stale regular .tmp
        let app_snap = AppStatusSnapshot {
            app: "sp16live".to_owned(),
            version: "3.0.0".to_owned(),
            unit: "sp16-unit-a".to_owned(),
            screen: "HOME".to_owned(),
            render_backend: "gles2".to_owned(),
            audio_rate: 44_100,
            audio_period: 64,
            xruns: 0,
            ssi_faults: 0,
            rt_p99_us: 320,
            rt_max_us: 510,
            rss_mib: 140,
            budget_mib: 832,
            soc_temp_c: 47.2,
            uptime_s: 1234,
            panel_crc_errors: 0,
            thermal_status: "OK".to_owned(),
            eth0_carrier: true,
        };
        assert!(write_app_status_json(mtd0, &app_snap)
            .as_ref()
            .is_err_and(|e| e.kind() == ErrorKind::PermissionDenied));

        let status_dir = base.join("app_status");
        assert!(fs::create_dir_all(&status_dir).is_ok());

        let sym_status_path = status_dir.join("status_sym.json");
        assert!(std::os::unix::fs::symlink(&victim, &sym_status_path).is_ok());
        assert!(write_app_status_json(&sym_status_path, &app_snap)
            .as_ref()
            .is_err_and(|e| e.kind() == ErrorKind::PermissionDenied));
        assert_eq!(
            fs::read_to_string(&victim).ok().as_deref(),
            Some("untouched-victim")
        );

        let sym_status_tmp_target = status_dir.join("status_sym_tmp.json");
        let sym_status_tmp = status_dir.join("status_sym_tmp.json.tmp");
        assert!(std::os::unix::fs::symlink(&victim, &sym_status_tmp).is_ok());
        assert!(write_app_status_json(&sym_status_tmp_target, &app_snap)
            .as_ref()
            .is_err_and(|e| e.kind() == ErrorKind::PermissionDenied));
        assert_eq!(
            fs::read_to_string(&victim).ok().as_deref(),
            Some("untouched-victim")
        );

        let stale_status_target = status_dir.join("status_ok.json");
        let stale_status_tmp = status_dir.join("status_ok.json.tmp");
        assert!(fs::write(&stale_status_tmp, "stale-status").is_ok());
        assert!(write_app_status_json(&stale_status_target, &app_snap).is_ok());
        assert!(!stale_status_tmp.exists());
        let status_json = fs::read_to_string(&stale_status_target).unwrap_or_default();
        assert!(status_json.contains("\"app\":\"sp16live\""));
        assert!(status_json.contains("\"version\":\"3.0.0\""));
        assert!(status_json.contains("\"screen\":\"HOME\""));
        assert!(status_json.contains("\"audio_rate\":44100"));
        assert!(status_json.contains("\"budget_mib\":832"));
        assert!(status_json.contains("\"soc_temp_c\":47.2"));
        assert!(status_json.contains("\"eth0_carrier\":true"));

        // 5. copy_snapshot_to_stick: symlink dst, symlink .tmp, stale regular .tmp
        let src_snap = base.join("src_snap.json");
        assert!(fs::write(&src_snap, "{\"stick\":1}").is_ok());

        let stick_sym_dst = base.join("stick_sym_dst");
        assert!(fs::create_dir_all(&stick_sym_dst).is_ok());
        assert!(std::os::unix::fs::symlink(&victim, stick_sym_dst.join("telemetry.json")).is_ok());
        assert!(copy_snapshot_to_stick(&src_snap, &stick_sym_dst)
            .as_ref()
            .is_err_and(|e| e.kind() == ErrorKind::PermissionDenied));
        assert_eq!(
            fs::read_to_string(&victim).ok().as_deref(),
            Some("untouched-victim")
        );

        let stick_sym_tmp = base.join("stick_sym_tmp");
        assert!(fs::create_dir_all(&stick_sym_tmp).is_ok());
        assert!(std::os::unix::fs::symlink(&victim, stick_sym_tmp.join("telemetry.tmp")).is_ok());
        assert!(copy_snapshot_to_stick(&src_snap, &stick_sym_tmp)
            .as_ref()
            .is_err_and(|e| e.kind() == ErrorKind::PermissionDenied));
        assert_eq!(
            fs::read_to_string(&victim).ok().as_deref(),
            Some("untouched-victim")
        );

        let stick_stale = base.join("stick_stale");
        assert!(fs::create_dir_all(&stick_stale).is_ok());
        let stick_stale_tmp = stick_stale.join("telemetry.tmp");
        assert!(fs::write(&stick_stale_tmp, "stale-stick-tmp").is_ok());
        let copied = copy_snapshot_to_stick(&src_snap, &stick_stale);
        assert!(copied.is_ok());
        assert!(!stick_stale_tmp.exists());
        assert_eq!(
            fs::read_to_string(stick_stale.join("telemetry.json"))
                .ok()
                .as_deref(),
            Some("{\"stick\":1}")
        );

        let _ = fs::remove_dir_all(&base);
    }
}
