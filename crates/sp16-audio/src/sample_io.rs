//! Clean-room multi-format sample I/O codecs, Kaiser-windowed sinc resampler to `44,100 Hz`,
//! `WavFileWriter` (`16`/`24`/`32f`), and offline Stem Renderer (`render_offline_stems`).
//!
//! Supported formats (100% pure Rust, zero external crates, zero `unwrap`/`expect`/`panic!`):
//! - **WAV** (`RIFF`/`WAVE`): U8, S16, S24, S32, F32, F64, `WAVE_FORMAT_EXTENSIBLE`, mono/stereo/multichannel.
//! - **AIFF / AIFC** (`FORM`/`AIFF` & `AIFC`): exact 80-bit IEEE-754 extended sample rate,
//!   BE PCM 8/16/24/32, `NONE`, `sowt` (LE PCM), `fl32`/`FL32`, `fl64`/`FL64`.
//! - **FLAC (RFC 9639)**: `STREAMINFO`, `CONSTANT`, `VERBATIM`, `FIXED` (orders `0..=4`),
//!   `LPC` (orders `1..=32`), Rice method `0`/`1` + escape, `LeftSide`/`RightSide`/`MidSide`,
//!   wasted bits, CRC-8 frame header & CRC-16 frame integrity checks.
//! - Automatic **Kaiser-windowed sinc** (`beta = 6.5`, 32-tap) resampling to `44,100 Hz`
//!   so `48 kHz` / `96 kHz` / `22.05 kHz` files play at exact pitch!

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Read, Write};
use std::path::{Path, PathBuf};

#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;

use sp16_core::{RackId, RACK_COUNT};
use sp16_dsp::{compute_overview_peaks, scrub_f32, WaveformPeak, BLOCK_FRAMES, SAMPLE_RATE_HZ};

use crate::engine::AudioEngine;
use crate::voice::{SampleBuffer, DEFAULT_OVERVIEW_BINS};

const MAX_DECODE_CHANNELS: usize = 8;
const MAX_DECODE_FRAMES: usize = 44_100 * 60 * 30; // 30 minutes safety ceiling
/// Hard ceiling for on-disk audio file materialization in `decode_audio_file` (`256 MiB`).
/// Chunked streaming is used by `DiskStreamer` for long WAV playback; full-file decode is
/// bounded to avoid unbounded RAM allocation on corrupted/oversized assets.
const MAX_AUDIO_FILE_BYTES: u64 = 256 * 1024 * 1024;
#[cfg(all(target_os = "linux", any(target_arch = "arm", target_arch = "aarch64")))]
const O_NOFOLLOW_FLAG: i32 = 0o100000;
#[cfg(all(
    target_os = "linux",
    not(any(target_arch = "arm", target_arch = "aarch64"))
))]
const O_NOFOLLOW_FLAG: i32 = 0o400000;
#[cfg(all(unix, not(target_os = "linux")))]
const O_NOFOLLOW_FLAG: i32 = 0o400000;
#[cfg(target_os = "linux")]
const O_NONBLOCK_FLAG: i32 = 0x800;
#[cfg(all(unix, not(target_os = "linux")))]
const O_NONBLOCK_FLAG: i32 = 0x0004;

/// Source container format detected by [`decode_audio_bytes`] / [`decode_audio_file`].
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum SampleFormat {
    Wav,
    Aiff,
    Aifc,
    Flac,
}

/// Output bit depth for [`WavFileWriter`].
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum WavBitDepth {
    Pcm16,
    Pcm24,
    Float32,
}

