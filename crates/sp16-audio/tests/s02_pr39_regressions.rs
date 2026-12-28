//! PR #39 (S-02 Part 1) regression tests across `crates/sp16-audio`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use sp16_audio::{
    decode_wav_bytes, pack_voice_tag, render_offline, unpack_voice_tag, AudioEngine,
    DiskStreamSource, DiskStreamer, ForkJoinPool, MidiOutEvent, OfflineRenderConfig,
    OfflineRenderMode, OfflineWavBitDepth, RenderTailMode, RtCommand, SampleIoError,
};
use sp16_core::{PatternId, RackId, StepIdx, TrackId};
use sp16_dsp::SAMPLE_RATE_HZ;
use sp16_seq::{PatternData, StepEvent};

trait TestUnwrap<T> {
    fn test(self, ctx: &str) -> Result<T, String>;
}

impl<T, E: std::fmt::Debug> TestUnwrap<T> for Result<T, E> {
    fn test(self, ctx: &str) -> Result<T, String> {
        match self {
            Ok(v) => Ok(v),
            Err(e) => Err(format!("expected Ok: {ctx}: {e:?}")),
        }
    }
}

fn wait_until(timeout: Duration, mut f: impl FnMut() -> bool) -> bool {
    let t0 = Instant::now();
    while t0.elapsed() < timeout {
        if f() {
            return true;
        }
        std::thread::yield_now();
    }
    f()
}

fn temp_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "sp16_pr39_{tag}_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    ));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).ok();
    d
}

fn write_wav_16_mono(path: &Path, sample_rate: u32, samples: &[f32]) {
    let data_len = samples.len() * 2;
    let mut out = Vec::with_capacity(44 + data_len);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&((36 + data_len) as u32).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(data_len as u32).to_le_bytes());
    for &s in samples {
        let v = (s * 32767.0).clamp(-32768.0, 32767.0) as i16;
        out.extend_from_slice(&v.to_le_bytes());
    }
    fs::write(path, out).ok();
}

#[test]
fn s02_01_forkjoin_skips_inflight_worker_rack_without_double_execution() {
    struct GateTask {
        counts: [AtomicU32; 16],
        in_rack2: AtomicBool,
        overlap: AtomicBool,
        release: AtomicBool,
    }
    impl sp16_audio::ForkJoinTask for GateTask {
        fn execute_rack(&self, rack_index: u8, on_worker: bool) {
            if on_worker && rack_index == 2 {
                if self.in_rack2.swap(true, Ordering::AcqRel) {
                    self.overlap.store(true, Ordering::Release);
                }
                while !self.release.load(Ordering::Acquire) {
                    std::thread::yield_now();
                }
                self.counts[usize::from(rack_index)].fetch_add(1, Ordering::AcqRel);
                self.in_rack2.store(false, Ordering::Release);
            } else {
                if rack_index == 2 && self.in_rack2.load(Ordering::Acquire) {
                    self.overlap.store(true, Ordering::Release);
                }
                self.counts[usize::from(rack_index)].fetch_add(1, Ordering::AcqRel);
            }
        }
    }

    let task = Arc::new(GateTask {
        counts: core::array::from_fn(|_| AtomicU32::new(0)),
        in_rack2: AtomicBool::new(false),
        overlap: AtomicBool::new(false),
        release: AtomicBool::new(false),
    });
    let pool = ForkJoinPool::new(Arc::clone(&task));
    pool.set_fallback_timeout_us(20_000);
    pool.set_worker_stall_timeout_us(100);

    let first = pool.dispatch_racks(&[0, 1, 2, 3]);
    assert_eq!(first.active_racks, 4);
    let second = pool.dispatch_racks(&[0, 1, 2, 3]);
    assert_eq!(second.active_racks, 4);

    task.release.store(true, Ordering::Release);
    let t0 = Instant::now();
    while pool.is_worker_busy() && t0.elapsed() < Duration::from_secs(2) {
        std::thread::yield_now();
    }
    assert!(
        !task.overlap.load(Ordering::Acquire),
        "rack 2 ran concurrently"
    );
    assert_eq!(task.counts[2].load(Ordering::Acquire), 1);
    drop(pool);
}

#[test]
fn s02_02_chunked_wav_resampler_preserves_phase_and_total_output_frames() -> Result<(), String> {
    let dir = temp_dir("resample");
    let path = dir.join("rate48.wav");
    let src_frames = 4_800usize;
    let samples: Vec<f32> = (0..src_frames)
        .map(|i| (i as f32 / src_frames as f32) * 0.5 - 0.25)
        .collect();
    write_wav_16_mono(&path, 48_000, &samples);

    let streamer =
        DiskStreamer::spawn(DiskStreamSource::FilePath(path), 256).test("spawn 48k streamer")?;
    let total = streamer.total_frames();
    let expected = ((src_frames as f64) * f64::from(SAMPLE_RATE_HZ) / 48_000.0).round() as usize;
    assert!(total.abs_diff(expected) <= 1);
    streamer.start(false);

    let mut got = 0usize;
    let mut prev = -1.0f32;
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(10) {
        if streamer.is_eof() && streamer.available_frames() == 0 {
            break;
        }
        let mut l = [0.0f32; 64];
        let mut r = [0.0f32; 64];
        let n = streamer.read_stereo_block(&mut l, &mut r);
        if n == 0 {
            if streamer.is_eof() {
                break;
            }
            std::thread::yield_now();
            continue;
        }
        for &v in &l[..n] {
            assert!(v.is_finite());
            if prev >= -0.249 && v >= prev - 0.02 {
                prev = v;
            }
        }
        got += n;
    }
    assert_eq!(got, total);
    assert!(streamer.is_eof());
    streamer.stop();
    drop(streamer);
    let _ = fs::remove_dir_all(&dir);
    Ok(())
}

