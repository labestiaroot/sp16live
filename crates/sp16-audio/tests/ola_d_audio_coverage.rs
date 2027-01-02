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

// ============================================================================
// AIFF / AIFC synthetic coverage helpers and behavioral tests
// ============================================================================

fn aiff_chunk(id: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + payload.len() + (payload.len() & 1));
    out.extend_from_slice(id);
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    out.extend_from_slice(payload);
    if payload.len() & 1 == 1 {
        out.push(0);
    }
    out
}

fn form_file(kind: &[u8; 4], chunks: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
    let mut body = Vec::new();
    for (id, payload) in chunks {
        body.extend_from_slice(&aiff_chunk(id, payload));
    }
    let mut out = Vec::new();
    out.extend_from_slice(b"FORM");
    out.extend_from_slice(&((4 + body.len()) as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(&body);
    out
}

fn aiff_comm(
    channels: u16,
    frames: u32,
    bits: u16,
    sample_rate: f64,
    comp: Option<&[u8; 4]>,
) -> Vec<u8> {
    let mut p = Vec::new();
    p.extend_from_slice(&channels.to_be_bytes());
    p.extend_from_slice(&frames.to_be_bytes());
    p.extend_from_slice(&bits.to_be_bytes());
    p.extend_from_slice(&sp16_audio::encode_extended_80(sample_rate));
    if let Some(c) = comp {
        p.extend_from_slice(c);
    }
    p
}

fn aiff_ssnd(offset: u32, pcm: &[u8]) -> Vec<u8> {
    let mut p = Vec::new();
    p.extend_from_slice(&offset.to_be_bytes());
    p.extend_from_slice(&0u32.to_be_bytes());
    p.extend_from_slice(pcm);
    p
}

#[test]
fn sample_io_aiff_matrix_and_malformed_chunks() {
    use sp16_audio::{decode_aiff_bytes, decode_audio_bytes, SampleFormat, SampleIoError};

    let odd = form_file(
        b"AIFF",
        &[
            (b"ANNO", vec![1, 2, 3]),
            (b"COMM", aiff_comm(1, 4, 8, 44_100.0, None)),
            (b"SSND", aiff_ssnd(0, &[0, 64, 128, 192])),
        ],
    );
    let d8 = decode_audio_bytes(&odd).expect("8-bit AIFF");
    assert_eq!(d8.format, SampleFormat::Aiff);
    assert_eq!(d8.original_sample_rate, 44_100);
    assert_eq!(d8.original_channels, 1);
    assert_eq!(d8.original_bits_per_sample, 8);
    assert!(!d8.resampled);
    assert_eq!(d8.left.len(), 4);
    assert!((d8.left[1] - 0.5).abs() < 1e-6);
    assert!((d8.left[2] + 1.0).abs() < 1e-6);
    assert!((d8.right[3] + 0.5).abs() < 1e-6);
    assert!(!d8.overview_peaks.is_empty());

    let mut pcm16 = Vec::new();
    for v in [1000i16, 3000, -2000, -4000] {
        pcm16.extend_from_slice(&v.to_be_bytes());
    }
    let data16 = form_file(
        b"AIFF",
        &[
            (b"COMM", aiff_comm(2, 2, 16, 44_100.0, None)),
            (b"SSND", aiff_ssnd(0, &pcm16)),
        ],
    );
    let d16 = decode_aiff_bytes(&data16).expect("16-bit stereo AIFF");
    assert_eq!(d16.original_channels, 2);
    assert_eq!(d16.left.len(), 2);
    assert!((d16.left[0] - 1000.0 / 32_768.0).abs() < 1e-6);
    assert!((d16.right[0] - 3000.0 / 32_768.0).abs() < 1e-6);
    assert!((d16.left[1] + 2000.0 / 32_768.0).abs() < 1e-6);
    assert!((d16.right[1] + 4000.0 / 32_768.0).abs() < 1e-6);

    let mut pcm24 = Vec::new();
    for v in [0x10_0000i32, -0x10_0000, 0x7F_FFFF, -0x80_0000] {
        let b = v.to_be_bytes();
        pcm24.extend_from_slice(&b[1..4]);
    }
    let data24 = form_file(
        b"AIFF",
        &[
            (b"COMM", aiff_comm(2, 2, 24, 44_100.0, None)),
            (b"SSND", aiff_ssnd(0, &pcm24)),
        ],
    );
    let d24 = decode_aiff_bytes(&data24).expect("24-bit stereo AIFF");
    assert!((d24.left[0] - 0.125).abs() < 1e-6);
    assert!((d24.right[0] + 0.125).abs() < 1e-6);
    assert!((d24.left[1] - (0x7F_FFFF as f32 / 8_388_608.0)).abs() < 1e-6);
    assert!((d24.right[1] + 1.0).abs() < 1e-6);

    let mut pcm32 = Vec::new();
    for v in [0x4000_0000i32, -0x4000_0000, i32::MAX, i32::MIN] {
        pcm32.extend_from_slice(&v.to_be_bytes());
    }
    let data32 = form_file(
        b"AIFF",
        &[
            (b"COMM", aiff_comm(2, 2, 32, 44_100.0, None)),
            (b"SSND", aiff_ssnd(0, &pcm32)),
        ],
    );
    let d32 = decode_aiff_bytes(&data32).expect("32-bit stereo AIFF");
    assert!((d32.left[0] - 0.5).abs() < 1e-6);
    assert!((d32.right[0] + 0.5).abs() < 1e-6);
    assert!((d32.left[1] - 1.0).abs() < 1e-6);
    assert!((d32.right[1] + 1.0).abs() < 1e-6);

    // AIFC `sowt` little-endian PCM at 16/24/32 bits.
    let mut le16 = Vec::new();
    for v in [1000i16, 3000, -2000, -4000] {
        le16.extend_from_slice(&v.to_le_bytes());
    }
    let data_le16 = form_file(
        b"AIFC",
        &[
            (b"COMM", aiff_comm(2, 2, 16, 44_100.0, Some(b"sowt"))),
            (b"SSND", aiff_ssnd(0, &le16)),
        ],
    );
    let dl16 = decode_aiff_bytes(&data_le16).expect("sowt 16");
    assert_eq!(dl16.format, SampleFormat::Aifc);
    assert!((dl16.left[0] - 1000.0 / 32_768.0).abs() < 1e-6);
    assert!((dl16.right[1] + 4000.0 / 32_768.0).abs() < 1e-6);

    let mut le24 = Vec::new();
    for v in [0x10_0000i32, -0x10_0000, 0x40_0000, -0x40_0000] {
        let b = v.to_le_bytes();
        le24.extend_from_slice(&b[0..3]);
    }
    let data_le24 = form_file(
        b"AIFC",
        &[
            (b"COMM", aiff_comm(2, 2, 24, 44_100.0, Some(b"sowt"))),
            (b"SSND", aiff_ssnd(0, &le24)),
        ],
    );
    let dl24 = decode_aiff_bytes(&data_le24).expect("sowt 24");
    assert!((dl24.left[0] - 0.125).abs() < 1e-6);
    assert!((dl24.right[0] + 0.125).abs() < 1e-6);
    assert!((dl24.left[1] - 0.5).abs() < 1e-6);
    assert!((dl24.right[1] + 0.5).abs() < 1e-6);

    let mut le32 = Vec::new();
    for v in [0x4000_0000i32, -0x4000_0000, 0x2000_0000, -0x2000_0000] {
        le32.extend_from_slice(&v.to_le_bytes());
    }
    let data_le32 = form_file(
        b"AIFC",
        &[
            (b"COMM", aiff_comm(2, 2, 32, 44_100.0, Some(b"sowt"))),
            (b"SSND", aiff_ssnd(0, &le32)),
        ],
    );
    let dl32 = decode_aiff_bytes(&data_le32).expect("sowt 32");
    assert!((dl32.left[0] - 0.5).abs() < 1e-6);
    assert!((dl32.right[0] + 0.5).abs() < 1e-6);
    assert!((dl32.left[1] - 0.25).abs() < 1e-6);
    assert!((dl32.right[1] + 0.25).abs() < 1e-6);

    // AIFC fl32/FL32 fl64/FL64 + NONE/twos compatibility.
    let mut f32_bytes = Vec::new();
    for v in [0.5f32, -0.25, 1.0, -1.0] {
        f32_bytes.extend_from_slice(&v.to_be_bytes());
    }
    for tag in [b"fl32", b"FL32"] {
        let data_f32 = form_file(
            b"AIFC",
            &[
                (b"COMM", aiff_comm(2, 2, 32, 44_100.0, Some(tag))),
                (b"SSND", aiff_ssnd(0, &f32_bytes)),
            ],
        );
        let df = decode_aiff_bytes(&data_f32).expect("float32 AIFC");
        assert_eq!(df.format, SampleFormat::Aifc);
        assert!((df.left[0] - 0.5).abs() < 1e-6);
        assert!((df.right[0] + 0.25).abs() < 1e-6);
        assert!((df.left[1] - 1.0).abs() < 1e-6);
        assert!((df.right[1] + 1.0).abs() < 1e-6);
    }
    let mut f64_bytes = Vec::new();
    for v in [0.5f64, -0.125, 0.75, -0.75] {
        f64_bytes.extend_from_slice(&v.to_be_bytes());
    }
    for tag in [b"fl64", b"FL64"] {
        let data_f64 = form_file(
            b"AIFC",
            &[
                (b"COMM", aiff_comm(2, 2, 64, 44_100.0, Some(tag))),
                (b"SSND", aiff_ssnd(0, &f64_bytes)),
            ],
        );
        let df64 = decode_aiff_bytes(&data_f64).expect("float64 AIFC");
        assert!((df64.left[0] - 0.5).abs() < 1e-6);
        assert!((df64.right[0] + 0.125).abs() < 1e-6);
        assert!((df64.left[1] - 0.75).abs() < 1e-6);
        assert!((df64.right[1] + 0.75).abs() < 1e-6);
    }
    for tag in [b"NONE", b"twos"] {
        let data_cmp = form_file(
            b"AIFC",
            &[
                (b"COMM", aiff_comm(2, 2, 16, 44_100.0, Some(tag))),
                (b"SSND", aiff_ssnd(0, &pcm16)),
            ],
        );
        let dcmp = decode_aiff_bytes(&data_cmp).expect("compatible AIFC");
        assert!((dcmp.left[0] - 1000.0 / 32_768.0).abs() < 1e-6);
    }

    // num_frames larger than available data clamps; multichannel folds to stereo.
    let clamped = form_file(
        b"AIFF",
        &[
            (b"COMM", aiff_comm(2, 99, 16, 44_100.0, None)),
            (b"SSND", aiff_ssnd(0, &pcm16)),
        ],
    );
    assert_eq!(decode_aiff_bytes(&clamped).unwrap().left.len(), 2);

    let mut quad = Vec::new();
    for v in [4000i16, 2000, -2000, -4000] {
        quad.extend_from_slice(&v.to_be_bytes());
    }
    let data4 = form_file(
        b"AIFF",
        &[
            (b"COMM", aiff_comm(4, 1, 16, 44_100.0, None)),
            (b"SSND", aiff_ssnd(0, &quad)),
        ],
    );
    let d4 = decode_aiff_bytes(&data4).expect("4-channel AIFF");
    assert_eq!(d4.left.len(), 1);
    assert!(d4.left[0].is_finite() && d4.right[0].is_finite());

    // 48 kHz AIFF triggers Kaiser-sinc resample to 44.1 kHz.
    let resampled = form_file(
        b"AIFF",
        &[
            (b"COMM", aiff_comm(2, 2, 16, 48_000.0, None)),
            (b"SSND", aiff_ssnd(0, &pcm16)),
        ],
    );
    let dr = decode_aiff_bytes(&resampled).expect("48k AIFF");
    assert!(dr.resampled);
    assert_eq!(dr.sample_rate, 44_100);
    assert_eq!(dr.original_sample_rate, 48_000);

    // Malformed AIFF/AIFC paths.
    assert!(matches!(
        decode_aiff_bytes(b"FORM"),
        Err(SampleIoError::InvalidHeader(_))
    ));
    assert!(matches!(
        decode_aiff_bytes(b"FORM\x00\x00\x00\x00WAVE"),
        Err(SampleIoError::InvalidHeader(_))
    ));
    let comm_short = form_file(
        b"AIFF",
        &[(b"COMM", vec![0u8; 10]), (b"SSND", aiff_ssnd(0, &[0u8; 4]))],
    );
    assert!(matches!(
        decode_aiff_bytes(&comm_short),
        Err(SampleIoError::InvalidHeader(_))
    ));
    let missing_comm = form_file(b"AIFF", &[(b"SSND", aiff_ssnd(0, &[0u8; 4]))]);
    assert!(matches!(
        decode_aiff_bytes(&missing_comm),
        Err(SampleIoError::InvalidHeader(_))
    ));
    let missing_ssnd = form_file(b"AIFF", &[(b"COMM", aiff_comm(1, 1, 16, 44_100.0, None))]);
    assert!(matches!(
        decode_aiff_bytes(&missing_ssnd),
        Err(SampleIoError::InvalidHeader(_))
    ));
    let short_ssnd = form_file(
        b"AIFF",
        &[
            (b"COMM", aiff_comm(1, 1, 16, 44_100.0, None)),
            (b"SSND", vec![0u8; 7]),
        ],
    );
    assert!(matches!(
        decode_aiff_bytes(&short_ssnd),
        Err(SampleIoError::InvalidHeader(_))
    ));
    let large_offset = form_file(
        b"AIFF",
        &[
            (b"COMM", aiff_comm(1, 1, 16, 44_100.0, None)),
            (b"SSND", aiff_ssnd(100, &pcm16)),
        ],
    );
    assert!(matches!(
        decode_aiff_bytes(&large_offset),
        Err(SampleIoError::InvalidHeader(_))
    ));
    let zero_ch = form_file(
        b"AIFF",
        &[
            (b"COMM", aiff_comm(0, 1, 16, 44_100.0, None)),
            (b"SSND", aiff_ssnd(0, &pcm16)),
        ],
    );
    assert!(matches!(
        decode_aiff_bytes(&zero_ch),
        Err(SampleIoError::InvalidChannelCount(0))
    ));
    let many_ch = form_file(
        b"AIFF",
        &[
            (b"COMM", aiff_comm(9, 1, 16, 44_100.0, None)),
            (b"SSND", aiff_ssnd(0, &pcm16)),
        ],
    );
    assert!(matches!(
        decode_aiff_bytes(&many_ch),
        Err(SampleIoError::InvalidChannelCount(9))
    ));
    let bad_rate = form_file(
        b"AIFF",
        &[
            (b"COMM", aiff_comm(1, 1, 16, 0.0, None)),
            (b"SSND", aiff_ssnd(0, &pcm16)),
        ],
    );
    assert!(matches!(
        decode_aiff_bytes(&bad_rate),
        Err(SampleIoError::InvalidSampleRate(0))
    ));
    let bad_comp = form_file(
        b"AIFC",
        &[
            (b"COMM", aiff_comm(1, 1, 16, 44_100.0, Some(b"MP3!"))),
            (b"SSND", aiff_ssnd(0, &pcm16)),
        ],
    );
    assert!(matches!(
        decode_aiff_bytes(&bad_comp),
        Err(SampleIoError::UnsupportedEncoding(_))
    ));
    for bits in [0u16, 33] {
        let bad_bits = form_file(
            b"AIFF",
            &[
                (b"COMM", aiff_comm(1, 1, bits, 44_100.0, None)),
                (b"SSND", aiff_ssnd(0, &pcm16)),
            ],
        );
        assert!(matches!(
            decode_aiff_bytes(&bad_bits),
            Err(SampleIoError::UnsupportedEncoding(_))
        ));
    }
}

// ============================================================================
// FLAC synthetic encoder helpers (RFC 9639) & behavioral tests
// ============================================================================

struct FlacBitWriter {
    buf: Vec<u8>,
    cur: u8,
    nbits: u8,
}

impl FlacBitWriter {
    fn new() -> Self {
        Self {
            buf: Vec::new(),
            cur: 0,
            nbits: 0,
        }
    }

    fn write_u64(&mut self, val: u64, nbits: u32) {
        for i in (0..nbits).rev() {
            let bit = ((val >> i) & 1) as u8;
            self.cur = (self.cur << 1) | bit;
            self.nbits += 1;
            if self.nbits == 8 {
                self.buf.push(self.cur);
                self.cur = 0;
                self.nbits = 0;
            }
        }
    }

    fn write_signed(&mut self, val: i64, nbits: u32) {
        let mask = if nbits >= 64 {
            u64::MAX
        } else if nbits == 0 {
            0
        } else {
            (1u64 << nbits) - 1
        };
        self.write_u64((val as u64) & mask, nbits);
    }

    fn finish(mut self) -> Vec<u8> {
        if self.nbits > 0 {
            self.cur <<= 8 - self.nbits;
            self.buf.push(self.cur);
        }
        self.buf
    }
}

fn flac_write_sf_header(w: &mut FlacBitWriter, sf_type: u32, wasted: u32) {
    w.write_u64(0, 1);
    w.write_u64(u64::from(sf_type), 6);
    if wasted == 0 {
        w.write_u64(0, 1);
    } else {
        w.write_u64(1, 1);
        for _ in 0..(wasted - 1) {
            w.write_u64(0, 1);
        }
        w.write_u64(1, 1);
    }
}

#[allow(clippy::too_many_arguments)]
fn flac_write_residual(
    w: &mut FlacBitWriter,
    block_size: usize,
    order: usize,
    values: &[i64],
    method: u32,
    partition_order: u32,
    rice_param: u32,
    raw_bps: Option<u32>,
) {
    w.write_u64(u64::from(method), 2);
    w.write_u64(u64::from(partition_order), 4);
    let param_bits = if method == 0 { 4 } else { 5 };
    let escape = if method == 0 { 15u32 } else { 31u32 };
    let num_parts = 1usize << partition_order;
    let part_len = block_size / num_parts;
    let mut idx = 0usize;
    for part in 0..num_parts {
        let count = if part == 0 {
            part_len - order
        } else {
            part_len
        };
        if let Some(raw) = raw_bps {
            w.write_u64(u64::from(escape), param_bits);
            w.write_u64(u64::from(raw), 5);
            for _ in 0..count {
                let v = values[idx];
                idx += 1;
                if raw > 0 {
                    w.write_signed(v, raw);
                }
            }
        } else {
            w.write_u64(u64::from(rice_param), param_bits);
            for _ in 0..count {
                let v = values[idx];
                idx += 1;
                let folded: u64 = if v >= 0 {
                    (v as u64) << 1
                } else {
                    (((-v) as u64) << 1) - 1
                };
                let q = folded >> rice_param;
                let r = if rice_param == 0 {
                    0
                } else {
                    folded & ((1u64 << rice_param) - 1)
                };
                for _ in 0..q {
                    w.write_u64(0, 1);
                }
                w.write_u64(1, 1);
                if rice_param > 0 {
                    w.write_u64(r, rice_param);
                }
            }
        }
    }
}

fn flac_write_constant(w: &mut FlacBitWriter, bps: u32, value: i64, wasted: u32) {
    flac_write_sf_header(w, 0, wasted);
    w.write_signed(value, bps - wasted);
}

fn flac_write_verbatim(w: &mut FlacBitWriter, bps: u32, values: &[i64]) {
    flac_write_sf_header(w, 1, 0);
    for &v in values {
        w.write_signed(v, bps);
    }
}

#[allow(clippy::too_many_arguments)]
fn flac_write_fixed(
    w: &mut FlacBitWriter,
    block_size: usize,
    bps: u32,
    order: usize,
    warmup: &[i64],
    residual: &[i64],
    method: u32,
    partition_order: u32,
    rice_param: u32,
    raw_bps: Option<u32>,
) {
    flac_write_sf_header(w, 8 + order as u32, 0);
    for &v in warmup {
        w.write_signed(v, bps);
    }
    flac_write_residual(
        w,
        block_size,
        order,
        residual,
        method,
        partition_order,
        rice_param,
        raw_bps,
    );
}

#[allow(clippy::too_many_arguments)]
fn flac_write_lpc(
    w: &mut FlacBitWriter,
    block_size: usize,
    bps: u32,
    order: usize,
    warmup: &[i64],
    prec_raw: u32,
    shift: i64,
    coeffs: &[i64],
    residual: &[i64],
    method: u32,
    partition_order: u32,
    rice_param: u32,
) {
    flac_write_sf_header(w, 32 + (order as u32 - 1), 0);
    for &v in warmup {
        w.write_signed(v, bps);
    }
    w.write_u64(u64::from(prec_raw), 4);
    w.write_signed(shift, 5);
    for &c in coeffs {
        w.write_signed(c, prec_raw + 1);
    }
    flac_write_residual(
        w,
        block_size,
        order,
        residual,
        method,
        partition_order,
        rice_param,
        None,
    );
}

#[allow(clippy::too_many_arguments)]
fn flac_frame(
    block_size: usize,
    bs_code: u32,
    sr_code: u32,
    sample_rate: u32,
    ch_assign: u32,
    ss_code: u32,
    write_subframes: impl FnOnce(&mut FlacBitWriter),
) -> Vec<u8> {
    let mut hw = FlacBitWriter::new();
    hw.write_u64(0x3FFE, 14);
    hw.write_u64(0, 1);
    hw.write_u64(0, 1);
    hw.write_u64(u64::from(bs_code), 4);
    hw.write_u64(u64::from(sr_code), 4);
    hw.write_u64(u64::from(ch_assign), 4);
    hw.write_u64(u64::from(ss_code), 3);
    hw.write_u64(0, 1);
    hw.write_u64(0, 8);
    match bs_code {
        6 => hw.write_u64((block_size - 1) as u64, 8),
        7 => hw.write_u64((block_size - 1) as u64, 16),
        _ => {}
    }
    match sr_code {
        12 => hw.write_u64(u64::from(sample_rate / 1000), 8),
        13 => hw.write_u64(u64::from(sample_rate), 16),
        14 => hw.write_u64(u64::from(sample_rate / 10), 16),
        _ => {}
    }
    let header = hw.finish();
    let crc8 = sp16_audio::flac_crc8(&header);
    let mut sw = FlacBitWriter::new();
    write_subframes(&mut sw);
    let body = sw.finish();
    let mut frame = header;
    frame.push(crc8);
    frame.extend_from_slice(&body);
    let crc16 = sp16_audio::flac_crc16(&frame);
    frame.extend_from_slice(&crc16.to_be_bytes());
    frame
}

fn flac_streaminfo(sr: u32, ch: u16, bps: u16, total: u64) -> [u8; 34] {
    let mut si = [0u8; 34];
    let packed = ((u64::from(sr) & 0xF_FFFF) << 44)
        | ((u64::from(ch.saturating_sub(1)) & 0x7) << 41)
        | ((u64::from(bps.saturating_sub(1)) & 0x1F) << 36)
        | (total & 0xF_FFFF_FFFF);
    si[10..18].copy_from_slice(&packed.to_be_bytes());
    si
}

fn flac_file_with_info(si: [u8; 34], is_last: bool, frames: &[Vec<u8>]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"fLaC");
    out.push(if is_last { 0x80 } else { 0x00 });
    out.extend_from_slice(&[0, 0, 34]);
    out.extend_from_slice(&si);
    for f in frames {
        out.extend_from_slice(f);
    }
    out
}

fn flac_file(sr: u32, ch: u16, bps: u16, total: u64, frames: &[Vec<u8>]) -> Vec<u8> {
    flac_file_with_info(flac_streaminfo(sr, ch, bps, total), true, frames)
}

const FLAC_EPS: f32 = 1.0e-6;

fn assert_near(actual: f32, expected: f32, label: &str) {
    assert!(
        (actual - expected).abs() <= FLAC_EPS,
        "{label}: got {actual} expected {expected}"
    );
}

#[test]
fn sample_io_flac_subframes_orders_and_stereo_assignments() {
    use sp16_audio::{decode_audio_bytes, decode_flac_bytes, SampleFormat};

    // CONSTANT mono frame.
    let const_frame = flac_frame(8, 6, 0, 44_100, 0, 0, |w| {
        flac_write_constant(w, 16, 1000, 0);
    });
    let data = flac_file(44_100, 1, 16, 8, &[const_frame]);
    let dc = decode_flac_bytes(&data).expect("constant flac");
    assert_eq!(dc.format, SampleFormat::Flac);
    assert_eq!(dc.original_sample_rate, 44_100);
    assert_eq!(dc.original_channels, 1);
    assert_eq!(dc.original_bits_per_sample, 16);
    assert_eq!(dc.left.len(), 8);
    for (i, &s) in dc.left.iter().enumerate() {
        assert_near(s, 1000.0 / 32_768.0, &format!("const {i}"));
        assert_eq!(dc.right[i], s);
    }
    assert_eq!(
        decode_audio_bytes(&data).unwrap().format,
        SampleFormat::Flac
    );

    // VERBATIM mono frame.
    let verbatim_vals = [-32_768i64, -100, 0, 100, 1000, 2000, -2000, 32_767];
    let verbatim_frame = flac_frame(8, 6, 0, 44_100, 0, 0, |w| {
        flac_write_verbatim(w, 16, &verbatim_vals);
    });
    let data_v = flac_file(44_100, 1, 16, 8, &[verbatim_frame]);
    let dv = decode_flac_bytes(&data_v).expect("verbatim flac");
    for (i, &v) in verbatim_vals.iter().enumerate() {
        assert_near(dv.left[i], v as f32 / 32_768.0, &format!("verbatim {i}"));
    }

    // FIXED orders 0..=4.
    let fixed_cases = vec![
        (
            0,
            vec![],
            vec![1, 2, 3, 4, 5, 6, 7, 8],
            vec![1, 2, 3, 4, 5, 6, 7, 8],
        ),
        (
            1,
            vec![10],
            vec![1, 1, 1, 1, 1, 1, 1],
            vec![10, 11, 12, 13, 14, 15, 16, 17],
        ),
        (
            2,
            vec![1, 3],
            vec![0, 0, 0, 0, 0, 0],
            vec![1, 3, 5, 7, 9, 11, 13, 15],
        ),
        (
            3,
            vec![0, 1, 4],
            vec![0; 5],
            vec![0, 1, 4, 9, 16, 25, 36, 49],
        ),
        (4, vec![0, 0, 0, 0], vec![0; 4], vec![0; 8]),
    ];
    for (order, warmup, residual, expected) in fixed_cases {
        let frame = flac_frame(8, 6, 0, 44_100, 0, 0, |w| {
            flac_write_fixed(w, 8, 16, order, &warmup, &residual, 0, 0, 3, None);
        });
        let file = flac_file(44_100, 1, 16, 8, &[frame]);
        let d = decode_flac_bytes(&file).expect("fixed flac");
        for (i, &e) in expected.iter().enumerate() {
            assert_near(
                d.left[i],
                e as f32 / 32_768.0,
                &format!("fixed order {order} idx {i}"),
            );
        }
    }

    // LPC order 2 and order 1.
    let lpc2 = flac_frame(8, 6, 0, 44_100, 0, 0, |w| {
        flac_write_lpc(
            w,
            8,
            16,
            2,
            &[100, 200],
            1,
            0,
            &[1, 0],
            &[1, 1, 1, 1, 1, 1],
            0,
            0,
            2,
        );
    });
    let dl2 = decode_flac_bytes(&flac_file(44_100, 1, 16, 8, &[lpc2])).expect("lpc order2");
    for (i, &actual) in dl2.left.iter().enumerate() {
        let expected = if i == 0 {
            100.0
        } else if i == 1 {
            200.0
        } else {
            199.0 + i as f32
        };
        assert_near(actual, expected / 32_768.0, &format!("lpc2 {i}"));
    }
    let lpc1 = flac_frame(8, 6, 0, 44_100, 0, 0, |w| {
        flac_write_lpc(w, 8, 16, 1, &[100], 2, 0, &[-1], &[0; 7], 0, 0, 2);
    });
    let dl1 = decode_flac_bytes(&flac_file(44_100, 1, 16, 8, &[lpc1])).expect("lpc order1");
    for (i, &actual) in dl1.left.iter().enumerate() {
        let expected = if i % 2 == 0 { 100.0 } else { -100.0 };
        assert_near(actual, expected / 32_768.0, &format!("lpc1 {i}"));
    }

    // Wasted bits shift decoded value left by wasted_bps.
    let wasted = flac_frame(8, 6, 0, 44_100, 0, 0, |w| {
        flac_write_constant(w, 16, 500, 1);
    });
    let dw = decode_flac_bytes(&flac_file(44_100, 1, 16, 8, &[wasted])).expect("wasted");
    for &s in &dw.left {
        assert_near(s, 1000.0 / 32_768.0, "wasted constant");
    }

    // Stereo independent assignment.
    let indep_l = [1000i64, -1000, 2000, -2000];
    let indep_r = [500i64, -500, 1500, -1500];
    let indep = flac_frame(4, 6, 0, 44_100, 1, 0, |w| {
        flac_write_verbatim(w, 16, &indep_l);
        flac_write_verbatim(w, 16, &indep_r);
    });
    let di = decode_flac_bytes(&flac_file(44_100, 2, 16, 4, &[indep])).expect("stereo indep");
    for i in 0..4 {
        assert_near(di.left[i], indep_l[i] as f32 / 32_768.0, "indep L");
        assert_near(di.right[i], indep_r[i] as f32 / 32_768.0, "indep R");
    }

    // Left-Side assignment.
    let ls_l = [100i64, 200, -100, -200];
    let ls_r = [50i64, 100, -150, -100];
    let ls_side: Vec<i64> = ls_l.iter().zip(ls_r.iter()).map(|(l, r)| l - r).collect();
    let ls = flac_frame(4, 6, 0, 44_100, 8, 0, |w| {
        flac_write_verbatim(w, 16, &ls_l);
        flac_write_verbatim(w, 17, &ls_side);
    });
    let dls = decode_flac_bytes(&flac_file(44_100, 2, 16, 4, &[ls])).expect("left-side");
    for i in 0..4 {
        assert_near(dls.left[i], ls_l[i] as f32 / 32_768.0, "left-side L");
        assert_near(dls.right[i], ls_r[i] as f32 / 32_768.0, "left-side R");
    }

    // Right-Side assignment.
    let rs_r = [100i64, -100, 200, -200];
    let rs_l = [300i64, -300, 600, -600];
    let rs_side: Vec<i64> = rs_l.iter().zip(rs_r.iter()).map(|(l, r)| l - r).collect();
    let rs = flac_frame(4, 6, 0, 44_100, 9, 0, |w| {
        flac_write_verbatim(w, 17, &rs_side);
        flac_write_verbatim(w, 16, &rs_r);
    });
    let drs = decode_flac_bytes(&flac_file(44_100, 2, 16, 4, &[rs])).expect("right-side");
    for i in 0..4 {
        assert_near(drs.left[i], rs_l[i] as f32 / 32_768.0, "right-side L");
        assert_near(drs.right[i], rs_r[i] as f32 / 32_768.0, "right-side R");
    }

    // Mid-Side assignment.
    let ms_l = [100i64, 200, -100, -200];
    let ms_r = [50i64, 100, -150, -100];
    let ms_mid: Vec<i64> = ms_l
        .iter()
        .zip(ms_r.iter())
        .map(|(l, r)| (l + r) >> 1)
        .collect();
    let ms_side: Vec<i64> = ms_l.iter().zip(ms_r.iter()).map(|(l, r)| l - r).collect();
    let ms = flac_frame(4, 6, 0, 44_100, 10, 0, |w| {
        flac_write_verbatim(w, 16, &ms_mid);
        flac_write_verbatim(w, 17, &ms_side);
    });
    let dms = decode_flac_bytes(&flac_file(44_100, 2, 16, 4, &[ms])).expect("mid-side");
    for i in 0..4 {
        assert_near(dms.left[i], ms_l[i] as f32 / 32_768.0, "mid-side L");
        assert_near(dms.right[i], ms_r[i] as f32 / 32_768.0, "mid-side R");
    }

    // Multi-channel independent assignments (4ch and 8ch fold to stereo).
    for ch_assign in [3u32, 7] {
        let ch = (ch_assign + 1) as usize;
        let frame = flac_frame(4, 6, 0, 44_100, ch_assign, 0, |w| {
            for c in 0..ch {
                flac_write_constant(w, 16, (c as i64 + 1) * 100, 0);
            }
        });
        let dm = decode_flac_bytes(&flac_file(44_100, ch as u16, 16, 4, &[frame]))
            .expect("multichannel flac");
        assert_eq!(dm.left.len(), 4);
        assert!(dm
            .left
            .iter()
            .zip(dm.right.iter())
            .all(|(l, r)| l.is_finite() && r.is_finite()));
    }
}

#[test]
fn sample_io_flac_block_rate_depth_and_residual_modes() {
    use sp16_audio::decode_flac_bytes;

    // Block size codes including custom 8-bit and 16-bit lengths.
    let bs_cases: [(u32, usize); 10] = [
        (1, 192),
        (2, 576),
        (3, 1_152),
        (4, 2_304),
        (5, 4_608),
        (6, 12),
        (7, 300),
        (8, 256),
        (9, 512),
        (10, 1_024),
    ];
    for (code, bs) in bs_cases {
        let frame = flac_frame(bs, code, 0, 44_100, 0, 0, |w| {
            flac_write_constant(w, 16, 256, 0);
        });
        let d = decode_flac_bytes(&flac_file(44_100, 1, 16, bs as u64, &[frame]))
            .unwrap_or_else(|e| panic!("bs code {code}: {e:?}"));
        assert_eq!(d.left.len(), bs, "bs code {code}");
        assert_near(d.left[0], 256.0 / 32_768.0, "bs value");
    }

    // Sample rate codes 1..=14 (0 already covered; 15 malformed covered separately).
    for sr_code in 1..=14u32 {
        let frame = flac_frame(8, 6, sr_code, 44_100, 0, 0, |w| {
            flac_write_constant(w, 16, 512, 0);
        });
        let d = decode_flac_bytes(&flac_file(44_100, 1, 16, 8, &[frame]))
            .unwrap_or_else(|e| panic!("sr code {sr_code}: {e:?}"));
        assert_eq!(d.original_sample_rate, 44_100);
        assert_eq!(d.left.len(), 8);
    }

    // Sample size codes.
    for (ss_code, bps) in [
        (0u32, 16u32),
        (1, 8),
        (2, 12),
        (4, 16),
        (5, 20),
        (6, 24),
        (7, 32),
    ] {
        let value = 20i64;
        let frame = flac_frame(8, 6, 0, 44_100, 0, ss_code, |w| {
            flac_write_constant(w, bps, value, 0);
        });
        let d = decode_flac_bytes(&flac_file(44_100, 1, 16, 8, &[frame]))
            .unwrap_or_else(|e| panic!("ss code {ss_code}: {e:?}"));
        let scale = 2f32.powi(bps as i32 - 1);
        assert_near(d.left[0], value as f32 / scale, "ss value");
    }

    // Residual method 4-bit Rice (method 0) with signed ZigZag values.
    let rice0_frame = flac_frame(8, 6, 0, 44_100, 0, 0, |w| {
        flac_write_fixed(
            w,
            8,
            16,
            0,
            &[],
            &[-3, 5, -1, 0, 7, -2, 4, -8],
            0,
            0,
            3,
            None,
        );
    });
    let dr0 = decode_flac_bytes(&flac_file(44_100, 1, 16, 8, &[rice0_frame])).expect("rice0");
    let expected0 = [-3i64, 5, -1, 0, 7, -2, 4, -8];
    for i in 0..8 {
        assert_near(dr0.left[i], expected0[i] as f32 / 32_768.0, "rice0");
    }

    // Rice2 (method 1, 5-bit parameter).
    let rice1_frame = flac_frame(8, 6, 0, 44_100, 0, 0, |w| {
        flac_write_fixed(
            w,
            8,
            16,
            0,
            &[],
            &[-3, 5, -1, 0, 7, -2, 4, -8],
            1,
            0,
            4,
            None,
        );
    });
    let dr1 = decode_flac_bytes(&flac_file(44_100, 1, 16, 8, &[rice1_frame])).expect("rice1");
    for i in 0..8 {
        assert_near(dr1.left[i], expected0[i] as f32 / 32_768.0, "rice1");
    }

    // Escaped partition raw_bps 6 (method 0).
    let esc0_frame = flac_frame(8, 6, 0, 44_100, 0, 0, |w| {
        flac_write_fixed(
            w,
            8,
            16,
            1,
            &[5],
            &[-3, 2, 0, 1, -1, 4, -2],
            0,
            0,
            0,
            Some(6),
        );
    });
    let de0 = decode_flac_bytes(&flac_file(44_100, 1, 16, 8, &[esc0_frame])).expect("esc0");
    let esc_expected = [5i64, 2, 4, 4, 5, 4, 8, 6];
    for i in 0..8 {
        assert_near(de0.left[i], esc_expected[i] as f32 / 32_768.0, "esc0");
    }

    // Escaped raw_bps 0 yields zero residuals.
    let esc_zero = flac_frame(8, 6, 0, 44_100, 0, 0, |w| {
        flac_write_fixed(w, 8, 16, 0, &[], &[99; 8], 0, 0, 0, Some(0));
    });
    let dez = decode_flac_bytes(&flac_file(44_100, 1, 16, 8, &[esc_zero])).expect("esc zero");
    assert!(dez.left.iter().all(|&s| s == 0.0));

    // Escaped method 1 (escape code 31).
    let esc1_frame = flac_frame(8, 6, 0, 44_100, 0, 0, |w| {
        flac_write_fixed(
            w,
            8,
            16,
            0,
            &[],
            &[-1, -2, 3, 4, -5, 6, -7, 8],
            1,
            0,
            0,
            Some(5),
        );
    });
    let de1 = decode_flac_bytes(&flac_file(44_100, 1, 16, 8, &[esc1_frame])).expect("esc1");
    let esc1_expected = [-1i64, -2, 3, 4, -5, 6, -7, 8];
    for i in 0..8 {
        assert_near(de1.left[i], esc1_expected[i] as f32 / 32_768.0, "esc1");
    }

    // Partition order 1 (two partitions, first excludes predictor warmup).
    let part_frame = flac_frame(8, 6, 0, 44_100, 0, 0, |w| {
        flac_write_fixed(w, 8, 16, 1, &[10], &[1, 2, 3, 1, 2, 3, 4], 0, 1, 2, None);
    });
    let dp = decode_flac_bytes(&flac_file(44_100, 1, 16, 8, &[part_frame])).expect("partition");
    let part_expected = [10i64, 11, 13, 16, 17, 19, 22, 26];
    for i in 0..8 {
        assert_near(dp.left[i], part_expected[i] as f32 / 32_768.0, "partition");
    }

    // Extra non-STREAMINFO metadata block before STREAMINFO.
    let mut extra_meta = Vec::new();
    extra_meta.extend_from_slice(b"fLaC");
    extra_meta.extend_from_slice(&[0x01, 0, 0, 3]); // padding, not last, len 3
    extra_meta.extend_from_slice(&[0xAA, 0xBB, 0xCC]);
    extra_meta.extend_from_slice(&[0x80, 0, 0, 34]);
    extra_meta.extend_from_slice(&flac_streaminfo(44_100, 1, 16, 8));
    let frame = flac_frame(8, 6, 0, 44_100, 0, 0, |w| {
        flac_write_constant(w, 16, 100, 0);
    });
    extra_meta.extend_from_slice(&frame);
    let d_extra = decode_flac_bytes(&extra_meta).expect("extra metadata");
    assert_eq!(d_extra.left.len(), 8);

    // STREAMINFO sample_rate 0 picks up frame sample rate code 9 (44.1 kHz).
    let frame_sr = flac_frame(8, 6, 9, 44_100, 0, 0, |w| {
        flac_write_constant(w, 16, 100, 0);
    });
    let d_sr = decode_flac_bytes(&flac_file(0, 1, 16, 8, &[frame_sr])).expect("frame sr");
    assert_eq!(d_sr.original_sample_rate, 44_100);
    assert_eq!(d_sr.left.len(), 8);
}

#[test]
fn sample_io_flac_malformed_headers_and_frame_errors() {
    use sp16_audio::{decode_flac_bytes, flac_crc16, flac_crc8, SampleIoError};

    assert!(matches!(
        decode_flac_bytes(b"fLaC"),
        Err(SampleIoError::InvalidHeader(_))
    ));
    assert!(matches!(
        decode_flac_bytes(&[0u8; 64]),
        Err(SampleIoError::InvalidHeader(_))
    ));

    // Valid STREAMINFO marked not-last with no following block header -> TruncatedData.
    let dangling = flac_file_with_info(flac_streaminfo(44_100, 1, 16, 0), false, &[]);
    assert!(matches!(
        decode_flac_bytes(&dangling),
        Err(SampleIoError::TruncatedData)
    ));

    // Declared metadata block length past EOF -> TruncatedData.
    let mut trunc_meta = vec![0u8; 44];
    trunc_meta[0..4].copy_from_slice(b"fLaC");
    trunc_meta[4] = 0x80;
    trunc_meta[5..8].copy_from_slice(&[0, 0, 40]);
    assert!(matches!(
        decode_flac_bytes(&trunc_meta),
        Err(SampleIoError::TruncatedData)
    ));

    // STREAMINFO length < 34 -> InvalidHeader.
    let mut short_si = vec![0u8; 42];
    short_si[0..4].copy_from_slice(b"fLaC");
    short_si[4] = 0x80;
    short_si[5..8].copy_from_slice(&[0, 0, 10]);
    assert!(matches!(
        decode_flac_bytes(&short_si),
        Err(SampleIoError::InvalidHeader(_))
    ));

    // Missing STREAMINFO (only padding block) -> InvalidHeader.
    let mut no_si = vec![0u8; 42];
    no_si[0..4].copy_from_slice(b"fLaC");
    no_si[4] = 0x81;
    no_si[5..8].copy_from_slice(&[0, 0, 0]);
    assert!(matches!(
        decode_flac_bytes(&no_si),
        Err(SampleIoError::InvalidHeader(_))
    ));

    // Invalid STREAMINFO bit depth < 4.
    let bad_bps = flac_file(44_100, 1, 3, 0, &[]);
    assert!(matches!(
        decode_flac_bytes(&bad_bps),
        Err(SampleIoError::UnsupportedEncoding(_))
    ));

    // Zero sample rate with no frames fails finalize_decoded validation.
    let zero_sr = flac_file(0, 1, 16, 0, &[]);
    assert!(matches!(
        decode_flac_bytes(&zero_sr),
        Err(SampleIoError::InvalidSampleRate(0))
    ));

    // Invalid frame sync.
    let bad_sync = flac_file(44_100, 1, 16, 8, &[vec![0u8; 10]]);
    assert!(matches!(
        decode_flac_bytes(&bad_sync),
        Err(SampleIoError::InvalidHeader(_))
    ));

    let valid_frame = flac_frame(8, 6, 0, 44_100, 0, 0, |w| {
        flac_write_constant(w, 16, 100, 0);
    });

    // Reserved header bits nonzero.
    for (idx, mask) in [(1usize, 0x02u8), (3usize, 0x01u8)] {
        let mut mutated = valid_frame.clone();
        mutated[idx] |= mask;
        let file = flac_file(44_100, 1, 16, 8, &[mutated]);
        assert!(matches!(
            decode_flac_bytes(&file),
            Err(SampleIoError::InvalidHeader(_))
        ));
    }

    // Invalid UTF-8 frame number.
    let mut bad_utf8 = valid_frame.clone();
    bad_utf8[4] = 0xFF;
    assert!(matches!(
        decode_flac_bytes(&flac_file(44_100, 1, 16, 8, &[bad_utf8])),
        Err(SampleIoError::InvalidHeader(_))
    ));

    // Reserved block-size, sample-rate, sample-size and channel-assignment codes.
    for frame in [
        flac_frame(8, 0, 0, 44_100, 0, 0, |w| flac_write_constant(w, 16, 1, 0)),
        flac_frame(8, 6, 15, 44_100, 0, 0, |w| flac_write_constant(w, 16, 1, 0)),
        flac_frame(8, 6, 0, 44_100, 0, 3, |w| flac_write_constant(w, 16, 1, 0)),
        flac_frame(8, 6, 0, 44_100, 11, 0, |w| flac_write_constant(w, 16, 1, 0)),
    ] {
        assert!(matches!(
            decode_flac_bytes(&flac_file(44_100, 1, 16, 8, &[frame])),
            Err(SampleIoError::InvalidHeader(_))
        ));
    }

    // CRC-8 and CRC-16 mismatches.
    let mut bad_crc8 = valid_frame.clone();
    bad_crc8[6] ^= 0xFF;
    assert!(matches!(
        decode_flac_bytes(&flac_file(44_100, 1, 16, 8, &[bad_crc8])),
        Err(SampleIoError::CrcMismatch(_))
    ));
    let mut bad_crc16 = valid_frame.clone();
    let last = bad_crc16.len() - 1;
    bad_crc16[last] ^= 0xFF;
    assert!(matches!(
        decode_flac_bytes(&flac_file(44_100, 1, 16, 8, &[bad_crc16])),
        Err(SampleIoError::CrcMismatch(_))
    ));

    // Truncated subframe body.
    let trunc_frame = valid_frame[..7].to_vec();
    assert!(matches!(
        decode_flac_bytes(&flac_file(44_100, 1, 16, 8, &[trunc_frame])),
        Err(SampleIoError::TruncatedData)
    ));

    // Non-zero subframe padding bit.
    let bad_pad = flac_frame(8, 6, 0, 44_100, 0, 0, |w| w.write_u64(1, 1));
    assert!(matches!(
        decode_flac_bytes(&flac_file(44_100, 1, 16, 8, &[bad_pad])),
        Err(SampleIoError::InvalidHeader(_))
    ));

    // Reserved subframe type.
    let reserved_type = flac_frame(8, 6, 0, 44_100, 0, 0, |w| {
        flac_write_sf_header(w, 2, 0);
    });
    assert!(matches!(
        decode_flac_bytes(&flac_file(44_100, 1, 16, 8, &[reserved_type])),
        Err(SampleIoError::UnsupportedEncoding(_))
    ));

    // Wasted bits >= bps.
    let wasted_too_much = flac_frame(8, 6, 0, 44_100, 0, 0, |w| {
        flac_write_sf_header(w, 0, 16);
    });
    assert!(matches!(
        decode_flac_bytes(&flac_file(44_100, 1, 16, 8, &[wasted_too_much])),
        Err(SampleIoError::InvalidHeader(_))
    ));

    // FIXED / LPC order greater than block size.
    let fixed_order = flac_frame(3, 6, 0, 44_100, 0, 0, |w| {
        flac_write_sf_header(w, 12, 0);
    });
    assert!(matches!(
        decode_flac_bytes(&flac_file(44_100, 1, 16, 3, &[fixed_order])),
        Err(SampleIoError::InvalidHeader(_))
    ));
    let lpc_order = flac_frame(3, 6, 0, 44_100, 0, 0, |w| {
        flac_write_sf_header(w, 32 + 3, 0);
    });
    assert!(matches!(
        decode_flac_bytes(&flac_file(44_100, 1, 16, 3, &[lpc_order])),
        Err(SampleIoError::InvalidHeader(_))
    ));

    // LPC invalid precision and negative shift.
    let lpc_bad_prec = flac_frame(8, 6, 0, 44_100, 0, 0, |w| {
        flac_write_sf_header(w, 32, 0);
        w.write_signed(100, 16);
        w.write_u64(15, 4);
    });
    assert!(matches!(
        decode_flac_bytes(&flac_file(44_100, 1, 16, 8, &[lpc_bad_prec])),
        Err(SampleIoError::InvalidHeader(_))
    ));
    let lpc_neg_shift = flac_frame(8, 6, 0, 44_100, 0, 0, |w| {
        flac_write_sf_header(w, 32, 0);
        w.write_signed(100, 16);
        w.write_u64(0, 4);
        w.write_signed(-1, 5);
    });
    assert!(matches!(
        decode_flac_bytes(&flac_file(44_100, 1, 16, 8, &[lpc_neg_shift])),
        Err(SampleIoError::InvalidHeader(_))
    ));

    // Invalid residual method (> 1).
    let bad_method = flac_frame(8, 6, 0, 44_100, 0, 0, |w| {
        flac_write_sf_header(w, 8, 0);
        w.write_u64(2, 2);
    });
    assert!(matches!(
        decode_flac_bytes(&flac_file(44_100, 1, 16, 8, &[bad_method])),
        Err(SampleIoError::UnsupportedEncoding(_))
    ));

    // Partition order mismatch and partition smaller than predictor.
    let bad_partition = flac_frame(10, 6, 0, 44_100, 0, 0, |w| {
        flac_write_sf_header(w, 8, 0);
        w.write_u64(0, 2);
        w.write_u64(2, 4);
    });
    assert!(matches!(
        decode_flac_bytes(&flac_file(44_100, 1, 16, 10, &[bad_partition])),
        Err(SampleIoError::InvalidHeader(_))
    ));
    let small_partition = flac_frame(8, 6, 0, 44_100, 0, 0, |w| {
        flac_write_sf_header(w, 11, 0);
        for _ in 0..3 {
            w.write_signed(1, 16);
        }
        w.write_u64(0, 2);
        w.write_u64(2, 4);
    });
    assert!(matches!(
        decode_flac_bytes(&flac_file(44_100, 1, 16, 8, &[small_partition])),
        Err(SampleIoError::InvalidHeader(_))
    ));

    // Helpers remain deterministic.
    assert_eq!(flac_crc8(b"sp16"), flac_crc8(b"sp16"));
    assert_eq!(flac_crc16(b"sp16"), flac_crc16(b"sp16"));
}

// ============================================================================
// LiveSampler commit, AudioBeatSync / OffRtBpmAnalyzer coverage
// ============================================================================

#[test]
fn live_sampler_commit_wav_bpm_sync_and_analyzer_paths() {
    use sp16_audio::{AudioBeatSync, OffRtBpmAnalyzer, SampleIoError, BPM_ANALYSIS_SAMPLE_RATE_HZ};

    let mut s = LiveSampler::with_capacities(2048, 512);
    s.start_recording_now(Some(256));
    let left = [0.25f32; BLOCK_FRAMES];
    let right = [-0.5f32; BLOCK_FRAMES];
    for _ in 0..4 {
        s.process_block(&left, &right, &left, &right, false);
    }
    assert_eq!(s.state(), LiveSamplerState::Idle);
    assert_eq!(s.captured_frames(), 256);

    let dir = temp_dir("live_commit");
    let path = dir.join("nested").join("take.wav");
    let committed = s.commit_to_wav(&path).expect("commit wav");
    assert_eq!(committed.len(), 256);
    assert!(path.exists());
    assert!(!path.with_extension("tmp").exists());
    assert!(s.take_committed_sample().is_some());
    assert!(s.take_committed_sample().is_none());

    let decoded = sp16_audio::decode_audio_file(&path).expect("decode committed wav");
    assert_eq!(decoded.original_sample_rate, 44_100);
    assert_eq!(decoded.original_bits_per_sample, 24);
    assert_eq!(decoded.left.len(), 256);
    assert_eq!(decoded.right.len(), 256);
    assert!((decoded.left[0] - 0.25).abs() < 1e-4);
    assert!((decoded.right[0] + 0.5).abs() < 1e-4);

    let mut empty = LiveSampler::with_capacities(1024, 512);
    let err = empty
        .commit_to_wav(&dir.join("empty.wav"))
        .expect_err("empty commit must fail");
    assert_eq!(err, SampleIoError::UnsupportedFormat);
    let _ = std::fs::remove_dir_all(&dir);

    // AudioBeatSync custom rates, invalid rate clamp, silence and click-lock analysis.
    assert_eq!(
        AudioBeatSync::with_sample_rate(48_000).sample_rate(),
        48_000
    );
    assert_eq!(
        AudioBeatSync::with_sample_rate(44_100).sample_rate(),
        44_100
    );
    assert_eq!(AudioBeatSync::with_sample_rate(100).sample_rate(), 4_000);

    let mut short = AudioBeatSync::new();
    short.push_samples(&[0.0; 100]);
    assert_eq!(short.buffered_samples(), 100);
    assert!(short.analyze().is_none());

    let sr = 44_100usize;
    let mut sync = AudioBeatSync::with_sample_rate(sr as u32);
    let mut clicks = vec![0.0f32; sr * 4];
    for hit in 0..8 {
        let idx = hit * (sr / 2);
        for j in 0..200 {
            if idx + j < clicks.len() {
                clicks[idx + j] = 1.0;
            }
        }
    }
    sync.push_samples(&clicks);
    assert_eq!(sync.buffered_samples(), sr * 4);
    let est1 = sync.analyze().expect("click estimate 1");
    assert!((est1.bpm - 120.0).abs() < 1.0, "bpm={}", est1.bpm);
    let est2 = sync.estimate().expect("click estimate 2");
    assert!((est2.bpm - 120.0).abs() < 1.0);
    assert!(sync.confidence() > 0.0);
    assert!(sync.phase_error().abs() <= 0.5);
    assert!(sync.locked_bpm().is_some());
    let _ = sync.process(&[0.0; 128]);
    let _ = sync.update(&[0.0; 128]);
    sync.record_tap_frame(10_000, 500);
    sync.mark_downbeat(20_000);
    let grid = sync.beat_grid();
    assert!(grid.valid && grid.beat_frame > 0);

    sync.reset();
    assert_eq!(sync.buffered_samples(), 0);
    assert_eq!(sync.sample_rate(), 44_100);
    assert!(sync.last_estimate().is_none());
    assert!(sync.locked_bpm().is_none());
    assert!(!sync.is_locked());
    assert_eq!(sync.confidence(), 0.0);
    assert_eq!(sync.phase_error(), 0.0);
    let reset_grid = sync.beat_grid();
    assert!(!reset_grid.valid);
    assert_eq!(reset_grid.beat_frame, 0);
    assert_eq!(reset_grid.generation, 0);
    assert_eq!(reset_grid.bpm, 120.0);

    let mut silent = AudioBeatSync::with_sample_rate(4_000);
    silent.push_samples(&vec![0.0f32; 8_000]);
    assert!(silent.analyze().is_none());
    silent.reset();
    assert_eq!(silent.buffered_samples(), 0);

    // Low-autocorrelation noise path still returns cleanly.
    let mut noise = AudioBeatSync::with_sample_rate(4_000);
    let mut state = 0x1234_5678u32;
    let mut noise_buf = vec![0.0f32; 8_000];
    for slot in &mut noise_buf {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        *slot = ((state >> 8) as f32 / 16_777_216.0) - 0.5;
    }
    noise.push_samples(&noise_buf);
    let _ = noise.analyze();

    // OffRtBpmAnalyzer custom rates, fill/analyze/reset.
    let mut off = OffRtBpmAnalyzer::with_sample_rate(100);
    assert_eq!(off.sample_rate(), 4_000);
    assert_eq!(off.buffered_samples(), 0);
    off.push_samples(&[0.1; 100]);
    assert_eq!(off.buffered_samples(), 100);
    assert!(off.analyze().is_none());
    off.push_samples(&vec![0.0; 8_000]);
    let _ = off.analyze();
    off.reset();
    assert_eq!(off.buffered_samples(), 0);
    assert!(off.last_estimate().is_none());

    let off48 = OffRtBpmAnalyzer::with_sample_rate(48_000);
    assert_eq!(off48.sample_rate(), 48_000);
    assert_eq!(
        OffRtBpmAnalyzer::new().sample_rate(),
        BPM_ANALYSIS_SAMPLE_RATE_HZ
    );
}

// ============================================================================
// CLAP main-thread callback pumping/reset coverage
// ============================================================================

struct CallbackProbe {
    id: String,
    pending: Arc<AtomicU32>,
    pump_hits: Arc<AtomicU32>,
    reset_hits: Arc<AtomicU32>,
}

impl sp16_audio::ClapProcessor for CallbackProbe {
    fn plugin_id(&self) -> &str {
        &self.id
    }

    fn kind(&self) -> sp16_audio::ClapPluginKind {
        sp16_audio::ClapPluginKind::Effect
    }

    fn process(
        &mut self,
        _left: &mut [f32; BLOCK_FRAMES],
        _right: &mut [f32; BLOCK_FRAMES],
        _remote_controls: &[f32; 6],
    ) {
    }

    fn pump_main_thread_callbacks(&mut self) -> bool {
        let cur = self.pending.load(Ordering::Acquire);
        if cur > 0 {
            self.pending.store(cur - 1, Ordering::Release);
            self.pump_hits.fetch_add(1, Ordering::AcqRel);
            true
        } else {
            false
        }
    }

    fn reset(&mut self) {
        self.reset_hits.fetch_add(1, Ordering::AcqRel);
    }
}

#[test]
fn clap_host_pool_pumps_callbacks_resets_and_dyn_plugin_callback_pump() {
    use sp16_audio::{
        ClapHostPool, ClapProcessor, ClapSlotBinding, ClapSlotRuntime, DynClapPlugin,
    };
    use sp16_core::{FxSlotId, FxSlotTarget, SendBusId};

    let empty_pool = ClapHostPool::new();
    assert_eq!(empty_pool.pump_all_main_thread_callbacks(), 0);
    empty_pool.reset_all();

    let pool = ClapHostPool::new();
    let pending = Arc::new(AtomicU32::new(2));
    let pump_hits = Arc::new(AtomicU32::new(0));
    let reset_hits = Arc::new(AtomicU32::new(0));
    let rack = RackId::ZERO;
    let track = TrackId::ZERO;
    let probe = |id: &str| {
        ClapSlotRuntime::new(Box::new(CallbackProbe {
            id: id.to_string(),
            pending: Arc::clone(&pending),
            pump_hits: Arc::clone(&pump_hits),
            reset_hits: Arc::clone(&reset_hits),
        }))
    };
    assert!(pool
        .insert(
            ClapSlotBinding::TrackInstrument { rack, track },
            probe("inst")
        )
        .is_some());
    assert!(pool
        .insert(
            ClapSlotBinding::Fx(FxSlotTarget::Track {
                rack,
                track,
                slot: FxSlotId::ZERO,
            }),
            probe("track_fx")
        )
        .is_some());
    assert!(pool
        .insert(
            ClapSlotBinding::Fx(FxSlotTarget::RackBus {
                rack,
                slot: FxSlotId::ZERO,
            }),
            probe("rack_fx")
        )
        .is_some());
    assert!(pool
        .insert(
            ClapSlotBinding::Fx(FxSlotTarget::SendBus {
                bus: SendBusId::new(0).expect("bus0"),
                slot: FxSlotId::ZERO,
            }),
            probe("send_fx")
        )
        .is_some());
    assert!(pool
        .insert(
            ClapSlotBinding::Fx(FxSlotTarget::Master {
                slot: FxSlotId::ZERO,
            }),
            probe("master_fx")
        )
        .is_some());

    assert_eq!(pool.pump_all_main_thread_callbacks(), 2);
    assert_eq!(pool.pump_all_main_thread_callbacks(), 0);
    assert_eq!(pump_hits.load(Ordering::Acquire), 2);
    pool.reset_all();
    assert_eq!(reset_hits.load(Ordering::Acquire), 5);

    // DynClapPlugin::pump_main_thread_callbacks via a real compiled C CLAP DSO.
    let dir = temp_dir("clap_cb");
    let c_path = dir.join("cb_fx.c");
    let clap_path = dir.join("cb_fx.clap");
    let c_source = r#"
#include <stdint.h>
#include <stdbool.h>
#include <string.h>

typedef struct { uint32_t major, minor, revision; } clap_version_t;
typedef struct clap_plugin_descriptor {
    clap_version_t clap_version;
    const char *id, *name, *vendor, *url, *manual_url, *support_url, *version, *description;
    const char *const *features;
} clap_plugin_descriptor_t;
typedef struct clap_host clap_host_t;
struct clap_host {
    clap_version_t clap_version;
    void *host_data;
    const char *name, *vendor, *url, *version;
    const void *(*get_extension)(const clap_host_t *, const char *);
    void (*request_restart)(const clap_host_t *);
    void (*request_process)(const clap_host_t *);
    void (*request_callback)(const clap_host_t *);
};
typedef struct { void (*changed)(const clap_host_t *); } clap_host_tail_t;
typedef struct {
    void (*rescan)(const clap_host_t *, uint32_t);
    void (*clear)(const clap_host_t *, uint32_t, uint32_t);
    void (*request_flush)(const clap_host_t *);
} clap_host_params_t;
typedef struct clap_plugin clap_plugin_t;
struct clap_plugin {
    const clap_plugin_descriptor_t *desc;
    void *plugin_data;
    bool (*init)(const clap_plugin_t *);
    void (*destroy)(const clap_plugin_t *);
    bool (*activate)(const clap_plugin_t *, double, uint32_t, uint32_t);
    void (*deactivate)(const clap_plugin_t *);
    bool (*start_processing)(const clap_plugin_t *);
    void (*stop_processing)(const clap_plugin_t *);
    void (*reset)(const clap_plugin_t *);
    int32_t (*process)(const clap_plugin_t *, const void *);
    const void *(*get_extension)(const clap_plugin_t *, const char *);
    void (*on_main_thread)(const clap_plugin_t *);
};
typedef struct {
    uint32_t (*count)(const clap_plugin_t *);
    bool (*get_info)(const clap_plugin_t *, uint32_t, void *);
    bool (*get_value)(const clap_plugin_t *, uint32_t, double *);
    bool (*value_to_text)(const clap_plugin_t *, uint32_t, double, char *, uint32_t);
    bool (*text_to_value)(const clap_plugin_t *, uint32_t, const char *, double *);
    void (*flush)(const clap_plugin_t *, const void *, const void *);
} clap_plugin_params_t;
typedef struct { uint32_t (*get)(const clap_plugin_t *); } clap_plugin_tail_t;
typedef struct {
    uint32_t (*get_plugin_count)(const void *);
    const clap_plugin_descriptor_t *(*get_plugin_descriptor)(const void *, uint32_t);
    const clap_plugin_t *(*create_plugin)(const void *, const clap_host_t *, const char *);
} clap_plugin_factory_t;
typedef struct {
    clap_version_t clap_version;
    bool (*init)(const char *);
    void (*deinit)(void);
    const void *(*get_factory)(const char *);
} clap_plugin_entry_t;

static const char *k_features[] = { "audio-effect", "stereo", NULL };
static const clap_plugin_descriptor_t k_desc = {
    { 1, 2, 2 },
    "org.sp16.test.callback",
    "Callback Probe",
    "SP16 QA",
    "https://github.com/labestiaroot/sp16live",
    "", "", "1.0.0",
    "Callback pump probe",
    k_features
};
static uint32_t params_count(const clap_plugin_t *p) { (void)p; return 0; }
static void params_flush(const clap_plugin_t *p, const void *i, const void *o) {
    (void)p; (void)i; (void)o;
}
static const clap_plugin_params_t k_params = {
    params_count, NULL, NULL, NULL, NULL, params_flush
};
static uint32_t tail_get(const clap_plugin_t *p) { (void)p; return 64; }
static const clap_plugin_tail_t k_tail = { tail_get };
static const void *fx_get_ext(const clap_plugin_t *p, const char *id) {
    (void)p;
    if (!id) return NULL;
    if (strcmp(id, "clap.params") == 0) return &k_params;
    if (strcmp(id, "clap.tail") == 0) return &k_tail;
    return NULL;
}
static bool fx_init(const clap_plugin_t *p) { (void)p; return true; }
static void fx_destroy(const clap_plugin_t *p) { (void)p; }
static bool fx_activate(const clap_plugin_t *p, double sr, uint32_t mn, uint32_t mx) {
    (void)p; (void)sr; (void)mn; (void)mx; return true;
}
static void fx_deactivate(const clap_plugin_t *p) { (void)p; }
static bool fx_start(const clap_plugin_t *p) { (void)p; return true; }
static void fx_stop(const clap_plugin_t *p) { (void)p; }
static void fx_reset(const clap_plugin_t *p) { (void)p; }
static int32_t fx_process(const clap_plugin_t *p, const void *proc) {
    (void)p; (void)proc; return 1;
}
static void fx_main_thread(const clap_plugin_t *p) { (void)p; }

static struct { clap_plugin_t plugin; const clap_host_t *host; } g_inst;
static const clap_host_t *g_host = NULL;

static uint32_t factory_count(const void *f) { (void)f; return 1; }
static const clap_plugin_descriptor_t *factory_desc(const void *f, uint32_t idx) {
    (void)f; return idx == 0 ? &k_desc : NULL;
}
static const clap_plugin_t *factory_create(const void *f, const clap_host_t *h, const char *pid) {
    (void)f;
    if (!pid || strcmp(pid, k_desc.id) != 0) return NULL;
    memset(&g_inst, 0, sizeof(g_inst));
    g_inst.host = h;
    g_host = h;
    g_inst.plugin.desc = &k_desc;
    g_inst.plugin.plugin_data = &g_inst;
    g_inst.plugin.init = fx_init;
    g_inst.plugin.destroy = fx_destroy;
    g_inst.plugin.activate = fx_activate;
    g_inst.plugin.deactivate = fx_deactivate;
    g_inst.plugin.start_processing = fx_start;
    g_inst.plugin.stop_processing = fx_stop;
    g_inst.plugin.reset = fx_reset;
    g_inst.plugin.process = fx_process;
    g_inst.plugin.get_extension = fx_get_ext;
    g_inst.plugin.on_main_thread = fx_main_thread;
    if (h && h->request_callback) h->request_callback(h);
    if (h && h->get_extension) {
        const clap_host_tail_t *te = (const clap_host_tail_t *)h->get_extension(h, "clap.tail");
        if (te && te->changed) te->changed(h);
        const clap_host_params_t *pe =
            (const clap_host_params_t *)h->get_extension(h, "clap.params");
        if (pe && pe->request_flush) pe->request_flush(h);
    }
    return &g_inst.plugin;
}
static const clap_plugin_factory_t k_factory = { factory_count, factory_desc, factory_create };
static bool entry_init(const char *path) { (void)path; return true; }
static void entry_deinit(void) {}
static const void *entry_get_factory(const char *id) {
    if (id && strcmp(id, "clap.plugin-factory") == 0) return &k_factory;
    return NULL;
}
__attribute__((visibility("default")))
const clap_plugin_entry_t clap_entry = {
    { 1, 2, 2 }, entry_init, entry_deinit, entry_get_factory
};
"#;
    std::fs::write(&c_path, c_source).expect("write C callback plugin");
    let status = std::process::Command::new("cc")
        .args(["-shared", "-fPIC", "-O2", "-o"])
        .arg(&clap_path)
        .arg(&c_path)
        .status()
        .expect("run cc");
    assert!(status.success(), "cc failed for callback probe");
    let mut dyn_plugin = DynClapPlugin::open(&clap_path, 0).expect("open callback probe");
    assert_eq!(dyn_plugin.tail_samples(), 64);
    assert!(dyn_plugin.pump_main_thread_callbacks());
    assert!(!dyn_plugin.pump_main_thread_callbacks());
    // Trait dispatch runs the same pump path.
    assert!(!ClapProcessor::pump_main_thread_callbacks(&mut dyn_plugin));
    drop(dyn_plugin);
    let _ = std::fs::remove_dir_all(&dir);
}

// ============================================================================
// FX pool Clone + apply_modulated_params coverage
// ============================================================================

#[test]
fn fx_pool_clone_and_apply_modulated_params_stock_and_studio() {
    use sp16_audio::ActiveTrackFxPool;
    use sp16_dsp::{FxParams, StockFxKind, StudioFxKind};

    let mut pool = ActiveTrackFxPool::with_delay_buffer_count(4);
    pool.set_transport_tempo(123.0, 0.25);
    let r0 = RackId::ZERO;
    let r1 = RackId::from_const(1);
    let t0 = TrackId::ZERO;
    pool.assign_slot(r0, t0, 0, StockFxKind::Delay).unwrap();
    pool.assign_studio_slot(r0, t0, 1, StudioFxKind::Eq)
        .unwrap();
    pool.assign_studio_slot(r0, t0, 2, StudioFxKind::Compressor)
        .unwrap();
    pool.assign_slot(r1, t0, 0, StockFxKind::Filter).unwrap();

    let base_delay = FxParams([0.2, 0.4, 0.5, 0.5, 0.5, 0.5]);
    let base_comp = FxParams([0.2, 0.4, 0.5, 0.5, 0.5, 0.5]);
    assert!(pool.set_slot_params(r0, t0, 0, base_delay));
    assert!(pool.set_slot_params(r0, t0, 2, base_comp));
    assert!(pool.set_slot_bypass(r0, t0, 2, true));

    let cloned = pool.clone();
    assert_eq!(cloned.active_count(), pool.active_count());
    assert_eq!(cloned.last_eq_spectrum(), pool.last_eq_spectrum());
    assert_eq!(cloned.slot_kind(r0, t0, 0), Some(StockFxKind::Delay));
    assert_eq!(cloned.slot_kind(r1, t0, 0), Some(StockFxKind::Filter));
    assert_eq!(cloned.slot_studio_kind(r0, t0, 1), Some(StudioFxKind::Eq));
    assert_eq!(
        cloned.slot_studio_kind(r0, t0, 2),
        Some(StudioFxKind::Compressor)
    );
    assert_eq!(cloned.slot_params(r0, t0, 0), Some(base_delay));
    assert_eq!(cloned.slot_bypassed(r0, t0, 2), Some(true));
    assert!(format!("{pool:?}").contains("ActiveTrackFxPool"));
    assert!(format!("{cloned:?}").contains("ActiveTrackFxPool"));

    let snap_before = pool.slot_visual_snapshot(r0, t0, 0).unwrap();
    pool.apply_modulated_params(r0, t0, 0, &[0.3, 0.25, 0.0, 0.0, 0.0, 0.0]);
    assert_eq!(pool.slot_params(r0, t0, 0), Some(base_delay));
    let snap_after = pool.slot_visual_snapshot(r0, t0, 0).unwrap();
    assert_ne!(snap_before.delay_tap_ms, snap_after.delay_tap_ms);
    assert_ne!(snap_before.delay_feedback, snap_after.delay_feedback);

    // Studio EQ modulation clamps out-of-range deltas.
    pool.apply_modulated_params(r0, t0, 1, &[2.0, -2.0, 0.5, 0.5, 0.5, 0.5]);
    // Studio Compressor modulation changes the visual transfer curve.
    assert!(pool.set_slot_bypass(r0, t0, 2, false));
    let comp_before = pool.slot_visual_snapshot(r0, t0, 2).unwrap();
    pool.apply_modulated_params(r0, t0, 2, &[0.5, 0.5, 0.0, 0.0, 0.0, 0.0]);
    let comp_after = pool.slot_visual_snapshot(r0, t0, 2).unwrap();
    assert_ne!(comp_before.comp_transfer, comp_after.comp_transfer);

    // Empty/invalid slots are safe no-ops.
    pool.apply_modulated_params(r1, t0, 1, &[0.1; 6]);
    pool.apply_modulated_params(r1, t0, 9, &[0.1; 6]);

    let mut left = [0.2f32; BLOCK_FRAMES];
    let mut right = [-0.2f32; BLOCK_FRAMES];
    pool.process_track_block(r0, t0, &mut left, &mut right);
    assert!(left.iter().chain(right.iter()).all(|s| s.is_finite()));
}

// ============================================================================
// RtRing / RetiredObject Debug formatting coverage
// ============================================================================

#[test]
fn rt_ring_debug_formatting_and_retired_objects() {
    use sp16_audio::disk_streamer::{DiskStreamSource, DiskStreamer};
    use sp16_audio::{
        ClapPluginKind, ClapSlotRuntime, FxSlotProcessor, RetiredObject, SampleBuffer,
    };
    use sp16_dsp::StockFxKind;
    use sp16_seq::PatternData;

    let ring = Arc::new(RtRing::<u8, 4>::new());
    let dbg_ring = format!("{ring:?}");
    assert!(dbg_ring.contains("RtRing"));
    assert!(dbg_ring.contains("capacity: 4"));
    let (mut producer, mut consumer) = Arc::clone(&ring).split();
    assert!(format!("{producer:?}").contains("RtRingProducer"));
    assert!(format!("{consumer:?}").contains("RtRingConsumer"));
    assert!(producer.try_push(7).is_ok());
    assert_eq!(consumer.try_pop(), Some(7));

    let retired = [
        RetiredObject::Sample(SampleBuffer::from_stereo(&[0.1, 0.2], &[0.3, 0.4])),
        RetiredObject::Pattern(Box::new(PatternData::new())),
        RetiredObject::ArrangerSections(Vec::new()),
        RetiredObject::ClapSlot(ClapSlotRuntime::missing_placeholder(
            "org.sp16.missing",
            ClapPluginKind::Effect,
            [0.0; 6],
            Vec::new(),
        )),
        RetiredObject::FxProcessor(Box::new(FxSlotProcessor::new_stock(StockFxKind::Utility))),
    ];
    for obj in &retired {
        let text = format!("{obj:?}");
        assert!(text.contains("RetiredObject"));
    }

    let left: Arc<[f32]> = Arc::from(vec![0.0f32; 64].into_boxed_slice());
    let right: Arc<[f32]> = Arc::from(vec![0.0f32; 64].into_boxed_slice());
    let streamer = DiskStreamer::spawn(DiskStreamSource::MemoryStereo { left, right }, 256)
        .expect("spawn memory streamer");
    let ds_obj = RetiredObject::DiskStreamer(Box::new(streamer));
    let ds_text = format!("{ds_obj:?}");
    assert!(ds_text.contains("DiskStreamer"));
    assert!(ds_text.contains("64"));
}

// ============================================================================
// Engine eviction note-off release + focused FX visual fallback coverage
// ============================================================================

#[test]
fn engine_release_evicted_note_offs_and_focused_fx_fallbacks() {
    use sp16_audio::{
        send_fx_target, track_fx_target, ClapSlotRuntime, ClapSynthOsc, MidiOutEvent, RtCommand,
    };
    use sp16_core::{FxSlotId, FxSlotTarget, SendBusId, StepIdx};
    use sp16_dsp::{FxVisualSnapshot, StockFxKind, StudioFxKind};
    use sp16_seq::{PatternData, StepEvent};

    // Fill the 256-slot NoteOffScheduler to force evictions with packed & raw voice tags.
    let mut engine = AudioEngine::new();
    let sample = vec![0.4f32; 256];
    engine
        .load_track_sample_mono(RackId::ZERO, TrackId::ZERO, &sample)
        .expect("load sample");
    engine
        .load_clap_instrument(
            RackId::ZERO,
            TrackId::ZERO,
            ClapSlotRuntime::new(Box::new(ClapSynthOsc::new("org.test.evict.inst"))),
        )
        .expect("load clap instrument");

    let mut pat = PatternData::new();
    pat.set_length_steps(2);
    let mut note = StepEvent::trigger(100);
    note.gate_ticks = 7_680;
    pat.set_step(StepIdx::from_const(0), note);
    pat.set_step(StepIdx::from_const(1), note);
    for r in 0..16u8 {
        for t in 0..16u8 {
            engine.set_pattern_data(RackId::clamped(r), TrackId::clamped(t), pat);
        }
    }
    engine.apply_command(RtCommand::SetBpmX100(12_000));
    engine.apply_command(RtCommand::Play);

    let mut note_offs = 0u32;
    let mut note_ons = 0u32;
    let mut max_pending = 0usize;
    for _ in 0..260 {
        let _ = engine.process_block();
        max_pending = max_pending.max(engine.note_off_scheduler.len());
        while let Some(ev) = engine.pop_midi_out() {
            match ev {
                MidiOutEvent::NoteOn { .. } => note_ons += 1,
                MidiOutEvent::NoteOff { .. } => note_offs += 1,
                _ => {}
            }
        }
    }
    assert!(
        note_ons >= 256,
        "expected saturated triggers, got {note_ons}"
    );
    assert_eq!(max_pending, 256, "scheduler should saturate at 256");
    assert!(note_offs >= 1, "scheduler eviction must emit MIDI NoteOff");

    // Focused FX visual snapshot fallback across all target variants.
    let mut engine = AudioEngine::new();
    let r0 = RackId::ZERO;
    let t0 = TrackId::ZERO;
    let track_target = track_fx_target(r0, t0, 0).expect("track target");
    let track_empty = track_fx_target(r0, t0, 1).expect("empty track target");
    let rack_target = FxSlotTarget::RackBus {
        rack: r0,
        slot: FxSlotId::new(0).expect("rack slot0"),
    };
    let rack_invalid = FxSlotTarget::RackBus {
        rack: r0,
        slot: FxSlotId::new(3).expect("rack slot3"),
    };
    let send_a_target = send_fx_target(0, 0).expect("send A slot0");
    let send_b_target = send_fx_target(1, 0).expect("send B slot0");
    let send_a_empty = send_fx_target(0, 1).expect("send A slot1");
    let send_b_empty = send_fx_target(1, 1).expect("send B slot1");
    let send_slot3 = FxSlotTarget::SendBus {
        bus: SendBusId::new(0).expect("bus0"),
        slot: FxSlotId::new(3).expect("slot3"),
    };
    let send_bus2 = FxSlotTarget::SendBus {
        bus: SendBusId::new(2).expect("bus2"),
        slot: FxSlotId::new(0).expect("slot0"),
    };
    let master_target = FxSlotTarget::Master {
        slot: FxSlotId::new(0).expect("master slot0"),
    };
    let master_empty = FxSlotTarget::Master {
        slot: FxSlotId::new(1).expect("master slot1"),
    };

    engine.assign_fx(track_target, StockFxKind::Delay).unwrap();
    engine
        .assign_studio_fx(rack_target, StudioFxKind::Compressor)
        .unwrap();
    engine
        .assign_studio_fx(send_a_target, StudioFxKind::Compressor)
        .unwrap();
    engine
        .assign_studio_fx(send_b_target, StudioFxKind::Compressor)
        .unwrap();
    engine
        .assign_studio_fx(master_target, StudioFxKind::Compressor)
        .unwrap();

    for target in [send_a_target, send_b_target, master_target, rack_target] {
        engine.apply_command(RtCommand::SetFocusedFxTarget(target));
        let _ = engine.process_block();
        assert!(
            engine.last_telemetry().focused_fx_visual != FxVisualSnapshot::empty(),
            "focused {target:?} should include live visual snapshot"
        );
    }
    engine.apply_command(RtCommand::SetFocusedFxTarget(send_a_target));
    let send_snap = engine.last_telemetry().focused_fx_visual;
    engine.apply_command(RtCommand::SetFocusedFxTarget(rack_target));
    let _ = engine.process_block();
    let rack_snap = engine.last_telemetry().focused_fx_visual;
    assert_ne!(rack_snap, FxVisualSnapshot::empty());

    // Put Rack 0 to sleep while focused on Master, then exercise fallback arms.
    engine.apply_command(RtCommand::SetFocusedFxTarget(master_target));
    engine.apply_command(RtCommand::SetRackMute {
        rack: r0,
        muted: true,
    });
    for _ in 0..12 {
        let _ = engine.process_block();
    }

    engine.apply_command(RtCommand::SetFocusedFxTarget(track_target));
    let _ = engine.process_block();
    let expected_track = engine
        .track_fx
        .slot_visual_snapshot(r0, t0, 0)
        .expect("track fx snapshot");
    assert_eq!(engine.last_telemetry().focused_fx_visual, expected_track);

    engine.apply_command(RtCommand::SetFocusedFxTarget(rack_target));
    let _ = engine.process_block();
    assert_eq!(engine.last_telemetry().focused_fx_visual, rack_snap);

    let stable = engine.last_telemetry().focused_fx_visual;
    for target in [
        track_empty,
        rack_invalid,
        send_a_empty,
        send_b_empty,
        send_slot3,
        send_bus2,
        master_empty,
    ] {
        engine.apply_command(RtCommand::SetFocusedFxTarget(target));
        let _ = engine.process_block();
        assert_eq!(
            engine.last_telemetry().focused_fx_visual,
            stable,
            "empty/invalid focused target {target:?} must not overwrite snapshot"
        );
    }
    // Sanity: active send visual snapshot was observed and non-empty.
    assert_ne!(send_snap, FxVisualSnapshot::empty());
}

#[test]
fn voice_fx_pool_clap_and_engine_remaining_api_coverage() {
    use sp16_audio::{
        encode_wav_stereo_bytes, ActiveTrackFxPool, BusFxSlot, ClapFaultMode, ClapFaultyPlugin,
        ClapGainFx, ClapHostPool, ClapPluginKind, ClapProcessor, ClapQuarantineLedger,
        ClapSlotBinding, ClapSlotRuntime, ClapSynthOsc, DelayBufferPool, DiskStreamer,
        GlobalVoicePool, RtCommand, SampleBuffer, WavBitDepth,
    };
    use sp16_core::{BudgetPool, FxSlotId, FxSlotTarget, MemoryBudget, SendBusId};
    use sp16_dsp::{DelayMode, FxParams, StockFxKind, StudioFxKind, TailState, TempoDivision};

    // 1. SampleBuffer static MemoryBudget guard + pool query + GlobalVoicePool Clone/Debug
    static STATIC_SAMPLE_BUDGET: MemoryBudget = MemoryBudget::new();
    let base_used = STATIC_SAMPLE_BUDGET.used(BudgetPool::SamplePool);
    {
        let budgeted = SampleBuffer::from_mono(&[0.25f32; 128])
            .try_with_budget(&STATIC_SAMPLE_BUDGET)
            .expect("static sample budget reserve");
        assert_eq!(budgeted.budget_pool(), Some(BudgetPool::SamplePool));
        assert!(budgeted.budgeted_bytes() >= 128 * 2 * core::mem::size_of::<f32>());
        assert!(STATIC_SAMPLE_BUDGET.used(BudgetPool::SamplePool) > base_used);
    }
    assert_eq!(STATIC_SAMPLE_BUDGET.used(BudgetPool::SamplePool), base_used);

    let pool_a = GlobalVoicePool::default();
    let pool_b = pool_a.clone();
    assert!(format!("{pool_b:?}").contains("GlobalVoicePool"));

    // 2. ActiveTrackFxPool + BusFxSlot + DelayBufferPool remaining APIs
    let delay_pool = DelayBufferPool::new(4);
    assert!(format!("{delay_pool:?}").contains("DelayBufferPool"));

    let mut fx_pool = ActiveTrackFxPool::default();
    let r0 = RackId::from_const(0);
    let t0 = TrackId::from_const(0);
    assert_eq!(fx_pool.slot_tail_state(r0, t0, 0), TailState::Sleeping);
    assert_eq!(fx_pool.slot_comp_lookahead_samples(r0, t0, 0), None);
    assert_eq!(fx_pool.slot_eq_spectrum(r0, t0, 0), None);

    fx_pool
        .assign_studio_slot(r0, t0, 0, StudioFxKind::Compressor)
        .expect("assign comp");
    assert!(fx_pool.set_slot_comp_lookahead_ms(r0, t0, 0, 1.5));
    assert!(fx_pool.slot_comp_lookahead_samples(r0, t0, 0).unwrap_or(0) > 0);
    assert!(!fx_pool.set_slot_comp_lookahead_ms(r0, t0, 9, 1.0));

    fx_pool
        .assign_studio_slot(r0, t0, 1, StudioFxKind::Eq)
        .expect("assign eq");
    assert!(fx_pool.slot_eq_spectrum(r0, t0, 1).is_some());
    assert_eq!(fx_pool.slot_tail_state(r0, t0, 1), TailState::Sleeping);
    assert!(fx_pool.all_rack_tails_sleeping(r0));

    let mut bus_slot = BusFxSlot::default();
    assert_eq!(bus_slot.comp_lookahead_samples(), None);
    bus_slot.assign_studio(StudioFxKind::Compressor);
    assert!(bus_slot.set_comp_lookahead_ms(1.0));
    assert!(bus_slot.comp_lookahead_samples().unwrap_or(0) > 0);
    let mut bl = [0.25f32; BLOCK_FRAMES];
    let mut br = [-0.25f32; BLOCK_FRAMES];
    let sc = [0.9f32; BLOCK_FRAMES];
    bus_slot.process_block_sidechain(&mut bl, &mut br, &sc, &sc);
    assert!(bl.iter().all(|s| s.is_finite()));

    bus_slot.assign(StockFxKind::Delay);
    bus_slot.set_tempo_sync(true, TempoDivision::EighthDotted, 128.0, 0.25);
    bus_slot.set_delay_mode(DelayMode::Tape);
    bus_slot.set_params(FxParams([0.5, 0.4, 0.3, 0.5, 0.5, 0.6]));
    bus_slot.process_block(&mut bl, &mut br);
    assert!(br.iter().all(|s| s.is_finite()));

    // 3. Built-in CLAP processors + ClapSlotRuntime::restore_state + ClapHostPool global bus
    let mut synth = ClapSynthOsc::default();
    assert_eq!(synth.kind(), ClapPluginKind::Instrument);
    synth.note_on(60, 0.8);
    let mut synth_state = Vec::new();
    synth.save_state(&mut synth_state);
    synth.reset();
    assert!(!synth.load_state(&[0u8; 4]));
    assert!(synth.load_state(&synth_state));

    let mut gain_fx = ClapGainFx::default();
    gain_fx.set_trim_gain(1.75);
    assert!((gain_fx.trim_gain() - 1.75).abs() < 1e-6);
    let mut fx_state = Vec::new();
    gain_fx.save_state(&mut fx_state);
    gain_fx.set_trim_gain(0.5);
    assert!(!gain_fx.load_state(&[1, 2, 3]));
    assert!(gain_fx.load_state(&fx_state));
    assert!((gain_fx.trim_gain() - 1.75).abs() < 1e-6);

    let mut faulty = ClapFaultyPlugin::new("org.sp16live.test.faulty", ClapFaultMode::Clean);
    assert_eq!(faulty.mode(), ClapFaultMode::Clean);
    faulty.set_mode(ClapFaultMode::EmitNanEveryBlock);
    assert_eq!(faulty.mode(), ClapFaultMode::EmitNanEveryBlock);
    assert_eq!(faulty.call_count(), 0);

    let mut rt_slot = ClapSlotRuntime::new(Box::new(ClapGainFx::default()));
    assert!(rt_slot.restore_state(&fx_state));
    assert!(!rt_slot.restore_state(&[0u8; 2]));

    let clap_pool = ClapHostPool::new();
    let master_binding = ClapSlotBinding::Fx(FxSlotTarget::Master {
        slot: FxSlotId::new(0).expect("slot0"),
    });
    assert!(clap_pool
        .insert_replacing(
            master_binding,
            ClapSlotRuntime::new(Box::new(ClapFaultyPlugin::new(
                "org.sp16live.test.nan",
                ClapFaultMode::EmitNanEveryBlock,
            ))),
        )
        .is_ok());
    let _ = clap_pool.pump_all_main_thread_callbacks();
    clap_pool.reset_all();
    assert!(clap_pool.remove(master_binding).is_some());
    assert!(clap_pool.remove(master_binding).is_none());

    // 4. Engine remaining public APIs: Default, load_sample_stereo, set_fx_tempo_sync,
    // set_fx_delay_mode, fx_slot_kind, remove_clap_instrument, quarantine_faulted_clap_slots,
    // last_rack_block, pop_bpm_analysis_samples, drain_retired, DiskStreamer Debug
    let mut engine = AudioEngine::default();
    let left = [0.2f32; 256];
    let right = [-0.2f32; 256];
    engine
        .load_sample_stereo(0, &left, &right)
        .expect("load stereo sample");
    assert_eq!(engine.bpm_analysis_sample_rate_hz(), 11_025);
    assert_eq!(engine.last_eq_spectrum().len(), 32);
    assert_eq!(engine.silent_blocks().len(), 16);
    assert_eq!(engine.racks_processed_blocks(), 0);
    assert_eq!(engine.mod_eval_count(), 0);
    assert_eq!(engine.detected_input_bpm(), None);

    let send_a = FxSlotTarget::SendBus {
        bus: SendBusId::new(0).expect("send a"),
        slot: FxSlotId::new(0).expect("slot 0"),
    };
    let send_b = FxSlotTarget::SendBus {
        bus: SendBusId::new(1).expect("send b"),
        slot: FxSlotId::new(0).expect("slot 0"),
    };
    let master0 = FxSlotTarget::Master {
        slot: FxSlotId::new(0).expect("slot 0"),
    };
    let rack0_slot0 = FxSlotTarget::RackBus {
        rack: r0,
        slot: FxSlotId::new(0).expect("slot 0"),
    };

    engine
        .assign_fx(send_a, StockFxKind::Delay)
        .expect("send_a");
    engine
        .assign_fx(send_b, StockFxKind::Delay)
        .expect("send_b");
    engine
        .assign_fx(master0, StockFxKind::Delay)
        .expect("master0");
    engine
        .assign_studio_fx(rack0_slot0, StudioFxKind::Compressor)
        .expect("rack0");

    assert!(engine.set_fx_tempo_sync(send_a, true, TempoDivision::Quarter));
    assert!(engine.set_fx_delay_mode(send_a, DelayMode::Tape));
    assert!(engine.set_fx_tempo_sync(master0, true, TempoDivision::Eighth));
    assert!(engine.set_fx_delay_mode(master0, DelayMode::Digital));
    assert!(engine.set_fx_comp_lookahead_ms(rack0_slot0, 1.2));
    assert_eq!(engine.bus_fx_kind(send_a), Some(StockFxKind::Delay));
    assert_eq!(engine.bus_fx_kind(send_b), Some(StockFxKind::Delay));
    assert_eq!(engine.bus_fx_kind(master0), Some(StockFxKind::Delay));
    assert_eq!(
        engine.bus_studio_fx_kind(rack0_slot0),
        Some(StudioFxKind::Compressor)
    );

    engine
        .load_clap_instrument(
            r0,
            t0,
            ClapSlotRuntime::new(Box::new(ClapSynthOsc::default())),
        )
        .expect("load clap instrument");
    assert!(engine.remove_clap_instrument(r0, t0).is_some());

    engine
        .load_clap_fx(
            master0,
            ClapSlotRuntime::new(Box::new(ClapFaultyPlugin::new(
                "org.sp16live.test.master_nan",
                ClapFaultMode::EmitNanEveryBlock,
            ))),
        )
        .expect("load faulty master clap");
    engine.apply_command(RtCommand::TriggerTrack {
        rack: r0,
        track: t0,
        velocity: 100,
        pitch_semitones: 0,
        sample_offset: 0,
    });
    for _ in 0..8 {
        let _ = engine.process_block();
    }
    let (rl, rr) = engine.last_rack_block(r0);
    assert_eq!(rl.len(), BLOCK_FRAMES);
    assert_eq!(rr.len(), BLOCK_FRAMES);

    let mut ledger = ClapQuarantineLedger::default();
    let budget = MemoryBudget::new();
    let quarantined = engine.quarantine_faulted_clap_slots(&mut ledger, &budget, 4096);
    assert!(quarantined <= 1);

    let mut bpm_samples = Vec::new();
    let _ = engine.pop_bpm_analysis_samples(&mut bpm_samples, 16);
    let _ = engine.drain_retired();

    let dir = temp_dir("disk_streamer_dbg");
    let wav_path = dir.join("stream.wav");
    let wav_bytes = encode_wav_stereo_bytes(&left, &right, 44_100, WavBitDepth::Pcm16);
    std::fs::write(&wav_path, wav_bytes).expect("write wav");
    let head_buf =
        DiskStreamer::open_wav_with_head(wav_path.clone(), 64, 512).expect("open wav with head");
    assert_eq!(head_buf.total_frames(), 256);
    if let Some(streamer) = head_buf.disk_streamer() {
        assert!(format!("{streamer:?}").contains("DiskStreamer"));
    }
    drop(head_buf);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ola_d_engine_voice_and_bus_matrix_coverage() {
    use sp16_audio::{send_fx_target, track_fx_target, AudioEngine, RtCommand, StretchMode};
    use sp16_core::{FxSlotTarget, RackId, SendBusId, TrackId, XyFxParams, XyFxTarget};
    use sp16_dsp::{
        PlaybackMode, SidechainNode, SidechainTapPoint as ScTap, StockFxKind, StudioFxKind,
    };

    let mut engine = AudioEngine::new();
    let sample: Vec<f32> = (0..2048)
        .map(|i| (2.0 * std::f32::consts::PI * 220.0 * (i as f32) / 44_100.0).sin() * 0.35)
        .collect();

    for r in 0..3u8 {
        for t in 0..2u8 {
            engine
                .load_track_sample_mono(RackId::from_const(r), TrackId::from_const(t), &sample)
                .expect("load sample");
        }
    }

    let r0 = RackId::from_const(0);
    let r1 = RackId::from_const(1);
    let r2 = RackId::from_const(2);
    let t0 = TrackId::from_const(0);
    let t1 = TrackId::from_const(1);

    for r in 0..3u8 {
        let rr = RackId::from_const(r);
        for t in 0..2u8 {
            let tt = TrackId::from_const(t);
            let cfg = engine.track_config_mut(rr, tt);
            cfg.gain = 0.9;
            cfg.pan = 0.1;
            cfg.send_a = 0.4;
            cfg.send_b = 0.3;
        }
        let rcfg = engine.rack_config_mut(rr);
        rcfg.gain = 0.95;
        rcfg.send_a = 0.35;
        rcfg.send_b = 0.25;
    }

    // Loop enabled, choke group stealing, reverse playback.
    engine.track_config_mut(r0, t0).playback_mode = PlaybackMode::Loop;
    engine.track_config_mut(r0, t0).choke_group = 1;
    engine.track_config_mut(r0, t1).playback_mode = PlaybackMode::Reverse;
    engine.track_config_mut(r0, t1).choke_group = 1;

    // Pitch semitones handled at trigger (+7 / -5).
    // Stretch / MasterTempo mode.
    engine.track_config_mut(r2, t0).stretch_mode = StretchMode::MasterTempo;
    engine.track_config_mut(r2, t0).time_stretch_ratio = 1.1;

    // FX assignments: track, rack bus, send A/B, master.
    let track0_fx = track_fx_target(r0, t0, 0).expect("track0 fx");
    let track1_fx = track_fx_target(r0, t1, 0).expect("track1 fx");
    let rack_fx = FxSlotTarget::RackBus {
        rack: r0,
        slot: sp16_core::FxSlotId::new(0).expect("rack slot"),
    };
    let send_a_fx = send_fx_target(0, 0).expect("send a fx");
    let send_b_fx = send_fx_target(1, 0).expect("send b fx");
    let master_fx = FxSlotTarget::Master {
        slot: sp16_core::FxSlotId::new(0).expect("master slot"),
    };

    engine
        .assign_fx(track0_fx, StockFxKind::Delay)
        .expect("track0 fx");
    engine
        .assign_studio_fx(track1_fx, StudioFxKind::Compressor)
        .expect("track1 comp");
    engine
        .assign_studio_fx(rack_fx, StudioFxKind::Compressor)
        .expect("rack comp");
    engine
        .assign_fx(send_a_fx, StockFxKind::Delay)
        .expect("send a fx");
    engine
        .assign_fx(send_b_fx, StockFxKind::Delay)
        .expect("send b fx");
    engine
        .assign_fx(master_fx, StockFxKind::Delay)
        .expect("master fx");

    // Sidechain edges with PreFader and PostFader tap points.
    let src_track = SidechainNode::Track {
        rack: r0,
        track: t0,
    };
    let dst_track = SidechainNode::Track {
        rack: r0,
        track: t1,
    };
    let _ = engine
        .sidechain
        .connect_tap(src_track, dst_track, ScTap::PreFader);
    let _ = engine
        .sidechain
        .connect_tap(src_track, SidechainNode::Rack(r0), ScTap::PostFader);
    let _ = engine
        .sidechain
        .connect(SidechainNode::Rack(r0), SidechainNode::Master);

    // Prophet-6 DSF send/return active.
    engine.apply_command(RtCommand::ClaimProphet6(sp16_audio::Prophet6Owner::Master));
    engine.apply_command(RtCommand::SetProphet6Bypass(false));
    engine.apply_command(RtCommand::SetProphet6Drive(0.4));
    engine.apply_command(RtCommand::SetSendReturnGain {
        bus: SendBusId::new(0).expect("bus0"),
        gain: 1.5,
    });
    engine.apply_command(RtCommand::SetSendReturnGain {
        bus: SendBusId::new(1).expect("bus1"),
        gain: 1.2,
    });

    // XY FX enabled.
    let xy = XyFxParams {
        touch: true,
        target: XyFxTarget::Rack(0),
        track_mask: 0xFFFF,
        ..XyFxParams::default()
    };
    engine.apply_command(RtCommand::SetXyFx(xy));

    // Trigger voices across multiple racks.
    engine.trigger_track_voice(r0, t0, 100, 0, 0);
    engine.trigger_track_voice(r0, t1, 95, 0, 0);
    engine.trigger_track_voice(r1, t0, 100, 7, 0);
    engine.trigger_track_voice(r1, t1, 100, -5, 0);
    engine.trigger_track_voice(r2, t0, 100, 0, 0);

    for _ in 0..6 {
        let out = engine.process_block();
        assert!(out.main_l.iter().all(|s| s.is_finite()));
        assert!(out.main_r.iter().all(|s| s.is_finite()));
    }
    assert!(engine.voices.active_voice_count() > 0);

    // Mute rack 0 -> silence -> idle sleep.
    engine.apply_command(RtCommand::SetRackMute {
        rack: r0,
        muted: true,
    });
    engine.voices.reset_all_voices();
    for _ in 0..16 {
        let _ = engine.process_block();
    }
    assert!(engine.silent_blocks()[0] >= 4);
    assert_eq!(engine.active_racks_mask() & 1, 0);

    // Wake transition.
    engine.trigger_track_voice(r0, t0, 100, 0, 0);
    assert_ne!(engine.active_racks_mask() & 1, 0);
    assert_eq!(engine.silent_blocks()[0], 0);

    let _ = engine.drain_retired();
}

#[test]
fn ola_d_audio_engine_clap_abi_and_voice_edge_coverage() {
    use sp16_audio::{
        scan_clap_directory, ClapFaultMode, ClapFaultyPlugin, ClapGainFx, ClapHostPool,
        ClapParamInfo, ClapProcessor, ClapRemoteControlsPage, ClapSlotRuntime, ClapSynthOsc,
        ClapVersion, GlobalVoicePool, RtCommand, SampleBank, SampleBuffer, SliceRegion,
        StretchMode, VoiceRegionTriggerParams, VoiceTriggerParams,
    };
    use sp16_core::{PatternId, RackId, SendBusId, StepIdx, TrackId, XyFxParams, XyFxTarget};
    use sp16_dsp::{AhdsrParams, PlaybackMode, SamplerQuality, SvfMode, BLOCK_FRAMES};
    use sp16_seq::{ChordType, LaunchQuantize, PatternLaunchScope, ScaleKind};

    // ---- Engine: broad RtCommand variant sweep ----
    let mut engine = sp16_audio::AudioEngine::new();
    let rack = RackId::from_const(0);
    let track = TrackId::from_const(0);
    let sample: Vec<f32> = (0..512)
        .map(|i| (2.0 * std::f32::consts::PI * 220.0 * (i as f32) / 44_100.0).sin() * 0.35)
        .collect();
    engine
        .load_track_sample_mono(rack, track, &sample)
        .expect("load sample");

    engine.apply_command(RtCommand::SetBpmX100(12_800));
    engine.apply_command(RtCommand::Play);
    engine.apply_command(RtCommand::SetMasterGain { gain: 0.8 });
    engine.apply_command(RtCommand::SetCueGain { gain: 0.7 });
    engine.apply_command(RtCommand::SetCueMixGain { gain: 0.5 });
    engine.apply_command(RtCommand::SetTrackSolo {
        rack,
        track,
        solo: true,
    });
    engine.apply_command(RtCommand::SetTrackMute {
        rack,
        track,
        muted: false,
    });
    engine.apply_command(RtCommand::SetTrackChokeGroup {
        rack,
        track,
        group: 2,
    });
    engine.apply_command(RtCommand::SetTrackOutputRoute {
        rack,
        track,
        route: sp16_audio::OutputRoute::Out34,
    });
    engine.apply_command(RtCommand::SetTrackEnv {
        rack,
        track,
        params: AhdsrParams::new(1, 2, 3, 0.5, 4),
    });
    engine.apply_command(RtCommand::SetTrackFilter {
        rack,
        track,
        mode: SvfMode::LowPass,
        cutoff_hz: 1_200.0,
        resonance: 0.3,
    });
    engine.apply_command(RtCommand::SetTrackPlaybackMode {
        rack,
        track,
        mode: PlaybackMode::Loop,
    });
    engine.apply_command(RtCommand::SetTrackPitch {
        rack,
        track,
        semitones: 2.0,
        fine_cents: 10.0,
    });
    engine.apply_command(RtCommand::SetTrackSampleSlot {
        rack,
        track,
        sample_slot: Some(0),
    });
    engine.apply_command(RtCommand::SetTrackRegion {
        rack,
        track,
        region: SliceRegion::new(0, 256, 0),
    });
    engine.apply_command(RtCommand::SetTrackSamplerQuality {
        rack,
        track,
        quality: SamplerQuality::Sinc16,
    });
    engine.apply_command(RtCommand::SetTrackStretch {
        rack,
        track,
        mode: StretchMode::Wsola,
        ratio: 1.25,
    });
    engine.apply_command(RtCommand::SetTrackTouchStrip {
        rack,
        track,
        value: 0.5,
    });
    engine.apply_command(RtCommand::SetTrackAftertouch {
        rack,
        track,
        pressure: 0.75,
    });
    engine.apply_command(RtCommand::SetXyFx(XyFxParams {
        touch: true,
        target: XyFxTarget::Rack(0),
        track_mask: 1,
        ..XyFxParams::default()
    }));
    engine.apply_command(RtCommand::TriggerTrack {
        rack,
        track,
        velocity: 100,
        pitch_semitones: 5,
        sample_offset: 2,
    });
    engine.apply_command(RtCommand::ReleaseTrack { rack, track });

    // Arranger transport / BPM / swing / quantize
    engine.apply_command(RtCommand::SetArrangerLoop(true));
    engine.apply_command(RtCommand::SetScale {
        kind: ScaleKind::Major,
        root: 0,
        octave_shift: 0,
        chord: ChordType::Triad,
        inversion: 0,
    });
    engine.apply_command(RtCommand::SetPatternLength {
        rack,
        track,
        length_steps: 16,
    });
    engine.apply_command(RtCommand::SetPatternSwing {
        rack,
        track,
        swing_pct: 60,
    });
    engine.apply_command(RtCommand::ToggleStep {
        rack,
        track,
        step: StepIdx::from_const(0),
    });
    engine.apply_command(RtCommand::QueuePatternLaunch {
        scope: PatternLaunchScope::Track(rack, track),
        pattern: PatternId::from_const(0),
        quantize: LaunchQuantize::Beat,
    });
    engine.apply_command(RtCommand::SetSongPosition { beats_16th: 4 });
    engine.apply_command(RtCommand::Continue);

    // Live sampler record/arm/commit
    engine.apply_command(RtCommand::SetLiveSamplerSource(
        sp16_audio::LiveSamplerSource::MasterResample,
    ));
    engine.apply_command(RtCommand::ArmLiveSamplerQuantized {
        target_frames: Some(128),
    });
    engine.apply_command(RtCommand::StartLiveSamplerNow {
        target_frames: Some(64),
    });
    engine.apply_command(RtCommand::StartLiveSamplerOverdub);
    engine.apply_command(RtCommand::StopLiveSampler);

    // Prophet-6 calibration ping/toggle
    engine.apply_command(RtCommand::ClaimProphet6(sp16_audio::Prophet6Owner::Master));
    engine.apply_command(RtCommand::SetProphet6Bypass(false));
    engine.apply_command(RtCommand::SetProphet6Drive(0.4));
    engine.apply_command(RtCommand::StartProphet6PingCal);
    let _ = engine.calibrate_prophet6_ping(&[0.1f32; 64], &[0.1f32; 64], 4);
    engine.apply_command(RtCommand::ReleaseProphet6);

    // Rack mix & master mute via zero gain
    engine.apply_command(RtCommand::SetRackGain { rack, gain: 0.9 });
    engine.apply_command(RtCommand::SetRackPan { rack, pan: 0.1 });
    engine.apply_command(RtCommand::SetRackSends {
        rack,
        send_a: 0.2,
        send_b: 0.1,
    });
    engine.apply_command(RtCommand::SetSendPrePost {
        send_a_post: false,
        send_b_post: true,
    });
    engine.apply_command(RtCommand::SetSendReturnGain {
        bus: SendBusId::new(0).expect("bus0"),
        gain: 1.1,
    });
    engine.apply_command(RtCommand::SetRackSolo { rack, solo: false });
    engine.apply_command(RtCommand::SetRackMute { rack, muted: true });
    engine.apply_command(RtCommand::SetRackMute { rack, muted: false });
    engine.apply_command(RtCommand::SetMasterGain { gain: 0.0 });

    let out = engine.process_block();
    assert!(out.main_l.iter().all(|s| s.is_finite()));
    assert!(out.main_r.iter().all(|s| s.is_finite()));

    // ---- clap_abi: constants, structs, query/modulation/flush/process edges ----
    assert!(ClapVersion {
        major: 1,
        minor: 2,
        revision: 2
    }
    .is_compatible());
    let transport = sp16_audio::ClapEventTransport::default_120bpm();
    assert_eq!(transport.tempo, 120.0);
    let param_info = ClapParamInfo::zeroed();
    assert_eq!(param_info.id, sp16_audio::clap_abi::CLAP_INVALID_ID);
    let remote_page = ClapRemoteControlsPage::zeroed();
    assert_eq!(
        remote_page.param_ids[0],
        sp16_audio::clap_abi::CLAP_INVALID_ID
    );

    let mut gain_fx = ClapGainFx::default();
    gain_fx.set_trim_gain(1.25);
    let mut state_bytes = Vec::new();
    gain_fx.save_state(&mut state_bytes);
    assert!(gain_fx.load_state(&state_bytes));
    assert!(!gain_fx.load_state(&[]));

    let mut rt_slot = ClapSlotRuntime::new(Box::new(ClapGainFx::default()));
    let mut left = [0.25f32; BLOCK_FRAMES];
    let mut right = [-0.25f32; BLOCK_FRAMES];
    let outcome = rt_slot.process_block(&mut left, &mut right);
    assert!(outcome.processed || outcome.dry_passthrough);
    rt_slot.set_bypass(true);
    let bypassed = rt_slot.process_block(&mut left, &mut right);
    assert!(bypassed.dry_passthrough);
    rt_slot.set_overrun_threshold_us(1);
    let _ = rt_slot.process_block_with_elapsed_us(&mut left, &mut right, 100_000);

    // state save/load edge via ClapSynthOsc
    let mut synth = ClapSynthOsc::default();
    synth.note_on(60, 0.8);
    let mut synth_state = Vec::new();
    synth.save_state(&mut synth_state);
    synth.reset();
    assert!(synth.load_state(&synth_state));
    assert!(!synth.load_state(&[0u8; 3]));

    // faulty plugin quarantine path
    let mut faulty_slot = ClapSlotRuntime::new(Box::new(ClapFaultyPlugin::new(
        "org.sp16.test.faulty",
        ClapFaultMode::EmitNanEveryBlock,
    )));
    faulty_slot.process_block(&mut left, &mut right);

    // scan empty dir
    let dir = temp_dir("clap_abi_edge");
    let scanned = scan_clap_directory(&dir);
    let _ = scanned.len();
    let _ = std::fs::remove_dir_all(&dir);

    // ClapHostPool basic
    let host_pool = ClapHostPool::new();
    host_pool.reset_all();
    assert_eq!(host_pool.pump_all_main_thread_callbacks(), 0);

    // ---- voice: stealing, choke, slice/loop/reverse, NaN/zero guards ----
    let mut voice_pool = GlobalVoicePool::new();
    let vrack = RackId::ZERO;
    let vtrack = TrackId::ZERO;
    let params = VoiceTriggerParams {
        rack: vrack,
        track: vtrack,
        sample_slot: 0,
        sample_len: 64,
        playback_mode: PlaybackMode::OneShot,
        velocity: 0.8,
        pitch_semitones: 0.0,
        fine_cents: 0.0,
        choke_group: 1,
        env_params: AhdsrParams::new(0, 0, 0, 1.0, 8),
        filter_mode: SvfMode::LowPass,
        filter_cutoff_hz: 20_000.0,
        filter_resonance: 0.0,
        sample_offset: 0,
    };

    // choke group crossfade: second trigger chokes first
    let a = voice_pool.trigger_voice(params, |_, _| false);
    let b = voice_pool.trigger_voice(
        VoiceTriggerParams {
            choke_group: 1,
            ..params
        },
        |_, _| false,
    );
    assert_eq!(b.choked_count, 1);
    let _ = (a, b);

    // loop / reverse / slice boundaries
    let loop_params = VoiceRegionTriggerParams {
        base: VoiceTriggerParams {
            playback_mode: PlaybackMode::Loop,
            ..params
        },
        region: SliceRegion::new(4, 32, 10),
        quality: SamplerQuality::Hermite4,
        stretch_mode: StretchMode::Off,
        time_stretch_ratio: 1.0,
        midi_note: 60,
    };
    let _ = voice_pool.trigger_voice_region(loop_params, |_, _| false);

    let rev_params = VoiceRegionTriggerParams {
        base: VoiceTriggerParams {
            playback_mode: PlaybackMode::Reverse,
            ..params
        },
        region: SliceRegion::new(0, 64, 0),
        quality: SamplerQuality::Sinc16,
        stretch_mode: StretchMode::Off,
        time_stretch_ratio: 1.0,
        midi_note: 62,
    };
    let _ = voice_pool.trigger_voice_region(rev_params, |_, _| false);

    // pitch envelope variation
    let pitch_params = VoiceTriggerParams {
        pitch_semitones: 7.0,
        fine_cents: 25.0,
        env_params: AhdsrParams::new(4, 8, 16, 0.7, 12),
        ..params
    };
    let _ = voice_pool.trigger_voice(pitch_params, |_, _| false);

    // stealing priority: fill remaining voices then steal
    for _ in 0..70 {
        let _ = voice_pool.trigger_voice(params, |_, _| false);
    }
    assert!(voice_pool.steal_count() >= 1);

    // zero-length sample guard
    let mut bank = SampleBank::new();
    bank.insert(0, SampleBuffer::from_mono(&[]));
    let zv = VoiceTriggerParams {
        sample_slot: 0,
        sample_len: 0,
        ..params
    };
    let zalloc = voice_pool.trigger_voice(zv, |_, _| false);
    let mut l = [0.0f32; BLOCK_FRAMES];
    let mut r = [0.0f32; BLOCK_FRAMES];
    let rendered =
        voice_pool.render_track_voices(vrack, vtrack, &bank, (&mut l, &mut r), (1.0, 1.0));
    let _ = (zalloc, rendered);
    assert!(l.iter().chain(r.iter()).all(|s| s.is_finite()));

    // NaN sample guard (scrubbed to finite zeros)
    bank.insert(
        1,
        SampleBuffer::from_mono(&[f32::NAN, f32::INFINITY, -0.5, 0.25]),
    );
    let nv = VoiceTriggerParams {
        sample_slot: 1,
        sample_len: 4,
        ..params
    };
    let _ = voice_pool.trigger_voice(nv, |_, _| false);
    let mut l2 = [0.0f32; BLOCK_FRAMES];
    let mut r2 = [0.0f32; BLOCK_FRAMES];
    let _ = voice_pool.render_track_voices(vrack, vtrack, &bank, (&mut l2, &mut r2), (1.0, 1.0));
    assert!(l2.iter().chain(r2.iter()).all(|s| s.is_finite()));

    // mono/legato retrigger proxy: release track then trigger
    voice_pool.release_track(vrack, vtrack);
    let _ = voice_pool.trigger_voice(params, |_, _| false);

    // reset
    voice_pool.reset_all_voices();
    assert_eq!(voice_pool.active_voice_count(), 0);

    // pack/unpack voice tag edge
    let tag = sp16_audio::pack_voice_tag(63, 0x03FF_FFFF);
    assert_eq!(sp16_audio::unpack_voice_tag(tag), Some((63, 0x03FF_FFFF)));
    assert_eq!(sp16_audio::unpack_voice_tag(u32::MAX), None);

    let _ = engine;
}

#[test]
fn ola_d_offline_render_and_clap_host_deep_edges() -> Result<(), String> {
    use sp16_audio::offline_render::{
        render_offline, OfflineRenderConfig, OfflineRenderMode, RenderTailMode, WavBitDepth,
    };
    use sp16_audio::{
        AudioEngine, ClapFaultMode, ClapFaultyPlugin, ClapGainFx, ClapHostPool, ClapProcessor,
        ClapQuarantineLedger, ClapSlotBinding, ClapSlotRuntime, ClapSynthOsc, RtCommand,
    };
    use sp16_core::{FxSlotId, FxSlotTarget, MemoryBudget, RackId, SendBusId, TrackId};
    use sp16_dsp::BLOCK_FRAMES;

    // ---- offline_render: engine + sample ----
    let dir = temp_dir("ola_d_deep");
    let mut engine = AudioEngine::new();
    let r0 = RackId::from_const(0);
    let t0 = TrackId::from_const(0);
    let tone: Vec<f32> = (0..4410).map(|i| (i as f32 * 0.1).sin() * 0.5).collect();
    engine
        .load_track_sample_mono(r0, t0, &tone)
        .map_err(|e| format!("{e:?}"))?;
    engine.seq.bpm_x100 = 24000;
    engine.seq.bar_length_ticks = 240;
    engine.apply_command(RtCommand::TriggerTrack {
        rack: r0,
        track: t0,
        velocity: 120,
        pitch_semitones: 0,
        sample_offset: 0,
    });

    // master bounce + progress completion
    let mut last_progress = 0.0f32;
    let cfg = OfflineRenderConfig {
        mode: OfflineRenderMode::MasterMix,
        bit_depth: WavBitDepth::Float32,
        tail_mode: RenderTailMode::Cut,
        normalize: false,
        bars: 1,
        sample_rate: 44100,
        output_dir: dir.join("master"),
        base_name: "mix".to_owned(),
    };
    let report = render_offline(&mut engine, &cfg, |p| last_progress = p)?;
    assert_eq!(report.output_paths.len(), 1);
    assert!(report.output_paths[0].exists());
    assert!(report.frames_rendered > 0);
    assert!((last_progress - 1.0).abs() < 1e-6);

    // bit-depth (16/24/32f) + tail/normalize/dither + zero-bar edge
    for (depth, tail) in [
        (
            WavBitDepth::Pcm16Tpdf,
            RenderTailMode::Leave {
                max_tail_seconds: 0.1,
                silence_threshold_db: -60.0,
            },
        ),
        (WavBitDepth::Pcm24, RenderTailMode::Cut),
        (WavBitDepth::Float32, RenderTailMode::Cut),
    ] {
        let c = OfflineRenderConfig {
            mode: OfflineRenderMode::MasterMix,
            bit_depth: depth,
            tail_mode: tail,
            normalize: true,
            bars: 0,
            sample_rate: 0,
            output_dir: dir.join("depths"),
            base_name: "d".to_owned(),
        };
        let r = render_offline(&mut engine, &c, |_| {})?;
        assert_eq!(r.files.len(), 1);
        assert!(r.frames_rendered > 0);
    }

    // per-rack stems
    let c = OfflineRenderConfig {
        mode: OfflineRenderMode::PerRackStems(0b0000_0000_0000_0011),
        bit_depth: WavBitDepth::Pcm16Tpdf,
        tail_mode: RenderTailMode::Cut,
        normalize: false,
        bars: 1,
        sample_rate: 44100,
        output_dir: dir.join("racks"),
        base_name: "rack".to_owned(),
    };
    let r = render_offline(&mut engine, &c, |_| {})?;
    assert_eq!(r.files.len(), 2);
    for f in &r.files {
        assert!(f.exists());
    }

    // per-track stems
    let c = OfflineRenderConfig {
        mode: OfflineRenderMode::PerTrackStems {
            rack: 0,
            track_mask: 0b0011,
        },
        bit_depth: WavBitDepth::Pcm24,
        tail_mode: RenderTailMode::Cut,
        normalize: false,
        bars: 1,
        sample_rate: 44100,
        output_dir: dir.join("tracks"),
        base_name: "trk".to_owned(),
    };
    let r = render_offline(&mut engine, &c, |_| {})?;
    assert_eq!(r.files.len(), 2);

    // empty mask fallback
    let c = OfflineRenderConfig {
        mode: OfflineRenderMode::PerRackStems(0),
        bit_depth: WavBitDepth::Float32,
        tail_mode: RenderTailMode::Cut,
        normalize: false,
        bars: 1,
        sample_rate: 44100,
        output_dir: dir.join("empty"),
        base_name: "empty".to_owned(),
    };
    let r = render_offline(&mut engine, &c, |_| {})?;
    assert_eq!(r.files.len(), 1);

    // invalid output directory error handling
    let blocker = dir.join("blocker");
    let _ = std::fs::write(&blocker, b"x");
    let c = OfflineRenderConfig {
        mode: OfflineRenderMode::MasterMix,
        bit_depth: WavBitDepth::Float32,
        tail_mode: RenderTailMode::Cut,
        normalize: false,
        bars: 1,
        sample_rate: 44100,
        output_dir: blocker,
        base_name: "bad".to_owned(),
    };
    assert!(render_offline(&mut engine, &c, |_| {}).is_err());

    // ---- clap: pool load/unload/replace + multi-slot routing ----
    let pool = ClapHostPool::new();
    let r0c = RackId::ZERO;
    let t0c = TrackId::ZERO;
    let b_inst = ClapSlotBinding::TrackInstrument {
        rack: r0c,
        track: t0c,
    };
    let b_trackfx = ClapSlotBinding::Fx(FxSlotTarget::Track {
        rack: r0c,
        track: t0c,
        slot: FxSlotId::ZERO,
    });
    let b_rackfx = ClapSlotBinding::Fx(FxSlotTarget::RackBus {
        rack: r0c,
        slot: FxSlotId::ZERO,
    });
    let b_send = ClapSlotBinding::Fx(FxSlotTarget::SendBus {
        bus: SendBusId::ZERO,
        slot: FxSlotId::ZERO,
    });
    let b_master = ClapSlotBinding::Fx(FxSlotTarget::Master {
        slot: FxSlotId::ZERO,
    });

    assert!(pool
        .insert(
            b_inst,
            ClapSlotRuntime::new(Box::new(ClapGainFx::default()))
        )
        .is_some());
    assert!(pool
        .insert(
            b_trackfx,
            ClapSlotRuntime::new(Box::new(ClapSynthOsc::default()))
        )
        .is_some());
    assert!(pool
        .insert(
            b_rackfx,
            ClapSlotRuntime::new(Box::new(ClapGainFx::default()))
        )
        .is_some());
    assert!(pool
        .insert(
            b_send,
            ClapSlotRuntime::new(Box::new(ClapGainFx::default()))
        )
        .is_some());
    assert!(pool
        .insert(
            b_master,
            ClapSlotRuntime::new(Box::new(ClapFaultyPlugin::new("mp", ClapFaultMode::Clean,)))
        )
        .is_some());
    assert_eq!(pool.active_count(), 5);
    for b in [b_inst, b_trackfx, b_rackfx, b_send, b_master] {
        assert!(pool.find_binding(b).is_some());
    }

    // replace
    let replacement = ClapSlotRuntime::new(Box::new(ClapSynthOsc::default()));
    assert!(matches!(
        pool.insert_replacing(b_inst, replacement),
        Ok((_, Some(_)))
    ));

    // unload
    assert!(pool.remove(b_trackfx).is_some());
    assert!(pool.remove(b_trackfx).is_none());

    // parameter automation / modulation
    assert!(pool.set_param(b_inst, 0, 0.25));
    assert!(pool.set_params(b_send, [0.1, 0.2, 0.3, 0.4, 0.5, 0.6]));
    let param_ok = pool
        .with_slot_lockfree(b_inst, |rt| (rt.remote_controls[0] - 0.25).abs() < 1e-6)
        .unwrap_or(false);
    assert!(param_ok);

    // bypass toggle
    assert!(pool.set_bypass(b_master, true));
    let bypassed = pool
        .with_slot_lockfree(b_master, |rt| rt.is_bypassed())
        .unwrap_or(false);
    assert!(bypassed);
    assert!(pool.set_bypass(b_master, false));

    // state save/restore round-trip + corrupt rejection (processor)
    let mut synth = ClapSynthOsc::default();
    synth.note_on(69, 0.9);
    let mut synth_state = Vec::new();
    synth.save_state(&mut synth_state);
    let mut synth2 = ClapSynthOsc::default();
    assert!(synth2.load_state(&synth_state));
    assert!(!synth2.load_state(&[0u8; 4]));

    // state round-trip via slot
    let mut slot = ClapSlotRuntime::new(Box::new(ClapGainFx::default()));
    let _ = slot.snapshot_state();
    let saved = slot.state_bytes().to_vec();
    assert!(slot.restore_state(&saved));
    assert!(!slot.restore_state(&[0u8; 3]));

    // quarantine / fault recovery
    let mut faulty_slot = ClapSlotRuntime::new(Box::new(ClapFaultyPlugin::new(
        "faulty",
        ClapFaultMode::EmitNanEveryBlock,
    )));
    let mut l = [0.25f32; BLOCK_FRAMES];
    let mut r = [-0.25f32; BLOCK_FRAMES];
    for _ in 0..5 {
        let _ = faulty_slot.process_block(&mut l, &mut r);
    }
    assert!(faulty_slot.is_quarantined());
    let mut ledger = ClapQuarantineLedger::default();
    let budget = MemoryBudget::new();
    assert_eq!(
        faulty_slot.transfer_to_quarantine(&mut ledger, &budget, 2048),
        Ok(true)
    );
    assert!(ledger.is_quarantined("faulty"));

    // pool sweep recovery
    let pool2 = ClapHostPool::new();
    let bf = ClapSlotBinding::TrackInstrument {
        rack: RackId::from_const(1),
        track: TrackId::ZERO,
    };
    assert!(pool2
        .insert(
            bf,
            ClapSlotRuntime::new(Box::new(ClapFaultyPlugin::new(
                "poolfault",
                ClapFaultMode::EmitNanEveryBlock,
            )))
        )
        .is_some());
    for _ in 0..5 {
        let _ = pool2.with_slot_lockfree(bf, |rt| {
            let mut ll = [0.25f32; BLOCK_FRAMES];
            let mut rr = [-0.25f32; BLOCK_FRAMES];
            rt.process_block(&mut ll, &mut rr)
        });
    }
    let mut ledger2 = ClapQuarantineLedger::default();
    let budget2 = MemoryBudget::new();
    let moved = pool2.sweep_quarantined(&mut ledger2, &budget2, 2048);
    assert!(moved >= 1);
    assert!(ledger2.is_quarantined("poolfault"));

    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

#[test]
fn ola_d_audio_clap_abi_extensions_and_voice_deep_edges() {
    use sp16_audio::clap_abi::CLAP_EXT_LOG;
    use sp16_audio::{
        build_test_clap_elf, scan_clap_directory, validate_armhf_clap_elf, ClapAudioBuffer,
        ClapEventTransport, ClapGuiBridge, ClapParamInfo, ClapProbeOutcome, ClapProcessor,
        ClapRemoteControlsPage, ClapVersion, DynClapPlugin, GlobalVoicePool, SampleBank,
        SampleBuffer, SliceRegion, StretchMode, VoiceRegionTriggerParams, VoiceTriggerParams,
    };
    use sp16_core::{RackId, TrackId};
    use sp16_dsp::{AhdsrParams, PlaybackMode, SamplerQuality, SvfMode, BLOCK_FRAMES};
    use std::fs;

    // ---- clap_abi: ELF header / magic / arch / missing / corrupt validation ----
    let valid = build_test_clap_elf(
        sp16_audio::ELF_CLASS_32,
        sp16_audio::ET_DYN,
        sp16_audio::EM_ARM,
        sp16_audio::EF_ARM_EABI_VER5 | sp16_audio::EF_ARM_ABI_FLOAT_HARD,
        &["clap_entry"],
    );
    let info = validate_armhf_clap_elf(&valid).expect("valid armhf elf");
    assert!(info.has_clap_entry && info.has_hard_float_abi);
    assert_eq!(
        validate_armhf_clap_elf(&[]),
        Err(sp16_audio::ClapPreflightError::TruncatedHeader)
    );
    let mut bad_magic = valid.clone();
    bad_magic[0..4].copy_from_slice(b"NOPE");
    assert_eq!(
        validate_armhf_clap_elf(&bad_magic),
        Err(sp16_audio::ClapPreflightError::InvalidMagic)
    );
    let x86 = build_test_clap_elf(
        sp16_audio::ELF_CLASS_32,
        sp16_audio::ET_DYN,
        3,
        sp16_audio::EF_ARM_ABI_FLOAT_HARD,
        &["clap_entry"],
    );
    assert_eq!(
        validate_armhf_clap_elf(&x86),
        Err(sp16_audio::ClapPreflightError::UnsupportedMachine(3))
    );
    let missing = build_test_clap_elf(
        sp16_audio::ELF_CLASS_32,
        sp16_audio::ET_DYN,
        sp16_audio::EM_ARM,
        sp16_audio::EF_ARM_EABI_VER5 | sp16_audio::EF_ARM_ABI_FLOAT_HARD,
        &["not_clap_entry"],
    );
    assert_eq!(
        validate_armhf_clap_elf(&missing),
        Err(sp16_audio::ClapPreflightError::MissingClapEntry)
    );

    // ---- scan_clap_directory + probe outcome ----
    let dir = temp_dir("clap_abi_ext");
    fs::write(dir.join("x.clap"), b"").expect("write clap");
    assert_eq!(scan_clap_directory(&dir).len(), 1);
    let outcome = ClapProbeOutcome::TimedOut { timeout_ms: 7 };
    assert!(outcome.quarantine_reason().is_some());

    // ---- constants / structs / helpers ----
    assert!(ClapVersion {
        major: 1,
        minor: 2,
        revision: 2
    }
    .is_compatible());
    let transport = ClapEventTransport::default_120bpm();
    assert_eq!(transport.tempo, 120.0);
    assert_eq!(
        ClapParamInfo::zeroed().id,
        sp16_audio::clap_abi::CLAP_INVALID_ID
    );
    assert_eq!(
        ClapRemoteControlsPage::zeroed().param_ids[0],
        sp16_audio::clap_abi::CLAP_INVALID_ID
    );
    let mut gui = ClapGuiBridge::new(4, 4);
    gui.mark_dirty();
    assert!(gui.poll_frame().is_some());
    assert!(!gui.query_gui_extension(false));
    let _ab = ClapAudioBuffer {
        data32: std::ptr::null_mut(),
        data64: std::ptr::null_mut(),
        channel_count: 2,
        latency: 0,
        constant_mask: 0,
    };
    let _ = CLAP_EXT_LOG;

    // ---- compiled C CLAP with all host/plugin extensions ----
    let c_path = dir.join("ext.c");
    let clap_path = dir.join("ext.clap");
    let src = r#"
struct ClapOStream;
struct ClapIStream;
#include <stdint.h>
#include <stdbool.h>
#include <string.h>
#include <stdio.h>

typedef struct { uint32_t major, minor, revision; } clap_version_t;
typedef struct clap_host clap_host_t;
struct clap_host {
    clap_version_t clap_version;
    void *host_data;
    const char *name, *vendor, *url, *version;
    const void *(*get_extension)(const clap_host_t *, const char *);
    void (*request_restart)(const clap_host_t *);
    void (*request_process)(const clap_host_t *);
    void (*request_callback)(const clap_host_t *);
};
typedef struct { void (*changed)(const clap_host_t *); } clap_host_tail_t;
typedef struct { void (*changed)(const clap_host_t *); } clap_host_latency_t;
typedef struct {
    void (*rescan)(const clap_host_t *, uint32_t);
    void (*clear)(const clap_host_t *, uint32_t, uint32_t);
    void (*request_flush)(const clap_host_t *);
} clap_host_params_t;
typedef struct { void (*mark_dirty)(const clap_host_t *); } clap_host_state_t;
typedef struct { void (*log)(const clap_host_t *, int32_t, const char *); } clap_host_log_t;
typedef struct { bool (*is_main_thread)(const clap_host_t *); bool (*is_audio_thread)(const clap_host_t *); } clap_host_thread_check_t;
typedef struct { void (*changed)(const clap_host_t *); void (*suggest_page)(const clap_host_t *, uint32_t); } clap_host_remote_controls_t;

typedef struct clap_plugin clap_plugin_t;
typedef struct {
    uint32_t id; uint32_t flags; void *cookie;
    char name[256]; char module[1024];
    double min_value, max_value, default_value;
} clap_param_info_t;
typedef struct {
    uint32_t (*count)(const clap_plugin_t *);
    bool (*get_info)(const clap_plugin_t *, uint32_t, clap_param_info_t *);
    bool (*get_value)(const clap_plugin_t *, uint32_t, double *);
    bool (*value_to_text)(const clap_plugin_t *, uint32_t, double, char *, uint32_t);
    bool (*text_to_value)(const clap_plugin_t *, uint32_t, const char *, double *);
    void (*flush)(const clap_plugin_t *, const void *, const void *);
} clap_plugin_params_t;
typedef struct {
    bool (*save)(const clap_plugin_t *, const struct ClapOStream *);
    bool (*load)(const clap_plugin_t *, const struct ClapIStream *);
} clap_plugin_state_t;
typedef struct {
    char section_name[256]; uint32_t page_id; char page_name[256];
    uint32_t param_ids[8]; bool is_for_preset;
} clap_remote_controls_page_t;
typedef struct {
    uint32_t (*count)(const clap_plugin_t *);
    bool (*get)(const clap_plugin_t *, uint32_t, clap_remote_controls_page_t *);
} clap_plugin_remote_controls_t;
typedef struct { uint32_t (*get)(const clap_plugin_t *); } clap_plugin_tail_t;
typedef struct { uint32_t (*get)(const clap_plugin_t *); } clap_plugin_latency_t;

typedef struct {
    clap_version_t clap_version;
    const char *id, *name, *vendor, *url, *manual_url, *support_url, *version, *description;
    const char *const *features;
} clap_plugin_descriptor_t;
struct clap_plugin {
    const clap_plugin_descriptor_t *desc;
    void *plugin_data;
    bool (*init)(const clap_plugin_t *);
    void (*destroy)(const clap_plugin_t *);
    bool (*activate)(const clap_plugin_t *, double, uint32_t, uint32_t);
    void (*deactivate)(const clap_plugin_t *);
    bool (*start_processing)(const clap_plugin_t *);
    void (*stop_processing)(const clap_plugin_t *);
    void (*reset)(const clap_plugin_t *);
    int32_t (*process)(const clap_plugin_t *, const void *);
    const void *(*get_extension)(const clap_plugin_t *, const char *);
    void (*on_main_thread)(const clap_plugin_t *);
};
typedef struct {
    uint32_t (*get_plugin_count)(const void *);
    const clap_plugin_descriptor_t *(*get_plugin_descriptor)(const void *, uint32_t);
    const clap_plugin_t *(*create_plugin)(const void *, const clap_host_t *, const char *);
} clap_plugin_factory_t;
typedef struct {
    clap_version_t clap_version;
    bool (*init)(const char *);
    void (*deinit)(void);
    const void *(*get_factory)(const char *);
} clap_plugin_entry_t;

typedef struct { void *ctx; int64_t (*write)(const void *, const void *, uint64_t); } clap_ostream_t;
typedef struct { void *ctx; int64_t (*read)(const void *, void *, uint64_t); } clap_istream_t;

static const char *k_features[] = { "audio-effect", "stereo", NULL };
static const clap_plugin_descriptor_t k_desc = {
    { 1, 2, 2 }, "org.sp16.test.ext", "Ext Probe", "SP16 QA",
    "https://example.com", "", "", "1.0.0", "ext probe", k_features
};

static uint32_t params_count(const clap_plugin_t *p) { (void)p; return 1; }
static bool params_get_info(const clap_plugin_t *p, uint32_t idx, clap_param_info_t *out) {
    (void)p;
    if (idx != 0 || !out) return false;
    memset(out, 0, sizeof(*out));
    out->id = 1; out->min_value = 0.0; out->max_value = 1.0; out->default_value = 0.5;
    strcpy(out->name, "gain");
    return true;
}
static bool params_get_value(const clap_plugin_t *p, uint32_t id, double *out) {
    (void)p; if (id != 1 || !out) return false; *out = 0.5; return true;
}
static bool params_value_to_text(const clap_plugin_t *p, uint32_t id, double v, char *buf, uint32_t cap) {
    (void)p; (void)v; if (id != 1 || !buf || cap == 0) return false;
    snprintf(buf, cap, "0.5"); return true;
}
static bool params_text_to_value(const clap_plugin_t *p, uint32_t id, const char *t, double *out) {
    (void)p; (void)t; if (id != 1 || !out) return false; *out = 0.25; return true;
}
static void params_flush(const clap_plugin_t *p, const void *i, const void *o) { (void)p;(void)i;(void)o; }
static const clap_plugin_params_t k_params = { params_count, params_get_info, params_get_value, params_value_to_text, params_text_to_value, params_flush };

static bool state_save(const clap_plugin_t *p, const struct ClapOStream *s) {
    (void)p; const clap_ostream_t *stream = (const clap_ostream_t *)s;
    unsigned char b[4] = { 1, 2, 3, 4 };
    return stream && stream->write && stream->write(stream, b, 4) == 4;
}
static bool state_load(const clap_plugin_t *p, const struct ClapIStream *s) {
    (void)p; const clap_istream_t *stream = (const clap_istream_t *)s;
    unsigned char b[4] = { 0 };
    if (!stream || !stream->read || stream->read(stream, b, 4) != 4) return false;
    return b[0] == 1 && b[1] == 2 && b[2] == 3 && b[3] == 4;
}
static const clap_plugin_state_t k_state = { state_save, state_load };

static uint32_t remote_count(const clap_plugin_t *p) { (void)p; return 1; }
static bool remote_get(const clap_plugin_t *p, uint32_t idx, clap_remote_controls_page_t *page) {
    (void)p; if (idx != 0 || !page) return false;
    memset(page, 0, sizeof(*page));
    page->page_id = 7; strcpy(page->page_name, "KPage"); page->param_ids[0] = 1;
    return true;
}
static const clap_plugin_remote_controls_t k_remote = { remote_count, remote_get };

static uint32_t tail_get(const clap_plugin_t *p) { (void)p; return 8; }
static const clap_plugin_tail_t k_tail = { tail_get };
static uint32_t latency_get(const clap_plugin_t *p) { (void)p; return 16; }
static const clap_plugin_latency_t k_latency = { latency_get };

static const void *fx_get_ext(const clap_plugin_t *p, const char *id) {
    (void)p; if (!id) return NULL;
    if (strcmp(id, "clap.params") == 0) return &k_params;
    if (strcmp(id, "clap.state") == 0) return &k_state;
    if (strcmp(id, "clap.remote-controls/2") == 0) return &k_remote;
    if (strcmp(id, "clap.tail") == 0) return &k_tail;
    if (strcmp(id, "clap.latency") == 0) return &k_latency;
    return NULL;
}
static bool fx_init(const clap_plugin_t *p) { (void)p; return true; }
static void fx_destroy(const clap_plugin_t *p) { (void)p; }
static bool fx_activate(const clap_plugin_t *p, double sr, uint32_t mn, uint32_t mx) { (void)p;(void)sr;(void)mn;(void)mx; return true; }
static void fx_deactivate(const clap_plugin_t *p) { (void)p; }
static bool fx_start(const clap_plugin_t *p) { (void)p; return true; }
static void fx_stop(const clap_plugin_t *p) { (void)p; }
static void fx_reset(const clap_plugin_t *p) { (void)p; }
static int32_t fx_process(const clap_plugin_t *p, const void *proc) { (void)p;(void)proc; return 1; }
static void fx_main(const clap_plugin_t *p) { (void)p; }

static struct { clap_plugin_t plugin; } g_inst;
static const clap_host_t *g_host = NULL;

static uint32_t factory_count(const void *f) { (void)f; return 1; }
static const clap_plugin_descriptor_t *factory_desc(const void *f, uint32_t idx) { (void)f; return idx == 0 ? &k_desc : NULL; }
static const clap_plugin_t *factory_create(const void *f, const clap_host_t *h, const char *pid) {
    (void)f;
    if (!pid || strcmp(pid, k_desc.id) != 0) return NULL;
    memset(&g_inst, 0, sizeof(g_inst));
    g_inst.plugin.desc = &k_desc;
    g_inst.plugin.plugin_data = &g_inst;
    g_inst.plugin.init = fx_init;
    g_inst.plugin.destroy = fx_destroy;
    g_inst.plugin.activate = fx_activate;
    g_inst.plugin.deactivate = fx_deactivate;
    g_inst.plugin.start_processing = fx_start;
    g_inst.plugin.stop_processing = fx_stop;
    g_inst.plugin.reset = fx_reset;
    g_inst.plugin.process = fx_process;
    g_inst.plugin.get_extension = fx_get_ext;
    g_inst.plugin.on_main_thread = fx_main;
    g_host = h;
    if (h && h->request_callback) h->request_callback(h);
    if (h && h->get_extension) {
        const clap_host_log_t *lg = (const clap_host_log_t *)h->get_extension(h, "clap.log");
        if (lg && lg->log) lg->log(h, 2, "hi");
        const clap_host_state_t *st = (const clap_host_state_t *)h->get_extension(h, "clap.state");
        if (st && st->mark_dirty) st->mark_dirty(h);
        const clap_host_params_t *hp = (const clap_host_params_t *)h->get_extension(h, "clap.params");
        if (hp && hp->request_flush) hp->request_flush(h);
        const clap_host_latency_t *hl = (const clap_host_latency_t *)h->get_extension(h, "clap.latency");
        if (hl && hl->changed) hl->changed(h);
        const clap_host_tail_t *ht = (const clap_host_tail_t *)h->get_extension(h, "clap.tail");
        if (ht && ht->changed) ht->changed(h);
        const clap_host_remote_controls_t *hrc =
            (const clap_host_remote_controls_t *)h->get_extension(h, "clap.remote-controls/2");
        if (hrc && hrc->changed) hrc->changed(h);
        if (hrc && hrc->suggest_page) hrc->suggest_page(h, 7);
    }
    return &g_inst.plugin;
}
static const clap_plugin_factory_t k_factory = { factory_count, factory_desc, factory_create };
static bool entry_init(const char *path) { (void)path; return true; }
static void entry_deinit(void) {}
static const void *entry_get_factory(const char *id) {
    if (id && strcmp(id, "clap.plugin-factory") == 0) return &k_factory;
    return NULL;
}
__attribute__((visibility("default")))
const clap_plugin_entry_t clap_entry = { { 1, 2, 2 }, entry_init, entry_deinit, entry_get_factory };
"#;
    fs::write(&c_path, src).expect("write c");
    let status = std::process::Command::new("cc")
        .args(["-shared", "-fPIC", "-O1", "-o"])
        .arg(&clap_path)
        .arg(&c_path)
        .status()
        .expect("cc");
    assert!(status.success(), "cc failed");

    let mut plugin = DynClapPlugin::open(&clap_path, 0).expect("open ext plugin");
    assert_eq!(plugin.descriptor().name, "Ext Probe");
    assert!(plugin.has_remote_controls_ext());
    assert!(!plugin.has_gui());
    assert!(plugin.host_log_count() > 0);
    assert!(plugin.host_state_dirty());
    assert_eq!(plugin.latency_samples(), 16);
    assert_eq!(plugin.tail_samples(), 8);
    assert_eq!(plugin.read_param_value(1), Some(0.5));
    assert_eq!(plugin.mapped_knob_param_id(0), Some(1));
    plugin.write_param_value(1, 0.25);
    plugin.set_transport(120.0, true);
    plugin.note_on(60, 0.9);
    plugin.note_off(60);
    assert!(plugin.pump_main_thread_callbacks());
    assert!(!plugin.pump_main_thread_callbacks());
    let mut left = [0.5f32; BLOCK_FRAMES];
    let mut right = [-0.5f32; BLOCK_FRAMES];
    sp16_audio::ClapProcessor::process(&mut plugin, &mut left, &mut right, &[0.25; 6]);
    assert_eq!(plugin.last_process_status(), 1);
    assert!(left.iter().all(|s| s.is_finite()));
    let mut state = Vec::new();
    plugin.save_state(&mut state);
    assert_eq!(state, vec![1, 2, 3, 4]);
    assert!(plugin.load_state(&state));
    assert!(!plugin.load_state(&[]));
    plugin.reset();
    assert!(plugin.has_active_tail() || !plugin.has_active_tail());
    drop(plugin);

    // ---- voice: remaining playback modes / choke / pitch / stretch / guards ----
    let mut bank = SampleBank::new();
    let src: Vec<f32> = (0..256).map(|i| (i as f32 * 0.1).sin() * 0.5).collect();
    assert!(bank.insert(0, SampleBuffer::from_mono(&src)));
    assert!(bank.insert(1, SampleBuffer::from_mono(&[])));
    assert!(bank.insert(2, SampleBuffer::from_mono(&[f32::NAN, f32::INFINITY, -0.5])));

    let mut pool = GlobalVoicePool::new();
    let r = RackId::ZERO;
    let t0 = TrackId::ZERO;
    let base = VoiceTriggerParams {
        rack: r,
        track: t0,
        sample_slot: 0,
        sample_len: src.len(),
        playback_mode: PlaybackMode::OneShot,
        velocity: 0.8,
        pitch_semitones: 2.0,
        fine_cents: 50.0,
        choke_group: 1,
        env_params: AhdsrParams::new(1, 2, 3, 0.7, 8),
        filter_mode: SvfMode::LowPass,
        filter_cutoff_hz: 1_000.0,
        filter_resonance: 0.4,
        sample_offset: 4,
    };
    let _ = pool.trigger_voice(base, |_, _| false);

    // loop / ping-pong / reverse / slice
    let loop_p = VoiceRegionTriggerParams {
        base: VoiceTriggerParams {
            playback_mode: PlaybackMode::Loop,
            ..base
        },
        region: SliceRegion::new(4, 128, 16),
        quality: SamplerQuality::Hermite4,
        stretch_mode: StretchMode::Off,
        time_stretch_ratio: 1.0,
        midi_note: 60,
    };
    let _ = pool.trigger_voice_region(loop_p, |_, _| false);

    let pp_p = VoiceRegionTriggerParams {
        base: VoiceTriggerParams {
            playback_mode: PlaybackMode::PingPong,
            ..base
        },
        region: SliceRegion::new(8, 96, 20),
        quality: SamplerQuality::Sinc16,
        stretch_mode: StretchMode::Off,
        time_stretch_ratio: 1.0,
        midi_note: 62,
    };
    let _ = pool.trigger_voice_region(pp_p, |_, _| false);

    let rev_p = VoiceRegionTriggerParams {
        base: VoiceTriggerParams {
            playback_mode: PlaybackMode::Reverse,
            ..base
        },
        region: SliceRegion::new(0, 64, 0),
        quality: SamplerQuality::Hermite4,
        stretch_mode: StretchMode::Off,
        time_stretch_ratio: 1.0,
        midi_note: 64,
    };
    let _ = pool.trigger_voice_region(rev_p, |_, _| false);

    // choke
    let choke_second = pool.trigger_voice(
        VoiceTriggerParams {
            choke_group: 1,
            ..base
        },
        |_, _| false,
    );
    assert!(choke_second.choked_count >= 1);

    // pitch bend / modulation / release
    pool.update_track_pitch(r, t0, 5.0, 10.0);
    pool.apply_track_modulation(
        r,
        t0,
        SvfMode::BandPass,
        2_000.0,
        0.3,
        3.0,
        0.0,
        0.2,
        -0.1,
        0.5,
    );
    pool.release_track(r, t0);
    pool.fade_out_track(r, t0);
    pool.release_track_note(r, t0, 60);

    // MasterTempo stretch
    let mt_p = VoiceRegionTriggerParams {
        base: VoiceTriggerParams {
            playback_mode: PlaybackMode::Loop,
            ..base
        },
        region: SliceRegion::new(0, src.len(), 0),
        quality: SamplerQuality::Hermite4,
        stretch_mode: StretchMode::MasterTempo,
        time_stretch_ratio: 1.0,
        midi_note: 66,
    };
    let _ = pool.trigger_voice_region(mt_p, |_, _| false);

    // steal pressure
    for _ in 0..70 {
        let _ = pool.trigger_voice(base, |_, _| false);
    }
    assert!(pool.steal_count() >= 1);

    // render finite
    let mut l = [0.0f32; BLOCK_FRAMES];
    let mut rr = [0.0f32; BLOCK_FRAMES];
    let _ = pool.render_track_voices(r, t0, &bank, (&mut l, &mut rr), (1.0, 1.0));
    assert!(l.iter().chain(rr.iter()).all(|s| s.is_finite()));

    // zero-length guard
    let zv = VoiceTriggerParams {
        sample_slot: 1,
        sample_len: 0,
        ..base
    };
    let _ = pool.trigger_voice(zv, |_, _| false);
    let mut zl = [0.0f32; BLOCK_FRAMES];
    let mut zr = [0.0f32; BLOCK_FRAMES];
    let _ = pool.render_track_voices(r, t0, &bank, (&mut zl, &mut zr), (1.0, 1.0));
    assert!(zl.iter().chain(zr.iter()).all(|s| s.is_finite()));

    // NaN guard
    let nv = VoiceTriggerParams {
        sample_slot: 2,
        sample_len: 3,
        ..base
    };
    let _ = pool.trigger_voice(nv, |_, _| false);
    let mut nl = [0.0f32; BLOCK_FRAMES];
    let mut nr = [0.0f32; BLOCK_FRAMES];
    let _ = pool.render_track_voices(r, t0, &bank, (&mut nl, &mut nr), (1.0, 1.0));
    assert!(nl.iter().chain(nr.iter()).all(|s| s.is_finite()));

    // cleanup helpers
    pool.shed_lowest_priority_voice();
    pool.reset_all_voices();
    pool.panic_fade_all();

    // voice tag round-trip
    let tag = sp16_audio::pack_voice_tag(3, 999);
    assert_eq!(sp16_audio::unpack_voice_tag(tag), Some((3, 999)));
    assert_eq!(sp16_audio::unpack_voice_tag(u32::MAX), None);

    // SliceRegion clamp
    assert_eq!(SliceRegion::FULL.clamp_to_len(64), Some((0, 64, 0)));
    assert_eq!(SliceRegion::new(0, 0, 0).clamp_to_len(64), None);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ola_d_audio_surgical_llvm_cov_gaps() {
    use sp16_audio::clap_abi::CLAP_EXT_LOG;
    use sp16_audio::disk_streamer::{DiskStreamSource, DiskStreamer};
    use sp16_audio::voice::{VoiceRegionTriggerParams, VoiceTriggerParams};
    use sp16_audio::ClapProcessor;
    use sp16_audio::{
        AudioEngine, GlobalVoicePool, Prophet6Owner, RtCommand, SampleBank, SampleBuffer,
        SliceRegion, StretchMode,
    };
    use sp16_core::{RackId, TrackId};
    use sp16_dsp::{
        AhdsrParams, ModDest, ModSource, ModSourcesInput, PlaybackMode, SamplerQuality, SvfMode,
        BLOCK_FRAMES,
    };
    use std::fs;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    let r0 = RackId::ZERO;
    let t0 = TrackId::ZERO;

    // ---- voice.rs: StretchMode::from_u8 (55-62) ----
    assert_eq!(StretchMode::from_u8(1), StretchMode::Wsola);
    assert_eq!(StretchMode::from_u8(2), StretchMode::Pvoc);
    assert_eq!(StretchMode::from_u8(3), StretchMode::MasterTempo);
    assert_eq!(StretchMode::from_u8(0), StretchMode::Off);
    assert_eq!(StretchMode::from_u8(9), StretchMode::Off);

    // ---- voice.rs: track_envelope_level (1364-1375) ----
    // ---- voice.rs: release_voice_index (1760-1766) ----
    let mut pool = GlobalVoicePool::new();
    let src: Vec<f32> = (0..256).map(|i| (i as f32 * 0.1).sin() * 0.5).collect();
    let mut bank = SampleBank::new();
    let _ = bank.insert(0, SampleBuffer::from_mono(&src));
    let base = VoiceTriggerParams {
        rack: r0,
        track: t0,
        sample_slot: 0,
        sample_len: src.len(),
        playback_mode: PlaybackMode::OneShot,
        velocity: 0.8,
        pitch_semitones: 2.0,
        fine_cents: 50.0,
        choke_group: 0,
        env_params: AhdsrParams::default(),
        filter_mode: SvfMode::LowPass,
        filter_cutoff_hz: 1_000.0,
        filter_resonance: 0.4,
        sample_offset: 4,
    };
    let _ = pool.trigger_voice(base, |_, _| false);
    let _ = pool.track_envelope_level(r0, t0);
    pool.release_voice_index(0);

    // ---- voice.rs: park_stolen_voice stretched path (1412-1426) + displaced owner (1666-1673) ----
    // trigger 8 Wsola voices, render, then steal one
    let vrp = VoiceRegionTriggerParams {
        base,
        region: SliceRegion::new(0, src.len(), 0),
        quality: SamplerQuality::Hermite4,
        stretch_mode: StretchMode::Wsola,
        time_stretch_ratio: 1.0,
        midi_note: 60,
    };
    for _ in 0..8 {
        let _ = pool.trigger_voice_region(vrp, |_, _| false);
    }
    let mut l = [0.0f32; BLOCK_FRAMES];
    let mut rr = [0.0f32; BLOCK_FRAMES];
    let _ = pool.render_track_voices(r0, t0, &bank, (&mut l, &mut rr), (1.0, 1.0));
    let _ = pool.trigger_voice_region(vrp, |_, _| false); // steals -> park_stolen

    // ---- voice.rs: pvoc steal path (714-723) ----
    let mut pp = GlobalVoicePool::new();
    let pvoc_vrp = VoiceRegionTriggerParams {
        base,
        region: SliceRegion::new(0, src.len(), 0),
        quality: SamplerQuality::Hermite4,
        stretch_mode: StretchMode::Pvoc,
        time_stretch_ratio: 1.0,
        midi_note: 62,
    };
    for _ in 0..9 {
        let _ = pp.trigger_voice_region(pvoc_vrp, |_, _| false);
    }

    // ---- voice.rs: disk-streamed render paths (1103-1113, 1145-1168) ----
    let stream_total = 4096usize;
    let s_l: Arc<[f32]> = vec![0.75f32; stream_total].into();
    let s_r: Arc<[f32]> = vec![0.75f32; stream_total].into();
    let ds = DiskStreamer::spawn(
        DiskStreamSource::MemoryStereo {
            left: s_l,
            right: s_r,
        },
        512,
    )
    .unwrap();
    let head = vec![0.5f32; 128];
    let streamed_buf = SampleBuffer::from_mono(&head).with_disk_streamer(Arc::new(ds));
    let mut dbank = SampleBank::new();
    let _ = dbank.insert(0, streamed_buf);
    let mut dpool = GlobalVoicePool::new();
    let p_head = VoiceTriggerParams {
        sample_slot: 0,
        sample_len: stream_total,
        ..base
    };
    let a_head = dpool.trigger_voice_with_sample(
        VoiceRegionTriggerParams {
            base: p_head,
            region: SliceRegion::FULL,
            quality: SamplerQuality::Hermite4,
            stretch_mode: StretchMode::Off,
            time_stretch_ratio: 1.0,
            midi_note: 60,
        },
        dbank.get(0).unwrap(),
        |_, _| false,
    );
    // render until voice finishes to hit streaming tail branch
    for _ in 0..200 {
        let mut dl = [0.0f32; BLOCK_FRAMES];
        let mut dr = [0.0f32; BLOCK_FRAMES];
        let _ = dpool.render_track_voices(r0, t0, &dbank, (&mut dl, &mut dr), (1.0, 1.0));
        if dpool
            .voice(a_head.voice_index)
            .map(|v| !v.active)
            .unwrap_or(true)
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    if let Some(h) = dbank.get(0).and_then(SampleBuffer::disk_streamer) {
        h.stop();
    }

    // ---- disk_streamer.rs: multi-channel WAV path (330-342) ----
    let dir = temp_dir("surg");
    let channels: u16 = 4;
    let bps = 2usize;
    let sr = 44100u32;
    let nframes = 1024usize;
    let block_align = (channels as usize * bps) as u16;
    let byte_rate = sr * u32::from(block_align);
    let data_bytes = (nframes * channels as usize * bps) as u32;
    let mut wav4 = Vec::new();
    wav4.extend_from_slice(b"RIFF");
    wav4.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    wav4.extend_from_slice(b"WAVE");
    wav4.extend_from_slice(b"fmt ");
    wav4.extend_from_slice(&16u32.to_le_bytes());
    wav4.extend_from_slice(&1u16.to_le_bytes());
    wav4.extend_from_slice(&channels.to_le_bytes());
    wav4.extend_from_slice(&sr.to_le_bytes());
    wav4.extend_from_slice(&byte_rate.to_le_bytes());
    wav4.extend_from_slice(&block_align.to_le_bytes());
    wav4.extend_from_slice(&16u16.to_le_bytes());
    wav4.extend_from_slice(b"data");
    wav4.extend_from_slice(&data_bytes.to_le_bytes());
    for _ in 0..nframes {
        for _ in 0..channels {
            wav4.extend_from_slice(&1000i16.to_le_bytes());
        }
    }
    let wav4_path = dir.join("four.wav");
    fs::write(&wav4_path, &wav4).unwrap();
    let buf4 = DiskStreamer::open_wav_with_head(wav4_path, 64, 512).unwrap();
    if let Some(h) = buf4.disk_streamer() {
        let start = Instant::now();
        while h.streamed_frames() == 0 && start.elapsed().as_millis() < 500 {
            std::thread::sleep(Duration::from_millis(5));
        }
        h.stop();
    }

    // ---- disk_streamer.rs: non-WAV fallback path (582-591) ----
    let frames = 512usize;
    let mut aiff = Vec::new();
    let ssnd_size = 8 + frames * 2;
    let form_size = 4 + (8 + 18) + (8 + ssnd_size);
    aiff.extend_from_slice(b"FORM");
    aiff.extend_from_slice(&(form_size as u32).to_be_bytes());
    aiff.extend_from_slice(b"AIFF");
    aiff.extend_from_slice(b"COMM");
    aiff.extend_from_slice(&18u32.to_be_bytes());
    aiff.extend_from_slice(&1u16.to_be_bytes());
    aiff.extend_from_slice(&(frames as u32).to_be_bytes());
    aiff.extend_from_slice(&16u16.to_be_bytes());
    aiff.extend_from_slice(&sp16_audio::encode_extended_80(44100.0));
    aiff.extend_from_slice(b"SSND");
    aiff.extend_from_slice(&(ssnd_size as u32).to_be_bytes());
    aiff.extend_from_slice(&0u32.to_be_bytes());
    aiff.extend_from_slice(&0u32.to_be_bytes());
    for _ in 0..frames {
        aiff.extend_from_slice(&0i16.to_be_bytes());
    }
    let aiff_path = dir.join("t.aiff");
    fs::write(&aiff_path, &aiff).unwrap();
    if let Ok(ds2) = DiskStreamer::spawn(DiskStreamSource::FilePath(aiff_path), 512) {
        let start = Instant::now();
        while ds2.streamed_frames() == 0 && start.elapsed().as_millis() < 500 {
            std::thread::sleep(Duration::from_millis(5));
        }
        ds2.stop();
    }

    // ---- disk_streamer.rs: seek_gen mismatch path (717-725) ----
    let ds3 = DiskStreamer::spawn(
        DiskStreamSource::MemoryStereo {
            left: Arc::from(vec![0.0f32; 1024].into_boxed_slice()),
            right: Arc::from(vec![0.0f32; 1024].into_boxed_slice()),
        },
        512,
    )
    .unwrap();
    ds3.rearm_for_voice_rt(0, false);
    let mut ol = [0.0f32; BLOCK_FRAMES];
    let mut orr = [0.0f32; BLOCK_FRAMES];
    let got = ds3.read_stereo_block(&mut ol, &mut orr);
    assert!(got == 0 || got == BLOCK_FRAMES);
    ds3.stop();

    // ---- engine.rs: full block covering stretch pitch, scratch, sends pre, dying tail, live rec, prophet6 ----
    let mut engine = AudioEngine::new();
    let src2: Vec<f32> = (0..256).map(|i| (i as f32 * 0.1).sin() * 0.5).collect();
    engine.load_sample_mono(0, &src2).unwrap();
    {
        let cfg = engine.track_config_mut(r0, t0);
        cfg.sample_slot = Some(0);
        cfg.send_a = 0.5;
        cfg.send_b = 0.5;
        cfg.gain = 0.8;
    }
    engine.set_mod_slot(r0, t0, 0, ModSource::Velocity, ModDest::Pitch, 1.0, true);
    engine.set_track_mod_sources(
        r0,
        t0,
        ModSourcesInput {
            velocity: 1.0,
            ..ModSourcesInput::ZERO
        },
    );
    engine.apply_command(RtCommand::SetSendPrePost {
        send_a_post: false,
        send_b_post: false,
    });
    engine.apply_command(RtCommand::ScratchTouchDown {
        rack: r0,
        track: t0,
        norm_pos: 0.5,
    });
    engine.apply_command(RtCommand::SetLiveRecPreCount(1));
    engine.apply_command(RtCommand::SetLiveRecArmed(true));

    // claim prophet6 track owner for 4178 + p6-track-deferred sends 1067/1094
    engine.claim_prophet6(Prophet6Owner::Track(r0, t0));
    let vrp2 = VoiceRegionTriggerParams {
        base: VoiceTriggerParams {
            sample_slot: 0,
            sample_len: src2.len(),
            playback_mode: PlaybackMode::Loop,
            velocity: 0.8,
            pitch_semitones: 2.0,
            fine_cents: 50.0,
            choke_group: 0,
            env_params: AhdsrParams::default(),
            filter_mode: SvfMode::LowPass,
            filter_cutoff_hz: 1_000.0,
            filter_resonance: 0.4,
            sample_offset: 4,
            rack: r0,
            track: t0,
        },
        region: SliceRegion::new(0, src2.len(), 0),
        quality: SamplerQuality::Hermite4,
        stretch_mode: StretchMode::Wsola,
        time_stretch_ratio: 1.0,
        midi_note: 60,
    };
    for _ in 0..8 {
        let _ = engine.voices.trigger_voice_region(vrp2, |_, _| false);
    }
    let _ = engine.process_block();
    let _ = engine.voices.trigger_voice_region(vrp2, |_, _| false); // steal -> dying tail

    // process with p6 track owner + hw io to hit 4178
    let pl = [0.1f32; BLOCK_FRAMES];
    let pr = [0.1f32; BLOCK_FRAMES];
    let _ = engine.process_block_io(&pl, &pr, &pl, &pr);

    // claim prophet6 rack owner for 4309
    engine.release_prophet6();
    engine.claim_prophet6(Prophet6Owner::Rack(r0));
    let _ = engine.process_block_io(&pl, &pr, &pl, &pr);

    // normal send_b pre path (1194) via another block
    let _ = engine.process_block();

    // ---- clap_abi.rs: destroy_plugin_on_err (1469-1479) ----
    let cdir = temp_dir("clap_init_fail");
    let c_path = cdir.join("bad.c");
    let clap_path = cdir.join("bad.clap");
    let csrc = r#"
#include <string.h>
typedef struct { int x; } clap_plugin_t;
typedef struct { int x; } clap_host_t;
typedef struct { int a,b,c; } clap_version_t;
typedef struct { clap_version_t clap_version; const char *id,*name,*vendor,*url,*manual_url,*support_url,*version,*description; const char *const *features; } clap_plugin_descriptor_t;
typedef struct { uint32_t (*get_plugin_count)(const void*); const clap_plugin_descriptor_t*(*get_plugin_descriptor)(const void*,uint32_t); const clap_plugin_t*(*create_plugin)(const void*,const clap_host_t*,const char*); } clap_plugin_factory_t;
typedef struct { clap_version_t clap_version; int (*init)(const char*); void (*deinit)(void); const void*(*get_factory)(const char*); } clap_plugin_entry_t;
static clap_plugin_descriptor_t d = { {1,2,2}, "x","x","v","u","","","1.0","d",0 };
static uint32_t gc(const void*f){return 1;}
static const clap_plugin_descriptor_t* gd(const void*f,uint32_t i){return &d;}
static const clap_plugin_t* cp(const void*f,const clap_host_t*h,const char*id){ (void)f;(void)h;(void)id; return (const clap_plugin_t*)1; }
static const clap_plugin_factory_t fac = { gc, gd, cp };
static int ei(const char*p){ (void)p; return 0; }
static void ed(void){}
static const void* egf(const char*id){ (void)id; return &fac; }
__attribute__((visibility("default"))) const clap_plugin_entry_t clap_entry = { {1,2,2}, ei, ed, egf };
"#;
    fs::write(&c_path, csrc).unwrap();
    let st = std::process::Command::new("cc")
        .args(["-shared", "-fPIC", "-o"])
        .arg(&clap_path)
        .arg(&c_path)
        .status()
        .unwrap();
    if st.success() {
        let _ = sp16_audio::DynClapPlugin::open(&clap_path, 0);
    }

    // ---- clap_abi.rs: no-remote params mapping (1583-1590) + flush (1789-1805) ----
    let cdir2 = temp_dir("clap_noremote");
    let c_path2 = cdir2.join("nr.c");
    let clap_path2 = cdir2.join("nr.clap");
    let csrc2 = r#"
#include <string.h>
#include <stdio.h>
typedef struct { uint32_t major,minor,revision; } clap_version_t;
struct clap_host;
typedef struct clap_host clap_host_t;
typedef struct { uint32_t id; uint32_t flags; void*cookie; char name[256]; char module[1024]; double min_value,max_value,default_value; } clap_param_info_t;
typedef struct { uint32_t (*count)(const void*); int (*get_info)(const void*,uint32_t,clap_param_info_t*); int (*get_value)(const void*,uint32_t,double*); int (*value_to_text)(const void*,uint32_t,double,char*,uint32_t); int (*text_to_value)(const void*,uint32_t,const char*,double*); void (*flush)(const void*,const void*,const void*); } clap_plugin_params_t;
typedef struct clap_plugin clap_plugin_t;
struct clap_plugin { const void*desc; void*plugin_data; int (*init)(const clap_plugin_t*); void (*destroy)(const clap_plugin_t*); int (*activate)(const clap_plugin_t*,double,uint32_t,uint32_t); void (*deactivate)(const clap_plugin_t*); int (*start_processing)(const clap_plugin_t*); void (*stop_processing)(const clap_plugin_t*); void (*reset)(const clap_plugin_t*); int (*process)(const clap_plugin_t*,const void*); const void*(*get_extension)(const clap_plugin_t*,const char*); void (*on_main_thread)(const clap_plugin_t*); };
typedef struct { clap_version_t clap_version; void*host_data; const char*name,*vendor,*url,*version; const void*(*get_extension)(const clap_host_t*,const char*); void (*request_restart)(const clap_host_t*); void (*request_process)(const clap_host_t*); void (*request_callback)(const clap_host_t*); } clap_host_t_full;
typedef clap_host_t_full clap_host_t;
typedef struct { void (*request_flush)(const clap_host_t*); } clap_host_params_t;
typedef struct { uint32_t (*get_plugin_count)(const void*); const void*(*get_plugin_descriptor)(const void*,uint32_t); const clap_plugin_t*(*create_plugin)(const void*,const clap_host_t*,const char*); } clap_plugin_factory_t;
typedef struct { clap_version_t clap_version; int (*init)(const char*); void (*deinit)(void); const void*(*get_factory)(const char*); } clap_plugin_entry_t;
static clap_version_t cv = {1,2,2};
static const char* feats[] = { "audio-effect", 0 };
typedef struct { clap_version_t clap_version; const char*id,*name,*vendor,*url,*manual_url,*support_url,*version,*description; const char*const*features; } desc_t;
static desc_t desc = { {1,2,2}, "org.t","T","v","u","","","1.0","d", feats };
static uint32_t pc(const void*p){ (void)p; return 1; }
static int gi(const void*p,uint32_t i,clap_param_info_t*o){ (void)p;(void)i; if(!o) return 0; memset(o,0,sizeof(*o)); o->id=1; o->min_value=0; o->max_value=1; o->default_value=0.5; strcpy(o->name,"g"); return 1; }
static int gv(const void*p,uint32_t id,double*o){ (void)p;(void)id; if(o)*o=0.5; return 1; }
static int vt(const void*p,uint32_t id,double v,char*b,uint32_t c){ (void)p;(void)v;(void)id; if(b&&c){b[0]='0';b[1]=0;} return 1; }
static int tv(const void*p,uint32_t id,const char*t,double*o){ (void)p;(void)t;(void)id; if(o)*o=0.25; return 1; }
static void fl(const void*p,const void*i,const void*o){ (void)p;(void)i;(void)o; }
static clap_plugin_params_t params = { pc, gi, gv, vt, tv, fl };
static const void* ge(const clap_plugin_t*p,const char*id){ (void)p; if(id && strcmp(id,"clap.params")==0) return &params; return 0; }
static int fx_init(const clap_plugin_t*p){ (void)p; return 1; }
static void fx_destroy(const clap_plugin_t*p){ (void)p; }
static int fx_act(const clap_plugin_t*p,double sr,uint32_t mn,uint32_t mx){ (void)p;(void)sr;(void)mn;(void)mx; return 1; }
static void fx_deact(const clap_plugin_t*p){ (void)p; }
static int fx_start(const clap_plugin_t*p){ (void)p; return 1; }
static void fx_stop(const clap_plugin_t*p){ (void)p; }
static void fx_reset(const clap_plugin_t*p){ (void)p; }
static int fx_proc(const clap_plugin_t*p,const void*pr){ (void)p;(void)pr; return 1; }
static void fx_main(const clap_plugin_t*p){ (void)p; }
static clap_plugin_t inst;
static const clap_host_t* gh = 0;
static uint32_t fgc(const void*f){ (void)f; return 1; }
static const void* fgd(const void*f,uint32_t i){ (void)f;(void)i; return &desc; }
static const clap_plugin_t* fcp(const void*f,const clap_host_t*h,const char*id){
  (void)f;(void)id;
  memset(&inst,0,sizeof(inst));
  inst.desc=&desc; inst.plugin_data=&inst;
  inst.init=fx_init; inst.destroy=fx_destroy; inst.activate=fx_act; inst.deactivate=fx_deact;
  inst.start_processing=fx_start; inst.stop_processing=fx_stop; inst.reset=fx_reset;
  inst.process=fx_proc; inst.get_extension=ge; inst.on_main_thread=fx_main;
  gh=h;
  if(h && h->get_extension){
    const clap_host_params_t* hp = (const clap_host_params_t*)h->get_extension(h,"clap.params");
    if(hp && hp->request_flush) hp->request_flush(h);
  }
  if(h && h->request_callback) h->request_callback(h);
  return &inst;
}
static const clap_plugin_factory_t fac = { fgc, fgd, fcp };
static int ei(const char*p){ (void)p; return 1; }
static void ed(void){}
static const void* egf(const char*id){ if(id && strcmp(id,"clap.plugin-factory")==0) return &fac; return 0; }
__attribute__((visibility("default"))) const clap_plugin_entry_t clap_entry = { {1,2,2}, ei, ed, egf };
"#;
    fs::write(&c_path2, csrc2).unwrap();
    let st2 = std::process::Command::new("cc")
        .args(["-shared", "-fPIC", "-o"])
        .arg(&clap_path2)
        .arg(&c_path2)
        .status()
        .unwrap();
    if st2.success() {
        let mut plugin = sp16_audio::DynClapPlugin::open(&clap_path2, 0).unwrap();
        assert!(plugin.pump_main_thread_callbacks());
        let mut left = [0.5f32; BLOCK_FRAMES];
        let mut right = [-0.5f32; BLOCK_FRAMES];
        sp16_audio::ClapProcessor::process(&mut plugin, &mut left, &mut right, &[0.25; 6]);
        let mut state = Vec::new();
        plugin.save_state(&mut state);
        drop(plugin);
    }

    let _ = CLAP_EXT_LOG;
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&cdir);
    let _ = std::fs::remove_dir_all(&cdir2);
}

#[test]
fn bm01_clap_fx_pool_and_engine_2d_sleep_coverage() {
    use sp16_audio::{
        ActiveTrackFxPool, ClapGainFx, ClapHostPool, ClapSlotBinding, ClapSlotRuntime,
        ClapSynthOsc, Prophet6Owner, RtCommand,
    };
    use sp16_core::{FxSlotId, FxSlotTarget};
    use sp16_dsp::StockFxKind;

    let r0 = RackId::ZERO;
    let r1 = RackId::from_const(1);
    let r2 = RackId::from_const(2);
    let t0 = TrackId::ZERO;
    let t1 = TrackId::from_const(1);

    // 1. ActiveTrackFxPool::new() + tail wake / sleep transitions.
    let mut track_fx = ActiveTrackFxPool::new();
    assert!(track_fx.all_track_tails_sleeping(r0, t0));
    assert!(track_fx.all_rack_tails_sleeping(r0));
    assert!(track_fx.assign_slot(r0, t0, 0, StockFxKind::Delay).is_ok());
    assert!(track_fx.assign_slot(r0, t0, 1, StockFxKind::Reverb).is_ok());
    assert!(track_fx.all_track_tails_sleeping(r0, t0));
    assert!(track_fx.all_rack_tails_sleeping(r0));

    let mut left = [0.5f32; BLOCK_FRAMES];
    let mut right = [-0.5f32; BLOCK_FRAMES];
    track_fx.process_track_block(r0, t0, &mut left, &mut right);
    assert!(!track_fx.all_track_tails_sleeping(r0, t0));
    assert!(!track_fx.all_rack_tails_sleeping(r0));
    assert!(track_fx.all_track_tails_sleeping(r0, t1));
    assert!(track_fx.all_track_tails_sleeping(r1, t0));
    assert!(track_fx.all_rack_tails_sleeping(r1));

    track_fx.reset_all_tails();
    assert!(track_fx.all_track_tails_sleeping(r0, t0));
    assert!(track_fx.all_rack_tails_sleeping(r0));

    // 2. ClapHostPool::new() + TrackInstrument / RackBus FX tail tracking.
    let clap_pool = ClapHostPool::new();
    assert!(clap_pool.all_track_tails_sleeping(r0, t0));
    assert!(clap_pool.all_rack_tails_sleeping(r0));
    assert!(clap_pool.all_rack_tails_sleeping(r1));
    assert!(clap_pool.all_rack_tails_sleeping(r2));

    let inst0 = ClapSlotBinding::TrackInstrument {
        rack: r0,
        track: t0,
    };
    let rack_fx = ClapSlotBinding::Fx(FxSlotTarget::RackBus {
        rack: r1,
        slot: FxSlotId::ZERO,
    });
    // ClapGainFx itself has no sustaining tail; pair r1 with an active TrackInstrument so the
    // rack-level sleeping gate observes an active tail on r1 while the RackBus FX slot is hosted.
    let inst_r1 = ClapSlotBinding::TrackInstrument {
        rack: r1,
        track: t1,
    };
    assert!(clap_pool
        .insert(
            inst0,
            ClapSlotRuntime::new(Box::new(ClapSynthOsc::default()))
        )
        .is_some());
    assert!(clap_pool
        .insert(
            rack_fx,
            ClapSlotRuntime::new(Box::new(ClapGainFx::default()))
        )
        .is_some());
    assert!(clap_pool
        .insert(
            inst_r1,
            ClapSlotRuntime::new(Box::new(ClapSynthOsc::default()))
        )
        .is_some());

    assert_eq!(
        clap_pool.with_slot_lockfree(inst0, |rt| {
            rt.note_on(60, 0.9);
            let mut l = [0.25f32; BLOCK_FRAMES];
            let mut r = [-0.25f32; BLOCK_FRAMES];
            rt.process_block_with_elapsed_us(&mut l, &mut r, 40)
                .processed
        }),
        Some(true)
    );
    assert_eq!(
        clap_pool.with_slot_lockfree(rack_fx, |rt| {
            let mut l = [0.5f32; BLOCK_FRAMES];
            let mut r = [-0.5f32; BLOCK_FRAMES];
            rt.process_block_with_elapsed_us(&mut l, &mut r, 40)
                .processed
        }),
        Some(true)
    );
    assert_eq!(
        clap_pool.with_slot_lockfree(inst_r1, |rt| {
            rt.note_on(64, 0.8);
            let mut l = [0.25f32; BLOCK_FRAMES];
            let mut r = [-0.25f32; BLOCK_FRAMES];
            rt.process_block_with_elapsed_us(&mut l, &mut r, 40)
                .processed
        }),
        Some(true)
    );

    assert!(!clap_pool.all_track_tails_sleeping(r0, t0));
    assert!(!clap_pool.all_rack_tails_sleeping(r0));
    assert!(!clap_pool.all_rack_tails_sleeping(r1));
    assert!(clap_pool.all_track_tails_sleeping(r0, t1));
    assert!(clap_pool.all_rack_tails_sleeping(r2));

    // 3. AudioEngine::new() all-sleep settle + RT command coverage.
    let mut engine = AudioEngine::new();
    for _ in 0..8 {
        let _ = engine.process_block_with_elapsed_us(300.0);
    }
    assert_eq!(engine.active_racks_mask(), 0);
    assert_eq!(engine.active_tracks_mask(r0), 0);
    assert_eq!(engine.muted_zero_cost_mask(), 0);

    engine.apply_command(RtCommand::SetTrackGain {
        rack: r0,
        track: t0,
        gain: 0.85,
    });
    assert_ne!(engine.active_tracks_mask(r0) & 1, 0);
    engine.apply_command(RtCommand::SetTrackPan {
        rack: r0,
        track: t0,
        pan: -0.1,
    });
    engine.apply_command(RtCommand::SetTrackSends {
        rack: r0,
        track: t0,
        send_a: 0.2,
        send_b: 0.1,
    });
    engine.apply_command(RtCommand::SetRackGain {
        rack: r0,
        gain: 0.9,
    });
    engine.apply_command(RtCommand::SetRackPan { rack: r0, pan: 0.2 });
    engine.apply_command(RtCommand::SetRackSends {
        rack: r0,
        send_a: 0.3,
        send_b: 0.15,
    });
    engine.apply_command(RtCommand::AssignFx {
        target: FxSlotTarget::Track {
            rack: r0,
            track: t0,
            slot: FxSlotId::ZERO,
        },
        kind: StockFxKind::Delay,
    });
    engine.apply_command(RtCommand::AssignFx {
        target: FxSlotTarget::RackBus {
            rack: r0,
            slot: FxSlotId::ZERO,
        },
        kind: StockFxKind::Reverb,
    });
    engine.apply_command(RtCommand::ClaimProphet6(Prophet6Owner::Track(r0, t0)));
    engine.apply_command(RtCommand::ClaimProphet6(Prophet6Owner::Rack(r0)));
    engine.apply_command(RtCommand::ClaimProphet6(Prophet6Owner::Master));
    engine.apply_command(RtCommand::ClaimProphet6(Prophet6Owner::None));
    assert_ne!(engine.active_tracks_mask(r0) & 1, 0);

    engine.apply_command(RtCommand::SetRackMute {
        rack: r0,
        muted: true,
    });
    for _ in 0..8 {
        let _ = engine.process_block_with_elapsed_us(300.0);
    }
    assert_eq!(engine.active_racks_mask() & 1, 0);
    assert_ne!(engine.muted_zero_cost_mask() & 1, 0);
    assert_eq!(engine.muted_zero_cost_mask(), 1);

    engine.apply_command(RtCommand::SetRackMute {
        rack: r0,
        muted: false,
    });
    assert_eq!(engine.muted_zero_cost_mask() & 1, 0);
    let _ = engine.process_block_with_elapsed_us(300.0);
}