/// Failure modes for audio decoding, resampling, writing, and offline stem rendering.
#[derive(Clone, Eq, PartialEq, Debug)]
pub enum SampleIoError {
    Io(String),
    UnsupportedFormat,
    TruncatedData,
    InvalidHeader(&'static str),
    UnsupportedEncoding(&'static str),
    InvalidSampleRate(u32),
    InvalidChannelCount(u16),
    CrcMismatch(&'static str),
    LimitExceeded(&'static str),
}

impl From<io::Error> for SampleIoError {
    fn from(err: io::Error) -> Self {
        Self::Io(err.to_string())
    }
}

/// Fully decoded stereo audio normalized to `44,100 Hz` (with original metadata + overview peaks).
#[derive(Clone, Debug)]
pub struct DecodedSample {
    pub format: SampleFormat,
    pub original_sample_rate: u32,
    pub original_channels: u16,
    pub original_bits_per_sample: u16,
    pub sample_rate: u32,
    pub resampled: bool,
    pub left: Vec<f32>,
    pub right: Vec<f32>,
    pub overview_peaks: Vec<WaveformPeak>,
}

impl DecodedSample {
    #[inline]
    pub fn frame_count(&self) -> usize {
        self.left.len()
    }

    /// Convert into an immutable [`SampleBuffer`] carrying precomputed overview peaks.
    pub fn into_sample_buffer(self) -> SampleBuffer {
        let bins = self.overview_peaks.len().max(1);
        SampleBuffer::from_stereo(&self.left, &self.right).with_overview_peaks(bins)
    }
}

/// Raw decoded stereo PCM prior to automatic `44,100 Hz` Kaiser-sinc resampling.
#[derive(Clone, Debug)]
struct RawDecodedPcm {
    format: SampleFormat,
    sample_rate: u32,
    channels: u16,
    bits_per_sample: u16,
    left: Vec<f32>,
    right: Vec<f32>,
}

// ============================================================================
// Unified Auto-Detecting Entry Points
// ============================================================================

/// Decode WAV, AIFF/AIFC, or RFC 9639 FLAC bytes, automatically Kaiser-sinc resampling to
/// `44,100 Hz` and computing `WaveformPeak` overview bins.
pub fn decode_audio_bytes(bytes: &[u8]) -> Result<DecodedSample, SampleIoError> {
    if bytes.len() < 12 {
        return Err(SampleIoError::TruncatedData);
    }
    let raw = if &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WAVE" {
        decode_wav_raw(bytes)?
    } else if &bytes[0..4] == b"FORM" && (&bytes[8..12] == b"AIFF" || &bytes[8..12] == b"AIFC") {
        decode_aiff_raw(bytes)?
    } else if &bytes[0..4] == b"fLaC" {
        decode_flac_raw(bytes)?
    } else {
        return Err(SampleIoError::UnsupportedFormat);
    };

    finalize_decoded(raw, DEFAULT_OVERVIEW_BINS)
}

/// Decode a WAV, AIFF/AIFC, or FLAC file from disk, resampling to `44,100 Hz`.
///
/// Bounded, symlink-safe read: rejects files larger than [`MAX_AUDIO_FILE_BYTES`] and reads
/// at most `MAX_AUDIO_FILE_BYTES + 1` bytes so oversized/corrupted assets never materialize
/// an unbounded `Vec<u8>`.
pub fn decode_audio_file(path: &Path) -> Result<DecodedSample, SampleIoError> {
    let bytes = read_audio_file_bytes_bounded(path, MAX_AUDIO_FILE_BYTES)?;
    decode_audio_bytes(&bytes)
}

fn read_audio_file_bytes_bounded(path: &Path, max_bytes: u64) -> Result<Vec<u8>, SampleIoError> {
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        opts.custom_flags(O_NOFOLLOW_FLAG | O_NONBLOCK_FLAG);
    }
    let mut file = opts
        .open(path)
        .map_err(|e| SampleIoError::Io(e.to_string()))?;
    let meta = file
        .metadata()
        .map_err(|e| SampleIoError::Io(e.to_string()))?;
    if !meta.is_file() {
        return Err(SampleIoError::Io("not a regular file".to_string()));
    }
    let meta_len = meta.len();
    if meta_len > max_bytes {
        return Err(SampleIoError::LimitExceeded(
            "audio file exceeds MAX_AUDIO_FILE_BYTES",
        ));
    }
    let max_usize = usize::try_from(max_bytes).unwrap_or(usize::MAX);
    let mut bytes = Vec::new();
    let mut limited = (&mut file).take(max_bytes.saturating_add(1));
    limited
        .read_to_end(&mut bytes)
        .map_err(|e| SampleIoError::Io(e.to_string()))?;
    if bytes.len() > max_usize {
        return Err(SampleIoError::LimitExceeded(
            "audio file exceeds MAX_AUDIO_FILE_BYTES",
        ));
    }
    Ok(bytes)
}

/// Explicitly decode WAV bytes with automatic `44,100 Hz` Kaiser-sinc resampling.
pub fn decode_wav_bytes(bytes: &[u8]) -> Result<DecodedSample, SampleIoError> {
    finalize_decoded(decode_wav_raw(bytes)?, DEFAULT_OVERVIEW_BINS)
}

/// Explicitly decode AIFF/AIFC bytes with automatic `44,100 Hz` Kaiser-sinc resampling.
pub fn decode_aiff_bytes(bytes: &[u8]) -> Result<DecodedSample, SampleIoError> {
    finalize_decoded(decode_aiff_raw(bytes)?, DEFAULT_OVERVIEW_BINS)
}

/// Explicitly decode RFC 9639 FLAC bytes with automatic `44,100 Hz` Kaiser-sinc resampling.
pub fn decode_flac_bytes(bytes: &[u8]) -> Result<DecodedSample, SampleIoError> {
    finalize_decoded(decode_flac_raw(bytes)?, DEFAULT_OVERVIEW_BINS)
}

fn finalize_decoded(
    raw: RawDecodedPcm,
    overview_bins: usize,
) -> Result<DecodedSample, SampleIoError> {
    if raw.sample_rate < 4_000 || raw.sample_rate > 384_000 {
        return Err(SampleIoError::InvalidSampleRate(raw.sample_rate));
    }

    let (left, right, resampled) = if raw.sample_rate != SAMPLE_RATE_HZ && !raw.left.is_empty() {
        let left_out_len =
            checked_resampled_frame_count(raw.left.len(), raw.sample_rate, SAMPLE_RATE_HZ).ok_or(
                SampleIoError::LimitExceeded("resampled frame count overflow"),
            )?;
        let right_out_len =
            checked_resampled_frame_count(raw.right.len(), raw.sample_rate, SAMPLE_RATE_HZ).ok_or(
                SampleIoError::LimitExceeded("resampled frame count overflow"),
            )?;
        if left_out_len > MAX_DECODE_FRAMES || right_out_len > MAX_DECODE_FRAMES {
            return Err(SampleIoError::LimitExceeded(
                "resampled output exceeds MAX_DECODE_FRAMES",
            ));
        }
        let rl = resample_kaiser_sinc_checked(&raw.left, raw.sample_rate, SAMPLE_RATE_HZ)?;
        let rr = resample_kaiser_sinc_checked(&raw.right, raw.sample_rate, SAMPLE_RATE_HZ)?;
        (rl, rr, true)
    } else {
        (raw.left, raw.right, false)
    };

    let bins = overview_bins.clamp(1, 2048);
    let mut peaks = vec![WaveformPeak::default(); bins];
    let written = compute_overview_peaks(&left, &mut peaks);
    peaks.truncate(written);

    Ok(DecodedSample {
        format: raw.format,
        original_sample_rate: raw.sample_rate,
        original_channels: raw.channels,
        original_bits_per_sample: raw.bits_per_sample,
        sample_rate: SAMPLE_RATE_HZ,
        resampled,
        left,
        right,
        overview_peaks: peaks,
    })
}

// ============================================================================
// Kaiser-Windowed Sinc Resampler (beta = 6.5, 32-tap anti-aliased)
// ============================================================================

/// Zero-order modified Bessel function of the first kind `I_0(x)` via power series.
#[inline]
fn bessel_i0(x: f64) -> f64 {
    let mut sum = 1.0f64;
    let mut term = 1.0f64;
    let half_x_sq = 0.25 * x * x;
    for k in 1..=20 {
        let kf = k as f64;
        term *= half_x_sq / (kf * kf);
        sum += term;
        if term < 1e-14 * sum {
            break;
        }
    }
    sum
}

const KAISER_HALF_TAPS: usize = 16;
const KAISER_TAPS: usize = KAISER_HALF_TAPS * 2; // 32 taps
const KAISER_POLYPHASE_PHASES: usize = 256;
const KAISER_BETA: f64 = 6.5;

/// Precomputed 256-phase × 32-tap Kaiser-windowed sinc polyphase LUT (`~33 KiB`) eliminating
/// per-sample `bessel_i0` + `sin` evaluations during off-RT sample-rate conversion on Cortex-A9.
struct KaiserPolyphaseLut {
    /// `(KAISER_POLYPHASE_PHASES + 1)` rows of `KAISER_TAPS` normalized `f32` taps
    /// covering fractional phase `0.0..=1.0` with linear inter-phase interpolation (`> 115 dB` SNR).
    rows: Box<[[f32; KAISER_TAPS]]>,
}

impl KaiserPolyphaseLut {
    fn build(cutoff: f64) -> Self {
        let inv_i0_beta = 1.0 / bessel_i0(KAISER_BETA);
        let half_taps_f = KAISER_HALF_TAPS as f64;
        let phases_f = KAISER_POLYPHASE_PHASES as f64;

        let mut rows = Vec::with_capacity(KAISER_POLYPHASE_PHASES + 1);
        for p in 0..=KAISER_POLYPHASE_PHASES {
            let frac = (p as f64) / phases_f;
            let mut row_f64 = [0.0f64; KAISER_TAPS];
            let mut sum = 0.0f64;
            for (ti, slot) in row_f64.iter_mut().enumerate() {
                let k = (ti as isize) - (KAISER_HALF_TAPS as isize) + 1; // -15..=16
                let x = (k as f64) - frac;
                let norm_x = x / half_taps_f;
                if norm_x.abs() >= 1.0 {
                    *slot = 0.0;
                    continue;
                }
                let win =
                    bessel_i0(KAISER_BETA * (1.0 - norm_x * norm_x).max(0.0).sqrt()) * inv_i0_beta;
                let sx = core::f64::consts::PI * x * cutoff;
                let sinc = if sx.abs() < 1e-12 {
                    cutoff
                } else {
                    (sx.sin() / sx) * cutoff
                };
                let w = sinc * win;
                *slot = w;
                sum += w;
            }
            let inv_sum = if sum.abs() > 1e-12 { 1.0 / sum } else { 1.0 };
            let mut row = [0.0f32; KAISER_TAPS];
            for ti in 0..KAISER_TAPS {
                row[ti] = scrub_f32((row_f64[ti] * inv_sum) as f32);
            }
            rows.push(row);
        }

        Self {
            rows: rows.into_boxed_slice(),
        }
    }

    fn resample_channel(
        &self,
        src: &[f32],
        src_rate: u32,
        dst_rate: u32,
    ) -> Result<Vec<f32>, SampleIoError> {
        let out_len = checked_resampled_frame_count(src.len(), src_rate, dst_rate)
            .filter(|&len| len <= MAX_DECODE_FRAMES)
            .ok_or(SampleIoError::LimitExceeded(
                "resampled output exceeds MAX_DECODE_FRAMES",
            ))?;
        let ratio = f64::from(src_rate) / f64::from(dst_rate);
        let mut out = Vec::with_capacity(out_len);

        let src_len = src.len();
        let src_len_i = src_len as isize;
        let half_m1 = (KAISER_HALF_TAPS as isize) - 1; // 15
        let phases_f = KAISER_POLYPHASE_PHASES as f64;

        for o in 0..out_len {
            let src_pos = (o as f64) * ratio;
            let center = src_pos.floor() as isize;
            let frac = src_pos - (center as f64);

            let pf = frac * phases_f;
            let p0 = (pf as usize).min(KAISER_POLYPHASE_PHASES - 1);
            let alpha = (pf - (p0 as f64)) as f32;
            let one_m_alpha = 1.0 - alpha;

            let r0 = &self.rows[p0];
            let r1 = &self.rows[p0 + 1];

            let start_i = center - half_m1;
            let end_i = start_i + (KAISER_TAPS as isize);

            let sample = if start_i >= 0 && end_i <= src_len_i {
                // Fast branch-free interior 32-tap polyphase dot product (zero trig/Bessel!).
                let base = start_i as usize;
                let window = &src[base..base + KAISER_TAPS];
                let mut acc = 0.0f32;
                for ti in 0..KAISER_TAPS {
                    let w = r0[ti] * one_m_alpha + r1[ti] * alpha;
                    acc += scrub_f32(window[ti]) * w;
                }
                acc
            } else {
                // Boundary path: normalize across in-bounds taps to preserve unity edge gain.
                let mut acc = 0.0f32;
                let mut weight_sum = 0.0f32;
                for ti in 0..KAISER_TAPS {
                    let idx = start_i + (ti as isize);
                    if idx < 0 || idx >= src_len_i {
                        continue;
                    }
                    let w = r0[ti] * one_m_alpha + r1[ti] * alpha;
                    acc += scrub_f32(src[idx as usize]) * w;
                    weight_sum += w;
                }
                if weight_sum.abs() > 1e-9 {
                    acc / weight_sum
                } else {
                    0.0
                }
            };

            out.push(scrub_f32(sample).clamp(-1.0, 1.0));
        }

        Ok(out)
    }
}

/// Compute the resampled frame count with checked arithmetic (`round(src * dst / src_rate)`).
/// Returns `None` on zero rates or arithmetic overflow.
fn checked_resampled_frame_count(src_frames: usize, src_rate: u32, dst_rate: u32) -> Option<usize> {
    if src_frames == 0 {
        return Some(0);
    }
    if src_rate == 0 || dst_rate == 0 {
        return None;
    }
    let numerator = src_frames.checked_mul(dst_rate as usize)?;
    let denominator = src_rate as usize;
    let adjusted = numerator.checked_add(denominator / 2)?;
    Some((adjusted / denominator).max(1))
}

fn resample_kaiser_sinc_checked(
    src: &[f32],
    src_rate: u32,
    dst_rate: u32,
) -> Result<Vec<f32>, SampleIoError> {
    if src.is_empty() || src_rate == 0 || dst_rate == 0 {
        return Ok(Vec::new());
    }
    if src_rate == dst_rate {
        return Ok(src.iter().map(|&s| scrub_f32(s)).collect());
    }

    let cutoff = (f64::from(dst_rate) / f64::from(src_rate)).min(1.0);
    let lut = KaiserPolyphaseLut::build(cutoff);
    lut.resample_channel(src, src_rate, dst_rate)
}

/// Resample a single mono `f32` channel from `src_rate` to `dst_rate` using a precomputed
/// 256-phase × 32-tap polyphase Kaiser-windowed sinc LUT (`beta = 6.5`) with automatic
/// anti-aliasing lowpass cutoff `min(1.0, dst_rate / src_rate)` when downsampling.
pub fn resample_kaiser_sinc(src: &[f32], src_rate: u32, dst_rate: u32) -> Vec<f32> {
    resample_kaiser_sinc_checked(src, src_rate, dst_rate).unwrap_or_default()
}

fn resample_kaiser_sinc_to_44k1_checked(
    left: &[f32],
    right: &[f32],
    src_rate: u32,
) -> Result<(Vec<f32>, Vec<f32>), SampleIoError> {
    if src_rate == 0 {
        return Ok((Vec::new(), Vec::new()));
    }
    if src_rate == SAMPLE_RATE_HZ {
        return Ok((
            left.iter().map(|&s| scrub_f32(s)).collect(),
            right.iter().map(|&s| scrub_f32(s)).collect(),
        ));
    }
    let cutoff = (f64::from(SAMPLE_RATE_HZ) / f64::from(src_rate)).min(1.0);
    let lut = KaiserPolyphaseLut::build(cutoff);
    let left_out = if left.is_empty() {
        Vec::new()
    } else {
        lut.resample_channel(left, src_rate, SAMPLE_RATE_HZ)?
    };
    let right_out = if right.is_empty() {
        Vec::new()
    } else {
        lut.resample_channel(right, src_rate, SAMPLE_RATE_HZ)?
    };
    Ok((left_out, right_out))
}

/// Resample a stereo buffer `(left, right)` from `src_rate` to `44,100 Hz`, sharing one
/// precomputed polyphase Kaiser-sinc LUT across both channels.
pub fn resample_kaiser_sinc_to_44k1(
    left: &[f32],
    right: &[f32],
    src_rate: u32,
) -> (Vec<f32>, Vec<f32>) {
    resample_kaiser_sinc_to_44k1_checked(left, right, src_rate).unwrap_or_default()
}

/// Fold multichannel samples (`1..=8`) down to stereo `(L, R)` cleanly without clipping.
#[inline]
fn fold_channels_to_stereo(frame: &[f32]) -> (f32, f32) {
    match frame.len() {
        0 => (0.0, 0.0),
        1 => (scrub_f32(frame[0]), scrub_f32(frame[0])),
        2 => (scrub_f32(frame[0]), scrub_f32(frame[1])),
        n => {
            let mut l = 0.0f32;
            let mut r = 0.0f32;
            let mut lc = 0u32;
            let mut rc = 0u32;
            for (ch, &s) in frame.iter().enumerate() {
                let v = scrub_f32(s);
                if ch % 2 == 0 {
                    l += v;
                    lc += 1;
                } else {
                    r += v;
                    rc += 1;
                }
            }
            let _ = n;
            let out_l = if lc > 0 { l / (lc as f32) } else { 0.0 };
            let out_r = if rc > 0 { r / (rc as f32) } else { out_l };
            (scrub_f32(out_l), scrub_f32(out_r))
        }
    }
}

// ============================================================================
// WAV Decoder (U8 / S16 / S24 / S32 / F32 / F64 / WAVE_FORMAT_EXTENSIBLE)
// ============================================================================

#[inline]
fn rd_u16_le(b: &[u8], off: usize) -> Option<u16> {
    let s = b.get(off..off.checked_add(2)?)?;
    Some(u16::from_le_bytes([s[0], s[1]]))
}

#[inline]
fn rd_u32_le(b: &[u8], off: usize) -> Option<u32> {
    let s = b.get(off..off.checked_add(4)?)?;
    Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

#[inline]
fn rd_u16_be(b: &[u8], off: usize) -> Option<u16> {
    let s = b.get(off..off.checked_add(2)?)?;
    Some(u16::from_be_bytes([s[0], s[1]]))
}

#[inline]
fn rd_u32_be(b: &[u8], off: usize) -> Option<u32> {
    let s = b.get(off..off.checked_add(4)?)?;
    Some(u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
}

fn decode_wav_raw(bytes: &[u8]) -> Result<RawDecodedPcm, SampleIoError> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(SampleIoError::InvalidHeader("not a RIFF/WAVE file"));
    }

    let mut fmt_tag: Option<u16> = None;
    let mut channels: u16 = 0;
    let mut sample_rate: u32 = 0;
    let mut bits_per_sample: u16 = 0;
    let mut block_align: u16 = 0;
    let mut data_slice: Option<&[u8]> = None;

    let mut pos = 12usize;
    while pos.checked_add(8).is_some_and(|end| end <= bytes.len()) {
        let id = &bytes[pos..pos + 4];
        let size = rd_u32_le(bytes, pos + 4).ok_or(SampleIoError::TruncatedData)? as usize;
        let Some(payload_start) = pos.checked_add(8) else {
            break;
        };
        let payload_end = payload_start
            .checked_add(size)
            .map_or(bytes.len(), |end| end.min(bytes.len()));
        let payload = &bytes[payload_start..payload_end];

        if id == b"fmt " {
            if payload.len() < 16 {
                return Err(SampleIoError::InvalidHeader("truncated WAV fmt chunk"));
            }
            let mut tag = rd_u16_le(payload, 0).ok_or(SampleIoError::TruncatedData)?;
            channels = rd_u16_le(payload, 2).ok_or(SampleIoError::TruncatedData)?;
            sample_rate = rd_u32_le(payload, 4).ok_or(SampleIoError::TruncatedData)?;
            block_align = rd_u16_le(payload, 12).ok_or(SampleIoError::TruncatedData)?;
            bits_per_sample = rd_u16_le(payload, 14).ok_or(SampleIoError::TruncatedData)?;

            // WAVE_FORMAT_EXTENSIBLE (0xFFFE): read SubFormat GUID's first u16 tag at offset 24.
            if tag == 0xFFFE && payload.len() >= 26 {
                tag = rd_u16_le(payload, 24).ok_or(SampleIoError::TruncatedData)?;
            }
            fmt_tag = Some(tag);
        } else if id == b"data" {
            data_slice = Some(payload);
        }

        // RIFF chunks are word-aligned (padded to even byte boundary).
        let Some(step) = size.checked_add(size & 1) else {
            break;
        };
        let Some(next_pos) = payload_start.checked_add(step) else {
            break;
        };
        pos = next_pos;
    }

    let tag = fmt_tag.ok_or(SampleIoError::InvalidHeader("missing WAV fmt chunk"))?;
    let data = data_slice.ok_or(SampleIoError::InvalidHeader("missing WAV data chunk"))?;

    if channels == 0 || usize::from(channels) > MAX_DECODE_CHANNELS {
        return Err(SampleIoError::InvalidChannelCount(channels));
    }
    if sample_rate == 0 {
        return Err(SampleIoError::InvalidSampleRate(sample_rate));
    }

    let bytes_per_sample = match (tag, bits_per_sample) {
        (1, 8) => 1usize,
        (1, 16) => 2,
        (1, 24) => 3,
        (1, 32) => 4,
        (3, 32) => 4,
        (3, 64) => 8,
        _ => {
            return Err(SampleIoError::UnsupportedEncoding(
                "unsupported WAV format/bit-depth",
            ))
        }
    };

    let ch = usize::from(channels);
    let frame_bytes = bytes_per_sample * ch;
    let frame_stride = if block_align != 0 {
        let align = usize::from(block_align);
        if align < frame_bytes {
            return Err(SampleIoError::InvalidHeader(
                "WAV fmt block_align smaller than frame size",
            ));
        }
        align
    } else {
        frame_bytes
    };
    let total_frames = (data.len() / frame_stride).min(MAX_DECODE_FRAMES);

    let mut left = Vec::with_capacity(total_frames);
    let mut right = Vec::with_capacity(total_frames);
    let mut frame_buf = [0.0f32; MAX_DECODE_CHANNELS];

    for f in 0..total_frames {
        let f_off = f * frame_stride;
        for (c, out_slot) in frame_buf.iter_mut().enumerate().take(ch) {
            let s_off = f_off + c * bytes_per_sample;
            let sample = match (tag, bits_per_sample) {
                (1, 8) => (f32::from(data[s_off]) - 128.0) / 128.0,
                (1, 16) => {
                    let v = i16::from_le_bytes([data[s_off], data[s_off + 1]]);
                    f32::from(v) / 32_768.0
                }
                (1, 24) => {
                    let b0 = data[s_off];
                    let b1 = data[s_off + 1];
                    let b2 = data[s_off + 2];
                    let sign = if (b2 & 0x80) != 0 { 0xFF } else { 0x00 };
                    let v = i32::from_le_bytes([b0, b1, b2, sign]);
                    (v as f32) / 8_388_608.0
                }
                (1, 32) => {
                    let v = i32::from_le_bytes([
                        data[s_off],
                        data[s_off + 1],
                        data[s_off + 2],
                        data[s_off + 3],
                    ]);
                    ((v as f64) / 2_147_483_648.0) as f32
                }
                (3, 32) => f32::from_le_bytes([
                    data[s_off],
                    data[s_off + 1],
                    data[s_off + 2],
                    data[s_off + 3],
                ]),
                (3, 64) => f64::from_le_bytes([
                    data[s_off],
                    data[s_off + 1],
                    data[s_off + 2],
                    data[s_off + 3],
                    data[s_off + 4],
                    data[s_off + 5],
                    data[s_off + 6],
                    data[s_off + 7],
                ]) as f32,
                _ => 0.0,
            };
            *out_slot = scrub_f32(sample);
        }
        let (l, r) = fold_channels_to_stereo(&frame_buf[..ch]);
        left.push(l);
        right.push(r);
    }

    Ok(RawDecodedPcm {
        format: SampleFormat::Wav,
        sample_rate,
        channels,
        bits_per_sample,
        left,
        right,
    })
}

// ============================================================================
// AIFF / AIFC Decoder (with exact 80-bit IEEE 754 Extended Sample Rate)
// ============================================================================

/// Decode an 80-bit big-endian IEEE 754 extended-precision floating point value
/// (used in AIFF/AIFC `COMM` chunks for sample rate).
pub fn decode_extended_80(bytes: &[u8; 10]) -> f64 {
    let exp_raw = u16::from_be_bytes([bytes[0], bytes[1]]);
    let sign = if (exp_raw & 0x8000) != 0 { -1.0 } else { 1.0 };
    let exp = (exp_raw & 0x7FFF) as i32;
    let mantissa = u64::from_be_bytes([
        bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7], bytes[8], bytes[9],
    ]);
    if exp == 0 && mantissa == 0 {
        return 0.0;
    }
    if exp == 0x7FFF {
        return 0.0; // Inf/NaN guarded
    }
    let shift = exp - 16_383 - 63;
    sign * (mantissa as f64) * 2.0_f64.powi(shift)
}

/// Encode a positive sample rate as an 80-bit big-endian IEEE 754 extended float (for tests/writers).
pub fn encode_extended_80(val: f64) -> [u8; 10] {
    if !val.is_finite() || val <= 0.0 {
        return [0u8; 10];
    }
    let mut v = val;
    let mut exp: i32 = 16_383;
    while v >= 2.0 {
        v *= 0.5;
        exp += 1;
    }
    while v < 1.0 {
        v *= 2.0;
        exp -= 1;
    }
    let mantissa = (v * (1u64 << 63) as f64).round() as u64;
    let mut out = [0u8; 10];
    let exp_u16 = (exp as u16) & 0x7FFF;
    out[0..2].copy_from_slice(&exp_u16.to_be_bytes());
    out[2..10].copy_from_slice(&mantissa.to_be_bytes());
    out
}

fn decode_aiff_raw(bytes: &[u8]) -> Result<RawDecodedPcm, SampleIoError> {
    if bytes.len() < 12 || &bytes[0..4] != b"FORM" {
        return Err(SampleIoError::InvalidHeader("not a FORM/AIFF file"));
    }
    let is_aifc = match &bytes[8..12] {
        b"AIFF" => false,
        b"AIFC" => true,
        _ => return Err(SampleIoError::InvalidHeader("not AIFF or AIFC")),
    };

    let mut channels: u16 = 0;
    let mut num_frames: usize = 0;
    let mut bits_per_sample: u16 = 0;
    let mut sample_rate: u32 = 0;
    let mut comp_type: [u8; 4] = *b"NONE";
    let mut have_comm = false;
    let mut ssnd_pcm: Option<&[u8]> = None;

    let mut pos = 12usize;
    while pos.checked_add(8).is_some_and(|end| end <= bytes.len()) {
        let id = &bytes[pos..pos + 4];
        let size = rd_u32_be(bytes, pos + 4).ok_or(SampleIoError::TruncatedData)? as usize;
        let Some(payload_start) = pos.checked_add(8) else {
            break;
        };
        let payload_end = payload_start
            .checked_add(size)
            .map_or(bytes.len(), |end| end.min(bytes.len()));
        let payload = &bytes[payload_start..payload_end];

        if id == b"COMM" {
            if payload.len() < 18 {
                return Err(SampleIoError::InvalidHeader("truncated AIFF COMM chunk"));
            }
            channels = rd_u16_be(payload, 0).ok_or(SampleIoError::TruncatedData)?;
            num_frames = rd_u32_be(payload, 2).ok_or(SampleIoError::TruncatedData)? as usize;
            bits_per_sample = rd_u16_be(payload, 6).ok_or(SampleIoError::TruncatedData)?;
            let mut ext80 = [0u8; 10];
            ext80.copy_from_slice(&payload[8..18]);
            let sr_f = decode_extended_80(&ext80);
            sample_rate = if sr_f.is_finite() && (1.0..=1_000_000.0).contains(&sr_f) {
                sr_f.round() as u32
            } else {
                0
            };
            if is_aifc && payload.len() >= 22 {
                comp_type.copy_from_slice(&payload[18..22]);
            }
            have_comm = true;
        } else if id == b"SSND" && payload.len() >= 8 {
            let ssnd_offset = rd_u32_be(payload, 0).ok_or(SampleIoError::TruncatedData)? as usize;
            if let Some(pcm_start) = 8usize.checked_add(ssnd_offset) {
                if pcm_start <= payload.len() {
                    ssnd_pcm = Some(&payload[pcm_start..]);
                }
            }
        }

        let Some(step) = size.checked_add(size & 1) else {
            break;
        };
        let Some(next_pos) = payload_start.checked_add(step) else {
            break;
        };
        pos = next_pos;
    }

    if !have_comm {
        return Err(SampleIoError::InvalidHeader("missing AIFF COMM chunk"));
    }
    let pcm = ssnd_pcm.ok_or(SampleIoError::InvalidHeader("missing AIFF SSND chunk"))?;
    if channels == 0 || usize::from(channels) > MAX_DECODE_CHANNELS {
        return Err(SampleIoError::InvalidChannelCount(channels));
    }
    if sample_rate == 0 {
        return Err(SampleIoError::InvalidSampleRate(sample_rate));
    }

    let is_le = &comp_type == b"sowt";
    let is_float = &comp_type == b"fl32"
        || &comp_type == b"FL32"
        || &comp_type == b"fl64"
        || &comp_type == b"FL64";
    if !is_le && !is_float && &comp_type != b"NONE" && &comp_type != b"twos" {
        return Err(SampleIoError::UnsupportedEncoding(
            "unsupported AIFC compression",
        ));
    }

    let bytes_per_sample = if is_float {
        if &comp_type == b"fl64" || &comp_type == b"FL64" || bits_per_sample == 64 {
            8usize
        } else {
            4usize
        }
    } else {
        match bits_per_sample {
            1..=8 => 1,
            9..=16 => 2,
            17..=24 => 3,
            25..=32 => 4,
            _ => {
                return Err(SampleIoError::UnsupportedEncoding(
                    "unsupported AIFF bit depth",
                ))
            }
        }
    };

    let ch = usize::from(channels);
    let frame_bytes = bytes_per_sample * ch;
    let avail_frames = pcm.len() / frame_bytes;
    let total_frames = num_frames.min(avail_frames).min(MAX_DECODE_FRAMES);

    let mut left = Vec::with_capacity(total_frames);
    let mut right = Vec::with_capacity(total_frames);
    let mut frame_buf = [0.0f32; MAX_DECODE_CHANNELS];

    for f in 0..total_frames {
        let f_off = f * frame_bytes;
        for (c, out_slot) in frame_buf.iter_mut().enumerate().take(ch) {
            let s_off = f_off + c * bytes_per_sample;
            let sample = if is_float && bytes_per_sample == 4 {
                f32::from_be_bytes([pcm[s_off], pcm[s_off + 1], pcm[s_off + 2], pcm[s_off + 3]])
            } else if is_float && bytes_per_sample == 8 {
                f64::from_be_bytes([
                    pcm[s_off],
                    pcm[s_off + 1],
                    pcm[s_off + 2],
                    pcm[s_off + 3],
                    pcm[s_off + 4],
                    pcm[s_off + 5],
                    pcm[s_off + 6],
                    pcm[s_off + 7],
                ]) as f32
            } else {
                match (bytes_per_sample, is_le) {
                    (1, _) => f32::from(pcm[s_off] as i8) / 128.0,
                    (2, false) => {
                        f32::from(i16::from_be_bytes([pcm[s_off], pcm[s_off + 1]])) / 32_768.0
                    }
                    (2, true) => {
                        f32::from(i16::from_le_bytes([pcm[s_off], pcm[s_off + 1]])) / 32_768.0
                    }
                    (3, false) => {
                        let sign = if (pcm[s_off] & 0x80) != 0 { 0xFF } else { 0x00 };
                        let v =
                            i32::from_be_bytes([sign, pcm[s_off], pcm[s_off + 1], pcm[s_off + 2]]);
                        (v as f32) / 8_388_608.0
                    }
                    (3, true) => {
                        let sign = if (pcm[s_off + 2] & 0x80) != 0 {
                            0xFF
                        } else {
                            0x00
                        };
                        let v =
                            i32::from_le_bytes([pcm[s_off], pcm[s_off + 1], pcm[s_off + 2], sign]);
                        (v as f32) / 8_388_608.0
                    }
                    (4, false) => {
                        let v = i32::from_be_bytes([
                            pcm[s_off],
                            pcm[s_off + 1],
                            pcm[s_off + 2],
                            pcm[s_off + 3],
                        ]);
                        ((v as f64) / 2_147_483_648.0) as f32
                    }
                    (4, true) => {
                        let v = i32::from_le_bytes([
                            pcm[s_off],
                            pcm[s_off + 1],
                            pcm[s_off + 2],
                            pcm[s_off + 3],
                        ]);
                        ((v as f64) / 2_147_483_648.0) as f32
                    }
                    _ => 0.0,
                }
            };
            *out_slot = scrub_f32(sample);
        }
        let (l, r) = fold_channels_to_stereo(&frame_buf[..ch]);
        left.push(l);
        right.push(r);
    }

    Ok(RawDecodedPcm {
        format: if is_aifc {
            SampleFormat::Aifc
        } else {
            SampleFormat::Aiff
        },
        sample_rate,
        channels,
        bits_per_sample,
        left,
        right,
    })
}

// ============================================================================
// Clean-Room RFC 9639 FLAC Decoder (Pure Rust, Zero External Crates)
// ============================================================================

struct BitReader<'a> {
    data: &'a [u8],
    byte_pos: usize,
    bit_pos: u8, // 0..8, MSB first
}

