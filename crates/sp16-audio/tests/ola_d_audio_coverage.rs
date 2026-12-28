#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use sp16_audio::fork_join::{FnForkJoinTask, ForkJoinPool, FORK_THRESHOLD};
use sp16_audio::governor::{BudgetGovernorState, DspBudgetGovernor};
use sp16_audio::live_sampler::{
    LiveSampler, LiveSamplerSource, LiveSamplerState, DEFAULT_PRE_ROLL_FRAMES,
};
use sp16_audio::offline_render::{
    render_offline, OfflineRenderConfig, OfflineRenderMode, RenderTailMode, WavBitDepth,
};
use sp16_audio::router::{
    BlockOutput, OutputRoute, OutputRouter, TDM_CHANNELS, TDM_SLOT_MAIN_L, TDM_SLOT_MAIN_R,
    TDM_SLOT_OUT34_L, TDM_SLOT_OUT34_R, TDM_SLOT_OUT56_L, TDM_SLOT_OUT56_R, TDM_SLOT_OUT78_L,
    TDM_SLOT_OUT78_R,
};
use sp16_audio::rt_ring::RtRing;
use sp16_audio::AudioEngine;
use sp16_core::{RackId, TrackId};
use sp16_dsp::BLOCK_FRAMES;

fn temp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("sp16_ola_d_{tag}_{}_{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn block_with_value(v: f32) -> [f32; BLOCK_FRAMES] {
    [v; BLOCK_FRAMES]
}

fn assert_all_eq(buf: &[f32; BLOCK_FRAMES], expected: f32) {
    for (i, &s) in buf.iter().enumerate() {
        assert!(
            (s - expected).abs() < 1e-6,
            "idx {i}: got {s} expected {expected}"
        );
    }
}

#[allow(dead_code)]
fn assert_all_near(buf: &[f32; BLOCK_FRAMES], expected: f32, tol: f32) {
    for (i, &s) in buf.iter().enumerate() {
        assert!(
            (s - expected).abs() <= tol,
            "idx {i}: got {s} expected {expected} tol {tol}"
        );
    }
}

#[test]
fn router_output_route_mapping_and_tdm_slots() {
    assert_eq!(OutputRoute::from_u8(0), OutputRoute::Main);
    assert_eq!(OutputRoute::from_u8(1), OutputRoute::Out12);
    assert_eq!(OutputRoute::from_u8(2), OutputRoute::Out34);
    assert_eq!(OutputRoute::from_u8(3), OutputRoute::Out56);
    assert_eq!(OutputRoute::from_u8(4), OutputRoute::Out78);
    assert_eq!(OutputRoute::from_u8(5), OutputRoute::Cue);
    assert_eq!(OutputRoute::from_u8(99), OutputRoute::Main);

    assert_eq!(
        OutputRoute::Main.tdm_slot_pair(),
        Some((TDM_SLOT_MAIN_L, TDM_SLOT_MAIN_R))
    );
    assert_eq!(
        OutputRoute::Out12.tdm_slot_pair(),
        Some((TDM_SLOT_MAIN_L, TDM_SLOT_MAIN_R))
    );
    assert_eq!(
        OutputRoute::Out34.tdm_slot_pair(),
        Some((TDM_SLOT_OUT34_L, TDM_SLOT_OUT34_R))
    );
    assert_eq!(
        OutputRoute::Out56.tdm_slot_pair(),
        Some((TDM_SLOT_OUT56_L, TDM_SLOT_OUT56_R))
    );
    assert_eq!(
        OutputRoute::Out78.tdm_slot_pair(),
        Some((TDM_SLOT_OUT78_L, TDM_SLOT_OUT78_R))
    );
    assert_eq!(OutputRoute::Cue.tdm_slot_pair(), None);
    assert_eq!(OutputRoute::ALL.len(), 6);
}

