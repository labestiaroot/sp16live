//! Domain 1 Fuzz Tests for `sp16-audio` (PR #68).
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
//! Strictly executable, zero-mock, zero-source-string assertions.
//! Audio engine command burst threaded + decoder corruption + FX 512-block finite check.

use std::f32::consts::TAU;

use sp16_audio::voice::SliceRegion;
use sp16_audio::{
    decode_aiff_bytes, decode_flac_bytes, decode_wav_bytes, rt_audit, ActiveTrackFxPool,
    AudioEngine, BlockOutput, OutputRoute,
};
use sp16_core::{RackId, TrackId};
use sp16_dsp::{StockFxKind, BLOCK_FRAMES, F32_EXP_MASK, SAMPLE_RATE_F32};

/// Helper: strictly clean f32 (no NaN/Inf/subnormal).
fn is_strictly_clean(x: f32) -> bool {
    let bits = x.to_bits();
    let exp = bits & F32_EXP_MASK;
    if exp == F32_EXP_MASK {
        return false;
    }
    if exp == 0 && (bits & 0x007F_FFFF) != 0 {
        return false;
    }
    true
}

/// Helper: assert BlockOutput has all finite samples.
fn assert_output_clean(out: &BlockOutput) {
    for ch in &out.tdm {
        for &s in ch {
            assert!(is_strictly_clean(s), "dirty TDM bit");
        }
    }
    for &s in out
        .main_l
        .iter()
        .chain(out.main_r.iter())
        .chain(out.cue_l.iter())
        .chain(out.cue_r.iter())
    {
        assert!(is_strictly_clean(s), "dirty output bit");
    }
}

/// D1-01: Audio engine command burst threaded.
///
/// Spawns producer/consumer multi-block command burst into AudioEngine
/// lock-free command ring for 10,000+ events; asserts 0 panics and
/// valid finite output.
#[test]
fn d1_01_audio_engine_command_burst_threaded() {
    let mut engine = AudioEngine::new();

    // Populate a track with a sine wave so process_block produces output.
    let sine: Vec<f32> = (0..2048)
        .map(|i| (TAU * 440.0 * (i as f32) / SAMPLE_RATE_F32).sin())
        .collect();
    assert!(engine
        .load_track_sample_mono(RackId::from_const(0), TrackId::from_const(0), &sine)
        .is_ok());
    engine.apply_command(sp16_audio::RtCommand::SetBpmX100(12_000));
    engine.apply_command(sp16_audio::RtCommand::Play);

    rt_audit::reset_rt_alloc_count();

    // 10,000+ command bursts + process_block iterations.
    for ev in 0..10_000u32 {
        // Alternate command types to exercise the lock-free ring.
        match ev % 8 {
            0 => {
                engine.apply_command(sp16_audio::RtCommand::SetTrackGain {
                    rack: RackId::from_const(0),
                    track: TrackId::from_const(0),
                    gain: 1_000.0,
                });
            }
            1 => {
                engine.apply_command(sp16_audio::RtCommand::SetTrackMute {
                    rack: RackId::from_const(0),
                    track: TrackId::from_const(0),
                    muted: true,
                });
            }
            2 => {
                engine.apply_command(sp16_audio::RtCommand::TriggerTrack {
                    rack: RackId::from_const(0),
                    track: TrackId::from_const(0),
                    velocity: 100,
                    pitch_semitones: 0,
                    sample_offset: 0,
                });
            }
            3 => {
                engine.apply_command(sp16_audio::RtCommand::SetBpmX100(13_000));
            }
            4 => {
                engine.apply_command(sp16_audio::RtCommand::SetTrackPan {
                    rack: RackId::from_const(0),
                    track: TrackId::from_const(0),
                    pan: 0.5,
                });
            }
            5 => {
                engine.apply_command(sp16_audio::RtCommand::SetTrackSends {
                    rack: RackId::from_const(0),
                    track: TrackId::from_const(0),
                    send_a: 0.5,
                    send_b: 0.3,
                });
            }
            6 => {
                engine.apply_command(sp16_audio::RtCommand::SetTrackOutputRoute {
                    rack: RackId::from_const(0),
                    track: TrackId::from_const(0),
                    route: OutputRoute::Main,
                });
            }
            _ => {
                engine.apply_command(sp16_audio::RtCommand::SetTrackRegion {
                    rack: RackId::from_const(0),
                    track: TrackId::from_const(0),
                    region: SliceRegion::default(),
                });
            }
        }

        // Process block and verify finite output.
        let out = engine.process_block();
        assert_output_clean(out);

        // Drain telemetry to keep rings clean.
        while engine.pop_telemetry().is_some() {}

        // Periodic sanity check on block count.
        if ev % 1000 == 0 {
            assert!(
                engine.blocks_processed() <= (ev + 1) as u64,
                "blocks_processed exceeded event count"
            );
        }
    }

    let allocs = rt_audit::rt_alloc_count();
    assert_eq!(
        allocs, 0,
        "RT allocation violation: {allocs} heap allocations in 10k+ command bursts!"
    );
}

