use std::f32::consts::TAU;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use std::sync::Arc;

use sp16_audio::{
    decode_audio_file, encode_wav_stereo_bytes, render_offline, send_fx_target, track_fx_target,
    AudioEngine, AudioEngineError, ClapGainFx, ClapSlotRuntime, ClapSynthOsc, DiskStreamSource,
    DiskStreamer, OfflineRenderConfig, OfflineRenderMode, OfflineWavBitDepth, RenderTailMode,
    RetiredObject, RtCommand, SampleBuffer, WavBitDepth, MAX_CLAP_SLOTS, RETIRED_RING_CAPACITY,
};
use sp16_core::{FxSlotId, FxSlotTarget, RackId, SendBusId, StepIdx, TrackId};
use sp16_dsp::{SidechainNode, StudioFxKind};
use sp16_seq::StepEvent;

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn unique_temp_dir(tag: &str) -> PathBuf {
    let pid = std::process::id();
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("sp16_c4_reg_{tag}_{pid}_{seq}"));
    let _ = fs::remove_dir_all(&dir);
    assert!(fs::create_dir_all(&dir).is_ok());
    dir
}

fn read_first_converged_block(
    streamer: &DiskStreamer,
    timeout: Duration,
) -> Option<([f32; 64], [f32; 64], usize)> {
    let deadline = Instant::now() + timeout;
    let mut out_l = [0.0f32; 64];
    let mut out_r = [0.0f32; 64];
    while Instant::now() < deadline {
        let n = streamer.read_stereo_block(&mut out_l, &mut out_r);
        if n > 0 {
            return Some((out_l, out_r, n));
        }
        thread::sleep(Duration::from_millis(2));
    }
    None
}

fn tone_magnitude(samples: &[f32], freq_hz: f32, sample_rate: f32) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let mut re = 0.0f64;
    let mut im = 0.0f64;
    let step = f64::from(TAU) * f64::from(freq_hz) / f64::from(sample_rate);
    for (i, &s) in samples.iter().enumerate() {
        let phase = step * (i as f64);
        re += f64::from(s) * phase.cos();
        im += f64::from(s) * phase.sin();
    }
    ((re * re + im * im).sqrt() * 2.0 / (samples.len() as f64)) as f32
}

/// CW1-B-01: Rapid back-to-back `seek_frame` / `rearm_for_voice_rt` calls on `DiskStreamer`
/// must converge cleanly to the latest seek target without stale-frame leakage or SPSC
/// ring pointer breakage.
#[test]
fn cw1_b01_disk_streamer_rapid_seek_handshake_converges_to_latest_target() {
    let dir = unique_temp_dir("cw1_b01_seek");
    let wav_path = dir.join("multi_region_seek.wav");

    // Four distinct 16,384-frame regions with unmistakable stereo signatures.
    let region_frames = 16_384usize;
    let total_frames = region_frames * 4;
    let mut pcm_l = vec![0.0f32; total_frames];
    let mut pcm_r = vec![0.0f32; total_frames];
    let signatures: [(f32, f32); 4] = [
        (0.20, -0.20), // Region A: frame 0
        (0.50, -0.50), // Region B: frame 16,384
        (0.80, -0.80), // Region C: frame 32,768
        (-0.65, 0.65), // Region D: frame 49,152
    ];
    for (idx, &(sig_l, sig_r)) in signatures.iter().enumerate() {
        let start = idx * region_frames;
        let end = start + region_frames;
        pcm_l[start..end].fill(sig_l);
        pcm_r[start..end].fill(sig_r);
    }

    let wav_bytes = encode_wav_stereo_bytes(&pcm_l, &pcm_r, 44_100, WavBitDepth::Pcm16);
    assert!(fs::write(&wav_path, &wav_bytes).is_ok());

    let spawned = DiskStreamer::spawn(DiskStreamSource::FilePath(wav_path), 4_096);
    assert!(spawned.is_ok(), "DiskStreamer::spawn failed: {spawned:?}");
    if let Ok(streamer) = spawned {
        assert!(streamer.is_file_backed_streaming());
        assert_eq!(streamer.total_frames(), total_frames);

        // Start playback and let worker prefill region A first.
        streamer.start(false);
        let initial = read_first_converged_block(&streamer, Duration::from_secs(2));
        assert!(initial.is_some(), "initial prefill timed out");

        // Burst 1: rapid back-to-back seeks A -> B -> C -> D without waiting.
        streamer.seek_frame(0);
        streamer.rearm_for_voice_rt(region_frames, false);
        streamer.seek_frame(region_frames * 2);
        streamer.rearm_for_voice_rt(region_frames * 3, false);

        let burst1 = read_first_converged_block(&streamer, Duration::from_secs(2));
        assert!(burst1.is_some(), "burst 1 seek handshake timed out");
        if let Some((out_l, out_r, n)) = burst1 {
            assert_eq!(n, 64);
            for i in 0..n {
                assert!(
                    (out_l[i] - (-0.65)).abs() < 0.01 && (out_r[i] - 0.65).abs() < 0.01,
                    "burst 1 frame {i} stale/corrupted: L={} R={}, expected (-0.65, 0.65)",
                    out_l[i],
                    out_r[i]
                );
            }
        }

        // Burst 2: rapid back-to-back seeks D -> A -> C -> B to verify repeated convergence.
        streamer.seek_frame(region_frames * 3);
        streamer.rearm_for_voice_rt(0, false);
        streamer.seek_frame(region_frames * 2);
        streamer.rearm_for_voice_rt(region_frames, false);

        let burst2 = read_first_converged_block(&streamer, Duration::from_secs(2));
        assert!(burst2.is_some(), "burst 2 seek handshake timed out");
        if let Some((out_l, out_r, n)) = burst2 {
            assert_eq!(n, 64);
            for i in 0..n {
                assert!(
                    (out_l[i] - 0.50).abs() < 0.01 && (out_r[i] - (-0.50)).abs() < 0.01,
                    "burst 2 frame {i} stale/corrupted: L={} R={}, expected (0.50, -0.50)",
                    out_l[i],
                    out_r[i]
                );
            }
        }

        streamer.stop();
    }

    let _ = fs::remove_dir_all(&dir);
}