impl<'a> BitReader<'a> {
    #[inline]
    fn new(data: &'a [u8], start_byte: usize) -> Self {
        Self {
            data,
            byte_pos: start_byte,
            bit_pos: 0,
        }
    }

    #[inline]
    fn remaining_bytes(&self) -> usize {
        self.data.len().saturating_sub(self.byte_pos)
    }

    #[inline]
    fn align_to_byte(&mut self) {
        if self.bit_pos != 0 {
            self.bit_pos = 0;
            self.byte_pos = self.byte_pos.saturating_add(1);
        }
    }

    #[inline]
    fn read_bit(&mut self) -> Option<u32> {
        let byte = *self.data.get(self.byte_pos)?;
        let bit = (byte >> (7 - self.bit_pos)) & 1;
        self.bit_pos += 1;
        if self.bit_pos == 8 {
            self.bit_pos = 0;
            self.byte_pos += 1;
        }
        Some(u32::from(bit))
    }

    #[inline]
    fn read_u64(&mut self, mut nbits: u32) -> Option<u64> {
        if nbits == 0 {
            return Some(0);
        }
        if nbits > 64 {
            return None;
        }
        let mut acc = 0u64;
        while nbits > 0 {
            let byte = *self.data.get(self.byte_pos)?;
            let avail = u32::from(8 - self.bit_pos);
            let take = nbits.min(avail);
            let shift = avail - take;
            let mask = ((1u16 << take) - 1) as u8;
            let chunk = (byte >> shift) & mask;
            acc = (acc << take) | u64::from(chunk);
            self.bit_pos += take as u8;
            if self.bit_pos == 8 {
                self.bit_pos = 0;
                self.byte_pos += 1;
            }
            nbits -= take;
        }
        Some(acc)
    }

