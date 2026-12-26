#![deny(unsafe_code)]

pub mod codec;
pub mod commands;
pub mod engine;
pub mod fx_pool;
pub mod governor;
pub mod router;
pub mod rt;
pub mod rt_audit;
pub mod rt_ring;
pub mod stream_ring;
pub mod voice;

use sp16_core::{RackId, TrackId};
use sp16_dsp::{
    dsf_condition_return, dsf_condition_send, sanitize_clamp, set_fpscr_fz_dn, DSF_RETURN_GAIN,
};
use sp16_seq::{SequencerGrid, DEFAULT_STEP_DIV_PPQ};

// Re-export M0 contracts for 100% compatibility with `sp16-app` and `sp16-sim`.
pub use sp16_dsp::TailState;
pub use stream_ring::{AudioIoSink, NullAudioSink, StreamRing};

// Re-export M1 lock-free 16x16 RT audio engine contracts.
pub use codec::{
    is_valid_symbolic_alsa_device, AlsaStreamSpec, CodecBackend, CodecError, CodecGroup,
    RecordingCodecBackend, StreamDirection, RED_09_TEARDOWN_ORDER, STREAM_AK4452_0_CAPTURE,
    STREAM_AK4452_0_PLAYBACK, STREAM_AK4452_1_CAPTURE, STREAM_AK4452_1_PLAYBACK,
    STREAM_AK4458_0_PLAYBACK, TRIPLE_SSI_OPEN_ORDER,
};
pub use commands::{RtCommand, RtTelemetry, VuMeter};
pub use engine::{
    send_fx_target, track_fx_target, AudioEngine, AudioEngineError, RackAudioConfig,
    TrackAudioConfig, CMD_RING_CAPACITY, MUTED_RACK_SILENCE_THRESHOLD,
    MUTED_RACK_SILENT_BLOCKS_REQUIRED, TELEMETRY_RING_CAPACITY,
};
pub use fx_pool::{
    ActiveTrackFxPool, BusFxSlot, FxPoolError, PoolIdx, MASTER_FX_SLOTS, RACK_FX_SLOTS,
    SEND_FX_SLOTS, TRACK_FX_POOL_CAPACITY, TRACK_FX_SLOTS,
};
pub use governor::{
    BudgetGovernorState, DspBudgetGovernor, BLOCK_BUDGET_US, DEFAULT_EMA_ALPHA,
    GOVERNOR_GUARD_THRESHOLD, GOVERNOR_NOMINAL_RECOVERY_THRESHOLD, GOVERNOR_WARN_THRESHOLD,
};
pub use router::{
    BlockOutput, OutputRoute, OutputRouter, TDM_CHANNELS, TDM_SLOT_MAIN_L, TDM_SLOT_MAIN_R,
    TDM_SLOT_OUT34_L, TDM_SLOT_OUT34_R, TDM_SLOT_OUT56_L, TDM_SLOT_OUT56_R, TDM_SLOT_OUT78_L,
    TDM_SLOT_OUT78_R,
};
pub use rt::{
    enter_audio_rt_fp_mode, spawn_rt_thread, verify_fpscr_fz_dn, RtThreadConfig, RtThreadError,
    RtThreadRole, RtThreadStartReport, FPSCR_FZ_DN_MASK, MIN_RT_STACK_BYTES,
};
pub use rt_audit::{CountingRtAllocator, RtScopeGuard};
pub use rt_ring::{RtRing, RtRingConsumer, RtRingProducer};
pub use voice::{
    GlobalVoicePool, SampleBank, SampleBuffer, StealTier, VoiceAllocation, VoiceSlot,
    VoiceTriggerParams, DYING_TAIL_COUNT, GLOBAL_VOICE_COUNT, MAX_CHOKE_GROUP, MAX_SAMPLE_SLOTS,
};