/// CW1-D-01: `SampleBank::replace` returns displaced/rejected `SampleBuffer`s without inline drop,
/// and `AudioEngine::load_clap_fx` / `load_clap_instrument` retire both displaced and pool-exhausted
/// `ClapSlotRuntime`s onto `retired_ring` for off-RT deallocation.
#[test]
fn cw1_d01_audio_engine_replace_sample_and_clap_retire_without_rt_drop() {
    let mut engine = AudioEngine::new();
    assert_eq!(engine.drain_retired(), 0);

    // 1. Sample replacement returns displaced SampleBuffer rather than dropping inline.
    let buf_a = SampleBuffer::from_mono(&vec![0.25f32; 256]);
    let buf_b = SampleBuffer::from_mono(&vec![0.75f32; 512]);
    let buf_oob = SampleBuffer::from_mono(&vec![0.50f32; 128]);

    let first = engine.samples.replace(0, buf_a);
    assert!(matches!(first, Ok(None)));

    let second = engine.samples.replace(0, buf_b);
    let mut displaced_ok = false;
    if let Ok(Some(displaced)) = second {
        assert_eq!(displaced.len(), 256);
        displaced_ok = true;
    }
    assert!(
        displaced_ok,
        "expected displaced SampleBuffer of length 256"
    );

    let oob = engine.samples.replace(u16::MAX, buf_oob);
    let mut rejected_ok = false;
    if let Err(rejected) = oob {
        assert_eq!(rejected.len(), 128);
        rejected_ok = true;
    }
    assert!(rejected_ok, "expected rejected SampleBuffer of length 128");

    // 2. Replacing an occupied CLAP FX slot retires the displaced runtime onto `retired_ring`.
    let r0 = RackId::from_const(0);
    let t0 = TrackId::from_const(0);
    let mut target0_verified = false;
    if let Some(target0) = track_fx_target(r0, t0, 0) {
        assert!(engine
            .load_clap_fx(
                target0,
                ClapSlotRuntime::new(Box::new(ClapGainFx::default())),
            )
            .is_ok());
        assert!(engine.pop_retired().is_none());

        assert!(engine
            .load_clap_fx(
                target0,
                ClapSlotRuntime::new(Box::new(ClapGainFx::default())),
            )
            .is_ok());
        assert!(
            matches!(engine.pop_retired(), Some(RetiredObject::ClapSlot(_))),
            "displaced ClapSlotRuntime must be retired onto retired_ring"
        );
        target0_verified = true;
    }
    assert!(target0_verified, "track_fx_target(0, 0, 0) must be Some");

    // 3. Fill all remaining MAX_CLAP_SLOTS (31 more distinct targets).
    for idx in 1..MAX_CLAP_SLOTS {
        let rack = RackId::clamped((idx / 16) as u8);
        let track = TrackId::clamped((idx % 16) as u8);
        let mut slot_loaded = false;
        if let Some(target) = track_fx_target(rack, track, 0) {
            let res = engine.load_clap_fx(
                target,
                ClapSlotRuntime::new(Box::new(ClapGainFx::default())),
            );
            assert!(res.is_ok(), "expected slot {idx} to fit in CLAP pool");
            slot_loaded = true;
        }
        assert!(slot_loaded, "track_fx_target for slot {idx} must be Some");
    }
    assert!(engine.pop_retired().is_none());

    // 4. Exhausted pool on load_clap_fx must return ClapPoolExhausted AND retire rejected runtime.
    let mut overflow_fx_verified = false;
    if let Some(overflow_fx_target) =
        track_fx_target(RackId::from_const(5), TrackId::from_const(0), 0)
    {
        let fx_err = engine.load_clap_fx(
            overflow_fx_target,
            ClapSlotRuntime::new(Box::new(ClapGainFx::default())),
        );
        assert_eq!(fx_err, Err(AudioEngineError::ClapPoolExhausted));
        assert!(
            matches!(engine.pop_retired(), Some(RetiredObject::ClapSlot(_))),
            "rejected FX ClapSlotRuntime must be retired onto retired_ring"
        );
        overflow_fx_verified = true;
    }
    assert!(
        overflow_fx_verified,
        "overflow track_fx_target must be Some"
    );

    // 5. Exhausted pool on load_clap_instrument must also retire rejected runtime onto retired_ring.
    let inst_err = engine.load_clap_instrument(
        RackId::from_const(6),
        TrackId::from_const(1),
        ClapSlotRuntime::new(Box::new(ClapGainFx::default())),
    );
    assert_eq!(inst_err, Err(AudioEngineError::ClapPoolExhausted));
    assert!(
        matches!(engine.pop_retired(), Some(RetiredObject::ClapSlot(_))),
        "rejected instrument ClapSlotRuntime must be retired onto retired_ring"
    );

    assert_eq!(engine.drain_retired(), 0);
}

