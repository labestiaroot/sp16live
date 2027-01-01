//! Core 1 background `DiskStreamer` thread (`RtThreadRole::DiskStreamer`, `SCHED_FIFO 45`)
//! feeding consumer-acked [`StreamRing`]s for long samples (`>= 60 s` @ `44.1 kHz`).
//!
//! - **True Chunked File-Backed WAV PCM Streaming (`DISK_STREAM_IO_CHUNK_BYTES = 16 KiB`):**
//!   Reads RIFF/WAVE headers only (`< 4 KiB`) and streams `U8 / S16 / S24 / S32 / F32 / F64`
//!   (including `WAVE_FORMAT_EXTENSIBLE`) directly from `std::fs::File` in `16 KiB` chunks on
//!   Core 1 — NEVER decoding a whole `20+ MiB` WAV file into RAM!
//! - Uses lock-free `AtomicU32` futex wakeup (`sp16_hal_sys::{sys_futex_wait, sys_futex_wake}`).
//! - Streams decoded stereo chunks (`L`, `R`) into consumer-acked `StreamRing`s so the Core 3
//!   audio thread reads lock-free with `0` syscalls and `0` heap allocations and calls `ack()`
//!   strictly after rendering each block.

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;

#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;

static NEXT_STREAMER_ID: AtomicU64 = AtomicU64::new(1);

use sp16_dsp::{scrub_f32, SAMPLE_RATE_HZ};
use sp16_hal_sys::{sys_futex_wait, sys_futex_wake};

use crate::rt::{spawn_rt_thread, RtThreadConfig, RtThreadError, RtThreadRole};
use crate::sample_io::{decode_audio_file, SampleIoError};
use crate::stream_ring::StreamRing;
use crate::voice::{SampleBuffer, DEFAULT_OVERVIEW_BINS};

/// Canonical SP-16 disk-streaming length threshold (`60 s` @ `44.1 kHz` = `2,646,000` frames).
pub const DISK_STREAM_THRESHOLD_FRAMES: usize = (SAMPLE_RATE_HZ as usize) * 60;

/// Default per-channel `StreamRing` capacity (`16,384` frames ~= `371 ms` @ `44.1 kHz`).
pub const DEFAULT_STREAM_RING_FRAMES: usize = 16_384;

/// Chunk size filled per background disk-stream refill iteration (`2,048` frames).
pub const STREAM_REFILL_CHUNK_FRAMES: usize = 2_048;

/// Fixed file I/O read chunk size for true chunked WAV streaming on Core 1 (`16 KiB`).
pub const DISK_STREAM_IO_CHUNK_BYTES: usize = 16 * 1024;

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

/// Immutable backing PCM source streamed by [`DiskStreamer`].
#[derive(Clone, Debug)]
pub enum DiskStreamSource {
    /// Pre-decoded stereo PCM vectors (used for tests or memory-backed assets).
    MemoryStereo { left: Arc<[f32]>, right: Arc<[f32]> },
    /// Audio file path: WAV PCM/IEEE-float streams directly from `File` in 16 KiB chunks
    /// (zero full-file RAM decode); non-WAV formats (FLAC/AIFF) fall back cleanly.
    FilePath(PathBuf),
}

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
enum WavSampleEncoding {
    PcmU8,
    PcmS16,
    PcmS24,
    PcmS32,
    IeeeF32,
    IeeeF64,
}

#[derive(Copy, Clone, Debug)]
struct WavStreamHeader {
    data_offset: u64,
    sample_rate: u32,
    channels: u16,
    block_align: usize,
    bytes_per_sample: usize,
    encoding: WavSampleEncoding,
    total_src_frames: usize,
    total_out_frames: usize,
}

struct WavFileStream {
    file: File,
    hdr: WavStreamHeader,
    io_buf: Box<[u8]>,
    chunk_l: Box<[f32]>,
    chunk_r: Box<[f32]>,
    resample_buf_l: Box<[f32]>,
    resample_buf_r: Box<[f32]>,
    src_frame_pos: usize,
    buf_start_src: usize,
    buf_valid: usize,
    out_frame_pos: usize,
}

impl WavFileStream {
    fn open(path: &Path) -> Result<Option<Self>, SampleIoError> {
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
        let file_len = meta.len();
        if file_len < 44 {
            return Ok(None);
        }

        let mut riff = [0u8; 12];
        file.read_exact(&mut riff)
            .map_err(|e| SampleIoError::Io(e.to_string()))?;
        if &riff[0..4] != b"RIFF" || &riff[8..12] != b"WAVE" {
            return Ok(None);
        }

        let mut fmt_tag: Option<u16> = None;
        let mut channels: u16 = 0;
        let mut sample_rate: u32 = 0;
        let mut bits_per_sample: u16 = 0;
        let mut block_align: u16 = 0;
        let mut ext_subformat: Option<u16> = None;
        let mut data_offset: Option<u64> = None;
        let mut data_bytes: u64 = 0;

        let mut pos = 12u64;
        while pos + 8 <= file_len {
            file.seek(SeekFrom::Start(pos))
                .map_err(|e| SampleIoError::Io(e.to_string()))?;
            let mut chdr = [0u8; 8];
            if file.read_exact(&mut chdr).is_err() {
                break;
            }
            let chunk_id = [chdr[0], chdr[1], chdr[2], chdr[3]];
            let chunk_size = u64::from(u32::from_le_bytes([chdr[4], chdr[5], chdr[6], chdr[7]]));
            let payload_start = pos + 8;

            if &chunk_id == b"fmt " && chunk_size >= 16 {
                let read_len = chunk_size.min(64) as usize;
                let mut fbuf = [0u8; 64];
                file.read_exact(&mut fbuf[..read_len])
                    .map_err(|e| SampleIoError::Io(e.to_string()))?;
                fmt_tag = Some(u16::from_le_bytes([fbuf[0], fbuf[1]]));
                channels = u16::from_le_bytes([fbuf[2], fbuf[3]]);
                sample_rate = u32::from_le_bytes([fbuf[4], fbuf[5], fbuf[6], fbuf[7]]);
                block_align = u16::from_le_bytes([fbuf[12], fbuf[13]]);
                bits_per_sample = u16::from_le_bytes([fbuf[14], fbuf[15]]);
                if fmt_tag == Some(0xFFFE) && read_len >= 40 {
                    ext_subformat = Some(u16::from_le_bytes([fbuf[24], fbuf[25]]));
                }
            } else if &chunk_id == b"data" {
                data_offset = Some(payload_start);
                data_bytes = chunk_size.min(file_len.saturating_sub(payload_start));
            }

            if fmt_tag.is_some() && data_offset.is_some() {
                break;
            }

            let padded = chunk_size + (chunk_size & 1);
            pos = payload_start.saturating_add(padded);
        }

        let (Some(raw_tag), Some(d_off)) = (fmt_tag, data_offset) else {
            return Ok(None);
        };
        let eff_tag = if raw_tag == 0xFFFE {
            match ext_subformat {
                Some(t) => t,
                None => return Ok(None),
            }
        } else {
            raw_tag
        };

        if channels == 0 || channels > 8 || !(4_000..=384_000).contains(&sample_rate) {
            return Ok(None);
        }

        let encoding = match (eff_tag, bits_per_sample) {
            (1, 8) => WavSampleEncoding::PcmU8,
            (1, 16) => WavSampleEncoding::PcmS16,
            (1, 24) => WavSampleEncoding::PcmS24,
            (1, 32) => WavSampleEncoding::PcmS32,
            (3, 32) => WavSampleEncoding::IeeeF32,
            (3, 64) => WavSampleEncoding::IeeeF64,
            _ => return Ok(None),
        };
        let bytes_per_sample = usize::from(bits_per_sample / 8);
        let min_align = usize::from(channels).saturating_mul(bytes_per_sample);
        let align = usize::from(block_align).max(min_align);
        if align == 0 || align > DISK_STREAM_IO_CHUNK_BYTES {
            return Ok(None);
        }

        let total_src_frames = (data_bytes / (align as u64)) as usize;
        let total_out_frames = if sample_rate == SAMPLE_RATE_HZ {
            total_src_frames
        } else {
            let ratio = f64::from(SAMPLE_RATE_HZ) / f64::from(sample_rate);
            ((total_src_frames as f64) * ratio).round() as usize
        };

        file.seek(SeekFrom::Start(d_off))
            .map_err(|e| SampleIoError::Io(e.to_string()))?;

        let hdr = WavStreamHeader {
            data_offset: d_off,
            sample_rate,
            channels,
            block_align: align,
            bytes_per_sample,
            encoding,
            total_src_frames,
            total_out_frames,
        };

        let max_io_frames = (DISK_STREAM_IO_CHUNK_BYTES / align).max(1);
        Ok(Some(Self {
            file,
            hdr,
            io_buf: vec![0u8; DISK_STREAM_IO_CHUNK_BYTES].into_boxed_slice(),
            chunk_l: vec![0.0f32; max_io_frames.max(STREAM_REFILL_CHUNK_FRAMES)].into_boxed_slice(),
            chunk_r: vec![0.0f32; max_io_frames.max(STREAM_REFILL_CHUNK_FRAMES)].into_boxed_slice(),
            resample_buf_l: vec![0.0f32; STREAM_REFILL_CHUNK_FRAMES].into_boxed_slice(),
            resample_buf_r: vec![0.0f32; STREAM_REFILL_CHUNK_FRAMES].into_boxed_slice(),
            src_frame_pos: 0,
            buf_start_src: 0,
            buf_valid: 0,
            out_frame_pos: 0,
        }))
    }