#[test]
fn router_routes_all_destinations_and_cue_isolated() {
    let rack = RackId::from_const(0);
    let track = TrackId::from_const(0);
    let src_l = block_with_value(0.25);
    let src_r = block_with_value(-0.5);

    let cases = [
        // Main routes to rack bus (rack_l/r), not direct TDM/main monitor buffers.
        (
            OutputRoute::Main,
            (TDM_SLOT_MAIN_L, TDM_SLOT_MAIN_R),
            false,
            false,
        ),
        (
            OutputRoute::Out12,
            (TDM_SLOT_MAIN_L, TDM_SLOT_MAIN_R),
            true,
            false,
        ),
        (
            OutputRoute::Out34,
            (TDM_SLOT_OUT34_L, TDM_SLOT_OUT34_R),
            false,
            false,
        ),
        (
            OutputRoute::Out56,
            (TDM_SLOT_OUT56_L, TDM_SLOT_OUT56_R),
            false,
            false,
        ),
        (
            OutputRoute::Out78,
            (TDM_SLOT_OUT78_L, TDM_SLOT_OUT78_R),
            false,
            false,
        ),
        (
            OutputRoute::Cue,
            (TDM_SLOT_MAIN_L, TDM_SLOT_MAIN_R),
            false,
            true,
        ),
    ];

    for (route, pair, touches_main, touches_cue) in cases {
        let mut router = OutputRouter::new();
        let mut out = BlockOutput::silent();
        let mut rack_l = [0.0f32; BLOCK_FRAMES];
        let mut rack_r = [0.0f32; BLOCK_FRAMES];
        router.set_route(rack, track, route);
        // settle fade for deterministic single-destination assertion
        router.reset_fades();
        router.route_track_block(
            rack,
            track,
            (&src_l, &src_r),
            (&mut rack_l, &mut rack_r),
            &mut out,
        );

        if route == OutputRoute::Main {
            assert_all_eq(&rack_l, 0.25);
            assert_all_eq(&rack_r, -0.5);
            assert_all_eq(&out.tdm[pair.0], 0.0);
            assert_all_eq(&out.tdm[pair.1], 0.0);
            assert_all_eq(&out.main_l, 0.0);
        } else {
            assert_all_eq(
                &out.tdm[pair.0],
                if route == OutputRoute::Cue { 0.0 } else { 0.25 },
            );
            assert_all_eq(
                &out.tdm[pair.1],
                if route == OutputRoute::Cue { 0.0 } else { -0.5 },
            );
            assert_all_eq(&rack_l, 0.0);
            assert_all_eq(&rack_r, 0.0);
        }

        if touches_main {
            assert_all_eq(&out.main_l, 0.25);
            assert_all_eq(&out.main_r, -0.5);
        } else {
            assert_all_eq(&out.main_l, 0.0);
            assert_all_eq(&out.main_r, 0.0);
        }
        if touches_cue {
            assert_all_eq(&out.cue_l, 0.25);
            assert_all_eq(&out.cue_r, -0.5);
        } else {
            assert_all_eq(&out.cue_l, 0.0);
            assert_all_eq(&out.cue_r, 0.0);
        }
    }
}

#[test]
fn router_fade_pan_and_gain_clamp_behavior() {
    let rack = RackId::from_const(1);
    let track = TrackId::from_const(2);
    let mut router = OutputRouter::new();
    let src_l = block_with_value(1.0);
    let src_r = block_with_value(-1.0);

    // Start on Main then switch to Out34 -> should crossfade (no hard jump, energy moves).
    let mut out = BlockOutput::silent();
    let mut rack_l = [0.0f32; BLOCK_FRAMES];
    let mut rack_r = [0.0f32; BLOCK_FRAMES];
    router.reset_fades();
    router.route_track_block(
        rack,
        track,
        (&src_l, &src_r),
        (&mut rack_l, &mut rack_r),
        &mut out,
    );
    assert_all_eq(&rack_l, 1.0);

    router.set_route(rack, track, OutputRoute::Out34);
    assert!(router.is_fading(rack, track));
    let mut out2 = BlockOutput::silent();
    let mut rack2_l = [0.0f32; BLOCK_FRAMES];
    let mut rack2_r = [0.0f32; BLOCK_FRAMES];
    router.route_track_block(
        rack,
        track,
        (&src_l, &src_r),
        (&mut rack2_l, &mut rack2_r),
        &mut out2,
    );
    // During fade both destinations receive some signal and are finite/clamped-safe.
    let main_energy: f32 = rack2_l.iter().map(|v| v.abs()).sum();
    let out34_energy: f32 = out2.tdm[TDM_SLOT_OUT34_L].iter().map(|v| v.abs()).sum();
    assert!(main_energy > 0.0, "main should retain some fading energy");
    assert!(
        out34_energy > 0.0,
        "out34 should receive some fading energy"
    );
    for s in rack2_l.iter().chain(out2.tdm[TDM_SLOT_OUT34_L].iter()) {
        assert!(s.is_finite());
        assert!(*s <= 1.0 && *s >= -1.0);
    }

    // Pan/gain clamp + NaN scrub: extreme values must not leak NaN/Inf.
    let mut router2 = OutputRouter::new();
    let mut out3 = BlockOutput::silent();
    let mut rack3_l = [0.0f32; BLOCK_FRAMES];
    let mut rack3_r = [0.0f32; BLOCK_FRAMES];
    let bad_l = [f32::NAN; BLOCK_FRAMES];
    let bad_r = [f32::INFINITY; BLOCK_FRAMES];
    router2.set_route(rack, track, OutputRoute::Main);
    router2.reset_fades();
    router2.route_track_block(
        rack,
        track,
        (&bad_l, &bad_r),
        (&mut rack3_l, &mut rack3_r),
        &mut out3,
    );
    for s in rack3_l.iter().chain(rack3_r.iter()) {
        assert!(s.is_finite(), "router must scrub non-finite to finite");
        assert_eq!(*s, 0.0);
    }

    // Mute/solo-like isolation by routing: only routed track contributes.
    let mut router3 = OutputRouter::new();
    let mut out4 = BlockOutput::silent();
    let mut rack4_l = [0.0f32; BLOCK_FRAMES];
    let mut rack4_r = [0.0f32; BLOCK_FRAMES];
    let t_muted = TrackId::from_const(3);
    router3.set_route(rack, track, OutputRoute::Out56);
    router3.set_route(rack, t_muted, OutputRoute::Main); // different route, no Out56 contribution
    router3.reset_fades();
    router3.route_track_block(
        rack,
        track,
        (&src_l, &src_r),
        (&mut rack4_l, &mut rack4_r),
        &mut out4,
    );
    router3.route_track_block(
        rack,
        t_muted,
        (&block_with_value(0.0), &block_with_value(0.0)),
        (&mut rack4_l, &mut rack4_r),
        &mut out4,
    );
    assert_all_eq(&out4.tdm[TDM_SLOT_OUT56_L], 1.0);
    assert_all_eq(&out4.tdm[TDM_SLOT_OUT56_R], -1.0);
    // main bus got only silence from "muted" (zero) track
    assert_all_eq(&rack4_l, 0.0);
}

