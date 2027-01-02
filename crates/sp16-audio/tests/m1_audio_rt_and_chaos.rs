//! Milestone M1 Forensic QA & Chaos Suite for `sp16-audio`.
//!
//! Strictly executable, zero-mock, zero-unwrap/expect/panic verification of:
//! - `CountingRtAllocator` (`#[cfg(feature = "rt-audit")]`): 512 consecutive 64-sample RT blocks
//!   across multi-rack playback + FX + voice stealing + route fades + mute gating -> `rt_alloc_count() == 0`.
//! - Chaos Domain 1 (`DspBudgetGovernor`): 80% `Warn`, 85% `Guard` shedding + heavy FX block, <75% `Nominal`.
//! - Chaos Domain 2 (`GlobalVoicePool` 64-voice storm): 256 triggers across 16 racks (`<= 64` active),
//!   4-tier stealing + 16-sample fade-out audio bounds, and `INV-V3-12` per-rack ChokeGroup isolation.
//! - Chaos Domain 3 (`ActiveTrackFxPool` 64-slot saturation + `WF-07` 441-sample clickless FX swap).
//! - Muted-Rack Zero-Cost Gate (`WF-10`): bit clears after 4 silent blocks `< -90 dBFS`, `0` rack blocks
//!   processed while muted, phase-locked unmute resume.
//! - `RED-09` Slave-First `CodecGroup` Drop Order (`ak4452,1c -> ak4452,1p -> ak4452,0c -> ak4452,0p -> ak4458,0p`).

use std::f32::consts::TAU;
use std::sync::Arc;

use sp16_audio::{
    is_valid_symbolic_alsa_device, rt_audit, ActiveTrackFxPool, AudioEngine, AudioEngineError,
    BlockOutput, BudgetGovernorState, CodecError, CodecGroup, DspBudgetGovernor, FxPoolError,
    GlobalVoicePool, OutputRoute, RecordingCodecBackend, RtCommand, SampleBank, SampleBuffer,
    StealTier, VoiceTriggerParams, BLOCK_BUDGET_US, GLOBAL_VOICE_COUNT, RED_09_TEARDOWN_ORDER,
    STREAM_AK4452_0_CAPTURE, STREAM_AK4452_0_PLAYBACK, STREAM_AK4452_1_CAPTURE,
    STREAM_AK4452_1_PLAYBACK, STREAM_AK4458_0_PLAYBACK, TRACK_FX_POOL_CAPACITY,
    TRIPLE_SSI_OPEN_ORDER,
};
use sp16_core::{FxSlotId, FxSlotTarget, RackId, SendBusId, StepIdx, TrackId, RACK_COUNT};
use sp16_dsp::{
    AhdsrParams, FxParams, PlaybackMode, StockFxKind, SvfMode, BLOCK_FRAMES, F32_EXP_MASK,
    SAMPLE_RATE_F32,
};

#[cfg(feature = "rt-audit")]
#[global_allocator]
static M1_QA_RT_ALLOC: sp16_audio::CountingRtAllocator = sp16_audio::CountingRtAllocator::new();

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

fn assert_block_output_clean(out: &BlockOutput) {
    for ch in &out.tdm {
        for &s in ch {
            assert!(
                is_strictly_clean(s),
                "dirty TDM bits: {:#010x}",
                s.to_bits()
            );
        }
    }
    for &s in out
        .main_l
        .iter()
        .chain(out.main_r.iter())
        .chain(out.cue_l.iter())
        .chain(out.cue_r.iter())
    {
        assert!(
            is_strictly_clean(s),
            "dirty output bits: {:#010x}",
            s.to_bits()
        );
    }
}

fn make_sine(freq_hz: f32, len: usize, amp: f32) -> Vec<f32> {
    (0..len)
        .map(|i| amp * (TAU * freq_hz * (i as f32) / SAMPLE_RATE_F32).sin())
        .collect()
}

