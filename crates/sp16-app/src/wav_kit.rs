//! Multi-format pure-Rust audio decoder (`WAV`, `AIFF`/`AIFC`, `FLAC` + 32-tap Kaiser-sinc
//! resampling to `44.1 kHz`), 256-bin PCM waveform peak overview generator, persistent
//! `MemoryBudget` RAII sample accounting (`SampleBuffer::try_with_arc_budget`), Core 1
//! `DiskStreamer` for `>= 60 s` samples, hierarchical `SampleBrowser` (`eMMC`/`USB`),
//! `ProjectBrowser` discovery, crash-isolated CLAP scanner, `LinuxStorageOsBackend`,
//! and synthesized 16-pad musical Starter Kit (`SP16:LIVE v3`).
//!
//! Safety invariants:
//! - `#![forbid(unsafe_code)]`, zero `unwrap()`/`expect()`/`panic!()`.
//! - All decoded/synthesized PCM buffers are scrubbed for NaN, Inf, and subnormals
//!   and bounded by [`MemoryBudget`] (`BudgetPool::SamplePool`) with persistent RAII guards.
//! - Recursive storage scans skip symlinks, block path traversal, and cap entries.

use std::collections::BTreeMap;
use std::f32::consts::TAU;
use std::fs::{self, File, OpenOptions};
use std::io::Read;
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use sp16_audio::{
    decode_audio_bytes as decode_multi_audio_bytes, probe_clap_out_of_process, scan_clap_directory,
    AudioEngine, ClapPluginKind as AudioClapPluginKind, ClapProbeOutcome, ClapQuarantineLedger,
    ClapQuarantineReason, DiskStreamSource, DiskStreamer, RtCommand, SampleBuffer,
    DEFAULT_STREAM_RING_FRAMES,
};
use sp16_core::{
    BudgetError, BudgetPool, MemoryBudget, RackId, StepIdx, TrackId, RACK_COUNT, TRACK_COUNT,
};
use sp16_hal_sys::{
    sys_remount_readonly, sys_remount_readwrite, sys_sync_all, sys_umount_clean,
    sys_usb_gadget_set_lun, validate_device_path, HalStatus,
};
use sp16_model::{
    AppModel, BrowserEntry, BrowserSortOrder, BrowserStorageRoot, ClapPluginDescriptor,
    ClapPluginKind as ModelClapPluginKind, Command, ProjectBrowserEntry, ProjectFormat,
    StorageExportTarget, StorageLeaseError, StorageOsBackend, StorageUnmountFlags,
    CLAP_REMOTE_CONTROL_COUNT, MAX_WAVEFORM_PEAKS,
};

pub const STARTER_SAMPLE_RATE_HZ: u32 = 44_100;
pub const MAX_SCANNED_SAMPLES: usize = 512;
pub const MAX_SCAN_DEPTH: usize = 8;
#[allow(dead_code)]
pub const MAX_WAV_FILE_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_AUDIO_FILE_BYTES: usize = 64 * 1024 * 1024;
pub const STARTER_KIT_PAD_COUNT: usize = TRACK_COUNT;
pub const WAVEFORM_OVERVIEW_BINS: usize = MAX_WAVEFORM_PEAKS;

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

/// Opens an audio file read-only with `O_NOFOLLOW` on Unix to close symlink
/// TOCTOU windows after the preceding `symlink_metadata` validation.
fn open_audio_file_readonly(path: &Path) -> std::io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    opts.custom_flags(O_NOFOLLOW_FLAG);
    opts.open(path)
}

const WAV_FORMAT_PCM: u16 = 1;
const WAV_FORMAT_IEEE_FLOAT: u16 = 3;
const WAV_FORMAT_EXTENSIBLE: u16 = 0xFFFE;

/// Canonical candidate USB-A mount roots checked on Mainline Linux 6.12
/// (never `/mnt/emmc`, which is internal eMMC and must not shadow `/mnt/usb`).
pub const USB_STORAGE_CANDIDATE_ROOTS: &[&str] =
    &["/mnt/sp16", "/mnt/usb", "/media/usb", "/run/media"];

/// Errors returned by pure-Rust audio decoding and budgeted sample loading.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum WavError {
    Io,
    SymlinkNotAllowed,
    FileTooLarge,
    InvalidHeader,
    UnsupportedFormat {
        format_tag: u16,
        bits_per_sample: u16,
    },
    UnsupportedChannels(u16),
    InvalidSampleRate,
    MissingDataChunk,
    TruncatedData,
    BudgetExceeded(BudgetError),
}

/// Decoded and sanitized stereo PCM buffer (NaN/Inf/subnormal-free, clamped `[-1.0, 1.0]`).
#[derive(Clone, Debug)]
pub struct DecodedWav {
    pub sample_rate_hz: u32,
    pub channels: u8,
    pub frame_count: usize,
    pub duration_ms: u32,
    pub left: Vec<f32>,
    pub right: Vec<f32>,
}

impl DecodedWav {
    pub fn into_sample_buffer(self) -> SampleBuffer {
        if self.channels <= 1 {
            SampleBuffer::from_mono(&self.left).with_overview_peaks(WAVEFORM_OVERVIEW_BINS)
        } else {
            SampleBuffer::from_stereo(&self.left, &self.right)
                .with_overview_peaks(WAVEFORM_OVERVIEW_BINS)
        }
    }

    /// Converts into a [`SampleBuffer`] retaining a persistent [`OwnedBudgetGuard`] inside
    /// `SamplePool` so [`MemoryBudget`] continuously reflects real resident PCM bytes!
    pub fn into_sample_buffer_budgeted(
        self,
        budget: Arc<MemoryBudget>,
    ) -> Result<SampleBuffer, BudgetError> {
        self.into_sample_buffer().try_with_arc_budget(budget)
    }

    /// Computes up to `WAVEFORM_OVERVIEW_BINS` (256) `(min_i8, max_i8)` waveform overview bins.
    pub fn waveform_peaks_i8(&self) -> Vec<(i8, i8)> {
        compute_waveform_peaks_i8(&self.left, &self.right, WAVEFORM_OVERVIEW_BINS)
    }
}

/// Computes `num_bins` `(min_i8, max_i8)` PCM overview peaks for `sp16-model` / `sp16-ui`.
pub fn compute_waveform_peaks_i8(left: &[f32], right: &[f32], num_bins: usize) -> Vec<(i8, i8)> {
    let frames = left.len().min(right.len());
    let bins = num_bins.clamp(1, MAX_WAVEFORM_PEAKS);
    if frames == 0 {
        return Vec::new();
    }
    let out_bins = bins.min(frames);
    let mut peaks = Vec::with_capacity(out_bins);
    let frames_u64 = frames as u64;
    let out_bins_u64 = out_bins as u64;
    for b in 0..out_bins {
        let start = ((b as u64 * frames_u64) / out_bins_u64) as usize;
        let end = ((((b as u64 + 1) * frames_u64) / out_bins_u64) as usize)
            .max(start + 1)
            .min(frames);
        let mut lo = 1.0f32;
        let mut hi = -1.0f32;
        for i in start..end {
            let s = scrub_pcm_sample(0.5 * (left[i] + right[i]));
            if s < lo {
                lo = s;
            }
            if s > hi {
                hi = s;
            }
        }
        let lo_i8 = (lo * 127.0).round().clamp(-127.0, 127.0) as i8;
        let hi_i8 = (hi * 127.0).round().clamp(-127.0, 127.0) as i8;
        peaks.push((lo_i8.min(hi_i8), lo_i8.max(hi_i8)));
    }
    peaks
}

/// Loaded multi-format audio sample ready for Core 3 (`SampleBuffer` with retained `BudgetGuard`)
/// OR Core 1 background `DiskStreamer` when length `>= 60 s` (`DISK_STREAM_THRESHOLD_FRAMES`).
pub struct LoadedAudioAsset {
    pub sample_rate_hz: u32,
    pub channels: u8,
    pub frame_count: usize,
    pub duration_ms: u32,
    pub resampled: bool,
    pub waveform_peaks: Vec<(i8, i8)>,
    pub buffer: SampleBuffer,
    pub disk_streamer: Option<Arc<DiskStreamer>>,
}

/// Header-only metadata extracted from a RIFF/WAVE file without loading full PCM.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct WavHeaderInfo {
    pub format_tag: u16,
    pub channels: u16,
    pub sample_rate_hz: u32,
    pub bits_per_sample: u16,
    pub block_align: u16,
    pub data_offset: usize,
    pub data_len: usize,
    pub frame_count: usize,
    pub duration_ms: u32,
}

/// Scrub non-finite and subnormal `f32` samples and clamp to `[-1.0, 1.0]`.
#[inline]
pub fn scrub_pcm_sample(v: f32) -> f32 {
    if !v.is_finite() {
        return 0.0;
    }
    if v.abs() < f32::MIN_POSITIVE {
        return 0.0;
    }
    v.clamp(-1.0, 1.0)
}