    #[inline]
    fn total_out_frames(&self) -> usize {
        self.hdr.total_out_frames
    }

    fn seek_out_frame(&mut self, out_frame: usize) {
        let clamped_out = out_frame.min(self.hdr.total_out_frames);
        let src_frame = if self.hdr.sample_rate == SAMPLE_RATE_HZ {
            clamped_out
        } else {
            let ratio = f64::from(self.hdr.sample_rate) / f64::from(SAMPLE_RATE_HZ);
            (((clamped_out as f64) * ratio).floor() as usize).min(self.hdr.total_src_frames)
        };
        let byte_off = self
            .hdr
            .data_offset
            .saturating_add((src_frame as u64).saturating_mul(self.hdr.block_align as u64));
        if self.file.seek(SeekFrom::Start(byte_off)).is_ok() {
            self.src_frame_pos = src_frame;
            self.buf_start_src = src_frame;
            self.buf_valid = 0;
            self.out_frame_pos = clamped_out;
        }
    }

    fn refill_src_from(&mut self, start_frame: usize) -> usize {
        let start = start_frame.min(self.hdr.total_src_frames);
        let byte_off = self
            .hdr
            .data_offset
            .saturating_add((start as u64).saturating_mul(self.hdr.block_align as u64));
        if self.file.seek(SeekFrom::Start(byte_off)).is_err() {
            self.buf_valid = 0;
            return 0;
        }
        self.src_frame_pos = start;
        let got = self.read_src_frames_chunk(self.chunk_l.len());
        self.buf_start_src = start;
        self.buf_valid = got;
        got
    }

    #[inline]
    fn decode_sample(encoding: WavSampleEncoding, raw: &[u8]) -> f32 {
        let s = match encoding {
            WavSampleEncoding::PcmU8 => (f32::from(raw[0]) - 128.0) * (1.0 / 128.0),
            WavSampleEncoding::PcmS16 => {
                f32::from(i16::from_le_bytes([raw[0], raw[1]])) * (1.0 / 32_768.0)
            }
            WavSampleEncoding::PcmS24 => {
                let sign = if (raw[2] & 0x80) != 0 { 0xFF } else { 0x00 };
                let v = i32::from_le_bytes([raw[0], raw[1], raw[2], sign]);
                (v as f32) * (1.0 / 8_388_608.0)
            }
            WavSampleEncoding::PcmS32 => {
                let v = i32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
                (v as f32) * (1.0 / 2_147_483_648.0)
            }
            WavSampleEncoding::IeeeF32 => f32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]),
            WavSampleEncoding::IeeeF64 => f64::from_le_bytes([
                raw[0], raw[1], raw[2], raw[3], raw[4], raw[5], raw[6], raw[7],
            ]) as f32,
        };
        scrub_f32(s).clamp(-1.0, 1.0)
    }

    fn read_src_frames_chunk(&mut self, max_frames: usize) -> usize {
        let rem_src = self.hdr.total_src_frames.saturating_sub(self.src_frame_pos);
        if rem_src == 0 || max_frames == 0 {
            return 0;
        }
        let max_by_io = (self.io_buf.len() / self.hdr.block_align).max(1);
        let want_frames = max_frames
            .min(rem_src)
            .min(max_by_io)
            .min(self.chunk_l.len());
        let want_bytes = want_frames * self.hdr.block_align;

        let mut read_total = 0usize;
        while read_total < want_bytes {
            match self.file.read(&mut self.io_buf[read_total..want_bytes]) {
                Ok(0) => break,
                Ok(n) => read_total += n,
                Err(_) => break,
            }
        }
        let got_frames = read_total / self.hdr.block_align;
        let align = self.hdr.block_align;
        if got_frames == 0 {
            if read_total > 0 && read_total % align != 0 {
                let _ = self.realign_to_src_frame_pos();
            }
            return 0;
        }

        let ch = usize::from(self.hdr.channels);
        let bps = self.hdr.bytes_per_sample;
        let enc = self.hdr.encoding;

        for f in 0..got_frames {
            let base = f * align;
            let (l, r) = match ch {
                1 => {
                    let s = Self::decode_sample(enc, &self.io_buf[base..base + bps]);
                    (s, s)
                }
                2 => {
                    let sl = Self::decode_sample(enc, &self.io_buf[base..base + bps]);
                    let sr = Self::decode_sample(enc, &self.io_buf[base + bps..base + 2 * bps]);
                    (sl, sr)
                }
                n => {
                    let mut sum_l = 0.0f32;
                    let mut sum_r = 0.0f32;
                    let mut lc = 0u32;
                    let mut rc = 0u32;
                    for c in 0..n {
                        let off = base + c * bps;
                        let s = Self::decode_sample(enc, &self.io_buf[off..off + bps]);
                        if c % 2 == 0 {
                            sum_l += s;
                            lc += 1;
                        } else {
                            sum_r += s;
                            rc += 1;
                        }
                    }
                    let ol = if lc > 0 { sum_l / (lc as f32) } else { 0.0 };
                    let or = if rc > 0 { sum_r / (rc as f32) } else { ol };
                    (scrub_f32(ol), scrub_f32(or))
                }
            };
            self.chunk_l[f] = l;
            self.chunk_r[f] = r;
        }

        self.src_frame_pos = self.src_frame_pos.saturating_add(got_frames);
        if read_total > 0 && read_total % align != 0 {
            let _ = self.realign_to_src_frame_pos();
        }
        got_frames
    }

    fn realign_to_src_frame_pos(&mut self) -> bool {
        let byte_off = (self.src_frame_pos as u64)
            .saturating_mul(self.hdr.block_align as u64)
            .saturating_add(self.hdr.data_offset);
        self.file
            .seek(SeekFrom::Start(byte_off))
            .map(|_| true)
            .unwrap_or(false)
    }

    /// Read up to `want_out_frames` (`<= STREAM_REFILL_CHUNK_FRAMES`) stereo frames at `44.1 kHz`
    /// directly from disk in bounded `16 KiB` chunks (zero full-file RAM decode).
    fn read_out_chunk(&mut self, want_out_frames: usize) -> (&[f32], &[f32]) {
        let cap = want_out_frames.min(STREAM_REFILL_CHUNK_FRAMES);
        if cap == 0 {
            return (&[], &[]);
        }
        if self.hdr.sample_rate == SAMPLE_RATE_HZ {
            let got = self.read_src_frames_chunk(cap);
            self.out_frame_pos = self.out_frame_pos.saturating_add(got);
            return (&self.chunk_l[..got], &self.chunk_r[..got]);
        }

        // Chunked linear resampling for non-44.1 kHz WAV streams (bounded constant RAM),
        // carrying the exact absolute output-frame fractional phase across chunk boundaries.
        let ratio = f64::from(self.hdr.sample_rate) / f64::from(SAMPLE_RATE_HZ);
        let mut out_n = 0usize;
        while out_n < cap && self.out_frame_pos < self.hdr.total_out_frames {
            let pos = (self.out_frame_pos as f64) * ratio;
            let i0 = pos.floor() as usize;
            if i0 >= self.hdr.total_src_frames {
                break;
            }
            let i1 = (i0 + 1).min(self.hdr.total_src_frames - 1);
            let buf_end = self.buf_start_src.saturating_add(self.buf_valid);
            if self.buf_valid == 0 || i0 < self.buf_start_src || i1 >= buf_end {
                let got = self.refill_src_from(i0);
                if got == 0 {
                    break;
                }
            }
            if i0 < self.buf_start_src {
                break;
            }
            let idx0 = i0 - self.buf_start_src;
            let idx1 = i1.saturating_sub(self.buf_start_src);
            if idx0 >= self.buf_valid || idx1 >= self.buf_valid {
                break;
            }
            let frac = (pos - (i0 as f64)) as f32;
            self.resample_buf_l[out_n] =
                scrub_f32(self.chunk_l[idx0] + (self.chunk_l[idx1] - self.chunk_l[idx0]) * frac);
            self.resample_buf_r[out_n] =
                scrub_f32(self.chunk_r[idx0] + (self.chunk_r[idx1] - self.chunk_r[idx0]) * frac);
            out_n += 1;
            self.out_frame_pos = self.out_frame_pos.saturating_add(1);
        }
        if out_n == 0 {
            return (&[], &[]);
        }
        (&self.resample_buf_l[..out_n], &self.resample_buf_r[..out_n])
    }
}