#[test]
fn m1_rt_audit_512_blocks_multi_rack_fx_stealing_fades_mute_zero_allocs() {
    let mut engine = AudioEngine::new();

    // Off-RT setup: populate samples across 8 Racks x 4 Tracks, Track/Rack/Send/Master FX, steps.
    let tone_a = make_sine(220.0, 2048, 0.55);
    let tone_b = make_sine(330.0, 2048, 0.45);
    for r in 0..8u8 {
        let rack = RackId::clamped(r);
        for t in 0..4u8 {
            let track = TrackId::clamped(t);
            let buf = if (r + t) % 2 == 0 { &tone_a } else { &tone_b };
            assert!(engine.load_track_sample_mono(rack, track, buf).is_ok());
            engine.track_config_mut(rack, track).send_a = 0.25;
            engine.track_config_mut(rack, track).send_b = 0.20;
            engine.track_config_mut(rack, track).choke_group = if t < 2 { 1 } else { 0 };
            engine
                .seq
                .track_mut(rack, track)
                .toggle_step(StepIdx::clamped((t * 4) % 16));
        }
    }

    assert!(engine
        .assign_fx(
            FxSlotTarget::Track {
                rack: RackId::from_const(0),
                track: TrackId::from_const(0),
                slot: FxSlotId::from_const(0),
            },
            StockFxKind::Filter
        )
        .is_ok());
    assert!(engine
        .assign_fx(
            FxSlotTarget::Track {
                rack: RackId::from_const(0),
                track: TrackId::from_const(0),
                slot: FxSlotId::from_const(1),
            },
            StockFxKind::Drive
        )
        .is_ok());
    assert!(engine
        .assign_fx(
            FxSlotTarget::RackBus {
                rack: RackId::from_const(1),
                slot: FxSlotId::from_const(0),
            },
            StockFxKind::Chorus
        )
        .is_ok());
    assert!(engine
        .assign_fx(
            FxSlotTarget::SendBus {
                bus: SendBusId::from_const(0),
                slot: FxSlotId::from_const(0),
            },
            StockFxKind::Delay
        )
        .is_ok());
    assert!(engine
        .assign_fx(
            FxSlotTarget::SendBus {
                bus: SendBusId::from_const(1),
                slot: FxSlotId::from_const(0),
            },
            StockFxKind::Reverb
        )
        .is_ok());
    assert!(engine
        .assign_fx(
            FxSlotTarget::Master {
                slot: FxSlotId::from_const(0),
            },
            StockFxKind::StereoWidth
        )
        .is_ok());

    engine.seq.set_bpm_x100(12_800);
    engine.seq.play();

    // Enter RT audit scope and execute 512 consecutive 64-sample RT blocks with live commands,
    // voice bursts (forcing voice stealing), route SelectorFade, FX swap, and mute gating!
    rt_audit::reset_rt_alloc_count();
    let mut dirty_seen = false;
    {
        let _guard = rt_audit::RtScopeGuard::enter();
        for blk in 0..512u32 {
            // Burst live triggers periodically to exercise 64-voice stealing inside RT loop.
            if blk % 16 == 0 {
                for r in 0..8u8 {
                    let _ = engine.push_command(RtCommand::TriggerTrack {
                        rack: RackId::clamped(r),
                        track: TrackId::clamped((blk % 4) as u8),
                        velocity: 115,
                        pitch_semitones: 0,
                        sample_offset: 0,
                    });
                }
            }
            if blk == 32 {
                let _ = engine.push_command(RtCommand::SwapTrackFxSlots {
                    rack: RackId::from_const(0),
                    track: TrackId::from_const(0),
                    slot_a: 0,
                    slot_b: 1,
                });
            }
            if blk == 64 {
                let _ = engine.push_command(RtCommand::SetTrackOutputRoute {
                    rack: RackId::from_const(0),
                    track: TrackId::from_const(1),
                    route: OutputRoute::Out34,
                });
            }
            if blk == 128 {
                let _ = engine.push_command(RtCommand::SetRackMute {
                    rack: RackId::from_const(2),
                    muted: true,
                });
            }
            if blk == 256 {
                let _ = engine.push_command(RtCommand::SetRackMute {
                    rack: RackId::from_const(2),
                    muted: false,
                });
            }

            let out = engine.process_block();
            for &s in out.main_l.iter().chain(out.main_r.iter()) {
                if !is_strictly_clean(s) {
                    dirty_seen = true;
                }
            }
            while engine.pop_telemetry().is_some() {}
        }
    }
    let allocs = rt_audit::rt_alloc_count();

    assert!(
        !dirty_seen,
        "non-finite or subnormal audio sample emitted in 512 RT blocks"
    );
    assert_eq!(
        allocs, 0,
        "INV-V3-13 VIOLATION: {allocs} heap allocations inside 512 RT blocks!"
    );
    assert_eq!(engine.blocks_processed(), 512);
}