    #[inline]
    fn read_u32(&mut self, nbits: u32) -> Option<u32> {
        self.read_u64(nbits).map(|v| v as u32)
    }

    #[inline]
    fn read_i64_signed(&mut self, nbits: u32) -> Option<i64> {
        if nbits == 0 {
            return Some(0);
        }
        let raw = self.read_u64(nbits)?;
        let shift = 64u32.saturating_sub(nbits);
        Some(((raw << shift) as i64) >> shift)
    }

    #[inline]
    fn read_unary(&mut self) -> Option<u32> {
        let mut count = 0u32;
        loop {
            let bit = self.read_bit()?;
            if bit == 1 {
                return Some(count);
            }
            count = count.checked_add(1)?;
            if count > 1_048_576 {
                return None;
            }
        }
    }

    /// Read FLAC UTF-8 coded 31/36-bit integer (RFC 9639 §9.1.5).
    fn read_utf8_uint(&mut self) -> Option<u64> {
        let first = self.read_u32(8)? as u8;
        if (first & 0x80) == 0 {
            return Some(u64::from(first));
        }
        let leading_ones = first.leading_ones();
        if !(2..=7).contains(&leading_ones) {
            return None;
        }
        let first_mask = (1u8 << (7 - leading_ones)) - 1;
        let mut val = u64::from(first & first_mask);
        for _ in 1..leading_ones {
            let b = self.read_u32(8)? as u8;
            if (b & 0xC0) != 0x80 {
                return None;
            }
            val = (val << 6) | u64::from(b & 0x3F);
        }
        Some(val)
    }
}

