//! Convergence C9 behavioral regression suite (`W1-B-01`, `W1-B-02`, `W1-B-03`, `W1-C-01`).
//!
//! - `w1_b01_flac_42byte_huge_total_samples_does_not_oom`:
//!   Feeds a 42-byte RFC 9639 FLAC (`fLaC` + 38-byte `STREAMINFO` claiming
//!   `total_samples = 79_380_000`) to `decode_flac_bytes` and `decode_audio_bytes`,
//!   verifying fast (`< 50 ms`) clean completion without preallocating `635 MiB`.
//! - `w1_b02_disk_streamer_concurrent_seek_preserves_lr_stereo_alignment`:
//!   Streams a real stereo WAV where `L[i] == R[i]` for every frame while hammering
//!   concurrent `rearm_for_voice_rt` / `seek_frame` and `read_stereo_block` across
//!   200 iterations, verifying zero L/R stereo desynchronization.
//! - `w1_b03_xy_fx_out_of_range_track_no_shift_overflow_panic`:
//!   Sends `RtCommand::SetXyFx` with out-of-range `XyFxTarget::Track` indices
//!   (`track: 16` and `track: 255`) into an active `AudioEngine::process_block()`
//!   loop, verifying zero shift-overflow panics and finite audio output.
//! - `w1_c01_machine_prefs_store_caps_file_size_and_rejects_symlinks_and_dev_paths`:
//!   Exercises `MachinePrefsStore::{save_atomic, load_from_file}` against an oversized
//!   (`> 65_536` bytes) file, `/dev/null`, `..` traversal, direct file symlink, and
//!   symlinked ancestor directory, plus a valid round-trip save/load.

use std::fs;
use std::io;
use std::path::Path;
use std::time::{Duration, Instant};

use sp16_audio::sample_io::{decode_audio_bytes, decode_flac_bytes, WavBitDepth, WavFileWriter};
use sp16_audio::{AudioEngine, DiskStreamSource, DiskStreamer, RtCommand};
use sp16_core::{RackId, TrackId, XyFxParams, XyFxTarget};
use sp16_model::prefs::{MachinePrefsStore, MAX_PREFS_FILE_BYTES};

#[test]
fn w1_b01_flac_42byte_huge_total_samples_does_not_oom() {
    // Construct a valid 42-byte FLAC header:
    // 4-byte "fLaC" magic + 4-byte LAST_METADATA_BLOCK/STREAMINFO header (len=34) + 34-byte payload.
    let mut flac = Vec::with_capacity(42);
    flac.extend_from_slice(b"fLaC");
    // is_last = 1 (0x80), block_type = 0 (STREAMINFO), length = 34 (0x000022).
    flac.extend_from_slice(&[0x80, 0x00, 0x00, 0x22]);
    // min_block_size = 4096, max_block_size = 4096
    flac.extend_from_slice(&4096u16.to_be_bytes());
    flac.extend_from_slice(&4096u16.to_be_bytes());
    // min_frame_size = 0 (24-bit), max_frame_size = 0 (24-bit)
    flac.extend_from_slice(&[0u8; 6]);
    // Packed 64-bit STREAMINFO field:
    // sample_rate = 44_100 (20 bits), channels = 2 -> (2 - 1 = 1, 3 bits),
    // bps = 16 -> (16 - 1 = 15, 5 bits), total_samples = 79_380_000 (36 bits).
    let sample_rate: u64 = 44_100;
    let channels_minus_1: u64 = 1;
    let bps_minus_1: u64 = 15;
    let total_samples: u64 = 79_380_000;
    let packed: u64 =
        (sample_rate << 44) | (channels_minus_1 << 41) | (bps_minus_1 << 36) | total_samples;
    flac.extend_from_slice(&packed.to_be_bytes());
    // 16-byte MD5 signature
    flac.extend_from_slice(&[0u8; 16]);

    assert_eq!(flac.len(), 42, "FLAC payload must be exactly 42 bytes");

    let start_flac = Instant::now();
    let res_flac = decode_flac_bytes(&flac);
    let elapsed_flac = start_flac.elapsed();
    assert!(
        elapsed_flac < Duration::from_millis(50),
        "decode_flac_bytes took {elapsed_flac:?}, expected < 50 ms"
    );
    if let Ok(decoded) = res_flac {
        assert_eq!(
            decoded.frame_count(),
            0,
            "header-only 42-byte FLAC must decode 0 frames"
        );
    }

    let start_auto = Instant::now();
    let res_auto = decode_audio_bytes(&flac);
    let elapsed_auto = start_auto.elapsed();
    assert!(
        elapsed_auto < Duration::from_millis(50),
        "decode_audio_bytes took {elapsed_auto:?}, expected < 50 ms"
    );
    if let Ok(decoded) = res_auto {
        assert_eq!(
            decoded.frame_count(),
            0,
            "header-only 42-byte FLAC via decode_audio_bytes must decode 0 frames"
        );
    }
}