#[test]
fn router_block_output_scrub_clear_and_interleave() {
    let mut out = BlockOutput::silent();
    out.tdm[TDM_SLOT_MAIN_L][0] = f32::NAN;
    out.main_r[1] = f32::INFINITY;
    out.cue_l[2] = f32::NEG_INFINITY;
    out.p6_send_r[3] = f32::from_bits(0x0000_0001); // subnormal
    let scrubbed = out.scrub_all();
    // scrub_non_finite_block counts NaN/Inf scrubbed (not subnormals): NaN + Inf + -Inf = 3.
    assert_eq!(scrubbed, 3);
    for ch in &out.tdm {
        for &s in ch {
            assert!(s.is_finite());
            // Scrubbed output is either normal or canonical +0.0.
            assert!(s == 0.0 || (s.to_bits() & 0x7F80_0000) != 0);
        }
    }
    out.main_l = block_with_value(0.75);
    out.main_r = block_with_value(-0.25);
    let mut interleaved = [0.0f32; BLOCK_FRAMES * 2];
    out.copy_main_interleaved(&mut interleaved);
    assert_eq!(interleaved[0], 0.75);
    assert_eq!(interleaved[1], -0.25);
    assert_eq!(interleaved[2], 0.75);
    assert_eq!(interleaved[3], -0.25);
    out.clear();
    assert_all_eq(&out.main_l, 0.0);
    assert_all_eq(&out.cue_r, 0.0);
    assert_eq!(out.tdm.len(), TDM_CHANNELS);
}

#[test]
fn rt_ring_spsc_basic_push_pop_wrap_and_full_empty() {
    let ring = RtRing::<u16, 4>::new();
    assert!(ring.is_empty());
    assert!(!ring.is_full());
    assert_eq!(ring.capacity(), 4);
    assert_eq!(ring.len(), 0);

    assert!(ring.try_push(10).is_ok());
    assert!(ring.try_push(11).is_ok());
    assert!(ring.try_push(12).is_ok());
    assert!(ring.try_push(13).is_ok());
    assert!(ring.is_full());
    assert_eq!(ring.try_push(14), Err(14));
    assert_eq!(ring.len(), 4);

    assert_eq!(ring.try_pop(), Some(10));
    assert_eq!(ring.try_pop(), Some(11));
    assert!(!ring.is_full());
    assert!(ring.try_push(14).is_ok());
    assert!(ring.try_push(15).is_ok());
    assert!(ring.is_full());

    // drain in order across wrap
    assert_eq!(ring.try_pop(), Some(12));
    assert_eq!(ring.try_pop(), Some(13));
    assert_eq!(ring.try_pop(), Some(14));
    assert_eq!(ring.try_pop(), Some(15));
    assert_eq!(ring.try_pop(), None);
    assert!(ring.is_empty());
}

#[test]
fn rt_ring_burst_drain_and_drop_counters_via_overflow() {
    let ring = RtRing::<u32, 8>::new();
    for i in 0..8 {
        assert!(ring.try_push(i).is_ok());
    }
    // overflow attempts
    let mut drops: u32 = 0;
    for i in 8..12 {
        if ring.try_push(i).is_err() {
            drops += 1;
        }
    }
    assert_eq!(drops, 4);
    assert_eq!(ring.len(), 8);

    let mut seen: Vec<u32> = Vec::new();
    let drained = ring.drain_up_to(5, |v| seen.push(v));
    assert_eq!(drained, 5);
    assert_eq!(seen, vec![0, 1, 2, 3, 4]);
    assert_eq!(ring.len(), 3);

    // push more after partial drain (wrap-around exercise)
    for i in 100..105 {
        let _ = ring.try_push(i);
    }
    let mut rest: Vec<u32> = Vec::new();
    let drained2 = ring.drain_up_to(16, |v| rest.push(v));
    assert_eq!(drained2, 8);
    assert_eq!(rest, vec![5, 6, 7, 100, 101, 102, 103, 104]);
    assert!(ring.is_empty());
}

#[test]
fn rt_ring_split_producer_consumer_and_zero_capacity_edges() {
    let ring = Arc::new(RtRing::<u8, 2>::new());
    let (mut p, mut c) = RtRing::split(ring);
    assert_eq!(p.capacity(), 2);
    assert_eq!(c.capacity(), 2);
    assert!(p.is_empty());
    assert!(p.try_push(1).is_ok());
    assert!(p.try_push(2).is_ok());
    assert!(p.try_push(3).is_err());
    assert_eq!(c.len(), 2);
    assert_eq!(c.try_pop(), Some(1));
    assert_eq!(c.try_pop(), Some(2));
    assert_eq!(c.try_pop(), None);

    let zero = RtRing::<u8, 0>::new();
    assert!(zero.is_empty());
    assert!(zero.is_full());
    assert_eq!(zero.capacity(), 0);
    assert_eq!(zero.try_push(9), Err(9));
    assert_eq!(zero.try_pop(), None);
}