enum StreamBackend {
    Memory {
        left: Arc<[f32]>,
        right: Arc<[f32]>,
        len: usize,
        cursor: usize,
    },
    FileWav(Box<WavFileStream>),
}

impl StreamBackend {
    fn total_frames(&self) -> usize {
        match self {
            Self::Memory { len, .. } => *len,
            Self::FileWav(w) => w.total_out_frames(),
        }
    }

    fn seek_frame(&mut self, frame: usize) {
        match self {
            Self::Memory { len, cursor, .. } => {
                *cursor = frame.min(*len);
            }
            Self::FileWav(w) => w.seek_out_frame(frame),
        }
    }

    fn push_chunk_into(
        &mut self,
        shared: &StreamerShared,
        max_frames: usize,
        end_frame: usize,
    ) -> (usize, bool) {
        match self {
            Self::Memory {
                left,
                right,
                len,
                cursor,
            } => {
                if *cursor >= *len {
                    return (0, true);
                }
                let end_limit = end_frame.min(*len);
                if *cursor >= end_limit {
                    return (0, true);
                }
                let chunk = max_frames
                    .min(STREAM_REFILL_CHUNK_FRAMES)
                    .min(end_limit.saturating_sub(*cursor));
                if chunk == 0 {
                    return (0, *cursor >= end_limit);
                }
                let pl = shared.ring_l.push(&left[*cursor..*cursor + chunk]);
                let pr = shared.ring_r.push(&right[*cursor..*cursor + chunk]);
                let pushed = pl.min(pr);
                *cursor = cursor.saturating_add(pushed);
                (pushed, *cursor >= end_limit)
            }
            Self::FileWav(wav) => {
                let total = wav.hdr.total_out_frames;
                let end_limit = end_frame.min(total);
                if wav.out_frame_pos >= end_limit {
                    return (0, true);
                }
                let region_rem = end_limit.saturating_sub(wav.out_frame_pos);
                let start_pos = wav.out_frame_pos;
                let (sl, sr) = wav.read_out_chunk(max_frames.min(region_rem));
                if sl.is_empty() {
                    return (0, wav.out_frame_pos >= end_limit);
                }
                let got = sl.len().min(sr.len());
                let pl = shared.ring_l.push(&sl[..got]);
                let pr = shared.ring_r.push(&sr[..got]);
                let pushed = pl.min(pr);
                if pushed < got {
                    // Partial ring push (e.g. a short free window at a partial-block
                    // region wrap): rewind the file cursor to the first unpushed frame
                    // so the remainder is re-read on the next refill instead of being
                    // silently dropped past `end_frame`/the loop seam.
                    wav.seek_out_frame(start_pos.saturating_add(pushed));
                }
                let at_eof = pushed >= got && wav.out_frame_pos >= end_limit;
                (pushed, at_eof)
            }
        }
    }
}

struct StreamerShared {
    ring_l: StreamRing,
    ring_r: StreamRing,
    wake_futex: AtomicU32,
    ready_futex: AtomicU32,
    playing: AtomicBool,
    looping: AtomicBool,
    eof: AtomicBool,
    shutdown: AtomicBool,
    seek_target_frame: AtomicUsize,
    loop_start_frame: AtomicUsize,
    end_frame: AtomicUsize,
    seek_gen: AtomicU64,
    seek_ack_gen: AtomicU64,
    total_frames: AtomicUsize,
    streamed_frames: AtomicU64,
    underrun_count: AtomicU64,
    file_backed: AtomicBool,
    instance_id: u64,
}

impl StreamerShared {
    fn new(ring_frames: usize, file_backed: bool) -> Self {
        let mut instance_id = NEXT_STREAMER_ID.fetch_add(1, Ordering::Relaxed);
        if instance_id == 0 {
            instance_id = NEXT_STREAMER_ID.fetch_add(1, Ordering::Relaxed);
        }
        Self {
            ring_l: StreamRing::new_power_of_two(ring_frames),
            ring_r: StreamRing::new_power_of_two(ring_frames),
            wake_futex: AtomicU32::new(0),
            ready_futex: AtomicU32::new(0),
            playing: AtomicBool::new(false),
            looping: AtomicBool::new(false),
            eof: AtomicBool::new(false),
            shutdown: AtomicBool::new(false),
            seek_target_frame: AtomicUsize::new(0),
            loop_start_frame: AtomicUsize::new(0),
            end_frame: AtomicUsize::new(usize::MAX),
            seek_gen: AtomicU64::new(0),
            seek_ack_gen: AtomicU64::new(0),
            total_frames: AtomicUsize::new(0),
            streamed_frames: AtomicU64::new(0),
            underrun_count: AtomicU64::new(0),
            file_backed: AtomicBool::new(file_backed),
            instance_id,
        }
    }

    #[inline]
    fn wake_worker(&self) {
        self.wake_futex.fetch_add(1, Ordering::AcqRel);
        let _ = sys_futex_wake(&self.wake_futex, 1);
    }

    #[inline]
    fn publish_seek_region(
        &self,
        seek_target_frame: usize,
        looping: bool,
        loop_start_frame: usize,
        end_frame: usize,
    ) {
        // Even/odd seqlock on seek_gen: odd = write in progress, even = stable.
        // Readers retry until they observe the same even seq before/after snapshot.
        let seq = loop {
            let cur = self.seek_gen.load(Ordering::Acquire);
            if cur % 2 != 0 {
                core::hint::spin_loop();
                continue;
            }
            if self
                .seek_gen
                .compare_exchange_weak(
                    cur,
                    cur.wrapping_add(1),
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
                .is_ok()
            {
                break cur;
            }
        };
        self.looping.store(looping, Ordering::Release);
        self.loop_start_frame
            .store(loop_start_frame, Ordering::Release);
        self.end_frame.store(end_frame, Ordering::Release);
        self.seek_target_frame
            .store(seek_target_frame, Ordering::Release);
        self.eof.store(false, Ordering::Release);
        self.seek_gen.store(seq.wrapping_add(2), Ordering::Release);
        self.wake_worker();
    }

    #[inline]
    fn load_seek_region_snapshot(&self) -> (u64, usize, usize, usize, bool) {
        loop {
            let seq1 = self.seek_gen.load(Ordering::Acquire);
            if seq1 % 2 != 0 {
                core::hint::spin_loop();
                continue;
            }
            let seek_target = self.seek_target_frame.load(Ordering::Acquire);
            let loop_start = self.loop_start_frame.load(Ordering::Acquire);
            let end_frame = self.end_frame.load(Ordering::Acquire);
            let looping = self.looping.load(Ordering::Acquire);
            let seq2 = self.seek_gen.load(Ordering::Acquire);
            if seq1 == seq2 && seq2 % 2 == 0 {
                return (seq2, seek_target, loop_start, end_frame, looping);
            }
            core::hint::spin_loop();
        }
    }
}

/// Failure modes when spawning a [`DiskStreamer`].
#[derive(Debug)]
pub enum DiskStreamerError {
    Spawn(RtThreadError),
    Decode(SampleIoError),
}

/// Core 1 background `DiskStreamer` feeding lock-free consumer-acked stereo `StreamRing`s.
pub struct DiskStreamer {
    shared: Arc<StreamerShared>,
    worker: Option<JoinHandle<()>>,
}

impl core::fmt::Debug for DiskStreamer {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("DiskStreamer")
            .field("total_frames", &self.total_frames())
            .field("file_backed", &self.is_file_backed_streaming())
            .field("playing", &self.is_playing())
            .field("eof", &self.is_eof())
            .finish()
    }
}