fn write_common_hil_files(dir: &Path) {
    let status_json = concat!(
        "{",
        "\"app\":\"sp16live\",\"version\":\"0.1.0\",\"unit\":\"sp16\",\"screen\":\"Home\",",
        "\"render_backend\":\"gles2\",\"audio_rate\":44100,\"audio_period\":64,",
        "\"xruns\":0,\"ssi_faults\":0,\"rt_p99_us\":310,\"rt_max_us\":390,",
        "\"rss_mib\":240,\"budget_mib\":832,\"soc_temp_c\":54.0,\"uptime_s\":30,",
        "\"panel_crc_errors\":0,\"thermal_status\":\"normal\",\"eth0_carrier\":false",
        "}\n"
    );
    assert!(fs::write(dir.join("sp16-app-status.json"), status_json).is_ok());
    assert!(fs::write(dir.join("dmesg.txt"), "audio subsystem nominal\n").is_ok());
    assert!(fs::write(dir.join("pstore.txt"), "").is_ok());
    assert!(fs::write(
        dir.join("sp16-audio-snapshot"),
        "errors: 0\nssi1.tue0: 0\nssi1.roe0: 0\n",
    )
    .is_ok());
    assert!(fs::write(dir.join("collection-failures.jsonl"), "").is_ok());
}

/// CW1-D-02: `scripts/analyze-telemetry.py` accepts a valid Grade-H HIL artifact directory
/// containing `rt_latency_us` samples in `evidence.jsonl` (exit 0, `"grade": "H"`), and
/// rejects both `"EMU"` grade and missing latencies (exit 1).
#[test]
fn cw1_d02_hil_artifacts_with_evidence_latencies_pass_analyzer_and_reject_emu() {
    let analyzer = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/analyze-telemetry.py");
    assert!(
        analyzer.exists(),
        "missing analyzer at {}",
        analyzer.display()
    );

    // Case 1: Valid Grade H HIL artifacts with evidence.jsonl rt_latency_us samples -> exit 0.
    let hil_dir = unique_temp_dir("cw1_d02_hil_pass");
    write_common_hil_files(&hil_dir);
    let hil_evidence = concat!(
        "{\"phase\":\"P4\",\"status\":\"PASS\",\"grade\":\"H\",\"duration_ms\":4,",
        "\"metrics\":{\"rt_p99_us\":\"310\",\"rt_max_us\":\"390\"},",
        "\"rt_latency_us\":[110,140,180,220,310,390],\"notes\":\"HIL RT PASS\"}\n",
        "{\"summary\":true,\"sp16live_version\":\"0.1.0\",\"timestamp_unix_s\":1700000000,",
        "\"total_pass\":1,\"total_warn\":0,\"total_fail\":0,\"total_skip\":0,\"skip\":0,",
        "\"grade\":\"H\"}\n"
    );
    assert!(fs::write(hil_dir.join("evidence.jsonl"), hil_evidence).is_ok());

    let ok_out = Command::new("python3")
        .arg(&analyzer)
        .arg(&hil_dir)
        .arg("--json")
        .output();
    assert!(
        ok_out.is_ok(),
        "failed to execute python3 analyze-telemetry.py"
    );
    if let Ok(out) = ok_out {
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(
            out.status.code(),
            Some(0),
            "expected Grade-H HIL directory to pass, got {:?}\nstdout:\n{stdout}\nstderr:\n{stderr}",
            out.status.code()
        );
        assert!(
            stdout.contains("\"grade\": \"H\""),
            "expected JSON output to report grade H, got:\n{stdout}"
        );
        assert!(
            stdout.contains("\"samples\": 6"),
            "expected JSON output to report 6 latency samples, got:\n{stdout}"
        );
    }

    // Case 2: EMU grade must be rejected with exit code 1.
    let emu_dir = unique_temp_dir("cw1_d02_emu_reject");
    write_common_hil_files(&emu_dir);
    let emu_evidence = concat!(
        "{\"phase\":\"P4\",\"status\":\"PASS\",\"grade\":\"EMU\",\"duration_ms\":4,",
        "\"metrics\":{\"rt_p99_us\":\"310\",\"rt_max_us\":\"390\"},",
        "\"rt_latency_us\":[110,140,180,220,310,390],\"notes\":\"EMU run\"}\n",
        "{\"summary\":true,\"sp16live_version\":\"0.1.0\",\"timestamp_unix_s\":1700000000,",
        "\"total_pass\":1,\"total_warn\":0,\"total_fail\":0,\"total_skip\":0,\"skip\":0,",
        "\"grade\":\"EMU\"}\n"
    );
    assert!(fs::write(emu_dir.join("evidence.jsonl"), emu_evidence).is_ok());

    let emu_out = Command::new("python3")
        .arg(&analyzer)
        .arg(&emu_dir)
        .arg("--json")
        .output();
    assert!(emu_out.is_ok());
    if let Ok(out) = emu_out {
        assert_eq!(
            out.status.code(),
            Some(1),
            "expected EMU grade to be rejected with exit 1, stdout:\n{}",
            String::from_utf8_lossy(&out.stdout)
        );
    }

    // Case 3: Grade H with missing rt_latency_us samples must be rejected with exit code 1.
    let nolat_dir = unique_temp_dir("cw1_d02_nolat_reject");
    write_common_hil_files(&nolat_dir);
    let nolat_evidence = concat!(
        "{\"phase\":\"P4\",\"status\":\"PASS\",\"grade\":\"H\",\"duration_ms\":4,",
        "\"metrics\":{},\"notes\":\"missing latency vector\"}\n",
        "{\"summary\":true,\"sp16live_version\":\"0.1.0\",\"timestamp_unix_s\":1700000000,",
        "\"total_pass\":1,\"total_warn\":0,\"total_fail\":0,\"total_skip\":0,\"skip\":0,",
        "\"grade\":\"H\"}\n"
    );
    assert!(fs::write(nolat_dir.join("evidence.jsonl"), nolat_evidence).is_ok());

    let nolat_out = Command::new("python3")
        .arg(&analyzer)
        .arg(&nolat_dir)
        .arg("--json")
        .output();
    assert!(nolat_out.is_ok());
    if let Ok(out) = nolat_out {
        assert_eq!(
            out.status.code(),
            Some(1),
            "expected missing latency samples to be rejected with exit 1, stdout:\n{}",
            String::from_utf8_lossy(&out.stdout)
        );
    }

    let _ = fs::remove_dir_all(&hil_dir);
    let _ = fs::remove_dir_all(&emu_dir);
    let _ = fs::remove_dir_all(&nolat_dir);
}