#[test]
fn live_sampler_arm_record_commit_and_basic_transitions() {
    let mut s = LiveSampler::with_capacities(1024, 512);
    assert_eq!(s.state(), LiveSamplerState::Idle);
    assert_eq!(s.source(), LiveSamplerSource::LineIn);
    assert_eq!(s.captured_frames(), 0);

    s.set_source(LiveSamplerSource::MasterResample);
    assert_eq!(s.source(), LiveSamplerSource::MasterResample);
    s.set_threshold(0.2);
    s.set_pre_roll_frames(64);
    s.set_overdub_mix(0.5);
    s.set_nudge_frames(3);
    assert_eq!(s.nudge_frames(), 3);

    // Armed quantized waits for boundary
    s.set_source(LiveSamplerSource::LineIn);
    s.arm_quantized(Some(128));
    assert_eq!(s.state(), LiveSamplerState::ArmedQuantized);
    let silent = [0.0f32; BLOCK_FRAMES];
    s.process_block(&silent, &silent, &silent, &silent, false);
    assert_eq!(s.state(), LiveSamplerState::ArmedQuantized);
    s.process_block(&silent, &silent, &silent, &silent, true);
    assert_eq!(s.state(), LiveSamplerState::Recording);

    // feed some audio then stop
    let hot = block_with_value(0.3);
    for _ in 0..4 {
        s.process_block(&hot, &hot, &hot, &hot, false);
    }
    assert!(s.captured_frames() > 0);
    s.stop();
    assert_eq!(s.state(), LiveSamplerState::Idle);
    let buf = s.extract_sample_buffer().unwrap();
    assert!(!buf.is_empty());
    assert!(s.input_peak() >= 0.0);
}

#[test]
fn live_sampler_threshold_trigger_preroll_and_overdub_cancel() {
    let mut s = LiveSampler::with_capacities(2048, 1024);
    // Prime retro ring with a known marker signal
    let marker = block_with_value(0.05);
    let silent = [0.0f32; BLOCK_FRAMES];
    for _ in 0..4 {
        s.process_block(&marker, &marker, &silent, &silent, false);
    }
    s.set_pre_roll_frames(DEFAULT_PRE_ROLL_FRAMES.min(128));
    s.arm_threshold(0.5, Some(256));
    assert_eq!(s.state(), LiveSamplerState::ArmedThreshold);
    // below threshold stays armed
    s.process_block(&marker, &marker, &silent, &silent, false);
    assert_eq!(s.state(), LiveSamplerState::ArmedThreshold);
    // above threshold triggers recording and copies pre-roll
    let trig = block_with_value(0.8);
    s.process_block(&trig, &trig, &silent, &silent, false);
    assert_eq!(s.state(), LiveSamplerState::Recording);
    assert!(s.captured_frames() > 0);
    for _ in 0..8 {
        s.process_block(&trig, &trig, &silent, &silent, false);
    }
    s.stop();
    let captured = s.captured_frames();
    assert!(captured >= 128);

    // Overdub transition and cancel/clear
    assert!(s.start_overdub());
    assert_eq!(s.state(), LiveSamplerState::Overdubbing);
    let ov = block_with_value(0.1);
    s.process_block(&ov, &ov, &silent, &silent, false);
    s.stop(); // applies seam
    assert_eq!(s.state(), LiveSamplerState::Idle);
    let after = s.extract_sample_buffer().unwrap();
    assert_eq!(after.len(), captured);
    // values should remain finite and clamped
    for (&l, &r) in after.left().iter().zip(after.right().iter()) {
        assert!(l.is_finite() && (-1.0..=1.0).contains(&l));
        assert!(r.is_finite() && (-1.0..=1.0).contains(&r));
    }

    s.clear();
    assert_eq!(s.state(), LiveSamplerState::Idle);
    assert_eq!(s.captured_frames(), 0);
    assert!(!s.start_overdub()); // nothing to overdub
}