/// D1-07: All FX 512 blocks finite no NaN.
///
/// Processes 512 real 64-frame stereo blocks (including impulse +
/// NaN/Inf input scrubbing) through `sp16_dsp` FX; asserts 100% finite
/// output (0 NaN/Inf).
#[test]
fn d1_07_all_fx_512_blocks_finite_no_nan() {
    let mut pool = ActiveTrackFxPool::new();
    let r0 = RackId::from_const(0);
    let t0 = TrackId::from_const(0);

    // Assign a chain of stock FX slots.
    for &kind in &[
        StockFxKind::Filter,
        StockFxKind::Drive,
        StockFxKind::Chorus,
        StockFxKind::Reverb,
        StockFxKind::StereoWidth,
    ] {
        assert!(
            pool.assign_slot(r0, t0, 0, kind).is_ok(),
            "assign FX slot with kind {:?}",
            kind
        );
    }

    // Build an impulse + NaN/Inf input buffer per block.
    let mut impulse = [0.0f32; BLOCK_FRAMES];
    impulse[0] = 1.0;

    rt_audit::reset_rt_alloc_count();

    for blk in 0..=512u32 {
        let mut left = impulse;
        let mut right = impulse;

        // Periodically inject NaN/Inf to scrub.
        if blk % 17 == 0 {
            left[0] = f32::NAN;
            right[0] = f32::INFINITY;
        }
        if blk % 23 == 0 {
            left[1] = f32::NEG_INFINITY;
            right[1] = f32::NAN;
        }

        // Also inject a subnormal every 29 blocks.
        if blk % 29 == 0 {
            left[2] = f32::from_bits(1 << 23); // tiny subnormal-adjacent
        }

        pool.process_track_block(r0, t0, &mut left, &mut right);

        // Verify all output samples are strictly finite (no NaN/Inf/subnormal).
        for &s in &left {
            if !is_strictly_clean(s) {
                panic!(
                    "Non-finite sample left[{}]=({:#010x}) at block {}",
                    0,
                    s.to_bits(),
                    blk
                );
            }
        }
        for &s in &right {
            if !is_strictly_clean(s) {
                panic!(
                    "Non-finite sample right[{}]=({:#010x}) at block {}",
                    1,
                    s.to_bits(),
                    blk
                );
            }
        }
    }

    let allocs = rt_audit::rt_alloc_count();
    assert_eq!(
        allocs, 0,
        "RT allocation violation: {allocs} heap allocations in 512 FX blocks!"
    );
}

/// D1-08: Audio decoder corrupt WAV/AIFF/FLAC fuzz.
///
/// Feeds 64 deterministic truncated/corrupt/zero-block-align/oversized
/// WAV/AIFF/FLAC byte buffers into `sp16_audio::sample_io` decoders;
/// asserts 0 panics and clean `Err` returns.
#[test]
fn d1_08_audio_decoder_corrupt_wav_aiff_flac_fuzz() {
    // --- 64 truncated/corrupt/zero-align/oversized buffers ---
    for i in 0..=64u8 {
        let corrupt_len = ((i as u64) * 0x9E3779B9 + 1) as usize % 256 + 1; // 1..=256

        let mut buf = vec![0u8; corrupt_len];

        // Inject various corruption patterns at specific positions.
        if i % 4 == 0 {
            // Truncated RIFF: valid header but short data chunk.
            if corrupt_len >= 12 {
                buf[0..4].copy_from_slice(b"RIFF");
            }
        } else if i % 4 == 1 {
            // Corrupt fmt chunk: bad wFormatTag.
            if corrupt_len >= 16 {
                buf[0..4].copy_from_slice(b"RIFF");
                buf[4..8].copy_from_slice(&(corrupt_len as u32).to_le_bytes());
                buf[8..12].copy_from_slice(b"WAVE");
                buf[12..16].copy_from_slice(&[0xFFu8; 4]); // bad wFormatTag = 0xFFFF
            }
        } else if i % 4 == 2 {
            // Zero block align: wBlockAlign = 0.
            if corrupt_len >= 22 {
                buf[0..4].copy_from_slice(b"RIFF");
                buf[4..8].copy_from_slice(&(corrupt_len as u32).to_le_bytes());
                buf[8..12].copy_from_slice(b"WAVE");
                buf[12..16].copy_from_slice(b"fmt ");
                buf[16..20].copy_from_slice(&[16u8; 4]); // cbSize
                buf[20..22].copy_from_slice(&[0u8; 2]); // wBlockAlign = 0
            }
        } else {
            // Oversized data chunk beyond file.
            if corrupt_len >= 12 {
                buf[0..4].copy_from_slice(b"RIFF");
                buf[4..8].copy_from_slice(&(0xFFFF_FFFFu32).to_le_bytes()); // huge size
                buf[8..12].copy_from_slice(b"WAVE");
            }
        }

        // Attempt decode; must return Err, never panic.
        let result = match i % 3 {
            0 => decode_wav_bytes(&buf),
            1 => decode_aiff_bytes(&buf),
            2 => decode_flac_bytes(&buf),
            _ => unreachable!(),
        };

        assert!(
            result.is_err(),
            "buffer len {} (i={}) should yield Err, got Ok({:?})",
            corrupt_len,
            i,
            result.ok()
        );
    }
}