/// CW1-D-03: `OfflineRenderMode::PerTrackStems` on a non-Rack-1 focused rack (Rack 4 / index 3)
/// must render Rack 4's audio stem and NOT Rack 1's audio.
#[test]
fn cw1_d03_offline_render_per_track_stems_uses_requested_non_rack1_focus() {
    let dir = unique_temp_dir("cw1_d03_track_stems");
    let mut engine = AudioEngine::new();

    let rack1 = RackId::from_const(0);
    let rack4 = RackId::from_const(3);
    let track0 = TrackId::from_const(0);
    let sr = 44_100.0f32;
    let tone_len = 16_384usize;

    // Distinct tonal signatures: 220 Hz on Rack 1 Track 1 vs 1760 Hz on Rack 4 Track 1.
    let rack1_tone: Vec<f32> = (0..tone_len)
        .map(|i| (TAU * 220.0 * (i as f32) / sr).sin() * 0.8)
        .collect();
    let rack4_tone: Vec<f32> = (0..tone_len)
        .map(|i| (TAU * 1_760.0 * (i as f32) / sr).sin() * 0.8)
        .collect();

    assert!(engine
        .load_track_sample_mono(rack1, track0, &rack1_tone)
        .is_ok());
    assert!(engine
        .load_track_sample_mono(rack4, track0, &rack4_tone)
        .is_ok());

    // Schedule step 0 triggers on both Rack 1 and Rack 4.
    engine.set_step_event(
        rack1,
        track0,
        StepIdx::from_const(0),
        StepEvent::trigger(127),
    );
    engine.set_step_event(
        rack4,
        track0,
        StepIdx::from_const(0),
        StepEvent::trigger(127),
    );

    let cfg = OfflineRenderConfig {
        mode: OfflineRenderMode::PerTrackStems {
            rack: rack4.index() as u8,
            track_mask: 0b0000_0000_0000_0001,
        },
        bit_depth: OfflineWavBitDepth::Float32,
        tail_mode: RenderTailMode::Cut,
        normalize: false,
        bars: 1,
        sample_rate: 44_100,
        output_dir: dir.clone(),
        base_name: "focus_r4".to_owned(),
    };

    let report = render_offline(&mut engine, &cfg, |_| {});
    assert!(report.is_ok(), "render_offline failed: {report:?}");
    if let Ok(rep) = report {
        assert_eq!(rep.files.len(), 1);
        let stem_path = &rep.files[0];
        let file_name = stem_path.file_name().and_then(|s| s.to_str()).unwrap_or("");
        assert_eq!(
            file_name, "focus_r4-rack-04-track-01.wav",
            "expected Rack 4 Track 1 stem filename"
        );

        let decoded = decode_audio_file(stem_path);
        assert!(decoded.is_ok(), "decode_audio_file failed: {decoded:?}");
        if let Ok(audio) = decoded {
            let window = audio.left.len().min(tone_len);
            let slice = &audio.left[..window];
            let mag_220 = tone_magnitude(slice, 220.0, sr);
            let mag_1760 = tone_magnitude(slice, 1_760.0, sr);
            assert!(
                mag_1760 > 0.05,
                "expected strong Rack 4 (1760 Hz) energy in stem, got {mag_1760}"
            );
            assert!(
                mag_1760 > mag_220 * 20.0,
                "expected Rack 4 (1760 Hz) to dominate Rack 1 (220 Hz): mag_1760={mag_1760}, mag_220={mag_220}"
            );
        }
    }

    let _ = fs::remove_dir_all(&dir);
}