#[test]
fn w1_b02_disk_streamer_concurrent_seek_preserves_lr_stereo_alignment() {
    const TOTAL_FRAMES: usize = 65_536;
    const RING_FRAMES: usize = 4_096;
    const BLOCK_LEN: usize = 64;
    const ITERATIONS: usize = 200;

    let pid = std::process::id();
    let temp_dir = std::env::temp_dir().join(format!("sp16_c9_disk_streamer_lr_{pid}"));
    let _ = fs::remove_dir_all(&temp_dir);
    assert!(
        fs::create_dir_all(&temp_dir).is_ok(),
        "failed to create temp dir"
    );
    let wav_path = temp_dir.join("stereo_ramp_eq.wav");

    // Write a real stereo WAV where L[i] == R[i] with a strictly non-zero monotonically varying ramp.
    let writer_res = WavFileWriter::create(&wav_path, 44_100, WavBitDepth::Float32);
    assert!(writer_res.is_ok(), "failed to create stereo WAV");
    if let Ok(mut writer) = writer_res {
        let mut ramp = [0.0f32; 1024];
        for chunk_start in (0..TOTAL_FRAMES).step_by(ramp.len()) {
            let n = (TOTAL_FRAMES - chunk_start).min(ramp.len());
            for (offset, slot) in ramp[..n].iter_mut().enumerate() {
                let frame_idx = chunk_start + offset;
                // Monotonic strictly positive ramp in [0.05, 0.95] so every frame has a unique non-zero signature.
                *slot = 0.05 + 0.90 * ((frame_idx as f32) / (TOTAL_FRAMES as f32));
            }
            assert!(
                writer.write_stereo_block(&ramp[..n], &ramp[..n]).is_ok(),
                "failed to write WAV chunk at {chunk_start}"
            );
        }
        assert!(writer.finalize().is_ok(), "failed to finalize stereo WAV");
    }

    let streamer_res = DiskStreamer::spawn(DiskStreamSource::FilePath(wav_path), RING_FRAMES);
    assert!(
        streamer_res.is_ok(),
        "failed to spawn DiskStreamer: {streamer_res:?}"
    );
    if let Ok(streamer) = streamer_res {
        assert!(
            streamer.is_file_backed_streaming(),
            "WAV DiskStreamer must use true chunked file-backed streaming"
        );
        streamer.start(true);

        let mut out_l = [0.0f32; BLOCK_LEN];
        let mut out_r = [0.0f32; BLOCK_LEN];
        let mut total_nonzero_blocks = 0usize;

        for iter in 0..ITERATIONS {
            let target = ((iter * 257) + 13) % (TOTAL_FRAMES - 1024);
            if iter % 2 == 0 {
                streamer.rearm_for_voice_rt(target, true);
            } else {
                streamer.seek_frame(target);
            }

            // Hammer read_stereo_block immediately while Core 1 is processing the seek,
            // then continue until at least one non-zero block converges after the seek.
            let mut converged_nonzero = false;
            let deadline = Instant::now() + Duration::from_secs(2);
            while Instant::now() < deadline {
                let n = streamer.read_stereo_block(&mut out_l, &mut out_r);
                for k in 0..BLOCK_LEN {
                    assert!(
                        out_l[k].is_finite() && out_r[k].is_finite(),
                        "non-finite sample at iter={iter}, k={k}: l={}, r={}",
                        out_l[k],
                        out_r[k]
                    );
                    assert_eq!(
                        out_l[k].to_bits(),
                        out_r[k].to_bits(),
                        "L/R stereo desync at iter={iter}, target={target}, k={k}: l={} != r={}",
                        out_l[k],
                        out_r[k]
                    );
                }
                if n > 0 && out_l[..n].iter().any(|&s| s.abs() > 1e-4) {
                    converged_nonzero = true;
                    total_nonzero_blocks += 1;
                    break;
                }
                std::thread::yield_now();
            }

            assert!(
                converged_nonzero,
                "DiskStreamer did not converge with non-zero frames at iter={iter}, target={target}"
            );
        }

        assert_eq!(
            total_nonzero_blocks, ITERATIONS,
            "expected every seek iteration to yield aligned non-zero stereo frames"
        );
        streamer.stop();
    }

    let _ = fs::remove_dir_all(&temp_dir);
}

