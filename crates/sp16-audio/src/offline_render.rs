//! Real deterministic offline bounce & stems engine (Phase B Wave B3 `T4.5`).
//!
//! Runs `AudioEngine::process_block()` on the calling (off-RT) thread and writes
//! atomic RIFF/WAVE files. Sequencer mute/solo/transport state, `sample_clock`, and
//! `blocks_processed` are snapshotted and restored around the bounce. Voices, FX state,
//! and FX/delay tails are reset at the start of every pass so offline bounce output is
//! deterministic (this intentionally clears live voice/FX tails).

use std::fs::{self, File};
use std::path::{Path, PathBuf};

use sp16_core::{RackId, TrackId};
use sp16_dsp::SAMPLE_RATE_HZ;
use sp16_seq::SequencerGrid;

use crate::engine::AudioEngine;
use crate::sample_io::{WavBitDepth as SampleWavBitDepth, WavFileWriter};

pub const BLOCK_FRAMES: usize = 64;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum WavBitDepth {
    Pcm16Tpdf,
    Pcm24,
    Float32,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum OfflineRenderMode {
    MasterMix,
    PerRackStems(u16),
    PerTrackStems { rack: u8, track_mask: u16 },
}

#[derive(Copy, Clone, Debug, PartialEq)]
pub enum RenderTailMode {
    Cut,
    Wrap,
    Leave {
        max_tail_seconds: f32,
        silence_threshold_db: f32,
    },
}

#[derive(Clone, Debug)]
pub struct OfflineRenderConfig {
    pub mode: OfflineRenderMode,
    pub bit_depth: WavBitDepth,
    pub tail_mode: RenderTailMode,
    pub normalize: bool,
    pub bars: u32,
    pub sample_rate: u32,
    pub output_dir: PathBuf,
    pub base_name: String,
}

impl Default for OfflineRenderConfig {
    fn default() -> Self {
        Self {
            mode: OfflineRenderMode::MasterMix,
            bit_depth: WavBitDepth::Pcm24,
            tail_mode: RenderTailMode::Cut,
            normalize: false,
            bars: 4,
            sample_rate: 44_100,
            output_dir: PathBuf::from("."),
            base_name: "Mixdown".to_owned(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct OfflineRenderReport {
    pub output_paths: Vec<PathBuf>,
    pub files: Vec<PathBuf>,
    pub frames_rendered: usize,
    pub total_frames: usize,
    pub peak_dbfs: f32,
    pub master_peak: f32,
    pub master_peak_dbfs: f32,
}

pub fn render_offline<F>(
    engine: &mut AudioEngine,
    config: &OfflineRenderConfig,
    mut progress_cb: F,
) -> Result<OfflineRenderReport, String>
where
    F: FnMut(f32),
{
    let target_sample_rate = if config.sample_rate == 0 {
        SAMPLE_RATE_HZ
    } else {
        config.sample_rate
    };
    if !(4_000..=384_000).contains(&target_sample_rate) {
        return Err(format!(
            "invalid OfflineRenderConfig.sample_rate {target_sample_rate} (valid 4000..=384000 or 0)"
        ));
    }
    // The engine always runs at its fixed 44.1 kHz DSP rate; non-44.1 requests are rendered
    // at 44.1 kHz and cleanly resampled before writing so duration/pitch remain accurate.
    let sample_rate = SAMPLE_RATE_HZ;
    let bars = config.bars.max(1);
    let frames_per_bar = frames_per_bar(engine, sample_rate);
    let base_frames = (bars as usize).saturating_mul(frames_per_bar).max(1);
    let target_base_frames = if target_sample_rate == sample_rate {
        base_frames
    } else {
        (((base_frames as f64) * f64::from(target_sample_rate) / f64::from(sample_rate)).round()
            as usize)
            .max(1)
    };

    let sample_depth = match config.bit_depth {
        WavBitDepth::Pcm16Tpdf => SampleWavBitDepth::Pcm16,
        WavBitDepth::Pcm24 => SampleWavBitDepth::Pcm24,
        WavBitDepth::Float32 => SampleWavBitDepth::Float32,
    };

    let saved_seq: SequencerGrid = engine.seq.clone();
    let saved_rack_muted = engine.seq.rack_muted_mask;
    let saved_rack_solo = engine.seq.rack_solo_mask;
    let saved_sample_clock = engine.sample_clock();
    let saved_blocks_processed = engine.blocks_processed();
    let mut saved_track_muted = [[false; 16]; 16];
    let mut saved_track_solo = [[false; 16]; 16];
    for r in 0u8..16 {
        let rack = RackId::clamped(r);
        for t in 0u8..16 {
            let track = TrackId::clamped(t);
            let st = engine.seq.track(rack, track);
            saved_track_muted[usize::from(r)][usize::from(t)] = st.muted;
            saved_track_solo[usize::from(r)][usize::from(t)] = st.solo;
        }
    }

    let render_result = (|| -> Result<(Vec<PathBuf>, f32, usize), String> {
        fs::create_dir_all(&config.output_dir).map_err(|e| format!("{e:?}"))?;

        let mut outputs: Vec<PathBuf> = Vec::new();
        let mut global_peak: f32 = 0.0;
        let mut frames_rendered_last: usize = target_base_frames;

        let reset_seq = |engine: &mut AudioEngine, saved: &SequencerGrid| {
            engine.seq = saved.clone();
            engine.seq.reset_transport();
            engine.seq.playing = true;
            engine.seq.global_tick = 0;
            engine.reset_offline_render_state();
        };

        match config.mode {
            OfflineRenderMode::MasterMix => {
                reset_seq(engine, &saved_seq);
                let path = config
                    .output_dir
                    .join(format!("{}-master.wav", config.base_name));
                let (frames, peak) = render_one_pass(
                    engine,
                    &path,
                    config,
                    sample_rate,
                    target_sample_rate,
                    base_frames,
                    sample_depth,
                    &mut progress_cb,
                )?;
                outputs.push(path);
                global_peak = global_peak.max(peak);
                frames_rendered_last = frames;
            }
            OfflineRenderMode::PerRackStems(mask) => {
                let mut any = false;
                for r in 0u8..16 {
                    if (mask & (1u16 << r)) == 0 {
                        continue;
                    }
                    any = true;
                    reset_seq(engine, &saved_seq);
                    engine.seq.rack_solo_mask = 0;
                    for rr in 0u8..16 {
                        let muted = rr != r;
                        engine.seq.set_rack_muted(RackId::clamped(rr), muted);
                    }
                    let path = config.output_dir.join(format!(
                        "{}-rack-{:02}.wav",
                        config.base_name,
                        r + 1
                    ));
                    let (frames, peak) = render_one_pass(
                        engine,
                        &path,
                        config,
                        sample_rate,
                        target_sample_rate,
                        base_frames,
                        sample_depth,
                        &mut progress_cb,
                    )?;
                    outputs.push(path);
                    global_peak = global_peak.max(peak);
                    frames_rendered_last = frames;
                }
                if !any {
                    reset_seq(engine, &saved_seq);
                    let path = config
                        .output_dir
                        .join(format!("{}-master.wav", config.base_name));
                    let (frames, peak) = render_one_pass(
                        engine,
                        &path,
                        config,
                        sample_rate,
                        target_sample_rate,
                        base_frames,
                        sample_depth,
                        &mut progress_cb,
                    )?;
                    outputs.push(path);
                    global_peak = global_peak.max(peak);
                    frames_rendered_last = frames;
                }
            }
            OfflineRenderMode::PerTrackStems { rack, track_mask } => {
                let r = rack.min(15);
                let mut any = false;
                for t in 0u8..16 {
                    if (track_mask & (1u16 << t)) == 0 {
                        continue;
                    }
                    any = true;
                    reset_seq(engine, &saved_seq);
                    engine.seq.rack_solo_mask = 0;
                    for rr in 0u8..16 {
                        engine.seq.set_rack_muted(RackId::clamped(rr), rr != r);
                    }
                    for tt in 0u8..16 {
                        let selected = tt == t;
                        engine.seq.set_track_muted(
                            RackId::clamped(r),
                            TrackId::clamped(tt),
                            !selected,
                        );
                        engine.seq.set_track_solo(
                            RackId::clamped(r),
                            TrackId::clamped(tt),
                            selected,
                        );
                    }
                    let path = config.output_dir.join(format!(
                        "{}-rack-{:02}-track-{:02}.wav",
                        config.base_name,
                        r + 1,
                        t + 1
                    ));
                    let (frames, peak) = render_one_pass(
                        engine,
                        &path,
                        config,
                        sample_rate,
                        target_sample_rate,
                        base_frames,
                        sample_depth,
                        &mut progress_cb,
                    )?;
                    outputs.push(path);
                    global_peak = global_peak.max(peak);
                    frames_rendered_last = frames;
                }
                if !any {
                    reset_seq(engine, &saved_seq);
                    let path = config
                        .output_dir
                        .join(format!("{}-master.wav", config.base_name));
                    let (frames, peak) = render_one_pass(
                        engine,
                        &path,
                        config,
                        sample_rate,
                        target_sample_rate,
                        base_frames,
                        sample_depth,
                        &mut progress_cb,
                    )?;
                    outputs.push(path);
                    global_peak = global_peak.max(peak);
                    frames_rendered_last = frames;
                }
            }
        }

        Ok((outputs, global_peak, frames_rendered_last))
    })();

    // Always restore the live sequencer mute/solo/transport state, including on early Err.
    engine.seq = saved_seq;
    engine.seq.rack_muted_mask = saved_rack_muted;
    engine.seq.rack_solo_mask = saved_rack_solo;
    for r in 0u8..16 {
        let rack = RackId::clamped(r);
        for t in 0u8..16 {
            let track = TrackId::clamped(t);
            let st = engine.seq.track_mut(rack, track);
            st.muted = saved_track_muted[usize::from(r)][usize::from(t)];
            st.solo = saved_track_solo[usize::from(r)][usize::from(t)];
        }
    }
    engine.restore_offline_render_clocks(saved_sample_clock, saved_blocks_processed);

    let (outputs, global_peak, frames_rendered_last) = render_result?;

    let peak_dbfs = if global_peak > 1e-12 {
        20.0 * global_peak.log10()
    } else {
        -100.0
    };

    Ok(OfflineRenderReport {
        output_paths: outputs.clone(),
        files: outputs,
        frames_rendered: frames_rendered_last,
        total_frames: target_base_frames,
        peak_dbfs,
        master_peak: global_peak,
        master_peak_dbfs: peak_dbfs,
    })
}

fn frames_per_bar(engine: &AudioEngine, sample_rate: u32) -> usize {
    let bpm = (engine.seq.bpm_x100 as f64) / 100.0;
    let bpm = if bpm <= 0.0 { 120.0 } else { bpm };
    let bar_ticks = engine.seq.bar_length_ticks as f64;
    let ppq = 960.0f64;
    let secs = bar_ticks * 60.0 / (bpm * ppq);
    let frames = (secs * sample_rate as f64).round();
    if frames < 1.0 {
        1
    } else {
        frames as usize
    }
}

fn resample_stereo_linear(
    left: &[f32],
    right: &[f32],
    src_rate: u32,
    dst_rate: u32,
) -> (Vec<f32>, Vec<f32>) {
    if src_rate == dst_rate || left.is_empty() {
        return (left.to_vec(), right.to_vec());
    }
    let ratio = f64::from(src_rate) / f64::from(dst_rate);
    let out_len =
        (((left.len() as f64) * f64::from(dst_rate) / f64::from(src_rate)).round() as usize).max(1);
    let mut out_l = vec![0.0f32; out_len];
    let mut out_r = vec![0.0f32; out_len];
    for i in 0..out_len {
        let pos = (i as f64) * ratio;
        let i0 = (pos.floor() as usize).min(left.len() - 1);
        let i1 = (i0 + 1).min(left.len() - 1);
        let frac = (pos - (i0 as f64)) as f32;
        out_l[i] = left[i0] + (left[i1] - left[i0]) * frac;
        out_r[i] = right[i0] + (right[i1] - right[i0]) * frac;
    }
    (out_l, out_r)
}

#[allow(clippy::too_many_arguments)]
fn render_one_pass<F>(
    engine: &mut AudioEngine,
    output_path: &Path,
    config: &OfflineRenderConfig,
    sample_rate: u32,
    target_sample_rate: u32,
    base_frames: usize,
    sample_depth: SampleWavBitDepth,
    progress_cb: &mut F,
) -> Result<(usize, f32), String>
where
    F: FnMut(f32),
{
    let tmp_path = output_path.with_extension("wav.tmp");
    let _ = fs::remove_file(&tmp_path);

    // Render base frames, preserving any surplus frames from a partial final 64-frame block
    // so the Wrap/Leave tail starts at frame `base_frames` with exact phase continuity.
    let mut base_l = vec![0.0f32; base_frames];
    let mut base_r = vec![0.0f32; base_frames];
    let mut carry_l = [0.0f32; BLOCK_FRAMES];
    let mut carry_r = [0.0f32; BLOCK_FRAMES];
    let mut carry_len = 0usize;
    let mut pos = 0usize;
    while pos < base_frames {
        let take = (base_frames - pos).min(BLOCK_FRAMES);
        let out = engine.process_block_with_elapsed_us(0.0);
        base_l[pos..pos + take].copy_from_slice(&out.main_l[..take]);
        base_r[pos..pos + take].copy_from_slice(&out.main_r[..take]);
        if take < BLOCK_FRAMES {
            let rem = BLOCK_FRAMES - take;
            carry_l[..rem].copy_from_slice(&out.main_l[take..BLOCK_FRAMES]);
            carry_r[..rem].copy_from_slice(&out.main_r[take..BLOCK_FRAMES]);
            carry_len = rem;
        }
        pos += take;
    }

    let mut final_l: Vec<f32>;
    let mut final_r: Vec<f32>;

    match config.tail_mode {
        RenderTailMode::Cut => {
            final_l = base_l;
            final_r = base_r;
        }
        RenderTailMode::Wrap => {
            engine.seq.playing = false;
            let tail_frames = ((4.0 * sample_rate as f32).round() as usize).max(BLOCK_FRAMES);
            let mut tail_l = vec![0.0f32; tail_frames];
            let mut tail_r = vec![0.0f32; tail_frames];
            let carry_take = carry_len.min(tail_frames);
            tail_l[..carry_take].copy_from_slice(&carry_l[..carry_take]);
            tail_r[..carry_take].copy_from_slice(&carry_r[..carry_take]);
            let mut tpos = carry_take;
            while tpos < tail_frames {
                let take = (tail_frames - tpos).min(BLOCK_FRAMES);
                let out = engine.process_block_with_elapsed_us(0.0);
                tail_l[tpos..tpos + take].copy_from_slice(&out.main_l[..take]);
                tail_r[tpos..tpos + take].copy_from_slice(&out.main_r[..take]);
                tpos += take;
            }
            for i in 0..tail_frames {
                let idx = i % base_frames;
                base_l[idx] += tail_l[i];
                base_r[idx] += tail_r[i];
            }
            final_l = base_l;
            final_r = base_r;
        }
        RenderTailMode::Leave {
            max_tail_seconds,
            silence_threshold_db,
        } => {
            engine.seq.playing = false;
            let max_tail_frames = (max_tail_seconds.max(0.0) * sample_rate as f32).round() as usize;
            let threshold_lin = 10.0f32.powf(silence_threshold_db / 20.0);
            let carry_take = carry_len.min(max_tail_frames);
            let mut tail_l: Vec<f32> = carry_l[..carry_take].to_vec();
            let mut tail_r: Vec<f32> = carry_r[..carry_take].to_vec();
            let mut consecutive = 0usize;
            let mut rendered_tail = carry_take;
            while rendered_tail < max_tail_frames {
                let take = (max_tail_frames - rendered_tail).min(BLOCK_FRAMES);
                if take == 0 {
                    break;
                }
                let out = engine.process_block_with_elapsed_us(0.0);
                let mut block_peak = 0.0f32;
                for i in 0..take {
                    tail_l.push(out.main_l[i]);
                    tail_r.push(out.main_r[i]);
                    let p = out.main_l[i].abs().max(out.main_r[i].abs());
                    if p > block_peak {
                        block_peak = p;
                    }
                }
                rendered_tail += take;
                if block_peak <= threshold_lin {
                    consecutive += 1;
                } else {
                    consecutive = 0;
                }
                if consecutive >= 4 {
                    break;
                }
            }
            final_l = base_l;
            final_r = base_r;
            final_l.extend(tail_l);
            final_r.extend(tail_r);
        }
    }

    if target_sample_rate != sample_rate {
        let (rl, rr) = resample_stereo_linear(&final_l, &final_r, sample_rate, target_sample_rate);
        final_l = rl;
        final_r = rr;
    }

    let mut peak = 0.0f32;
    for i in 0..final_l.len() {
        let p = final_l[i].abs().max(final_r[i].abs());
        if p > peak {
            peak = p;
        }
    }

    if config.normalize && peak > 1e-6 {
        let target = 10.0f32.powf(-0.3 / 20.0);
        let gain = target / peak;
        for i in 0..final_l.len() {
            final_l[i] *= gain;
            final_r[i] *= gain;
        }
        peak = target;
    }

    let tpdf = matches!(config.bit_depth, WavBitDepth::Pcm16Tpdf);

    let mut writer = WavFileWriter::create(&tmp_path, target_sample_rate, sample_depth)
        .map_err(|e| format!("{e:?}"))?;

    let total = final_l.len();
    let mut posw = 0usize;
    let mut dither_state: u32 = 0x1234_5678;
    while posw < total {
        let take = (total - posw).min(BLOCK_FRAMES);
        if tpdf {
            let mut dl = vec![0.0f32; take];
            let mut dr = vec![0.0f32; take];
            for i in 0..take {
                dl[i] = (final_l[posw + i] + tpdf_dither(&mut dither_state)).clamp(-1.0, 1.0);
                dr[i] = (final_r[posw + i] + tpdf_dither(&mut dither_state)).clamp(-1.0, 1.0);
            }
            writer
                .write_stereo_block(&dl, &dr)
                .map_err(|e| format!("{e:?}"))?;
        } else {
            writer
                .write_stereo_block(&final_l[posw..posw + take], &final_r[posw..posw + take])
                .map_err(|e| format!("{e:?}"))?;
        }
        posw += take;
        if total > 0 {
            progress_cb(posw as f32 / total as f32);
        }
    }

    writer.finalize().map_err(|e| format!("{e:?}"))?;
    fs::rename(&tmp_path, output_path).map_err(|e| format!("{e:?}"))?;
    if let Ok(dh) = File::open(&config.output_dir) {
        let _ = dh.sync_all();
    }

    Ok((total, peak))
}

fn tpdf_dither(state: &mut u32) -> f32 {
    *state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
    let a = (*state >> 8) as f32 / 16_777_216.0;
    *state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
    let b = (*state >> 8) as f32 / 16_777_216.0;
    (a - b) / 32768.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::RtCommand;
    use crate::engine::AudioEngine;
    use sp16_core::{RackId, TrackId};
    use std::env;
    use std::fs;

    fn make_engine() -> AudioEngine {
        let mut engine = AudioEngine::new();
        let r0 = RackId::from_const(0);
        let t0 = TrackId::from_const(0);
        let tone: Vec<f32> = (0..4410).map(|i| (i as f32 * 0.1).sin() * 0.5).collect();
        let _ = engine.load_track_sample_mono(r0, t0, &tone);
        let _ = engine.push_command(RtCommand::TriggerTrack {
            rack: r0,
            track: t0,
            velocity: 120,
            pitch_semitones: 0,
            sample_offset: 0,
        });
        engine
    }

    fn temp_dir(label: &str) -> PathBuf {
        let d = env::temp_dir().join(format!("sp16_offline_{label}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).ok();
        d
    }

    fn wav_frames(bytes: &[u8]) -> usize {
        if bytes.len() < 44 {
            return 0;
        }
        let data_bytes = u32::from_le_bytes([bytes[40], bytes[41], bytes[42], bytes[43]]) as usize;
        // determine bytes per frame from fmt bits per sample
        let bps = u16::from_le_bytes([bytes[34], bytes[35]]) as usize;
        let channels = u16::from_le_bytes([bytes[22], bytes[23]]) as usize;
        let bytes_per_frame = (bps / 8).max(1) * channels.max(1);
        data_bytes / bytes_per_frame
    }

    fn wav_peak_f32(bytes: &[u8], depth: WavBitDepth) -> f32 {
        // crude: only Float32 supported for peak check; for pcm use i16/i24 scaling
        if bytes.len() < 44 {
            return 0.0;
        }
        let data_bytes = u32::from_le_bytes([bytes[40], bytes[41], bytes[42], bytes[43]]) as usize;
        let start = 44usize;
        let end = (start + data_bytes).min(bytes.len());
        let mut peak = 0.0f32;
        match depth {
            WavBitDepth::Float32 => {
                let mut i = start;
                while i + 4 <= end {
                    let v =
                        f32::from_le_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]);
                    if v.abs() > peak {
                        peak = v.abs();
                    }
                    i += 4;
                }
            }
            WavBitDepth::Pcm16Tpdf => {
                let mut i = start;
                while i + 2 <= end {
                    let v = i16::from_le_bytes([bytes[i], bytes[i + 1]]) as f32 / 32767.0;
                    if v.abs() > peak {
                        peak = v.abs();
                    }
                    i += 2;
                }
            }
            WavBitDepth::Pcm24 => {
                let mut i = start;
                while i + 3 <= end {
                    let mut b = [0u8; 4];
                    b[0] = bytes[i];
                    b[1] = bytes[i + 1];
                    b[2] = bytes[i + 2];
                    let v = i32::from_le_bytes(b) as f32 / 8388607.0;
                    if v.abs() > peak {
                        peak = v.abs();
                    }
                    i += 3;
                }
            }
        }
        peak
    }

    #[test]
    fn offline_render_all_bit_depths() -> Result<(), String> {
        for depth in [
            WavBitDepth::Pcm16Tpdf,
            WavBitDepth::Pcm24,
            WavBitDepth::Float32,
        ] {
            let dir = temp_dir("depths");
            let mut engine = make_engine();
            let cfg = OfflineRenderConfig {
                mode: OfflineRenderMode::MasterMix,
                bit_depth: depth,
                tail_mode: RenderTailMode::Cut,
                normalize: false,
                bars: 1,
                sample_rate: 44100,
                output_dir: dir.clone(),
                base_name: "mix".to_owned(),
            };
            let report = render_offline(&mut engine, &cfg, |_| {})?;
            assert!(!report.files.is_empty());
            let wav_path = &report.files[0];
            let bytes = fs::read(wav_path).map_err(|e| e.to_string())?;
            assert_eq!(&bytes[0..4], b"RIFF");
            assert_eq!(&bytes[8..12], b"WAVE");
            assert!(wav_frames(&bytes) > 0);
            assert!(report.master_peak > 0.0);
            let _ = fs::remove_dir_all(&dir);
        }
        Ok(())
    }

    #[test]
    fn offline_render_normalize_peak_ceiling() -> Result<(), String> {
        let dir = temp_dir("norm");
        let mut engine = make_engine();
        let cfg = OfflineRenderConfig {
            mode: OfflineRenderMode::MasterMix,
            bit_depth: WavBitDepth::Float32,
            tail_mode: RenderTailMode::Cut,
            normalize: true,
            bars: 1,
            sample_rate: 44100,
            output_dir: dir.clone(),
            base_name: "norm".to_owned(),
        };
        let report = render_offline(&mut engine, &cfg, |_| {})?;
        let bytes = fs::read(&report.files[0]).map_err(|e| e.to_string())?;
        let peak = wav_peak_f32(&bytes, WavBitDepth::Float32);
        let target = 10.0f32.powf(-0.3 / 20.0);
        assert!(peak <= target + 1e-4, "peak {} > {}", peak, target);
        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn offline_render_tail_lengths() -> Result<(), String> {
        // Cut
        let dir_cut = temp_dir("cut");
        let mut engine = make_engine();
        let cfg_cut = OfflineRenderConfig {
            mode: OfflineRenderMode::MasterMix,
            bit_depth: WavBitDepth::Float32,
            tail_mode: RenderTailMode::Cut,
            normalize: false,
            bars: 1,
            sample_rate: 44100,
            output_dir: dir_cut.clone(),
            base_name: "cut".to_owned(),
        };
        let rep_cut = render_offline(&mut engine, &cfg_cut, |_| {})?;
        let bytes_cut = fs::read(&rep_cut.files[0]).map_err(|e| e.to_string())?;
        let base_frames_cut = wav_frames(&bytes_cut);

        // Wrap same length
        let dir_wrap = temp_dir("wrap");
        let mut engine = make_engine();
        let cfg_wrap = OfflineRenderConfig {
            mode: OfflineRenderMode::MasterMix,
            bit_depth: WavBitDepth::Float32,
            tail_mode: RenderTailMode::Wrap,
            normalize: false,
            bars: 1,
            sample_rate: 44100,
            output_dir: dir_wrap.clone(),
            base_name: "wrap".to_owned(),
        };
        let rep_wrap = render_offline(&mut engine, &cfg_wrap, |_| {})?;
        let bytes_wrap = fs::read(&rep_wrap.files[0]).map_err(|e| e.to_string())?;
        let frames_wrap = wav_frames(&bytes_wrap);
        assert_eq!(frames_wrap, base_frames_cut);

        // Leave longer or equal
        let dir_leave = temp_dir("leave");
        let mut engine = make_engine();
        let cfg_leave = OfflineRenderConfig {
            mode: OfflineRenderMode::MasterMix,
            bit_depth: WavBitDepth::Float32,
            tail_mode: RenderTailMode::Leave {
                max_tail_seconds: 0.5,
                silence_threshold_db: -120.0,
            },
            normalize: false,
            bars: 1,
            sample_rate: 44100,
            output_dir: dir_leave.clone(),
            base_name: "leave".to_owned(),
        };
        let rep_leave = render_offline(&mut engine, &cfg_leave, |_| {})?;
        let bytes_leave = fs::read(&rep_leave.files[0]).map_err(|e| e.to_string())?;
        let frames_leave = wav_frames(&bytes_leave);
        assert!(frames_leave >= base_frames_cut);

        let _ = fs::remove_dir_all(&dir_cut);
        let _ = fs::remove_dir_all(&dir_wrap);
        let _ = fs::remove_dir_all(&dir_leave);
        Ok(())
    }

    #[test]
    fn offline_render_per_rack_stems_files() -> Result<(), String> {
        let dir = temp_dir("stems");
        let mut engine = make_engine();
        let cfg = OfflineRenderConfig {
            mode: OfflineRenderMode::PerRackStems(0b0000_0000_0000_0011),
            bit_depth: WavBitDepth::Pcm16Tpdf,
            tail_mode: RenderTailMode::Cut,
            normalize: false,
            bars: 1,
            sample_rate: 44100,
            output_dir: dir.clone(),
            base_name: "stems".to_owned(),
        };
        let report = render_offline(&mut engine, &cfg, |_| {})?;
        assert_eq!(report.files.len(), 2);
        for f in &report.files {
            assert!(f.exists());
        }
        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }
}

#[cfg(test)]
mod convergence_c19_offline_tests {
    use super::*;
    use crate::commands::RtCommand;
    use crate::engine::AudioEngine;
    use sp16_core::{RackId, TrackId};
    use sp16_dsp::{AhdsrParams, PlaybackMode, SvfMode};
    use std::env;
    use std::fs;

    fn temp_dir(label: &str) -> PathBuf {
        let d = env::temp_dir().join(format!("sp16_offline_c19_{label}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let _ = fs::create_dir_all(&d);
        d
    }

    #[test]
    fn offline_render_leave_tail_phase_continuity_88200_mod_64() -> Result<(), String> {
        let dir = temp_dir("phase");
        let mut engine = AudioEngine::new();
        let r0 = RackId::from_const(0);
        let t0 = TrackId::from_const(0);
        // `loop_start = 1000` (>= the sampler's 64-frame seam crossfade) with a
        // 32-frame marker plateau at the loop head. A marker at sample 0 with
        // `loop_start = 0` would be skipped by the seam wrap (effective period
        // 936, not 1000) and a single-sample impulse would be smeared by the
        // 20 kHz low-pass into the seam equal-power hump, so neither would
        // measure the marker position. With `loop_start >= 64` the loop period
        // is exactly 1000 frames and the plateau crosses 0.5 within a few
        // samples of its first frame.
        let mut loop_sample = vec![0.05f32; 2000];
        for s in &mut loop_sample[1000..1032] {
            *s = 0.95;
        }
        let _ = engine
            .load_track_sample_mono(r0, t0, &loop_sample)
            .map_err(|e| format!("{e:?}"))?;
        {
            let cfg = engine.track_config_mut(r0, t0);
            cfg.slice_region = crate::voice::SliceRegion::new(0, 2000, 1000);
            cfg.playback_mode = PlaybackMode::Loop;
            cfg.env_params = AhdsrParams::new(0, 0, 0, 1.0, 44_100);
            cfg.filter_mode = SvfMode::LowPass;
            cfg.filter_cutoff_hz = 20_000.0;
            cfg.filter_resonance = 0.0;
            cfg.gain = 1.0;
            cfg.pan = 0.0;
        }
        let _ = engine.push_command(RtCommand::TriggerTrack {
            rack: r0,
            track: t0,
            velocity: 127,
            pitch_semitones: 0,
            sample_offset: 0,
        });
        let cfg = OfflineRenderConfig {
            mode: OfflineRenderMode::MasterMix,
            bit_depth: WavBitDepth::Float32,
            tail_mode: RenderTailMode::Leave {
                max_tail_seconds: 0.05,
                silence_threshold_db: -120.0,
            },
            normalize: false,
            bars: 1,
            sample_rate: 44_100,
            output_dir: dir.clone(),
            base_name: "phase".to_owned(),
        };
        let report = render_offline(&mut engine, &cfg, |_| {})?;
        assert_eq!(report.total_frames, 88_200);
        assert_eq!(report.total_frames % BLOCK_FRAMES, 8);
        let bytes = fs::read(&report.files[0]).map_err(|e| e.to_string())?;
        let data_bytes = u32::from_le_bytes([bytes[40], bytes[41], bytes[42], bytes[43]]) as usize;
        let total_samples = data_bytes / 8;
        let tail_len = total_samples.saturating_sub(report.total_frames);
        assert!(tail_len >= 801, "tail too short: {tail_len}");
        let sample_at = |idx: usize| -> f32 {
            let off = 44 + idx * 8;
            f32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]])
        };
        // Marker plateau recurs every 1000 frames (first at absolute 1000, then
        // ... 88000, 89000). 89000 is tail index 800. Dropping the 56 surplus
        // frames of the final partial 64-frame base block would shift it to
        // 744, so this distinguishes exact remainder carry from block discard.
        // Detect the first 0.5 crossing (low-pass rise is a few samples);
        // the 0.05 baseline and seam humps (~0.07) never cross it.
        let mut marker_idx = tail_len;
        for t in 0..tail_len {
            if sample_at(report.total_frames + t).abs() > 0.5 {
                marker_idx = t;
                break;
            }
        }
        assert!(
            marker_idx.abs_diff(800) <= 12,
            "marker at tail index {marker_idx}, expected 800 (rem=56 phase continuity)"
        );
        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn offline_render_restores_live_sample_clock_and_blocks_processed() -> Result<(), String> {
        let dir = temp_dir("clocks");
        let mut engine = AudioEngine::new();
        for _ in 0..3 {
            let _ = engine.process_block();
        }
        let clock_before = engine.sample_clock();
        let blocks_before = engine.blocks_processed();
        assert!(blocks_before >= 3);
        let cfg = OfflineRenderConfig {
            mode: OfflineRenderMode::MasterMix,
            bit_depth: WavBitDepth::Pcm24,
            tail_mode: RenderTailMode::Cut,
            normalize: false,
            bars: 1,
            sample_rate: 44_100,
            output_dir: dir.clone(),
            base_name: "clocks".to_owned(),
        };
        let _report = render_offline(&mut engine, &cfg, |_| {})?;
        assert_eq!(engine.sample_clock(), clock_before);
        assert_eq!(engine.blocks_processed(), blocks_before);
        let _ = fs::remove_dir_all(&dir);
        Ok(())
    }
}