/// CW1-B-01b: `DiskStreamer` looping EOF wraparound (`start(true)`), non-looping EOF
/// (`start(false)` -> `is_eof()`), seek while paused vs playing, `rearm_for_voice_rt`,
/// 48 kHz chunked resampling seek, `MemoryStereo` streaming, and clean drop shutdown.
#[test]
fn cw1_b01_disk_streamer_looping_eof_paused_seek_and_48k_resample() {
    let dir = unique_temp_dir("cw1_b01_loop_eof");

    // 1. Short 44.1 kHz stereo WAV with 2 distinct 1,024-frame halves (total 2,048 frames).
    let half = 1_024usize;
    let total = half * 2;
    let mut pcm_l = vec![0.0f32; total];
    let mut pcm_r = vec![0.0f32; total];
    pcm_l[..half].fill(0.30);
    pcm_r[..half].fill(-0.30);
    pcm_l[half..].fill(-0.70);
    pcm_r[half..].fill(0.70);

    let wav_44k = dir.join("loop_eof_44k.wav");
    let wav_bytes = encode_wav_stereo_bytes(&pcm_l, &pcm_r, 44_100, WavBitDepth::Pcm16);
    assert!(fs::write(&wav_44k, &wav_bytes).is_ok());

    let spawned = DiskStreamer::spawn(DiskStreamSource::FilePath(wav_44k), 512);
    assert!(spawned.is_ok(), "44.1 kHz DiskStreamer::spawn failed");
    if let Ok(streamer) = spawned {
        assert!(streamer.is_file_backed_streaming());
        assert_eq!(streamer.total_frames(), total);
        assert!(streamer.ring_capacity() >= 512);
        assert!(!streamer.is_playing());
        assert!(format!("{streamer:?}").contains("DiskStreamer"));

        // Zero-length read is a clean no-op.
        let mut empty_l = [];
        let mut empty_r = [];
        assert_eq!(streamer.read_stereo_block(&mut empty_l, &mut empty_r), 0);

        // Looping mode: read > 2.5x total frames to force multiple EOF wraparounds.
        streamer.start(true);
        assert!(streamer.is_playing());
        let mut total_read = 0usize;
        let mut saw_first_half = false;
        let mut saw_second_half = false;
        let mut out_l = [0.0f32; 64];
        let mut out_r = [0.0f32; 64];
        let deadline = Instant::now() + Duration::from_secs(3);
        while total_read < total * 2 + 512 && Instant::now() < deadline {
            let n = streamer.read_stereo_block(&mut out_l, &mut out_r);
            if n > 0 {
                total_read += n;
                if (out_l[0] - 0.30).abs() < 0.02 {
                    saw_first_half = true;
                }
                if (out_l[0] - (-0.70)).abs() < 0.02 {
                    saw_second_half = true;
                }
            } else {
                thread::sleep(Duration::from_millis(1));
            }
        }
        assert!(
            total_read >= total * 2,
            "looping stream stalled at {total_read} frames"
        );
        assert!(saw_first_half && saw_second_half);
        assert!(!streamer.is_eof());
        assert!(streamer.streamed_frames() >= (total * 2) as u64);

        // Non-looping mode via rearm_for_voice_rt: drain all frames until EOF.
        streamer.rearm_for_voice_rt(0, false);
        let mut non_loop_read = 0usize;
        let eof_deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < eof_deadline {
            let n = streamer.read_stereo_block(&mut out_l, &mut out_r);
            non_loop_read += n;
            if streamer.is_eof() && streamer.available_frames() == 0 {
                break;
            }
            if n == 0 {
                thread::sleep(Duration::from_millis(1));
            }
        }
        assert!(streamer.is_eof(), "non-looping stream must reach EOF");
        assert!(
            non_loop_read >= total - 64,
            "expected ~{total} frames before EOF, got {non_loop_read}"
        );
        // Post-EOF read returns 0 and zero-fills output buffers.
        out_l.fill(1.0);
        out_r.fill(1.0);
        assert_eq!(streamer.read_stereo_block(&mut out_l, &mut out_r), 0);
        assert_eq!(out_l[0], 0.0);
        assert_eq!(out_r[0], 0.0);

        // Seek while paused: stop -> seek_frame(half) -> start(false) must deliver second half.
        streamer.stop();
        assert!(!streamer.is_playing());
        streamer.seek_frame(half);
        assert!(!streamer.is_eof());
        streamer.start(false);
        let resumed = read_first_converged_block(&streamer, Duration::from_secs(2));
        assert!(resumed.is_some(), "paused seek resume timed out");
        if let Some((rl, rr, n)) = resumed {
            assert_eq!(n, 64);
            assert!(
                (rl[0] - (-0.70)).abs() < 0.02 && (rr[0] - 0.70).abs() < 0.02,
                "paused seek delivered ({}, {}), expected (-0.70, 0.70)",
                rl[0],
                rr[0]
            );
        }

        let _ = streamer.underrun_count();
        streamer.stop();
    }

    // 2. 48 kHz WAV file exercising chunked linear resampling + non-44.1 kHz seek_out_frame.
    let wav_48k = dir.join("resample_48k.wav");
    let src_48k_frames = 4_800usize;
    let mut l48 = vec![0.0f32; src_48k_frames];
    let mut r48 = vec![0.0f32; src_48k_frames];
    l48[..2_400].fill(0.25);
    r48[..2_400].fill(-0.25);
    l48[2_400..].fill(0.60);
    r48[2_400..].fill(-0.60);
    let bytes_48k = encode_wav_stereo_bytes(&l48, &r48, 48_000, WavBitDepth::Pcm16);
    assert!(fs::write(&wav_48k, &bytes_48k).is_ok());

    let spawned_48k = DiskStreamer::spawn(DiskStreamSource::FilePath(wav_48k), 512);
    assert!(spawned_48k.is_ok(), "48 kHz DiskStreamer::spawn failed");
    if let Ok(streamer_48k) = spawned_48k {
        assert!(streamer_48k.is_file_backed_streaming());
        let mid_out = streamer_48k.total_frames() / 2 + 128;
        streamer_48k.rearm_for_voice_rt(mid_out, false);
        let blk = read_first_converged_block(&streamer_48k, Duration::from_secs(2));
        assert!(blk.is_some(), "48 kHz seek prefill timed out");
        if let Some((rl, rr, n)) = blk {
            assert_eq!(n, 64);
            assert!(
                (rl[0] - 0.60).abs() < 0.03 && (rr[0] - (-0.60)).abs() < 0.03,
                "48 kHz seek got ({}, {}), expected (0.60, -0.60)",
                rl[0],
                rr[0]
            );
        }
        streamer_48k.stop();
    }

    // 3. MemoryStereo backend looping wraparound + non-looping EOF + clean shutdown.
    let mem_src = DiskStreamSource::MemoryStereo {
        left: Arc::from(vec![0.45f32; 512].into_boxed_slice()),
        right: Arc::from(vec![-0.45f32; 512].into_boxed_slice()),
    };
    let mem_spawned = DiskStreamer::spawn(mem_src, 256);
    assert!(mem_spawned.is_ok());
    if let Ok(mem_streamer) = mem_spawned {
        assert!(!mem_streamer.is_file_backed_streaming());
        assert_eq!(mem_streamer.total_frames(), 512);
        mem_streamer.start(true);
        let mut read_loop = 0usize;
        let mut ol = [0.0f32; 64];
        let mut or = [0.0f32; 64];
        let dl = Instant::now() + Duration::from_secs(2);
        while read_loop < 1_024 && Instant::now() < dl {
            let n = mem_streamer.read_stereo_block(&mut ol, &mut or);
            read_loop += n;
            if n == 0 {
                thread::sleep(Duration::from_millis(1));
            }
        }
        assert!(read_loop >= 1_024);
        assert!(!mem_streamer.is_eof());

        mem_streamer.rearm_for_voice_rt(0, false);
        let eof_dl = Instant::now() + Duration::from_secs(2);
        while Instant::now() < eof_dl {
            let n = mem_streamer.read_stereo_block(&mut ol, &mut or);
            if mem_streamer.is_eof() && mem_streamer.available_frames() == 0 {
                break;
            }
            if n == 0 {
                thread::sleep(Duration::from_millis(1));
            }
        }
        assert!(mem_streamer.is_eof());
        mem_streamer.stop();
    }

    let _ = fs::remove_dir_all(&dir);
}