/// RFC 9639 CRC-8 (polynomial `x^8 + x^2 + x + 1` = `0x07`).
pub fn flac_crc8(bytes: &[u8]) -> u8 {
    let mut crc = 0u8;
    for &b in bytes {
        crc ^= b;
        for _ in 0..8 {
            if (crc & 0x80) != 0 {
                crc = (crc << 1) ^ 0x07;
            } else {
                crc <<= 1;
            }
        }
    }
    crc
}

/// RFC 9639 CRC-16 (polynomial `x^16 + x^15 + x^2 + 1` = `0x8005`).
pub fn flac_crc16(bytes: &[u8]) -> u16 {
    let mut crc = 0u16;
    for &b in bytes {
        crc ^= u16::from(b) << 8;
        for _ in 0..8 {
            if (crc & 0x8000) != 0 {
                crc = (crc << 1) ^ 0x8005;
            } else {
                crc <<= 1;
            }
        }
    }
    crc
}

fn decode_flac_residual(
    br: &mut BitReader<'_>,
    block_size: usize,
    predictor_order: usize,
    out: &mut [i64],
) -> Result<(), SampleIoError> {
    let method = br.read_u32(2).ok_or(SampleIoError::TruncatedData)?;
    if method > 1 {
        return Err(SampleIoError::UnsupportedEncoding(
            "invalid FLAC residual method",
        ));
    }
    let param_bits = if method == 0 { 4 } else { 5 };
    let escape_code = if method == 0 { 15u32 } else { 31u32 };

    let partition_order = br.read_u32(4).ok_or(SampleIoError::TruncatedData)?;
    let num_partitions = 1usize << partition_order;
    if block_size % num_partitions != 0 {
        return Err(SampleIoError::InvalidHeader(
            "FLAC partition order mismatch",
        ));
    }
    let part_len = block_size / num_partitions;
    if part_len < predictor_order {
        return Err(SampleIoError::InvalidHeader(
            "FLAC partition smaller than predictor",
        ));
    }

    let mut idx = predictor_order;
    for part in 0..num_partitions {
        let count = if part == 0 {
            part_len - predictor_order
        } else {
            part_len
        };
        let rice_param = br
            .read_u32(param_bits)
            .ok_or(SampleIoError::TruncatedData)?;
        if rice_param == escape_code {
            let raw_bps = br.read_u32(5).ok_or(SampleIoError::TruncatedData)?;
            for _ in 0..count {
                if idx >= out.len() {
                    return Err(SampleIoError::InvalidHeader("FLAC residual overflow"));
                }
                out[idx] = if raw_bps == 0 {
                    0
                } else {
                    br.read_i64_signed(raw_bps)
                        .ok_or(SampleIoError::TruncatedData)?
                };
                idx += 1;
            }
        } else {
            for _ in 0..count {
                if idx >= out.len() {
                    return Err(SampleIoError::InvalidHeader("FLAC residual overflow"));
                }
                let q = u64::from(br.read_unary().ok_or(SampleIoError::TruncatedData)?);
                let r = br
                    .read_u64(rice_param)
                    .ok_or(SampleIoError::TruncatedData)?;
                let folded = (q << rice_param) | r;
                // ZigZag decode: 0->0, 1->-1, 2->1, 3->-2, ...
                let signed = ((folded >> 1) as i64) ^ -((folded & 1) as i64);
                out[idx] = signed;
                idx += 1;
            }
        }
    }
    Ok(())
}

fn decode_flac_subframe(
    br: &mut BitReader<'_>,
    block_size: usize,
    mut bps: u32,
    out: &mut [i64],
) -> Result<(), SampleIoError> {
    let pad = br.read_bit().ok_or(SampleIoError::TruncatedData)?;
    if pad != 0 {
        return Err(SampleIoError::InvalidHeader(
            "FLAC subframe padding bit non-zero",
        ));
    }
    let sf_type = br.read_u32(6).ok_or(SampleIoError::TruncatedData)?;
    let has_wasted = br.read_bit().ok_or(SampleIoError::TruncatedData)?;
    let wasted_bps = if has_wasted == 1 {
        br.read_unary().ok_or(SampleIoError::TruncatedData)? + 1
    } else {
        0
    };
    if wasted_bps >= bps {
        return Err(SampleIoError::InvalidHeader("FLAC wasted bits >= bps"));
    }
    bps -= wasted_bps;

    if sf_type == 0 {
        // SUBFRAME_CONSTANT
        let val = br
            .read_i64_signed(bps)
            .ok_or(SampleIoError::TruncatedData)?;
        for s in out.iter_mut().take(block_size) {
            *s = val;
        }
    } else if sf_type == 1 {
        // SUBFRAME_VERBATIM
        for s in out.iter_mut().take(block_size) {
            *s = br
                .read_i64_signed(bps)
                .ok_or(SampleIoError::TruncatedData)?;
        }
    } else if (8..=12).contains(&sf_type) {
        // SUBFRAME_FIXED (orders 0..=4)
        let order = (sf_type - 8) as usize;
        if order > block_size {
            return Err(SampleIoError::InvalidHeader(
                "FLAC FIXED order > block size",
            ));
        }
        for s in out.iter_mut().take(order) {
            *s = br
                .read_i64_signed(bps)
                .ok_or(SampleIoError::TruncatedData)?;
        }
        decode_flac_residual(br, block_size, order, out)?;
        match order {
            0 => {}
            1 => {
                for i in 1..block_size {
                    out[i] = out[i].wrapping_add(out[i - 1]);
                }
            }
            2 => {
                for i in 2..block_size {
                    let pred = 2i64.wrapping_mul(out[i - 1]).wrapping_sub(out[i - 2]);
                    out[i] = out[i].wrapping_add(pred);
                }
            }
            3 => {
                for i in 3..block_size {
                    let pred = 3i64
                        .wrapping_mul(out[i - 1])
                        .wrapping_sub(3i64.wrapping_mul(out[i - 2]))
                        .wrapping_add(out[i - 3]);
                    out[i] = out[i].wrapping_add(pred);
                }
            }
            4 => {
                for i in 4..block_size {
                    let pred = 4i64
                        .wrapping_mul(out[i - 1])
                        .wrapping_sub(6i64.wrapping_mul(out[i - 2]))
                        .wrapping_add(4i64.wrapping_mul(out[i - 3]))
                        .wrapping_sub(out[i - 4]);
                    out[i] = out[i].wrapping_add(pred);
                }
            }
            _ => {}
        }
    } else if (32..=63).contains(&sf_type) {
        // SUBFRAME_LPC (orders 1..=32)
        let order = ((sf_type & 31) + 1) as usize;
        if order > block_size {
            return Err(SampleIoError::InvalidHeader("FLAC LPC order > block size"));
        }
        for s in out.iter_mut().take(order) {
            *s = br
                .read_i64_signed(bps)
                .ok_or(SampleIoError::TruncatedData)?;
        }
        let prec_raw = br.read_u32(4).ok_or(SampleIoError::TruncatedData)?;
        if prec_raw == 15 {
            return Err(SampleIoError::InvalidHeader("invalid FLAC LPC precision"));
        }
        let coeff_prec = prec_raw + 1;
        let shift = br.read_i64_signed(5).ok_or(SampleIoError::TruncatedData)?;
        if shift < 0 {
            return Err(SampleIoError::InvalidHeader("negative FLAC LPC shift"));
        }
        let shift_u = shift as u32;
        let mut coeffs = [0i64; 32];
        for c in coeffs.iter_mut().take(order) {
            *c = br
                .read_i64_signed(coeff_prec)
                .ok_or(SampleIoError::TruncatedData)?;
        }
        decode_flac_residual(br, block_size, order, out)?;
        for i in order..block_size {
            let mut sum = 0i64;
            for j in 0..order {
                sum = sum.wrapping_add(coeffs[j].wrapping_mul(out[i - 1 - j]));
            }
            out[i] = out[i].wrapping_add(sum >> shift_u);
        }
    } else {
        return Err(SampleIoError::UnsupportedEncoding(
            "reserved FLAC subframe type",
        ));
    }

    if wasted_bps > 0 {
        for s in out.iter_mut().take(block_size) {
            *s = s.wrapping_shl(wasted_bps);
        }
    }
    Ok(())
}

