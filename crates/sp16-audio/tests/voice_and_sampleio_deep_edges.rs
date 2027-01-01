//! PR #24 Wave 8 deep executable coverage for `voice.rs`, `sample_io.rs`, and `DiskStreamer`.

use std::f32::consts::TAU;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use sp16_audio::{
    decode_audio_bytes, decode_audio_file, decode_wav_bytes, encode_wav_stereo_bytes,
    resample_kaiser_sinc, resample_kaiser_sinc_to_44k1, DiskStreamSource, DiskStreamer,
    DiskStreamerError, GlobalVoicePool, SampleBank, SampleBuffer, SampleFormat, SampleIoError,
    SliceRegion, StealTier, StretchMode, VoiceRegionTriggerParams, VoiceTriggerParams, WavBitDepth,
    WavFileWriter, DYING_TAIL_COUNT, GLOBAL_VOICE_COUNT, MAX_STRETCH_VOICES,
};
use sp16_core::{RackId, TrackId};
use sp16_dsp::{
    AhdsrParams, PlaybackMode, SamplerQuality, SvfMode, BLOCK_FRAMES, SAMPLE_RATE_F32,
    SAMPLE_RATE_HZ,
};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

trait TestUnwrap<T> {
    fn test(self, ctx: &str) -> Result<T, String>;
}

impl<T> TestUnwrap<T> for Option<T> {
    fn test(self, ctx: &str) -> Result<T, String> {
        match self {
            Some(v) => Ok(v),
            None => Err(format!("expected Some: {ctx}")),
        }
    }
}

impl<T, E: std::fmt::Debug> TestUnwrap<T> for Result<T, E> {
    fn test(self, ctx: &str) -> Result<T, String> {
        match self {
            Ok(v) => Ok(v),
            Err(e) => Err(format!("expected Ok: {ctx}: {e:?}")),
        }
    }
}

