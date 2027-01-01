use std::fs;
use std::path::Path;

use sp16_dsp::sanitize_clamp;

pub const WAV_SAMPLE_RATE_HZ: u32 = 44_100;
pub const WAV_CHANNELS: u16 = 2;
pub const WAV_BITS_PER_SAMPLE: u16 = 16;
pub const WAV_HEADER_BYTES: usize = 44;

#[derive(Copy, Clone, PartialEq, Debug)]
pub struct WavStats {
    pub sample_rate_hz: u32,
    pub frames: usize,
    pub bytes_written: usize,
    pub non_finite_scrubbed: usize,
    pub peak_abs: f32,
    pub rms: f32,
}

/// Encodes interleaved stereo `f32` samples as a standards-compliant 16-bit PCM RIFF/WAVE
/// byte buffer after sanitizing every sample via `sp16_dsp::sanitize_clamp` (`[-1.0, 1.0]`,
/// zero `NaN`/`Inf`/subnormals).
pub fn encode_wav_stereo_f32(
    sample_rate_hz: u32,
    interleaved_stereo: &[f32],
) -> Result<(Vec<u8>, WavStats), String> {
    if sample_rate_hz == 0 {
        return Err("WAV sample_rate_hz must be non-zero".to_owned());
    }
    if interleaved_stereo.is_empty() || interleaved_stereo.len() % 2 != 0 {
        return Err("WAV stereo buffer must be non-empty with an even sample count".to_owned());
    }

    let frames = interleaved_stereo.len() / 2;
    let data_bytes_usize = interleaved_stereo
        .len()
        .checked_mul(2)
        .ok_or_else(|| "WAV data size overflow".to_owned())?;
    let data_bytes =
        u32::try_from(data_bytes_usize).map_err(|_| "WAV data exceeds u32 ceiling".to_owned())?;
    let riff_chunk_size = data_bytes
        .checked_add(36)
        .ok_or_else(|| "WAV RIFF chunk size overflow".to_owned())?;
    let block_align: u16 = WAV_CHANNELS * (WAV_BITS_PER_SAMPLE / 8);
    let byte_rate = sample_rate_hz
        .checked_mul(u32::from(block_align))
        .ok_or_else(|| "WAV byte rate overflow".to_owned())?;

    let mut out = Vec::with_capacity(WAV_HEADER_BYTES + data_bytes_usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_chunk_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");

    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes()); // PCM subchunk size
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM format = 1
    out.extend_from_slice(&WAV_CHANNELS.to_le_bytes());
    out.extend_from_slice(&sample_rate_hz.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&WAV_BITS_PER_SAMPLE.to_le_bytes());

    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());

    let mut chunk_buf = [0.0f32; 256];
    let mut non_finite_scrubbed = 0usize;
    let mut peak_abs = 0.0f32;
    let mut sum_sq = 0.0f64;

    for slice in interleaved_stereo.chunks(chunk_buf.len()) {
        let len = slice.len();
        chunk_buf[..len].copy_from_slice(slice);
        non_finite_scrubbed =
            non_finite_scrubbed.saturating_add(sanitize_clamp(&mut chunk_buf[..len], 1.0));

        for &sample in &chunk_buf[..len] {
            let abs = sample.abs();
            if abs > peak_abs {
                peak_abs = abs;
            }
            let s64 = f64::from(sample);
            sum_sq += s64 * s64;

            let scaled = (sample * 32_767.0_f32).round();
            let clamped = scaled.clamp(-32_768.0_f32, 32_767.0_f32) as i16;
            out.extend_from_slice(&clamped.to_le_bytes());
        }
    }

    let rms = (sum_sq / (interleaved_stereo.len() as f64)).sqrt() as f32;
    let stats = WavStats {
        sample_rate_hz,
        frames,
        bytes_written: out.len(),
        non_finite_scrubbed,
        peak_abs,
        rms,
    };

    Ok((out, stats))
}