#[test]
fn m1_chaos_domain_1_dsp_budget_governor_warn_guard_shedding_and_hysteresis() {
    // 1. Standalone EMA governor with alpha = 1.0 for exact boundary testing.
    let mut gov = DspBudgetGovernor::with_alpha(1.0);
    assert_eq!(gov.state(), BudgetGovernorState::Nominal);
    assert!(gov.allows_new_heavy_fx());
    assert!(!gov.should_shed());

    // Below 80% stays Nominal.
    assert_eq!(
        gov.observe_block_us(BLOCK_BUDGET_US * 0.79),
        BudgetGovernorState::Nominal
    );
    // Crossing >= 80% enters Warn.
    assert_eq!(
        gov.observe_block_us(BLOCK_BUDGET_US * 0.81),
        BudgetGovernorState::Warn
    );
    assert!(gov.allows_new_heavy_fx());
    // Hysteresis: 77% stays Warn (must drop strictly below 75%).
    assert_eq!(
        gov.observe_block_us(BLOCK_BUDGET_US * 0.77),
        BudgetGovernorState::Warn
    );
    // Crossing >= 85% enters Guard (blocks new heavy FX, enables shedding).
    assert_eq!(
        gov.observe_block_us(BLOCK_BUDGET_US * 0.88),
        BudgetGovernorState::Guard
    );
    assert!(!gov.allows_new_heavy_fx());
    assert!(gov.should_shed());
    assert_eq!(gov.xrun_count(), 0);

    // Dropping to 78% transitions Guard -> Warn (NOT Nominal yet!).
    assert_eq!(
        gov.observe_block_us(BLOCK_BUDGET_US * 0.78),
        BudgetGovernorState::Warn
    );
    // Dropping to 75.5% stays Warn (hysteresis!).
    assert_eq!(
        gov.observe_block_us(BLOCK_BUDGET_US * 0.755),
        BudgetGovernorState::Warn
    );
    // Dropping strictly below 75% returns to Nominal.
    assert_eq!(
        gov.observe_block_us(BLOCK_BUDGET_US * 0.72),
        BudgetGovernorState::Nominal
    );
    assert!(gov.allows_new_heavy_fx());
    assert!(!gov.should_shed());

    // 2. Live engine integration: Guard sheds low-priority voice/tail and refuses heavy FX.
    let mut engine = AudioEngine::new();
    engine.governor = DspBudgetGovernor::with_alpha(1.0);
    let tone = make_sine(440.0, 2048, 0.7);
    let r0 = RackId::from_const(0);
    let t0 = TrackId::from_const(0);
    assert!(engine.load_track_sample_mono(r0, t0, &tone).is_ok());
    engine.apply_command(RtCommand::TriggerTrack {
        rack: r0,
        track: t0,
        velocity: 120,
        pitch_semitones: 0,
        sample_offset: 0,
    });

    let out = engine.process_block_with_elapsed_us(BLOCK_BUDGET_US * 0.90);
    assert_block_output_clean(out);
    assert_eq!(engine.governor.state(), BudgetGovernorState::Guard);
    assert_eq!(engine.governor.xrun_count(), 0);
    assert!(engine.governor.shed_events() >= 1);
    assert_eq!(
        engine.assign_fx(
            FxSlotTarget::Master {
                slot: FxSlotId::from_const(0)
            },
            StockFxKind::Reverb
        ),
        Err(AudioEngineError::DspBudgetGuard)
    );

    // Drop back below 75% -> Nominal restored and FX assignment succeeds again.
    let _ = engine.process_block_with_elapsed_us(BLOCK_BUDGET_US * 0.60);
    assert_eq!(engine.governor.state(), BudgetGovernorState::Nominal);
    assert!(engine
        .assign_fx(
            FxSlotTarget::Master {
                slot: FxSlotId::from_const(0)
            },
            StockFxKind::Reverb
        )
        .is_ok());
}

