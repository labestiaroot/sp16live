#![deny(unsafe_code)]

pub mod clap;
pub mod codec;
pub mod commands;
pub mod engine;
pub mod fork_join;
pub mod fx_pool;
pub mod governor;
pub mod prophet6;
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
    ActiveTrackFxPool, BusFxSlot, FxPoolError, FxSlotKind, FxSlotProcessor, PoolIdx,
    MASTER_FX_SLOTS, RACK_FX_SLOTS, SEND_FX_SLOTS, TRACK_FX_POOL_CAPACITY, TRACK_FX_SLOTS,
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

// Re-export M2 ForkJoin, CLAP sandbox/host, and Prophet-6 AFS contracts.
pub use clap::{
    build_test_clap_elf, validate_armhf_clap_elf, ClapBlockOutcome, ClapFaultMode,
    ClapFaultyPlugin, ClapGainFx, ClapPluginKind, ClapPreflightError, ClapProcessor,
    ClapQuarantineEntry, ClapQuarantineLedger, ClapQuarantineReason, ClapSlotRuntime, ClapSynthOsc,
    ElfPreflightInfo, KeepDenormalMode, CLAP_BLOCK_OVERRUN_US, CLAP_CONSECUTIVE_OVERRUN_LIMIT,
    CLAP_MAX_BINARY_BYTES, CLAP_NAN_INF_EVENT_LIMIT, CLAP_SINGLE_BLOCK_TIMEOUT_US,
    EF_ARM_ABI_FLOAT_HARD, EF_ARM_ABI_FLOAT_SOFT, EF_ARM_EABI_VER5, ELF_CLASS_32, ELF_DATA_LSB,
    EM_ARM, ET_DYN,
};
pub use fork_join::{
    FnForkJoinTask, ForkJoinDispatchReport, ForkJoinPool, ForkJoinStats, ForkJoinTask,
    FORK_FALLBACK_TIMEOUT_US, FORK_THRESHOLD,
};
pub use prophet6::{
    Prophet6Arbiter, Prophet6Owner, Prophet6PingReport, PIN133_LOCKED_ZERO, PROPHET6_MAX_ACTIVE,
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

    #[test]
    fn m2_fork_join_threshold_lazy_wake_and_100us_fallback_zero_double_process() {
        use std::sync::atomic::{AtomicU32, Ordering};
        use std::time::Duration;

        struct RackCounterTask {
            hits: [AtomicU32; 16],
        }
        impl RackCounterTask {
            fn new() -> Self {
                Self {
                    hits: core::array::from_fn(|_| AtomicU32::new(0)),
                }
            }
            fn reset(&self) {
                for h in &self.hits {
                    h.store(0, Ordering::Release);
                }
            }
            fn hit(&self, r: usize) -> u32 {
                self.hits[r].load(Ordering::Acquire)
            }
        }
        impl ForkJoinTask for RackCounterTask {
            fn execute_rack(&self, rack_index: u8, _on_worker: bool) {
                if (rack_index as usize) < 16 {
                    self.hits[rack_index as usize].fetch_add(1, Ordering::AcqRel);
                }
            }
        }

        let task = Arc::new(RackCounterTask::new());
        let pool = ForkJoinPool::new(Arc::clone(&task));
        assert!(pool.has_worker());
        assert!(pool.worker_fpscr_verified());
        assert!(pool.worker_stack_bytes() >= MIN_RT_STACK_BYTES);
        assert_eq!(FORK_THRESHOLD, 4);
        assert_eq!(FORK_FALLBACK_TIMEOUT_US, 100);

        // 1. Active racks < 4 (3 racks: 0, 1, 2): strictly inline on Core 3, worker_wakes == 0!
        let r3 = pool.dispatch_mask(0b0000_0000_0000_0111);
        assert_eq!(r3.active_racks, 3);
        assert!(!r3.woke_worker);
        assert!(!r3.fallback_triggered);
        assert_eq!(pool.worker_wakes(), 0);
        assert_eq!(pool.fallback_count(), 0);
        for r in 0..3 {
            assert_eq!(task.hit(r), 1);
        }
        for r in 3..16 {
            assert_eq!(task.hit(r), 0);
        }

        // 2. Active racks >= 4 (8 racks: 0..8): wakes Core 1 worker, every rack hit ONCE!
        task.reset();
        let r8 = pool.dispatch_mask(0x00FF);
        assert_eq!(r8.active_racks, 8);
        assert!(r8.woke_worker);
        assert_eq!(pool.worker_wakes(), 1);
        for r in 0..8 {
            assert_eq!(task.hit(r), 1, "rack {r} must be processed exactly once");
        }
        for r in 8..16 {
            assert_eq!(task.hit(r), 0);
        }

        // Wait until worker returns idle before injecting stall.
        while pool.is_worker_busy() {
            std::thread::sleep(Duration::from_micros(50));
        }

        // 3. Chaos Domain 5: inject deterministic 2,500 us stall (> 100 us bound) -> Core 3 takes over
        //    inline fallback cleanly, fallback_count increments, ZERO double-processing!
        task.reset();
        let fb_before = pool.fallback_count();
        pool.inject_worker_stall_us(2_500);
        let r_stall = pool.dispatch_mask(0x00FF);
        assert!(r_stall.fallback_triggered);
        assert!(pool.fallback_count() > fb_before);
        for r in 0..8 {
            assert_eq!(
                task.hit(r),
                1,
                "rack {r} hit count after fallback before worker wakeup"
            );
        }

        // Wait until stalled worker wakes up and finishes checking item states: STILL hit == 1!
        while pool.is_worker_busy() {
            std::thread::sleep(Duration::from_micros(100));
        }
        for r in 0..8 {
            assert_eq!(
                task.hit(r),
                1,
                "rack {r} MUST NOT be double-processed when stalled worker finishes"
            );
        }
        pool.inject_worker_stall_us(0);
    }

    #[test]
    fn m2_clap_elf32_armhf_preflight_quarantine_and_slot_runtime() {
        use sp16_core::budget::CLAP_POOL_MAX_BYTES;
        use sp16_core::{BudgetError, BudgetPool, MemoryBudget, MIB};

        // 1. Valid ELF32 armhf hard-float ET_DYN exporting `clap_entry`.
        let valid_elf = build_test_clap_elf(
            ELF_CLASS_32,
            ET_DYN,
            EM_ARM,
            EF_ARM_EABI_VER5 | EF_ARM_ABI_FLOAT_HARD,
            &["clap_entry"],
        );
        let info = validate_armhf_clap_elf(&valid_elf);
        assert!(info.is_ok(), "valid armhf ELF rejected: {info:?}");
        if let Ok(parsed) = info {
            assert_eq!(parsed.e_type, ET_DYN);
            assert_eq!(parsed.e_machine, EM_ARM);
            assert!(parsed.has_hard_float_abi);
            assert!(parsed.has_clap_entry);
            assert_eq!(parsed.dynsym_count, 2);
        }

        // 2. Reject x86_64 (ELFCLASS64 and EM_X86_64).
        let x64_elf = build_test_clap_elf(
            2, // ELFCLASS64
            ET_DYN,
            62, // EM_X86_64
            0,
            &["clap_entry"],
        );
        assert_eq!(
            validate_armhf_clap_elf(&x64_elf),
            Err(ClapPreflightError::UnsupportedClass(2))
        );

        let x86_32_elf = build_test_clap_elf(
            ELF_CLASS_32,
            ET_DYN,
            3, // EM_386
            EF_ARM_ABI_FLOAT_HARD,
            &["clap_entry"],
        );
        assert_eq!(
            validate_armhf_clap_elf(&x86_32_elf),
            Err(ClapPreflightError::UnsupportedMachine(3))
        );

        // 3. Reject soft-float ARM EABI5 (missing EF_ARM_ABI_FLOAT_HARD).
        let softfp_elf = build_test_clap_elf(
            ELF_CLASS_32,
            ET_DYN,
            EM_ARM,
            EF_ARM_EABI_VER5 | EF_ARM_ABI_FLOAT_SOFT,
            &["clap_entry"],
        );
        assert_eq!(
            validate_armhf_clap_elf(&softfp_elf),
            Err(ClapPreflightError::MissingHardFloatAbi(
                EF_ARM_EABI_VER5 | EF_ARM_ABI_FLOAT_SOFT
            ))
        );

        // 4. Reject missing `clap_entry`, forbidden `malloc` interposition, and truncated ELFs.
        let no_entry = build_test_clap_elf(
            ELF_CLASS_32,
            ET_DYN,
            EM_ARM,
            EF_ARM_EABI_VER5 | EF_ARM_ABI_FLOAT_HARD,
            &["some_other_symbol"],
        );
        assert_eq!(
            validate_armhf_clap_elf(&no_entry),
            Err(ClapPreflightError::MissingClapEntry)
        );

        let hijack = build_test_clap_elf(
            ELF_CLASS_32,
            ET_DYN,
            EM_ARM,
            EF_ARM_EABI_VER5 | EF_ARM_ABI_FLOAT_HARD,
            &["clap_entry", "malloc"],
        );
        assert_eq!(
            validate_armhf_clap_elf(&hijack),
            Err(ClapPreflightError::ForbiddenExportSymbol)
        );

        assert_eq!(
            validate_armhf_clap_elf(&valid_elf[..20]),
            Err(ClapPreflightError::TruncatedHeader)
        );
        assert_eq!(
            validate_armhf_clap_elf(&valid_elf[..valid_elf.len() - 10]),
            Err(ClapPreflightError::MalformedSectionTable)
        );

        // 5. Instrument (`ClapSynthOsc`) + Effect (`ClapGainFx`) + Opaque State + Missing Placeholder.
        let mut synth_slot = ClapSlotRuntime::new(Box::new(ClapSynthOsc::default()));
        synth_slot.note_on(69, 0.9); // A4 = 440 Hz
        synth_slot.set_remote_controls([0.5, 0.25, 0.0, 0.5, 0.5, 1.0]);
        let mut sl = [0.0f32; BLOCK_FRAMES];
        let mut sr = [0.0f32; BLOCK_FRAMES];
        rt_audit::reset_rt_alloc_count();
        rt_audit::enter_rt_scope();
        let synth_res = synth_slot.process_block_with_elapsed_us(&mut sl, &mut sr, 80);
        rt_audit::exit_rt_scope();
        assert_eq!(
            rt_audit::rt_alloc_count(),
            0,
            "ClapSlotRuntime::process_block allocated on RT thread!"
        );
        assert!(synth_res.processed && !synth_res.dry_passthrough);
        assert!(peak_abs(&sl) > 0.01 && peak_abs(&sr) > 0.01);
        assert!(synth_slot.fpscr_restores() >= 1);

        let saved = synth_slot.snapshot_state().to_vec();
        assert!(saved.starts_with(b"CSYN"));
        let mut placeholder = ClapSlotRuntime::missing_placeholder(
            synth_slot.plugin_id(),
            ClapPluginKind::Instrument,
            synth_slot.remote_controls,
            saved.clone(),
        );
        assert!(placeholder.is_missing());
        assert_eq!(placeholder.state_bytes(), saved.as_slice());
        let mut dry_l = [0.42f32; BLOCK_FRAMES];
        let mut dry_r = [-0.25f32; BLOCK_FRAMES];
        let p_out = placeholder.process_block_with_elapsed_us(&mut dry_l, &mut dry_r, 10);
        assert!(p_out.dry_passthrough);
        assert!((dry_l[0] - 0.42).abs() < 1e-6);

        let mut gain_slot = ClapSlotRuntime::new(Box::new(ClapGainFx::default()));
        gain_slot.set_remote_control(0, 1.0); // K1 = 2.0x gain
        let mut gl = [0.25f32; BLOCK_FRAMES];
        let mut gr = [0.25f32; BLOCK_FRAMES];
        let _ = gain_slot.process_block_with_elapsed_us(&mut gl, &mut gr, 50);
        assert!(
            (gl[0] - 0.5).abs() < 1e-4,
            "expected gain_slot 2x output 0.5, got {}",
            gl[0]
        );

        // 6. Auto-bypass & Quarantine Policies:
        //    (a) 3 consecutive block overruns -> quarantine + dry passthrough!
        let mut overrun_slot = ClapSlotRuntime::new(Box::new(ClapFaultyPlugin::new(
            "org.test.overrun3",
            ClapFaultMode::BlockOverrunUs(2_000),
        )));
        for blk in 0..3u32 {
            let mut l = [0.6f32; BLOCK_FRAMES];
            let mut r = [0.6f32; BLOCK_FRAMES];
            let res = overrun_slot.process_block(&mut l, &mut r);
            if blk < 2 {
                assert!(!overrun_slot.is_quarantined());
                assert!((l[0] - 0.3).abs() < 1e-5);
            } else {
                assert!(res.newly_quarantined);
                assert!(overrun_slot.is_auto_bypassed());
                assert!(overrun_slot.is_quarantined());
                assert_eq!(
                    overrun_slot.quarantine_reason(),
                    Some(ClapQuarantineReason::ConsecutiveOverruns { count: 3 })
                );
                assert!((l[0] - 0.6).abs() < 1e-5, "must fall back cleanly to dry!");
            }
        }

        //    (b) >= 10,000 us single block call -> immediate quarantine + dry passthrough!
        let mut timeout_slot = ClapSlotRuntime::new(Box::new(ClapFaultyPlugin::new(
            "org.test.timeout10ms",
            ClapFaultMode::BlockOverrunUs(CLAP_SINGLE_BLOCK_TIMEOUT_US),
        )));
        let mut tl = [0.75f32; BLOCK_FRAMES];
        let mut tr = [0.75f32; BLOCK_FRAMES];
        let t_res = timeout_slot.process_block(&mut tl, &mut tr);
        assert!(t_res.newly_quarantined);
        assert!(timeout_slot.is_quarantined());
        assert_eq!(
            timeout_slot.quarantine_reason(),
            Some(ClapQuarantineReason::SingleBlockTimeout {
                elapsed_us: CLAP_SINGLE_BLOCK_TIMEOUT_US
            })
        );
        assert!((tl[0] - 0.75).abs() < 1e-5);

        //    (c) 5 NaN/Inf events -> auto-bypass + quarantine + clean scrubbed output every block!
        let mut nan_slot = ClapSlotRuntime::new(Box::new(ClapFaultyPlugin::new(
            "org.test.nan5",
            ClapFaultMode::EmitNanEveryBlock,
        )));
        for blk in 0..5u32 {
            let mut nl = [0.5f32; BLOCK_FRAMES];
            let mut nr = [0.5f32; BLOCK_FRAMES];
            let n_res = nan_slot.process_block_with_elapsed_us(&mut nl, &mut nr, 50);
            for &s in nl.iter().chain(nr.iter()) {
                assert!(is_strictly_clean(s), "NaN escaped ClapSlotRuntime!");
            }
            if blk < 4 {
                assert!(!nan_slot.is_quarantined());
            } else {
                assert!(n_res.newly_quarantined);
                assert!(nan_slot.is_quarantined());
                assert_eq!(
                    nan_slot.quarantine_reason(),
                    Some(ClapQuarantineReason::NanInfLimit { events: 5 })
                );
                assert!((nl[0] - 0.5).abs() < 1e-5);
            }
        }

        // 7. ClapQuarantineLedger charges MemoryBudget permanently via ManuallyDrop & enforces 128 MiB cap.
        let budget = MemoryBudget::new();
        let mut ledger = ClapQuarantineLedger::new();
        assert!(nan_slot
            .transfer_to_quarantine(&mut ledger, &budget, 16 * MIB)
            .is_ok());
        assert!(ledger.is_quarantined("org.test.nan5"));
        assert_eq!(ledger.immortal_handle_count(), 1);
        assert_eq!(budget.used(BudgetPool::Clap), 16 * MIB);

        // Exceeding 128 MiB CLAP ceiling is refused cleanly without corrupting budget.
        let over = ledger.quarantine_plugin(
            &budget,
            "org.test.huge",
            ClapQuarantineReason::ProbeCrash,
            CLAP_POOL_MAX_BYTES,
        );
        assert_eq!(
            over,
            Err(BudgetError::PoolCeilingExceeded {
                pool: BudgetPool::Clap,
                requested: CLAP_POOL_MAX_BYTES,
                available: CLAP_POOL_MAX_BYTES - 16 * MIB,
            })
        );
        assert_eq!(budget.used(BudgetPool::Clap), 16 * MIB);
    }

    #[test]
    fn m2_studio_fx_eq_spectrum_sidechain_modmatrix_prophet6_and_global_panic() {
        use sp16_dsp::{
            ModDest, ModSource, ModSourcesInput, SidechainCycleError, SidechainNode, StudioFxKind,
            P6_HANDOFF_SAMPLES, P6_LAG_SAMPLES, P6_RETURN_GAIN, P6_SEND_GAIN,
        };

        let mut engine = AudioEngine::new();
        let r0 = RackId::from_const(0);
        let r1 = RackId::from_const(1);
        let t0 = TrackId::from_const(0);
        let t1 = TrackId::from_const(1);

        // 1. Studio FX (`StudioEq` + `StudioComp`) on Track slots & 32-bin FFT spectrum telemetry.
        let sine = make_sine_sample(1_378.125, 2048, 0.7); // bin 2 @ 44.1kHz / 64
        assert!(engine.load_track_sample_mono(r0, t0, &sine).is_ok());
        assert!(engine.load_track_sample_mono(r0, t1, &sine).is_ok());

        let eq_target = FxSlotTarget::Track {
            rack: r0,
            track: t0,
            slot: FxSlotId::from_const(0),
        };
        let comp_target = FxSlotTarget::Track {
            rack: r0,
            track: t1,
            slot: FxSlotId::from_const(0),
        };
        assert!(engine.assign_studio_fx(eq_target, StudioFxKind::Eq).is_ok());
        assert!(engine
            .assign_studio_fx(comp_target, StudioFxKind::Compressor)
            .is_ok());
        assert_eq!(engine.bus_studio_fx_kind(eq_target), Some(StudioFxKind::Eq));
        assert_eq!(
            engine.bus_studio_fx_kind(comp_target),
            Some(StudioFxKind::Compressor)
        );

        // 2. SidechainGraph cycle rejection (`INV-V3-15`): R0.T0 -> R0.T1 OK; R0.T1 -> R0.T0 REJECTED!
        let n0 = SidechainNode::Track {
            rack: r0,
            track: t0,
        };
        let n1 = SidechainNode::Track {
            rack: r0,
            track: t1,
        };
        assert!(engine.connect_sidechain(n0, n1).is_ok());
        assert_eq!(
            engine.connect_sidechain(n1, n0),
            Err(AudioEngineError::SidechainCycle(
                SidechainCycleError::CycleDetected { src: n1, dst: n0 }
            ))
        );
        assert_eq!(
            engine.connect_sidechain(n0, n0),
            Err(AudioEngineError::SidechainCycle(
                SidechainCycleError::SelfLoop(n0)
            ))
        );
        assert!(engine.sidechain_graph().is_acyclic());

        // 3. Sparse 2D ModMatrix evaluation: ONLY tracks with `active_mask != 0` increment `mod_eval_count`.
        assert!(engine.set_mod_slot(r0, t0, 0, ModSource::Lfo1, ModDest::Level, -0.5, true));
        engine.set_track_mod_sources(
            r0,
            t0,
            ModSourcesInput {
                lfo1: 0.8,
                ..ModSourcesInput::ZERO
            },
        );

        // 4. Prophet-6 Arbiter: `maxActive = 1`, `pin133_locked_zero = true`, `256`-sample handoff,
        //    `36`-sample lag, signed ping calibration (`RED-01`).
        const {
            assert!(PIN133_LOCKED_ZERO);
        }
        assert!(engine.prophet6.pin133_locked_zero());
        assert_eq!(PROPHET6_MAX_ACTIVE, 1);
        assert_eq!(engine.prophet6.active_count(), 0);
        assert_eq!(engine.prophet6.lag_samples(), P6_LAG_SAMPLES);
        assert!((engine.prophet6.send_gain() - P6_SEND_GAIN).abs() < 1e-6);
        assert!((engine.prophet6.return_gain_inverted() - (-P6_RETURN_GAIN)).abs() < 1e-5);

        engine.claim_prophet6(Prophet6Owner::Master);
        assert_eq!(engine.prophet6.owner(), Prophet6Owner::Master);
        assert_eq!(engine.prophet6.active_count(), 1);
        assert!(engine.prophet6.is_handoff_active());
        assert_eq!(
            engine.prophet6.handoff_remaining_samples(),
            P6_HANDOFF_SAMPLES
        );

        // Switching ownership from Master -> R0.T0 keeps `active_count == 1` and re-arms 256-smp fade.
        engine.claim_prophet6(Prophet6Owner::Track(r0, t0));
        assert_eq!(engine.prophet6.owner(), Prophet6Owner::Track(r0, t0));
        assert_eq!(engine.prophet6.previous_owner(), Prophet6Owner::Master);
        assert_eq!(engine.prophet6.active_count(), 1);
        assert_eq!(
            engine.prophet6.handoff_remaining_samples(),
            P6_HANDOFF_SAMPLES
        );

        // Signed ping calibration test: inverted return delayed by 36 samples yields corr ~= -1.0.
        let mut ping_send = [0.0f32; 128];
        let mut ping_ret = [0.0f32; 128];
        for (i, sample) in ping_send.iter_mut().enumerate().take(32) {
            *sample = (TAU * 4.0 * (i as f32) / 32.0).sin();
        }
        for i in 0..32 {
            ping_ret[i + P6_LAG_SAMPLES] = -0.95 * ping_send[i];
        }
        let ping_rep = engine.calibrate_prophet6_ping(&ping_send, &ping_ret, 64);
        assert_eq!(ping_rep.measured_lag_samples, P6_LAG_SAMPLES);
        assert!(ping_rep.signed_correlation < -0.95);
        assert!(ping_rep.inverted_return_valid);

        // Trigger both tracks and run 6 blocks (completing 256-sample Prophet-6 handoff & populating FFT).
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

        let eval_before = engine.mod_eval_count();
        for _ in 0..6 {
            let out = engine.process_block_with_elapsed_us(300.0);
            assert_output_clean(out);
        }
        // Only 1 track has active_mask != 0 -> exactly 1 eval per block (6 total)!
        assert_eq!(engine.mod_eval_count() - eval_before, 6);
        assert!((engine.last_mod_eval(r0, t0).level - (-0.4)).abs() < 1e-5);
        assert!(!engine.prophet6.is_handoff_active());

        // StudioEqFx 32-bin FFT spectrum populated in both getter and RtTelemetry!
        let spec_peak = engine
            .last_eq_spectrum()
            .iter()
            .copied()
            .fold(0.0f32, f32::max);
        assert!(
            spec_peak > 0.1,
            "expected non-zero StudioEq FFT spectrum, got spec_peak={spec_peak} track0_vu={:?} voices={}",
            engine.last_telemetry().active_rack_track_vu[0],
            engine.voices.active_voice_count()
        );
        assert_eq!(
            engine.last_telemetry().last_eq_spectrum,
            *engine.last_eq_spectrum()
        );

        // 5. RtCommand::GlobalPanic (`SHIFT + STOP`) + RT zero-alloc audit across full M2 path!
        engine.seq.play();
        engine.seq.arm_mute.arm();
        engine.seq.arm_mute.stage_rack_toggle(r1);
        assert!(engine.voices.active_voice_count() >= 1);

        rt_audit::reset_rt_alloc_count();
        rt_audit::enter_rt_scope();
        let _ = engine.push_command(RtCommand::GlobalPanic);
        let out_panic = engine.process_block_with_elapsed_us(300.0).clone();
        assert_output_clean(&out_panic);
        let out_after = engine.process_block_with_elapsed_us(300.0).clone();
        assert_output_clean(&out_after);
        rt_audit::exit_rt_scope();

        assert_eq!(
            rt_audit::rt_alloc_count(),
            0,
            "M2 RT block + GlobalPanic allocated on heap!"
        );
        assert!(!engine.seq.playing);
        assert!(!engine.seq.arm_mute.armed);
        assert_eq!(engine.voices.active_voice_count(), 0);
        assert_eq!(engine.global_panic_count(), 1);
        assert!(peak_abs(&out_after.main_l) < 1e-6);
    }
}