#[test]
fn live_sampler_loop_sync_monitor_gain_and_bpm_quantization_paths() {
    let mut s = LiveSampler::with_capacities(4096, 1024);
    // Simulate master-resample source and quantized fixed-length capture (loop-sync/quantization).
    s.set_source(LiveSamplerSource::MasterResample);
    s.arm_quantized(Some(64 * 4));
    let master = block_with_value(0.4);
    let line = block_with_value(0.0);
    // no boundary => no record
    s.process_block(&line, &line, &master, &master, false);
    assert_eq!(s.captured_frames(), 0);
    // boundary starts recording
    s.process_block(&line, &line, &master, &master, true);
    for _ in 0..3 {
        s.process_block(&line, &line, &master, &master, false);
    }
    // should auto-stop at target length
    assert_eq!(s.state(), LiveSamplerState::Idle);
    assert_eq!(s.captured_frames(), 256);

    // "monitor gain" proxy: overdub mix scales incoming contribution
    s.set_overdub_mix(0.0);
    let before = s.extract_sample_buffer().unwrap();
    let before_l = before.left().to_vec();
    assert!(s.start_overdub());
    let hot = block_with_value(1.0);
    s.process_block(&hot, &hot, &hot, &hot, false);
    s.stop();
    let after = s.extract_sample_buffer().unwrap();
    // with overdub_mix 0.0, samples should remain essentially unchanged
    for (a, b) in after.left().iter().zip(before_l.iter()).take(64) {
        assert!((*a - *b).abs() < 1e-4);
    }

    // BPM analysis path should be callable and not panic on short/constant buffers
    let mut s2 = LiveSampler::with_capacities(2048, 512);
    s2.start_recording_now(Some(512));
    let pulse = block_with_value(0.2);
    for _ in 0..8 {
        s2.process_block(&pulse, &pulse, &pulse, &pulse, false);
    }
    s2.stop();
    let _ = s2.analyze_live_bpm(); // may be None on synthetic constant signal, but must be safe
    assert!(s2.input_peak() >= 0.0);
}