fn decode_flac_raw(bytes: &[u8]) -> Result<RawDecodedPcm, SampleIoError> {
    if bytes.len() < 42 || &bytes[0..4] != b"fLaC" {
        return Err(SampleIoError::InvalidHeader("not a FLAC stream"));
    }

    let mut pos = 4usize;
    let mut stream_sr: u32 = 0;
    let mut stream_ch: u16 = 0;
    let mut stream_bps: u16 = 0;
    let mut total_samples_hint: usize = 0;
    let mut have_streaminfo = false;

    loop {
        if pos + 4 > bytes.len() {
            return Err(SampleIoError::TruncatedData);
        }
        let hdr = bytes[pos];
        let is_last = (hdr & 0x80) != 0;
        let block_type = hdr & 0x7F;
        let len = ((bytes[pos + 1] as usize) << 16)
            | ((bytes[pos + 2] as usize) << 8)
            | (bytes[pos + 3] as usize);
        pos += 4;
        if pos + len > bytes.len() {
            return Err(SampleIoError::TruncatedData);
        }

        if block_type == 0 {
            if len < 34 {
                return Err(SampleIoError::InvalidHeader("truncated FLAC STREAMINFO"));
            }
            let si = &bytes[pos..pos + len];
            let packed = u64::from_be_bytes([
                si[10], si[11], si[12], si[13], si[14], si[15], si[16], si[17],
            ]);
            stream_sr = ((packed >> 44) & 0xF_FFFF) as u32;
            stream_ch = (((packed >> 41) & 0x7) + 1) as u16;
            stream_bps = (((packed >> 36) & 0x1F) + 1) as u16;
            total_samples_hint = (packed & 0xF_FFFF_FFFF) as usize;
            have_streaminfo = true;
        }
        pos += len;
        if is_last {
            break;
        }
    }

    if !have_streaminfo {
        return Err(SampleIoError::InvalidHeader("missing FLAC STREAMINFO"));
    }
    if stream_ch == 0 || usize::from(stream_ch) > MAX_DECODE_CHANNELS {
        return Err(SampleIoError::InvalidChannelCount(stream_ch));
    }
    if !(4..=32).contains(&stream_bps) {
        return Err(SampleIoError::UnsupportedEncoding(
            "unsupported FLAC bit depth",
        ));
    }

    const MAX_FLAC_INITIAL_PREALLOC_FRAMES: usize = 65_536;
    let initial_cap = total_samples_hint
        .min(bytes.len().saturating_mul(8))
        .min(MAX_FLAC_INITIAL_PREALLOC_FRAMES);
    let mut left = Vec::with_capacity(initial_cap);
    let mut right = Vec::with_capacity(initial_cap);

    let mut br = BitReader::new(bytes, pos);
    let mut chan_bufs: Vec<Vec<i64>> = vec![Vec::new(); usize::from(stream_ch)];
    let mut frame_f32 = [0.0f32; MAX_DECODE_CHANNELS];

    while br.remaining_bytes() >= 6 && left.len() < MAX_DECODE_FRAMES {
        let frame_start = br.byte_pos;
        let sync = br.read_u32(14).ok_or(SampleIoError::TruncatedData)?;
        if sync != 0x3FFE {
            return Err(SampleIoError::InvalidHeader("invalid FLAC frame sync"));
        }
        let reserved0 = br.read_bit().ok_or(SampleIoError::TruncatedData)?;
        if reserved0 != 0 {
            return Err(SampleIoError::InvalidHeader(
                "FLAC frame reserved bit non-zero",
            ));
        }
        let _blocking_strategy = br.read_bit().ok_or(SampleIoError::TruncatedData)?;

        let bs_code = br.read_u32(4).ok_or(SampleIoError::TruncatedData)?;
        let sr_code = br.read_u32(4).ok_or(SampleIoError::TruncatedData)?;
        let ch_assign = br.read_u32(4).ok_or(SampleIoError::TruncatedData)?;
        let ss_code = br.read_u32(3).ok_or(SampleIoError::TruncatedData)?;
        let reserved1 = br.read_bit().ok_or(SampleIoError::TruncatedData)?;
        if reserved1 != 0 {
            return Err(SampleIoError::InvalidHeader(
                "FLAC frame reserved1 non-zero",
            ));
        }

        let _frame_or_sample_num = br.read_utf8_uint().ok_or(SampleIoError::InvalidHeader(
            "invalid FLAC UTF-8 frame number",
        ))?;

        let block_size: usize = match bs_code {
            1 => 192,
            2..=5 => 576usize << (bs_code - 2),
            6 => (br.read_u32(8).ok_or(SampleIoError::TruncatedData)? as usize) + 1,
            7 => (br.read_u32(16).ok_or(SampleIoError::TruncatedData)? as usize) + 1,
            8..=15 => 256usize << (bs_code - 8),
            _ => return Err(SampleIoError::InvalidHeader("reserved FLAC block size")),
        };

        let frame_sr: u32 = match sr_code {
            0 => stream_sr,
            1 => 88_200,
            2 => 176_400,
            3 => 192_000,
            4 => 8_000,
            5 => 16_000,
            6 => 22_050,
            7 => 24_000,
            8 => 32_000,
            9 => 44_100,
            10 => 48_000,
            11 => 96_000,
            12 => br.read_u32(8).ok_or(SampleIoError::TruncatedData)? * 1_000,
            13 => br.read_u32(16).ok_or(SampleIoError::TruncatedData)?,
            14 => br.read_u32(16).ok_or(SampleIoError::TruncatedData)? * 10,
            _ => {
                return Err(SampleIoError::InvalidHeader(
                    "invalid FLAC sample rate code",
                ))
            }
        };
        if stream_sr == 0 {
            stream_sr = frame_sr;
        }

        let frame_bps: u32 = match ss_code {
            0 => u32::from(stream_bps),
            1 => 8,
            2 => 12,
            4 => 16,
            5 => 20,
            6 => 24,
            7 => 32,
            _ => {
                return Err(SampleIoError::InvalidHeader(
                    "reserved FLAC sample size code",
                ))
            }
        };

        let header_end = br.byte_pos;
        let expected_crc8 = br.read_u32(8).ok_or(SampleIoError::TruncatedData)? as u8;
        let actual_crc8 = flac_crc8(&bytes[frame_start..header_end]);
        if actual_crc8 != expected_crc8 {
            return Err(SampleIoError::CrcMismatch("FLAC frame header CRC-8"));
        }

        let frame_channels: usize = match ch_assign {
            0..=7 => (ch_assign + 1) as usize,
            8..=10 => 2,
            _ => {
                return Err(SampleIoError::InvalidHeader(
                    "reserved FLAC channel assignment",
                ))
            }
        };
        if frame_channels > MAX_DECODE_CHANNELS {
            return Err(SampleIoError::InvalidChannelCount(frame_channels as u16));
        }
        if chan_bufs.len() < frame_channels {
            chan_bufs.resize(frame_channels, Vec::new());
        }

        for (ch, ch_buf) in chan_bufs.iter_mut().enumerate().take(frame_channels) {
            if ch_buf.len() < block_size {
                ch_buf.resize(block_size, 0);
            }
            let side_extra = match (ch_assign, ch) {
                (8, 1) | (9, 0) | (10, 1) => 1u32,
                _ => 0u32,
            };
            decode_flac_subframe(&mut br, block_size, frame_bps + side_extra, ch_buf)?;
        }

        br.align_to_byte();
        let crc16_end = br.byte_pos;
        let expected_crc16 = br.read_u32(16).ok_or(SampleIoError::TruncatedData)? as u16;
        let actual_crc16 = flac_crc16(&bytes[frame_start..crc16_end]);
        if actual_crc16 != expected_crc16 {
            return Err(SampleIoError::CrcMismatch("FLAC frame footer CRC-16"));
        }

        // Stereo decorrelation (RFC 9639 §9.1.4).
        match ch_assign {
            8 => {
                // Left-Side: ch0 = Left, ch1 = Side = L - R -> R = L - Side
                for i in 0..block_size {
                    let l = chan_bufs[0][i];
                    let side = chan_bufs[1][i];
                    chan_bufs[1][i] = l.wrapping_sub(side);
                }
            }
            9 => {
                // Right-Side: ch0 = Side = L - R, ch1 = Right -> L = Side + R
                for i in 0..block_size {
                    let side = chan_bufs[0][i];
                    let r = chan_bufs[1][i];
                    chan_bufs[0][i] = side.wrapping_add(r);
                }
            }
            10 => {
                // Mid-Side
                for i in 0..block_size {
                    let mut mid = chan_bufs[0][i];
                    let side = chan_bufs[1][i];
                    mid = (mid << 1) | (side & 1);
                    chan_bufs[0][i] = (mid.wrapping_add(side)) >> 1;
                    chan_bufs[1][i] = (mid.wrapping_sub(side)) >> 1;
                }
            }
            _ => {}
        }

        let inv_scale = 1.0f64 / ((1u64 << (frame_bps - 1)) as f64);
        #[allow(clippy::needless_range_loop)]
        for i in 0..block_size {
            if left.len() >= MAX_DECODE_FRAMES {
                break;
            }
            for (ch, out_slot) in frame_f32.iter_mut().enumerate().take(frame_channels) {
                *out_slot = scrub_f32(((chan_bufs[ch][i] as f64) * inv_scale) as f32);
            }
            let (l, r) = fold_channels_to_stereo(&frame_f32[..frame_channels]);
            left.push(l);
            right.push(r);
        }
    }

    Ok(RawDecodedPcm {
        format: SampleFormat::Flac,
        sample_rate: stream_sr,
        channels: stream_ch,
        bits_per_sample: stream_bps,
        left,
        right,
    })
}