#[test]
fn m1_chaos_domain_2_voice_pool_256_note_storm_4_tier_steal_and_per_rack_choke_inv_v3_12() {
    let mut pool = GlobalVoicePool::new();
    let mut bank = SampleBank::new();
    let sine = make_sine(261.63, 2048, 0.5);
    assert!(bank.insert(0, SampleBuffer::from_mono(&sine)));

    let make_params =
        |rack: RackId, track: TrackId, choke_group: u8, velocity: f32| VoiceTriggerParams {
            rack,
            track,
            sample_slot: 0,
            sample_len: sine.len(),
            playback_mode: PlaybackMode::Loop,
            velocity,
            pitch_semitones: 0.0,
            fine_cents: 0.0,
            choke_group,
            env_params: AhdsrParams::new(4, 0, 0, 1.0, 128),
            filter_mode: SvfMode::LowPass,
            filter_cutoff_hz: 18_000.0,
            filter_resonance: 0.0,
            sample_offset: 0,
        };

    // 1. INV-V3-12: Per-rack ChokeGroup 1 on Rack 1 MUST NEVER kill voices on Rack 2!
    let r0 = RackId::from_const(0);
    let r1 = RackId::from_const(1);
    let t0 = TrackId::from_const(0);
    let t1 = TrackId::from_const(1);

    let v_r0_t0 = pool.trigger_voice(make_params(r0, t0, 1, 0.9), |_, _| false);
    let v_r1_t0 = pool.trigger_voice(make_params(r1, t0, 1, 0.9), |_, _| false);
    assert_eq!(v_r1_t0.choked_count, 0);

    let v_r0_t1 = pool.trigger_voice(make_params(r0, t1, 1, 0.9), |_, _| false);
    assert_eq!(v_r0_t1.choked_count, 1);
    assert!(pool
        .voice(v_r0_t0.voice_index)
        .is_some_and(|v| v.fade_out_16_rem > 0));
    assert!(pool
        .voice(v_r1_t0.voice_index)
        .is_some_and(|v| v.fade_out_16_rem == 0 && !v.is_idle()));

    // 2. 256-note simultaneous storm across all 16 Racks x 16 Tracks:
    //    active_voice_count() MUST NEVER exceed 64, and rendered audio stays clean & bounded!
    let mut storm_pool = GlobalVoicePool::new();
    let mut idle_hits = 0usize;
    let mut steal_hits = 0usize;

    for n in 0..256usize {
        let rack = RackId::clamped((n % RACK_COUNT) as u8);
        let track = TrackId::clamped((n / RACK_COUNT) as u8);
        let vel = 0.25 + ((n % 7) as f32) * 0.1;
        let alloc =
            storm_pool.trigger_voice(make_params(rack, track, 0, vel), |r, _| r.get() == 15);
        assert!(storm_pool.active_voice_count() <= GLOBAL_VOICE_COUNT);
        if alloc.tier == StealTier::Idle {
            idle_hits += 1;
        } else {
            steal_hits += 1;
        }

        // Render audio blocks periodically during the storm to verify dying-tail 16-sample fades!
        if n % 32 == 31 {
            let mut out_l = [0.0f32; BLOCK_FRAMES];
            let mut out_r = [0.0f32; BLOCK_FRAMES];
            let mut track_l = [0.0f32; BLOCK_FRAMES];
            let mut track_r = [0.0f32; BLOCK_FRAMES];
            for r in 0..RACK_COUNT {
                let rk = RackId::clamped(r as u8);
                for t in 0..16u8 {
                    track_l.fill(0.0);
                    track_r.fill(0.0);
                    let _ = storm_pool.render_track_voices(
                        rk,
                        TrackId::clamped(t),
                        &bank,
                        (&mut track_l, &mut track_r),
                        (1.0, 1.0),
                    );
                    for i in 0..BLOCK_FRAMES {
                        assert!(is_strictly_clean(track_l[i]));
                        assert!(is_strictly_clean(track_r[i]));
                        out_l[i] += track_l[i] * 0.05;
                        out_r[i] += track_r[i] * 0.05;
                    }
                }
            }
            for &s in out_l.iter().chain(out_r.iter()) {
                assert!(is_strictly_clean(s));
                assert!(s.abs() < 4.0);
            }
        }
    }

    assert_eq!(idle_hits, GLOBAL_VOICE_COUNT);
    assert_eq!(steal_hits, 256 - GLOBAL_VOICE_COUNT);
    assert_eq!(storm_pool.active_voice_count(), GLOBAL_VOICE_COUNT);
    assert_eq!(storm_pool.steal_count(), (256 - GLOBAL_VOICE_COUNT) as u64);
}