impl DiskStreamer {
    /// Returns `true` when `frame_count >= DISK_STREAM_THRESHOLD_FRAMES` (`60 s` @ `44.1 kHz`).
    #[inline]
    pub const fn should_stream_from_disk(frame_count: usize) -> bool {
        frame_count >= DISK_STREAM_THRESHOLD_FRAMES
    }

    /// Monotonic non-zero instance ID for this streamer.
    #[inline]
    pub fn instance_id(&self) -> u64 {
        self.shared.instance_id
    }

    /// Spawn a Core 1 `DiskStreamer` thread (`RtThreadRole::DiskStreamer`, `SCHED_FIFO 45`).
    ///
    /// For WAV PCM / IEEE-float files, opens `std::fs::File` and streams directly in `16 KiB`
    /// chunks with **zero full-file RAM decode**. Non-WAV compressed formats (FLAC/AIFF) fall back
    /// cleanly to `decode_audio_file`.
    pub fn spawn(source: DiskStreamSource, ring_frames: usize) -> Result<Self, DiskStreamerError> {
        let (backend, file_backed) = match source {
            DiskStreamSource::MemoryStereo { left, right } => {
                let len = left.len().min(right.len());
                (
                    StreamBackend::Memory {
                        left,
                        right,
                        len,
                        cursor: 0,
                    },
                    false,
                )
            }
            DiskStreamSource::FilePath(path) => {
                if let Some(wav_stream) =
                    WavFileStream::open(&path).map_err(DiskStreamerError::Decode)?
                {
                    (StreamBackend::FileWav(Box::new(wav_stream)), true)
                } else {
                    let decoded = decode_audio_file(&path).map_err(DiskStreamerError::Decode)?;
                    let len = decoded.left.len().min(decoded.right.len());
                    (
                        StreamBackend::Memory {
                            left: Arc::from(decoded.left.into_boxed_slice()),
                            right: Arc::from(decoded.right.into_boxed_slice()),
                            len,
                            cursor: 0,
                        },
                        false,
                    )
                }
            }
        };

        let len = backend.total_frames();
        let shared = Arc::new(StreamerShared::new(ring_frames.max(256), file_backed));
        shared.total_frames.store(len, Ordering::Release);

        let worker_shared = Arc::clone(&shared);
        let cfg = RtThreadConfig::for_role(RtThreadRole::DiskStreamer);
        let handle = spawn_rt_thread(cfg, move |_report| {
            worker_shared.ready_futex.store(1, Ordering::Release);
            let _ = sys_futex_wake(&worker_shared.ready_futex, u32::MAX);
            disk_streamer_loop(&worker_shared, backend);
        })
        .map_err(DiskStreamerError::Spawn)?;

        while shared.ready_futex.load(Ordering::Acquire) == 0 {
            let _ = sys_futex_wait(&shared.ready_futex, 0, Some(10_000));
        }

        Ok(Self {
            shared,
            worker: Some(handle),
        })
    }

    /// Open a long WAV file reading ONLY its RAM pre-roll head (`head_frames`, e.g. `16,384`
    /// frames = `128 KiB`) into a [`SampleBuffer`] and attaching a true chunked file-backed
    /// [`DiskStreamer`] pre-positioned at `head_frames` — NEVER loading the full file into RAM!
    pub fn open_wav_with_head(
        path: PathBuf,
        head_frames: usize,
        ring_frames: usize,
    ) -> Result<SampleBuffer, DiskStreamerError> {
        let mut head_l = Vec::with_capacity(head_frames.min(DEFAULT_STREAM_RING_FRAMES * 4));
        let mut head_r = Vec::with_capacity(head_frames.min(DEFAULT_STREAM_RING_FRAMES * 4));
        if let Some(mut wav) = WavFileStream::open(&path).map_err(DiskStreamerError::Decode)? {
            let target = head_frames.min(wav.total_out_frames());
            while head_l.len() < target {
                let want = (target - head_l.len()).min(STREAM_REFILL_CHUNK_FRAMES);
                let (sl, sr) = wav.read_out_chunk(want);
                if sl.is_empty() {
                    break;
                }
                head_l.extend_from_slice(sl);
                head_r.extend_from_slice(sr);
            }
        } else {
            let decoded = decode_audio_file(&path).map_err(DiskStreamerError::Decode)?;
            let take = head_frames.min(decoded.left.len()).min(decoded.right.len());
            head_l.extend_from_slice(&decoded.left[..take]);
            head_r.extend_from_slice(&decoded.right[..take]);
        }

        let streamer = Arc::new(Self::spawn(DiskStreamSource::FilePath(path), ring_frames)?);
        let head_len = head_l.len();
        streamer.seek_frame(head_len);
        streamer.start(false);

        Ok(SampleBuffer::from_stereo(&head_l, &head_r)
            .with_overview_peaks(DEFAULT_OVERVIEW_BINS)
            .with_disk_streamer(streamer))
    }

    /// Returns `true` when this streamer reads WAV PCM directly from disk in 16 KiB chunks
    /// (zero full-file RAM decode).
    #[inline]
    pub fn is_file_backed_streaming(&self) -> bool {
        self.shared.file_backed.load(Ordering::Acquire)
    }

    /// Start (or resume) background streaming and prefill the consumer-acked ring.
    pub fn start(&self, looping: bool) {
        // `start()` is a non-seek resume and MUST NOT advance `seek_gen`, which gates
        // `read_stereo_block()` seek suppression.
        self.shared.looping.store(looping, Ordering::Release);
        self.shared.eof.store(false, Ordering::Release);
        self.shared.playing.store(true, Ordering::Release);
        self.shared.wake_worker();
    }

    /// Pause background streaming.
    pub fn stop(&self) {
        self.shared.playing.store(false, Ordering::Release);
        self.shared.wake_worker();
    }

    /// Request lock-free seek to `frame` on the Core 1 streamer thread (resets region bounds
    /// to the full sample).
    pub fn seek_frame(&self, frame: usize) {
        let total = self.shared.total_frames.load(Ordering::Acquire);
        let end = if total == 0 { usize::MAX } else { total };
        let target = frame.min(if end == usize::MAX { frame } else { end });
        self.shared.publish_seek_region(target, false, 0, end);
    }

    /// RT consumer-side lock-free re-arm (seek + start, 0 heap allocs).
    ///
    /// Called by `GlobalVoicePool` when triggering a voice on a disk-streamed `SampleBuffer`
    /// so Core 1 flushes via `discard_producer()` and prefills from `start_frame` while Core 3
    /// plays the zero-latency RAM head.
    pub fn rearm_for_voice_rt(&self, start_frame: usize, looping: bool) {
        let total = self.shared.total_frames.load(Ordering::Acquire);
        self.rearm_for_voice_rt_region(start_frame, looping, 0, total);
    }