/// CW1-D-01b: `AudioEngine` CLAP FX + CLAP Instrument replacement, removal, `drain_retired`,
/// retired-ring overflow fallback, Send A/B CLAP + StudioEq + sidechain + telemetry accessors.
#[test]
fn cw1_d01_clap_fx_instrument_replace_drain_and_send_bus_processing() {
    let mut engine = AudioEngine::new();
    let r0 = RackId::from_const(0);
    let t0 = TrackId::from_const(0);
    let slot0 = FxSlotId::from_const(0);
    let rack_bus0 = FxSlotTarget::RackBus {
        rack: r0,
        slot: slot0,
    };
    let send_a0 = send_fx_target(0, 0);
    let send_b0 = send_fx_target(1, 0);
    let master0 = FxSlotTarget::Master { slot: slot0 };

    // 1. Load and replace a CLAP Instrument on (r0, t0) -> displaced runtime retired and drained.
    assert!(engine
        .load_clap_instrument(
            r0,
            t0,
            ClapSlotRuntime::new(Box::new(ClapSynthOsc::default()))
        )
        .is_ok());
    assert_eq!(engine.drain_retired(), 0);
    assert!(engine
        .load_clap_instrument(
            r0,
            t0,
            ClapSlotRuntime::new(Box::new(ClapSynthOsc::default()))
        )
        .is_ok());
    assert_eq!(engine.drain_retired(), 1);

    // 2. Load CLAP FX on RackBus, Send A, Send B, Master + StudioEq on Send A & Send B.
    assert!(send_a0.is_some() && send_b0.is_some());
    if let (Some(sa0), Some(sb0)) = (send_a0, send_b0) {
        assert!(engine
            .load_clap_fx(
                rack_bus0,
                ClapSlotRuntime::new(Box::new(ClapGainFx::default()))
            )
            .is_ok());
        assert!(engine
            .load_clap_fx(sa0, ClapSlotRuntime::new(Box::new(ClapGainFx::default())))
            .is_ok());
        assert!(engine
            .load_clap_fx(sb0, ClapSlotRuntime::new(Box::new(ClapGainFx::default())))
            .is_ok());
        assert!(engine
            .load_clap_fx(
                master0,
                ClapSlotRuntime::new(Box::new(ClapGainFx::default()))
            )
            .is_ok());

        assert!(engine.assign_studio_fx(sa0, StudioFxKind::Eq).is_ok());
        assert!(engine.assign_studio_fx(sb0, StudioFxKind::Eq).is_ok());
        assert!(engine
            .connect_sidechain(
                SidechainNode::Track {
                    rack: r0,
                    track: t0,
                },
                SidechainNode::Send(SendBusId::from_const(0)),
            )
            .is_ok());
        assert!(engine
            .connect_sidechain(
                SidechainNode::Track {
                    rack: r0,
                    track: t0,
                },
                SidechainNode::Send(SendBusId::from_const(1)),
            )
            .is_ok());

        // Route Track 0 to Send A and Send B and process blocks with Send A then Send B focused.
        engine.track_config_mut(r0, t0).send_a = 0.5;
        engine.track_config_mut(r0, t0).send_b = 0.5;
        engine.set_cue_mix_gain(0.75);
        assert!((engine.cue_mix_gain() - 0.75).abs() < 1e-6);

        let tone = vec![0.4f32; 512];
        assert!(engine.load_track_sample_mono(r0, t0, &tone).is_ok());
        let zeros = [0.0f32; 64];

        assert!(engine
            .push_command(RtCommand::SetFocusedFxTarget(sa0))
            .is_ok());
        assert!(engine
            .push_command(RtCommand::TriggerTrack {
                rack: r0,
                track: t0,
                velocity: 127,
                pitch_semitones: 0,
                sample_offset: 0,
            })
            .is_ok());
        for _ in 0..4 {
            let _ = engine.process_block_io(&zeros, &zeros, &zeros, &zeros);
        }

        assert!(engine
            .push_command(RtCommand::SetFocusedFxTarget(sb0))
            .is_ok());
        for _ in 0..4 {
            let _ = engine.process_block_io(&zeros, &zeros, &zeros, &zeros);
        }

        // Verify telemetry, output, visual, cue, rack_config, and fork_join accessors.
        assert!(engine.sample_clock() >= 8 * 64);
        assert_eq!(engine.last_output().main_l.len(), 64);
        let _ = engine.last_fx_visual();
        let _ = engine.rack_config(r0);
        let _ = engine.pump_clap_main_thread_callbacks();
        let _ = engine.fork_join_stats();
        let _ = engine.fork_join_worker_wakes();
        let _ = engine.fork_join_fallback_count();

        // Replace all 4 CLAP FX slots and drain all 4 retired runtimes at once.
        assert!(engine
            .load_clap_fx(
                rack_bus0,
                ClapSlotRuntime::new(Box::new(ClapGainFx::default()))
            )
            .is_ok());
        assert!(engine
            .load_clap_fx(sa0, ClapSlotRuntime::new(Box::new(ClapGainFx::default())))
            .is_ok());
        assert!(engine
            .load_clap_fx(sb0, ClapSlotRuntime::new(Box::new(ClapGainFx::default())))
            .is_ok());
        assert!(engine
            .load_clap_fx(
                master0,
                ClapSlotRuntime::new(Box::new(ClapGainFx::default()))
            )
            .is_ok());
        assert_eq!(engine.drain_retired(), 4);

        // Overflow retired_ring beyond RETIRED_RING_CAPACITY to exercise graceful fallback drop.
        for _ in 0..(RETIRED_RING_CAPACITY + 8) {
            assert!(engine
                .load_clap_fx(
                    master0,
                    ClapSlotRuntime::new(Box::new(ClapGainFx::default()))
                )
                .is_ok());
        }
        let drained = engine.drain_retired();
        assert!(
            drained > 0 && drained <= RETIRED_RING_CAPACITY,
            "expected bounded ring drain, got {drained}"
        );
        assert_eq!(engine.drain_retired(), 0);

        // Remove CLAP FX and CLAP Instrument cleanly.
        assert!(engine.remove_clap_fx(sa0).is_some());
        assert!(engine.remove_clap_fx(sb0).is_some());
        assert!(engine.remove_clap_fx(master0).is_some());
        assert!(engine.remove_clap_fx(rack_bus0).is_some());
        assert!(engine.remove_clap_instrument(r0, t0).is_some());
        assert!(engine.remove_clap_instrument(r0, t0).is_none());
    }
}