/// Pure-Rust stereo 16-bit PCM `.wav` writer sanitizing samples via `sp16_dsp::sanitize_clamp`.
pub fn write_wav_stereo_f32(
    path: &Path,
    sample_rate_hz: u32,
    interleaved_stereo: &[f32],
) -> Result<WavStats, String> {
    let (bytes, stats) = encode_wav_stereo_f32(sample_rate_hz, interleaved_stereo)?;
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|err| format!("failed to create WAV output directory: {err}"))?;
        }
    }
    fs::write(path, &bytes).map_err(|err| format!("failed to write WAV file: {err}"))?;
    Ok(stats)
}

/// Validates a 16-bit stereo PCM RIFF/WAVE payload and returns decoded RMS/peak statistics.
pub fn verify_wav_stereo_pcm16(
    bytes: &[u8],
    expected_rate_hz: u32,
    expected_frames: usize,
) -> Result<WavStats, String> {
    if expected_frames == 0 {
        return Err("expected WAV frame count must be non-zero".to_owned());
    }
    let expected_rate_bytes = expected_rate_hz
        .checked_mul(4)
        .ok_or_else(|| "expected WAV byte rate overflow".to_owned())?;
    let expected_data_bytes = expected_frames
        .checked_mul(4)
        .ok_or_else(|| "expected WAV frame count overflow".to_owned())?;
    let expected_total = WAV_HEADER_BYTES
        .checked_add(expected_data_bytes)
        .ok_or_else(|| "expected WAV total size overflow".to_owned())?;
    let expected_riff_size = expected_data_bytes
        .checked_add(36)
        .ok_or_else(|| "expected WAV RIFF chunk size overflow".to_owned())?;
    if bytes.len() != expected_total {
        return Err(format!(
            "WAV byte length mismatch: expected {expected_total}, got {}",
            bytes.len()
        ));
    }

    if &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" || &bytes[12..16] != b"fmt " {
        return Err("WAV missing RIFF/WAVE/fmt header".to_owned());
    }
    let riff_size = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    if riff_size as usize != expected_riff_size {
        return Err("WAV RIFF chunk size mismatch".to_owned());
    }
    let fmt_size = u32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let audio_fmt = u16::from_le_bytes([bytes[20], bytes[21]]);
    let channels = u16::from_le_bytes([bytes[22], bytes[23]]);
    let rate = u32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]);
    let byte_rate = u32::from_le_bytes([bytes[28], bytes[29], bytes[30], bytes[31]]);
    let block_align = u16::from_le_bytes([bytes[32], bytes[33]]);
    let bits_per_sample = u16::from_le_bytes([bytes[34], bytes[35]]);
    if fmt_size != 16
        || audio_fmt != 1
        || channels != WAV_CHANNELS
        || rate != expected_rate_hz
        || byte_rate != expected_rate_bytes
        || block_align != 4
        || bits_per_sample != WAV_BITS_PER_SAMPLE
    {
        return Err("WAV fmt chunk fields mismatch".to_owned());
    }
    if &bytes[36..40] != b"data" {
        return Err("WAV missing data chunk".to_owned());
    }
    let data_size = u32::from_le_bytes([bytes[40], bytes[41], bytes[42], bytes[43]]);
    if data_size as usize != expected_data_bytes {
        return Err("WAV data chunk size mismatch".to_owned());
    }

    let mut peak_abs = 0.0f32;
    let mut sum_sq = 0.0f64;
    let sample_count = expected_frames * 2;
    for pair in bytes[WAV_HEADER_BYTES..].chunks_exact(2) {
        let s = i16::from_le_bytes([pair[0], pair[1]]);
        let norm = (f32::from(s) / 32_767.0_f32).clamp(-1.0, 1.0);
        let abs = norm.abs();
        if abs > peak_abs {
            peak_abs = abs;
        }
        let s64 = f64::from(norm);
        sum_sq += s64 * s64;
    }

    let rms = (sum_sq / (sample_count as f64)).sqrt() as f32;
    Ok(WavStats {
        sample_rate_hz: rate,
        frames: expected_frames,
        bytes_written: bytes.len(),
        non_finite_scrubbed: 0,
        peak_abs,
        rms,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav_verify_error(result: Result<WavStats, String>) -> String {
        match result {
            Err(err) => err,
            Ok(_) => String::new(),
        }
    }

    #[test]
    fn wav_encoder_sanitizes_non_finite_samples_and_emits_valid_header() {
        let samples = [
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::from_bits(0x0000_0001),
            -2.5,
            2.5,
            0.5,
            -0.5,
        ];
        let encoded = encode_wav_stereo_f32(WAV_SAMPLE_RATE_HZ, &samples);
        assert!(encoded.is_ok());
        let Ok((bytes, stats)) = encoded else { return };
        assert_eq!(stats.frames, 4);
        assert_eq!(stats.non_finite_scrubbed, 3);
        assert!(stats.peak_abs <= 1.0);
        assert!(stats.rms > 0.1);

        let verified = verify_wav_stereo_pcm16(&bytes, WAV_SAMPLE_RATE_HZ, 4);
        assert!(verified.is_ok());
        // First 4 samples (NaN, +Inf, -Inf, subnormal) must all decode to exact PCM 0.
        for idx in 0..4 {
            let off = WAV_HEADER_BYTES + idx * 2;
            let pcm = i16::from_le_bytes([bytes[off], bytes[off + 1]]);
            assert_eq!(pcm, 0);
        }
        // Clamped -2.5 / +2.5 must saturate cleanly at -32767 / +32767.
        let neg = i16::from_le_bytes([bytes[WAV_HEADER_BYTES + 8], bytes[WAV_HEADER_BYTES + 9]]);
        let pos = i16::from_le_bytes([bytes[WAV_HEADER_BYTES + 10], bytes[WAV_HEADER_BYTES + 11]]);
        assert_eq!(neg, -32_767);
        assert_eq!(pos, 32_767);
    }

    #[test]
    fn wav_verifier_rejects_zero_frames_and_overflow_inputs() {
        let encoded = encode_wav_stereo_f32(WAV_SAMPLE_RATE_HZ, &[0.1, -0.1, 0.2, -0.2]);
        assert!(encoded.is_ok());
        let Ok((bytes, _)) = encoded else { return };

        assert!(verify_wav_stereo_pcm16(&bytes, WAV_SAMPLE_RATE_HZ, 0).is_err());
        assert!(verify_wav_stereo_pcm16(&bytes, WAV_SAMPLE_RATE_HZ, usize::MAX).is_err());
        assert!(verify_wav_stereo_pcm16(&bytes, WAV_SAMPLE_RATE_HZ, usize::MAX / 4).is_err());
        assert!(verify_wav_stereo_pcm16(&bytes, WAV_SAMPLE_RATE_HZ, usize::MAX / 4 + 1).is_err());
        assert!(verify_wav_stereo_pcm16(&bytes, u32::MAX, 2).is_err());
    }

    #[test]
    fn wav_verify_rejects_each_header_field_violation() {
        let encoded = encode_wav_stereo_f32(WAV_SAMPLE_RATE_HZ, &[0.25, -0.25, 0.5, -0.5]);
        let Ok((bytes, _)) = encoded else { return };
        let frames = 2usize;
        let expected_rate = WAV_SAMPLE_RATE_HZ;
        let expected_total = WAV_HEADER_BYTES + frames * 4;
        assert_eq!(bytes.len(), expected_total);

        // Length mismatches: truncated data and extra trailing byte.
        let err = wav_verify_error(verify_wav_stereo_pcm16(
            &bytes[..bytes.len() - 1],
            expected_rate,
            frames,
        ));
        assert!(err.contains("byte length mismatch"));
        let mut extra = bytes.clone();
        extra.push(0);
        let err = wav_verify_error(verify_wav_stereo_pcm16(&extra, expected_rate, frames));
        assert!(err.contains("byte length mismatch"));

        // Combined RIFF/WAVE/fmt chunk magic check.
        for (offset, magic) in [(0usize, b"RIFX"), (8usize, b"AVI "), (12usize, b"data")] {
            let mut b = bytes.clone();
            b[offset..offset + 4].copy_from_slice(magic);
            let err = wav_verify_error(verify_wav_stereo_pcm16(&b, expected_rate, frames));
            assert_eq!(err, "WAV missing RIFF/WAVE/fmt header");
        }

        // RIFF chunk size mismatch.
        let mut b = bytes.clone();
        b[4..8].copy_from_slice(&0u32.to_le_bytes());
        let err = wav_verify_error(verify_wav_stereo_pcm16(&b, expected_rate, frames));
        assert_eq!(err, "WAV RIFF chunk size mismatch");

        // Each fmt field must be rejected independently while earlier fields stay valid.
        let fmt_cases: [(usize, usize, u32); 7] = [
            (16, 20, 18),
            (20, 22, 2),
            (22, 24, 1),
            (24, 28, 48_000),
            (28, 32, 0),
            (32, 34, 2),
            (34, 36, 8),
        ];
        for (start, end, value) in fmt_cases {
            let mut b = bytes.clone();
            let raw = value.to_le_bytes();
            b[start..end].copy_from_slice(&raw[..end - start]);
            let err = wav_verify_error(verify_wav_stereo_pcm16(&b, expected_rate, frames));
            assert_eq!(err, "WAV fmt chunk fields mismatch");
        }

        // Missing data chunk.
        let mut b = bytes.clone();
        b[36..40].copy_from_slice(b"fmt ");
        let err = wav_verify_error(verify_wav_stereo_pcm16(&b, expected_rate, frames));
        assert_eq!(err, "WAV missing data chunk");

        // Data chunk size mismatch while header length stays exact.
        let mut b = bytes.clone();
        b[40..44].copy_from_slice(&0u32.to_le_bytes());
        let err = wav_verify_error(verify_wav_stereo_pcm16(&b, expected_rate, frames));
        assert_eq!(err, "WAV data chunk size mismatch");
    }

    #[test]
    fn wav_verify_rms_and_peak_for_sine_and_dc_waveforms() {
        let frames = 300usize;
        let amp = 0.8f32;
        let mut sine = Vec::with_capacity(frames * 2);
        let mut expected_sum_sq = 0.0f64;
        let mut expected_peak = 0.0f32;
        for i in 0..frames {
            let phase = (i as f32) * 440.0 * std::f32::consts::TAU / (WAV_SAMPLE_RATE_HZ as f32);
            let left = phase.sin() * amp;
            let right = -phase.sin() * amp;
            for sample in [left, right] {
                expected_sum_sq += f64::from(sample) * f64::from(sample);
                let abs = sample.abs();
                if abs > expected_peak {
                    expected_peak = abs;
                }
            }
            sine.push(left);
            sine.push(right);
        }
        let expected_rms = (expected_sum_sq / ((frames * 2) as f64)).sqrt() as f32;

        let encoded = encode_wav_stereo_f32(WAV_SAMPLE_RATE_HZ, &sine);
        let Ok((bytes, stats)) = encoded else { return };
        assert_eq!(stats.sample_rate_hz, WAV_SAMPLE_RATE_HZ);
        assert_eq!(stats.frames, frames);
        assert_eq!(stats.bytes_written, WAV_HEADER_BYTES + frames * 4);
        assert_eq!(stats.non_finite_scrubbed, 0);
        assert!((stats.peak_abs - expected_peak).abs() < 1e-4);
        assert!((stats.rms - expected_rms).abs() < 1e-4);

        let verified = verify_wav_stereo_pcm16(&bytes, WAV_SAMPLE_RATE_HZ, frames);
        let Ok(decoded) = verified else { return };
        assert_eq!(decoded.frames, frames);
        assert_eq!(decoded.bytes_written, bytes.len());
        assert!((decoded.peak_abs - expected_peak).abs() < 1e-3);
        assert!((decoded.rms - expected_rms).abs() < 1e-3);

        // Multi-chunk DC stereo waveform (> 256 interleaved samples) exercises
        // chunked encoding and exact peak/RMS calculation on constant magnitude.
        let dc_frames = 130usize;
        let mut dc = Vec::with_capacity(dc_frames * 2);
        for _ in 0..dc_frames {
            dc.push(0.5f32);
            dc.push(-0.5f32);
        }
        let encoded_dc = encode_wav_stereo_f32(48_000, &dc);
        let Ok((dc_bytes, dc_stats)) = encoded_dc else {
            return;
        };
        assert_eq!(dc_stats.frames, dc_frames);
        assert_eq!(dc_stats.bytes_written, WAV_HEADER_BYTES + dc_frames * 4);
        assert!((dc_stats.peak_abs - 0.5).abs() < 1e-6);
        assert!((dc_stats.rms - 0.5).abs() < 1e-6);
        let verified_dc = verify_wav_stereo_pcm16(&dc_bytes, 48_000, dc_frames);
        let Ok(dc_decoded) = verified_dc else { return };
        assert!((dc_decoded.peak_abs - 0.5).abs() < 1e-3);
        assert!((dc_decoded.rms - 0.5).abs() < 1e-3);

        // All-zero stereo keeps peak/RMS at zero.
        let encoded_zero = encode_wav_stereo_f32(WAV_SAMPLE_RATE_HZ, &[0.0, 0.0, 0.0, 0.0]);
        let Ok((zero_bytes, zero_stats)) = encoded_zero else {
            return;
        };
        assert_eq!(zero_stats.peak_abs, 0.0);
        assert_eq!(zero_stats.rms, 0.0);
        let verified_zero = verify_wav_stereo_pcm16(&zero_bytes, WAV_SAMPLE_RATE_HZ, 2);
        let Ok(zero_decoded) = verified_zero else {
            return;
        };
        assert_eq!(zero_decoded.peak_abs, 0.0);
        assert_eq!(zero_decoded.rms, 0.0);
    }

    #[test]
    fn wav_encoder_and_writer_reject_invalid_inputs() {
        assert!(encode_wav_stereo_f32(0, &[0.0, 0.0]).is_err());
        assert!(encode_wav_stereo_f32(WAV_SAMPLE_RATE_HZ, &[]).is_err());
        assert!(encode_wav_stereo_f32(WAV_SAMPLE_RATE_HZ, &[0.0]).is_err());
        assert!(encode_wav_stereo_f32(WAV_SAMPLE_RATE_HZ, &[0.0, 0.0, 0.0]).is_err());
        assert!(encode_wav_stereo_f32(u32::MAX, &[0.0, 0.0]).is_err());
    }

    #[test]
    fn wav_writer_roundtrip_creates_parent_and_reports_io_errors() {
        let seq = std::sync::atomic::AtomicU64::new(0);
        let run_id = std::process::id();
        let dir = std::env::temp_dir().join(format!(
            "sp16_wav_writer_{run_id}_{}",
            seq.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        if std::fs::create_dir_all(&dir).is_err() {
            return;
        }

        let nested_dir = dir.join("nested/audio");
        let path = nested_dir.join("tone.wav");
        let samples = [0.25f32, -0.25, 0.5, -0.5, 0.75, -0.75];
        let stats = write_wav_stereo_f32(&path, WAV_SAMPLE_RATE_HZ, &samples);
        assert!(stats.is_ok());
        let Ok(written_stats) = stats else {
            let _ = std::fs::remove_dir_all(&dir);
            return;
        };
        assert_eq!(written_stats.frames, 3);
        assert_eq!(written_stats.bytes_written, WAV_HEADER_BYTES + 12);
        let raw = std::fs::read(&path);
        let Ok(on_disk) = raw else {
            let _ = std::fs::remove_dir_all(&dir);
            return;
        };
        assert_eq!(&on_disk[0..4], b"RIFF");
        let verified = verify_wav_stereo_pcm16(&on_disk, WAV_SAMPLE_RATE_HZ, 3);
        let Ok(verified_stats) = verified else {
            let _ = std::fs::remove_dir_all(&dir);
            return;
        };
        assert!((verified_stats.peak_abs - 0.75).abs() < 1e-3);
        assert!((verified_stats.rms - written_stats.rms).abs() < 1e-3);

        // Invalid encode inputs propagate out of the writer before touching disk.
        assert!(write_wav_stereo_f32(&dir.join("bad.wav"), 0, &[0.0, 0.0]).is_err());

        // Parent path is an existing file => create_dir_all failure branch.
        let blocker = dir.join("blocker");
        if std::fs::write(&blocker, b"x").is_err() {
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        assert!(
            write_wav_stereo_f32(&blocker.join("out.wav"), WAV_SAMPLE_RATE_HZ, &[0.0, 0.0])
                .is_err()
        );

        // Target path is an existing directory => fs::write failure branch.
        let dir_target = dir.join("existing_dir");
        if std::fs::create_dir_all(&dir_target).is_err() {
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        assert!(write_wav_stereo_f32(&dir_target, WAV_SAMPLE_RATE_HZ, &[0.0, 0.0]).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