#[test]
fn m1_chaos_domain_3_fx_pool_64_saturation_and_wf07_441_sample_clickless_swap() {
    // 1. Saturate all 64 slots cleanly; 65th MUST fail with PoolExhausted without corrupting slot 0..63.
    let mut pool = ActiveTrackFxPool::new();
    for i in 0..TRACK_FX_POOL_CAPACITY {
        let rack = RackId::clamped((i / 16) as u8);
        let track = TrackId::clamped((i % 16) as u8);
        let kind = StockFxKind::ALL[i % StockFxKind::ALL.len()];
        assert!(pool.assign_slot(rack, track, 0, kind).is_ok());
    }
    assert_eq!(pool.active_count(), TRACK_FX_POOL_CAPACITY);

    assert_eq!(
        pool.assign_slot(
            RackId::from_const(10),
            TrackId::from_const(5),
            2,
            StockFxKind::Reverb
        ),
        Err(FxPoolError::PoolExhausted)
    );
    assert_eq!(pool.active_count(), TRACK_FX_POOL_CAPACITY);

    // Replacing an ALREADY occupied slot reuses its entry and succeeds even at 64/64 saturation!
    assert!(pool
        .assign_slot(
            RackId::from_const(0),
            TrackId::from_const(0),
            0,
            StockFxKind::Chorus
        )
        .is_ok());
    assert_eq!(pool.active_count(), TRACK_FX_POOL_CAPACITY);

    // 2. Clickless 441-sample swap between FX1 (Filter) and FX2 (Drive) on live continuous sine.
    let mut swap_pool = ActiveTrackFxPool::new();
    let r2 = RackId::from_const(2);
    let t4 = TrackId::from_const(4);
    assert!(swap_pool
        .assign_slot(r2, t4, 0, StockFxKind::Filter)
        .is_ok());
    assert!(swap_pool.assign_slot(r2, t4, 1, StockFxKind::Drive).is_ok());
    assert!(swap_pool.set_slot_params(r2, t4, 0, FxParams([0.65, 0.1, 0.0, 0.0, 0.5, 1.0])));
    assert!(swap_pool.set_slot_params(r2, t4, 1, FxParams([0.30, 0.7, 0.0, 0.55, 0.0, 1.0])));

    let mut phase = 0usize;
    let mut prev_l = 0.0f32;
    for _ in 0..8 {
        let mut l = [0.0f32; BLOCK_FRAMES];
        let mut r = [0.0f32; BLOCK_FRAMES];
        for i in 0..BLOCK_FRAMES {
            let s = 0.35 * (TAU * 220.0 * (phase as f32) / SAMPLE_RATE_F32).sin();
            l[i] = s;
            r[i] = s;
            phase += 1;
        }
        swap_pool.process_track_block(r2, t4, &mut l, &mut r);
        prev_l = l[BLOCK_FRAMES - 1];
    }

    assert!(swap_pool.swap_track_fx_slots(r2, t4, 0, 1).is_ok());
    assert!(swap_pool.is_track_reordering(r2, t4));
    assert_eq!(swap_pool.slot_kind(r2, t4, 0), Some(StockFxKind::Drive));
    assert_eq!(swap_pool.slot_kind(r2, t4, 1), Some(StockFxKind::Filter));

    let mut max_delta = 0.0f32;
    for blk in 0..7 {
        let mut l = [0.0f32; BLOCK_FRAMES];
        let mut r = [0.0f32; BLOCK_FRAMES];
        for i in 0..BLOCK_FRAMES {
            let s = 0.35 * (TAU * 220.0 * (phase as f32) / SAMPLE_RATE_F32).sin();
            l[i] = s;
            r[i] = s;
            phase += 1;
        }
        swap_pool.process_track_block(r2, t4, &mut l, &mut r);
        if blk < 6 {
            assert!(swap_pool.is_track_reordering(r2, t4));
        }
        for &s in &l {
            assert!(is_strictly_clean(s));
            let d = (s - prev_l).abs();
            if d > max_delta {
                max_delta = d;
            }
            prev_l = s;
        }
    }
    assert!(!swap_pool.is_track_reordering(r2, t4));
    assert!(
        max_delta < 0.12,
        "441-sample FX swap click exceeded threshold: max_delta={max_delta}"
    );
}