/// CW1-D-03b: `OfflineRenderMode::PerTrackStems` across Rack 1, Rack 8, Rack 16,
/// out-of-range rack clamp (`rack: 99` -> Rack 16), and `track_mask: 0` master fallback.
#[test]
fn cw1_d03_per_track_stems_multi_rack_clamp_and_empty_mask_fallback() {
    let dir = unique_temp_dir("cw1_d03_multi_rack");
    let mut engine = AudioEngine::new();

    let rack1 = RackId::from_const(0);
    let rack8 = RackId::from_const(7);
    let rack16 = RackId::from_const(15);
    let track0 = TrackId::from_const(0);
    let sr = 44_100.0f32;
    let tone_len = 8_192usize;

    let make_tone = |freq_hz: f32| -> Vec<f32> {
        (0..tone_len)
            .map(|i| (TAU * freq_hz * (i as f32) / sr).sin() * 0.8)
            .collect()
    };

    assert!(engine
        .load_track_sample_mono(rack1, track0, &make_tone(220.0))
        .is_ok());
    assert!(engine
        .load_track_sample_mono(rack8, track0, &make_tone(880.0))
        .is_ok());
    assert!(engine
        .load_track_sample_mono(rack16, track0, &make_tone(1_760.0))
        .is_ok());

    for r in [rack1, rack8, rack16] {
        engine.set_step_event(r, track0, StepIdx::from_const(0), StepEvent::trigger(127));
    }

    // Verify Rack 1 (0), Rack 8 (7), Rack 16 (15), and out-of-range clamp (99 -> Rack 16).
    let cases: [(u8, &str, f32, f32); 4] = [
        (0, "multi-rack-01-track-01.wav", 220.0, 1_760.0),
        (7, "multi-rack-08-track-01.wav", 880.0, 220.0),
        (15, "multi-rack-16-track-01.wav", 1_760.0, 880.0),
        (99, "multi-rack-16-track-01.wav", 1_760.0, 220.0),
    ];

    for (rack_arg, expected_name, want_hz, reject_hz) in cases {
        let cfg = OfflineRenderConfig {
            mode: OfflineRenderMode::PerTrackStems {
                rack: rack_arg,
                track_mask: 0b0000_0000_0000_0001,
            },
            bit_depth: OfflineWavBitDepth::Float32,
            tail_mode: RenderTailMode::Cut,
            normalize: false,
            bars: 1,
            sample_rate: 44_100,
            output_dir: dir.clone(),
            base_name: "multi".to_owned(),
        };
        let report = render_offline(&mut engine, &cfg, |_| {});
        assert!(
            report.is_ok(),
            "render_offline failed for rack={rack_arg}: {report:?}"
        );
        if let Ok(rep) = report {
            assert_eq!(rep.files.len(), 1);
            let stem_path = &rep.files[0];
            let fname = stem_path.file_name().and_then(|s| s.to_str()).unwrap_or("");
            assert_eq!(fname, expected_name);
            let decoded = decode_audio_file(stem_path);
            assert!(decoded.is_ok());
            if let Ok(audio) = decoded {
                let win = audio.left.len().min(tone_len);
                let slice = &audio.left[..win];
                let want_mag = tone_magnitude(slice, want_hz, sr);
                let reject_mag = tone_magnitude(slice, reject_hz, sr);
                assert!(
                    want_mag > 0.05 && want_mag > reject_mag * 20.0,
                    "rack={rack_arg}: expected {want_hz}Hz ({want_mag}) >> {reject_hz}Hz ({reject_mag})"
                );
            }
        }
    }

    // Empty track_mask (0) must fall back cleanly to `<base_name>-master.wav`.
    let fallback_cfg = OfflineRenderConfig {
        mode: OfflineRenderMode::PerTrackStems {
            rack: 7,
            track_mask: 0,
        },
        bit_depth: OfflineWavBitDepth::Pcm16Tpdf,
        tail_mode: RenderTailMode::Cut,
        normalize: true,
        bars: 1,
        sample_rate: 44_100,
        output_dir: dir.clone(),
        base_name: "empty_mask".to_owned(),
    };
    let fallback_rep = render_offline(&mut engine, &fallback_cfg, |_| {});
    assert!(fallback_rep.is_ok(), "empty track_mask fallback failed");
    if let Ok(rep) = fallback_rep {
        assert_eq!(rep.files.len(), 1);
        let fname = rep.files[0]
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        assert_eq!(fname, "empty_mask-master.wav");
        assert!(rep.files[0].exists());
    }

    let _ = fs::remove_dir_all(&dir);
}