    /// RT consumer-side lock-free re-arm constrained to a `[loop_start_frame, end_frame)` slice
    /// region (zero heap allocs): looping wraps at `end_frame` back to `loop_start_frame` instead
    /// of reading past `end_frame` to file EOF and restarting at `0`.
    pub fn rearm_for_voice_rt_region(
        &self,
        start_frame: usize,
        looping: bool,
        loop_start_frame: usize,
        end_frame: usize,
    ) {
        let total = self.shared.total_frames.load(Ordering::Acquire);
        let end = if end_frame == usize::MAX {
            total
        } else {
            end_frame.min(total)
        };
        let loop_start = loop_start_frame.min(end);
        let start = start_frame.min(end);
        // Consumer-owned SPSC flush BEFORE waking Core 1: frees a full ring immediately so
        // Core 1 can prefill the new region while Core 3 plays the RAM pre-roll head.
        self.shared.playing.store(false, Ordering::Release);
        let _ = self.shared.ring_l.discard_available();
        let _ = self.shared.ring_r.discard_available();
        self.shared
            .publish_seek_region(start, looping, loop_start, end);
        self.shared.playing.store(true, Ordering::Release);
        self.shared.wake_worker();
    }

    /// Lock-free RT consumer read into `(out_l, out_r)` followed by explicit `ack()`!
    ///
    /// Zero syscalls on fast path; wakes Core 1 streamer via futex when ring drops below 50%.
    pub fn read_stereo_block(&self, out_l: &mut [f32], out_r: &mut [f32]) -> usize {
        let want = out_l.len().min(out_r.len());
        if want == 0 {
            return 0;
        }
        let req_gen = self.shared.seek_gen.load(Ordering::Acquire);
        if req_gen != self.shared.seek_ack_gen.load(Ordering::Acquire) {
            for s in &mut out_l[..want] {
                *s = 0.0;
            }
            for s in &mut out_r[..want] {
                *s = 0.0;
            }
            return 0;
        }
        let avail = self
            .shared
            .ring_l
            .available_to_read()
            .min(self.shared.ring_r.available_to_read());
        let to_read = want.min(avail);
        if to_read < want && self.shared.playing.load(Ordering::Acquire) && !self.is_eof() {
            self.shared.underrun_count.fetch_add(1, Ordering::Relaxed);
        }

        let rl = self.shared.ring_l.read(&mut out_l[..to_read]);
        let rr = self.shared.ring_r.read(&mut out_r[..to_read]);
        let n = rl.min(rr);

        // Zero-fill any tail on underrun/EOF and scrub.
        for s in &mut out_l[n..want] {
            *s = 0.0;
        }
        for s in &mut out_r[n..want] {
            *s = 0.0;
        }
        for i in 0..n {
            out_l[i] = scrub_f32(out_l[i]);
            out_r[i] = scrub_f32(out_r[i]);
        }

        // Consumer-ack strictly AFTER copying samples out of the ring!
        let _ = self.shared.ring_l.ack(rl);
        let _ = self.shared.ring_r.ack(rr);

        if self.shared.ring_l.available_to_read() < self.shared.ring_l.capacity() / 2 {
            self.shared.wake_worker();
        }
        n
    }

    #[inline]
    pub fn available_frames(&self) -> usize {
        if self.shared.seek_gen.load(Ordering::Acquire)
            != self.shared.seek_ack_gen.load(Ordering::Acquire)
        {
            return 0;
        }
        self.shared
            .ring_l
            .available_to_read()
            .min(self.shared.ring_r.available_to_read())
    }

    #[inline]
    pub fn ring_capacity(&self) -> usize {
        self.shared.ring_l.capacity()
    }

    #[inline]
    pub fn total_frames(&self) -> usize {
        self.shared.total_frames.load(Ordering::Acquire)
    }

    #[inline]
    pub fn streamed_frames(&self) -> u64 {
        self.shared.streamed_frames.load(Ordering::Acquire)
    }

    #[inline]
    pub fn underrun_count(&self) -> u64 {
        self.shared.underrun_count.load(Ordering::Acquire)
    }

    #[inline]
    pub fn is_eof(&self) -> bool {
        self.shared.eof.load(Ordering::Acquire)
    }

    #[inline]
    pub fn is_playing(&self) -> bool {
        self.shared.playing.load(Ordering::Acquire)
    }
}