#[test]
fn s02_03_seek_while_ring_full_discards_stale_frames() -> Result<(), String> {
    let total = 10_000usize;
    let left: Arc<[f32]> = (0..total)
        .map(|i| ((i % 1000) as f32) * 0.001)
        .collect::<Vec<_>>()
        .into();
    let right: Arc<[f32]> = (0..total)
        .map(|i| -(((i % 1000) as f32) * 0.001))
        .collect::<Vec<_>>()
        .into();
    let streamer = DiskStreamer::spawn(DiskStreamSource::MemoryStereo { left, right }, 256)
        .test("spawn memory streamer")?;
    streamer.start(false);
    assert!(wait_until(Duration::from_secs(2), || {
        streamer.available_frames() >= 128
    }));

    let target = 5_321usize;
    streamer.seek_frame(target);
    assert!(wait_until(Duration::from_secs(2), || {
        streamer.available_frames() >= 32
    }));
    let mut l = [0.0f32; 32];
    let mut r = [0.0f32; 32];
    let n = streamer.read_stereo_block(&mut l, &mut r);
    assert!(n > 0);
    let expected = ((target % 1000) as f32) * 0.001;
    assert!((l[0] - expected).abs() < 1e-3);
    assert!((r[0] + l[0]).abs() < 1e-3);
    streamer.stop();
    drop(streamer);
    Ok(())
}

fn make_pattern_engine() -> AudioEngine {
    let mut engine = AudioEngine::new();
    let r0 = RackId::from_const(0);
    let r1 = RackId::from_const(1);
    let t0 = TrackId::from_const(0);
    let tone: Vec<f32> = (0..4410).map(|i| (i as f32 * 0.1).sin() * 0.5).collect();
    let _ = engine.load_track_sample_mono(r0, t0, &tone);
    let _ = engine.load_track_sample_mono(r1, t0, &tone);
    engine.seq.set_bpm_x100(24_000);
    for rack in [r0, r1] {
        let mut pattern = PatternData::new();
        for step in 0..4u8 {
            pattern.set_step(StepIdx::from_const(step), StepEvent::trigger(110));
        }
        pattern.set_length_steps(16);
        engine.set_pattern_data_for(rack, t0, PatternId::from_const(0), pattern);
    }
    engine
}

#[test]
fn s02_04_offline_render_restores_mute_solo_and_is_deterministic() -> Result<(), String> {
    let dir = temp_dir("offline");
    let mut engine = make_pattern_engine();
    let r0 = RackId::from_const(0);
    let t0 = TrackId::from_const(0);
    engine.seq.set_rack_muted(RackId::from_const(3), true);
    engine.seq.set_rack_solo(RackId::from_const(1), true);
    engine.seq.set_track_muted(r0, t0, true);
    engine.seq.set_track_solo(r0, t0, true);
    let saved_muted = engine.seq.rack_muted_mask;
    let saved_solo = engine.seq.rack_solo_mask;

    let cfg = OfflineRenderConfig {
        mode: OfflineRenderMode::PerRackStems(0b11),
        bit_depth: OfflineWavBitDepth::Float32,
        tail_mode: RenderTailMode::Cut,
        normalize: false,
        bars: 1,
        sample_rate: 44_100,
        output_dir: dir.join("run1"),
        base_name: "stem".to_owned(),
    };
    let rep1 = render_offline(&mut engine, &cfg, |_| {}).test("render run1")?;
    assert_eq!(engine.seq.rack_muted_mask, saved_muted);
    assert_eq!(engine.seq.rack_solo_mask, saved_solo);
    assert!(engine.seq.track(r0, t0).muted);
    assert!(engine.seq.track(r0, t0).solo);

    let cfg2 = OfflineRenderConfig {
        output_dir: dir.join("run2"),
        ..cfg.clone()
    };
    let rep2 = render_offline(&mut engine, &cfg2, |_| {}).test("render run2")?;
    assert_eq!(rep1.files.len(), 2);
    assert_eq!(rep2.files.len(), 2);
    for i in 0..2 {
        let a = fs::read(&rep1.files[i]).test("read stem run1")?;
        let b = fs::read(&rep2.files[i]).test("read stem run2")?;
        assert_eq!(a, b, "stem {i} not deterministic across passes");
    }

    // Early Err path restores mute/solo too: pre-create the tmp path as a directory.
    engine.seq.set_rack_muted(RackId::from_const(3), true);
    let err_dir = dir.join("err");
    fs::create_dir_all(err_dir.join("err-rack-01.wav.tmp")).ok();
    let cfg_err = OfflineRenderConfig {
        mode: OfflineRenderMode::PerRackStems(0b11),
        output_dir: err_dir,
        base_name: "err".to_owned(),
        ..cfg.clone()
    };
    let res = render_offline(&mut engine, &cfg_err, |_| {});
    assert!(res.is_err());
    assert_eq!(engine.seq.rack_muted_mask, saved_muted);
    assert_eq!(engine.seq.rack_solo_mask, saved_solo);
    assert!(engine.seq.track(r0, t0).muted);
    assert!(engine.seq.track(r0, t0).solo);
    let _ = fs::remove_dir_all(&dir);
    Ok(())
}