fn read_u16_le(bytes: &[u8], off: usize) -> Option<u16> {
    let slice = bytes.get(off..off.checked_add(2)?)?;
    Some(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32_le(bytes: &[u8], off: usize) -> Option<u32> {
    let slice = bytes.get(off..off.checked_add(4)?)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

#[cfg(test)]
fn read_i16_le(bytes: &[u8], off: usize) -> Option<i16> {
    let slice = bytes.get(off..off.checked_add(2)?)?;
    Some(i16::from_le_bytes([slice[0], slice[1]]))
}

#[cfg(test)]
fn read_i32_le(bytes: &[u8], off: usize) -> Option<i32> {
    let slice = bytes.get(off..off.checked_add(4)?)?;
    Some(i32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

#[cfg(test)]
fn read_f32_le(bytes: &[u8], off: usize) -> Option<f32> {
    let slice = bytes.get(off..off.checked_add(4)?)?;
    Some(f32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

#[cfg(test)]
fn read_i24_le(bytes: &[u8], off: usize) -> Option<i32> {
    let slice = bytes.get(off..off.checked_add(3)?)?;
    let sign = if (slice[2] & 0x80) != 0 {
        0xFFu8
    } else {
        0x00u8
    };
    Some(i32::from_le_bytes([slice[0], slice[1], slice[2], sign]))
}

/// Parses RIFF/WAVE header chunks (`fmt ` and `data`) with full bounds safety.
pub fn parse_wav_header(bytes: &[u8]) -> Result<WavHeaderInfo, WavError> {
    if bytes.len() < 44 {
        return Err(WavError::InvalidHeader);
    }
    if bytes.get(0..4) != Some(b"RIFF") || bytes.get(8..12) != Some(b"WAVE") {
        return Err(WavError::InvalidHeader);
    }

    let mut cursor = 12usize;
    let mut fmt_found = false;
    let mut format_tag = 0u16;
    let mut channels = 0u16;
    let mut sample_rate_hz = 0u32;
    let mut block_align = 0u16;
    let mut bits_per_sample = 0u16;

    let mut data_offset: Option<usize> = None;
    let mut data_len: usize = 0;

    while let Some(chunk_end_hdr) = cursor.checked_add(8) {
        if chunk_end_hdr > bytes.len() {
            break;
        }
        let Some(chunk_id) = bytes.get(cursor..cursor + 4) else {
            break;
        };
        let Some(raw_size) = read_u32_le(bytes, cursor + 4) else {
            break;
        };
        let chunk_size = raw_size as usize;
        let payload_start = chunk_end_hdr;
        let payload_end = payload_start.saturating_add(chunk_size).min(bytes.len());

        if chunk_id == b"fmt " {
            if chunk_size < 16 || payload_start.saturating_add(16) > bytes.len() {
                return Err(WavError::InvalidHeader);
            }
            let Some(mut tag) = read_u16_le(bytes, payload_start) else {
                return Err(WavError::InvalidHeader);
            };
            let Some(ch) = read_u16_le(bytes, payload_start + 2) else {
                return Err(WavError::InvalidHeader);
            };
            let Some(sr) = read_u32_le(bytes, payload_start + 4) else {
                return Err(WavError::InvalidHeader);
            };
            let Some(align) = read_u16_le(bytes, payload_start + 12) else {
                return Err(WavError::InvalidHeader);
            };
            let Some(bps) = read_u16_le(bytes, payload_start + 14) else {
                return Err(WavError::InvalidHeader);
            };

            if tag == WAV_FORMAT_EXTENSIBLE && chunk_size >= 40 {
                if let Some(sub_tag) = read_u16_le(bytes, payload_start + 24) {
                    tag = sub_tag;
                }
            }

            format_tag = tag;
            channels = ch;
            sample_rate_hz = sr;
            block_align = align;
            bits_per_sample = bps;
            fmt_found = true;
        } else if chunk_id == b"data" {
            data_offset = Some(payload_start);
            data_len = payload_end.saturating_sub(payload_start);
            if fmt_found {
                break;
            }
        }

        // RIFF chunks are word-aligned (padded by 1 byte when chunk_size is odd).
        let padded_size = if (chunk_size & 1) == 1 {
            chunk_size.saturating_add(1)
        } else {
            chunk_size
        };
        let Some(next) = payload_start.checked_add(padded_size) else {
            break;
        };
        if next <= cursor {
            break;
        }
        cursor = next;
    }

    if !fmt_found {
        return Err(WavError::InvalidHeader);
    }
    if sample_rate_hz == 0 {
        return Err(WavError::InvalidSampleRate);
    }
    if channels == 0 || channels > 2 {
        return Err(WavError::UnsupportedChannels(channels));
    }

    let format_supported = matches!(
        (format_tag, bits_per_sample),
        (WAV_FORMAT_PCM, 16 | 24 | 32) | (WAV_FORMAT_IEEE_FLOAT, 32)
    );
    if !format_supported {
        return Err(WavError::UnsupportedFormat {
            format_tag,
            bits_per_sample,
        });
    }

    let bytes_per_sample = usize::from(bits_per_sample / 8);
    let expected_frame_bytes = usize::from(channels).saturating_mul(bytes_per_sample);
    if block_align == 0 || usize::from(block_align) < expected_frame_bytes {
        return Err(WavError::InvalidHeader);
    }
    let frame_stride = usize::from(block_align);

    let Some(data_off) = data_offset else {
        return Err(WavError::MissingDataChunk);
    };
    let frame_count = data_len / frame_stride;
    if frame_count == 0 {
        return Err(WavError::TruncatedData);
    }

    let duration_ms = ((frame_count as u64)
        .saturating_mul(1_000)
        .saturating_div(u64::from(sample_rate_hz)))
    .min(u64::from(u32::MAX)) as u32;

    Ok(WavHeaderInfo {
        format_tag,
        channels,
        sample_rate_hz,
        bits_per_sample,
        block_align: frame_stride.min(usize::from(u16::MAX)) as u16,
        data_offset: data_off,
        data_len,
        frame_count,
        duration_ms,
    })
}

/// Decodes a RIFF/WAVE buffer (`16/24/32-bit PCM` or `32-bit IEEE float`, mono or stereo)
/// into normalized, NaN/Inf/subnormal-scrubbed `f32` channels bounded by `MemoryBudget`.
#[cfg(test)]
pub fn decode_wav_bytes(bytes: &[u8], budget: &MemoryBudget) -> Result<DecodedWav, WavError> {
    let hdr = parse_wav_header(bytes)?;
    let frame_count = hdr.frame_count;
    let out_bytes = frame_count
        .checked_mul(2)
        .and_then(|n| n.checked_mul(core::mem::size_of::<f32>()))
        .ok_or(WavError::FileTooLarge)?;

    // Check MemoryBudget ceiling before allocating decoded PCM buffers.
    let _reservation = budget
        .try_reserve(BudgetPool::SamplePool, out_bytes)
        .map_err(WavError::BudgetExceeded)?;

    let mut left = Vec::with_capacity(frame_count);
    let mut right = Vec::with_capacity(frame_count);

    let bytes_per_sample = usize::from(hdr.bits_per_sample / 8);
    let frame_stride = usize::from(hdr.block_align);
    let is_stereo = hdr.channels == 2;

    for frame in 0..frame_count {
        let base = hdr
            .data_offset
            .saturating_add(frame.saturating_mul(frame_stride));
        let l = decode_one_sample(bytes, base, hdr.format_tag, hdr.bits_per_sample)
            .ok_or(WavError::TruncatedData)?;
        let r = if is_stereo {
            decode_one_sample(
                bytes,
                base.saturating_add(bytes_per_sample),
                hdr.format_tag,
                hdr.bits_per_sample,
            )
            .ok_or(WavError::TruncatedData)?
        } else {
            l
        };
        left.push(scrub_pcm_sample(l));
        right.push(scrub_pcm_sample(r));
    }

    Ok(DecodedWav {
        sample_rate_hz: hdr.sample_rate_hz,
        channels: hdr.channels as u8,
        frame_count,
        duration_ms: hdr.duration_ms,
        left,
        right,
    })
}

#[cfg(test)]
fn decode_one_sample(bytes: &[u8], off: usize, format_tag: u16, bits: u16) -> Option<f32> {
    match (format_tag, bits) {
        (WAV_FORMAT_PCM, 16) => {
            let s = read_i16_le(bytes, off)?;
            Some((s as f32) / 32_768.0)
        }
        (WAV_FORMAT_PCM, 24) => {
            let s = read_i24_le(bytes, off)?;
            Some((s as f32) / 8_388_608.0)
        }
        (WAV_FORMAT_PCM, 32) => {
            let s = read_i32_le(bytes, off)?;
            Some(((s as f64) / 2_147_483_648.0) as f32)
        }
        (WAV_FORMAT_IEEE_FLOAT, 32) => read_f32_le(bytes, off),
        _ => None,
    }
}

/// Discovered audio file (`WAV`, `AIFF`/`AIFC`, `FLAC`) from recursive sample storage scan.
#[derive(Clone, Debug)]
pub struct ScannedSample {
    pub rel_id: String,
    pub abs_path: PathBuf,
    pub entry: BrowserEntry,
}

/// Returns `true` for supported multi-format audio extensions (`.wav`, `.aif`, `.aiff`, `.aifc`, `.flac`).
pub fn is_supported_audio_filename(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".wav")
        || lower.ends_with(".aif")
        || lower.ends_with(".aiff")
        || lower.ends_with(".aifc")
        || lower.ends_with(".flac")
}

fn estimate_decoded_pcm_bytes(path: &Path, file_len: usize) -> usize {
    let out_frames = if let Some(info) = probe_wav_header_file(path) {
        let sr = u64::from(info.sample_rate_hz.max(1));
        (info.frame_count as u64)
            .saturating_mul(44_100)
            .saturating_div(sr)
            .saturating_add(1)
    } else if let Some(meta) = probe_audio_header_file(path) {
        u64::from(meta.duration_ms)
            .saturating_mul(44_100)
            .saturating_div(1_000)
            .saturating_add(1)
    } else {
        file_len as u64
    };
    let out_frames = out_frames.min(usize::MAX as u64) as usize;
    out_frames
        .saturating_mul(2)
        .saturating_mul(core::mem::size_of::<f32>())
}

/// Decodes WAV, AIFF/AIFC, or FLAC via `sp16_audio::sample_io` (auto 32-tap Kaiser-sinc
/// resampling to `44,100 Hz`), computes 256-bin `waveform_peaks`, retains a persistent
/// `OwnedBudgetGuard` inside `SampleBuffer` via `try_with_arc_budget`, and spawns a Core 1
/// `DiskStreamer` when `frame_count >= DISK_STREAM_THRESHOLD_FRAMES` (`>= 60 s`).
pub fn load_audio_file_budgeted(
    path: &Path,
    budget: Arc<MemoryBudget>,
) -> Result<LoadedAudioAsset, WavError> {
    let meta = fs::symlink_metadata(path).map_err(|_| WavError::Io)?;
    if meta.file_type().is_symlink() {
        return Err(WavError::SymlinkNotAllowed);
    }
    if !meta.file_type().is_file() {
        return Err(WavError::Io);
    }
    if meta.len() > MAX_AUDIO_FILE_BYTES as u64 {
        return Err(WavError::FileTooLarge);
    }

    let file_len = meta.len() as usize;
    let estimated_pcm_bytes = estimate_decoded_pcm_bytes(path, file_len);
    let preflight_guard = budget
        .try_reserve(BudgetPool::SamplePool, estimated_pcm_bytes)
        .map_err(WavError::BudgetExceeded)?;

    let file = open_audio_file_readonly(path).map_err(|_| WavError::Io)?;
    let cap = (meta.len() as usize).min(MAX_AUDIO_FILE_BYTES);
    let mut raw = Vec::with_capacity(cap);
    file.take((MAX_AUDIO_FILE_BYTES as u64).saturating_add(1))
        .read_to_end(&mut raw)
        .map_err(|_| WavError::Io)?;
    if raw.len() > MAX_AUDIO_FILE_BYTES {
        return Err(WavError::FileTooLarge);
    }

    let decoded = decode_multi_audio_bytes(&raw).map_err(|_| WavError::InvalidHeader)?;
    drop(raw);
    let frame_count = decoded.frame_count();
    let sample_rate_hz = decoded.sample_rate;
    let channels = decoded.original_channels.clamp(1, 2) as u8;
    let duration_ms = ((frame_count as u64)
        .saturating_mul(1_000)
        .saturating_div(u64::from(sample_rate_hz.max(1))))
    .min(u64::from(u32::MAX)) as u32;
    let waveform_peaks =
        compute_waveform_peaks_i8(&decoded.left, &decoded.right, WAVEFORM_OVERVIEW_BINS);
    let resampled = decoded.resampled;

    // For samples >= 60 s (`DISK_STREAM_THRESHOLD_FRAMES`), stream from Core 1 `DiskStreamer`
    // and retain only a compact budgeted head preview buffer in RAM.
    if DiskStreamer::should_stream_from_disk(frame_count) {
        let head_frames = DEFAULT_STREAM_RING_FRAMES.min(frame_count);
        let head_raw =
            SampleBuffer::from_stereo(&decoded.left[..head_frames], &decoded.right[..head_frames])
                .with_overview_peaks(WAVEFORM_OVERVIEW_BINS);
        drop(decoded);
        drop(preflight_guard);
        let head_buf = head_raw
            .try_with_arc_budget(budget)
            .map_err(WavError::BudgetExceeded)?;
        let streamer = Arc::new(
            DiskStreamer::spawn(
                DiskStreamSource::FilePath(path.to_path_buf()),
                DEFAULT_STREAM_RING_FRAMES,
            )
            .map_err(|_| WavError::Io)?,
        );
        let buffer = head_buf.with_disk_streamer(Arc::clone(&streamer));
        return Ok(LoadedAudioAsset {
            sample_rate_hz,
            channels,
            frame_count,
            duration_ms,
            resampled,
            waveform_peaks,
            buffer,
            disk_streamer: Some(streamer),
        });
    }

    drop(preflight_guard);
    let buffer = decoded
        .into_sample_buffer()
        .try_with_arc_budget(budget)
        .map_err(WavError::BudgetExceeded)?;

    Ok(LoadedAudioAsset {
        sample_rate_hz,
        channels,
        frame_count,
        duration_ms,
        resampled,
        waveform_peaks,
        buffer,
        disk_streamer: None,
    })
}

/// Lightweight metadata extracted for `SampleBrowser` listings without full PCM decode.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct AudioProbeMeta {
    pub duration_ms: u32,
    pub sample_rate_hz: u32,
    pub channels: u8,
}

/// Probes WAV, AIFF/AIFC, or FLAC file metadata safely (no symlinks, bounded header read).
pub fn probe_audio_header_file(path: &Path) -> Option<AudioProbeMeta> {
    if let Some(wav) = probe_wav_header_file(path) {
        return Some(AudioProbeMeta {
            duration_ms: wav.duration_ms,
            sample_rate_hz: wav.sample_rate_hz,
            channels: wav.channels.clamp(1, 2) as u8,
        });
    }
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return None;
    }
    let file_len = meta.len();
    if file_len < 12 || file_len > MAX_AUDIO_FILE_BYTES as u64 {
        return None;
    }
    let mut hdr = Vec::with_capacity(256);
    open_audio_file_readonly(path)
        .ok()?
        .take(256)
        .read_to_end(&mut hdr)
        .ok()?;
    if hdr.len() < 12 {
        return None;
    }
    // RFC 9639 FLAC STREAMINFO header: magic `fLaC`, block type 0 (STREAMINFO, 34 bytes).
    if &hdr[0..4] == b"fLaC" && hdr.len() >= 42 && (hdr[4] & 0x7F) == 0 {
        let sr = (u32::from(hdr[18]) << 12) | (u32::from(hdr[19]) << 4) | (u32::from(hdr[20]) >> 4);
        let ch = (((hdr[20] >> 1) & 0x07) + 1).clamp(1, 2);
        let total_samples: u64 = ((u64::from(hdr[21] & 0x0F)) << 32)
            | (u64::from(hdr[22]) << 24)
            | (u64::from(hdr[23]) << 16)
            | (u64::from(hdr[24]) << 8)
            | u64::from(hdr[25]);
        if sr > 0 {
            let duration_ms = total_samples
                .saturating_mul(1_000)
                .saturating_div(u64::from(sr))
                .min(u64::from(u32::MAX)) as u32;
            return Some(AudioProbeMeta {
                duration_ms,
                sample_rate_hz: sr,
                channels: ch,
            });
        }
    }
    // IFF AIFF / AIFC COMM chunk scan.
    if &hdr[0..4] == b"FORM" && (&hdr[8..12] == b"AIFF" || &hdr[8..12] == b"AIFC") {
        let mut cur = 12usize;
        while cur + 8 <= hdr.len() {
            let id = &hdr[cur..cur + 4];
            let sz = u32::from_be_bytes([hdr[cur + 4], hdr[cur + 5], hdr[cur + 6], hdr[cur + 7]])
                as usize;
            let p = cur + 8;
            if id == b"COMM" && p + 18 <= hdr.len() {
                let ch = u16::from_be_bytes([hdr[p], hdr[p + 1]]).clamp(1, 2) as u8;
                let frames = u32::from_be_bytes([hdr[p + 2], hdr[p + 3], hdr[p + 4], hdr[p + 5]]);
                let mut ext = [0u8; 10];
                ext.copy_from_slice(&hdr[p + 8..p + 18]);
                let sr = sp16_audio::decode_extended_80(&ext)
                    .round()
                    .clamp(4_000.0, 384_000.0) as u32;
                let duration_ms = (u64::from(frames)
                    .saturating_mul(1_000)
                    .saturating_div(u64::from(sr.max(1))))
                .min(u64::from(u32::MAX)) as u32;
                return Some(AudioProbeMeta {
                    duration_ms,
                    sample_rate_hz: sr,
                    channels: ch,
                });
            }
            let padded = sz.saturating_add(sz & 1);
            let Some(next) = p.checked_add(padded) else {
                break;
            };
            if next <= cur {
                break;
            }
            cur = next;
        }
    }
    None
}

/// Recursively scans `samples_root` for `.wav`, `.aif`/`.aiff`/`.aifc`, and `.flac` files
/// (max 512 entries, max depth 8, zero symlinks, deterministic lexicographical ordering).
pub fn scan_samples_dir(samples_root: &Path) -> Vec<ScannedSample> {
    let mut found = Vec::new();
    let Ok(root_meta) = fs::symlink_metadata(samples_root) else {
        return found;
    };
    if root_meta.file_type().is_symlink() || !root_meta.file_type().is_dir() {
        return found;
    }

    scan_dir_recursive(samples_root, "", 0, &mut found);
    found.sort_by(|a, b| a.rel_id.cmp(&b.rel_id));
    found
}

fn scan_dir_recursive(dir: &Path, rel_prefix: &str, depth: usize, out: &mut Vec<ScannedSample>) {
    if depth > MAX_SCAN_DEPTH || out.len() >= MAX_SCANNED_SAMPLES {
        return;
    }

    let Ok(read_dir) = fs::read_dir(dir) else {
        return;
    };

    let mut entries: Vec<(String, PathBuf)> = Vec::new();
    for entry_res in read_dir {
        let Ok(entry) = entry_res else {
            continue;
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.is_empty()
            || name.starts_with('.')
            || name == ".."
            || name.contains('/')
            || name.contains('\\')
            || name.contains('\0')
        {
            continue;
        }
        entries.push((name, entry.path()));
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));

    for (name, path) in entries {
        if out.len() >= MAX_SCANNED_SAMPLES {
            break;
        }
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        // Security: never follow symlinks inside user storage.
        if meta.file_type().is_symlink() {
            continue;
        }
        let rel_id = if rel_prefix.is_empty() {
            name.clone()
        } else {
            format!("{rel_prefix}/{name}")
        };

        if meta.file_type().is_dir() {
            scan_dir_recursive(&path, &rel_id, depth + 1, out);
        } else if meta.file_type().is_file() && is_supported_audio_filename(&name) {
            if let Some(info) = probe_audio_header_file(&path) {
                let display = name.to_ascii_uppercase();
                out.push(ScannedSample {
                    rel_id: rel_id.clone(),
                    abs_path: path,
                    entry: BrowserEntry::sample(
                        rel_id,
                        display,
                        info.duration_ms,
                        info.sample_rate_hz,
                        info.channels,
                    ),
                });
            }
        }
    }
}

fn probe_wav_header_file(path: &Path) -> Option<WavHeaderInfo> {
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return None;
    }
    let file_len = meta.len();
    if file_len < 44 || file_len > MAX_AUDIO_FILE_BYTES as u64 {
        return None;
    }
    // Read up to 4 KiB to locate fmt/data headers cleanly without loading multi-MB PCM.
    let mut header_buf = Vec::with_capacity(4096);
    open_audio_file_readonly(path)
        .ok()?
        .take(4096)
        .read_to_end(&mut header_buf)
        .ok()?;
    // Allow header probe when data chunk starts within the first 4 KiB by reconstructing full data_len.
    if header_buf.len() < 44
        || header_buf.get(0..4) != Some(b"RIFF")
        || header_buf.get(8..12) != Some(b"WAVE")
    {
        return None;
    }
    // Fast-path parse when file fits in 4 KiB; otherwise parse header chunks and compute frames from chunk size.
    if let Ok(hdr) = parse_wav_header(&header_buf) {
        if (file_len as usize) <= header_buf.len() {
            return Some(hdr);
        }
    }
    probe_large_wav_header(&header_buf, file_len as usize)
}

fn probe_large_wav_header(buf: &[u8], total_file_len: usize) -> Option<WavHeaderInfo> {
    let mut cursor = 12usize;
    let mut fmt_found = false;
    let mut format_tag = 0u16;
    let mut channels = 0u16;
    let mut sample_rate_hz = 0u32;
    let mut block_align = 0u16;
    let mut bits_per_sample = 0u16;

    while let Some(hdr_end) = cursor.checked_add(8) {
        if hdr_end > buf.len() {
            break;
        }
        let chunk_id = buf.get(cursor..cursor + 4)?;
        let chunk_size = read_u32_le(buf, cursor + 4)? as usize;
        if chunk_id == b"fmt " && chunk_size >= 16 && hdr_end.saturating_add(16) <= buf.len() {
            let mut tag = read_u16_le(buf, hdr_end)?;
            channels = read_u16_le(buf, hdr_end + 2)?;
            sample_rate_hz = read_u32_le(buf, hdr_end + 4)?;
            block_align = read_u16_le(buf, hdr_end + 12)?;
            bits_per_sample = read_u16_le(buf, hdr_end + 14)?;
            if tag == WAV_FORMAT_EXTENSIBLE && chunk_size >= 40 {
                if let Some(sub) = read_u16_le(buf, hdr_end + 24) {
                    tag = sub;
                }
            }
            format_tag = tag;
            fmt_found = true;
        } else if chunk_id == b"data" && fmt_found {
            if sample_rate_hz == 0 || channels == 0 || channels > 2 {
                return None;
            }
            let supported = matches!(
                (format_tag, bits_per_sample),
                (WAV_FORMAT_PCM, 16 | 24 | 32) | (WAV_FORMAT_IEEE_FLOAT, 32)
            );
            if !supported {
                return None;
            }
            let bps_bytes = usize::from(bits_per_sample / 8);
            let stride = usize::from(block_align).max(usize::from(channels) * bps_bytes);
            if stride == 0 {
                return None;
            }
            let avail = total_file_len.saturating_sub(hdr_end);
            let clamped_data = chunk_size.min(avail);
            let frame_count = clamped_data / stride;
            if frame_count == 0 {
                return None;
            }
            let duration_ms = ((frame_count as u64)
                .saturating_mul(1_000)
                .saturating_div(u64::from(sample_rate_hz)))
            .min(u64::from(u32::MAX)) as u32;
            return Some(WavHeaderInfo {
                format_tag,
                channels,
                sample_rate_hz,
                bits_per_sample,
                block_align: stride.min(usize::from(u16::MAX)) as u16,
                data_offset: hdr_end,
                data_len: clamped_data,
                frame_count,
                duration_ms,
            });
        }
        let padded = if (chunk_size & 1) == 1 {
            chunk_size.saturating_add(1)
        } else {
            chunk_size
        };
        let next = hdr_end.checked_add(padded)?;
        if next <= cursor {
            break;
        }
        cursor = next;
    }
    None
}

// ---------------------------------------------------------------------------
// Embedded 16-Pad Starter Kit Synthesizer + 4-Bar Rack 1 Groove Pattern
// ---------------------------------------------------------------------------

#[derive(Copy, Clone, Debug)]
pub struct StarterPadSpec {
    pub track_idx: u8,
    pub track_name: &'static str,
    pub sample_id: &'static str,
    pub choke_group: u8,
    pub volume: f32,
    pub pan: f32,
    pub send_a: f32,
    pub send_b: f32,
}

pub const STARTER_KIT_SPECS: [StarterPadSpec; STARTER_KIT_PAD_COUNT] = [
    StarterPadSpec {
        track_idx: 0,
        track_name: "KICK 808",
        sample_id: "starter/01_kick_808.wav",
        choke_group: 0,
        volume: 1.05,
        pan: 0.0,
        send_a: 0.0,
        send_b: 0.0,
    },
    StarterPadSpec {
        track_idx: 1,
        track_name: "SNARE",
        sample_id: "starter/02_snare.wav",
        choke_group: 0,
        volume: 0.92,
        pan: 0.0,
        send_a: 0.12,
        send_b: 0.18,
    },
    StarterPadSpec {
        track_idx: 2,
        track_name: "CLAP",
        sample_id: "starter/03_clap.wav",
        choke_group: 0,
        volume: 0.85,
        pan: 0.08,
        send_a: 0.18,
        send_b: 0.22,
    },
    StarterPadSpec {
        track_idx: 3,
        track_name: "CL HAT",
        sample_id: "starter/04_closed_hat.wav",
        choke_group: 1,
        volume: 0.72,
        pan: -0.18,
        send_a: 0.08,
        send_b: 0.05,
    },
    StarterPadSpec {
        track_idx: 4,
        track_name: "OP HAT",
        sample_id: "starter/05_open_hat.wav",
        choke_group: 1,
        volume: 0.70,
        pan: 0.18,
        send_a: 0.15,
        send_b: 0.12,
    },
    StarterPadSpec {
        track_idx: 5,
        track_name: "RIMSHOT",
        sample_id: "starter/06_rimshot.wav",
        choke_group: 0,
        volume: 0.78,
        pan: -0.25,
        send_a: 0.25,
        send_b: 0.10,
    },
    StarterPadSpec {
        track_idx: 6,
        track_name: "LO TOM",
        sample_id: "starter/07_lo_tom.wav",
        choke_group: 0,
        volume: 0.88,
        pan: -0.22,
        send_a: 0.10,
        send_b: 0.14,
    },
    StarterPadSpec {
        track_idx: 7,
        track_name: "HI TOM",
        sample_id: "starter/08_hi_tom.wav",
        choke_group: 0,
        volume: 0.84,
        pan: 0.24,
        send_a: 0.10,
        send_b: 0.14,
    },
    StarterPadSpec {
        track_idx: 8,
        track_name: "SUB BASS",
        sample_id: "starter/09_sub_bass.wav",
        choke_group: 2,
        volume: 0.98,
        pan: 0.0,
        send_a: 0.0,
        send_b: 0.0,
    },
    StarterPadSpec {
        track_idx: 9,
        track_name: "ACID SAW",
        sample_id: "starter/10_acid_saw.wav",
        choke_group: 2,
        volume: 0.80,
        pan: 0.10,
        send_a: 0.28,
        send_b: 0.16,
    },
    StarterPadSpec {
        track_idx: 10,
        track_name: "RHODES",
        sample_id: "starter/11_rhodes_chord.wav",
        choke_group: 0,
        volume: 0.82,
        pan: -0.12,
        send_a: 0.22,
        send_b: 0.32,
    },
    StarterPadSpec {
        track_idx: 11,
        track_name: "WARM PAD",
        sample_id: "starter/12_warm_pad.wav",
        choke_group: 0,
        volume: 0.72,
        pan: 0.0,
        send_a: 0.20,
        send_b: 0.40,
    },
    StarterPadSpec {
        track_idx: 12,
        track_name: "STAB",
        sample_id: "starter/13_stab.wav",
        choke_group: 0,
        volume: 0.82,
        pan: 0.16,
        send_a: 0.35,
        send_b: 0.24,
    },
    StarterPadSpec {
        track_idx: 13,
        track_name: "PERC 1",
        sample_id: "starter/14_perc_1.wav",
        choke_group: 0,
        volume: 0.76,
        pan: -0.30,
        send_a: 0.18,
        send_b: 0.12,
    },
    StarterPadSpec {
        track_idx: 14,
        track_name: "PERC 2",
        sample_id: "starter/15_perc_2.wav",
        choke_group: 0,
        volume: 0.68,
        pan: 0.32,
        send_a: 0.14,
        send_b: 0.16,
    },
    StarterPadSpec {
        track_idx: 15,
        track_name: "RISER",
        sample_id: "starter/16_riser.wav",
        choke_group: 0,
        volume: 0.74,
        pan: 0.0,
        send_a: 0.30,
        send_b: 0.38,
    },
];

/// Deterministic xorshift32 PRNG for clean, repeatable drum/percussion noise synthesis.
struct SynthRng(u32);

impl SynthRng {
    const fn new(seed: u32) -> Self {
        Self(if seed == 0 { 0xA5A5_1337 } else { seed })
    }

    #[inline]
    fn next_f32(&mut self) -> f32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        ((x as f32) / (u32::MAX as f32)) * 2.0 - 1.0
    }
}

/// Synthesizes one of the 16 musical Starter Kit pads (`pad_idx` in `0..16`).
pub fn synthesize_starter_pad(pad_idx: usize) -> DecodedWav {
    let sr = STARTER_SAMPLE_RATE_HZ as f32;
    let mut left: Vec<f32>;
    let mut right: Vec<f32>;
    let mut channels = 1u8;

    match pad_idx {
        // 0: Kick 808 — punchy exponential pitch drop + click transient + warm saturation.
        0 => {
            let n = (0.48 * sr) as usize;
            left = Vec::with_capacity(n);
            let mut phase = 0.0f32;
            for i in 0..n {
                let t = (i as f32) / sr;
                let freq = 46.0 + 125.0 * (-t * 36.0).exp();
                phase += TAU * freq / sr;
                let body = phase.sin() * (-t * 5.8).exp();
                let click = (TAU * 1_400.0 * t).sin() * (-t * 280.0).exp() * 0.35;
                let s = ((body + click) * 1.45).tanh() * 0.92;
                left.push(scrub_pcm_sample(s));
            }
            right = left.clone();
        }
        // 1: Snare — 190 Hz body + high-passed snappy noise.
        1 => {
            let n = (0.26 * sr) as usize;
            left = Vec::with_capacity(n);
            let mut rng = SynthRng::new(0x5A17_0001);
            let mut phase = 0.0f32;
            let mut prev_n = 0.0f32;
            for i in 0..n {
                let t = (i as f32) / sr;
                let freq = 165.0 + 95.0 * (-t * 45.0).exp();
                phase += TAU * freq / sr;
                let body = phase.sin() * (-t * 18.0).exp() * 0.65;
                let raw_n = rng.next_f32();
                let hp_n = raw_n - 0.65 * prev_n;
                prev_n = raw_n;
                let snap = hp_n * (-t * 14.5).exp() * 0.65;
                left.push(scrub_pcm_sample((body + snap).tanh() * 0.9));
            }
            right = left.clone();
        }
        // 2: Clap — 4 staggered noise bursts + airy room tail.
        2 => {
            let n = (0.28 * sr) as usize;
            left = Vec::with_capacity(n);
            let mut rng = SynthRng::new(0x5A17_0002);
            let mut bp_prev = 0.0f32;
            let mut lp_prev = 0.0f32;
            for i in 0..n {
                let t = (i as f32) / sr;
                let ms = t * 1_000.0;
                let env = if ms < 10.0 {
                    (-ms * 0.30).exp()
                } else if ms < 20.0 {
                    (-(ms - 10.0) * 0.30).exp() * 0.92
                } else if ms < 31.0 {
                    (-(ms - 20.0) * 0.32).exp() * 0.88
                } else {
                    (-(ms - 31.0) * 0.018).exp() * 0.85
                };
                let raw = rng.next_f32();
                let hp = raw - 0.72 * bp_prev;
                bp_prev = raw;
                lp_prev += 0.35 * (hp - lp_prev);
                left.push(scrub_pcm_sample((lp_prev * env * 1.8).tanh() * 0.85));
            }
            right = left.clone();
        }
        // 3: Closed Hat — inharmonic metallic cluster + crisp HP noise (short decay).
        3 => {
            let n = (0.08 * sr) as usize;
            left = Vec::with_capacity(n);
            let mut rng = SynthRng::new(0x5A17_0003);
            let mut prev = 0.0f32;
            let freqs = [312.0f32, 461.0, 623.0, 887.0, 1_193.0, 1_579.0];
            for i in 0..n {
                let t = (i as f32) / sr;
                let mut metal = 0.0f32;
                for &f in &freqs {
                    metal += if (TAU * f * t).sin() >= 0.0 {
                        1.0
                    } else {
                        -1.0
                    };
                }
                metal *= 0.10;
                let raw = rng.next_f32();
                let hp = raw - 0.85 * prev;
                prev = raw;
                let env = (-t * 62.0).exp();
                left.push(scrub_pcm_sample((metal + hp * 0.55) * env * 0.78));
            }
            right = left.clone();
        }
        // 4: Open Hat — metallic shimmer + longer decay (choked by Closed Hat).
        4 => {
            let n = (0.36 * sr) as usize;
            left = Vec::with_capacity(n);
            let mut rng = SynthRng::new(0x5A17_0004);
            let mut prev = 0.0f32;
            let freqs = [312.0f32, 461.0, 623.0, 887.0, 1_193.0, 1_579.0];
            for i in 0..n {
                let t = (i as f32) / sr;
                let mut metal = 0.0f32;
                for &f in &freqs {
                    metal += if (TAU * f * t).sin() >= 0.0 {
                        1.0
                    } else {
                        -1.0
                    };
                }
                metal *= 0.10;
                let raw = rng.next_f32();
                let hp = raw - 0.82 * prev;
                prev = raw;
                let env = (-t * 9.5).exp();
                left.push(scrub_pcm_sample((metal + hp * 0.55) * env * 0.72));
            }
            right = left.clone();
        }
        // 5: Rimshot — tight dual-resonant wooden click.
        5 => {
            let n = (0.09 * sr) as usize;
            left = Vec::with_capacity(n);
            for i in 0..n {
                let t = (i as f32) / sr;
                let s1 = (TAU * 485.0 * t).sin() * (-t * 68.0).exp();
                let s2 = (TAU * 1_720.0 * t).sin() * (-t * 110.0).exp() * 0.55;
                left.push(scrub_pcm_sample(((s1 + s2) * 1.4).tanh() * 0.82));
            }
            right = left.clone();
        }
        // 6: Lo Tom — deep resonant pitch-swept tom.
        6 => {
            let n = (0.32 * sr) as usize;
            left = Vec::with_capacity(n);
            let mut phase = 0.0f32;
            for i in 0..n {
                let t = (i as f32) / sr;
                let freq = 82.0 + 62.0 * (-t * 18.0).exp();
                phase += TAU * freq / sr;
                let env = (-t * 10.5).exp();
                left.push(scrub_pcm_sample((phase.sin() * env * 1.2).tanh() * 0.88));
            }
            right = left.clone();
        }
        // 7: Hi Tom — mid-high punchy tom.
        7 => {
            let n = (0.24 * sr) as usize;
            left = Vec::with_capacity(n);
            let mut phase = 0.0f32;
            for i in 0..n {
                let t = (i as f32) / sr;
                let freq = 148.0 + 90.0 * (-t * 22.0).exp();
                phase += TAU * freq / sr;
                let env = (-t * 13.5).exp();
                left.push(scrub_pcm_sample((phase.sin() * env * 1.2).tanh() * 0.84));
            }
            right = left.clone();
        }
        // 8: Sub Bass — warm F1 (43.65 Hz) sub with soft 2nd harmonic.
        8 => {
            let n = (0.55 * sr) as usize;
            left = Vec::with_capacity(n);
            for i in 0..n {
                let t = (i as f32) / sr;
                let attack = (t / 0.006).min(1.0);
                let decay = (-t * 4.2).exp();
                let fund = (TAU * 43.654 * t).sin();
                let harm2 = (TAU * 87.307 * t).sin() * 0.24;
                let s = ((fund + harm2) * attack * decay * 1.15).tanh() * 0.88;
                left.push(scrub_pcm_sample(s));
            }
            right = left.clone();
        }
        // 9: Acid Saw — squelchy 303-inspired F2 sawtooth through resonant LP sweep.
        9 => {
            let n = (0.34 * sr) as usize;
            left = Vec::with_capacity(n);
            let mut lp = 0.0f32;
            let mut bp = 0.0f32;
            let freq = 87.307f32;
            for i in 0..n {
                let t = (i as f32) / sr;
                let saw = 2.0 * ((freq * t).fract()) - 1.0;
                let cutoff = (0.04 + 0.42 * (-t * 14.0).exp()).clamp(0.02, 0.72);
                let q = 0.22;
                let hp = saw - lp - q * bp;
                bp = (bp + cutoff * hp).clamp(-2.5, 2.5);
                lp = (lp + cutoff * bp).clamp(-2.5, 2.5);
                let env = (t / 0.004).min(1.0) * (-t * 7.5).exp();
                left.push(scrub_pcm_sample((lp * env * 1.4).tanh() * 0.78));
            }
            right = left.clone();
        }
        // 10: Rhodes Chord — stereo Fm9 electric piano with bell tine transient.
        10 => {
            channels = 2;
            let n = (0.85 * sr) as usize;
            left = Vec::with_capacity(n);
            right = Vec::with_capacity(n);
            let notes = [174.614f32, 207.652, 261.626, 311.127, 391.995];
            for i in 0..n {
                let t = (i as f32) / sr;
                let attack = (t / 0.008).min(1.0);
                let body_env = (-t * 2.8).exp();
                let tine_env = (-t * 18.0).exp();
                let mut sum_l = 0.0f32;
                let mut sum_r = 0.0f32;
                for (idx, &f) in notes.iter().enumerate() {
                    let detune = 1.0 + ((idx as f32) - 2.0) * 0.0012;
                    let tine = (TAU * f * 3.0 * t).sin() * tine_env * 0.16;
                    let vl = (TAU * f * t).sin() * body_env + tine;
                    let vr = (TAU * f * detune * t + 0.4).sin() * body_env + tine;
                    sum_l += vl;
                    sum_r += vr;
                }
                let pan_mod = 0.12 * (TAU * 3.5 * t).sin();
                left.push(scrub_pcm_sample(sum_l * 0.17 * attack * (1.0 + pan_mod)));
                right.push(scrub_pcm_sample(sum_r * 0.17 * attack * (1.0 - pan_mod)));
            }
        }
        // 11: Warm Pad — stereo detuned Fm7 lush pad.
        11 => {
            channels = 2;
            let n = (1.10 * sr) as usize;
            left = Vec::with_capacity(n);
            right = Vec::with_capacity(n);
            let notes = [174.614f32, 207.652, 261.626, 311.127];
            for i in 0..n {
                let t = (i as f32) / sr;
                let env = (t / 0.18).min(1.0) * (-t * 1.9).exp();
                let mut sl = 0.0f32;
                let mut sr_acc = 0.0f32;
                for (idx, &f) in notes.iter().enumerate() {
                    let d = 0.0035 * ((idx as f32) + 1.0);
                    sl += (TAU * f * (1.0 - d) * t).sin() + 0.35 * (TAU * f * 2.0 * t).sin();
                    sr_acc += (TAU * f * (1.0 + d) * t).sin() + 0.35 * (TAU * f * 2.005 * t).sin();
                }
                left.push(scrub_pcm_sample(sl * 0.15 * env));
                right.push(scrub_pcm_sample(sr_acc * 0.15 * env));
            }
        }
        // 12: Stab — dub/house minor triad chord stab.
        12 => {
            channels = 2;
            let n = (0.30 * sr) as usize;
            left = Vec::with_capacity(n);
            right = Vec::with_capacity(n);
            let notes = [349.228f32, 415.305, 523.251];
            let mut lp_l = 0.0f32;
            let mut lp_r = 0.0f32;
            for i in 0..n {
                let t = (i as f32) / sr;
                let mut raw_l = 0.0f32;
                let mut raw_r = 0.0f32;
                for &f in &notes {
                    raw_l += 2.0 * ((f * t).fract()) - 1.0;
                    raw_r += 2.0 * ((f * 1.004 * t).fract()) - 1.0;
                }
                let coeff = (0.08 + 0.55 * (-t * 18.0).exp()).clamp(0.05, 0.75);
                lp_l += coeff * (raw_l * 0.28 - lp_l);
                lp_r += coeff * (raw_r * 0.28 - lp_r);
                let env = (t / 0.004).min(1.0) * (-t * 11.0).exp();
                left.push(scrub_pcm_sample((lp_l * env * 1.3).tanh() * 0.8));
                right.push(scrub_pcm_sample((lp_r * env * 1.3).tanh() * 0.8));
            }
        }
        // 13: Perc 1 — pitched wooden conga/bongo hit.
        13 => {
            let n = (0.16 * sr) as usize;
            left = Vec::with_capacity(n);
            let mut phase = 0.0f32;
            for i in 0..n {
                let t = (i as f32) / sr;
                let freq = 238.0 + 95.0 * (-t * 32.0).exp();
                phase += TAU * freq / sr;
                let fm = (TAU * 520.0 * t).sin() * (-t * 50.0).exp() * 0.4;
                let env = (-t * 21.0).exp();
                left.push(scrub_pcm_sample(
                    ((phase + fm).sin() * env * 1.1).tanh() * 0.82,
                ));
            }
            right = left.clone();
        }
        // 14: Perc 2 — crisp shaker / tambourine rhythmic burst.
        14 => {
            let n = (0.12 * sr) as usize;
            left = Vec::with_capacity(n);
            let mut rng = SynthRng::new(0x5A17_000E);
            let mut prev = 0.0f32;
            for i in 0..n {
                let t = (i as f32) / sr;
                let raw = rng.next_f32();
                let hp = raw - 0.88 * prev;
                prev = raw;
                let env = (t / 0.012).min(1.0) * (-t * 32.0).exp();
                left.push(scrub_pcm_sample(hp * env * 0.72));
            }
            right = left.clone();
        }
        // 15: Riser — stereo sweeping filtered noise + rising harmonic tone.
        _ => {
            channels = 2;
            let n = (1.20 * sr) as usize;
            left = Vec::with_capacity(n);
            right = Vec::with_capacity(n);
            let mut rng = SynthRng::new(0x5A17_000F);
            let mut lp_l = 0.0f32;
            let mut lp_r = 0.0f32;
            let mut phase = 0.0f32;
            for i in 0..n {
                let t = (i as f32) / sr;
                let norm = (t / 1.20).clamp(0.0, 1.0);
                let freq = 174.614 * (1.0 + 3.0 * norm * norm);
                phase += TAU * freq / sr;
                let coeff = (0.04 + 0.55 * norm * norm).clamp(0.04, 0.7);
                let n1 = rng.next_f32();
                let n2 = rng.next_f32();
                lp_l += coeff * (n1 - lp_l);
                lp_r += coeff * (n2 - lp_r);
                let tail_fade = if norm > 0.92 {
                    ((1.0 - norm) / 0.08).clamp(0.0, 1.0)
                } else {
                    1.0
                };
                let env = norm * tail_fade * 0.70;
                let tone = phase.sin() * 0.35;
                left.push(scrub_pcm_sample((lp_l * 0.65 + tone) * env));
                right.push(scrub_pcm_sample((lp_r * 0.65 + tone) * env));
            }
        }
    }

    let frame_count = left.len();
    let duration_ms = ((frame_count as u64) * 1_000 / u64::from(STARTER_SAMPLE_RATE_HZ)) as u32;
    DecodedWav {
        sample_rate_hz: STARTER_SAMPLE_RATE_HZ,
        channels,
        frame_count,
        duration_ms,
        left,
        right,
    }
}

/// Canonical 4-bar (`64`-step) musical Rack 1 groove pattern so pressing `PLAY`
/// immediately produces a cohesive beat + bassline + chords on an empty USB stick.
pub fn starter_groove_steps() -> &'static [(u8, &'static [u8])] {
    &[
        // Kick 808: four-on-the-floor + syncopated turnaround on bar 4
        (
            0,
            &[
                0, 4, 8, 12, 16, 20, 24, 28, 32, 36, 40, 44, 48, 52, 56, 60, 62,
            ],
        ),
        // Snare: classic 2 & 4 backbeat + ghost hit
        (1, &[4, 12, 20, 28, 36, 44, 52, 60, 63]),
        // Clap: layered on 4/12 with bar 2 & 4 accent
        (2, &[12, 28, 44, 60]),
        // Closed Hat: driving 16th-note groove
        (
            3,
            &[
                0, 2, 4, 6, 8, 10, 12, 14, 16, 18, 20, 22, 24, 26, 28, 30, 32, 34, 36, 38, 40, 42,
                44, 46, 48, 50, 52, 54, 56, 58, 60,
            ],
        ),
        // Open Hat: offbeat lift (choked cleanly by Closed Hat in ChokeGroup 1!)
        (4, &[14, 30, 46, 62]),
        // Rimshot: subtle syncopation
        (5, &[7, 23, 39, 55]),
        // Sub Bass: pulsing root groove
        (8, &[0, 6, 10, 16, 22, 26, 32, 38, 42, 48, 54, 58]),
        // Acid Saw: hypnotic 303 stabs
        (9, &[2, 11, 18, 27, 34, 43, 50, 59]),
        // Rhodes Chord: warm 2-bar cadence
        (10, &[0, 32]),
        // Stab: dub offbeat punctuation
        (12, &[14, 46]),
        // Perc 1: rolling Afro/tech percussion
        (13, &[3, 19, 35, 51]),
        // Perc 2: off-step shaker
        (14, &[5, 13, 21, 29, 37, 45, 53, 61]),
    ]
}