/// Deterministic self-check exercising `sp16-dsp` (`sp16-neon` C11) and `sp16-seq`.
pub fn run_dsp_neon_self_check() -> bool {
    let _fpscr = set_fpscr_fz_dn();

    let qnan = f32::from_bits(0x7FC0_0001);
    let snan = f32::from_bits(0x7F80_0001);
    let subnormal = f32::from_bits(0x0000_0001);
    let mut buf = [
        qnan,
        snan,
        f32::INFINITY,
        f32::NEG_INFINITY,
        subnormal,
        -2.5,
        0.5,
        2.5,
    ];
    let scrubbed = sanitize_clamp(&mut buf, 1.0);
    if scrubbed != 4 {
        return false;
    }
    if buf[0].to_bits() != 0
        || buf[1].to_bits() != 0
        || buf[2].to_bits() != 0
        || buf[3].to_bits() != 0
        || buf[4].to_bits() != 0
        || (buf[5] + 1.0).abs() > 1e-6
        || (buf[6] - 0.5).abs() > 1e-6
        || (buf[7] - 1.0).abs() > 1e-6
    {
        return false;
    }

    let src = [1.0f32, -0.5, f32::NAN, 0.25];
    let mut send = [0.0f32; 4];
    let mut ret = [0.0f32; 4];
    dsf_condition_send(&src, &mut send);
    dsf_condition_return(&src, &mut ret);
    if (send[0] - 0.5).abs() > 1e-6 || (ret[0] - DSF_RETURN_GAIN).abs() > 1e-5 {
        return false;
    }

    let mut grid = SequencerGrid::new();
    let r0 = RackId::from_const(0);
    let r1 = RackId::from_const(1);
    let t0 = TrackId::from_const(0);
    grid.track_mut(r0, t0).set_length_steps(16);
    grid.track_mut(r1, t0).set_length_steps(24);
    let ppq = 16 * DEFAULT_STEP_DIV_PPQ;
    grid.step_at(r0, t0, ppq).get() == 0 && grid.step_at(r1, t0, ppq).get() == 16
}

#[cfg(test)]
mod tests {
    use std::f32::consts::TAU;
    use std::sync::Arc;

    use sp16_core::{FxSlotId, FxSlotTarget, SendBusId, StepIdx};
    use sp16_dsp::{
        peak_abs, AhdsrParams, FxParams, PlaybackMode, StockFxKind, SvfMode, BLOCK_FRAMES,
        F32_EXP_MASK, SAMPLE_RATE_F32, SAMPLE_RATE_HZ,
    };

    use super::*;

    #[cfg(feature = "rt-audit")]
    #[global_allocator]
    static TEST_RT_ALLOC: CountingRtAllocator = CountingRtAllocator::new();

    fn is_strictly_clean(x: f32) -> bool {
        let bits = x.to_bits();
        let exp = bits & F32_EXP_MASK;
        if exp == F32_EXP_MASK {
            return false; // NaN or Inf
        }
        if exp == 0 && (bits & 0x007F_FFFF) != 0 {
            return false; // subnormal
        }
        true
    }