// ============================================================================
// WavFileWriter (16-bit PCM, 24-bit PCM, 32-bit IEEE Float)
// ============================================================================

/// Encode stereo `f32` slices directly into an in-memory RIFF/WAVE byte vector.
pub fn encode_wav_stereo_bytes(
    left: &[f32],
    right: &[f32],
    sample_rate: u32,
    bit_depth: WavBitDepth,
) -> Vec<u8> {
    let frames = left.len().min(right.len());
    let (fmt_tag, bps, bytes_per_sample): (u16, u16, usize) = match bit_depth {
        WavBitDepth::Pcm16 => (1, 16, 2),
        WavBitDepth::Pcm24 => (1, 24, 3),
        WavBitDepth::Float32 => (3, 32, 4),
    };
    let channels: u16 = 2;
    let block_align = channels * (bytes_per_sample as u16);
    let byte_rate = sample_rate.saturating_mul(u32::from(block_align));
    let data_bytes = (frames * usize::from(block_align)).min(u32::MAX as usize) as u32;
    let riff_size = 36u32.saturating_add(data_bytes);

    let mut out = Vec::with_capacity(44 + (data_bytes as usize));
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&fmt_tag.to_le_bytes());
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&bps.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());

    for i in 0..frames {
        let pair = [
            scrub_f32(left[i]).clamp(-1.0, 1.0),
            scrub_f32(right[i]).clamp(-1.0, 1.0),
        ];
        for s in pair {
            match bit_depth {
                WavBitDepth::Pcm16 => {
                    let q = (s * 32_767.0).round().clamp(-32_768.0, 32_767.0) as i16;
                    out.extend_from_slice(&q.to_le_bytes());
                }
                WavBitDepth::Pcm24 => {
                    let q = (f64::from(s) * 8_388_607.0)
                        .round()
                        .clamp(-8_388_608.0, 8_388_607.0) as i32;
                    let b = q.to_le_bytes();
                    out.extend_from_slice(&b[0..3]);
                }
                WavBitDepth::Float32 => {
                    out.extend_from_slice(&s.to_le_bytes());
                }
            }
        }
    }
    out
}

/// Streaming RIFF/WAVE file writer supporting `Pcm16`, `Pcm24`, and `Float32`.
pub struct WavFileWriter {
    path: PathBuf,
    writer: BufWriter<File>,
    sample_rate: u32,
    bit_depth: WavBitDepth,
    frames_written: u64,
    finalized: bool,
}

impl WavFileWriter {
    /// Create a new WAV file at `path` and write its 44-byte RIFF/WAVE header placeholder.
    pub fn create(
        path: &Path,
        sample_rate: u32,
        bit_depth: WavBitDepth,
    ) -> Result<Self, SampleIoError> {
        let mut opts = OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            opts.custom_flags(O_NOFOLLOW_FLAG | O_NONBLOCK_FLAG);
        }
        let file = opts
            .open(path)
            .map_err(|e| SampleIoError::Io(e.to_string()))?;
        let meta = file
            .metadata()
            .map_err(|e| SampleIoError::Io(e.to_string()))?;
        if !meta.is_file() {
            return Err(SampleIoError::Io("not a regular file".to_string()));
        }
        let mut writer = BufWriter::new(file);
        let placeholder = encode_wav_stereo_bytes(&[], &[], sample_rate, bit_depth);
        writer.write_all(&placeholder)?;
        Ok(Self {
            path: path.to_path_buf(),
            writer,
            sample_rate,
            bit_depth,
            frames_written: 0,
            finalized: false,
        })
    }

    /// Write a stereo `f32` block to disk (off-RT).
    pub fn write_stereo_block(
        &mut self,
        left: &[f32],
        right: &[f32],
    ) -> Result<usize, SampleIoError> {
        let frames = left.len().min(right.len());
        for i in 0..frames {
            let pair = [
                scrub_f32(left[i]).clamp(-1.0, 1.0),
                scrub_f32(right[i]).clamp(-1.0, 1.0),
            ];
            for s in pair {
                match self.bit_depth {
                    WavBitDepth::Pcm16 => {
                        let q = (s * 32_767.0).round().clamp(-32_768.0, 32_767.0) as i16;
                        self.writer.write_all(&q.to_le_bytes())?;
                    }
                    WavBitDepth::Pcm24 => {
                        let q = (f64::from(s) * 8_388_607.0)
                            .round()
                            .clamp(-8_388_608.0, 8_388_607.0)
                            as i32;
                        let b = q.to_le_bytes();
                        self.writer.write_all(&b[0..3])?;
                    }
                    WavBitDepth::Float32 => {
                        self.writer.write_all(&s.to_le_bytes())?;
                    }
                }
            }
            self.frames_written = self.frames_written.saturating_add(1);
        }
        Ok(frames)
    }

    /// Flush audio frames and patch the RIFF + `data` chunk byte counts on disk.
    pub fn finalize(mut self) -> Result<u64, SampleIoError> {
        self.patch_header()?;
        self.finalized = true;
        Ok(self.frames_written)
    }

    fn patch_header(&mut self) -> Result<(), SampleIoError> {
        use std::io::{Seek, SeekFrom};
        self.writer.flush()?;
        let bytes_per_sample: u64 = match self.bit_depth {
            WavBitDepth::Pcm16 => 2,
            WavBitDepth::Pcm24 => 3,
            WavBitDepth::Float32 => 4,
        };
        let data_bytes = self
            .frames_written
            .saturating_mul(2 * bytes_per_sample)
            .min(u64::from(u32::MAX)) as u32;
        let riff_size = 36u32.saturating_add(data_bytes);

        let file = self.writer.get_mut();
        file.seek(SeekFrom::Start(4))?;
        file.write_all(&riff_size.to_le_bytes())?;
        file.seek(SeekFrom::Start(40))?;
        file.write_all(&data_bytes.to_le_bytes())?;
        file.sync_all()?;
        Ok(())
    }

    #[inline]
    pub fn path(&self) -> &Path {
        &self.path
    }

    #[inline]
    pub const fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    #[inline]
    pub const fn frames_written(&self) -> u64 {
        self.frames_written
    }
}

impl Drop for WavFileWriter {
    fn drop(&mut self) {
        if !self.finalized {
            let _ = self.patch_header();
        }
    }
}

// ============================================================================
// Offline Stem Renderer (`render_offline_stems`)
// ============================================================================

/// Configuration for [`render_offline_stems`].
#[derive(Clone, Debug)]
pub struct StemRenderConfig {
    pub output_dir: PathBuf,
    pub prefix: String,
    pub total_frames: usize,
    pub bit_depth: WavBitDepth,
    /// Bitmask of racks to export as separate stereo stems (default `0xFFFF` exports active racks).
    pub rack_stems_mask: u16,
}

/// Output paths and peak telemetry from [`render_offline_stems`].
#[derive(Clone, Debug)]
pub struct StemRenderReport {
    pub master_wav: PathBuf,
    pub rack_stems: Vec<(RackId, PathBuf)>,
    pub frames_rendered: usize,
    pub master_peak: f32,
}