impl Drop for DiskStreamer {
    fn drop(&mut self) {
        self.shared.shutdown.store(true, Ordering::Release);
        self.shared.wake_futex.fetch_add(1, Ordering::AcqRel);
        let _ = sys_futex_wake(&self.shared.wake_futex, u32::MAX);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

fn disk_streamer_loop(shared: &StreamerShared, mut backend: StreamBackend) {
    let len = backend.total_frames();

    loop {
        if shared.shutdown.load(Ordering::Acquire) {
            return;
        }

        // Seqlock snapshot: load seek_gen first (Acquire) then read all region/target
        // fields and only accept them when the same even generation is observed again.
        let (seek_gen, seek_target_raw, loop_start_raw, region_end_raw, looping) =
            shared.load_seek_region_snapshot();
        let region_end = region_end_raw.min(len);
        let loop_start = loop_start_raw.min(region_end);
        let seek_target = seek_target_raw.min(region_end);

        if seek_gen != shared.seek_ack_gen.load(Ordering::Relaxed) {
            if shared.seek_gen.load(Ordering::Acquire) != seek_gen {
                continue;
            }
            backend.seek_frame(seek_target);
            let _ = shared.ring_l.discard_producer();
            let _ = shared.ring_r.discard_producer();
            shared.eof.store(false, Ordering::Release);
            shared.seek_ack_gen.store(seek_gen, Ordering::Release);
            if shared.seek_gen.load(Ordering::Acquire) != seek_gen {
                continue;
            }
        }

        let playing = shared.playing.load(Ordering::Acquire);
        let loop_wrap = looping && region_end > loop_start;

        if playing && region_end > 0 {
            let free = shared
                .ring_l
                .free_to_write()
                .min(shared.ring_r.free_to_write());
            if free > 0 && !shared.eof.load(Ordering::Acquire) {
                let want = free.min(STREAM_REFILL_CHUNK_FRAMES);
                let (pushed, at_eof) = backend.push_chunk_into(shared, want, region_end);
                if pushed > 0 {
                    shared
                        .streamed_frames
                        .fetch_add(pushed as u64, Ordering::Relaxed);
                }
                if at_eof {
                    if loop_wrap {
                        backend.seek_frame(loop_start);
                    } else {
                        shared.eof.store(true, Ordering::Release);
                    }
                }
                if pushed > 0 || (at_eof && loop_wrap) {
                    continue;
                }
            }
        }

        let wake_word = shared.wake_futex.load(Ordering::Acquire);
        if shared.shutdown.load(Ordering::Acquire) {
            return;
        }
        if shared.seek_gen.load(Ordering::Acquire) != shared.seek_ack_gen.load(Ordering::Relaxed) {
            continue;
        }
        let _ = sys_futex_wait(&shared.wake_futex, wake_word, Some(5_000));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sample_io::{encode_wav_stereo_bytes, WavBitDepth};
    use std::time::{Duration, Instant};

    fn wait_until(timeout: Duration, mut cond: impl FnMut() -> bool) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if cond() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        cond()
    }

    #[test]
    fn disk_streamer_rearm_region_loops_at_end_frame_back_to_loop_start() -> Result<(), String> {
        let total = 4096usize;
        let left: Arc<[f32]> = (0..total)
            .map(|i| (i as f32) * 0.01)
            .collect::<Vec<_>>()
            .into();
        let right: Arc<[f32]> = (0..total)
            .map(|i| -(i as f32) * 0.01)
            .collect::<Vec<_>>()
            .into();
        let streamer = DiskStreamer::spawn(DiskStreamSource::MemoryStereo { left, right }, 512)
            .map_err(|e| format!("spawn failed: {e:?}"))?;
        streamer.rearm_for_voice_rt_region(600, true, 512, 1024);
        let mut consumed = 0usize;
        let mut l = [0.0f32; 64];
        let mut r = [0.0f32; 64];
        while consumed < 1_200 {
            assert!(wait_until(Duration::from_secs(2), || {
                streamer.available_frames() > 0 || streamer.is_eof()
            }));
            let want = (1_200 - consumed).min(l.len());
            let n = streamer.read_stereo_block(&mut l[..want], &mut r[..want]);
            if n == 0 {
                if streamer.is_eof() {
                    break;
                }
                continue;
            }
            for k in 0..n {
                let abs = consumed + k;
                let src = if abs < 424 {
                    600 + abs
                } else {
                    512 + ((abs - 424) % 512)
                };
                let expected = (src as f32) * 0.01;
                assert!((l[k] - expected).abs() < 1e-4);
                assert!((r[k] + expected).abs() < 1e-4);
            }
            consumed += n;
        }
        assert_eq!(consumed, 1_200);
        streamer.stop();

        // Non-looping region stops at end_frame (EOF) and never reads past it.
        streamer.rearm_for_voice_rt_region(100, false, 0, 300);
        let mut got = 0usize;
        while wait_until(Duration::from_secs(2), || {
            streamer.available_frames() > 0 || streamer.is_eof()
        }) {
            let n = streamer.read_stereo_block(&mut l, &mut r);
            if n == 0 {
                if streamer.is_eof() {
                    break;
                }
                continue;
            }
            for (k, &sample) in l.iter().take(n).enumerate() {
                let expected = ((100 + got + k) as f32) * 0.01;
                assert!((sample - expected).abs() < 1e-4);
            }
            got += n;
        }
        assert_eq!(got, 200);
        assert!(streamer.is_eof());
        streamer.stop();

        // Legacy two-arg rearm remains full-sample scoped.
        streamer.rearm_for_voice_rt(256, false);
        assert!(wait_until(Duration::from_secs(2), || {
            streamer.available_frames() >= 32
        }));

        Ok(())
    }

    #[test]
    fn disk_streamer_seek_frame_resets_region_bounds_to_full_sample() -> Result<(), String> {
        let total = 4096usize;
        let left: Arc<[f32]> = (0..total)
            .map(|i| (i as f32) * 0.001)
            .collect::<Vec<_>>()
            .into();
        let right: Arc<[f32]> = (0..total)
            .map(|i| -((i as f32) * 0.001))
            .collect::<Vec<_>>()
            .into();
        let streamer = DiskStreamer::spawn(DiskStreamSource::MemoryStereo { left, right }, 512)
            .map_err(|e| format!("spawn failed: {e:?}"))?;

        // Arm a bounded looping region, then seek_frame() must clear bounds to full sample.
        streamer.rearm_for_voice_rt_region(100, true, 100, 300);
        let primed = wait_until(Duration::from_secs(2), || streamer.available_frames() > 0);
        if !primed {
            streamer.stop();
            return Err("timeout priming bounded region".to_string());
        }
        streamer.seek_frame(2000);
        streamer.start(false);

        let mut l = [0.0f32; 64];
        let mut r = [0.0f32; 64];
        let mut seen_start = false;
        let mut saw_past_old_end = false;
        let mut consumed = 0usize;
        while consumed < 1200 {
            let ready = wait_until(Duration::from_secs(2), || {
                streamer.available_frames() > 0 || streamer.is_eof()
            });
            if !ready {
                streamer.stop();
                return Err("timeout waiting for data after seek_frame".to_string());
            }
            let want = (1200 - consumed).min(l.len());
            let n = streamer.read_stereo_block(&mut l[..want], &mut r[..want]);
            if n == 0 {
                if streamer.is_eof() {
                    break;
                }
                continue;
            }
            for &sample in l.iter().take(n) {
                let src = (sample / 0.001).round() as isize;
                if !seen_start {
                    if src != 2000 {
                        streamer.stop();
                        return Err(format!(
                            "first frame after seek_frame expected 2000, got {src}"
                        ));
                    }
                    seen_start = true;
                }
                if src < 0 || src as usize >= total {
                    streamer.stop();
                    return Err(format!("frame out of full-sample bounds: {src}"));
                }
                if src >= 300 {
                    saw_past_old_end = true;
                }
            }
            consumed += n;
        }
        streamer.stop();
        if !seen_start {
            return Err("did not observe any frame after seek_frame".to_string());
        }
        if !saw_past_old_end {
            return Err("seek_frame did not escape previous bounded region".to_string());
        }
        if consumed < 1200 {
            return Err(format!(
                "unexpected early EOF before reading past old region: consumed {consumed}"
            ));
        }
        Ok(())
    }

    #[test]
    fn disk_streamer_rearm_region_observes_new_bounds_consistently_while_running(
    ) -> Result<(), String> {
        let total = 8192usize;
        let left: Arc<[f32]> = (0..total)
            .map(|i| (i as f32) * 0.001)
            .collect::<Vec<_>>()
            .into();
        let right: Arc<[f32]> = (0..total)
            .map(|i| -((i as f32) * 0.001))
            .collect::<Vec<_>>()
            .into();
        let streamer = DiskStreamer::spawn(DiskStreamSource::MemoryStereo { left, right }, 1024)
            .map_err(|e| format!("spawn failed: {e:?}"))?;

        // Arm an initial looping region and let the worker start filling.
        streamer.rearm_for_voice_rt_region(100, true, 100, 500);
        let primed = wait_until(Duration::from_secs(2), || streamer.available_frames() > 0);
        if !primed {
            streamer.stop();
            return Err("timeout priming initial region".to_string());
        }

        // Re-arm to a disjoint region while running; worker must not mix old bounds.
        streamer.rearm_for_voice_rt_region(4000, true, 3900, 4200);
        let mut seen_first = false;
        let mut consumed = 0usize;
        let mut l = [0.0f32; 64];
        let mut r = [0.0f32; 64];
        while consumed < 600 {
            let ready = wait_until(Duration::from_secs(2), || {
                streamer.available_frames() > 0 || streamer.is_eof()
            });
            if !ready {
                streamer.stop();
                return Err("timeout waiting for re-armed region data".to_string());
            }
            let want = (600 - consumed).min(l.len());
            let n = streamer.read_stereo_block(&mut l[..want], &mut r[..want]);
            if n == 0 {
                if streamer.is_eof() {
                    streamer.stop();
                    return Err("unexpected EOF for looping re-armed region".to_string());
                }
                continue;
            }
            for &sample in l.iter().take(n) {
                let src = (sample / 0.001).round() as isize;
                if !seen_first {
                    if src != 4000 {
                        streamer.stop();
                        return Err(format!("first frame after rearm expected 4000, got {src}"));
                    }
                    seen_first = true;
                }
                if !(3900..4200).contains(&src) {
                    streamer.stop();
                    return Err(format!("frame out of re-armed region bounds: {src}"));
                }
            }
            consumed += n;
        }
        streamer.stop();
        if !seen_first {
            return Err("did not observe any frame after rearm".to_string());
        }
        Ok(())
    }

    #[test]
    fn disk_streamer_file_wav_region_loop_wraps_to_loop_start() -> Result<(), String> {
        let total = 2048usize;
        // Stay inside [-1, 1]: the WAV encoder and the streaming decoder both clamp
        // to that range, so a 0.001/frame ramp would flat-line at 1.0 from frame
        // 1000 onward and could not distinguish the 1150 start from the 800 wrap.
        let left: Vec<f32> = (0..total).map(|i| i as f32 * 0.0004).collect();
        let right: Vec<f32> = left.iter().map(|v| -v).collect();
        let bytes = encode_wav_stereo_bytes(&left, &right, SAMPLE_RATE_HZ, WavBitDepth::Float32);
        let dir =
            std::env::temp_dir().join(format!("sp16_disk_region_{}_{}", std::process::id(), total));
        let _ = std::fs::remove_dir_all(&dir);
        if std::fs::create_dir_all(&dir).is_err() {
            return Ok(());
        }
        let path = dir.join("region.wav");
        if std::fs::write(&path, &bytes).is_err() {
            let _ = std::fs::remove_dir_all(&dir);
            return Ok(());
        }
        let streamer = DiskStreamer::spawn(DiskStreamSource::FilePath(path), 512)
            .map_err(|e| format!("spawn file wav failed: {e:?}"))?;
        streamer.rearm_for_voice_rt_region(1150, true, 800, 1200);
        let mut consumed = 0usize;
        let mut l = [0.0f32; 32];
        let mut r = [0.0f32; 32];
        while consumed < 300 {
            let ready = wait_until(Duration::from_secs(2), || {
                streamer.available_frames() > 0 || streamer.is_eof()
            });
            if !ready {
                let _ = std::fs::remove_dir_all(&dir);
                return Err("timeout waiting for ring data".to_string());
            }
            let want = (300 - consumed).min(l.len());
            let n = streamer.read_stereo_block(&mut l[..want], &mut r[..want]);
            if n == 0 {
                if streamer.is_eof() {
                    break;
                }
                continue;
            }
            for k in 0..n {
                let abs = consumed + k;
                let src = if abs < 50 {
                    1150 + abs
                } else {
                    800 + ((abs - 50) % 400)
                };
                let expected_l = src as f32 * 0.0004;
                let expected_r = -(src as f32 * 0.0004);
                if (l[k] - expected_l).abs() >= 1e-4 {
                    let _ = std::fs::remove_dir_all(&dir);
                    return Err(format!(
                        "left mismatch at {abs}: got {}, expected {expected_l}",
                        l[k]
                    ));
                }
                if (r[k] - expected_r).abs() >= 1e-4 {
                    let _ = std::fs::remove_dir_all(&dir);
                    return Err(format!(
                        "right mismatch at {abs}: got {}, expected {expected_r}",
                        r[k]
                    ));
                }
            }
            consumed += n;
        }
        if consumed != 300 {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(format!("expected 300 frames, got {consumed}"));
        }
        streamer.stop();
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn seek_region_seqlock_snapshot_is_consistent() -> Result<(), String> {
        let shared = StreamerShared::new(256, false);
        shared.total_frames.store(10_000, Ordering::Release);
        shared.publish_seek_region(1234, true, 100, 2000);
        let (seq, target, loop_start, end_frame, looping) = shared.load_seek_region_snapshot();
        if seq % 2 != 0 {
            return Err(format!("seqlock seq must be even when stable, got {seq}"));
        }
        if target != 1234 || loop_start != 100 || end_frame != 2000 || !looping {
            return Err(format!(
                "snapshot mismatch: target={target} loop_start={loop_start} end_frame={end_frame} looping={looping}"
            ));
        }
        if !shared.looping.load(Ordering::Acquire) {
            return Err("looping flag not published".to_string());
        }
        if shared.eof.load(Ordering::Acquire) {
            return Err("eof should be cleared by publish".to_string());
        }

        // Second publication must advance seq and keep fields coherent.
        shared.publish_seek_region(77, false, 0, 9000);
        let (seq2, target2, loop_start2, end_frame2, looping2) = shared.load_seek_region_snapshot();
        if seq2 <= seq || seq2 % 2 != 0 {
            return Err(format!(
                "seq did not advance to a stable even value: {seq} -> {seq2}"
            ));
        }
        if target2 != 77 || loop_start2 != 0 || end_frame2 != 9000 || looping2 {
            return Err(format!(
                "second snapshot mismatch: target={target2} loop_start={loop_start2} end_frame={end_frame2} looping={looping2}"
            ));
        }
        if shared.looping.load(Ordering::Acquire) {
            return Err("looping flag should be false after second publish".to_string());
        }
        Ok(())
    }

    #[test]
    fn concurrent_seek_region_publish_snapshot_is_torn_free_and_seek_preserves_consumer_cursors(
    ) -> Result<(), String> {
        let shared = Arc::new(StreamerShared::new(512, false));
        shared.publish_seek_region(0, true, 4, 8);

        let stop = Arc::new(AtomicBool::new(false));
        let writer_count = 3usize;
        let iters = 5_000usize;

        let mut writers = Vec::with_capacity(writer_count);
        for writer_id in 1..=writer_count {
            let writer_shared = Arc::clone(&shared);
            writers.push(std::thread::spawn(move || {
                for i in 0..iters {
                    let target = i * 16 + writer_id * 4;
                    writer_shared.publish_seek_region(
                        target,
                        ((target / 16) % 2) == 0,
                        target + 4,
                        target + 8,
                    );
                }
            }));
        }

        let reader_shared = Arc::clone(&shared);
        let reader_stop = Arc::clone(&stop);
        let reader = std::thread::spawn(move || -> Result<(), String> {
            let mut snapshots = 0usize;
            while !reader_stop.load(Ordering::Acquire) || snapshots < 1024 {
                let (seq, target, loop_start, end_frame, looping) =
                    reader_shared.load_seek_region_snapshot();
                if seq % 2 != 0 {
                    return Err(format!("odd seqlock sequence observed: {seq}"));
                }
                let expected_looping = ((target / 16) % 2) == 0;
                if loop_start != target + 4
                    || end_frame != target + 8
                    || looping != expected_looping
                {
                    return Err(format!(
                        "torn seek snapshot seq={seq} target={target} loop_start={loop_start} end_frame={end_frame} looping={looping}"
                    ));
                }
                snapshots += 1;
                if snapshots % 256 == 0 {
                    std::thread::yield_now();
                }
            }
            Ok(())
        });

        for writer in writers {
            writer
                .join()
                .map_err(|_| "seek writer thread panicked".to_string())?;
        }
        stop.store(true, Ordering::Release);
        reader
            .join()
            .map_err(|_| "seek reader thread panicked".to_string())??;

        // Verify seek_frame() never mutates consumer-owned read/ack cursors.
        let shared = Arc::new(StreamerShared::new(256, false));
        shared.total_frames.store(4096, Ordering::Release);
        let src: Vec<f32> = (0..16).map(|i| i as f32).collect();
        if shared.ring_l.push(&src) != 16 || shared.ring_r.push(&src) != 16 {
            return Err("failed to prefill test ring".to_string());
        }
        let mut tmp_l = [0.0f32; 4];
        let mut tmp_r = [0.0f32; 4];
        if shared.ring_l.read(&mut tmp_l) != 4 || shared.ring_r.read(&mut tmp_r) != 4 {
            return Err("failed to advance consumer read_pos".to_string());
        }
        if shared.ring_l.ack(2) != 2 || shared.ring_r.ack(2) != 2 {
            return Err("failed to advance consumer read_ack".to_string());
        }
        let r_l = shared.ring_l.read_pos();
        let a_l = shared.ring_l.read_ack();
        let r_r = shared.ring_r.read_pos();
        let a_r = shared.ring_r.read_ack();
        let streamer = DiskStreamer {
            shared: Arc::clone(&shared),
            worker: None,
        };
        streamer.seek_frame(1234);
        if shared.ring_l.read_pos() != r_l
            || shared.ring_l.read_ack() != a_l
            || shared.ring_r.read_pos() != r_r
            || shared.ring_r.read_ack() != a_r
        {
            return Err(format!(
                "seek_frame corrupted consumer cursors: l=({}->{},{}->{}) r=({}->{},{}->{})",
                r_l,
                shared.ring_l.read_pos(),
                a_l,
                shared.ring_l.read_ack(),
                r_r,
                shared.ring_r.read_pos(),
                a_r,
                shared.ring_r.read_ack()
            ));
        }
        let (_, target, loop_start, end_frame, looping) = shared.load_seek_region_snapshot();
        if target != 1234 || loop_start != 0 || end_frame != 4096 || looping {
            return Err(format!(
                "seek_frame snapshot mismatch: target={target} loop_start={loop_start} end_frame={end_frame} looping={looping}"
            ));
        }
        Ok(())
    }

    #[test]
    fn wav_read_src_frames_chunk_realigns_on_partial_non_block_aligned_read() -> Result<(), String>
    {
        // 16-bit stereo PCM, block_align = 4 bytes/frame.
        // Header declares 2 frames (8 bytes) but file only contains 6 bytes of data.
        // read_src_frames_chunk(2) requests 8 bytes, receives 6, decodes 1 frame,
        // then must realign file cursor back to data_offset + 1*4.
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&0u32.to_le_bytes()); // placeholder chunk size
        bytes.extend_from_slice(b"WAVE");
        bytes.extend_from_slice(b"fmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes()); // PCM
        bytes.extend_from_slice(&2u16.to_le_bytes()); // channels
        bytes.extend_from_slice(&44_100u32.to_le_bytes());
        bytes.extend_from_slice(&176_400u32.to_le_bytes()); // byte rate
        bytes.extend_from_slice(&4u16.to_le_bytes()); // block align
        bytes.extend_from_slice(&16u16.to_le_bytes()); // bits
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&8u32.to_le_bytes()); // declares 2 frames
                                                      // Only 6 bytes payload (1 full frame + 2 stray bytes) -> partial/non-aligned tail.
        bytes.extend_from_slice(&1i16.to_le_bytes());
        bytes.extend_from_slice(&(-1i16).to_le_bytes());
        bytes.extend_from_slice(&2i16.to_le_bytes()); // stray half-frame
        let riff_size = (bytes.len().saturating_sub(8)) as u32;
        bytes[4..8].copy_from_slice(&riff_size.to_le_bytes());

        let dir = std::env::temp_dir().join(format!(
            "sp16_disk_unaligned_{}_{}",
            std::process::id(),
            bytes.len()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        if std::fs::create_dir_all(&dir).is_err() {
            return Ok(());
        }
        let path = dir.join("trunc.wav");
        if std::fs::write(&path, &bytes).is_err() {
            let _ = std::fs::remove_dir_all(&dir);
            return Ok(());
        }

        let mut wav = match WavFileStream::open(&path) {
            Ok(Some(w)) => w,
            Ok(None) => {
                let _ = std::fs::remove_dir_all(&dir);
                return Err("expected WAV stream to open".to_string());
            }
            Err(e) => {
                let _ = std::fs::remove_dir_all(&dir);
                return Err(format!("open failed: {e:?}"));
            }
        };

        let got = wav.read_src_frames_chunk(2);
        if got != 1 {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(format!(
                "expected 1 decodable frame from partial read, got {got}"
            ));
        }
        if wav.src_frame_pos != 1 {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(format!(
                "expected src_frame_pos 1, got {}",
                wav.src_frame_pos
            ));
        }
        let pos = match wav.file.stream_position() {
            Ok(p) => p,
            Err(e) => {
                let _ = std::fs::remove_dir_all(&dir);
                return Err(format!("stream_position failed: {e}"));
            }
        };
        let expected = wav
            .hdr
            .data_offset
            .saturating_add(wav.hdr.block_align as u64);
        if pos != expected {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(format!(
                "cursor not realigned: pos={pos} expected={expected} (data_offset={}, block_align={})",
                wav.hdr.data_offset, wav.hdr.block_align
            ));
        }

        // After realignment, next read should see no full frame (only stray bytes remain)
        // and must not advance frame position.
        let got2 = wav.read_src_frames_chunk(1);
        if got2 != 0 {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(format!(
                "expected no full frame after realigned stray tail, got {got2}"
            ));
        }
        if wav.src_frame_pos != 1 {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(format!(
                "src_frame_pos advanced after stray tail: {}",
                wav.src_frame_pos
            ));
        }

        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn wav_file_stream_open_rejects_symlink() -> Result<(), String> {
        use std::os::unix::fs::symlink;
        let dir = std::env::temp_dir().join(format!("sp16_disk_symlink_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        if std::fs::create_dir_all(&dir).is_err() {
            return Ok(());
        }
        let target = dir.join("target.wav");
        let wav = encode_wav_stereo_bytes(
            &[0.0f32, 0.1, -0.1, 0.2],
            &[0.0f32, -0.1, 0.1, -0.2],
            44_100,
            WavBitDepth::Pcm16,
        );
        if std::fs::write(&target, &wav).is_err() {
            let _ = std::fs::remove_dir_all(&dir);
            return Ok(());
        }
        let link = dir.join("link.wav");
        if symlink(&target, &link).is_err() {
            let _ = std::fs::remove_dir_all(&dir);
            return Ok(());
        }
        let opened = WavFileStream::open(&link);
        let _ = std::fs::remove_dir_all(&dir);
        match opened {
            Err(SampleIoError::Io(_)) => Ok(()),
            Err(other) => Err(format!("expected Io(_), got Err({other:?})")),
            Ok(_) => Err("expected symlink open to be rejected, got Ok".to_string()),
        }
    }

    #[test]
    fn rearm_frees_full_ring_and_prefills_before_consumer_read() -> Result<(), String> {
        let total = 4096usize;
        let left: Arc<[f32]> = (0..total)
            .map(|i| (i as f32) * 0.001)
            .collect::<Vec<_>>()
            .into();
        let right: Arc<[f32]> = (0..total)
            .map(|i| -((i as f32) * 0.001))
            .collect::<Vec<_>>()
            .into();
        let streamer = DiskStreamer::spawn(DiskStreamSource::MemoryStereo { left, right }, 256)
            .map_err(|e| format!("spawn failed: {e:?}"))?;

        streamer.rearm_for_voice_rt_region(0, false, 0, total);
        if !wait_until(Duration::from_secs(2), || {
            streamer.shared.ring_l.free_to_write() == 0
                && streamer.shared.ring_r.free_to_write() == 0
        }) {
            streamer.stop();
            return Err("ring did not fill completely before rearm".to_string());
        }
        if streamer.shared.ring_l.free_to_write() != 0
            || streamer.shared.ring_r.free_to_write() != 0
        {
            streamer.stop();
            return Err("expected full ring (free_to_write == 0) before rearm".to_string());
        }

        // Consumer has NOT called read_stereo_block(); rearm must flush the full ring
        // immediately so Core 1 can prefill the new region during the RAM pre-roll head.
        streamer.rearm_for_voice_rt_region(600, false, 0, 700);
        let free_l = streamer.shared.ring_l.free_to_write();
        let free_r = streamer.shared.ring_r.free_to_write();
        if free_l == 0 || free_r == 0 {
            streamer.stop();
            return Err(format!(
                "rearm did not immediately free ring space: free_l={free_l} free_r={free_r}"
            ));
        }
        if !wait_until(Duration::from_secs(2), || streamer.available_frames() > 0) {
            streamer.stop();
            return Err("Core 1 did not prefill available_frames() after rearm".to_string());
        }

        let mut l = [0.0f32; 64];
        let mut r = [0.0f32; 64];
        let mut got = 0usize;
        while got < 100 {
            if !wait_until(Duration::from_secs(2), || {
                streamer.available_frames() > 0 || streamer.is_eof()
            }) {
                streamer.stop();
                return Err("timeout reading rearmed 100-frame region".to_string());
            }
            let want = (100 - got).min(l.len());
            let n = streamer.read_stereo_block(&mut l[..want], &mut r[..want]);
            if n == 0 {
                if streamer.is_eof() {
                    break;
                }
                continue;
            }
            for (k, &sample) in l.iter().enumerate().take(n) {
                let expected = ((600 + got + k) as f32) * 0.001;
                if (sample - expected).abs() >= 1e-4 {
                    streamer.stop();
                    return Err(format!(
                        "rearmed frame mismatch at {}: got {} expected {expected}",
                        got + k,
                        sample
                    ));
                }
            }
            got += n;
        }
        if got != 100 {
            streamer.stop();
            return Err(format!("expected 100 rearmed frames, got {got}"));
        }
        streamer.stop();

        // seek_frame() must also flush a full ring before waking Core 1.
        streamer.rearm_for_voice_rt_region(0, false, 0, total);
        if !wait_until(Duration::from_secs(2), || {
            streamer.shared.ring_l.free_to_write() == 0
                && streamer.shared.ring_r.free_to_write() == 0
        }) {
            streamer.stop();
            return Err("ring did not refill before seek_frame test".to_string());
        }
        streamer.stop();
        streamer.seek_frame(1000);
        streamer.start(false);
        let expected = 1000.0f32 * 0.001;
        loop {
            if !wait_until(Duration::from_secs(2), || {
                streamer.available_frames() > 0 || streamer.is_eof()
            }) {
                streamer.stop();
                return Err("timeout draining frames after seek_frame".to_string());
            }
            let n = streamer.read_stereo_block(&mut l[..32], &mut r[..32]);
            if n == 0 {
                if streamer.is_eof() {
                    streamer.stop();
                    return Err("expected readable frames after seek_frame".to_string());
                }
                continue;
            }
            if (l[0] - expected).abs() >= 1e-4 {
                streamer.stop();
                return Err(format!(
                    "seek_frame first frame mismatch: got {} expected {expected}",
                    l[0]
                ));
            }
            break;
        }
        streamer.stop();
        Ok(())
    }
}