    fn assert_output_clean(out: &BlockOutput) {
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
                "dirty out bits: {:#010x}",
                s.to_bits()
            );
        }
    }

    fn make_sine_sample(freq_hz: f32, len: usize, amp: f32) -> Vec<f32> {
        (0..len)
            .map(|i| amp * (TAU * freq_hz * (i as f32) / SAMPLE_RATE_F32).sin())
            .collect()
    }

    #[test]
    fn stream_ring_blocks_overwrite_until_consumer_ack() {
        let ring = StreamRing::new_power_of_two(4);
        assert_eq!(ring.capacity(), 4);
        assert_eq!(ring.push(&[1.0, 2.0, 3.0, 4.0]), 4);
        assert_eq!(ring.free_to_write(), 0);
        assert_eq!(ring.push(&[5.0]), 0);

        let mut out = [0.0f32; 2];
        assert_eq!(ring.read(&mut out), 2);
        assert_eq!(out, [1.0, 2.0]);
        assert_eq!(ring.unacked_reads(), 2);

        // Even after read(), producer MUST NOT overwrite until ack().
        assert_eq!(ring.free_to_write(), 0);
        assert_eq!(ring.push(&[5.0]), 0);

        assert_eq!(ring.ack(2), 2);
        assert_eq!(ring.unacked_reads(), 0);
        assert_eq!(ring.free_to_write(), 2);
        assert_eq!(ring.push(&[5.0, 6.0]), 2);

        let mut out2 = [0.0f32; 4];
        assert_eq!(ring.read(&mut out2), 4);
        assert_eq!(out2, [3.0, 4.0, 5.0, 6.0]);
        assert_eq!(ring.ack(4), 4);
    }

    #[test]
    fn tail_state_and_null_sink_and_neon_check_pass() {
        let state = TailState::TailRemaining(128).advance(64);
        assert_eq!(state, TailState::TailRemaining(64));
        assert!(state.advance(64).is_sleeping());

        let mut sink = NullAudioSink::new(44_100, 2);
        assert_eq!(sink.sample_rate_hz(), 44_100);
        assert_eq!(sink.channels(), 2);
        assert_eq!(sink.write_interleaved_f32(&[0.25, -0.75, 0.5, 0.0]), Ok(2));
        assert_eq!(sink.frames_written(), 2);
        assert!((sink.peak_observed() - 0.75).abs() < 1e-6);

        assert!(run_dsp_neon_self_check());
    }

    #[test]
    fn rt_ring_fifo_wraparound_and_split_handles_are_lock_free() {
        let ring = Arc::new(RtRing::<u32, 4>::new());
        let (mut prod, mut cons) = ring.split();

        assert_eq!(prod.capacity(), 4);
        assert!(cons.is_empty());
        assert_eq!(prod.try_push(10), Ok(()));
        assert_eq!(prod.try_push(20), Ok(()));
        assert_eq!(prod.try_push(30), Ok(()));
        assert_eq!(prod.try_push(40), Ok(()));
        assert!(prod.is_full());
        assert_eq!(prod.try_push(50), Err(50));

        assert_eq!(cons.try_pop(), Some(10));
        assert_eq!(cons.try_pop(), Some(20));
        assert_eq!(prod.try_push(50), Ok(()));
        assert_eq!(prod.try_push(60), Ok(()));

        let mut drained = [0u32; 4];
        let mut idx = 0usize;
        let n = cons.drain_up_to(8, |v| {
            drained[idx] = v;
            idx += 1;
        });
        assert_eq!(n, 4);
        assert_eq!(drained, [30, 40, 50, 60]);
        assert!(cons.is_empty());
    }

    #[test]
    fn voice_pool_enforces_per_rack_choke_isolation_and_4_tier_stealing() {
        let mut pool = GlobalVoicePool::new();
        let r0 = RackId::from_const(0);
        let r1 = RackId::from_const(1);
        let t0 = TrackId::from_const(0);
        let t1 = TrackId::from_const(1);

        let base_params = |rack, track, choke_group, vel| VoiceTriggerParams {
            rack,
            track,
            sample_slot: 0,
            sample_len: 1024,
            playback_mode: PlaybackMode::Loop,
            velocity: vel,
            pitch_semitones: 0.0,
            fine_cents: 0.0,
            choke_group,
            env_params: AhdsrParams::new(0, 0, 0, 1.0, 256),
            filter_mode: SvfMode::LowPass,
            filter_cutoff_hz: 20_000.0,
            filter_resonance: 0.0,
            sample_offset: 0,
        };

        // Trigger Rack 0 Track 0 (Choke 1) and Rack 1 Track 0 (Choke 1).
        let a0 = pool.trigger_voice(base_params(r0, t0, 1, 1.0), |_, _| false);
        let a1 = pool.trigger_voice(base_params(r1, t0, 1, 1.0), |_, _| false);
        assert_eq!(a0.tier, StealTier::Idle);
        assert_eq!(a1.tier, StealTier::Idle);
        assert_eq!(a1.choked_count, 0);

        // Trigger Rack 0 Track 1 (Choke 1): MUST choke Rack 0 Track 0 ONLY, NEVER Rack 1!
        let a2 = pool.trigger_voice(base_params(r0, t1, 1, 1.0), |_, _| false);
        assert_eq!(a2.choked_count, 1);
        assert!(pool
            .voice(a0.voice_index)
            .is_some_and(|v| v.sampler.is_fading_out()));
        assert!(pool
            .voice(a1.voice_index)
            .is_some_and(|v| !v.sampler.is_fading_out()));

        // Fresh pool to verify all 4 stealing tiers deterministically.
        let mut steal_pool = GlobalVoicePool::new();
        for i in 0..GLOBAL_VOICE_COUNT {
            let rack = RackId::clamped((i % 16) as u8);
            let track = TrackId::clamped((i / 16) as u8);
            let vel = if i == 5 { 0.2 } else { 0.9 };
            let res = steal_pool.trigger_voice(base_params(rack, track, 0, vel), |_, _| false);
            assert_eq!(res.tier, StealTier::Idle);
        }
        assert_eq!(steal_pool.active_voice_count(), GLOBAL_VOICE_COUNT);

        // Tier 2: Put voice 10 (amp 0.9) and voice 12 (amp 0.5) into release -> steals voice 12!
        if let Some(v) = steal_pool.voice_mut(10) {
            v.env.release();
        }
        if let Some(v) = steal_pool.voice_mut(12) {
            v.sampler.set_gain(0.5);
            v.env.release();
        }
        let s2 = steal_pool.trigger_voice(base_params(r0, t0, 0, 0.9), |_, _| false);
        assert_eq!(s2.tier, StealTier::ReleasingLowest);
        assert_eq!(s2.voice_index, 12);
        assert!(steal_pool.active_dying_tail_count() >= 1);

        // Clear remaining release voice 10 back to non-releasing by triggering an idle replacement.
        if let Some(v) = steal_pool.voice_mut(10) {
            v.env.trigger(0.9);
        }

        // Tier 3: Mark Rack 3 as muted -> oldest voice on Rack 3 (index 3) MUST be stolen!
        let s3 = steal_pool.trigger_voice(base_params(r0, t0, 0, 0.9), |r, _| r.get() == 3);
        assert_eq!(s3.tier, StealTier::MutedOldest);
        assert_eq!(s3.voice_index, 3);

        // Tier 4: No idle, no releasing, no muted -> lowest envelope voice (index 5, vel 0.2) stolen!
        let s4 = steal_pool.trigger_voice(base_params(r0, t0, 0, 0.9), |_, _| false);
        assert_eq!(s4.tier, StealTier::ActiveLowestOldest);
        assert_eq!(s4.voice_index, 5);
        assert_eq!(steal_pool.steal_count(), 3);
    }

    #[test]
    fn muted_rack_zero_cost_gate_skips_dsp_and_reengages_phase_locked() {
        let mut engine = AudioEngine::new();
        let r0 = RackId::from_const(0);
        let r1 = RackId::from_const(1);
        let t0 = TrackId::from_const(0);

        let pulse = make_sine_sample(440.0, 256, 0.8);
        assert!(engine.load_track_sample_mono(r0, t0, &pulse).is_ok());
        assert!(engine.load_track_sample_mono(r1, t0, &pulse).is_ok());

        // Populate identical 16-step patterns on R0 and R1 (steps 0, 4, 8, 12).
        for r in [r0, r1] {
            for step in [0u8, 4, 8, 12] {
                assert!(engine
                    .push_command(RtCommand::ToggleStep {
                        rack: r,
                        track: t0,
                        step: StepIdx::from_const(step),
                    })
                    .is_ok());
            }
        }
        // Mute racks 2..16 right away so we can clearly count R0 + R1.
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

        // Run 10 blocks so racks 2..16 settle into MutedZeroCost (4 silent blocks).
        for _ in 0..10 {
            let out = engine.process_block();
            assert_output_clean(out);
        }
        assert_eq!(engine.active_racks_mask(), 0b0000_0000_0000_0011);

        // Now mute Rack 1 and advance until it clears its bit (after fade + 4 silent blocks).
        assert!(engine
            .push_command(RtCommand::SetRackMute {
                rack: r1,
                muted: true,
            })
            .is_ok());
        for _ in 0..16 {
            let _ = engine.process_block();
        }
        assert_eq!(engine.active_racks_mask(), 0b0000_0000_0000_0001);

        // Over 100 blocks with ONLY Rack 0 active, racks_processed_blocks MUST increment by EXACTLY 100!
        let before_racks = engine.racks_processed_blocks();
        for _ in 0..100 {
            let out = engine.process_block();
            assert_output_clean(out);
        }
        assert_eq!(engine.racks_processed_blocks() - before_racks, 100);

        // Sequencer phase-lock check: muted Rack 1 has EXACT same cursor & total_ticks as Rack 0!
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

        // Unmute Rack 1: immediately re-engages bit 1 and produces audible signal on-beat!
        assert!(engine
            .push_command(RtCommand::SetRackMute {
                rack: r1,
                muted: false,
            })
            .is_ok());
        let _ = engine.process_block();
        assert_eq!(engine.active_racks_mask(), 0b0000_0000_0000_0011);

        let mut r1_peak_seen = 0.0f32;
        for _ in 0..500 {
            let _ = engine.process_block();
            r1_peak_seen = r1_peak_seen.max(engine.last_telemetry().rack_vu[1].max_peak());
        }
        assert!(r1_peak_seen > 0.05, "unmuted R1 produced no audio");
    }

    #[test]
    fn active_track_fx_pool_isolation_64_cap_and_clickless_441_swap() {
        let mut pool = ActiveTrackFxPool::new();
        let r0 = RackId::from_const(0);
        let t0 = TrackId::from_const(0);

        // Assign 3 independent slots on (R0, T0): Filter, Drive, Delay.
        assert!(pool.assign_slot(r0, t0, 0, StockFxKind::Filter).is_ok());
        assert!(pool.assign_slot(r0, t0, 1, StockFxKind::Drive).is_ok());
        assert!(pool.assign_slot(r0, t0, 2, StockFxKind::Delay).is_ok());
        assert_eq!(pool.active_count(), 3);

        // Mutating/bypassing/removing slot 1 NEVER overwrites sibling slots 0 and 2.
        assert!(pool.set_slot_bypass(r0, t0, 1, true));
        assert_eq!(pool.slot_kind(r0, t0, 0), Some(StockFxKind::Filter));
        assert_eq!(pool.slot_kind(r0, t0, 1), Some(StockFxKind::Drive));
        assert_eq!(pool.slot_bypassed(r0, t0, 1), Some(true));
        assert_eq!(pool.slot_bypassed(r0, t0, 0), Some(false));
        assert!(pool.remove_slot(r0, t0, 1));
        assert_eq!(pool.slot_kind(r0, t0, 1), None);
        assert_eq!(pool.slot_kind(r0, t0, 0), Some(StockFxKind::Filter));
        assert_eq!(pool.slot_kind(r0, t0, 2), Some(StockFxKind::Delay));

        // Re-assign slot 1 as Drive and configure gentle parameters for clickless reorder test.
        assert!(pool.assign_slot(r0, t0, 1, StockFxKind::Drive).is_ok());
        assert!(pool.set_slot_params(r0, t0, 0, FxParams([0.55, 0.1, 0.0, 0.0, 0.0, 1.0])));
        assert!(pool.set_slot_params(r0, t0, 1, FxParams([0.35, 0.6, 0.0, 0.5, 0.0, 1.0])));

        // Prime steady sine through FX chain before swap.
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
            pool.process_track_block(r0, t0, &mut l, &mut r);
            prev_l = l[BLOCK_FRAMES - 1];
        }

        // Trigger 441-sample clickless swap between FX1 (Filter) and FX2 (Drive).
        assert!(pool.swap_track_fx_slots(r0, t0, 0, 1).is_ok());
        assert!(pool.is_track_reordering(r0, t0));
        assert_eq!(pool.slot_kind(r0, t0, 0), Some(StockFxKind::Drive));
        assert_eq!(pool.slot_kind(r0, t0, 1), Some(StockFxKind::Filter));

        // Process 7 blocks (7 * 64 = 448 >= 441 samples) and check bounded sample-to-sample delta!
        let mut max_delta = 0.0f32;
        for _ in 0..7 {
            let mut l = [0.0f32; BLOCK_FRAMES];
            let mut r = [0.0f32; BLOCK_FRAMES];
            for i in 0..BLOCK_FRAMES {
                let s = 0.35 * (TAU * 220.0 * (phase as f32) / SAMPLE_RATE_F32).sin();
                l[i] = s;
                r[i] = s;
                phase += 1;
            }
            pool.process_track_block(r0, t0, &mut l, &mut r);
            for &sample in &l {
                assert!(is_strictly_clean(sample));
                let delta = (sample - prev_l).abs();
                if delta > max_delta {
                    max_delta = delta;
                }
                prev_l = sample;
            }
        }
        assert!(!pool.is_track_reordering(r0, t0));
        assert!(
            max_delta < 0.15,
            "click detected during 441-sample FX swap: max_delta={max_delta}"
        );

        // Verify fixed 64-slot pool cap refuses the 65th slot without overwriting existing slots.
        let mut cap_pool = ActiveTrackFxPool::new();
        for idx in 0..TRACK_FX_POOL_CAPACITY {
            let rack = RackId::clamped((idx / 16) as u8);
            let track = TrackId::clamped((idx % 16) as u8);
            assert!(cap_pool
                .assign_slot(rack, track, 0, StockFxKind::Filter)
                .is_ok());
        }
        assert_eq!(cap_pool.active_count(), TRACK_FX_POOL_CAPACITY);
        assert_eq!(
            cap_pool.assign_slot(
                RackId::from_const(15),
                TrackId::from_const(15),
                2,
                StockFxKind::Reverb
            ),
            Err(FxPoolError::PoolExhausted)
        );
    }

    #[test]
    fn output_router_tdm_buses_sends_and_selector_fade_work_cleanly() {
        let mut engine = AudioEngine::new();
        let r0 = RackId::from_const(0);
        let t0 = TrackId::from_const(0);
        let t1 = TrackId::from_const(1);

        let dc = vec![0.5f32; 512];
        assert!(engine.load_track_sample_mono(r0, t0, &dc).is_ok());
        assert!(engine.load_track_sample_mono(r0, t1, &dc).is_ok());

        // Assign Rack FX, Send A FX, Send B FX, and Master FX.
        assert!(engine
            .assign_fx(
                FxSlotTarget::RackBus {
                    rack: r0,
                    slot: FxSlotId::from_const(0),
                },
                StockFxKind::StereoWidth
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
                StockFxKind::Filter
            )
            .is_ok());
        assert_eq!(engine.active_fx_count(), 4);

        // Route T0 to Out34 and T1 to Cue.
        engine.apply_command(RtCommand::SetTrackOutputRoute {
            rack: r0,
            track: t0,
            route: OutputRoute::Out34,
        });
        engine.apply_command(RtCommand::SetTrackOutputRoute {
            rack: r0,
            track: t1,
            route: OutputRoute::Cue,
        });
        assert!(engine.router.is_fading(r0, t0));

        // Trigger both tracks and run 2 blocks (block 1 finishes 64-sample SelectorFade, block 2 settled).
        engine.apply_command(RtCommand::TriggerTrack {
            rack: r0,
            track: t0,
            velocity: 127,
            pitch_semitones: 0,
            sample_offset: 0,
        });
        engine.apply_command(RtCommand::TriggerTrack {
            rack: r0,
            track: t1,
            velocity: 127,
            pitch_semitones: 0,
            sample_offset: 0,
        });

        let out1 = engine.process_block().clone();
        assert_output_clean(&out1);
        assert!(!engine.router.is_fading(r0, t0));
        // During SelectorFade from Main -> Out34, both Main (TDM 12/14) and Out34 (TDM 8/10) received crossfaded energy.
        assert!(peak_abs(&out1.tdm[TDM_SLOT_OUT34_L]) > 0.1);
        assert!(peak_abs(&out1.cue_l) > 0.1);

        let out2 = engine.process_block().clone();
        assert_output_clean(&out2);
        assert!(peak_abs(&out2.tdm[TDM_SLOT_OUT34_L]) > 0.2);
        assert!(peak_abs(&out2.tdm[TDM_SLOT_OUT34_R]) > 0.2);
        assert!(peak_abs(&out2.cue_l) > 0.2);
        assert!(peak_abs(&out2.cue_r) > 0.2);

        // Sink integration path works cleanly.
        let mut sink = NullAudioSink::new(SAMPLE_RATE_HZ, 2);
        assert_eq!(engine.process_block_into_sink(&mut sink), Ok(BLOCK_FRAMES));
        assert_eq!(sink.frames_written(), BLOCK_FRAMES as u64);
    }

    #[test]
    fn dsp_budget_governor_hysteresis_and_guard_shedding() {
        let mut gov = DspBudgetGovernor::with_alpha(1.0);
        assert_eq!(gov.state(), BudgetGovernorState::Nominal);

        // < 80% -> Nominal
        assert_eq!(gov.observe_load_ratio(0.79), BudgetGovernorState::Nominal);
        // >= 80% -> Warn
        assert_eq!(gov.observe_load_ratio(0.81), BudgetGovernorState::Warn);
        // Hysteresis: 77% stays Warn (must drop strictly < 75% to return to Nominal)
        assert_eq!(gov.observe_load_ratio(0.77), BudgetGovernorState::Warn);
        assert_eq!(gov.observe_load_ratio(0.74), BudgetGovernorState::Nominal);
        // >= 85% -> Guard
        assert_eq!(gov.observe_load_ratio(0.86), BudgetGovernorState::Guard);
        assert!(!gov.allows_new_heavy_fx());
        assert!(gov.should_shed());
        // Dropping to 78% transitions Guard -> Warn, still NOT Nominal until < 75%
        assert_eq!(gov.observe_load_ratio(0.78), BudgetGovernorState::Warn);
        assert_eq!(gov.observe_load_ratio(0.72), BudgetGovernorState::Nominal);

        // End-to-end engine shedding in Guard state without XRUN crash.
        let mut engine = AudioEngine::new();
        engine.governor = DspBudgetGovernor::with_alpha(1.0);
        let r0 = RackId::from_const(0);
        let t0 = TrackId::from_const(0);
        let tone = make_sine_sample(440.0, 2048, 0.8);
        assert!(engine.load_track_sample_mono(r0, t0, &tone).is_ok());
        engine.apply_command(RtCommand::TriggerTrack {
            rack: r0,
            track: t0,
            velocity: 127,
            pitch_semitones: 0,
            sample_offset: 0,
        });

        // Simulate 90% block load (~1306 us < 1451.25 us deadline => Guard, 0 XRUNs).
        let _ = engine.process_block_with_elapsed_us(BLOCK_BUDGET_US * 0.90);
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
    }

    #[test]
    fn spawn_rt_thread_and_codec_group_enforce_err12_and_red09() {
        // 1. spawn_rt_thread enforces >= 1 MiB stack and runs FPSCR + mlock_current_only cleanly.
        let cfg = RtThreadConfig {
            name: "test-audio-rt",
            core_index: Some(0),
            fifo_priority: Some(95),
            stack_size_bytes: 16 * 1024, // intentionally tiny: MUST be clamped up to 1 MiB!
            lock_memory: true,
        };
        assert_eq!(cfg.effective_stack_size(), MIN_RT_STACK_BYTES);
        let handle = spawn_rt_thread(cfg, |report| report);
        assert!(handle.is_ok());
        if let Ok(h) = handle {
            let joined = h.join();
            assert!(joined.is_ok());
            if let Ok(report) = joined {
                assert_eq!(report.stack_size_bytes, MIN_RT_STACK_BYTES);
                assert!(report.fpscr_fz_dn_verified);
                assert!(report.mlock_result.is_some());
                assert!(report.affinity_result.is_some());
            }
        }

        // 2. CodecGroup enforces RED-09 slave-first Drop order.
        let backend = RecordingCodecBackend::new();
        {
            let group = CodecGroup::open(Arc::clone(&backend), 64);
            assert!(group.is_ok());
            assert_eq!(backend.opened_sequence(), TRIPLE_SSI_OPEN_ORDER);
        }
        assert_eq!(backend.closed_sequence(), RED_09_TEARDOWN_ORDER);
        assert_eq!(
            backend.closed_sequence().as_slice(),
            sp16_hal_sys::alsa_teardown_order().as_slice()
        );

        // 3. Partial-open failure ALSO unwinds already-opened streams in slave-first order!
        let fail_backend = RecordingCodecBackend::failing_on(STREAM_AK4452_1_CAPTURE);
        let err = CodecGroup::open(Arc::clone(&fail_backend), 64);
        assert_eq!(
            err.err(),
            Some(CodecError::OpenFailed(STREAM_AK4452_1_CAPTURE))
        );
        assert_eq!(
            fail_backend.closed_sequence(),
            vec![
                STREAM_AK4452_1_PLAYBACK,
                STREAM_AK4452_0_CAPTURE,
                STREAM_AK4452_0_PLAYBACK,
                STREAM_AK4458_0_PLAYBACK,
            ]
        );
    }

    #[test]
    fn rt_audit_tripwire_and_zero_alloc_process_block() {
        // Verify manual scope & tripwire counters first.
        rt_audit::reset_rt_alloc_count();
        assert!(!rt_audit::is_in_rt_scope());
        rt_audit::record_alloc();
        assert_eq!(rt_audit::rt_alloc_count(), 0);

        rt_audit::enter_rt_scope();
        assert!(rt_audit::is_in_rt_scope());
        rt_audit::record_alloc();
        assert_eq!(rt_audit::rt_alloc_count(), 1);
        rt_audit::exit_rt_scope();
        assert!(!rt_audit::is_in_rt_scope());

        // Set up a busy 16x16 audio engine off-RT (with samples, voices, FX, swaps, router, sequencer).
        let mut engine = AudioEngine::new();
        let r0 = RackId::from_const(0);
        let r1 = RackId::from_const(1);
        let t0 = TrackId::from_const(0);
        let t1 = TrackId::from_const(1);
        let tone = make_sine_sample(330.0, 2048, 0.7);
        assert!(engine.load_track_sample_mono(r0, t0, &tone).is_ok());
        assert!(engine.load_track_sample_mono(r1, t1, &tone).is_ok());
        assert!(engine
            .assign_fx(
                FxSlotTarget::Track {
                    rack: r0,
                    track: t0,
                    slot: FxSlotId::from_const(0),
                },
                StockFxKind::Filter
            )
            .is_ok());
        assert!(engine
            .assign_fx(
                FxSlotTarget::Track {
                    rack: r0,
                    track: t0,
                    slot: FxSlotId::from_const(1),
                },
                StockFxKind::Delay
            )
            .is_ok());
        assert!(engine
            .assign_fx(
                FxSlotTarget::Master {
                    slot: FxSlotId::from_const(0),
                },
                StockFxKind::Drive
            )
            .is_ok());
        engine
            .seq
            .track_mut(r0, t0)
            .toggle_step(StepIdx::from_const(0));
        engine
            .seq
            .track_mut(r1, t1)
            .toggle_step(StepIdx::from_const(0));
        engine.seq.play();

        // Reset counter right before executing 256 consecutive RT blocks (with live commands & FX swap).
        rt_audit::reset_rt_alloc_count();
        rt_audit::enter_rt_scope();
        for blk in 0..256u32 {
            if blk == 10 {
                let _ = engine.push_command(RtCommand::SwapTrackFxSlots {
                    rack: r0,
                    track: t0,
                    slot_a: 0,
                    slot_b: 1,
                });
            }
            if blk == 20 {
                let _ = engine.push_command(RtCommand::SetTrackOutputRoute {
                    rack: r1,
                    track: t1,
                    route: OutputRoute::Out34,
                });
            }
            let _ = engine.process_block_with_elapsed_us(250.0);
            let _ = engine.pop_telemetry();
        }
        rt_audit::exit_rt_scope();

        assert_eq!(
            rt_audit::rt_alloc_count(),
            0,
            "RT process_block performed heap allocations!"
        );

        // Negative tripwire check: under --features rt-audit, a real heap allocation inside
        // RT scope MUST be detected by CountingRtAllocator (proves tripwire is live, not a stub).
        #[cfg(feature = "rt-audit")]
        {
            rt_audit::reset_rt_alloc_count();
            rt_audit::enter_rt_scope();
            let boxed = std::hint::black_box(Box::new([0xA5u8; 64]));
            drop(boxed);
            rt_audit::exit_rt_scope();
            assert!(
                rt_audit::rt_alloc_count() >= 2,
                "CountingRtAllocator failed to catch Box alloc+dealloc inside RT scope"
            );
            rt_audit::reset_rt_alloc_count();
        }
    }
}