/// Render an [`AudioEngine`] deterministically offline into a Master WAV plus per-rack stem WAVs.
pub fn render_offline_stems(
    engine: &mut AudioEngine,
    config: &StemRenderConfig,
) -> Result<StemRenderReport, SampleIoError> {
    fs::create_dir_all(&config.output_dir)?;

    let master_path = config
        .output_dir
        .join(format!("{}-master.wav", config.prefix));
    let mut master_writer = WavFileWriter::create(&master_path, SAMPLE_RATE_HZ, config.bit_depth)?;

    let mut rack_writers: [Option<(RackId, PathBuf, WavFileWriter)>; RACK_COUNT] =
        core::array::from_fn(|_| None);
    for (r, slot) in rack_writers.iter_mut().enumerate() {
        let bit = 1u16 << r;
        if (config.rack_stems_mask & bit) != 0 {
            let rack_id = RackId::clamped(r as u8);
            let stem_path =
                config
                    .output_dir
                    .join(format!("{}-rack-{:02}.wav", config.prefix, r + 1));
            let writer = WavFileWriter::create(&stem_path, SAMPLE_RATE_HZ, config.bit_depth)?;
            *slot = Some((rack_id, stem_path, writer));
        }
    }

    let mut rendered = 0usize;
    let mut master_peak = 0.0f32;
    while rendered < config.total_frames {
        let take = (config.total_frames - rendered).min(BLOCK_FRAMES);
        let out = engine.process_block();
        for i in 0..take {
            let p = out.main_l[i].abs().max(out.main_r[i].abs());
            if p > master_peak {
                master_peak = p;
            }
        }
        master_writer.write_stereo_block(&out.main_l[..take], &out.main_r[..take])?;

        for (r, slot) in rack_writers.iter_mut().enumerate() {
            if let Some((_, _, ref mut w)) = slot {
                let (rl, rr) = engine.last_rack_block(RackId::clamped(r as u8));
                w.write_stereo_block(&rl[..take], &rr[..take])?;
            }
        }
        rendered += take;
    }

    let _ = master_writer.finalize()?;
    let mut rack_stems = Vec::new();
    for slot in rack_writers.into_iter().flatten() {
        let (rack_id, path, writer) = slot;
        let _ = writer.finalize()?;
        rack_stems.push((rack_id, path));
    }

    Ok(StemRenderReport {
        master_wav: master_path,
        rack_stems,
        frames_rendered: rendered,
        master_peak,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn w1_b01_wav_max_u32_chunk_size_returns_err_without_wraparound() {
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&28u32.to_le_bytes());
        wav.extend_from_slice(b"WAVE");
        wav.extend_from_slice(b"JUNK");
        wav.extend_from_slice(&u32::MAX.to_le_bytes());
        assert!(decode_wav_raw(&wav).is_err());

        // Trailing bytes ensure bytes.len() > 20 (where a 32-bit pos wraparound to 7 would re-enter).
        wav.extend_from_slice(&[0u8; 32]);
        assert!(decode_wav_raw(&wav).is_err());
    }

    #[test]
    fn w1_b01_aiff_max_u32_chunk_size_returns_err_without_wraparound() {
        let mut aiff = Vec::new();
        aiff.extend_from_slice(b"FORM");
        aiff.extend_from_slice(&28u32.to_be_bytes());
        aiff.extend_from_slice(b"AIFF");
        aiff.extend_from_slice(b"JUNK");
        aiff.extend_from_slice(&u32::MAX.to_be_bytes());
        assert!(decode_aiff_raw(&aiff).is_err());

        // Trailing bytes ensure bytes.len() > 20 (where a 32-bit pos wraparound to 7 would re-enter).
        aiff.extend_from_slice(&[0u8; 32]);
        assert!(decode_aiff_raw(&aiff).is_err());
    }

    #[test]
    fn checked_resampled_frame_count_uses_nearest_rounding_and_rejects_overflow() {
        assert_eq!(
            checked_resampled_frame_count(0, 4_000, SAMPLE_RATE_HZ),
            Some(0)
        );
        assert_eq!(checked_resampled_frame_count(16, 0, SAMPLE_RATE_HZ), None);
        assert_eq!(checked_resampled_frame_count(16, 4_000, 0), None);
        assert_eq!(
            checked_resampled_frame_count(usize::MAX, 4_000, SAMPLE_RATE_HZ),
            None
        );
        // 401 * 44100 / 4000 = 4421.025 -> rounded 4421.
        assert_eq!(
            checked_resampled_frame_count(401, 4_000, SAMPLE_RATE_HZ),
            Some(4_421)
        );
        // 10 * 44100 / 48000 = 9.1875 -> rounded 9.
        assert_eq!(checked_resampled_frame_count(10, 48_000, 44_100), Some(9));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn wav_writer_tracks_frames_incrementally_on_mid_block_io_error() -> Result<(), String> {
        let full = Path::new("/dev/full");
        if !full.exists() {
            return Ok(());
        }
        let mut writer = match WavFileWriter::create(full, SAMPLE_RATE_HZ, WavBitDepth::Float32) {
            Ok(writer) => writer,
            Err(SampleIoError::Io(ref msg)) if msg == "not a regular file" => return Ok(()),
            Err(other) => {
                return Err(format!("unexpected /dev/full create error: {other:?}"));
            }
        };
        let left = vec![0.25f32; 4096];
        let right = vec![-0.25f32; 4096];
        if writer.write_stereo_block(&left, &right).is_ok() {
            return Err("expected mid-block ENOSPC on /dev/full".to_string());
        }
        let frames = writer.frames_written();
        if frames == 0 || frames >= 4096 {
            return Err(format!(
                "expected partial incremental frame count, got {frames}"
            ));
        }
        Ok(())
    }

    #[test]
    fn w1_b2_01_resample_rejects_upsampled_output_over_max_decode_frames() {
        let src_frames =
            ((MAX_DECODE_FRAMES as u64 * 4_000u64) / SAMPLE_RATE_HZ as u64 + 1) as usize;
        let out_len = checked_resampled_frame_count(src_frames, 4_000, SAMPLE_RATE_HZ);
        assert!(matches!(out_len, Some(len) if len > MAX_DECODE_FRAMES));

        let raw = RawDecodedPcm {
            format: SampleFormat::Wav,
            sample_rate: 4_000,
            channels: 1,
            bits_per_sample: 16,
            left: vec![0.0f32; src_frames],
            right: vec![0.0f32; src_frames],
        };
        let result = finalize_decoded(raw, DEFAULT_OVERVIEW_BINS);
        assert!(matches!(result, Err(SampleIoError::LimitExceeded(_))));

        // Direct resample_channel guard rejects before allocating output capacity.
        let lut = KaiserPolyphaseLut::build(0.5);
        let channel_result = lut.resample_channel(&[0.0f32; 2], 1, u32::MAX);
        assert!(matches!(
            channel_result,
            Err(SampleIoError::LimitExceeded(_))
        ));

        // Public wrappers also fail closed to empty buffers instead of OOM allocating.
        let just_over = vec![0.0f32; MAX_DECODE_FRAMES / SAMPLE_RATE_HZ as usize + 1];
        assert!(resample_kaiser_sinc(&just_over, 1, SAMPLE_RATE_HZ).is_empty());
        let (left_empty, right_empty) = resample_kaiser_sinc_to_44k1(&just_over, &[], 1);
        assert!(left_empty.is_empty() && right_empty.is_empty());
        let (left_empty, right_empty) = resample_kaiser_sinc_to_44k1(&[], &just_over, 1);
        assert!(left_empty.is_empty() && right_empty.is_empty());
    }

    #[test]
    fn decode_audio_file_bounded_read_rejects_oversized_without_full_materialization(
    ) -> Result<(), String> {
        let mut path = std::env::temp_dir();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        path.push(format!("sp16_audio_oversized_{nanos}.bin"));
        let file = File::create(&path).map_err(|e| format!("create temp file: {e}"))?;
        file.set_len(128).map_err(|e| format!("set_len: {e}"))?;
        drop(file);

        let result = read_audio_file_bytes_bounded(&path, 64);
        let _ = std::fs::remove_file(&path);
        match result {
            Err(SampleIoError::LimitExceeded(_)) => Ok(()),
            Err(other) => Err(format!("expected LimitExceeded, got {other:?}")),
            Ok(bytes) => Err(format!(
                "expected LimitExceeded, got Ok(len={})",
                bytes.len()
            )),
        }
    }

    #[test]
    fn decode_audio_file_bounded_read_rejects_non_regular_files() -> Result<(), String> {
        let nanos = match std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
            Ok(d) => d.as_nanos(),
            Err(_) => 0,
        };
        let dir = std::env::temp_dir().join(format!(
            "sp16_audio_non_regular_{}_{}",
            std::process::id(),
            nanos
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).map_err(|e| format!("create temp dir: {e}"))?;
        let dir_result = read_audio_file_bytes_bounded(&dir, 1024);
        let _ = std::fs::remove_dir_all(&dir);
        match dir_result {
            Err(SampleIoError::Io(ref msg)) if msg == "not a regular file" => {}
            Err(other) => {
                return Err(format!(
                    "expected Io(not a regular file) for directory, got {other:?}"
                ))
            }
            Ok(bytes) => {
                return Err(format!(
                    "directory must be rejected, got Ok(len={})",
                    bytes.len()
                ))
            }
        }

        #[cfg(unix)]
        {
            let dev_zero = Path::new("/dev/zero");
            if dev_zero.exists() {
                let dev_result = read_audio_file_bytes_bounded(dev_zero, 1024);
                match dev_result {
                    Err(SampleIoError::Io(ref msg)) if msg == "not a regular file" => {}
                    Err(other) => {
                        return Err(format!(
                            "expected Io(not a regular file) for /dev/zero, got {other:?}"
                        ))
                    }
                    Ok(bytes) => {
                        return Err(format!(
                            "/dev/zero must be rejected, got Ok(len={})",
                            bytes.len()
                        ))
                    }
                }
            }
        }
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn wav_writer_create_rejects_symlink_targets() -> Result<(), String> {
        use std::os::unix::fs::symlink;

        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "sp16_wav_writer_symlink_{}_{}",
            std::process::id(),
            nanos
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).map_err(|e| format!("create temp dir: {e}"))?;
        let target = dir.join("target.wav");
        let link = dir.join("link.wav");
        std::fs::write(&target, b"keep").map_err(|e| format!("write target: {e}"))?;
        symlink(&target, &link).map_err(|e| format!("create symlink: {e}"))?;

        let result = WavFileWriter::create(&link, SAMPLE_RATE_HZ, WavBitDepth::Pcm16);
        let rejected = matches!(result, Err(SampleIoError::Io(_)));
        drop(result);
        let target_bytes = std::fs::read(&target).map_err(|e| format!("read target: {e}"))?;
        let _ = std::fs::remove_dir_all(&dir);
        if !rejected {
            return Err("WavFileWriter::create must reject symlink targets".to_string());
        }
        if target_bytes != b"keep" {
            return Err("symlink target must not be modified".to_string());
        }
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn wav_writer_create_rejects_non_regular_files() -> Result<(), String> {
        let dev_null = Path::new("/dev/null");
        if !dev_null.exists() {
            return Ok(());
        }
        match WavFileWriter::create(dev_null, SAMPLE_RATE_HZ, WavBitDepth::Pcm16) {
            Err(SampleIoError::Io(ref msg)) if msg == "not a regular file" => Ok(()),
            Err(other) => Err(format!(
                "expected Io(not a regular file) for /dev/null, got {other:?}"
            )),
            Ok(_) => Err("WavFileWriter::create must reject non-regular /dev/null".to_string()),
        }
    }
}