#[test]
fn s02_05_offline_render_non_44k_rate_keeps_accurate_duration() -> Result<(), String> {
    let dir = temp_dir("offline_rate");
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
    let cfg = OfflineRenderConfig {
        mode: OfflineRenderMode::MasterMix,
        bit_depth: OfflineWavBitDepth::Float32,
        tail_mode: RenderTailMode::Cut,
        normalize: false,
        bars: 1,
        sample_rate: 8_000,
        output_dir: dir.clone(),
        base_name: "rate".to_owned(),
    };
    let report = render_offline(&mut engine, &cfg, |_| {}).test("render 8k")?;
    let decoded = sp16_audio::decode_audio_file(&report.files[0]).test("decode")?;
    assert_eq!(decoded.original_sample_rate, 8_000);
    assert!(decoded.resampled);
    let raw = fs::read(&report.files[0]).test("read wav")?;
    let data_bytes = u32::from_le_bytes([raw[40], raw[41], raw[42], raw[43]]) as usize;
    let frames = data_bytes / 8;
    // 120 BPM, 1 bar (4 beats) = 2.0 s -> 16,000 frames @ 8 kHz.
    assert!(frames.abs_diff(16_000) <= 2, "frames={frames}");
    let _ = fs::remove_dir_all(&dir);
    Ok(())
}

#[test]
fn s02_06_release_track_emits_triggered_pitch_offset_midi_note() {
    let mut engine = AudioEngine::new();
    let r0 = RackId::from_const(0);
    let t0 = TrackId::from_const(0);
    while engine.pop_midi_out().is_some() {}
    engine.apply_command(RtCommand::TriggerTrack {
        rack: r0,
        track: t0,
        velocity: 100,
        pitch_semitones: 7,
        sample_offset: 0,
    });
    let mut saw_on = false;
    while let Some(ev) = engine.pop_midi_out() {
        if let MidiOutEvent::NoteOn { note, .. } = ev {
            assert_eq!(note, 67);
            saw_on = true;
        }
    }
    assert!(saw_on);
    assert_eq!(engine.midi_poly_tracker[0][0][0], Some(67));
    engine.apply_command(RtCommand::ReleaseTrack {
        rack: r0,
        track: t0,
    });
    let mut saw_off = false;
    while let Some(ev) = engine.pop_midi_out() {
        if let MidiOutEvent::NoteOff { channel, note, .. } = ev {
            assert_eq!(channel, 0);
            assert_eq!(note, 67);
            saw_off = true;
        }
    }
    assert!(saw_off);
    assert_eq!(engine.midi_poly_tracker[0][0][0], None);
}

#[test]
fn s02_07_pack_voice_tag_edge_never_mutates_seq() {
    let tag = pack_voice_tag(63, 0x03FF_FFFF);
    assert_ne!(tag, u32::MAX);
    assert_eq!(unpack_voice_tag(tag), Some((63, 0x03FF_FFFF)));
    let prev = pack_voice_tag(63, 0x03FF_FFFE);
    assert_ne!(prev, tag);
    assert_eq!(unpack_voice_tag(prev), Some((63, 0x03FF_FFFE)));
    assert_eq!(unpack_voice_tag(u32::MAX), None);
}

fn build_wav(block_align: u16, data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&((36 + data.len()) as u32).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&44_100u32.to_le_bytes());
    out.extend_from_slice(&(44_100u32 * u32::from(block_align)).to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(data);
    out
}

#[test]
fn s02_14_wav_block_align_validated_and_used_as_frame_stride() -> Result<(), String> {
    let data = [0x00, 0x40, 0x00, 0x00, 0x00, 0xC0, 0x00, 0x00];
    let bad = build_wav(1, &data);
    assert!(matches!(
        decode_wav_bytes(&bad),
        Err(SampleIoError::InvalidHeader(_))
    ));
    let good = build_wav(4, &data);
    let decoded = decode_wav_bytes(&good).test("decode padded stride")?;
    assert_eq!(decoded.left.len(), 2);
    assert!((decoded.left[0] - 0.5).abs() < 1e-3);
    assert!((decoded.left[1] + 0.5).abs() < 1e-3);
    Ok(())
}