/// Summary of loaded kit & scanned samples at boot.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct KitLoadReport {
    pub starter_pads_loaded: usize,
    pub disk_wavs_discovered: usize,
    pub disk_wavs_preloaded: usize,
    pub sample_pool_bytes: usize,
    pub disk_streamers_spawned: usize,
}

/// Initializes `AppModel` (if `populate_model_kit` is true) and `AudioEngine` with:
/// 1. The synthesized 16-pad Starter Kit in Rack 1 slots `0..16`, retaining real persistent
///    `OwnedBudgetGuard`s inside `SampleBuffer` (`try_with_arc_budget`) and populating
///    real 256-bin `waveform_peaks` on each track!
/// 2. Multi-format audio files (`WAV`, `AIFF`/`AIFC`, `FLAC`) discovered recursively in
///    `<data_dir>/samples/` (auto 32-tap Kaiser resampling to `44.1 kHz`, persistent
///    `BudgetGuard`, and Core 1 `DiskStreamer` when `>= 60 s`).
/// 3. The pre-programmed 4-bar (`64`-step) Rack 1 groove pattern in both `AppModel` and `AudioEngine`.
pub fn load_starter_kit_and_samples(
    data_dir: &Path,
    model: &mut AppModel,
    engine: &mut AudioEngine,
    budget: &Arc<MemoryBudget>,
    populate_model_kit: bool,
) -> (KitLoadReport, BTreeMap<u16, Arc<DiskStreamer>>) {
    let r0 = RackId::ZERO;
    let mut browser_entries: Vec<BrowserEntry> = Vec::new();
    let mut starter_pads_loaded = 0usize;
    let mut streamers: BTreeMap<u16, Arc<DiskStreamer>> = BTreeMap::new();
    let mut loaded_slots: BTreeMap<String, u16> = BTreeMap::new();

    // 1. Synthesize & load the 16-pad Starter Kit into Rack 1 slots 0..16 with retained BudgetGuard.
    for spec in &STARTER_KIT_SPECS {
        let idx = usize::from(spec.track_idx);
        let wav = synthesize_starter_pad(idx);
        let peaks = wav.waveform_peaks_i8();
        let frames = wav.frame_count;

        browser_entries.push(BrowserEntry::sample(
            spec.sample_id,
            spec.track_name,
            wav.duration_ms,
            wav.sample_rate_hz,
            wav.channels,
        ));

        let slot = u16::from(spec.track_idx);
        if let Ok(buf) = wav.into_sample_buffer_budgeted(Arc::clone(budget)) {
            if engine.samples.insert(slot, buf) {
                starter_pads_loaded += 1;
                loaded_slots.insert(spec.sample_id.to_owned(), slot);
            }
        }

        let track = TrackId::clamped(spec.track_idx);
        if populate_model_kit {
            engine.apply_command(RtCommand::SetTrackSampleSlot {
                rack: r0,
                track,
                sample_slot: Some(slot),
            });
        }
        engine.apply_command(RtCommand::SetTrackGain {
            rack: r0,
            track,
            gain: spec.volume,
        });
        engine.apply_command(RtCommand::SetTrackPan {
            rack: r0,
            track,
            pan: spec.pan,
        });
        engine.apply_command(RtCommand::SetTrackSends {
            rack: r0,
            track,
            send_a: spec.send_a,
            send_b: spec.send_b,
        });
        engine.apply_command(RtCommand::SetTrackChokeGroup {
            rack: r0,
            track,
            group: spec.choke_group,
        });

        // Always populate real 256-bin waveform peaks on Rack 0 tracks if missing.
        if populate_model_kit || model.track(r0, track).waveform_peaks.is_empty() {
            model.dispatch(Command::SetTrackWaveformPeaks {
                rack: r0,
                track,
                peaks: peaks.clone(),
            });
        }
        if idx == 0 && (populate_model_kit || model.wave_edit().waveform_peaks.is_empty()) {
            model.dispatch(Command::WaveEditLoadBuffer {
                rack: r0,
                track,
                total_frames: frames,
            });
            model.dispatch(Command::WaveEditSetWaveformPeaks(peaks));
        }

        if populate_model_kit {
            model.dispatch(Command::SetTrackName {
                rack: r0,
                track,
                name: spec.track_name.to_owned(),
            });
            model.dispatch(Command::SetTrackSample {
                rack: r0,
                track,
                sample_id: Some(spec.sample_id.to_owned()),
            });
            model.dispatch(Command::TrackVolume {
                rack: r0,
                track,
                volume: spec.volume,
            });
            model.dispatch(Command::TrackPan {
                rack: r0,
                track,
                pan: spec.pan,
            });
            model.dispatch(Command::TrackSendA {
                rack: r0,
                track,
                send_a: spec.send_a,
            });
            model.dispatch(Command::TrackSendB {
                rack: r0,
                track,
                send_b: spec.send_b,
            });
            model.dispatch(Command::SetTrackChokeGroup {
                rack: r0,
                track,
                choke_group: spec.choke_group,
            });
            model.dispatch(Command::SetTrackPatternLength {
                rack: r0,
                track,
                len: 64,
            });
        }
    }

    if populate_model_kit {
        model.dispatch(Command::SetProjectName("SP16:LIVE STARTER".to_owned()));
        model.dispatch(Command::SetRackName {
            rack: r0,
            name: "STARTER KIT".to_owned(),
        });
        model.dispatch(Command::SetBpmX100(12_400));
    }

    // 2. Program the 4-bar (64-step) Rack 1 groove pattern into sequencer & model.
    engine.apply_command(RtCommand::SetBpmX100(u32::from(model.bpm_x100())));
    for &(track_idx, steps) in starter_groove_steps() {
        let track = TrackId::clamped(track_idx);
        engine.apply_command(RtCommand::SetPatternLength {
            rack: r0,
            track,
            length_steps: 64,
        });
        for &step in steps {
            engine.apply_command(RtCommand::ToggleStep {
                rack: r0,
                track,
                step: StepIdx::clamped(step),
            });
            if populate_model_kit {
                model.dispatch(Command::ToggleStep {
                    rack: r0,
                    track,
                    pattern: 0,
                    step,
                });
            }
        }
    }

    // 3. Scan <data_dir>/samples/ recursively (WAV + AIFF + FLAC, max 512 entries, zero symlinks)
    //    and preload initial samples with retained BudgetGuards + 256-bin waveform peaks.
    let samples_dir = data_dir.join("samples");
    let scanned = scan_samples_dir(&samples_dir);
    let disk_wavs_discovered = scanned.len();
    let mut disk_wavs_preloaded = 0usize;

    for (idx, item) in scanned.iter().enumerate() {
        if browser_entries.len() < MAX_SCANNED_SAMPLES {
            browser_entries.push(item.entry.clone());
        }
        // Preload up to 16 user samples into Rack 2 slots (16..32) so they are immediately playable.
        if idx < TRACK_COUNT {
            if let Ok(asset) = load_audio_file_budgeted(&item.abs_path, Arc::clone(budget)) {
                let slot = (TRACK_COUNT + idx) as u16;
                if engine.samples.insert(slot, asset.buffer) {
                    disk_wavs_preloaded += 1;
                    loaded_slots.insert(item.rel_id.clone(), slot);
                    let r1 = RackId::from_const(1);
                    let t = TrackId::clamped(idx as u8);
                    if populate_model_kit {
                        engine.apply_command(RtCommand::SetTrackSampleSlot {
                            rack: r1,
                            track: t,
                            sample_slot: Some(slot),
                        });
                    }
                    if let Some(streamer) = asset.disk_streamer {
                        streamers.insert(slot, streamer);
                    }
                    if populate_model_kit || model.track(r1, t).waveform_peaks.is_empty() {
                        model.dispatch(Command::SetTrackWaveformPeaks {
                            rack: r1,
                            track: t,
                            peaks: asset.waveform_peaks,
                        });
                    }
                    if populate_model_kit {
                        model.dispatch(Command::SetTrackSample {
                            rack: r1,
                            track: t,
                            sample_id: Some(item.rel_id.clone()),
                        });
                    }
                }
            }
        }
    }

    if !populate_model_kit {
        for r_idx in 0..RACK_COUNT {
            for t_idx in 0..TRACK_COUNT {
                let rack = RackId::clamped(r_idx as u8);
                let track = TrackId::clamped(t_idx as u8);
                let Some(sample_id) = model.track(rack, track).sample_id.as_deref() else {
                    continue;
                };
                if let Some(&slot) = loaded_slots.get(sample_id) {
                    engine.apply_command(RtCommand::SetTrackSampleSlot {
                        rack,
                        track,
                        sample_slot: Some(slot),
                    });
                }
            }
        }
    }

    model.dispatch(Command::SetBrowserEntries(browser_entries));
    if populate_model_kit {
        model.mark_saved();
    }

    let report = KitLoadReport {
        starter_pads_loaded,
        disk_wavs_discovered,
        disk_wavs_preloaded,
        sample_pool_bytes: budget.used(BudgetPool::SamplePool),
        disk_streamers_spawned: streamers.len(),
    };
    (report, streamers)
}