#[test]
fn w1_b03_xy_fx_out_of_range_track_no_shift_overflow_panic() {
    let mut engine = AudioEngine::new();
    let rack0 = RackId::ZERO;
    let track0 = TrackId::from_const(0);

    // Load a non-silent tone onto rack 0 / track 0 so rack 0 actively executes the XY FX routing branch.
    let tone: Vec<f32> = (0..1024)
        .map(|i| 0.4 * ((i as f32) * core::f32::consts::TAU / 32.0).sin())
        .collect();
    assert!(
        engine.load_track_sample_mono(rack0, track0, &tone).is_ok(),
        "failed to load tone sample"
    );

    let mut max_abs = 0.0f32;
    for bad_track in [16u8, 255u8] {
        assert!(engine
            .push_command(RtCommand::SetXyFx(XyFxParams {
                target: XyFxTarget::Track {
                    rack: 0,
                    track: bad_track,
                },
                touch: true,
                ..Default::default()
            }))
            .is_ok());
        assert!(engine
            .push_command(RtCommand::TriggerTrack {
                rack: rack0,
                track: track0,
                velocity: 120,
                pitch_semitones: 0,
                sample_offset: 0,
            })
            .is_ok());

        for block_idx in 0..8 {
            let out = engine.process_block();
            for (&l, &r) in out.main_l.iter().zip(out.main_r.iter()) {
                assert!(
                    l.is_finite() && r.is_finite(),
                    "non-finite output for track={bad_track} at block={block_idx}: l={l}, r={r}"
                );
                max_abs = max_abs.max(l.abs()).max(r.abs());
            }
        }
    }

    assert!(
        max_abs > 1e-3,
        "expected audible finite audio output while exercising out-of-range XY FX track target, got peak={max_abs}"
    );
}

#[test]
fn w1_c01_machine_prefs_store_caps_file_size_and_rejects_symlinks_and_dev_paths() {
    let pid = std::process::id();
    let base = std::env::temp_dir().join(format!("sp16_c9_prefs_regress_{pid}"));
    let _ = fs::remove_dir_all(&base);
    assert!(fs::create_dir_all(&base).is_ok(), "failed to create base");

    let mut store = MachinePrefsStore::new();
    store.set("theme", "amber");
    store.set_list("recent_projects", ["alpha.sixteen", "beta.sixteen"]);

    // 1. Oversized file (> 65_536 bytes) must be rejected on load with InvalidData.
    let oversized_path = base.join("oversized.cbor");
    let oversized_payload = vec![0xA0u8; (MAX_PREFS_FILE_BYTES as usize) + 1];
    assert!(
        fs::write(&oversized_path, &oversized_payload).is_ok(),
        "failed to write oversized file"
    );
    let oversized_err = MachinePrefsStore::load_from_file(&oversized_path);
    assert!(oversized_err.is_err(), "oversized prefs file must fail");
    if let Err(err) = oversized_err {
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    // 2. /dev/null and `..` path traversal must be rejected for both save_atomic and load_from_file.
    let traversal_abs = base.join("..").join("escape_c9_prefs.cbor");
    for forbidden in [
        Path::new("/dev/null"),
        Path::new("../escape_c9_prefs.cbor"),
        traversal_abs.as_path(),
    ] {
        let save_res = store.save_atomic(forbidden);
        assert!(save_res.is_err(), "save_atomic must reject {forbidden:?}");
        if let Err(err) = save_res {
            assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        }

        let load_res = MachinePrefsStore::load_from_file(forbidden);
        assert!(
            load_res.is_err(),
            "load_from_file must reject {forbidden:?}"
        );
        if let Err(err) = load_res {
            assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        }
    }

    // 3. Valid round-trip save_atomic + load_from_file succeeds.
    let real_dir = base.join("real_dir");
    assert!(fs::create_dir_all(&real_dir).is_ok());
    let valid_path = real_dir.join("machine_prefs.cbor");
    assert!(
        store.save_atomic(&valid_path).is_ok(),
        "valid save_atomic should succeed"
    );
    let loaded = MachinePrefsStore::load_from_file(&valid_path);
    assert!(loaded.is_ok(), "valid load_from_file should succeed");
    if let Ok(loaded_store) = loaded {
        assert_eq!(loaded_store.get("theme"), Some("amber"));
        assert_eq!(
            loaded_store.get_list("recent_projects"),
            Some(vec![
                "alpha.sixteen".to_string(),
                "beta.sixteen".to_string()
            ])
        );
    }

    // 4. Direct symlinked file and symlinked ancestor directory must be rejected.
    #[cfg(unix)]
    {
        let link_file = base.join("link_prefs.cbor");
        assert!(std::os::unix::fs::symlink(&valid_path, &link_file).is_ok());
        assert!(
            store.save_atomic(&link_file).is_err(),
            "save_atomic must reject symlinked file"
        );
        assert!(
            MachinePrefsStore::load_from_file(&link_file).is_err(),
            "load_from_file must reject symlinked file"
        );

        let link_dir = base.join("link_dir");
        assert!(std::os::unix::fs::symlink(&real_dir, &link_dir).is_ok());
        let via_link_dir = link_dir.join("machine_prefs.cbor");
        assert!(
            store.save_atomic(&via_link_dir).is_err(),
            "save_atomic must reject symlinked ancestor dir"
        );
        assert!(
            MachinePrefsStore::load_from_file(&via_link_dir).is_err(),
            "load_from_file must reject symlinked ancestor dir"
        );
    }

    let _ = fs::remove_dir_all(&base);
}