#[test]
fn m1_muted_rack_zero_cost_gate_skips_rack_2_and_resumes_phase_locked_wf10() {
    const TEST_BLOCK_US: f32 = 300.0;
    let mut engine = AudioEngine::new();
    let r0 = RackId::from_const(0); // Rack 1
    let r1 = RackId::from_const(1); // Rack 2
    let t0 = TrackId::from_const(0);

    let hit = make_sine(440.0, 22_050, 0.75);
    assert!(engine.load_track_sample_mono(r0, t0, &hit).is_ok());
    assert!(engine.load_track_sample_mono(r1, t0, &hit).is_ok());

    for r in [r0, r1] {
        engine.set_pattern_data(r, t0, sp16_seq::PatternData::new());
        for step in [0u8, 4, 8, 12] {
            let mut step_ev = sp16_seq::StepEvent::trigger(100);
            step_ev.gate_ticks = 0;
            assert!(engine
                .push_command(RtCommand::SetStepEvent {
                    rack: r,
                    track: t0,
                    step: StepIdx::from_const(step),
                    event: step_ev,
                })
                .is_ok());
        }
    }
    // Mute Racks 3..16 immediately so only Rack 1 + Rack 2 are active.
    for r in 2..16u8 {
        assert!(engine
            .push_command(RtCommand::SetRackMute {
                rack: RackId::clamped(r),
                muted: true,
            })
            .is_ok());
    }
    assert!(engine.push_command(RtCommand::SetBpmX100(12_000)).is_ok());
    assert!(engine.push_command(RtCommand::Play).is_ok());

    // Settle Racks 3..16 into MutedZeroCost (4 silent blocks).
    for _ in 0..8 {
        assert_block_output_clean(engine.process_block_with_elapsed_us(TEST_BLOCK_US));
    }
    assert_eq!(engine.active_racks_mask(), 0b11);

    // Mute Rack 2 (bit 1): verify bit clears after tail fades + 4 silent blocks (< -90 dBFS).
    assert!(engine
        .push_command(RtCommand::SetRackMute {
            rack: r1,
            muted: true,
        })
        .is_ok());
    for _ in 0..16 {
        assert_block_output_clean(engine.process_block_with_elapsed_us(TEST_BLOCK_US));
    }
    assert_eq!(engine.active_racks_mask() & (1 << 1), 0);
    assert_eq!(engine.active_racks_mask(), 0b01);

    // Over 200 blocks with ONLY Rack 1 active, racks_processed_blocks increments by EXACTLY 200
    // (proving Rack 2 processed 0 blocks while muted!).
    let start_rack_blocks = engine.racks_processed_blocks();
    for _ in 0..200 {
        assert_block_output_clean(engine.process_block_with_elapsed_us(TEST_BLOCK_US));
        assert_eq!(engine.last_telemetry().rack_vu[1].max_peak(), 0.0);
    }
    assert_eq!(engine.racks_processed_blocks() - start_rack_blocks, 200);

    // Sequencer cursors remain 100% phase-locked across Rack 1 and muted Rack 2!
    assert_eq!(
        engine.seq.track(r1, t0).step_cursor,
        engine.seq.track(r0, t0).step_cursor
    );
    assert_eq!(
        engine.seq.track(r1, t0).tick_in_step,
        engine.seq.track(r0, t0).tick_in_step
    );
    assert_eq!(
        engine.seq.track(r1, t0).total_ticks,
        engine.seq.track(r0, t0).total_ticks
    );

    // Unmute Rack 2: immediately wakes bit 1 and resumes audible playback phase-locked!
    assert!(engine
        .push_command(RtCommand::SetRackMute {
            rack: r1,
            muted: false,
        })
        .is_ok());
    let _ = engine.process_block_with_elapsed_us(TEST_BLOCK_US);
    assert_eq!(engine.active_racks_mask(), 0b11);

    let mut r1_peak = 0.0f32;
    for _ in 0..600 {
        assert_block_output_clean(engine.process_block_with_elapsed_us(TEST_BLOCK_US));
        r1_peak = r1_peak.max(engine.last_telemetry().rack_vu[1].max_peak());
    }
    assert!(r1_peak > 0.05, "unmuted Rack 2 produced no audible peak");
}