// ============================================================================
// Hierarchical SampleBrowser (`eMMC` + `USB`), ProjectBrowser & CLAP Discovery
// ============================================================================

/// Resolves the storage root path for `SampleBrowser` (`eMMC` `<data_dir>/samples` or mounted USB).
///
/// The Pioneer stock sample tree `/mnt/emmc/PIONEER DJ SAMPLER/Samples` is ALWAYS preferred
/// read-only for `BrowserStorageRoot::Emmc` whenever present, regardless of whether
/// `<data_dir>/samples` has files. Read-only browser scanning/loading is allowed inside it;
/// `is_forbidden_pioneer_stock_path` remains enforced on every write/export/mount path.
pub fn resolve_browser_root(data_dir: &Path, root: BrowserStorageRoot) -> PathBuf {
    match root {
        BrowserStorageRoot::Emmc => {
            let stock_samples = Path::new("/mnt/emmc/PIONEER DJ SAMPLER/Samples");
            if stock_samples.is_dir() {
                return stock_samples.to_path_buf();
            }
            data_dir.join("samples")
        }
        BrowserStorageRoot::Usb => {
            for candidate in USB_STORAGE_CANDIDATE_ROOTS {
                let p = Path::new(candidate);
                if p.is_dir() {
                    return p.to_path_buf();
                }
            }
            data_dir.join("usb")
        }
    }
}

/// Returns true if `path` is a forbidden Pioneer stock-sample tree path
/// (`PIONEER DJ SAMPLER`, case-insensitive). Safe SP16 data roots
/// (`/mnt/emmc/sp16live`, `/mnt/sp16/sp16live`) remain allowed.
pub fn is_forbidden_pioneer_stock_path(path: &Path) -> bool {
    path.to_string_lossy()
        .to_lowercase()
        .contains("pioneer dj sampler")
}

/// Safely joins `rel_subpath` under `root` rejecting traversal (`..`), NUL, or symlinks.
pub fn safe_join_browser_path(root: &Path, rel_subpath: &str) -> Option<PathBuf> {
    if rel_subpath.is_empty() {
        return Some(root.to_path_buf());
    }
    if rel_subpath.contains('\0') || rel_subpath.contains('\\') || rel_subpath.starts_with('/') {
        return None;
    }
    let mut cur = root.to_path_buf();
    for seg in rel_subpath.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return None;
        }
        cur.push(seg);
        if let Ok(meta) = fs::symlink_metadata(&cur) {
            if meta.file_type().is_symlink() {
                return None;
            }
        }
    }
    Some(cur)
}

/// Scans a single hierarchical directory level (folders + WAV/AIFF/FLAC samples), applying
/// case-insensitive search filtering and deterministic sorting (`BrowserSortOrder`).
/// Strictly READ-ONLY (never creates/writes files); the Pioneer stock tree under
/// `/mnt/emmc/PIONEER DJ SAMPLER/Samples` is browsable/loadable without modifying it.
pub fn scan_browser_directory(
    data_dir: &Path,
    root: BrowserStorageRoot,
    rel_subdir: &str,
    sort: BrowserSortOrder,
    search_query: &str,
    include_starter_at_root: bool,
) -> Vec<BrowserEntry> {
    let mut out = Vec::new();
    let query_lower = search_query.trim().to_ascii_lowercase();

    if include_starter_at_root && root == BrowserStorageRoot::Emmc && rel_subdir.is_empty() {
        for spec in &STARTER_KIT_SPECS {
            let matches = query_lower.is_empty()
                || spec.track_name.to_ascii_lowercase().contains(&query_lower)
                || spec.sample_id.to_ascii_lowercase().contains(&query_lower);
            if matches {
                out.push(BrowserEntry::sample(
                    spec.sample_id,
                    spec.track_name,
                    400,
                    STARTER_SAMPLE_RATE_HZ,
                    2,
                ));
            }
        }
    }

    let base_root = resolve_browser_root(data_dir, root);
    let Some(target_dir) = safe_join_browser_path(&base_root, rel_subdir) else {
        return out;
    };
    let Ok(read_dir) = fs::read_dir(&target_dir) else {
        return out;
    };

    for entry_res in read_dir {
        if out.len() >= MAX_SCANNED_SAMPLES {
            break;
        }
        let Ok(entry) = entry_res else {
            continue;
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.is_empty()
            || name.starts_with('.')
            || name.contains('/')
            || name.contains('\\')
            || name.contains('\0')
        {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }

        let rel_id = if rel_subdir.is_empty() {
            name.clone()
        } else {
            format!("{rel_subdir}/{name}")
        };
        if !query_lower.is_empty() && !name.to_ascii_lowercase().contains(&query_lower) {
            continue;
        }

        if meta.file_type().is_dir() {
            out.push(BrowserEntry::dir(name.clone(), name.to_ascii_uppercase()));
        } else if meta.file_type().is_file() && is_supported_audio_filename(&name) {
            if let Some(info) = probe_audio_header_file(&path) {
                out.push(BrowserEntry::sample(
                    rel_id,
                    name.to_ascii_uppercase(),
                    info.duration_ms,
                    info.sample_rate_hz,
                    info.channels,
                ));
            }
        }
    }

    match sort {
        BrowserSortOrder::DirsFirst => {
            out.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.cmp(&b.name)));
        }
        BrowserSortOrder::NameAsc => out.sort_by(|a, b| a.name.cmp(&b.name)),
        BrowserSortOrder::NameDesc => out.sort_by(|a, b| b.name.cmp(&a.name)),
        BrowserSortOrder::DurationAsc => {
            out.sort_by(|a, b| {
                b.is_dir
                    .cmp(&a.is_dir)
                    .then_with(|| a.duration_ms.cmp(&b.duration_ms))
                    .then_with(|| a.name.cmp(&b.name))
            });
        }
        BrowserSortOrder::DurationDesc => {
            out.sort_by(|a, b| {
                b.is_dir
                    .cmp(&a.is_dir)
                    .then_with(|| b.duration_ms.cmp(&a.duration_ms))
                    .then_with(|| a.name.cmp(&b.name))
            });
        }
    }
    out
}