#[test]
fn offline_render_master_stems_loop_tail_and_formats() {
    let dir = temp_dir("offline");
    let mut engine = AudioEngine::new();
    let rack = RackId::from_const(0);
    let track = TrackId::from_const(0);
    // 1 second of sine-ish ramp to ensure non-silent render
    let sample: Vec<f32> = (0..4410).map(|i| ((i as f32) * 0.01).sin() * 0.4).collect();
    engine.load_track_sample_mono(rack, track, &sample).unwrap();
    engine
        .push_command(sp16_audio::RtCommand::TriggerTrack {
            rack,
            track,
            velocity: 120,
            pitch_semitones: 0,
            sample_offset: 0,
        })
        .unwrap();

    // Master mix, PCM24
    let cfg = OfflineRenderConfig {
        mode: OfflineRenderMode::MasterMix,
        bit_depth: WavBitDepth::Pcm24,
        tail_mode: RenderTailMode::Cut,
        normalize: false,
        bars: 1,
        sample_rate: 44_100,
        output_dir: dir.clone(),
        base_name: "master".to_owned(),
    };
    let mut progress = 0.0f32;
    let report = render_offline(&mut engine, &cfg, |p| progress = p).unwrap();
    assert!(!report.output_paths.is_empty());
    assert!(report.frames_rendered > 0);
    assert!(progress >= 0.0);
    for p in &report.output_paths {
        assert!(p.exists());
        let meta = std::fs::metadata(p).unwrap();
        assert!(meta.len() > 44);
    }

    // Stem export per track (rack 0, track 0 only), Float32, Leave tail mode
    let cfg_stem = OfflineRenderConfig {
        mode: OfflineRenderMode::PerTrackStems {
            rack: 0,
            track_mask: 0b0000_0000_0000_0001,
        },
        bit_depth: WavBitDepth::Float32,
        tail_mode: RenderTailMode::Leave {
            max_tail_seconds: 0.1,
            silence_threshold_db: -60.0,
        },
        normalize: true,
        bars: 1,
        sample_rate: 44_100,
        output_dir: dir.clone(),
        base_name: "stem".to_owned(),
    };
    let report2 = render_offline(&mut engine, &cfg_stem, |_| {}).unwrap();
    assert_eq!(report2.output_paths.len(), 1);
    assert!(report2.output_paths[0].exists());

    // Per-rack stems mask, PCM16 with TPDF, Wrap tail mode
    let cfg_rack = OfflineRenderConfig {
        mode: OfflineRenderMode::PerRackStems(0b0000_0000_0000_0001),
        bit_depth: WavBitDepth::Pcm16Tpdf,
        tail_mode: RenderTailMode::Wrap,
        normalize: false,
        bars: 1,
        sample_rate: 48_000, // exercises resample path
        output_dir: dir.clone(),
        base_name: "rack".to_owned(),
    };
    let report3 = render_offline(&mut engine, &cfg_rack, |_| {}).unwrap();
    assert!(!report3.output_paths.is_empty());
    assert!(report3.output_paths[0].exists());

    // Loop-count behavior: more bars => more frames
    let cfg2bars = OfflineRenderConfig {
        bars: 2,
        base_name: "bars2".to_owned(),
        ..cfg.clone()
    };
    let report4 = render_offline(&mut engine, &cfg2bars, |_| {}).unwrap();
    assert!(report4.total_frames >= report.total_frames);

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn offline_render_error_and_edge_configs() {
    let dir = temp_dir("offline_err");
    let mut engine = AudioEngine::new();

    // invalid sample rate
    let bad = OfflineRenderConfig {
        sample_rate: 1,
        output_dir: dir.clone(),
        base_name: "bad".to_owned(),
        ..OfflineRenderConfig::default()
    };
    let err = render_offline(&mut engine, &bad, |_| {}).unwrap_err();
    assert!(err.contains("sample_rate"));

    // zero bars clamps to 1 (edge config) and empty engine still renders a file
    let edge = OfflineRenderConfig {
        bars: 0,
        sample_rate: 0, // defaults to 44100
        output_dir: dir.clone(),
        base_name: "edge".to_owned(),
        ..OfflineRenderConfig::default()
    };
    let report = render_offline(&mut engine, &edge, |_| {}).unwrap();
    assert_eq!(report.output_paths.len(), 1);
    assert!(report.output_paths[0].exists());

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn governor_hysteresis_warn_guard_and_nominal_recovery() {
    let mut g = DspBudgetGovernor::new();
    assert_eq!(g.state(), BudgetGovernorState::Nominal);
    assert!(g.allows_new_heavy_fx());
    assert!(!g.should_shed());

    // Drive to Warn (>=80%)
    for _ in 0..20 {
        g.observe_load_ratio(0.82);
    }
    assert_eq!(g.state(), BudgetGovernorState::Warn);
    assert!(g.allows_new_heavy_fx());
    assert!(!g.should_shed());
    assert!(g.dsp_load_pct() >= 80.0);

    // Drive to Guard (>=85%) => shedding and heavy FX blocked
    for _ in 0..20 {
        g.observe_load_ratio(0.90);
    }
    assert_eq!(g.state(), BudgetGovernorState::Guard);
    assert!(g.should_shed());
    assert!(!g.allows_new_heavy_fx());
    g.record_shed_event();
    g.record_shed_event();
    assert!(g.shed_events() >= 2);

    // Hysteresis: dropping just below warn but above recovery (<80% but >=75%) stays Guard/Warn path
    for _ in 0..20 {
        g.observe_load_ratio(0.78);
    }
    // from Guard, <80% but >=75% goes to Warn
    assert_eq!(g.state(), BudgetGovernorState::Warn);

    // Recover to Nominal strictly below 75%
    for _ in 0..40 {
        g.observe_load_ratio(0.10);
    }
    assert_eq!(g.state(), BudgetGovernorState::Nominal);
    assert!(g.allows_new_heavy_fx());
    assert!(!g.should_shed());

    // xrun counting via observe_block_us
    let mut g2 = DspBudgetGovernor::new();
    let _ = g2.observe_block_us(0.0);
    let before = g2.xrun_count();
    let _ = g2.observe_block_us(g2.budget_us() * 2.0); // over budget
    assert!(g2.xrun_count() > before);
    assert!(g2.peak_load() >= 0.0);
    g2.reset();
    assert_eq!(g2.state(), BudgetGovernorState::Nominal);
    assert_eq!(g2.xrun_count(), 0);
}

#[test]
fn fork_join_inline_vs_parallel_parity_and_threshold() {
    // Below threshold: inline only, no worker wake required
    let inline_count = Arc::new(AtomicU32::new(0));
    let task = Arc::new(FnForkJoinTask({
        let inline_count = Arc::clone(&inline_count);
        move |_rack, on_worker: bool| {
            if !on_worker {
                inline_count.fetch_add(1, Ordering::Relaxed);
            }
        }
    }));
    let pool = ForkJoinPool::new(task);
    let mask_low: u16 = 0b0000_0000_0000_0111; // 3 racks < threshold 4
    let report_low = pool.dispatch_mask(mask_low);
    assert_eq!(report_low.active_racks, 3);
    assert_eq!(report_low.worker_processed, 0);
    assert_eq!(report_low.inline_processed, 3);
    assert!(!report_low.woke_worker);
    assert_eq!(inline_count.load(Ordering::Relaxed), 3);

    // At/above threshold: may wake worker; total processed must equal active racks.
    let total = Arc::new(AtomicU32::new(0));
    let worker_seen = Arc::new(AtomicU32::new(0));
    let task2 = Arc::new(FnForkJoinTask({
        let total = Arc::clone(&total);
        let worker_seen = Arc::clone(&worker_seen);
        move |_rack, on_worker: bool| {
            total.fetch_add(1, Ordering::Relaxed);
            if on_worker {
                worker_seen.fetch_add(1, Ordering::Relaxed);
            }
        }
    }));
    let pool2 = ForkJoinPool::new(task2);
    let mask_high: u16 = 0x00FF; // 8 racks
    let report_high = pool2.dispatch_mask(mask_high);
    assert_eq!(report_high.active_racks, 8);
    assert_eq!(
        report_high.inline_processed + report_high.worker_processed,
        8
    );
    assert_eq!(total.load(Ordering::Relaxed), 8);
    // parity: every rack executed exactly once (no double-processing)
    assert_eq!(
        report_high.inline_processed + report_high.worker_processed,
        8
    );

    // threshold constant sanity (behavioral anchor)
    assert_eq!(FORK_THRESHOLD, 4);
    let stats = pool2.stats();
    assert!(stats.total_dispatches >= 1);
}

#[test]
fn sample_io_wav_roundtrip_all_depths_resample_extended80_and_writer() {
    use sp16_audio::{
        decode_aiff_bytes, decode_audio_bytes, decode_audio_file, decode_extended_80,
        decode_flac_bytes, decode_wav_bytes, encode_extended_80, encode_wav_stereo_bytes,
        flac_crc16, flac_crc8, resample_kaiser_sinc, resample_kaiser_sinc_to_44k1, WavBitDepth,
        WavFileWriter,
    };

    let frames = 256;
    let left: Vec<f32> = (0..frames)
        .map(|i| (2.0 * std::f32::consts::PI * 440.0 * (i as f32) / 44_100.0).sin() * 0.5)
        .collect();
    let right: Vec<f32> = (0..frames)
        .map(|i| (2.0 * std::f32::consts::PI * 880.0 * (i as f32) / 44_100.0).cos() * 0.35)
        .collect();

    for depth in [WavBitDepth::Pcm16, WavBitDepth::Pcm24, WavBitDepth::Float32] {
        let wav = encode_wav_stereo_bytes(&left, &right, 44_100, depth);
        let dec = decode_audio_bytes(&wav).expect("decode encoded wav");
        assert_eq!(dec.sample_rate, 44_100);
        assert_eq!(dec.left.len(), frames);
        assert_eq!(dec.right.len(), frames);
        let dec2 = decode_wav_bytes(&wav).expect("decode_wav_bytes");
        assert_eq!(dec2.left.len(), frames);
        let max_err = left
            .iter()
            .zip(dec.left.iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(max_err < 0.01, "depth={depth:?} err={max_err}");
    }

    // WavFileWriter roundtrip to temp file + decode_audio_file
    let tmp = std::env::temp_dir().join(format!("sp16_audio_cov_{}.wav", std::process::id()));
    let mut writer = WavFileWriter::create(&tmp, 44_100, WavBitDepth::Pcm24).expect("create wav");
    let written = writer
        .write_stereo_block(&left, &right)
        .expect("write stereo block");
    assert_eq!(written, frames);
    writer.finalize().expect("finalize wav");
    let from_disk = decode_audio_file(&tmp).expect("decode_audio_file");
    assert_eq!(from_disk.left.len(), frames);
    let _ = std::fs::remove_file(&tmp);

    // Resampler 48k -> 44.1k, 96k -> 44.1k, 22.05k -> 44.1k, identity 44.1k
    let r48 = resample_kaiser_sinc(&left, 48_000, 44_100);
    assert!(!r48.is_empty());
    let r96 = resample_kaiser_sinc(&left, 96_000, 44_100);
    assert!(!r96.is_empty());
    let r22 = resample_kaiser_sinc(&left, 22_050, 44_100);
    assert!(r22.len() > left.len());
    let (sl, sr) = resample_kaiser_sinc_to_44k1(&left, &right, 48_000);
    assert_eq!(sl.len(), sr.len());
    assert!(!sl.is_empty());

    // 80-bit extended float (AIFF sample rate) roundtrip
    for sr_val in [0.0, 22_050.0, 44_100.0, 48_000.0, 96_000.0] {
        let enc = encode_extended_80(sr_val);
        let dec = decode_extended_80(&enc);
        assert!((dec - sr_val).abs() < 1e-3, "sr={sr_val} dec={dec}");
    }

    // FLAC CRC helpers + error paths on malformed headers
    assert_ne!(flac_crc8(b"fLaC\x00\x00\x00\x22"), 0);
    assert_ne!(flac_crc16(b"SP16LIVE-FLAC-TEST"), 0);
    assert!(decode_audio_bytes(b"").is_err());
    assert!(decode_audio_bytes(b"NOT_AUDIO_MAGIC").is_err());
    assert!(decode_wav_bytes(b"RIFF\x00\x00\x00\x00WAVE").is_err());
    assert!(decode_aiff_bytes(b"FORM\x00\x00\x00\x00AIFF").is_err());
    assert!(decode_flac_bytes(b"fLaC\x00").is_err());
}

#[test]
fn fx_pool_delay_pool_and_studio_processors_cover_lifecycle() {
    use sp16_audio::{ActiveTrackFxPool, BusFxSlot, DelayBufferPool, FxSlotProcessor};
    use sp16_dsp::{DelayMode, FxParams, StockFxKind, StudioFxKind, TempoDivision};

    let dpool = DelayBufferPool::new(4);
    assert_eq!(dpool.capacity(), 4);
    let idx0 = dpool.acquire().expect("acquire 0");
    let idx1 = dpool.acquire().expect("acquire 1");
    assert_ne!(idx0, idx1);
    dpool.with_buffer_lockfree(idx0, |_buf| {});
    dpool.reset_all();
    dpool.release(idx0);
    dpool.release(idx1);

    // Exercise all StudioFxKind variants via FxSlotProcessor
    let mut l = [0.25f32; BLOCK_FRAMES];
    let mut r = [-0.25f32; BLOCK_FRAMES];
    for kind in [
        StudioFxKind::Eq,
        StudioFxKind::Compressor,
        StudioFxKind::Ducker,
        StudioFxKind::MultiDelay,
        StudioFxKind::MultiReverb,
        StudioFxKind::Saturator,
    ] {
        let mut proc = FxSlotProcessor::new_studio(kind);
        proc.set_eq_spectrum_enabled(true);
        proc.set_comp_lookahead_ms(2.0);
        proc.set_delay_mode(DelayMode::Tape);
        proc.sync_tempo(125.0, 0.25, true, TempoDivision::Quarter);
        proc.process_block_full(&mut l, &mut r, None, None);
        let snap = proc.visual_snapshot();
        let _ = snap;
        assert!(l.iter().all(|s| s.is_finite()));
        assert!(r.iter().all(|s| s.is_finite()));
    }

    // ActiveTrackFxPool & BusFxSlot
    let mut tpool = ActiveTrackFxPool::with_delay_buffer_count(4);
    tpool.set_transport_tempo(128.0, 0.5);
    let rack = RackId::from_const(0);
    let track = TrackId::from_const(0);
    assert!(tpool.slot_kind(rack, track, 0).is_none());
    assert!(tpool.slot_studio_kind(rack, track, 0).is_none());
    assert!(!tpool.slot_has_4s_delay_buffer(rack, track, 0));

    let mut bus_slot = BusFxSlot::new_preallocated();
    bus_slot.assign(StockFxKind::Delay);
    bus_slot.set_params(FxParams::default());
    bus_slot.sync_tempo(120.0, 0.0);
    bus_slot.process_block(&mut l, &mut r);
    bus_slot.set_bypass(true);
    bus_slot.process_block(&mut l, &mut r);
    bus_slot.remove();
}

#[test]
fn engine_comprehensive_rt_commands_routes_stretch_and_prophet6() {
    use sp16_audio::{AudioEngine, OutputRoute, Prophet6Owner, RtCommand, StretchMode};
    use sp16_dsp::SvfMode;

    let mut engine = AudioEngine::new();
    let rack = RackId::from_const(0);
    let track = TrackId::from_const(0);
    let sample: Vec<f32> = (0..1024)
        .map(|i| (2.0 * std::f32::consts::PI * 330.0 * (i as f32) / 44_100.0).sin() * 0.4)
        .collect();
    engine
        .load_track_sample_mono(rack, track, &sample)
        .expect("load mono");

    engine.apply_command(RtCommand::SetBpmX100(13_200));
    engine.apply_command(RtCommand::Play);
    engine.apply_command(RtCommand::SetMasterGain { gain: 0.95 });
    engine.apply_command(RtCommand::SetRackGain { rack, gain: 0.9 });
    engine.apply_command(RtCommand::SetRackSends {
        rack,
        send_a: 0.25,
        send_b: 0.15,
    });
    engine.apply_command(RtCommand::SetTrackGain {
        rack,
        track,
        gain: 0.85,
    });
    engine.apply_command(RtCommand::SetTrackPan {
        rack,
        track,
        pan: -0.25,
    });
    engine.apply_command(RtCommand::SetTrackSends {
        rack,
        track,
        send_a: 0.3,
        send_b: 0.2,
    });
    engine.apply_command(RtCommand::SetTrackFilter {
        rack,
        track,
        mode: SvfMode::LowPass,
        cutoff_hz: 2_400.0,
        resonance: 0.35,
    });
    engine.apply_command(RtCommand::SetTrackChokeGroup {
        rack,
        track,
        group: 1,
    });

    for mode in [
        StretchMode::Off,
        StretchMode::Wsola,
        StretchMode::Pvoc,
        StretchMode::MasterTempo,
    ] {
        engine.apply_command(RtCommand::SetTrackStretch {
            rack,
            track,
            mode,
            ratio: 1.0,
        });
        engine.apply_command(RtCommand::TriggerTrack {
            rack,
            track,
            velocity: 110,
            pitch_semitones: 0,
            sample_offset: 0,
        });
        let out = engine.process_block();
        assert!(out.main_l.iter().all(|s| s.is_finite()));
    }

    for route in [
        OutputRoute::Main,
        OutputRoute::Out12,
        OutputRoute::Out34,
        OutputRoute::Out56,
        OutputRoute::Out78,
        OutputRoute::Cue,
    ] {
        engine.apply_command(RtCommand::SetTrackOutputRoute { rack, track, route });
        let out = engine.process_block();
        assert!(out.main_r.iter().all(|s| s.is_finite()));
    }

    // Prophet-6 owner & bypass
    engine.apply_command(RtCommand::ClaimProphet6(Prophet6Owner::Master));
    engine.apply_command(RtCommand::SetProphet6Bypass(false));
    engine.apply_command(RtCommand::SetProphet6Drive(0.4));
    let _ = engine.process_block();
    engine.apply_command(RtCommand::ClaimProphet6(Prophet6Owner::Rack(rack)));
    let _ = engine.process_block();
    engine.apply_command(RtCommand::ClaimProphet6(Prophet6Owner::Track(rack, track)));
    let _ = engine.process_block();
    engine.apply_command(RtCommand::ReleaseProphet6);

    // Rack solo/mute & track release
    engine.apply_command(RtCommand::SetRackSolo { rack, solo: true });
    let _ = engine.process_block();
    engine.apply_command(RtCommand::SetRackSolo { rack, solo: false });
    engine.apply_command(RtCommand::SetRackMute { rack, muted: true });
    let _ = engine.process_block();
    engine.apply_command(RtCommand::SetRackMute { rack, muted: false });
    engine.apply_command(RtCommand::ReleaseTrack { rack, track });
    engine.apply_command(RtCommand::Stop);
    let _ = engine.process_block();
}
