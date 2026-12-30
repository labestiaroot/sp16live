use std::f32::consts::TAU;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use sp16_audio::{
    decode_audio_file, encode_wav_stereo_bytes, render_offline, track_fx_target, AudioEngine,
    AudioEngineError, ClapGainFx, ClapSlotRuntime, DiskStreamSource, DiskStreamer,
    OfflineRenderConfig, OfflineRenderMode, OfflineWavBitDepth, RenderTailMode, RetiredObject,
    SampleBuffer, WavBitDepth, MAX_CLAP_SLOTS,
};
use sp16_core::{RackId, StepIdx, TrackId};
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