/// Scans `<projects_dir>` for `.sixteen` (v2/v1), `.prj`, and `.sp16` ZIP project entries.
pub fn scan_projects_dir(projects_dir: &Path) -> Vec<ProjectBrowserEntry> {
    let mut entries = Vec::new();
    let Ok(read_dir) = fs::read_dir(projects_dir) else {
        return entries;
    };

    for entry_res in read_dir {
        let Ok(entry) = entry_res else {
            continue;
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.is_empty() || name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        let lower = name.to_ascii_lowercase();
        let format = if meta.file_type().is_dir() && lower.ends_with(".sixteen") {
            if path.join("rack-01.cbor").is_file() {
                Some(ProjectFormat::SixteenV1)
            } else {
                Some(ProjectFormat::SixteenV2)
            }
        } else if (meta.file_type().is_file() || meta.file_type().is_dir())
            && lower.ends_with(".prj")
        {
            Some(ProjectFormat::PioneerPrj)
        } else if meta.file_type().is_file() && lower.ends_with(".sp16") {
            Some(ProjectFormat::PioneerSp16Zip)
        } else {
            None
        };

        if let Some(fmt) = format {
            let modified_unix_ms = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_millis().min(u128::from(u64::MAX)) as u64);
            let display_name = name
                .trim_end_matches(".sixteen")
                .trim_end_matches(".sp16")
                .trim_end_matches(".prj")
                .to_owned();
            entries.push(ProjectBrowserEntry {
                name: if display_name.is_empty() {
                    name.clone()
                } else {
                    display_name
                },
                path: path.to_string_lossy().into_owned(),
                format: fmt,
                modified_unix_ms,
                size_bytes: meta.len(),
            });
        }
    }

    entries.sort_by(|a, b| a.name.cmp(&b.name));
    entries
}

/// Discovered CLAP plugin entry pairing its model descriptor with its `.clap` file path and index.
#[derive(Clone, Eq, PartialEq, Debug)]
pub struct DiscoveredClapPlugin {
    pub descriptor: ClapPluginDescriptor,
    pub binary_path: PathBuf,
    pub plugin_index: u32,
}

/// Scans `plugin_dirs` using `sp16_audio::scan_clap_directory` and probes each `.clap` binary
/// out-of-process via `sp16_audio::probe_clap_out_of_process` (`TM-V3-09`).
#[allow(dead_code)]
pub fn rescan_clap_plugins(plugin_dirs: &[PathBuf]) -> (Vec<DiscoveredClapPlugin>, usize) {
    let mut ledger = ClapQuarantineLedger::new();
    let budget = MemoryBudget::new();
    rescan_clap_plugins_with_quarantine(plugin_dirs, &budget, &mut ledger)
}

pub fn rescan_clap_plugins_with_quarantine(
    plugin_dirs: &[PathBuf],
    budget: &MemoryBudget,
    ledger: &mut ClapQuarantineLedger,
) -> (Vec<DiscoveredClapPlugin>, usize) {
    let mut discovered = Vec::new();
    let mut quarantined_count = 0usize;

    for dir in plugin_dirs {
        if !dir.is_dir() {
            continue;
        }
        let bins = scan_clap_directory(dir);
        for bin in bins {
            let plugin_id = bin.path.display().to_string();
            if ledger.is_quarantined(&plugin_id) {
                quarantined_count = quarantined_count.saturating_add(1);
                continue;
            }
            match probe_clap_out_of_process(&bin.path, 3_000) {
                ClapProbeOutcome::Ok(infos) => {
                    for (idx, info) in infos.into_iter().enumerate() {
                        let kind = match info.kind {
                            AudioClapPluginKind::Instrument => ModelClapPluginKind::Instrument,
                            AudioClapPluginKind::Effect => ModelClapPluginKind::Effect,
                        };
                        let mut remote_controls: [String; CLAP_REMOTE_CONTROL_COUNT] =
                            core::array::from_fn(|k| format!("P{}", k + 1));
                        if let Some(page) = info.remote_pages.first() {
                            for (dst, src) in
                                remote_controls.iter_mut().zip(page.param_names.iter())
                            {
                                if !src.is_empty() {
                                    *dst = src.clone();
                                }
                            }
                        }
                        let desc = ClapPluginDescriptor {
                            id: info.id,
                            name: info.name,
                            vendor: info.vendor,
                            kind,
                            abi_verified: true,
                            remote_controls,
                        };
                        if desc.is_valid() {
                            discovered.push(DiscoveredClapPlugin {
                                descriptor: desc,
                                binary_path: bin.path.clone(),
                                plugin_index: idx as u32,
                            });
                        }
                    }
                }
                _ => {
                    quarantined_count = quarantined_count.saturating_add(1);
                    let _ = ledger.quarantine_plugin(
                        budget,
                        plugin_id.clone(),
                        ClapQuarantineReason::ProbeCrash,
                        0,
                    );
                }
            }
        }
    }

    (discovered, quarantined_count)
}

// ============================================================================
// Pure-Safe Linux `StorageOsBackend` (`ZERO-FLASH`, zero `MNT_DETACH`)
// ============================================================================

/// System-critical mount points the app must NEVER really remount or unmount (the
/// StorageLease only ever quiesces the SP-16 session data volume, e.g. a USB stick
/// mount; host/CI directories like `/tmp` stay bookkeeping-only for safety).
const SYSTEM_CRITICAL_MOUNTS: &[&str] = &[
    "/", "/bin", "/boot", "/dev", "/etc", "/home", "/lib", "/lib64", "/media", "/mnt", "/opt",
    "/proc", "/root", "/run", "/sbin", "/srv", "/sys", "/tmp", "/usr", "/var",
];

/// `CAP_SYS_ADMIN` bit (21) required by `mount(2)` / `umount2(2)`.
const CAP_SYS_ADMIN_BIT: u32 = 21;

/// Pure parser: returns `true` when a `/proc/self/status` `CapEff:` hex mask grants
/// `CAP_SYS_ADMIN` (bit 21). Missing/unparsable masks conservatively return `false`.
fn cap_eff_hex_has_sys_admin(cap_eff_hex: &str) -> bool {
    u64::from_str_radix(cap_eff_hex.trim(), 16)
        .map(|mask| (mask >> CAP_SYS_ADMIN_BIT) & 1 == 1)
        .unwrap_or(false)
}

/// Returns `true` when the calling process holds `CAP_SYS_ADMIN` (root on the SP-16
/// device). Unprivileged host/CI callers skip real mount syscalls gracefully, mirroring
/// the `spawn_rt_thread` non-root fallback contract.
fn caller_can_mount() -> bool {
    let Ok(status) = fs::read_to_string("/proc/self/status") else {
        return false;
    };
    status
        .lines()
        .find_map(|line| line.strip_prefix("CapEff:"))
        .is_some_and(cap_eff_hex_has_sys_admin)
}

/// Discovers the first USB Mass Storage gadget LUN sysfs file
/// (`/sys/class/udc/<udc>/lun.<N>/file`) without hardcoding any UDC controller name.
fn discover_usb_gadget_lun_file() -> Option<PathBuf> {
    let Ok(read_dir) = fs::read_dir("/sys/class/udc") else {
        return None;
    };
    for entry_res in read_dir {
        let Ok(entry) = entry_res else {
            continue;
        };
        let udc_dir = entry.path();
        let Ok(lun_read) = fs::read_dir(&udc_dir) else {
            continue;
        };
        for lun_res in lun_read {
            let Ok(lun_entry) = lun_res else {
                continue;
            };
            let name = lun_entry.file_name().to_string_lossy().into_owned();
            if !name.starts_with("lun.") {
                continue;
            }
            let lun_file = lun_entry.path().join("file");
            if lun_file.is_file() {
                return Some(lun_file);
            }
        }
    }
    None
}

/// Maps a `sp16_hal_sys::HalStatus` failure into the fail-closed `StorageLeaseError`.
fn hal_status_to_lease_error(status: HalStatus, mount_point: &str) -> StorageLeaseError {
    match status {
        HalStatus::ForbiddenPath | HalStatus::InvalidArg => StorageLeaseError::ForbiddenRawDevice,
        other => StorageLeaseError::BackendIo(format!(
            "{mount_point}: sp16_hal_sys storage helper failed ({other:?})"
        )),
    }
}

/// Safe Linux implementation of [`sp16_model::StorageOsBackend`] (`#![forbid(unsafe_code)]`).
///
/// - Verifies mount entries via `/proc/self/mountinfo`
/// - Wires the REAL `sp16_hal_sys` storage/USB C helpers from R1A:
///   `sys_sync_all` (`sync(2)`), `sys_remount_readonly` / `sys_remount_readwrite`
///   (`mount(MS_REMOUNT)`), `sys_umount_clean` (`umount2(0)`), and
///   `sys_usb_gadget_set_lun` (partition-only gadget LUN binding)
/// - Real mount syscalls execute ONLY when ALL safety gates pass: the path is an actual
///   mountinfo entry, NOT a system-critical mount, and the caller holds `CAP_SYS_ADMIN`.
///   Unprivileged host/CI runs degrade gracefully to bookkeeping (like before).
/// - Strictly rejects `force_detach_mnt_detach` (`MNT_DETACH` banned) and raw `/dev/mmcblk0`
/// - Inspects `/sys/class/udc/*/state` for live USB gadget host attachment state
#[derive(Clone, Debug, Default)]
pub struct LinuxStorageOsBackend {
    bound_lun: Option<String>,
    readonly_mounts: Vec<String>,
    unmounted_paths: Vec<String>,
}

impl LinuxStorageOsBackend {
    pub fn new() -> Self {
        Self::default()
    }

    /// Checks `/proc/self/mountinfo` to determine if `mount_point` is currently mounted.
    pub fn is_path_in_mountinfo(mount_point: &str) -> bool {
        let Ok(text) = fs::read_to_string("/proc/self/mountinfo") else {
            return false;
        };
        for line in text.lines() {
            let mut cols = line.split_whitespace();
            // mountinfo column 4 (0-indexed) is the mount point path.
            if cols.nth(4) == Some(mount_point) {
                return true;
            }
        }
        false
    }

    fn validate_mount_point(mount_point: &str) -> Result<(), StorageLeaseError> {
        if mount_point.is_empty()
            || mount_point.contains('\0')
            || mount_point.contains("..")
            || validate_device_path(mount_point).is_err()
            || is_forbidden_pioneer_stock_path(std::path::Path::new(mount_point))
        {
            return Err(StorageLeaseError::ForbiddenRawDevice);
        }
        Ok(())
    }

    /// Decides whether a real (privileged) mount mutation may run for `mount_point`:
    /// an actual mounted filesystem, outside the system-critical set, with `CAP_SYS_ADMIN`.
    fn may_really_mutate_mount(mount_point: &str) -> bool {
        !SYSTEM_CRITICAL_MOUNTS.contains(&mount_point)
            && Self::is_path_in_mountinfo(mount_point)
            && caller_can_mount()
    }
}

impl StorageOsBackend for LinuxStorageOsBackend {
    fn sync_all(&mut self) -> Result<(), StorageLeaseError> {
        // Flush ALL dirty kernel filesystem caches via the real `sync(2)` helper
        // (unprivileged-safe), then flush any open directory descriptors cleanly.
        sys_sync_all().map_err(|e| {
            StorageLeaseError::BackendIo(format!(
                "sync_all: sp16_hal_sys sys_sync_all failed ({e:?})"
            ))
        })?;
        if let Ok(dir) = File::open(".") {
            let _ = dir.sync_all();
        }
        Ok(())
    }

    fn remount_readonly(&mut self, mount_point: &str) -> Result<(), StorageLeaseError> {
        Self::validate_mount_point(mount_point)?;
        if let Ok(dir) = File::open(mount_point) {
            let _ = dir.sync_all();
        }
        if Self::may_really_mutate_mount(mount_point) {
            sys_remount_readonly(mount_point)
                .map_err(|e| hal_status_to_lease_error(e, mount_point))?;
        }
        if !self.readonly_mounts.iter().any(|m| m == mount_point) {
            self.readonly_mounts.push(mount_point.to_owned());
        }
        Ok(())
    }

    fn unmount(
        &mut self,
        mount_point: &str,
        flags: StorageUnmountFlags,
    ) -> Result<(), StorageLeaseError> {
        if flags.force_detach_mnt_detach {
            return Err(StorageLeaseError::ForbiddenMntDetach);
        }
        Self::validate_mount_point(mount_point)?;
        if let Ok(dir) = File::open(mount_point) {
            let _ = dir.sync_all();
        }
        if Self::may_really_mutate_mount(mount_point) {
            sys_umount_clean(mount_point).map_err(|e| hal_status_to_lease_error(e, mount_point))?;
        }
        if !self.unmounted_paths.iter().any(|m| m == mount_point) {
            self.unmounted_paths.push(mount_point.to_owned());
        }
        Ok(())
    }

    fn bind_usb_lun(&mut self, target: &StorageExportTarget) -> Result<(), StorageLeaseError> {
        // `StorageExportTarget::validate` enforces strict partition-scoped export safety
        // (rejecting raw `/dev/mmcblk0`, `boot0`, `boot1`, `rpmb`, `/dev/mtd*`, `/dev/ubi*`).
        if is_forbidden_pioneer_stock_path(std::path::Path::new(target.device_path())) {
            return Err(StorageLeaseError::ForbiddenRawDevice);
        }
        let validated = StorageExportTarget::validate(target.device_path())?;
        match discover_usb_gadget_lun_file() {
            Some(lun_file) => {
                // Real gadget LUN binding through the R1A C helper (which re-verifies the
                // partition-only backing filter fail-closed inside the HAL).
                let Some(lun_str) = lun_file.to_str() else {
                    self.bound_lun = Some(validated.device_path().to_owned());
                    return Ok(());
                };
                sys_usb_gadget_set_lun(lun_str, validated.device_path())
                    .map_err(|e| hal_status_to_lease_error(e, validated.device_path()))?;
                self.bound_lun = Some(validated.device_path().to_owned());
            }
            None => {
                // No USB gadget controller (host/CI): record the validated intent only.
                self.bound_lun = Some(validated.device_path().to_owned());
            }
        }
        Ok(())
    }

    fn unbind_usb_lun(&mut self) -> Result<(), StorageLeaseError> {
        if let Some(lun_file) = discover_usb_gadget_lun_file() {
            if let Some(lun_str) = lun_file.to_str() {
                // Empty backing string unbinds the gadget LUN (validated inside the HAL).
                sys_usb_gadget_set_lun(lun_str, "")
                    .map_err(|e| hal_status_to_lease_error(e, lun_str))?;
            }
        }
        self.bound_lun = None;
        Ok(())
    }

    fn remount_readwrite(&mut self, mount_point: &str) -> Result<(), StorageLeaseError> {
        Self::validate_mount_point(mount_point)?;
        if Self::may_really_mutate_mount(mount_point) {
            sys_remount_readwrite(mount_point)
                .map_err(|e| hal_status_to_lease_error(e, mount_point))?;
        }
        self.readonly_mounts.retain(|m| m != mount_point);
        self.unmounted_paths.retain(|m| m != mount_point);
        Ok(())
    }

    fn is_usb_host_configured(&self) -> bool {
        let Ok(read_dir) = fs::read_dir("/sys/class/udc") else {
            return false;
        };
        for entry_res in read_dir {
            let Ok(entry) = entry_res else {
                continue;
            };
            let state_path = entry.path().join("state");
            if let Ok(state) = fs::read_to_string(state_path) {
                if state.trim() == "configured" {
                    return true;
                }
            }
        }
        false
    }
}

/// Metadata index entry for a discovered audio sample.
#[derive(Clone, Debug, PartialEq)]
#[allow(dead_code)]
pub struct SampleMeta {
    pub path: PathBuf,
    pub name: String,
    pub size_bytes: u64,
    pub sample_rate: u32,
    pub channels: u16,
    pub frames: u64,
    pub duration_ms: u64,
    pub bpm_hint: Option<f32>,
    pub sha256_prefix: String,
}

/// Fast metadata index over a directory tree of audio samples.
#[derive(Clone, Debug, Default)]
#[allow(dead_code)]
pub struct SampleLibrary {
    entries: Vec<SampleMeta>,
}

#[allow(dead_code)]
impl SampleLibrary {
    pub fn index_dir(root: &Path) -> Self {
        let mut entries = Vec::new();
        index_dir_recursive(root, root, 0, &mut entries);
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        Self { entries }
    }

    pub fn entries(&self) -> &[SampleMeta] {
        &self.entries
    }