#[test]
fn m1_red09_slave_first_codec_group_drop_order_and_symbolic_card_guard() {
    // 1. Symbolic ALSA card-name guard rejects numeric hw:0,0.
    assert!(is_valid_symbolic_alsa_device("hw:ak4458audio,0"));
    assert!(is_valid_symbolic_alsa_device("hw:ak4452audio,0"));
    assert!(is_valid_symbolic_alsa_device("hw:ak4452audio,1"));
    assert!(!is_valid_symbolic_alsa_device("hw:0,0"));
    assert!(!is_valid_symbolic_alsa_device("hw:1,0"));
    assert!(!is_valid_symbolic_alsa_device("default"));

    // 2. Full open -> drop enforces exact RED-09 slave-first teardown sequence!
    let backend = RecordingCodecBackend::new();
    {
        let group = CodecGroup::open(Arc::clone(&backend), 64);
        assert!(group.is_ok());
        assert_eq!(backend.opened_sequence(), TRIPLE_SSI_OPEN_ORDER);
        if let Ok(g) = group {
            let specs = g.specs_in_teardown_order();
            assert_eq!(specs[0].stream_id, STREAM_AK4452_1_CAPTURE);
            assert_eq!(specs[1].stream_id, STREAM_AK4452_1_PLAYBACK);
            assert_eq!(specs[2].stream_id, STREAM_AK4452_0_CAPTURE);
            assert_eq!(specs[3].stream_id, STREAM_AK4452_0_PLAYBACK);
            assert_eq!(specs[4].stream_id, STREAM_AK4458_0_PLAYBACK);
        }
    }
    assert_eq!(
        backend.closed_sequence(),
        vec![
            "hw:ak4452audio,1c",
            "hw:ak4452audio,1p",
            "hw:ak4452audio,0c",
            "hw:ak4452audio,0p",
            "hw:ak4458audio,0p",
        ]
    );
    assert_eq!(backend.closed_sequence().as_slice(), RED_09_TEARDOWN_ORDER);
    assert_eq!(
        backend.closed_sequence().as_slice(),
        sp16_hal_sys::alsa_teardown_order().as_slice()
    );

    // 3. Partial-open failure mid-sequence ALSO unwinds in strict slave-first order!
    let partial = RecordingCodecBackend::failing_on(STREAM_AK4452_1_CAPTURE);
    let err = CodecGroup::open(Arc::clone(&partial), 64);
    assert_eq!(
        err.err(),
        Some(CodecError::OpenFailed(STREAM_AK4452_1_CAPTURE))
    );
    assert_eq!(
        partial.closed_sequence(),
        vec![
            STREAM_AK4452_1_PLAYBACK,
            STREAM_AK4452_0_CAPTURE,
            STREAM_AK4452_0_PLAYBACK,
            STREAM_AK4458_0_PLAYBACK,
        ]
    );
}