fn must_err<T, E: std::fmt::Debug>(value: Result<T, E>, ctx: &str) -> Result<E, String> {
    match value {
        Ok(_) => Err(format!("expected Err: {ctx}")),
        Err(e) => Ok(e),
    }
}

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(label: &str) -> Result<Self, String> {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "sp16_pr24_audio_{label}_{}_{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).map_err(|e| format!("mkdir {path:?}: {e}"))?;
        Ok(Self { path })
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn is_strictly_clean(x: f32) -> bool {
    let bits = x.to_bits();
    let exp = bits & 0x7F80_0000;
    if exp == 0x7F80_0000 {
        return false;
    }
    if exp == 0 && (bits & 0x007F_FFFF) != 0 {
        return false;
    }
    true
}

fn assert_clean(samples: &[f32]) {
    for &s in samples {
        assert!(is_strictly_clean(s), "dirty sample {:#010x}", s.to_bits());
    }
}

fn peak_abs(samples: &[f32]) -> f32 {
    samples.iter().fold(0.0f32, |m, &v| m.max(v.abs()))
}

fn make_sine(len: usize, freq_hz: f32, amp: f32) -> Vec<f32> {
    (0..len)
        .map(|i| amp * (TAU * freq_hz * (i as f32) / SAMPLE_RATE_F32).sin())
        .collect()
}

fn wait_until(timeout: Duration, mut cond: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    while start.elapsed() < timeout {
        if cond() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    cond()
}

struct WavSpec {
    channels: u16,
    rate: u32,
    tag: u16,
    bits: u16,
    ext_sub: Option<u16>,
    chunks_before_fmt: Vec<([u8; 4], Vec<u8>)>,
    chunks_after_fmt: Vec<([u8; 4], Vec<u8>)>,
}

impl WavSpec {
    fn new(channels: u16, rate: u32, tag: u16, bits: u16) -> Self {
        Self {
            channels,
            rate,
            tag,
            bits,
            ext_sub: None,
            chunks_before_fmt: Vec::new(),
            chunks_after_fmt: Vec::new(),
        }
    }
}

fn push_chunk(out: &mut Vec<u8>, id: [u8; 4], payload: &[u8]) {
    out.extend_from_slice(&id);
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(payload);
    if payload.len() % 2 == 1 {
        out.push(0);
    }
}

fn encode_wav_custom(spec: &WavSpec, channel_samples: &[Vec<f32>]) -> Vec<u8> {
    let frames = channel_samples.iter().map(Vec::len).min().unwrap_or(0);
    let channels = if spec.channels == 0 {
        1usize
    } else {
        usize::from(spec.channels)
    };
    let bps: usize = match (spec.tag, spec.bits) {
        (1, 8) => 1,
        (1, 16) => 2,
        (1, 24) => 3,
        (1, 32) => 4,
        (3, 32) => 4,
        (3, 64) => 8,
        _ => 2,
    };
    let block_align = (channels * bps) as u16;
    let byte_rate = spec.rate.saturating_mul(u32::from(block_align));

    let mut fmt_payload = Vec::new();
    let fmt_tag = if spec.ext_sub.is_some() {
        0xFFFE
    } else {
        spec.tag
    };
    fmt_payload.extend_from_slice(&fmt_tag.to_le_bytes());
    fmt_payload.extend_from_slice(&spec.channels.to_le_bytes());
    fmt_payload.extend_from_slice(&spec.rate.to_le_bytes());
    fmt_payload.extend_from_slice(&byte_rate.to_le_bytes());
    fmt_payload.extend_from_slice(&block_align.to_le_bytes());
    fmt_payload.extend_from_slice(&spec.bits.to_le_bytes());
    if let Some(sub) = spec.ext_sub {
        fmt_payload.extend_from_slice(&22u16.to_le_bytes());
        fmt_payload.extend_from_slice(&spec.bits.to_le_bytes());
        fmt_payload.extend_from_slice(&0u32.to_le_bytes());
        fmt_payload.extend_from_slice(&sub.to_le_bytes());
        fmt_payload.extend_from_slice(&[
            0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71,
        ]);
    }

    let mut data = Vec::with_capacity(frames * channels * bps);
    for f in 0..frames {
        for ch in 0..channels {
            let sample = channel_samples
                .get(ch)
                .and_then(|c| c.get(f))
                .copied()
                .unwrap_or(0.0)
                .clamp(-1.0, 1.0);
            match (spec.tag, spec.bits) {
                (1, 8) => {
                    let q = ((sample * 127.0).round() as i32 + 128).clamp(0, 255) as u8;
                    data.push(q);
                }
                (1, 16) => {
                    let q = (sample * 32_767.0).round() as i16;
                    data.extend_from_slice(&q.to_le_bytes());
                }
                (1, 24) => {
                    let q = (f64::from(sample) * 8_388_607.0).round() as i32;
                    let b = q.to_le_bytes();
                    data.extend_from_slice(&b[0..3]);
                }
                (1, 32) => {
                    let q = (f64::from(sample) * 2_147_483_647.0).round() as i32;
                    data.extend_from_slice(&q.to_le_bytes());
                }
                (3, 32) => data.extend_from_slice(&sample.to_le_bytes()),
                (3, 64) => data.extend_from_slice(&f64::from(sample).to_le_bytes()),
                _ => data.extend_from_slice(&0u16.to_le_bytes()),
            }
        }
    }

    let mut out = Vec::new();
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    for (id, payload) in &spec.chunks_before_fmt {
        push_chunk(&mut out, *id, payload);
    }
    push_chunk(&mut out, *b"fmt ", &fmt_payload);
    for (id, payload) in &spec.chunks_after_fmt {
        push_chunk(&mut out, *id, payload);
    }
    push_chunk(&mut out, *b"data", &data);
    let riff_size = (out.len().saturating_sub(8)) as u32;
    out[4..8].copy_from_slice(&riff_size.to_le_bytes());
    out
}

fn encode_wav_simple(
    channels: u16,
    rate: u32,
    tag: u16,
    bits: u16,
    channel_samples: &[Vec<f32>],
) -> Vec<u8> {
    encode_wav_custom(&WavSpec::new(channels, rate, tag, bits), channel_samples)
}

fn write_wav_file(
    dir: &Path,
    name: &str,
    spec: &WavSpec,
    channel_samples: &[Vec<f32>],
) -> Result<PathBuf, String> {
    let path = dir.join(name);
    let bytes = encode_wav_custom(spec, channel_samples);
    fs::write(&path, bytes).map_err(|e| format!("write {path:?}: {e}"))?;
    Ok(path)
}

// ============================================================================
// 1. sample_io.rs — WAV depths, channels, extensible, extra chunks
// ============================================================================

#[test]
fn sampleio_wav_all_depths_channels_extensible_and_extra_chunks() -> Result<(), String> {
    // 8-bit unsigned mono.
    let mono8 = vec![0.0f32, 0.5, -0.5, 1.0, -1.0, 0.25];
    let w8 = encode_wav_simple(1, SAMPLE_RATE_HZ, 1, 8, std::slice::from_ref(&mono8));
    let d8 = decode_wav_bytes(&w8).test("decode u8 mono")?;
    assert_eq!(d8.format, SampleFormat::Wav);
    assert_eq!(d8.original_bits_per_sample, 8);
    assert_eq!(d8.original_channels, 1);
    assert_eq!(d8.original_sample_rate, SAMPLE_RATE_HZ);
    assert_eq!(d8.frame_count(), mono8.len());
    assert!(!d8.resampled);
    for i in 0..mono8.len() {
        assert!((d8.left[i] - mono8[i]).abs() < 0.02, "u8 L mismatch {i}");
        assert_eq!(d8.left[i], d8.right[i]);
    }

    // 16-bit, 24-bit, 32-bit PCM and 32-bit / 64-bit IEEE float stereo.
    let l = make_sine(160, 440.0, 0.7);
    let r = make_sine(160, 660.0, 0.4);
    let cases: [(u16, u16, f32); 5] = [
        (1, 16, 3e-4),
        (1, 24, 2e-5),
        (1, 32, 1e-5),
        (3, 32, 1e-6),
        (3, 64, 1e-6),
    ];
    for (tag, bits, tol) in cases {
        let bytes = encode_wav_simple(2, SAMPLE_RATE_HZ, tag, bits, &[l.clone(), r.clone()]);
        let dec = decode_wav_bytes(&bytes).test("decode stereo depth")?;
        assert_eq!(dec.original_bits_per_sample, bits);
        assert_eq!(dec.original_channels, 2);
        assert_eq!(dec.frame_count(), l.len());
        assert_clean(&dec.left);
        assert_clean(&dec.right);
        for i in 0..l.len() {
            assert!(
                (dec.left[i] - l[i]).abs() <= tol,
                "tag={tag} bits={bits} L mismatch at {i}"
            );
            assert!(
                (dec.right[i] - r[i]).abs() <= tol,
                "tag={tag} bits={bits} R mismatch at {i}"
            );
        }
    }

    // WAVE_FORMAT_EXTENSIBLE with PCM and IEEE-float subformats.
    for (sub, bits, tag, tol) in [(1u16, 16u16, 1u16, 3e-4), (3, 32, 3, 1e-6)] {
        let mut spec = WavSpec::new(2, SAMPLE_RATE_HZ, tag, bits);
        spec.ext_sub = Some(sub);
        let bytes = encode_wav_custom(&spec, &[l.clone(), r.clone()]);
        let dec = decode_wav_bytes(&bytes).test("decode extensible")?;
        assert_eq!(dec.original_bits_per_sample, bits);
        assert_eq!(dec.original_channels, 2);
        assert_eq!(dec.frame_count(), l.len());
        assert!((dec.left[3] - l[3]).abs() <= tol);
        assert!((dec.right[3] - r[3]).abs() <= tol);
    }

    // Extra RIFF chunks with odd-size padding: LIST/INFO/JUNK/fact/smpl around fmt/data.
    let mut spec = WavSpec::new(2, SAMPLE_RATE_HZ, 1, 16);
    spec.chunks_before_fmt = vec![
        (*b"LIST", b"INFOxyz".to_vec()),
        (*b"JUNK", vec![1, 2, 3]),
        (*b"INFO", b"abcde".to_vec()),
    ];
    spec.chunks_after_fmt = vec![
        (*b"smpl", vec![9u8; 37]),
        (*b"fact", 160u32.to_le_bytes().to_vec()),
        (*b"JUNK", vec![4, 5, 6, 7, 8]),
    ];
    let wav_extra = encode_wav_custom(&spec, &[l.clone(), r.clone()]);
    let dec_extra = decode_wav_bytes(&wav_extra).test("decode extra chunks")?;
    assert_eq!(dec_extra.frame_count(), l.len());
    assert!((dec_extra.left[10] - l[10]).abs() < 3e-4);
    assert!((dec_extra.right[10] - r[10]).abs() < 3e-4);

    // Multichannel fold-down (3 and 6 channels) -> even channels L, odd channels R.
    for channels in [3usize, 6usize] {
        let mut chans: Vec<Vec<f32>> = Vec::new();
        for c in 0..channels {
            let amp = 0.1 * (c as f32 + 1.0);
            chans.push(vec![amp; 8]);
        }
        let bytes = encode_wav_simple(channels as u16, SAMPLE_RATE_HZ, 1, 16, &chans);
        let dec = decode_audio_bytes(&bytes).test("decode multichannel")?;
        assert_eq!(dec.original_channels, channels as u16);
        assert_eq!(dec.frame_count(), 8);
        let expect_l: f32 = chans
            .iter()
            .enumerate()
            .filter(|(i, _)| i % 2 == 0)
            .map(|(_, c)| c[0])
            .sum::<f32>()
            / channels.div_ceil(2) as f32;
        let expect_r: f32 = chans
            .iter()
            .enumerate()
            .filter(|(i, _)| i % 2 == 1)
            .map(|(_, c)| c[0])
            .sum::<f32>()
            / (channels / 2) as f32;
        assert!((dec.left[0] - expect_l).abs() < 3e-4);
        assert!((dec.right[0] - expect_r).abs() < 3e-4);
    }

    // > 8 channels rejected cleanly.
    let ch9: Vec<Vec<f32>> = (0..9).map(|_| vec![0.0f32; 4]).collect();
    let bytes9 = encode_wav_simple(9, SAMPLE_RATE_HZ, 1, 16, &ch9);
    assert_eq!(
        must_err(decode_wav_bytes(&bytes9), "9 channels")?,
        SampleIoError::InvalidChannelCount(9)
    );

    // Truncated data payload decodes the available whole frames only.
    let mut trunc = encode_wav_simple(1, SAMPLE_RATE_HZ, 1, 16, &[vec![0.5f32; 10]]);
    trunc.truncate(trunc.len() - 3);
    let dec_trunc = decode_wav_bytes(&trunc).test("decode truncated data")?;
    assert_eq!(dec_trunc.frame_count(), 8);

    Ok(())
}

#[test]
fn sampleio_resampling_rates_and_helpers() -> Result<(), String> {
    assert!(resample_kaiser_sinc(&[], 48_000, 44_100).is_empty());
    assert!(resample_kaiser_sinc(&[0.5f32; 16], 0, 44_100).is_empty());
    assert!(resample_kaiser_sinc(&[0.5f32; 16], 48_000, 0).is_empty());
    let same = resample_kaiser_sinc(&[f32::NAN, 0.25, -0.5], 44_100, 44_100);
    assert_eq!(same.len(), 3);
    assert_clean(&same);

    for (rate, frames) in [(22_050u32, 441usize), (48_000, 480), (96_000, 960)] {
        let src = make_sine(frames, 440.0, 0.8);
        let dst = resample_kaiser_sinc(&src, rate, SAMPLE_RATE_HZ);
        let expected =
            ((frames as f64) * f64::from(SAMPLE_RATE_HZ) / f64::from(rate)).round() as usize;
        assert!(
            dst.len().abs_diff(expected) <= 4,
            "rate {rate} len {} vs {expected}",
            dst.len()
        );
        assert_clean(&dst);
        assert!(peak_abs(&dst) > 0.2);
    }

    let (empty_l, empty_r) = resample_kaiser_sinc_to_44k1(&[], &[], 0);
    assert!(empty_l.is_empty() && empty_r.is_empty());
    let (same_l, same_r) =
        resample_kaiser_sinc_to_44k1(&[0.1, 0.2, f32::INFINITY], &[0.3, 0.4], 44_100);
    assert_eq!(same_l.len(), 3);
    assert_eq!(same_r.len(), 2);
    assert_clean(&same_l);
    assert_clean(&same_r);
    let (half_l, half_r) = resample_kaiser_sinc_to_44k1(&make_sine(480, 330.0, 0.6), &[], 48_000);
    assert!(half_l.len().abs_diff(441) <= 4);
    assert!(half_r.is_empty());

    // WAV decode auto-resamples 22.05k / 48k / 96k to 44.1k.
    for rate in [22_050u32, 48_000, 96_000] {
        let src_len = 512usize;
        let l = make_sine(src_len, 300.0, 0.6);
        let r = make_sine(src_len, 500.0, 0.5);
        let bytes = encode_wav_simple(2, rate, 1, 16, &[l, r]);
        let dec = decode_audio_bytes(&bytes).test("decode resampled")?;
        assert_eq!(dec.sample_rate, SAMPLE_RATE_HZ);
        assert_eq!(dec.original_sample_rate, rate);
        assert!(dec.resampled);
        let expected =
            ((src_len as f64) * f64::from(SAMPLE_RATE_HZ) / f64::from(rate)).round() as usize;
        assert!(dec.frame_count().abs_diff(expected) <= 4);
        assert!(!dec.overview_peaks.is_empty());
        assert_clean(&dec.left);
        assert!(peak_abs(&dec.left) > 0.2);
    }

    // Mono 48k path exercises single-channel resampling in finalize_decoded.
    let mono48 = encode_wav_simple(1, 48_000, 1, 16, &[make_sine(480, 220.0, 0.5)]);
    let dec_mono = decode_wav_bytes(&mono48).test("decode mono 48k")?;
    assert!(dec_mono.resampled);
    assert_eq!(dec_mono.left.len(), dec_mono.right.len());
    assert_clean(&dec_mono.left);

    // Out-of-range sample rates rejected during finalize.
    let low = encode_wav_simple(1, 1_000, 1, 16, &[vec![0.0f32; 4]]);
    assert_eq!(
        must_err(decode_wav_bytes(&low), "rate too low")?,
        SampleIoError::InvalidSampleRate(1_000)
    );
    let high = encode_wav_simple(1, 400_000, 1, 16, &[vec![0.0f32; 4]]);
    assert_eq!(
        must_err(decode_wav_bytes(&high), "rate too high")?,
        SampleIoError::InvalidSampleRate(400_000)
    );

    Ok(())
}

#[test]
fn sampleio_wav_writer_finalize_drop_and_file_errors() -> Result<(), String> {
    let tmp = TempDirGuard::new("writer")?;
    let l = make_sine(96, 440.0, 0.6);
    let r = make_sine(96, 660.0, 0.4);

    for (bit_depth, bits, tol) in [
        (WavBitDepth::Pcm16, 16u16, 3e-4f32),
        (WavBitDepth::Pcm24, 24, 2e-5),
        (WavBitDepth::Float32, 32, 1e-6),
    ] {
        let path = tmp.path().join(format!("writer_{bits}.wav"));
        let mut writer =
            WavFileWriter::create(&path, SAMPLE_RATE_HZ, bit_depth).test("create writer")?;
        assert_eq!(writer.path(), path.as_path());
        assert_eq!(writer.sample_rate(), SAMPLE_RATE_HZ);
        assert_eq!(writer.frames_written(), 0);
        // Mismatched block lengths write only the shorter channel span.
        assert_eq!(
            writer
                .write_stereo_block(&l[..32], &r[..16])
                .test("write short block")?,
            16
        );
        assert_eq!(
            writer
                .write_stereo_block(&[], &[])
                .test("write empty block")?,
            0
        );
        assert_eq!(
            writer
                .write_stereo_block(&l[16..80], &r[16..80])
                .test("write full block")?,
            64
        );
        assert_eq!(writer.frames_written(), 80);
        assert_eq!(writer.finalize().test("finalize writer")?, 80);

        let decoded = decode_audio_file(&path).test("decode writer output")?;
        assert_eq!(decoded.original_bits_per_sample, bits);
        assert_eq!(decoded.original_channels, 2);
        assert_eq!(decoded.frame_count(), 80);
        assert!((decoded.left[0] - l[0]).abs() <= tol);
        assert!((decoded.right[0] - r[0]).abs() <= tol);
        assert!((decoded.left[70] - l[70]).abs() <= tol);
        assert!((decoded.right[70] - r[70]).abs() <= tol);
    }

    // Un-finalized writer still patches header on Drop.
    let drop_path = tmp.path().join("drop_patch.wav");
    {
        let mut writer =
            WavFileWriter::create(&drop_path, 48_000, WavBitDepth::Pcm16).test("drop writer")?;
        assert_eq!(
            writer
                .write_stereo_block(&l[..10], &r[..10])
                .test("drop write")?,
            10
        );
    }
    let dropped = decode_audio_file(&drop_path).test("decode drop-patched wav")?;
    assert_eq!(dropped.original_sample_rate, 48_000);
    assert_eq!(dropped.frame_count(), 9);
    assert!(dropped.resampled);

    // create failure on an invalid target path returns Io.
    let bad_path = tmp.path().to_path_buf();
    assert!(matches!(
        WavFileWriter::create(&bad_path, SAMPLE_RATE_HZ, WavBitDepth::Pcm16),
        Err(SampleIoError::Io(_))
    ));

    // decode_audio_file on missing path returns Io.
    let missing = tmp.path().join("missing.wav");
    assert!(matches!(
        decode_audio_file(&missing),
        Err(SampleIoError::Io(_))
    ));

    // encode_wav_stereo_bytes min-length truncation and empty frames.
    let enc = encode_wav_stereo_bytes(&l[..20], &r[..10], SAMPLE_RATE_HZ, WavBitDepth::Pcm16);
    let dec = decode_audio_bytes(&enc).test("decode encode_wav_stereo_bytes")?;
    assert_eq!(dec.frame_count(), 10);
    let empty = encode_wav_stereo_bytes(&[], &[], 48_000, WavBitDepth::Float32);
    let dec_empty = decode_wav_bytes(&empty).test("decode empty wav")?;
    assert_eq!(dec_empty.frame_count(), 0);
    assert_eq!(dec_empty.original_sample_rate, 48_000);

    // Tiny / wrong headers.
    assert_eq!(
        must_err(decode_audio_bytes(&[0u8; 4]), "tiny header")?,
        SampleIoError::TruncatedData
    );
    assert_eq!(
        must_err(decode_wav_bytes(&empty[..8]), "short wav")?,
        SampleIoError::InvalidHeader("not a RIFF/WAVE file")
    );
    Ok(())
}

// ============================================================================
// 2. DiskStreamer — ring wrap, seek, EOF, underrun, WAV formats, head pre-roll
// ============================================================================

#[test]
fn disko_streamer_memory_ring_wrap_seek_eof_underrun_and_close() -> Result<(), String> {
    let total = 5_000usize;
    let left: Arc<[f32]> = (0..total)
        .map(|i| ((i % 100) as f32) * 0.01)
        .collect::<Vec<_>>()
        .into();
    let right: Arc<[f32]> = (0..total)
        .map(|i| -(((i % 100) as f32) * 0.01))
        .collect::<Vec<_>>()
        .into();
    let streamer = DiskStreamer::spawn(
        DiskStreamSource::MemoryStereo {
            left: left.clone(),
            right: right.clone(),
        },
        256,
    )
    .test("spawn memory streamer")?;
    assert_eq!(streamer.total_frames(), total);
    assert!(!streamer.is_file_backed_streaming());
    assert_eq!(streamer.ring_capacity(), 256);
    assert!(!streamer.is_playing());
    streamer.start(false);
    assert!(streamer.is_playing());

    let mut consumed = 0usize;
    for _ in 0..240 {
        if !wait_until(Duration::from_secs(2), || {
            streamer.available_frames() > 0 || streamer.is_eof()
        }) {
            break;
        }
        let mut l = [0.0f32; 64];
        let mut r = [0.0f32; 64];
        let n = streamer.read_stereo_block(&mut l, &mut r);
        if n == 0 {
            break;
        }
        assert!(n <= 64);
        for k in 0..n {
            let expected = (((consumed + k) % 100) as f32) * 0.01;
            assert!((l[k] - expected).abs() < 1e-4);
            assert!((r[k] + expected).abs() < 1e-4);
        }
        consumed += n;
        if consumed >= total {
            break;
        }
    }
    assert_eq!(consumed, total);
    assert!(streamer.streamed_frames() >= total as u64);
    assert!(wait_until(Duration::from_secs(2), || streamer.is_eof()));

    // Underrun / EOF zero-fill: stale output contents are fully zeroed.
    let mut zl = [7.0f32; 32];
    let mut zr = [7.0f32; 32];
    assert_eq!(streamer.read_stereo_block(&mut zl, &mut zr), 0);
    assert!(zl.iter().all(|&v| v == 0.0));
    assert!(zr.iter().all(|&v| v == 0.0));

    // Seek past EOF clamps to end; rearm to valid frame resumes correct data.
    streamer.stop();
    streamer.seek_frame(usize::MAX);
    streamer.start(false);
    assert!(wait_until(Duration::from_secs(2), || streamer.is_eof()));
    assert_eq!(streamer.read_stereo_block(&mut zl, &mut zr), 0);
    streamer.rearm_for_voice_rt(256, false);
    assert!(wait_until(Duration::from_secs(2), || {
        streamer.available_frames() >= 32
    }));
    let mut rl = [0.0f32; 32];
    let mut rr = [0.0f32; 32];
    assert_eq!(streamer.read_stereo_block(&mut rl, &mut rr), 32);
    assert!((rl[0] - 0.56).abs() < 1e-3, "rearm L0 was {}", rl[0]);
    streamer.stop();
    assert!(!streamer.is_playing());
    drop(streamer);

    // Empty memory stream: playing + not EOF triggers deterministic underrun zero-fill.
    let empty: Arc<[f32]> = Vec::new().into();
    let short_ring = DiskStreamer::spawn(
        DiskStreamSource::MemoryStereo {
            left: empty.clone(),
            right: empty,
        },
        64,
    )
    .test("spawn empty streamer")?;
    assert_eq!(short_ring.total_frames(), 0);
    assert_eq!(short_ring.ring_capacity(), 256);
    short_ring.start(false);
    let mut ul = [3.0f32; 16];
    let mut ur = [3.0f32; 16];
    assert_eq!(short_ring.read_stereo_block(&mut ul, &mut ur), 0);
    assert!(ul.iter().all(|&v| v == 0.0));
    assert!(ur.iter().all(|&v| v == 0.0));
    assert!(short_ring.underrun_count() >= 1);
    short_ring.stop();
    drop(short_ring);

    // Looping wraps ring and source seamlessly; mismatched channel lengths use min.
    let loop_src: Arc<[f32]> = (0..200).map(|i| i as f32).collect::<Vec<_>>().into();
    let longer: Arc<[f32]> = vec![9.0f32; 300].into();
    let looper = DiskStreamer::spawn(
        DiskStreamSource::MemoryStereo {
            left: loop_src,
            right: longer,
        },
        256,
    )
    .test("spawn looping streamer")?;
    assert_eq!(looper.total_frames(), 200);
    looper.start(true);
    let mut pos = 0usize;
    for _ in 0..10 {
        assert!(wait_until(Duration::from_secs(2), || {
            looper.available_frames() >= 64
        }));
        let mut l = [0.0f32; 64];
        let mut r = [0.0f32; 64];
        assert_eq!(looper.read_stereo_block(&mut l, &mut r), 64);
        assert!((l[0] - (pos % 200) as f32).abs() < 1e-3);
        assert!((l[63] - ((pos + 63) % 200) as f32).abs() < 1e-3);
        pos += 64;
    }
    looper.stop();
    drop(looper);

    // Error paths: missing file and too-small non-WAV file.
    let tmp = TempDirGuard::new("stream_err")?;
    let missing = DiskStreamer::spawn(
        DiskStreamSource::FilePath(tmp.path().join("missing.wav")),
        256,
    );
    assert!(matches!(
        missing.err(),
        Some(DiskStreamerError::Decode(SampleIoError::Io(_)))
    ));
    let tiny = tmp.path().join("tiny.bin");
    fs::write(&tiny, [0u8; 10]).map_err(|e| format!("write tiny: {e}"))?;
    let bad = DiskStreamer::spawn(DiskStreamSource::FilePath(tiny), 256);
    assert!(matches!(
        bad.err(),
        Some(DiskStreamerError::Decode(SampleIoError::TruncatedData))
    ));

    Ok(())
}

#[test]
fn disko_streamer_wav_file_backed_formats_head_preroll_and_errors() -> Result<(), String> {
    let tmp = TempDirGuard::new("stream_wav")?;
    let root = tmp.path();

    let formats: [(u16, u16, u16, usize, bool); 7] = [
        (1, 8, 1, 32, true),
        (2, 16, 1, 64, true),
        (2, 24, 1, 64, true),
        (2, 32, 1, 64, true),
        (2, 32, 3, 64, true),
        (2, 64, 3, 64, true),
        (2, 16, 1, 64, false),
    ];
    for (idx, (channels, bits, tag, frames, stereo)) in formats.iter().enumerate() {
        let amp = 0.25f32;
        let left: Vec<f32> = (0..*frames)
            .map(|i| if i % 2 == 0 { amp } else { -amp })
            .collect();
        let right: Vec<f32> = left.iter().map(|&v| -v).collect();
        let channels_in = if *stereo {
            vec![left, right]
        } else {
            vec![left]
        };
        let mut spec = WavSpec::new(*channels, SAMPLE_RATE_HZ, *tag, *bits);
        if idx == 6 {
            spec.ext_sub = Some(1);
        }
        let name = format!("fmt_{idx}.wav");
        let path = write_wav_file(root, &name, &spec, &channels_in)?;
        let streamer = DiskStreamer::spawn(DiskStreamSource::FilePath(path), 256)
            .test("spawn wav streamer")?;
        assert!(streamer.is_file_backed_streaming());
        assert_eq!(streamer.total_frames(), *frames);
        streamer.start(false);
        assert!(wait_until(Duration::from_secs(30), || {
            streamer.available_frames() >= *frames
        }));
        let mut l = [0.0f32; 64];
        let mut r = [0.0f32; 64];
        let n = streamer.read_stereo_block(&mut l[..*frames], &mut r[..*frames]);
        assert_eq!(n, *frames, "format {idx} streamed {n} frames");
        assert_clean(&l[..n]);
        assert_clean(&r[..n]);
        assert!((peak_abs(&l[..n]) - amp).abs() < 0.02, "format {idx}");
        if *stereo && *bits >= 16 {
            assert!((l[n - 1] + r[n - 1]).abs() < 0.02, "format {idx} stereo");
        }
        streamer.stop();
        drop(streamer);
    }

    // 48 kHz file-backed streaming resamples in bounded chunks.
    let l48 = make_sine(480, 330.0, 0.5);
    let r48 = make_sine(480, 550.0, 0.4);
    let p48 = write_wav_file(
        root,
        "rate48.wav",
        &WavSpec::new(2, 48_000, 1, 16),
        &[l48, r48],
    )?;
    let stream48 =
        DiskStreamer::spawn(DiskStreamSource::FilePath(p48), 256).test("spawn 48k wav streamer")?;
    assert!(stream48.is_file_backed_streaming());
    let expected48 = ((480.0f64) * f64::from(SAMPLE_RATE_HZ) / 48_000.0).round() as usize;
    assert!(stream48.total_frames().abs_diff(expected48) <= 2);
    stream48.start(false);
    let mut got48 = 0usize;
    for _ in 0..200 {
        if !wait_until(Duration::from_secs(30), || {
            stream48.available_frames() > 0 || stream48.is_eof()
        }) {
            break;
        }
        let mut l = [0.0f32; 32];
        let mut r = [0.0f32; 32];
        let n = stream48.read_stereo_block(&mut l, &mut r);
        if n == 0 {
            if stream48.is_eof() {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
            continue;
        }
        assert_clean(&l[..n]);
        got48 += n;
        if got48 >= stream48.total_frames() {
            break;
        }
    }
    assert!(got48 > 0);
    assert!(got48 >= stream48.total_frames().saturating_sub(4));
    stream48.stop();
    drop(stream48);

    // Invalid/unsupported WAV file falls back to decoder and returns Decode error.
    let unsupported_path = write_wav_file(
        root,
        "unsupported_tag.wav",
        &WavSpec {
            channels: 1,
            rate: SAMPLE_RATE_HZ,
            tag: 99,
            bits: 16,
            ext_sub: None,
            chunks_before_fmt: Vec::new(),
            chunks_after_fmt: Vec::new(),
        },
        &[vec![0.0f32; 8]],
    )?;
    assert!(matches!(
        DiskStreamer::spawn(DiskStreamSource::FilePath(unsupported_path), 256),
        Err(DiskStreamerError::Decode(
            SampleIoError::UnsupportedEncoding(_)
        ))
    ));

    // open_wav_with_head: 128-frame RAM head + Core 1 continuation from frame 128.
    let total_head_frames = 2_000usize;
    let ramp_l: Vec<f32> = (0..total_head_frames)
        .map(|i| (i as f32) / (total_head_frames as f32) * 0.5)
        .collect();
    let ramp_r: Vec<f32> = ramp_l.iter().map(|&v| -v).collect();
    let head_path = write_wav_file(
        root,
        "head_stream.wav",
        &WavSpec::new(2, SAMPLE_RATE_HZ, 1, 16),
        &[ramp_l, ramp_r],
    )?;
    let buf = DiskStreamer::open_wav_with_head(head_path, 128, 256).test("open_wav_with_head")?;
    assert_eq!(buf.head_len(), 128);
    assert_eq!(buf.total_frames(), total_head_frames);
    assert!(buf.is_disk_streamed());
    assert_eq!(buf.left().len(), 128);
    assert!((buf.left()[10] - (10.0 / 2000.0) * 0.5).abs() < 1e-3);
    let attached = buf.disk_streamer().test("attached streamer")?;
    assert_eq!(attached.total_frames(), total_head_frames);
    assert!(wait_until(Duration::from_secs(30), || {
        attached.available_frames() >= 64
    }));
    let mut hl = [0.0f32; 64];
    let mut hr = [0.0f32; 64];
    assert_eq!(attached.read_stereo_block(&mut hl, &mut hr), 64);
    let expect_128 = (128.0 / 2000.0) * 0.5;
    assert!(
        (hl[0] - expect_128).abs() < 2e-3,
        "continuation frame was {} expected {}",
        hl[0],
        expect_128
    );
    attached.stop();
    drop(buf);

    // open_wav_with_head on an invalid file fails cleanly with Decode.
    let invalid = root.join("invalid_head.wav");
    fs::write(&invalid, [0u8; 12]).map_err(|e| format!("write invalid: {e}"))?;
    assert!(matches!(
        DiskStreamer::open_wav_with_head(invalid, 64, 256),
        Err(DiskStreamerError::Decode(_))
    ));

    Ok(())
}

// ============================================================================
// 3. voice.rs — pitch, loops, stretch, stealing, tail overflow, choke, disk
// ============================================================================

fn voice_params(
    rack: RackId,
    track: TrackId,
    sample_len: usize,
    playback_mode: PlaybackMode,
    velocity: f32,
    choke_group: u8,
) -> VoiceTriggerParams {
    VoiceTriggerParams {
        rack,
        track,
        sample_slot: 0,
        sample_len,
        playback_mode,
        velocity,
        pitch_semitones: 0.0,
        fine_cents: 0.0,
        choke_group,
        env_params: AhdsrParams::new(0, 0, 0, 1.0, 441_000),
        filter_mode: SvfMode::LowPass,
        filter_cutoff_hz: 20_000.0,
        filter_resonance: 0.0,
        sample_offset: 0,
    }
}

fn region_params(
    base: VoiceTriggerParams,
    region: SliceRegion,
    stretch_mode: StretchMode,
    ratio: f32,
) -> VoiceRegionTriggerParams {
    VoiceRegionTriggerParams {
        base,
        region,
        quality: SamplerQuality::Hermite4,
        stretch_mode,
        time_stretch_ratio: ratio,
        midi_note: 60,
    }
}

fn render_track(
    pool: &mut GlobalVoicePool,
    rack: RackId,
    track: TrackId,
    bank: &SampleBank,
) -> ([f32; BLOCK_FRAMES], [f32; BLOCK_FRAMES], usize) {
    let mut l = [0.0f32; BLOCK_FRAMES];
    let mut r = [0.0f32; BLOCK_FRAMES];
    let mixed = pool.render_track_voices(rack, track, bank, (&mut l, &mut r), (1.0, 1.0));
    assert_clean(&l);
    assert_clean(&r);
    (l, r, mixed)
}

#[test]
fn voice_extreme_pitch_fractional_reverse_wrap_and_slice_clamping() -> Result<(), String> {
    let r0 = RackId::from_const(0);
    let mut bank = SampleBank::new();
    let src = make_sine(4096, 330.0, 0.6);
    assert!(bank.insert(0, SampleBuffer::from_mono(&src)));

    // Extreme pitch shifts -24 / +24 semitones with extreme cents.
    let mut pool = GlobalVoicePool::new();
    let t_neg = TrackId::from_const(0);
    let t_pos = TrackId::from_const(1);
    let t_base = TrackId::from_const(2);
    let mut p_neg = voice_params(r0, t_neg, src.len(), PlaybackMode::Loop, 0.9, 0);
    p_neg.pitch_semitones = -24.0;
    p_neg.fine_cents = -99.0;
    let mut p_pos = voice_params(r0, t_pos, src.len(), PlaybackMode::Loop, 0.9, 0);
    p_pos.pitch_semitones = 24.0;
    p_pos.fine_cents = 99.0;
    let p_base = voice_params(r0, t_base, src.len(), PlaybackMode::Loop, 0.9, 0);
    assert_eq!(
        pool.trigger_voice(p_neg, |_, _| false).tier,
        StealTier::Idle
    );
    assert_eq!(
        pool.trigger_voice(p_pos, |_, _| false).tier,
        StealTier::Idle
    );
    assert_eq!(
        pool.trigger_voice(p_base, |_, _| false).tier,
        StealTier::Idle
    );
    let (neg_l, _, _) = render_track(&mut pool, r0, t_neg, &bank);
    let (pos_l, _, _) = render_track(&mut pool, r0, t_pos, &bank);
    let (base_l, _, _) = render_track(&mut pool, r0, t_base, &bank);
    assert!(peak_abs(&neg_l) > 0.01);
    assert!(peak_abs(&pos_l) > 0.01);
    assert!(base_l
        .iter()
        .zip(neg_l.iter())
        .any(|(a, b)| (a - b).abs() > 1e-3));
    assert!(base_l
        .iter()
        .zip(pos_l.iter())
        .any(|(a, b)| (a - b).abs() > 1e-3));
    pool.update_track_pitch(r0, t_pos, -24.0, 33.0);
    let (updated_l, _, mixed) = render_track(&mut pool, r0, t_pos, &bank);
    assert!(mixed >= 1);
    assert!(peak_abs(&updated_l) > 0.005);
    pool.panic_fade_all();

    // SliceRegion clamping edge cases including start >= end / loop start outside.
    assert_eq!(SliceRegion::new(0, 0, 0).clamp_to_len(100), None);
    assert_eq!(
        SliceRegion::new(10, 10, 10).clamp_to_len(100),
        Some((9, 10, 9))
    );
    assert_eq!(SliceRegion::new(0, 10, 0).clamp_to_len(0), None);
    assert_eq!(
        SliceRegion::new(500, 100, 0).clamp_to_len(100),
        Some((99, 100, 99))
    );
    assert_eq!(
        SliceRegion::new(10, 50, 5).clamp_to_len(100),
        Some((10, 50, 10))
    );
    assert_eq!(
        SliceRegion::new(10, 50, 500).clamp_to_len(100),
        Some((10, 50, 49))
    );
    assert_eq!(SliceRegion::FULL.clamp_to_len(4096), Some((0, 4096, 0)));

    // Fractional pitch loop wrap on an unaligned loop pointer.
    let t_frac = TrackId::from_const(3);
    let mut p_frac = voice_params(r0, t_frac, src.len(), PlaybackMode::Loop, 0.8, 0);
    p_frac.pitch_semitones = 7.3;
    let alloc_frac = pool.trigger_voice_region(
        region_params(
            p_frac,
            SliceRegion::new(37, 3891, 123),
            StretchMode::Off,
            1.0,
        ),
        |_, _| false,
    );
    assert_eq!(alloc_frac.tier, StealTier::Idle);
    for _ in 0..24 {
        let (bl, _, mixed) = render_track(&mut pool, r0, t_frac, &bank);
        assert!(mixed >= 1);
        assert!(peak_abs(&bl) > 0.005);
    }
    assert!(pool.voice(alloc_frac.voice_index).is_some_and(|v| v.active));

    // Reverse loop with extreme negative pitch and fractional loop start.
    let t_rev_loop = TrackId::from_const(4);
    let mut p_rev = voice_params(r0, t_rev_loop, src.len(), PlaybackMode::ReverseLoop, 0.8, 0);
    p_rev.pitch_semitones = -5.7;
    let alloc_rev = pool.trigger_voice_region(
        region_params(
            p_rev,
            SliceRegion::new(100, 3000, 251),
            StretchMode::Off,
            1.0,
        ),
        |_, _| false,
    );
    assert_eq!(alloc_rev.tier, StealTier::Idle);
    for _ in 0..24 {
        let (bl, _, mixed) = render_track(&mut pool, r0, t_rev_loop, &bank);
        assert!(mixed >= 1);
        assert!(peak_abs(&bl) > 0.005);
    }
    assert!(pool.voice(alloc_rev.voice_index).is_some_and(|v| v.active));

    // Reverse one-shot finishes and marks inactive.
    let t_rev_one = TrackId::from_const(5);
    let mut p_one = voice_params(r0, t_rev_one, src.len(), PlaybackMode::Reverse, 0.8, 0);
    p_one.pitch_semitones = 12.0;
    let alloc_one = pool.trigger_voice_region(
        region_params(
            p_one,
            SliceRegion::new(3900, 4096, 3900),
            StretchMode::Off,
            1.0,
        ),
        |_, _| false,
    );
    for _ in 0..10 {
        let _ = render_track(&mut pool, r0, t_rev_one, &bank);
        if pool.voice(alloc_one.voice_index).is_some_and(|v| !v.active) {
            break;
        }
    }
    assert!(pool.voice(alloc_one.voice_index).is_some_and(|v| !v.active));

    // PingPong slice seam.
    let t_ping = TrackId::from_const(6);
    let p_ping = voice_params(r0, t_ping, src.len(), PlaybackMode::PingPong, 0.7, 0);
    let alloc_ping = pool.trigger_voice_region(
        region_params(
            p_ping,
            SliceRegion::new(2048, 2304, 2050),
            StretchMode::Off,
            1.0,
        ),
        |_, _| false,
    );
    for _ in 0..8 {
        let (bl, _, mixed) = render_track(&mut pool, r0, t_ping, &bank);
        assert!(mixed >= 1);
        assert!(peak_abs(&bl) > 0.002);
    }
    assert!(pool.voice(alloc_ping.voice_index).is_some_and(|v| v.active));

    // Zero-length sample trigger and empty/missing sample bank slots stay inactive.
    let t_zero = TrackId::from_const(7);
    let zero_alloc = pool.trigger_voice_region(
        region_params(
            voice_params(r0, t_zero, 0, PlaybackMode::OneShot, 0.9, 0),
            SliceRegion::new(5, 2, 0),
            StretchMode::Wsola,
            1.0,
        ),
        |_, _| false,
    );
    let (_, _, mixed_zero) = render_track(&mut pool, r0, t_zero, &bank);
    assert_eq!(mixed_zero, 0);
    assert!(pool
        .voice(zero_alloc.voice_index)
        .is_some_and(|v| !v.active));

    // Missing sample slot cleans up active voice on render.
    let mut miss_params = voice_params(r0, t_zero, src.len(), PlaybackMode::Loop, 0.9, 0);
    miss_params.sample_slot = 200;
    let miss_alloc = pool.trigger_voice(miss_params, |_, _| false);
    let (_, _, mixed_miss) = render_track(&mut pool, r0, t_zero, &bank);
    assert_eq!(mixed_miss, 0);
    assert!(pool
        .voice(miss_alloc.voice_index)
        .is_some_and(|v| !v.active));

    // Empty sample buffer in slot 1 cleans up voice as well.
    assert!(bank.insert(1, SampleBuffer::from_mono(&[])));
    let mut empty_params = voice_params(r0, t_zero, 8, PlaybackMode::Loop, 0.9, 0);
    empty_params.sample_slot = 1;
    let empty_alloc = pool.trigger_voice(empty_params, |_, _| false);
    let (_, _, mixed_empty) = render_track(&mut pool, r0, t_zero, &bank);
    assert_eq!(mixed_empty, 0);
    assert!(pool
        .voice(empty_alloc.voice_index)
        .is_some_and(|v| !v.active));

    Ok(())
}

#[test]
fn voice_stretch_modes_fast_slow_ratios_and_slot_lifecycle() -> Result<(), String> {
    assert_eq!(StretchMode::from_u8(0), StretchMode::Off);
    assert_eq!(StretchMode::from_u8(1), StretchMode::Wsola);
    assert_eq!(StretchMode::from_u8(2), StretchMode::Pvoc);
    assert_eq!(StretchMode::from_u8(99), StretchMode::Off);
    assert_eq!(StretchMode::default(), StretchMode::Off);

    let r0 = RackId::from_const(0);
    let mut bank = SampleBank::new();
    let src = make_sine(8192, 300.0, 0.6);
    assert!(bank.insert(0, SampleBuffer::from_mono(&src)));

    let modes = [
        (StretchMode::Wsola, 0.25f32),
        (StretchMode::Wsola, 4.0f32),
        (StretchMode::Pvoc, 0.5f32),
        (StretchMode::Pvoc, 2.0f32),
    ];
    for (idx, (mode, ratio)) in modes.iter().enumerate() {
        let mut pool = GlobalVoicePool::new();
        let t = TrackId::from_const((idx % 8) as u8);
        let mut p = voice_params(r0, t, src.len(), PlaybackMode::Loop, 0.85, 0);
        p.pitch_semitones = if idx % 2 == 0 { 2.0 } else { -3.0 };
        let alloc = pool.trigger_voice_region(
            region_params(p, SliceRegion::FULL, *mode, *ratio),
            |_, _| false,
        );
        assert_eq!(alloc.tier, StealTier::Idle);
        assert_eq!(pool.active_stretch_slot_count(), 1);
        assert_eq!(
            pool.voice(alloc.voice_index).map(|v| v.stretch_mode),
            Some(*mode)
        );
        let mut saw_audio = false;
        for _ in 0..6 {
            let (bl, br, mixed) = render_track(&mut pool, r0, t, &bank);
            assert!(mixed >= 1, "mode {mode:?} ratio {ratio} silent");
            if peak_abs(&bl) > 0.002 || peak_abs(&br) > 0.002 {
                saw_audio = true;
            }
        }
        assert!(saw_audio, "mode {mode:?} ratio {ratio} produced silence");

        // Live pitch / filter / modulation updates on stretched voice.
        pool.update_track_pitch(r0, t, 5.0, 12.0);
        pool.update_track_filter(r0, t, SvfMode::HighPass, 800.0, 0.5);
        pool.apply_track_modulation(
            r0,
            t,
            SvfMode::BandPass,
            1_000.0,
            0.2,
            0.0,
            0.0,
            0.5,
            0.1,
            -0.25,
        );
        let (bl, _, mixed) = render_track(&mut pool, r0, t, &bank);
        assert!(mixed >= 1);
        assert_clean(&bl);

        // release_voice_checked requires matching rack, track, and 26-bit sequence.
        let seq26 = pool
            .voice(alloc.voice_index)
            .map(|v| (v.trigger_seq as u32) & 0x03FF_FFFF)
            .test("voice seq")?;
        assert!(!pool.release_voice_checked(alloc.voice_index, RackId::from_const(1), t, seq26));
        assert!(!pool.release_voice_checked(alloc.voice_index, r0, TrackId::from_const(7), seq26));
        assert!(!pool.release_voice_checked(alloc.voice_index, r0, t, seq26.wrapping_add(1)));
        assert!(pool.release_voice_checked(alloc.voice_index, r0, t, seq26));
        assert!(pool
            .voice(alloc.voice_index)
            .is_some_and(|v| v.is_releasing()));
        pool.fade_out_track(r0, t);
        for _ in 0..80 {
            let _ = render_track(&mut pool, r0, t, &bank);
            if pool.voice(alloc.voice_index).is_some_and(|v| !v.active) {
                break;
            }
        }
        assert!(pool.voice(alloc.voice_index).is_some_and(|v| !v.active));
        assert_eq!(pool.active_stretch_slot_count(), 0);
    }

    // Stretch pool saturation: 10 Wsola triggers displace oldest owners, capped at 8.
    let mut sat = GlobalVoicePool::new();
    let mut first_alloc = None;
    for i in 0..(MAX_STRETCH_VOICES + 2) {
        let t = TrackId::from_const((i % 16) as u8);
        let alloc = sat.trigger_voice_region(
            region_params(
                voice_params(r0, t, src.len(), PlaybackMode::Loop, 0.8, 0),
                SliceRegion::FULL,
                StretchMode::Wsola,
                1.0,
            ),
            |_, _| false,
        );
        if i == 0 {
            first_alloc = Some(alloc);
        }
    }
    assert!(sat.active_stretch_slot_count() <= MAX_STRETCH_VOICES);
    assert!(sat.active_stretch_slot_count() >= 1);
    if let Some(alloc) = first_alloc {
        let _ = render_track(&mut sat, r0, TrackId::from_const(0), &bank);
        // Displaced older voice is cleaned up (may be inactive or re-triggered).
        assert!(sat.voice(alloc.voice_index).is_some());
    }
    sat.panic_fade_all();
    assert!(sat.active_stretch_slot_count() > 0);
    for t in 0..16u8 {
        let _ = render_track(&mut sat, r0, TrackId::from_const(t), &bank);
    }
    assert_eq!(sat.active_stretch_slot_count(), 0);

    // Natural completion of a one-shot stretched voice releases its slot.
    for mode in [StretchMode::Wsola, StretchMode::Pvoc] {
        let mut pool = GlobalVoicePool::new();
        let t = TrackId::from_const(0);
        let alloc = pool.trigger_voice_region(
            region_params(
                voice_params(r0, t, 512, PlaybackMode::OneShot, 0.8, 0),
                SliceRegion::new(0, 512, 0),
                mode,
                2.0,
            ),
            |_, _| false,
        );
        let mut ended = false;
        for _ in 0..200 {
            let _ = render_track(&mut pool, r0, t, &bank);
            if pool.voice(alloc.voice_index).is_some_and(|v| !v.active) {
                ended = true;
                break;
            }
        }
        assert!(ended, "one-shot stretch {mode:?} did not finish");
        assert_eq!(pool.active_stretch_slot_count(), 0);
    }

    // Triggering with sample_len 0 and Wsola never acquires a stretch slot.
    let mut zero_pool = GlobalVoicePool::new();
    let z = zero_pool.trigger_voice_region(
        region_params(
            voice_params(r0, TrackId::from_const(0), 0, PlaybackMode::Loop, 0.9, 0),
            SliceRegion::FULL,
            StretchMode::Wsola,
            1.0,
        ),
        |_, _| false,
    );
    assert_eq!(zero_pool.active_stretch_slot_count(), 0);
    let _ = render_track(&mut zero_pool, r0, TrackId::from_const(0), &bank);
    assert!(zero_pool.voice(z.voice_index).is_some_and(|v| !v.active));
    Ok(())
}

#[test]
fn voice_64_saturation_steal_tiers_dying_tail_overflow_and_controls() -> Result<(), String> {
    let r0 = RackId::from_const(0);
    let t0 = TrackId::from_const(0);
    let t1 = TrackId::from_const(1);
    let mut bank = SampleBank::new();
    let src = make_sine(4096, 440.0, 0.6);
    assert!(bank.insert(0, SampleBuffer::from_mono(&src)));

    // Fill 64 slots: all Idle; release one slot -> next trigger steals ReleasingLowest.
    let mut pool = GlobalVoicePool::new();
    for _ in 0..GLOBAL_VOICE_COUNT {
        let alloc = pool.trigger_voice(
            voice_params(r0, t0, src.len(), PlaybackMode::Loop, 0.8, 0),
            |_, _| false,
        );
        assert_eq!(alloc.tier, StealTier::Idle);
    }
    assert_eq!(pool.active_voice_count(), GLOBAL_VOICE_COUNT);
    assert_eq!(pool.steal_count(), 0);
    assert_eq!(pool.last_steal_tier(), Some(StealTier::Idle));
    pool.release_voice_index(5);
    assert!(pool.voice(5).is_some_and(|v| v.is_releasing()));
    let stolen = pool.trigger_voice(
        voice_params(r0, t0, src.len(), PlaybackMode::Loop, 0.8, 0),
        |_, _| false,
    );
    assert_eq!(stolen.tier, StealTier::ReleasingLowest);
    assert_eq!(stolen.voice_index, 5);
    assert_eq!(pool.steal_count(), 1);
    assert_eq!(pool.last_steal_tier(), Some(StealTier::ReleasingLowest));
    assert_eq!(pool.active_voice_count(), GLOBAL_VOICE_COUNT);

    // Second release still steals ReleasingLowest from the newly releasing slot.
    pool.release_voice_index(10);
    let stolen_low = pool.trigger_voice(
        voice_params(r0, t0, src.len(), PlaybackMode::Loop, 0.8, 0),
        |_, _| false,
    );
    assert_eq!(stolen_low.tier, StealTier::ReleasingLowest);
    assert_eq!(stolen_low.voice_index, 10);

    // Tier 3 MutedOldest: no releasing voices, oldest voice on muted pair selected.
    let mut muted_pool = GlobalVoicePool::new();
    let muted_first = muted_pool.trigger_voice(
        voice_params(r0, t0, src.len(), PlaybackMode::Loop, 0.8, 0),
        |_, _| false,
    );
    for _ in 1..GLOBAL_VOICE_COUNT {
        let _ = muted_pool.trigger_voice(
            voice_params(r0, t1, src.len(), PlaybackMode::Loop, 0.8, 0),
            |_, _| false,
        );
    }
    let muted_steal = muted_pool.trigger_voice(
        voice_params(r0, t1, src.len(), PlaybackMode::Loop, 0.8, 0),
        |rack, track| rack == r0 && track == t0,
    );
    assert_eq!(muted_steal.tier, StealTier::MutedOldest);
    assert_eq!(muted_steal.voice_index, muted_first.voice_index);

    // Tier 4 ActiveLowestOldest: lowest envelope level, then oldest tie-breaker.
    let mut active_pool = GlobalVoicePool::new();
    let mut low_idx = 0usize;
    for i in 0..GLOBAL_VOICE_COUNT {
        let vel = if i == 7 { 0.1 } else { 0.9 };
        let alloc = active_pool.trigger_voice(
            voice_params(r0, t0, src.len(), PlaybackMode::Loop, vel, 0),
            |_, _| false,
        );
        if i == 7 {
            low_idx = alloc.voice_index;
        }
    }
    let active_steal = active_pool.trigger_voice(
        voice_params(r0, t0, src.len(), PlaybackMode::Loop, 0.9, 0),
        |_, _| false,
    );
    assert_eq!(active_steal.tier, StealTier::ActiveLowestOldest);
    assert_eq!(active_steal.voice_index, low_idx);

    let mut tie_pool = GlobalVoicePool::new();
    for i in 0..GLOBAL_VOICE_COUNT {
        let alloc = tie_pool.trigger_voice(
            voice_params(r0, t0, src.len(), PlaybackMode::Loop, 0.5, 0),
            |_, _| false,
        );
        assert_eq!(alloc.voice_index, i);
    }
    let tie_steal = tie_pool.trigger_voice(
        voice_params(r0, t0, src.len(), PlaybackMode::Loop, 0.5, 0),
        |_, _| false,
    );
    assert_eq!(tie_steal.tier, StealTier::ActiveLowestOldest);
    assert_eq!(tie_steal.voice_index, 0);

    // Dying-tail overflow: 64 active voices + 24 steals saturates 16-slot tail pool.
    let mut tail_pool = GlobalVoicePool::new();
    for _ in 0..GLOBAL_VOICE_COUNT {
        let _ = tail_pool.trigger_voice(
            voice_params(r0, t0, src.len(), PlaybackMode::Loop, 0.8, 0),
            |_, _| false,
        );
    }
    let _ = render_track(&mut tail_pool, r0, t0, &bank);
    let extra = DYING_TAIL_COUNT + 8;
    for _ in 0..extra {
        let _ = tail_pool.trigger_voice(
            voice_params(r0, t0, src.len(), PlaybackMode::Loop, 0.8, 0),
            |_, _| false,
        );
    }
    assert_eq!(tail_pool.steal_count(), extra as u64);
    assert_eq!(tail_pool.active_dying_tail_count(), DYING_TAIL_COUNT);
    assert_eq!(tail_pool.active_voice_count(), GLOBAL_VOICE_COUNT);
    let (tl, _, mixed) = render_track(&mut tail_pool, r0, t0, &bank);
    assert!(mixed >= 1);
    assert!(peak_abs(&tl) > 0.01);
    for _ in 0..4 {
        let _ = render_track(&mut tail_pool, r0, t0, &bank);
    }
    assert_eq!(tail_pool.active_dying_tail_count(), 0);

    // Stretched / ramp-only tails via displaced Wsola owner + panic_fade_all cleanup.
    let mut ramp_pool = GlobalVoicePool::new();
    for _ in 0..MAX_STRETCH_VOICES {
        let _ = ramp_pool.trigger_voice_region(
            region_params(
                voice_params(r0, t0, src.len(), PlaybackMode::Loop, 0.8, 0),
                SliceRegion::FULL,
                StretchMode::Wsola,
                1.0,
            ),
            |_, _| false,
        );
    }
    for _ in 0..3 {
        let _ = render_track(&mut ramp_pool, r0, t0, &bank);
    }
    for _ in 0..2 {
        let _ = ramp_pool.trigger_voice_region(
            region_params(
                voice_params(r0, t1, src.len(), PlaybackMode::Loop, 0.8, 0),
                SliceRegion::FULL,
                StretchMode::Wsola,
                1.0,
            ),
            |_, _| false,
        );
    }
    assert!(ramp_pool.has_active_voice_for_rack(r0));
    assert!(ramp_pool.active_dying_tail_count() >= 1);
    assert!(ramp_pool.track_envelope_level(r0, t0) >= 0.0);
    let _ = render_track(&mut ramp_pool, r0, t0, &bank);
    ramp_pool.panic_fade_all();
    assert_eq!(ramp_pool.active_dying_tail_count(), 0);

    // Shedding, fade-out controls, release helpers, and idle shed.
    let mut ctl = GlobalVoicePool::new();
    assert!(!ctl.shed_lowest_priority_voice());
    let a = ctl.trigger_voice(
        voice_params(r0, t0, src.len(), PlaybackMode::Loop, 0.6, 0),
        |_, _| false,
    );
    let b = ctl.trigger_voice(
        voice_params(r0, t1, src.len(), PlaybackMode::Loop, 0.8, 0),
        |_, _| false,
    );
    assert!(ctl.shed_lowest_priority_voice());
    assert!(ctl.voice(a.voice_index).is_some_and(|v| v.is_releasing()));
    ctl.release_track_note(r0, t1, 60);
    ctl.release_track(r0, t1);
    ctl.fade_out_track(r0, t1);
    ctl.fade_out_rack(r0);
    let _ = render_track(&mut ctl, r0, t0, &bank);
    let _ = render_track(&mut ctl, r0, t1, &bank);
    assert!(ctl.voice(b.voice_index).is_some());
    ctl.panic_fade_all();
    for v in ctl.voices() {
        if v.active {
            assert!(v.is_releasing());
        }
    }
    // Out-of-range voice accessors return None.
    assert!(ctl.voice(GLOBAL_VOICE_COUNT).is_none());
    assert!(ctl.voice_mut(GLOBAL_VOICE_COUNT).is_none());
    assert!(!ctl.release_voice_checked(GLOBAL_VOICE_COUNT, r0, t0, 0));

    Ok(())
}

#[test]
fn voice_choke_groups_racks_and_disk_stream_continuation() -> Result<(), String> {
    let r0 = RackId::from_const(0);
    let r1 = RackId::from_const(1);
    let t0 = TrackId::from_const(0);
    let t1 = TrackId::from_const(1);
    let mut bank = SampleBank::new();
    let src = make_sine(2048, 440.0, 0.5);
    assert!(bank.insert(0, SampleBuffer::from_mono(&src)));

    // Choke group > MAX_CHOKE_GROUP clamps to 8; isolation per rack; group 0 never chokes.
    let mut choke = GlobalVoicePool::new();
    let c0 = choke.trigger_voice(
        voice_params(r0, t0, src.len(), PlaybackMode::Loop, 0.9, 99),
        |_, _| false,
    );
    assert_eq!(choke.voice(c0.voice_index).map(|v| v.choke_group), Some(8));
    let c1 = choke.trigger_voice(
        voice_params(r0, t1, src.len(), PlaybackMode::Loop, 0.9, 99),
        |_, _| false,
    );
    assert_eq!(c1.choked_count, 1);
    assert!(choke
        .voice(c0.voice_index)
        .is_some_and(|v| v.is_releasing() && v.fade_out_16_rem == 16));
    assert_eq!(choke.choke_events(), 1);
    let other_rack = choke.trigger_voice(
        voice_params(r1, t0, src.len(), PlaybackMode::Loop, 0.9, 8),
        |_, _| false,
    );
    assert_eq!(other_rack.choked_count, 0);
    let other_rack_2 = choke.trigger_voice(
        voice_params(r1, t1, src.len(), PlaybackMode::Loop, 0.9, 8),
        |_, _| false,
    );
    assert_eq!(other_rack_2.choked_count, 1);
    assert_eq!(choke.choke_events(), 2);
    let z0 = choke.trigger_voice(
        voice_params(r0, t0, src.len(), PlaybackMode::Loop, 0.9, 0),
        |_, _| false,
    );
    let z1 = choke.trigger_voice(
        voice_params(r0, t0, src.len(), PlaybackMode::Loop, 0.9, 0),
        |_, _| false,
    );
    assert_eq!(z0.choked_count, 0);
    assert_eq!(z1.choked_count, 0);

    // DiskStreamer continuation from RAM head, then fully streaming start >= head.
    let stream_total = 4096usize;
    let s_l: Arc<[f32]> = make_sine(stream_total, 250.0, 0.5).into();
    let s_r: Arc<[f32]> = make_sine(stream_total, 250.0, 0.4).into();
    let ds = DiskStreamer::spawn(
        DiskStreamSource::MemoryStereo {
            left: s_l,
            right: s_r,
        },
        512,
    )
    .test("spawn voice streamer")?;
    let head = make_sine(128, 250.0, 0.5);
    let streamed_buf = SampleBuffer::from_mono(&head).with_disk_streamer(Arc::new(ds));
    assert!(streamed_buf.is_disk_streamed());
    assert_eq!(streamed_buf.head_len(), 128);
    assert_eq!(streamed_buf.total_frames(), stream_total);
    assert!(streamed_buf.resident_bytes() > 0);

    let mut dbank = SampleBank::new();
    assert!(dbank.insert(0, streamed_buf));

    let mut dpool = GlobalVoicePool::new();
    let p_head = voice_params(r0, t0, stream_total, PlaybackMode::OneShot, 0.9, 0);
    let a_head = dpool.trigger_voice_with_sample(
        region_params(p_head, SliceRegion::FULL, StretchMode::Off, 1.0),
        dbank.get(0).test("streamed sample in bank")?,
        |_, _| false,
    );
    assert_eq!(a_head.tier, StealTier::Idle);
    let mut total_audio = 0usize;
    for _ in 0..1000 {
        let mut l = [0.0f32; BLOCK_FRAMES];
        let mut r = [0.0f32; BLOCK_FRAMES];
        let mixed = dpool.render_track_voices(r0, t0, &dbank, (&mut l, &mut r), (1.0, 1.0));
        assert_clean(&l);
        assert_clean(&r);
        if mixed > 0 && (peak_abs(&l) > 0.001 || peak_abs(&r) > 0.001) {
            total_audio += 1;
        }
        if mixed == 0 {
            std::thread::sleep(Duration::from_millis(1));
        }
        if dpool.voice(a_head.voice_index).is_some_and(|v| !v.active) {
            break;
        }
    }
    assert!(total_audio > 0);
    assert!(dpool.voice(a_head.voice_index).is_some_and(|v| !v.active));
    let attached = dbank
        .get(0)
        .and_then(SampleBuffer::disk_streamer)
        .test("streamer")?;
    assert!(attached.streamed_frames() > 0);
    attached.stop();

    // start_frame >= head_len: voice begins directly in streaming mode and loops.
    let s2_l: Arc<[f32]> = make_sine(stream_total, 330.0, 0.5).into();
    let s2_r: Arc<[f32]> = make_sine(stream_total, 330.0, 0.5).into();
    let ds2 = DiskStreamer::spawn(
        DiskStreamSource::MemoryStereo {
            left: s2_l,
            right: s2_r,
        },
        512,
    )
    .test("spawn second voice streamer")?;
    let buf2 =
        SampleBuffer::from_mono(&make_sine(128, 330.0, 0.5)).with_disk_streamer(Arc::new(ds2));
    assert!(dbank.insert(1, buf2));
    let t_stream = TrackId::from_const(2);
    let mut p_direct = voice_params(r0, t_stream, stream_total, PlaybackMode::Loop, 0.9, 0);
    p_direct.sample_slot = 1;
    let a_direct = dpool.trigger_voice_with_sample(
        region_params(
            p_direct,
            SliceRegion::new(512, 2048, 512),
            StretchMode::Wsola,
            1.0,
        ),
        dbank.get(1).test("second streamed sample")?,
        |_, _| false,
    );
    assert!(dpool
        .voice(a_direct.voice_index)
        .is_some_and(|v| v.streaming_from_disk && v.stretch_mode == StretchMode::Off));
    let ds2_handle = dbank
        .get(1)
        .and_then(SampleBuffer::disk_streamer)
        .test("ds2")?;
    assert!(wait_until(Duration::from_secs(2), || {
        ds2_handle.available_frames() >= BLOCK_FRAMES
    }));
    let mut saw_direct = false;
    for _ in 0..4 {
        let (bl, br, mixed) = render_track(&mut dpool, r0, t_stream, &dbank);
        assert!(mixed >= 1);
        if peak_abs(&bl) > 0.001 || peak_abs(&br) > 0.001 {
            saw_direct = true;
        }
    }
    assert!(saw_direct);
    dpool.panic_fade_all();
    assert!(dpool
        .voice(a_direct.voice_index)
        .is_some_and(|v| v.active && v.streaming_from_disk && v.fade_out_16_rem == 16));
    let mut fade_completed = false;
    for _ in 0..64 {
        let (_bl, _br, mixed) = render_track(&mut dpool, r0, t_stream, &dbank);
        if mixed == 0 {
            std::thread::sleep(Duration::from_millis(1));
        }
        if dpool
            .voice(a_direct.voice_index)
            .is_some_and(|v| !v.active && !v.streaming_from_disk)
        {
            fade_completed = true;
            break;
        }
    }
    assert!(fade_completed);

    Ok(())
}