    pub fn find_by_name(&self, query: &str) -> Vec<&SampleMeta> {
        let q = query.to_lowercase();
        self.entries
            .iter()
            .filter(|e| e.name.to_lowercase().contains(&q))
            .collect()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[allow(dead_code)]
fn index_dir_recursive(_root: &Path, dir: &Path, depth: usize, out: &mut Vec<SampleMeta>) {
    if depth > MAX_SCAN_DEPTH {
        return;
    }
    let Ok(read_dir) = fs::read_dir(dir) else {
        return;
    };
    for entry in read_dir.flatten() {
        let path = entry.path();
        // Skip symlinks and hidden entries.
        let meta = match fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(_) => continue,
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        let name = match path.file_name().and_then(|n| n.to_str()) {
            Some(n) => n.to_owned(),
            None => continue,
        };
        if name.starts_with('.') {
            continue;
        }
        if meta.is_dir() {
            index_dir_recursive(_root, &path, depth + 1, out);
            continue;
        }
        if !meta.is_file() {
            continue;
        }
        if !is_supported_audio_filename(&name) {
            continue;
        }
        if out.len() >= MAX_SCANNED_SAMPLES {
            break;
        }

        let size_bytes = meta.len();
        let mut sample_rate = 0u32;
        let mut channels = 0u16;
        let mut frames = 0u64;
        let mut duration_ms = 0u64;

        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_lowercase())
            .unwrap_or_default();
        if ext == "wav" {
            // Read only a small header window (no full PCM decode).
            let mut buf = vec![0u8; 65536];
            if let Ok(mut f) = File::open(&path) {
                if let Ok(n) = f.read(&mut buf) {
                    buf.truncate(n);
                    if let Ok(hdr) = parse_wav_header(&buf) {
                        sample_rate = hdr.sample_rate_hz;
                        channels = hdr.channels;
                        frames = hdr.frame_count as u64;
                        duration_ms = u64::from(hdr.duration_ms);
                    }
                }
            }
        }

        // Fast SHA-256 prefix over the first chunk of the file.
        let mut prefix_buf = vec![0u8; 4096];
        let sha256_prefix = if let Ok(mut f) = File::open(&path) {
            let n = f.read(&mut prefix_buf).unwrap_or(0);
            prefix_buf.truncate(n);
            let hash = sp16_model::sha256(&prefix_buf);
            let hex = sp16_model::hash::format_hex_32(&hash);
            hex.chars().take(8).collect()
        } else {
            String::new()
        };

        let bpm_hint = None;

        out.push(SampleMeta {
            path: path.clone(),
            name,
            size_bytes,
            sample_rate,
            channels,
            frames,
            duration_ms,
            bpm_hint,
            sha256_prefix,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static WAV_TEST_SEQ: AtomicU64 = AtomicU64::new(1);

    fn encode_test_wav(format_tag: u16, channels: u16, sr: u32, bps: u16, data: &[u8]) -> Vec<u8> {
        let block_align = channels * (bps / 8);
        let byte_rate = sr * u32::from(block_align);
        let riff_size = 36u32.saturating_add(data.len() as u32);
        let mut out = Vec::with_capacity(44 + data.len());
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&riff_size.to_le_bytes());
        out.extend_from_slice(b"WAVE");
        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&format_tag.to_le_bytes());
        out.extend_from_slice(&channels.to_le_bytes());
        out.extend_from_slice(&sr.to_le_bytes());
        out.extend_from_slice(&byte_rate.to_le_bytes());
        out.extend_from_slice(&block_align.to_le_bytes());
        out.extend_from_slice(&bps.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(data);
        out
    }

    #[test]
    fn wav_decoder_handles_16_24_32_pcm_and_32_float_and_scrubs_nans() {
        let budget = MemoryBudget::new();

        // 16-bit mono PCM
        let mut pcm16 = Vec::new();
        pcm16.extend_from_slice(&16_384i16.to_le_bytes());
        pcm16.extend_from_slice(&(-32_768i16).to_le_bytes());
        let w16 = encode_test_wav(WAV_FORMAT_PCM, 1, 44_100, 16, &pcm16);
        let d16 = decode_wav_bytes(&w16, &budget);
        assert!(d16.is_ok());
        if let Ok(d) = d16 {
            assert_eq!(d.frame_count, 2);
            assert_eq!(d.channels, 1);
            assert!((d.left[0] - 0.5).abs() < 1e-3);
            assert!((d.left[1] + 1.0).abs() < 1e-3);
        }

        // 24-bit stereo PCM
        let mut pcm24 = Vec::new();
        pcm24.extend_from_slice(&[0x00, 0x00, 0x40]); // +0.5
        pcm24.extend_from_slice(&[0x00, 0x00, 0xC0]); // -0.5
        let w24 = encode_test_wav(WAV_FORMAT_PCM, 2, 48_000, 24, &pcm24);
        let d24 = decode_wav_bytes(&w24, &budget);
        assert!(d24.is_ok());
        if let Ok(d) = d24 {
            assert_eq!(d.frame_count, 1);
            assert_eq!(d.channels, 2);
            assert!((d.left[0] - 0.5).abs() < 1e-3);
            assert!((d.right[0] + 0.5).abs() < 1e-3);
        }

        // 32-bit mono PCM
        let mut pcm32 = Vec::new();
        pcm32.extend_from_slice(&1_073_741_824i32.to_le_bytes()); // +0.5
        let w32 = encode_test_wav(WAV_FORMAT_PCM, 1, 44_100, 32, &pcm32);
        let d32 = decode_wav_bytes(&w32, &budget);
        assert!(d32.is_ok());
        if let Ok(d) = d32 {
            assert!((d.left[0] - 0.5).abs() < 1e-5);
        }

        // 32-bit IEEE float stereo with NaN/Inf/subnormal scrubbing + clamp
        let mut flt32 = Vec::new();
        flt32.extend_from_slice(&f32::NAN.to_le_bytes());
        flt32.extend_from_slice(&f32::INFINITY.to_le_bytes());
        flt32.extend_from_slice(&2.5f32.to_le_bytes());
        flt32.extend_from_slice(&f32::from_bits(1).to_le_bytes());
        let wf = encode_test_wav(WAV_FORMAT_IEEE_FLOAT, 2, 44_100, 32, &flt32);
        let df = decode_wav_bytes(&wf, &budget);
        assert!(df.is_ok());
        if let Ok(d) = df {
            assert_eq!(d.left[0], 0.0);
            assert_eq!(d.right[0], 0.0);
            assert_eq!(d.left[1], 1.0);
            assert_eq!(d.right[1], 0.0);
        }

        // Reject invalid header
        assert_eq!(
            decode_wav_bytes(b"NOT_A_WAV", &budget).err(),
            Some(WavError::InvalidHeader)
        );
    }

    #[test]
    fn starter_kit_retains_persistent_budget_guards_waveform_peaks_and_scans_disk_wavs() {
        let budget = Arc::new(MemoryBudget::new());
        for pad in 0..STARTER_KIT_PAD_COUNT {
            let wav = synthesize_starter_pad(pad);
            assert!(wav.frame_count > 1_000);
            let mut peak = 0.0f32;
            for &s in wav.left.iter().chain(wav.right.iter()) {
                assert!(s.is_finite());
                assert!((-1.0..=1.0).contains(&s));
                peak = peak.max(s.abs());
            }
            assert!(peak > 0.15, "starter pad {pad} too quiet: peak={peak}");
        }

        let pid = std::process::id();
        let seq = WAV_TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("sp16_wav_scan_{pid}_{seq}"));
        let sub = dir.join("samples").join("drums");
        assert!(fs::create_dir_all(&sub).is_ok());

        let mut pcm16 = Vec::new();
        for _ in 0..128 {
            pcm16.extend_from_slice(&8_000i16.to_le_bytes());
        }
        let wav_bytes = encode_test_wav(WAV_FORMAT_PCM, 1, 48_000, 16, &pcm16);
        assert!(fs::write(sub.join("user_kick.wav"), &wav_bytes).is_ok());

        let mut model = AppModel::new();
        {
            let mut engine = AudioEngine::new();
            let (report, _streamers) =
                load_starter_kit_and_samples(&dir, &mut model, &mut engine, &budget, true);
            assert_eq!(report.starter_pads_loaded, 16);
            assert_eq!(report.disk_wavs_discovered, 1);
            assert_eq!(report.disk_wavs_preloaded, 1);
            assert!(report.sample_pool_bytes > 0);
            // Persistent BudgetGuard MUST stay active while engine.samples holds the buffers!
            assert_eq!(
                budget.used(BudgetPool::SamplePool),
                report.sample_pool_bytes
            );
            assert!(budget.total_used() >= report.sample_pool_bytes);
            assert_eq!(
                model
                    .track(RackId::ZERO, TrackId::ZERO)
                    .waveform_peaks
                    .len(),
                WAVEFORM_OVERVIEW_BINS
            );
            assert!(model.sample_browser().entries.len() >= 17);
        }
        // Dropping AudioEngine releases all SampleBuffers and returns SamplePool to 0!
        assert_eq!(budget.used(BudgetPool::SamplePool), 0);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn linux_storage_os_backend_blocks_mnt_detach_and_raw_devices() {
        let mut backend = LinuxStorageOsBackend::new();
        assert_eq!(
            backend.unmount(
                "/tmp",
                StorageUnmountFlags {
                    force_detach_mnt_detach: true,
                }
            ),
            Err(StorageLeaseError::ForbiddenMntDetach)
        );
        assert_eq!(
            backend.remount_readonly("/dev/mmcblk0"),
            Err(StorageLeaseError::ForbiddenRawDevice)
        );
        assert!(backend.sync_all().is_ok());
        assert!(backend.remount_readonly("/tmp").is_ok());
        assert!(backend
            .unmount("/tmp", StorageUnmountFlags::clean())
            .is_ok());
        if let Ok(target) = StorageExportTarget::validate("/dev/mmcblk0p1") {
            assert!(backend.bind_usb_lun(&target).is_ok());
            assert!(backend.unbind_usb_lun().is_ok());
        }
        assert!(backend.remount_readwrite("/tmp").is_ok());
    }

    #[test]
    fn linux_storage_backend_safety_gates_never_touch_system_mounts() {
        // `CAP_SYS_ADMIN` bit-21 parser: full-cap mask grants it, docker-style masks don't.
        assert!(cap_eff_hex_has_sys_admin("000001ffffffffff"));
        assert!(cap_eff_hex_has_sys_admin(" ffffffffffffffff "));
        assert!(!cap_eff_hex_has_sys_admin("00000000a80425fb"));
        assert!(!cap_eff_hex_has_sys_admin("0000000000000000"));
        assert!(!cap_eff_hex_has_sys_admin("not-hex"));
        assert!(!cap_eff_hex_has_sys_admin(""));

        // System-critical mount points are never eligible for real remount/unmount.
        for critical in ["/", "/tmp", "/usr", "/var", "/boot", "/home"] {
            assert!(SYSTEM_CRITICAL_MOUNTS.contains(&critical));
        }

        // A session data volume style mount point is outside the critical set (the actual
        // gate additionally requires mountinfo presence + CAP_SYS_ADMIN).
        assert!(!SYSTEM_CRITICAL_MOUNTS.contains(&"/mnt/usb"));

        // ZERO-FLASH partition safety stays fail-closed through the HAL error mapper.
        assert_eq!(
            hal_status_to_lease_error(HalStatus::ForbiddenPath, "/dev/mmcblk0"),
            StorageLeaseError::ForbiddenRawDevice
        );
        assert_eq!(
            hal_status_to_lease_error(HalStatus::InvalidArg, "boot0"),
            StorageLeaseError::ForbiddenRawDevice
        );
        assert!(matches!(
            hal_status_to_lease_error(HalStatus::SysError, "/mnt/usb"),
            StorageLeaseError::BackendIo(_)
        ));

        // Forbidden raw devices keep failing closed even before any HAL helper runs.
        for forbidden in ["/dev/mtd0", "/dev/mmcblk0boot0", "/dev/watchdog"] {
            assert_eq!(
                backend_probe_remount(forbidden),
                Err(StorageLeaseError::ForbiddenRawDevice)
            );
        }
    }

    fn backend_probe_remount(path: &str) -> Result<(), StorageLeaseError> {
        let mut backend = LinuxStorageOsBackend::new();
        backend.remount_readonly(path)
    }

    fn unique_test_dir(label: &str) -> PathBuf {
        let pid = std::process::id();
        let seq = WAV_TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("sp16_wav_more_{label}_{pid}_{seq}"));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn wav_header_parser_and_decoder_cover_all_layouts_errors_and_budget_caps() {
        let budget = MemoryBudget::new();

        // Header/decoder bounds and format rejections.
        assert_eq!(
            parse_wav_header(b"short").err(),
            Some(WavError::InvalidHeader)
        );
        let mut bad_riff = encode_test_wav(WAV_FORMAT_PCM, 1, 44_100, 16, &[0u8; 4]);
        bad_riff[0..4].copy_from_slice(b"JUNK");
        assert_eq!(
            parse_wav_header(&bad_riff).err(),
            Some(WavError::InvalidHeader)
        );
        let good16 = encode_test_wav(WAV_FORMAT_PCM, 1, 44_100, 16, &[0u8; 4]);
        assert!(parse_wav_header(&good16).is_ok());
        assert!(decode_wav_bytes(&good16, &budget).is_ok());

        // Zero sample rate.
        let mut zero_sr = good16.clone();
        zero_sr[24..28].copy_from_slice(&0u32.to_le_bytes());
        assert_eq!(
            parse_wav_header(&zero_sr).err(),
            Some(WavError::InvalidSampleRate)
        );

        // Unsupported channel counts (0 and 3).
        let mut zero_ch = good16.clone();
        zero_ch[22..24].copy_from_slice(&0u16.to_le_bytes());
        assert_eq!(
            parse_wav_header(&zero_ch).err(),
            Some(WavError::UnsupportedChannels(0))
        );
        let mut three_ch = good16.clone();
        three_ch[22..24].copy_from_slice(&3u16.to_le_bytes());
        assert_eq!(
            parse_wav_header(&three_ch).err(),
            Some(WavError::UnsupportedChannels(3))
        );

        // Unsupported format tags / bit depths.
        let bad_fmt = encode_test_wav(2, 1, 44_100, 16, &[0u8; 4]);
        assert_eq!(
            parse_wav_header(&bad_fmt).err(),
            Some(WavError::UnsupportedFormat {
                format_tag: 2,
                bits_per_sample: 16,
            })
        );
        let pcm8 = encode_test_wav(WAV_FORMAT_PCM, 1, 44_100, 8, &[0u8; 4]);
        assert_eq!(
            parse_wav_header(&pcm8).err(),
            Some(WavError::UnsupportedFormat {
                format_tag: WAV_FORMAT_PCM,
                bits_per_sample: 8,
            })
        );

        // Missing `data` chunk and zero-frame `data` chunk.
        let mut no_data = good16.clone();
        let len = no_data.len();
        no_data[len - 12..len - 8].copy_from_slice(b"junk");
        assert_eq!(
            parse_wav_header(&no_data).err(),
            Some(WavError::MissingDataChunk)
        );
        let zero_data = encode_test_wav(WAV_FORMAT_PCM, 1, 44_100, 16, &[]);
        assert_eq!(
            parse_wav_header(&zero_data).err(),
            Some(WavError::TruncatedData)
        );
        let mut short_fmt = good16.clone();
        short_fmt[16..20].copy_from_slice(&8u32.to_le_bytes());
        assert_eq!(
            parse_wav_header(&short_fmt).err(),
            Some(WavError::InvalidHeader)
        );

        // Odd-sized chunk before `fmt ` and `data` exercises RIFF word-alignment padding.
        let pcm16 = [0x00, 0x40, 0x00, 0x80];
        let base = encode_test_wav(WAV_FORMAT_PCM, 1, 44_100, 16, &pcm16);
        let mut odd = Vec::new();
        odd.extend_from_slice(b"RIFF");
        odd.extend_from_slice(&0u32.to_le_bytes());
        odd.extend_from_slice(b"WAVE");
        odd.extend_from_slice(b"LIST");
        odd.extend_from_slice(&3u32.to_le_bytes());
        odd.extend_from_slice(b"abc\0");
        odd.extend_from_slice(&base[12..]);
        let parsed_odd = parse_wav_header(&odd);
        assert!(parsed_odd.is_ok());
        if let Ok(info) = parsed_odd {
            assert_eq!(info.frame_count, 2);
        }
        let dec_odd = decode_wav_bytes(&odd, &budget);
        assert!(dec_odd.is_ok());
        if let Ok(d) = dec_odd {
            assert!((d.left[0] - 0.5).abs() < 1e-3);
            assert!((d.left[1] + 1.0).abs() < 1e-3);
        }

        // WAVE_FORMAT_EXTENSIBLE with PCM sub-format tag.
        let mut ext = Vec::new();
        let data_len = pcm16.len() as u32;
        ext.extend_from_slice(b"RIFF");
        ext.extend_from_slice(&(4 + 8 + 40 + 8 + data_len).to_le_bytes());
        ext.extend_from_slice(b"WAVE");
        ext.extend_from_slice(b"fmt ");
        ext.extend_from_slice(&40u32.to_le_bytes());
        ext.extend_from_slice(&WAV_FORMAT_EXTENSIBLE.to_le_bytes());
        ext.extend_from_slice(&1u16.to_le_bytes());
        ext.extend_from_slice(&44_100u32.to_le_bytes());
        ext.extend_from_slice(&(44_100u32 * 2).to_le_bytes());
        ext.extend_from_slice(&2u16.to_le_bytes());
        ext.extend_from_slice(&16u16.to_le_bytes());
        ext.extend_from_slice(&22u16.to_le_bytes()); // cbSize
        ext.extend_from_slice(&16u16.to_le_bytes()); // valid bits
        ext.extend_from_slice(&[0u8; 4]); // channel mask
        ext.extend_from_slice(&WAV_FORMAT_PCM.to_le_bytes()); // sub-format GUID tag
        ext.extend_from_slice(&[0u8; 14]);
        ext.extend_from_slice(b"data");
        ext.extend_from_slice(&data_len.to_le_bytes());
        ext.extend_from_slice(&pcm16);
        let ext_info = parse_wav_header(&ext);
        assert!(ext_info.is_ok(), "extensible parse failed: {ext_info:?}");
        if let Ok(info) = ext_info {
            assert_eq!(info.format_tag, WAV_FORMAT_PCM);
            assert_eq!(info.frame_count, 2);
        }

        // DecodedWav conversions + overview peaks.
        let wav = synthesize_starter_pad(0);
        assert_eq!(
            wav.waveform_peaks_i8().len(),
            WAVEFORM_OVERVIEW_BINS.min(wav.frame_count)
        );
        let buf = wav.clone().into_sample_buffer();
        assert!(buf.overview_peaks().len() <= WAVEFORM_OVERVIEW_BINS);
        let stereo = synthesize_starter_pad(10);
        assert_eq!(stereo.channels, 2);
        let sbuf = stereo.into_sample_buffer();
        assert!(!sbuf.overview_peaks().is_empty());

        // Panorama overview edge cases: empty input, clamped bins, frames < bins, NaN scrub.
        assert!(compute_waveform_peaks_i8(&[], &[], 256).is_empty());
        let left = [0.5f32, -0.5, f32::NAN, 2.5];
        let right = [-0.5f32, 0.5, f32::INFINITY, -2.5];
        let peaks = compute_waveform_peaks_i8(&left, &right, 0);
        assert_eq!(peaks.len(), 1);
        let many = compute_waveform_peaks_i8(&left, &right, 100_000);
        assert_eq!(many.len(), left.len());
        for &(lo, hi) in &many {
            assert!(lo <= hi);
        }
        let mixed_len = compute_waveform_peaks_i8(&left, &left[..2], 8);
        assert_eq!(mixed_len.len(), 2);

        // scrub_pcm_sample sanitizes NaN/Inf/subnormals and clamps range.
        assert_eq!(scrub_pcm_sample(f32::NAN), 0.0);
        assert_eq!(scrub_pcm_sample(f32::NEG_INFINITY), 0.0);
        assert_eq!(scrub_pcm_sample(f32::from_bits(1)), 0.0);
        assert_eq!(scrub_pcm_sample(2.0), 1.0);
        assert_eq!(scrub_pcm_sample(-2.0), -1.0);
        assert_eq!(scrub_pcm_sample(0.25), 0.25);

        // MemoryBudget cap enforcement: exhausting SamplePool blocks decode & load cleanly.
        let full_budget = Arc::new(MemoryBudget::new());
        let reserve_bytes = BudgetPool::SamplePool.ceiling_bytes();
        let held = full_budget.try_reserve(BudgetPool::SamplePool, reserve_bytes);
        assert!(held.is_ok(), "full accounting reservation should succeed");
        assert!(matches!(
            decode_wav_bytes(&good16, &full_budget),
            Err(WavError::BudgetExceeded(
                BudgetError::PoolCeilingExceeded { .. }
            ))
        ));
        let dir = unique_test_dir("budget");
        assert!(fs::create_dir_all(&dir).is_ok());
        let wav_path = dir.join("budget.wav");
        assert!(fs::write(&wav_path, &good16).is_ok());
        assert!(matches!(
            load_audio_file_budgeted(&wav_path, Arc::clone(&full_budget)),
            Err(WavError::BudgetExceeded(_))
        ));
        drop(held);
        assert_eq!(full_budget.total_used(), 0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn audio_file_loading_handles_formats_streamer_corrupt_symlinks_and_size_errors() {
        let dir = unique_test_dir("load_formats");
        assert!(fs::create_dir_all(&dir).is_ok());
        let budget = Arc::new(MemoryBudget::new());

        // 16-bit mono PCM.
        let mut mono16 = Vec::new();
        for i in 0..64 {
            let v = ((i * 500) as i16).wrapping_mul(if i % 2 == 0 { 1 } else { -1 });
            mono16.extend_from_slice(&v.to_le_bytes());
        }
        let w16 = encode_test_wav(WAV_FORMAT_PCM, 1, 44_100, 16, &mono16);
        let p16 = dir.join("mono16.wav");
        assert!(fs::write(&p16, &w16).is_ok());
        let a16 = load_audio_file_budgeted(&p16, Arc::clone(&budget));
        assert!(a16.is_ok(), "mono16 load failed: {:?}", a16.err());
        if let Ok(asset) = a16 {
            assert_eq!(asset.channels, 1);
            assert_eq!(asset.frame_count, 64);
            assert!(asset.disk_streamer.is_none());
            assert!(!asset.resampled);
            assert!(!asset.waveform_peaks.is_empty());
            assert_eq!(asset.sample_rate_hz, 44_100);
        }

        // 24-bit stereo PCM.
        let mut st24 = Vec::new();
        for i in 0..32 {
            let sample: i32 = if i % 2 == 0 { 2_000_000 } else { -2_000_000 };
            let b = sample.to_le_bytes();
            st24.extend_from_slice(&b[0..3]);
            let nb = (-sample).to_le_bytes();
            st24.extend_from_slice(&nb[0..3]);
        }
        let w24 = encode_test_wav(WAV_FORMAT_PCM, 2, 44_100, 24, &st24);
        let p24 = dir.join("stereo24.wav");
        assert!(fs::write(&p24, &w24).is_ok());
        let a24 = load_audio_file_budgeted(&p24, Arc::clone(&budget));
        assert!(a24.is_ok(), "stereo24 load failed: {:?}", a24.err());
        if let Ok(asset) = a24 {
            assert_eq!(asset.channels, 2);
            assert_eq!(asset.frame_count, 32);
        }

        // 32-bit IEEE float stereo with NaN/Inf.
        let mut stf = Vec::new();
        for i in 0..32 {
            let l = if i == 0 {
                f32::NAN
            } else if i == 1 {
                f32::INFINITY
            } else {
                0.25
            };
            stf.extend_from_slice(&l.to_le_bytes());
            stf.extend_from_slice(&(-0.25f32).to_le_bytes());
        }
        let wf = encode_test_wav(WAV_FORMAT_IEEE_FLOAT, 2, 44_100, 32, &stf);
        let pf = dir.join("stereof32.wav");
        assert!(fs::write(&pf, &wf).is_ok());
        let af = load_audio_file_budgeted(&pf, Arc::clone(&budget));
        assert!(af.is_ok(), "stereo f32 load failed: {:?}", af.err());
        if let Ok(asset) = af {
            assert_eq!(asset.channels, 2);
            assert_eq!(asset.frame_count, 32);
        }

        // Corrupt / truncated WAVs are rejected cleanly.
        let corrupt = dir.join("corrupt.wav");
        assert!(fs::write(&corrupt, b"RIFF\x24\x00\x00\x00WAVEjunk").is_ok());
        assert_eq!(
            load_audio_file_budgeted(&corrupt, Arc::clone(&budget)).err(),
            Some(WavError::InvalidHeader)
        );
        let truncated = dir.join("truncated.wav");
        let mut trunc_bytes = w16.clone();
        trunc_bytes.truncate(20);
        assert!(fs::write(&truncated, &trunc_bytes).is_ok());
        assert_eq!(
            load_audio_file_budgeted(&truncated, Arc::clone(&budget)).err(),
            Some(WavError::InvalidHeader)
        );

        // Missing path / directory / symlink.
        assert_eq!(
            load_audio_file_budgeted(&dir.join("missing.wav"), Arc::clone(&budget)).err(),
            Some(WavError::Io)
        );
        assert_eq!(
            load_audio_file_budgeted(&dir, Arc::clone(&budget)).err(),
            Some(WavError::Io)
        );
        let link = dir.join("link.wav");
        std::os::unix::fs::symlink(&p16, &link).ok();
        assert_eq!(
            load_audio_file_budgeted(&link, Arc::clone(&budget)).err(),
            Some(WavError::SymlinkNotAllowed)
        );

        // Oversized sparse file triggers MAX_AUDIO_FILE_BYTES rejection.
        let huge = dir.join("huge.wav");
        if let Ok(f) = File::create(&huge) {
            assert!(f.set_len((MAX_AUDIO_FILE_BYTES as u64) + 1).is_ok());
        }
        assert_eq!(
            load_audio_file_budgeted(&huge, Arc::clone(&budget)).err(),
            Some(WavError::FileTooLarge)
        );

        // >= 60 s WAV spawns Core 1 DiskStreamer and keeps only a compact head buffer.
        let frames = sp16_audio::DISK_STREAM_THRESHOLD_FRAMES;
        let mut long_pcm = vec![0u8; frames * 2];
        for (i, chunk) in long_pcm.chunks_exact_mut(2).enumerate() {
            let v = if i % 2 == 0 { 8_000i16 } else { -8_000i16 };
            chunk.copy_from_slice(&v.to_le_bytes());
        }
        let long_wav = encode_test_wav(WAV_FORMAT_PCM, 1, 44_100, 16, &long_pcm);
        let long_path = dir.join("long60.wav");
        assert!(fs::write(&long_path, &long_wav).is_ok());
        let long_asset = load_audio_file_budgeted(&long_path, Arc::clone(&budget));
        assert!(
            long_asset.is_ok(),
            "long wav load failed: {:?}",
            long_asset.err()
        );
        if let Ok(asset) = long_asset {
            assert_eq!(asset.frame_count, frames);
            assert!(asset.duration_ms >= 60_000);
            assert!(
                asset.disk_streamer.is_some(),
                ">= 60 s WAV must spawn DiskStreamer"
            );
            assert!(
                asset.buffer.is_disk_streamed() && asset.buffer.disk_streamer().is_some(),
                ">= 60 s WAV must attach DiskStreamer to SampleBuffer"
            );
            assert_eq!(
                asset.buffer.head_len(),
                sp16_audio::DEFAULT_STREAM_RING_FRAMES.min(frames)
            );
        }

        // Dropping the budgeted asset releases accounted SamplePool bytes.
        drop(budget);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn scanning_browser_projects_and_probes_skip_corrupt_symlinks_and_traversal() {
        let dir = unique_test_dir("scan_browser");
        let samples = dir.join("samples");
        let nested = samples.join("drums").join("kit");
        assert!(fs::create_dir_all(&nested).is_ok());

        // Supported extension filter (case-insensitive).
        for (name, expected) in [
            ("a.WAV", true),
            ("b.aif", true),
            ("c.aiff", true),
            ("d.aifc", true),
            ("e.FLAC", true),
            ("skip.txt", false),
            ("noext", false),
        ] {
            assert_eq!(is_supported_audio_filename(name), expected, "name={name}");
        }

        // Small valid WAV for header probing.
        let pcm = [0x00, 0x40, 0x00, 0xC0, 0x00, 0x40, 0x00, 0xC0];
        let wav = encode_test_wav(WAV_FORMAT_PCM, 1, 44_100, 16, &pcm);
        let valid_nested = nested.join("snare.wav");
        assert!(fs::write(&valid_nested, &wav).is_ok());
        let valid_root = samples.join("kick.WAV");
        assert!(fs::write(&valid_root, &wav).is_ok());
        let corrupt = samples.join("corrupt.wav");
        assert!(fs::write(&corrupt, b"not-a-wav").is_ok());
        let txt = samples.join("notes.txt");
        assert!(fs::write(&txt, b"hello").is_ok());
        let hidden = samples.join(".hidden.wav");
        assert!(fs::write(&hidden, &wav).is_ok());

        // Symlink to a valid wav and a symlinked directory must both be skipped.
        let symlink_file = samples.join("link.wav");
        std::os::unix::fs::symlink(&valid_root, &symlink_file).ok();
        let symlink_dir = samples.join("linkdir");
        std::os::unix::fs::symlink(&nested, &symlink_dir).ok();

        // Large (> 4 KiB) WAV exercises `probe_large_wav_header`.
        let large_frames = 3_000usize;
        let mut large_pcm = Vec::with_capacity(large_frames * 2);
        for i in 0..large_frames {
            let v = if i % 2 == 0 { 4_096i16 } else { -4_096i16 };
            large_pcm.extend_from_slice(&v.to_le_bytes());
        }
        let large_wav = encode_test_wav(WAV_FORMAT_PCM, 2, 48_000, 16, &large_pcm);
        let large_path = samples.join("large.wav");
        assert!(fs::write(&large_path, &large_wav).is_ok());

        // Minimal FLAC STREAMINFO probe.
        let mut flac = vec![0u8; 64];
        flac[0..4].copy_from_slice(b"fLaC");
        flac[4] = 0x00;
        let sr: u32 = 44_100;
        flac[18] = ((sr >> 12) & 0xFF) as u8;
        flac[19] = ((sr >> 4) & 0xFF) as u8;
        flac[20] = (((sr & 0x0F) << 4) as u8) | 0x02; // 2 channels
        flac[24] = ((sr >> 8) & 0xFF) as u8;
        flac[25] = (sr & 0xFF) as u8;
        let flac_path = samples.join("pad.flac");
        assert!(fs::write(&flac_path, &flac).is_ok());
        let flac_meta = probe_audio_header_file(&flac_path);
        assert!(flac_meta.is_some(), "flac probe failed");
        if let Some(meta) = flac_meta {
            assert_eq!(meta.sample_rate_hz, 44_100);
            assert_eq!(meta.channels, 2);
            assert_eq!(meta.duration_ms, 1_000);
        }

        // Minimal AIFF COMM probe.
        let mut aiff = Vec::new();
        aiff.extend_from_slice(b"FORM");
        aiff.extend_from_slice(&(4u32 + 8 + 18).to_be_bytes());
        aiff.extend_from_slice(b"AIFF");
        aiff.extend_from_slice(b"COMM");
        aiff.extend_from_slice(&18u32.to_be_bytes());
        aiff.extend_from_slice(&2u16.to_be_bytes());
        aiff.extend_from_slice(&44_100u32.to_be_bytes());
        aiff.extend_from_slice(&16u16.to_be_bytes());
        aiff.extend_from_slice(&0x400Eu16.to_be_bytes());
        aiff.extend_from_slice(&(u64::from(44_100u32) << 48).to_be_bytes());
        let aiff_path = samples.join("hat.aiff");
        assert!(fs::write(&aiff_path, &aiff).is_ok());
        let aiff_meta = probe_audio_header_file(&aiff_path);
        assert!(aiff_meta.is_some(), "aiff probe failed");
        if let Some(meta) = aiff_meta {
            assert_eq!(meta.channels, 2);
            assert_eq!(meta.sample_rate_hz, 44_100);
            assert_eq!(meta.duration_ms, 1_000);
        }

        // Unsupported/symlink probes return None.
        assert!(probe_audio_header_file(&txt).is_none());
        assert!(probe_audio_header_file(&symlink_file).is_none());
        assert!(probe_audio_header_file(&dir.join("missing.wav")).is_none());

        let scanned = scan_samples_dir(&samples);
        let ids: Vec<&str> = scanned.iter().map(|s| s.rel_id.as_str()).collect();
        assert!(ids.contains(&"kick.WAV"));
        assert!(ids.contains(&"drums/kit/snare.wav"));
        assert!(ids.contains(&"large.wav"));
        assert!(ids.contains(&"pad.flac"));
        assert!(ids.contains(&"hat.aiff"));
        assert!(!ids.iter().any(|id| id.contains("corrupt")));
        assert!(!ids.iter().any(|id| id.contains("link")));
        assert!(!ids.iter().any(|id| id.contains("notes")));
        assert!(!ids.iter().any(|id| id.contains("hidden")));
        assert!(scan_samples_dir(&valid_root).is_empty());
        assert!(scan_samples_dir(&dir.join("missing")).is_empty());

        // Safe browser path joining.
        assert_eq!(safe_join_browser_path(&samples, ""), Some(samples.clone()));
        assert_eq!(
            safe_join_browser_path(&samples, "drums/kit"),
            Some(nested.clone())
        );
        for bad in [
            "../etc",
            "/abs",
            "drums//kit",
            "drums/./kit",
            "drums/..",
            "a\\b",
            "a\0b",
        ] {
            assert!(
                safe_join_browser_path(&samples, bad).is_none(),
                "unsafe path '{bad}' must be rejected"
            );
        }
        assert!(safe_join_browser_path(&samples, "linkdir").is_none());
        assert!(safe_join_browser_path(&samples, "link.wav").is_none());

        // Browser directory scans with search/sort/starter entries.
        let starter = scan_browser_directory(
            &dir,
            BrowserStorageRoot::Emmc,
            "",
            BrowserSortOrder::DirsFirst,
            "",
            true,
        );
        assert!(starter.len() >= STARTER_KIT_PAD_COUNT);
        let filtered = scan_browser_directory(
            &dir,
            BrowserStorageRoot::Emmc,
            "",
            BrowserSortOrder::NameAsc,
            "kick 808",
            true,
        );
        assert!(!filtered.is_empty());
        assert!(filtered
            .iter()
            .all(|e| e.name.to_ascii_lowercase().contains("kick 808") || e.name.is_empty()));
        let root_entries = scan_browser_directory(
            &dir,
            BrowserStorageRoot::Emmc,
            "",
            BrowserSortOrder::DirsFirst,
            "",
            false,
        );
        assert!(root_entries.iter().any(|e| e.name == "DRUMS" && e.is_dir));
        for order in [
            BrowserSortOrder::NameAsc,
            BrowserSortOrder::NameDesc,
            BrowserSortOrder::DurationAsc,
            BrowserSortOrder::DurationDesc,
        ] {
            let listed =
                scan_browser_directory(&dir, BrowserStorageRoot::Emmc, "", order, "", false);
            assert!(!listed.is_empty());
        }
        // Traversal subdir returns empty (starter suppressed when include_starter is false).
        assert!(scan_browser_directory(
            &dir,
            BrowserStorageRoot::Emmc,
            "../escape",
            BrowserSortOrder::NameAsc,
            "",
            false,
        )
        .is_empty());
        // EMMC root resolution.
        assert_eq!(
            resolve_browser_root(&dir, BrowserStorageRoot::Emmc),
            samples.clone()
        );
        let usb_root = resolve_browser_root(&dir, BrowserStorageRoot::Usb);
        assert!(usb_root == dir.join("usb") || usb_root.is_dir());

        // Project browser scanning: .sixteen v1/v2, .prj, .sp16, hidden and symlink filtering.
        let projects = dir.join("projects");
        assert!(fs::create_dir_all(projects.join("alpha.sixteen")).is_ok());
        assert!(fs::create_dir_all(projects.join("beta.sixteen")).is_ok());
        assert!(fs::write(projects.join("alpha.sixteen").join("rack-01.cbor"), b"x").is_ok());
        assert!(fs::write(projects.join("live.prj"), b"x").is_ok());
        assert!(fs::write(projects.join("pack.sp16"), b"x").is_ok());
        assert!(fs::write(projects.join(".hidden.prj"), b"x").is_ok());
        assert!(fs::write(projects.join("ignore.txt"), b"x").is_ok());
        let link_prj = projects.join("link.prj");
        std::os::unix::fs::symlink(projects.join("live.prj"), &link_prj).ok();

        let listed_projects = scan_projects_dir(&projects);
        let names: Vec<&str> = listed_projects.iter().map(|e| e.name.as_str()).collect();
        assert!(names.contains(&"alpha"));
        assert!(names.contains(&"beta"));
        assert!(names.contains(&"live"));
        assert!(names.contains(&"pack"));
        assert!(!names.contains(&".hidden"));
        assert!(!names.contains(&"ignore"));
        assert!(!names.contains(&"link"));
        for entry in &listed_projects {
            match entry.name.as_str() {
                "alpha" => assert_eq!(entry.format, ProjectFormat::SixteenV1),
                "beta" => assert_eq!(entry.format, ProjectFormat::SixteenV2),
                "live" => assert_eq!(entry.format, ProjectFormat::PioneerPrj),
                "pack" => assert_eq!(entry.format, ProjectFormat::PioneerSp16Zip),
                _ => {}
            }
        }
        assert!(scan_projects_dir(&dir.join("no_projects")).is_empty());

        // Starter kit loading with > 16 valid samples only preloads first 16 and skips corrupt.
        let kit_root = unique_test_dir("kit_many");
        let kit_samples = kit_root.join("samples");
        assert!(fs::create_dir_all(&kit_samples).is_ok());
        for i in 0..18 {
            let p = kit_samples.join(format!("sample_{i:02}.wav"));
            assert!(fs::write(&p, &wav).is_ok());
        }
        assert!(fs::write(kit_samples.join("bad.wav"), b"bad").is_ok());
        let kit_budget = Arc::new(MemoryBudget::new());
        let mut model = AppModel::new();
        {
            let mut engine = AudioEngine::new();
            let (report, _streamers) = load_starter_kit_and_samples(
                &kit_root,
                &mut model,
                &mut engine,
                &kit_budget,
                false,
            );
            assert_eq!(report.starter_pads_loaded, 16);
            assert_eq!(report.disk_wavs_discovered, 18);
            assert_eq!(report.disk_wavs_preloaded, 16);
            assert_eq!(report.disk_streamers_spawned, 0);
        }
        assert_eq!(kit_budget.used(BudgetPool::SamplePool), 0);

        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&kit_root);
    }

    #[test]
    fn s01_14_parse_wav_header_rejects_zero_or_undersized_block_align() {
        let budget = MemoryBudget::new();
        let pcm = [0u8; 16];
        let valid = encode_test_wav(WAV_FORMAT_PCM, 2, 44_100, 16, &pcm);
        assert!(parse_wav_header(&valid).is_ok());
        assert!(decode_wav_bytes(&valid, &budget).is_ok());

        let mut zero_align = valid.clone();
        zero_align[32..34].copy_from_slice(&0u16.to_le_bytes());
        assert_eq!(
            parse_wav_header(&zero_align).err(),
            Some(WavError::InvalidHeader)
        );

        let mut small_align = valid.clone();
        small_align[32..34].copy_from_slice(&2u16.to_le_bytes());
        assert_eq!(
            parse_wav_header(&small_align).err(),
            Some(WavError::InvalidHeader)
        );
    }

    #[test]
    fn s01_02_03_long_wav_attaches_disk_streamer_and_budget_fails_closed() {
        let dir = unique_test_dir("long_streamer_budget");
        assert!(fs::create_dir_all(&dir).is_ok());
        let frames = sp16_audio::DISK_STREAM_THRESHOLD_FRAMES;
        let mut long_pcm = vec![0u8; frames * 2];
        for (i, chunk) in long_pcm.chunks_exact_mut(2).enumerate() {
            let v = if i % 2 == 0 { 6_000i16 } else { -6_000i16 };
            chunk.copy_from_slice(&v.to_le_bytes());
        }
        let long_wav = encode_test_wav(WAV_FORMAT_PCM, 1, 44_100, 16, &long_pcm);
        let long_path = dir.join("long60_stream.wav");
        assert!(fs::write(&long_path, &long_wav).is_ok());

        // Budget exhaustion must fail closed before decoding or spawning DiskStreamer.
        let tight_budget = Arc::new(MemoryBudget::new());
        let reserve_bytes = BudgetPool::SamplePool.ceiling_bytes() - 1024;
        let held = tight_budget.try_reserve(BudgetPool::SamplePool, reserve_bytes);
        assert!(held.is_ok());
        assert!(matches!(
            load_audio_file_budgeted(&long_path, Arc::clone(&tight_budget)),
            Err(WavError::BudgetExceeded(_))
        ));
        assert_eq!(
            tight_budget.used(BudgetPool::SamplePool),
            reserve_bytes,
            "failed preflight must not leak or reserve SamplePool bytes"
        );
        drop(held);

        let budget = Arc::new(MemoryBudget::new());
        let loaded = load_audio_file_budgeted(&long_path, Arc::clone(&budget));
        assert!(loaded.is_ok(), "long wav failed: {:?}", loaded.err());
        if let Ok(asset) = loaded {
            assert!(asset.buffer.is_disk_streamed());
            assert!(asset.buffer.disk_streamer().is_some());
            assert!(asset.disk_streamer.is_some());
        }
        drop(budget);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn s01_05_reload_resolves_saved_sample_ids_without_scan_order_overwrite() {
        let dir = unique_test_dir("reload_saved_wiring");
        let samples = dir.join("samples");
        assert!(fs::create_dir_all(&samples).is_ok());
        let pcm = vec![0u8; 64 * 2];
        let wav = encode_test_wav(WAV_FORMAT_PCM, 1, 44_100, 16, &pcm);
        assert!(fs::write(samples.join("a.wav"), &wav).is_ok());
        assert!(fs::write(samples.join("b.wav"), &wav).is_ok());

        let r0 = RackId::ZERO;
        let t0 = TrackId::ZERO;
        let t2 = TrackId::from_const(2);
        let r1 = RackId::from_const(1);
        let t1 = TrackId::from_const(1);
        let mut model = AppModel::new();
        model.dispatch(Command::SetTrackSample {
            rack: r0,
            track: t0,
            sample_id: Some("b.wav".to_owned()),
        });
        model.dispatch(Command::SetTrackSample {
            rack: r1,
            track: t1,
            sample_id: Some("a.wav".to_owned()),
        });

        let mut engine = AudioEngine::new();
        let budget = Arc::new(MemoryBudget::new());
        let (report, _streamers) =
            load_starter_kit_and_samples(&dir, &mut model, &mut engine, &budget, false);
        assert_eq!(report.disk_wavs_discovered, 2);
        assert_eq!(report.disk_wavs_preloaded, 2);
        assert_eq!(engine.track_config(r0, t0).sample_slot, Some(17));
        assert_eq!(engine.track_config(r1, t1).sample_slot, Some(16));
        assert_ne!(
            engine.track_config(r0, t2).sample_slot,
            Some(16),
            "scan order must not overwrite unsaved track wiring"
        );
        drop(engine);
        assert_eq!(budget.used(BudgetPool::SamplePool), 0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn clap_rescan_with_quarantine_skips_quarantined_and_records_failed_probes() {
        let dir = unique_test_dir("clap_rescan");
        assert!(fs::create_dir_all(&dir).is_ok());
        let alpha = dir.join("alpha.clap");
        let beta = dir.join("beta.clap");
        let ignored = dir.join("notes.txt");
        assert!(fs::write(&alpha, b"fake clap alpha").is_ok());
        assert!(fs::write(&beta, b"fake clap beta").is_ok());
        assert!(fs::write(&ignored, b"not a plugin").is_ok());

        let budget = MemoryBudget::new();
        let mut ledger = ClapQuarantineLedger::new();
        let alpha_id = alpha.display().to_string();
        let beta_id = beta.display().to_string();
        assert!(ledger
            .quarantine_plugin(
                &budget,
                alpha_id.clone(),
                ClapQuarantineReason::ProbeCrash,
                0
            )
            .is_ok());

        let dirs = vec![dir.clone(), dir.join("missing_dir")];
        let (plugins, quarantined) =
            rescan_clap_plugins_with_quarantine(&dirs, &budget, &mut ledger);

        // Pre-quarantined plugin is skipped and never surfaces as accepted.
        assert!(ledger.is_quarantined(&alpha_id));
        assert!(!plugins.iter().any(|p| p.binary_path == alpha));
        // Non-.clap files are never scanned.
        assert!(!plugins
            .iter()
            .any(|p| p.binary_path.file_name() == ignored.file_name()));
        if let Some(accepted) = plugins.iter().find(|p| p.binary_path == beta) {
            // If the probe helper accepts beta, only alpha was quarantined.
            assert_eq!(quarantined, 1);
            assert!(accepted.descriptor.abi_verified);
            assert_eq!(accepted.plugin_index, 0);
        } else {
            // Default unit-test harness rejects --clap-probe, so beta is quarantined too.
            assert_eq!(quarantined, 2);
            assert!(ledger.is_quarantined(&beta_id));
        }
        assert_eq!(ledger.total_charged_bytes(), 0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn index_dir_recursive_indexes_audio_filters_hidden_symlinks_and_depth() {
        let dir = unique_test_dir("index_recursive");
        let root = dir.join("root");
        let sub = root.join("sub");
        let hidden = root.join(".hidden");
        assert!(fs::create_dir_all(&sub).is_ok());
        assert!(fs::create_dir_all(&hidden).is_ok());

        let mut pcm = Vec::new();
        for i in 0..64i16 {
            pcm.extend_from_slice(&(i * 100).to_le_bytes());
        }
        let wav_bytes = encode_test_wav(WAV_FORMAT_PCM, 1, 48_000, 16, &pcm);
        let a_wav = root.join("a.wav");
        assert!(fs::write(&a_wav, &wav_bytes).is_ok());
        assert!(fs::write(sub.join("b.wav"), &wav_bytes).is_ok());
        assert!(fs::write(root.join("broken.wav"), b"not a wav").is_ok());
        assert!(fs::write(root.join("tone.flac"), b"fLaC fake payload").is_ok());
        assert!(fs::write(root.join("notes.txt"), b"ignore me").is_ok());
        assert!(fs::write(root.join(".hidden.wav"), &wav_bytes).is_ok());
        assert!(fs::write(hidden.join("secret.wav"), &wav_bytes).is_ok());
        let link = root.join("link.wav");
        let _ = std::os::unix::fs::symlink(&a_wav, &link);

        let mut deep = root.clone();
        for i in 0..12 {
            deep = deep.join(format!("level{i}"));
        }
        assert!(fs::create_dir_all(&deep).is_ok());
        assert!(fs::write(deep.join("too_deep.wav"), &wav_bytes).is_ok());

        let mut out = Vec::new();
        index_dir_recursive(&root, &root, 0, &mut out);
        let names: Vec<&str> = out.iter().map(|m| m.name.as_str()).collect();
        assert!(names.contains(&"a.wav"));
        assert!(names.contains(&"b.wav"));
        assert!(names.contains(&"broken.wav"));
        assert!(names.contains(&"tone.flac"));
        assert!(!names.contains(&".hidden.wav"));
        assert!(!names.contains(&"secret.wav"));
        assert!(!names.contains(&"notes.txt"));
        assert!(!names.contains(&"link.wav"));
        assert!(!names.contains(&"too_deep.wav"));

        let a_meta = out.iter().find(|m| m.name == "a.wav");
        assert!(a_meta.is_some());
        if let Some(m) = a_meta {
            assert_eq!(m.path, a_wav);
            assert_eq!(m.size_bytes, wav_bytes.len() as u64);
            assert_eq!(m.sample_rate, 48_000);
            assert_eq!(m.channels, 1);
            assert_eq!(m.frames, 64);
            assert!(m.duration_ms > 0);
            assert_eq!(m.bpm_hint, None);
            assert_eq!(m.sha256_prefix.len(), 8);
            assert!(m.sha256_prefix.chars().all(|c| c.is_ascii_hexdigit()));
        }
        let flac_meta = out.iter().find(|m| m.name == "tone.flac");
        assert!(flac_meta.is_some());
        if let Some(m) = flac_meta {
            assert_eq!(m.sample_rate, 0);
            assert_eq!(m.channels, 0);
            assert_eq!(m.frames, 0);
            assert_eq!(m.duration_ms, 0);
            assert_eq!(m.sha256_prefix.len(), 8);
        }
        let broken_meta = out.iter().find(|m| m.name == "broken.wav");
        assert!(broken_meta.is_some());
        if let Some(m) = broken_meta {
            assert_eq!(m.sample_rate, 0);
            assert_eq!(m.channels, 0);
            assert_eq!(m.frames, 0);
        }

        // Explicit depth guard and unreadable/missing directory return empty.
        let mut depth_out = Vec::new();
        index_dir_recursive(&root, &root, MAX_SCAN_DEPTH + 1, &mut depth_out);
        assert!(depth_out.is_empty());
        let mut missing_out = Vec::new();
        index_dir_recursive(&root, &root.join("missing_dir"), 0, &mut missing_out);
        assert!(missing_out.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn probe_wav_header_file_accepts_36_mib_sparse_wav() {
        use std::io::Write;

        let dir = std::env::temp_dir().join(format!("sp16_probe_36mib_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        assert!(fs::create_dir_all(&dir).is_ok());

        let total_len: u64 = 36 * 1024 * 1024;
        let data_len: u32 = (total_len - 44) as u32;
        let riff_size: u32 = (total_len - 8) as u32;
        let sample_rate: u32 = 44_100;
        let channels: u16 = 2;
        let bits_per_sample: u16 = 16;
        let block_align: u16 = channels * (bits_per_sample / 8);
        let byte_rate: u32 = sample_rate * u32::from(block_align);

        let mut hdr = [0u8; 44];
        hdr[0..4].copy_from_slice(b"RIFF");
        hdr[4..8].copy_from_slice(&riff_size.to_le_bytes());
        hdr[8..12].copy_from_slice(b"WAVE");
        hdr[12..16].copy_from_slice(b"fmt ");
        hdr[16..20].copy_from_slice(&16u32.to_le_bytes());
        hdr[20..22].copy_from_slice(&WAV_FORMAT_PCM.to_le_bytes());
        hdr[22..24].copy_from_slice(&channels.to_le_bytes());
        hdr[24..28].copy_from_slice(&sample_rate.to_le_bytes());
        hdr[28..32].copy_from_slice(&byte_rate.to_le_bytes());
        hdr[32..34].copy_from_slice(&block_align.to_le_bytes());
        hdr[34..36].copy_from_slice(&bits_per_sample.to_le_bytes());
        hdr[36..40].copy_from_slice(b"data");
        hdr[40..44].copy_from_slice(&data_len.to_le_bytes());

        let wav_path = dir.join("stem_36mib.wav");
        let file = File::create(&wav_path);
        assert!(file.is_ok());
        if let Ok(mut f) = file {
            assert!(f.write_all(&hdr).is_ok());
            assert!(f.set_len(total_len).is_ok());
        }

        let probed = probe_wav_header_file(&wav_path);
        assert!(
            probed.is_some(),
            "36 MiB WAV should pass probe_wav_header_file"
        );
        if let Some(info) = probed {
            assert_eq!(info.sample_rate_hz, sample_rate);
            assert_eq!(info.channels, channels);
            assert_eq!(info.bits_per_sample, bits_per_sample);
            assert_eq!(info.data_len, data_len as usize);
            assert_eq!(
                info.frame_count,
                (data_len as usize) / usize::from(block_align)
            );
        }

        // Above MAX_AUDIO_FILE_BYTES (64 MiB) must still be rejected.
        let oversized_path = dir.join("stem_over64mib.wav");
        if let Ok(mut f) = File::create(&oversized_path) {
            assert!(f.write_all(&hdr).is_ok());
            assert!(f.set_len((MAX_AUDIO_FILE_BYTES as u64) + 1).is_ok());
        }
        assert!(probe_wav_header_file(&oversized_path).is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn d03_symlink_audio_files_rejected_by_load_and_both_probes() {
        let seq = WAV_TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "sp16_wav_d03_symlink_{}_{}",
            std::process::id(),
            seq
        ));
        let _ = fs::remove_dir_all(&dir);
        assert!(fs::create_dir_all(&dir).is_ok());

        let mut pcm16 = Vec::new();
        for _ in 0..64 {
            pcm16.extend_from_slice(&4_000i16.to_le_bytes());
        }
        let wav_bytes = encode_test_wav(WAV_FORMAT_PCM, 1, 44_100, 16, &pcm16);
        let real_wav = dir.join("real.wav");
        let link_wav = dir.join("link.wav");
        assert!(fs::write(&real_wav, &wav_bytes).is_ok());
        assert!(std::os::unix::fs::symlink(&real_wav, &link_wav).is_ok());

        // Sanity: the real non-symlink target is accepted by all three paths.
        assert!(probe_wav_header_file(&real_wav).is_some());
        assert!(probe_audio_header_file(&real_wav).is_some());
        assert!(load_audio_file_budgeted(&real_wav, Arc::new(MemoryBudget::new())).is_ok());

        // All three must reject the symlink (O_NOFOLLOW closes the TOCTOU window).
        let budget = Arc::new(MemoryBudget::new());
        assert_eq!(
            load_audio_file_budgeted(&link_wav, budget).err(),
            Some(WavError::SymlinkNotAllowed)
        );
        assert!(probe_audio_header_file(&link_wav).is_none());
        assert!(probe_wav_header_file(&link_wav).is_none());

        let _ = fs::remove_dir_all(&dir);
    }
}
