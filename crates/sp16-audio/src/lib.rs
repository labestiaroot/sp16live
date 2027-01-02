#![deny(unsafe_code)]

pub mod clap;
pub mod clap_abi;
pub mod codec;
pub mod commands;
pub mod disk_streamer;
pub mod engine;
pub mod fork_join;
pub mod fx_pool;
pub mod governor;
pub mod live_sampler;
pub mod offline_render;
pub mod prophet6;
pub mod rack_cell;
pub mod router;
pub mod rt;
pub mod rt_audit;
pub mod rt_histogram;
pub mod rt_ring;
pub mod sample_io;
pub mod stream_ring;
pub mod voice;

use sp16_core::{RackId, TrackId};
use sp16_dsp::{
    dsf_condition_return, dsf_condition_send, sanitize_clamp, set_fpscr_fz_dn, DSF_RETURN_GAIN,
};
use sp16_seq::{SequencerGrid, DEFAULT_STEP_DIV_PPQ};

// Re-export M0 contracts for 100% compatibility with `sp16-app` and `sp16-sim`.
pub use sp16_dsp::ModSlotKind;
pub use sp16_dsp::SidechainTapPoint;
pub use sp16_dsp::TailState;
pub use stream_ring::{AudioIoSink, NullAudioSink, StreamRing};

// Re-export M1 lock-free 16x16 RT audio engine contracts.
pub use codec::{
    is_valid_symbolic_alsa_device, AlsaStreamSpec, CodecBackend, CodecError, CodecGroup,
    RecordingCodecBackend, StreamDirection, RED_09_TEARDOWN_ORDER, STREAM_AK4452_0_CAPTURE,
    STREAM_AK4452_0_PLAYBACK, STREAM_AK4452_1_CAPTURE, STREAM_AK4452_1_PLAYBACK,
    STREAM_AK4458_0_PLAYBACK, TRIPLE_SSI_OPEN_ORDER,
};
pub use commands::{MidiOutEvent, RtCommand, RtTelemetry, VuMeter};
pub use engine::{
    send_fx_target, track_fx_target, AudioEngine, AudioEngineError, MidiPolyTracker,
    RackAudioConfig, TrackAudioConfig, BPM_ANALYSIS_RING_CHUNKS, CMD_RING_CAPACITY,
    MIDI_OUT_RING_CAPACITY, MUTED_RACK_SILENCE_THRESHOLD, MUTED_RACK_SILENT_BLOCKS_REQUIRED,
    TELEMETRY_RING_CAPACITY,
};
pub use fx_pool::{
    ActiveTrackFxPool, BusFxSlot, DelayBufferPool, FxPoolError, FxSlotKind, FxSlotProcessor,
    PoolIdx, DELAY_4S_POOL_CAPACITY, MASTER_FX_SLOTS, RACK_FX_SLOTS, SEND_FX_SLOTS,
    TRACK_FX_POOL_CAPACITY, TRACK_FX_SLOTS,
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
pub use rt_histogram::{RtLatencyHistogram, RtLatencyPercentiles};
pub use rt_ring::{RetiredObject, RtRing, RtRingConsumer, RtRingProducer, RETIRED_RING_CAPACITY};
pub use voice::{
    pack_voice_tag, unpack_voice_tag, GlobalVoicePool, SampleBank, SampleBuffer, SliceRegion,
    StealTier, StretchMode, VoiceAllocation, VoiceRegionTriggerParams, VoiceSlot,
    VoiceTriggerParams, DEFAULT_OVERVIEW_BINS, DYING_TAIL_COUNT, GLOBAL_VOICE_COUNT,
    MAX_CHOKE_GROUP, MAX_SAMPLE_SLOTS, MAX_STRETCH_VOICES,
};

// Re-export M2/Wave 2A ForkJoin, CLAP 1.2 dynamic host, Prophet-6 AFS, LiveSampler, Codecs & DiskStreamer.
pub use clap::{
    build_test_clap_elf, validate_armhf_clap_elf, ClapBlockOutcome, ClapFaultMode,
    ClapFaultyPlugin, ClapGainFx, ClapHostPool, ClapPluginKind, ClapPreflightError, ClapProcessor,
    ClapQuarantineEntry, ClapQuarantineLedger, ClapQuarantineReason, ClapSlotBinding,
    ClapSlotRuntime, ClapSynthOsc, ElfPreflightInfo, KeepDenormalMode, CLAP_BLOCK_OVERRUN_US,
    CLAP_CONSECUTIVE_OVERRUN_LIMIT, CLAP_MAX_BINARY_BYTES, CLAP_NAN_INF_EVENT_LIMIT,
    CLAP_SINGLE_BLOCK_TIMEOUT_US, EF_ARM_ABI_FLOAT_HARD, EF_ARM_ABI_FLOAT_SOFT, EF_ARM_EABI_VER5,
    ELF_CLASS_32, ELF_DATA_LSB, EM_ARM, ET_DYN, MAX_CLAP_SLOTS,
};
pub use clap_abi::{
    clap_dso_is_quarantined, clap_dso_registry_refcount, probe_clap_in_process,
    probe_clap_out_of_process, probe_clap_with_binary, run_clap_probe_cli, scan_clap_directory,
    ClapAudioBuffer, ClapDescriptorInfo, ClapEventHeader, ClapEventNote, ClapEventParamValue,
    ClapEventTransport, ClapGuiBridge, ClapGuiFrame, ClapGuiResizeHints, ClapHost, ClapHostLatency,
    ClapHostLog, ClapHostParams, ClapHostRemoteControls, ClapHostState, ClapHostTail,
    ClapHostThreadCheck, ClapIStream, ClapInputEvents, ClapLoadError, ClapOStream,
    ClapOutputEvents, ClapParamInfo, ClapPlugin, ClapPluginDescriptor, ClapPluginEntry,
    ClapPluginFactory, ClapPluginGui, ClapPluginLatency, ClapPluginParams,
    ClapPluginRemoteControls, ClapPluginState, ClapPluginTail, ClapProbeOutcome, ClapProcess,
    ClapRemoteControlsPage, ClapRemotePageInfo, ClapVersion, DynClapPlugin, ScannedClapBinary,
    CLAP_VERSION_INIT,
};
pub use disk_streamer::{
    DiskStreamSource, DiskStreamer, DiskStreamerError, DEFAULT_STREAM_RING_FRAMES,
    DISK_STREAM_IO_CHUNK_BYTES, DISK_STREAM_THRESHOLD_FRAMES, STREAM_REFILL_CHUNK_FRAMES,
};
pub use fork_join::{
    FnForkJoinTask, ForkJoinDispatchReport, ForkJoinPool, ForkJoinStats, ForkJoinTask,
    FORK_FALLBACK_TIMEOUT_US, FORK_THRESHOLD, FORK_WORKER_STALL_TIMEOUT_US,
};
pub use live_sampler::{
    AudioBeatSync, AudioBeatSyncEstimate, BeatSyncEstimate, LiveSampler, LiveSamplerSource,
    LiveSamplerState, OffRtBpmAnalyzer, BPM_ANALYSIS_SAMPLE_RATE_HZ, BPM_ANALYSIS_WINDOW_FRAMES,
    BPM_BLOCK_DOWNSAMPLED_SAMPLES, BPM_DOWNSAMPLE_FACTOR, DEFAULT_PRE_ROLL_FRAMES,
    DEFAULT_RETRO_CAPACITY_FRAMES, DEFAULT_SAMPLER_CAPACITY_FRAMES, OVERDUB_SEAM_FRAMES,
};
pub use offline_render::{
    render_offline, OfflineRenderConfig, OfflineRenderMode, OfflineRenderReport, RenderTailMode,
    WavBitDepth as OfflineWavBitDepth,
};
pub use prophet6::{
    Prophet6Arbiter, Prophet6Owner, Prophet6PingReport, P6_PING_CAL_LEN, PIN133_LOCKED_ZERO,
    PROPHET6_MAX_ACTIVE,
};
pub use rack_cell::{OwnedBudgetGuard, RackCell, RackCellGuard};
pub use sample_io::{
    decode_aiff_bytes, decode_audio_bytes, decode_audio_file, decode_extended_80,
    decode_flac_bytes, decode_wav_bytes, encode_extended_80, encode_wav_stereo_bytes, flac_crc16,
    flac_crc8, render_offline_stems, resample_kaiser_sinc, resample_kaiser_sinc_to_44k1,
    DecodedSample, SampleFormat, SampleIoError, StemRenderConfig, StemRenderReport, WavBitDepth,
    WavFileWriter,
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
    #[test]
    fn debug_mod_eval() {
        let mut engine = AudioEngine::new();
        let r0 = RackId::from_const(0);
        let t0 = TrackId::from_const(0);
        assert!(engine.set_mod_slot(
            r0,
            t0,
            0,
            sp16_dsp::ModSource::Lfo1,
            sp16_dsp::ModDest::Level,
            -0.5,
            true
        ));
        println!("MASK={}", engine.mod_matrix.active_mask(r0, t0));
        let before = engine.mod_eval_count();
        let _ = engine.process_block();
        println!(
            "BEFORE={} AFTER={} RACKS={:x}",
            before,
            engine.mod_eval_count(),
            engine.active_racks_mask()
        );
        assert!(engine.mod_eval_count() > before);
    }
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
            .is_some_and(|v| v.fade_out_16_rem > 0));
        assert!(pool
            .voice(a1.voice_index)
            .is_some_and(|v| v.fade_out_16_rem == 0));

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
    fn choked_stretched_and_streamed_voices_silence_within_16_samples() {
        use sp16_dsp::SamplerQuality;
        use std::time::{Duration, Instant};

        let r0 = RackId::ZERO;
        let t0 = TrackId::ZERO;
        let t1 = TrackId::from_const(1);
        let make_ext = |track: TrackId,
                        choke_group: u8,
                        stretch_mode: StretchMode,
                        sample_len: usize,
                        region: SliceRegion| VoiceRegionTriggerParams {
            base: VoiceTriggerParams {
                rack: r0,
                track,
                sample_slot: 0,
                sample_len,
                playback_mode: PlaybackMode::Loop,
                velocity: 1.0,
                pitch_semitones: 0.0,
                fine_cents: 0.0,
                choke_group,
                env_params: AhdsrParams::new(0, 0, 0, 1.0, 441_000),
                filter_mode: SvfMode::LowPass,
                filter_cutoff_hz: 20_000.0,
                filter_resonance: 0.0,
                sample_offset: 0,
            },
            region,
            quality: SamplerQuality::Hermite4,
            stretch_mode,
            time_stretch_ratio: 1.0,
            midi_note: 60,
        };

        // 1. Stretched (WSOLA) voice choked by a peer -> silent within <= 16 samples.
        let mut bank = SampleBank::new();
        assert!(bank.insert(0, SampleBuffer::from_mono(&vec![0.8f32; 2048])));
        let mut pool = GlobalVoicePool::new();
        let stretched = pool.trigger_voice_region(
            make_ext(t0, 1, StretchMode::Wsola, 2048, SliceRegion::FULL),
            |_, _| false,
        );
        let _ = pool.trigger_voice_region(
            make_ext(t1, 1, StretchMode::Wsola, 2048, SliceRegion::FULL),
            |_, _| false,
        );
        let mut out_l = [0.0f32; BLOCK_FRAMES];
        let mut out_r = [0.0f32; BLOCK_FRAMES];
        let _ = pool.render_track_voices(r0, t0, &bank, (&mut out_l, &mut out_r), (1.0, 1.0));
        assert!(
            pool.voice(stretched.voice_index).is_some_and(|v| !v.active),
            "choked stretched voice must deactivate within 16 samples"
        );
        for i in 16..BLOCK_FRAMES {
            assert_eq!(out_l[i], 0.0, "stretched voice leaked after 16 samples");
            assert_eq!(out_r[i], 0.0, "stretched voice leaked after 16 samples");
        }

        // 2. Disk-streamed voice choked by a peer -> silent within <= 16 samples.
        let total = 8_192usize;
        let left: Arc<[f32]> = Arc::from(vec![0.75f32; total].into_boxed_slice());
        let right: Arc<[f32]> = Arc::from(vec![0.75f32; total].into_boxed_slice());
        let streamer = Arc::new(must_ok(
            DiskStreamer::spawn(DiskStreamSource::MemoryStereo { left, right }, 2_048),
            "spawn DiskStreamer for 16-sample fade test",
        ));
        let streamed_buf =
            SampleBuffer::from_mono(&vec![0.5f32; 2_048]).with_disk_streamer(Arc::clone(&streamer));
        let mut stream_bank = SampleBank::new();
        assert!(stream_bank.insert(0, streamed_buf.clone()));

        let mut stream_pool = GlobalVoicePool::new();
        let streamed = stream_pool.trigger_voice_with_sample(
            make_ext(
                t0,
                1,
                StretchMode::Off,
                total,
                SliceRegion::new(2_048, total, 2_048),
            ),
            &streamed_buf,
            |_, _| false,
        );
        // Wait for Core 1 DiskStreamer prefill after rearm (bounded timeout).
        let deadline = Instant::now() + Duration::from_secs(2);
        while streamer.available_frames() < BLOCK_FRAMES && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(streamer.available_frames() >= BLOCK_FRAMES);
        let _ = stream_pool.trigger_voice_region(
            make_ext(
                t1,
                1,
                StretchMode::Off,
                total,
                SliceRegion::new(2_048, total, 2_048),
            ),
            |_, _| false,
        );
        let mut s_l = [0.0f32; BLOCK_FRAMES];
        let mut s_r = [0.0f32; BLOCK_FRAMES];
        let _ =
            stream_pool.render_track_voices(r0, t0, &stream_bank, (&mut s_l, &mut s_r), (1.0, 1.0));
        assert!(
            stream_pool
                .voice(streamed.voice_index)
                .is_some_and(|v| !v.active),
            "choked streamed voice must deactivate within 16 samples"
        );
        for i in 16..BLOCK_FRAMES {
            assert_eq!(s_l[i], 0.0, "streamed voice leaked after 16 samples");
            assert_eq!(s_r[i], 0.0, "streamed voice leaked after 16 samples");
        }
        streamer.stop();
    }

    #[test]
    fn muted_rack_zero_cost_gate_skips_dsp_and_reengages_phase_locked() {
        const TEST_BLOCK_US: f32 = 300.0;
        let mut engine = AudioEngine::new();
        let r0 = RackId::from_const(0);
        let r1 = RackId::from_const(1);
        let t0 = TrackId::from_const(0);

        // Use a 1-beat (0.5 s @ 120 BPM) tone so unmuted playing racks remain continuously active
        // between quarter-note hits while 2D Idle-Sleep gates truly silent/muted racks.
        let pulse = make_sine_sample(440.0, 22_050, 0.8);
        assert!(engine.load_track_sample_mono(r0, t0, &pulse).is_ok());
        assert!(engine.load_track_sample_mono(r1, t0, &pulse).is_ok());

        // Populate identical 16-step patterns on R0 and R1 (steps 0, 4, 8, 12).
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
            let out = engine.process_block_with_elapsed_us(TEST_BLOCK_US);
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
            let _ = engine.process_block_with_elapsed_us(TEST_BLOCK_US);
        }
        assert_eq!(engine.active_racks_mask(), 0b0000_0000_0000_0001);

        // Over 100 blocks with ONLY Rack 0 active, racks_processed_blocks MUST increment by EXACTLY 100!
        let before_racks = engine.racks_processed_blocks();
        for _ in 0..100 {
            let out = engine.process_block_with_elapsed_us(TEST_BLOCK_US);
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
        let _ = engine.process_block_with_elapsed_us(TEST_BLOCK_US);
        assert_eq!(engine.active_racks_mask(), 0b0000_0000_0000_0011);

        let mut r1_peak_seen = 0.0f32;
        for _ in 0..500 {
            let _ = engine.process_block_with_elapsed_us(TEST_BLOCK_US);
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
                assert!(report.stack_size_bytes >= MIN_RT_STACK_BYTES);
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

    fn must_ok<T, E: core::fmt::Debug>(res: Result<T, E>, ctx: &str) -> T {
        match res {
            Ok(v) => v,
            Err(err) => unreachable!("{ctx}: unexpected Err({err:?})"),
        }
    }

    fn must_some<T>(opt: Option<T>, ctx: &str) -> T {
        match opt {
            Some(v) => v,
            None => unreachable!("{ctx}: unexpected None"),
        }
    }

    #[test]
    fn wave2a_real_clap_12_dynamic_dso_host_probe_scan_and_engine_rt_zero_alloc() {
        use std::fs;
        use std::process::Command;

        // Build a real native C CLAP 1.2 shared library (`.clap`) into a disposable temp dir.
        let tmp_dir = std::env::temp_dir().join(format!(
            "sp16live-clap-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        let sub_dir = tmp_dir.join("nested");
        must_ok(fs::create_dir_all(&sub_dir), "create temp clap dir");
        let c_src_path = tmp_dir.join("test_gain.c");
        let clap_path = sub_dir.join("sp16_test_gain.clap");

        let c_code = r#"
#include <stdint.h>
#include <stdbool.h>
#include <stdlib.h>
#include <string.h>

typedef struct { uint32_t major, minor, revision; } clap_version_t;
typedef struct clap_host clap_host_t;
typedef struct clap_plugin clap_plugin_t;
typedef struct {
    clap_version_t clap_version;
    const char *id, *name, *vendor, *url, *manual_url, *support_url, *version, *description;
    const char *const *features;
} clap_plugin_descriptor_t;
typedef struct {
    uint32_t size, time;
    uint16_t space_id, type;
    uint32_t flags;
} clap_event_header_t;
typedef struct {
    clap_event_header_t header;
    uint32_t param_id;
    void *cookie;
    int32_t note_id;
    int16_t port_index, channel, key;
    double value;
} clap_event_param_value_t;
typedef struct {
    float **data32;
    double **data64;
    uint32_t channel_count, latency;
    uint64_t constant_mask;
} clap_audio_buffer_t;
typedef struct clap_input_events {
    void *ctx;
    uint32_t (*size)(const struct clap_input_events *);
    const clap_event_header_t *(*get)(const struct clap_input_events *, uint32_t);
} clap_input_events_t;
typedef struct clap_output_events {
    void *ctx;
    bool (*try_push)(const struct clap_output_events *, const clap_event_header_t *);
} clap_output_events_t;
typedef struct {
    int64_t steady_time;
    uint32_t frames_count;
    const void *transport;
    const clap_audio_buffer_t *audio_inputs;
    clap_audio_buffer_t *audio_outputs;
    uint32_t audio_inputs_count, audio_outputs_count;
    const clap_input_events_t *in_events;
    const clap_output_events_t *out_events;
} clap_process_t;
typedef struct {
    uint32_t id, flags;
    void *cookie;
    char name[256];
    char module[1024];
    double min_value, max_value, default_value;
} clap_param_info_t;
typedef struct {
    uint32_t (*count)(const clap_plugin_t *);
    bool (*get_info)(const clap_plugin_t *, uint32_t, clap_param_info_t *);
    bool (*get_value)(const clap_plugin_t *, uint32_t, double *);
    bool (*value_to_text)(const clap_plugin_t *, uint32_t, double, char *, uint32_t);
    bool (*text_to_value)(const clap_plugin_t *, uint32_t, const char *, double *);
    void (*flush)(const clap_plugin_t *, const clap_input_events_t *, const clap_output_events_t *);
} clap_plugin_params_t;
typedef struct clap_ostream {
    void *ctx;
    int64_t (*write)(const struct clap_ostream *, const void *, uint64_t);
} clap_ostream_t;
typedef struct clap_istream {
    void *ctx;
    int64_t (*read)(const struct clap_istream *, void *, uint64_t);
} clap_istream_t;
typedef struct {
    bool (*save)(const clap_plugin_t *, const clap_ostream_t *);
    bool (*load)(const clap_plugin_t *, const clap_istream_t *);
} clap_plugin_state_t;
typedef struct {
    char section_name[256];
    uint32_t page_id;
    char page_name[256];
    uint32_t param_ids[8];
    bool is_for_preset;
} clap_remote_controls_page_t;
typedef struct {
    uint32_t (*count)(const clap_plugin_t *);
    bool (*get)(const clap_plugin_t *, uint32_t, clap_remote_controls_page_t *);
} clap_plugin_remote_controls_t;
typedef struct { uint32_t (*get)(const clap_plugin_t *); } clap_plugin_tail_t;
typedef struct { uint32_t (*get)(const clap_plugin_t *); } clap_plugin_latency_t;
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
    int32_t (*process)(const clap_plugin_t *, const clap_process_t *);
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

typedef struct { double gain; } my_state_t;

static const char *s_features[] = { "audio-effect", "utility", NULL };
static const clap_plugin_descriptor_t s_desc = {
    { 1, 2, 2 },
    "org.sp16live.test.c_gain",
    "SP16 C Test Gain",
    "labestiaroot",
    "https://example.invalid", "", "", "1.0.0",
    "Real compiled C CLAP 1.2 test plugin",
    s_features
};

static uint32_t params_count(const clap_plugin_t *p) { (void)p; return 1; }
static bool params_get_info(const clap_plugin_t *p, uint32_t idx, clap_param_info_t *info) {
    (void)p;
    if (idx != 0) return false;
    memset(info, 0, sizeof(*info));
    info->id = 42;
    strcpy(info->name, "Gain");
    info->min_value = 0.0;
    info->max_value = 2.0;
    info->default_value = 1.0;
    return true;
}
static bool params_get_value(const clap_plugin_t *p, uint32_t id, double *out) {
    if (id != 42) return false;
    my_state_t *st = (my_state_t *)p->plugin_data;
    *out = st->gain;
    return true;
}
static const clap_plugin_params_t s_params = { params_count, params_get_info, params_get_value, NULL, NULL, NULL };

static bool state_save(const clap_plugin_t *p, const clap_ostream_t *s) {
    my_state_t *st = (my_state_t *)p->plugin_data;
    return s->write(s, &st->gain, sizeof(double)) == (int64_t)sizeof(double);
}
static bool state_load(const clap_plugin_t *p, const clap_istream_t *s) {
    my_state_t *st = (my_state_t *)p->plugin_data;
    double g = 1.0;
    if (s->read(s, &g, sizeof(double)) != (int64_t)sizeof(double)) return false;
    st->gain = g;
    return true;
}
static const clap_plugin_state_t s_state = { state_save, state_load };

static uint32_t rc_count(const clap_plugin_t *p) { (void)p; return 1; }
static bool rc_get(const clap_plugin_t *p, uint32_t idx, clap_remote_controls_page_t *pg) {
    (void)p;
    if (idx != 0) return false;
    memset(pg, 0, sizeof(*pg));
    strcpy(pg->section_name, "Main");
    strcpy(pg->page_name, "Controls");
    pg->page_id = 1;
    for (int i = 0; i < 8; ++i) pg->param_ids[i] = UINT32_MAX;
    pg->param_ids[0] = 42;
    return true;
}
static const clap_plugin_remote_controls_t s_remote = { rc_count, rc_get };
static uint32_t tail_get(const clap_plugin_t *p) { (void)p; return 128; }
static uint32_t latency_get(const clap_plugin_t *p) { (void)p; return 16; }
static const clap_plugin_tail_t s_tail = { tail_get };
static const clap_plugin_latency_t s_latency = { latency_get };

static bool p_init(const clap_plugin_t *p) { (void)p; return true; }
static void p_destroy(const clap_plugin_t *p) { free(p->plugin_data); free((void *)p); }
static bool p_activate(const clap_plugin_t *p, double sr, uint32_t mn, uint32_t mx) { (void)p; (void)sr; (void)mn; (void)mx; return true; }
static void p_deactivate(const clap_plugin_t *p) { (void)p; }
static bool p_start(const clap_plugin_t *p) { (void)p; return true; }
static void p_stop(const clap_plugin_t *p) { (void)p; }
static void p_reset(const clap_plugin_t *p) { (void)p; }
static int32_t p_process(const clap_plugin_t *p, const clap_process_t *pr) {
    my_state_t *st = (my_state_t *)p->plugin_data;
    if (pr->in_events) {
        uint32_t n = pr->in_events->size(pr->in_events);
        for (uint32_t i = 0; i < n; ++i) {
            const clap_event_header_t *hdr = pr->in_events->get(pr->in_events, i);
            if (hdr && hdr->type == 5) {
                const clap_event_param_value_t *ev = (const clap_event_param_value_t *)hdr;
                if (ev->param_id == 42) st->gain = ev->value;
            }
        }
    }
    float g = (float)st->gain;
    for (uint32_t c = 0; c < 2; ++c) {
        float *in_ch = pr->audio_inputs[0].data32[c];
        float *out_ch = pr->audio_outputs[0].data32[c];
        for (uint32_t i = 0; i < pr->frames_count; ++i) {
            out_ch[i] = in_ch[i] * g;
        }
    }
    return 1;
}
static const void *p_get_ext(const clap_plugin_t *p, const char *id) {
    (void)p;
    if (strcmp(id, "clap.params") == 0) return &s_params;
    if (strcmp(id, "clap.state") == 0) return &s_state;
    if (strcmp(id, "clap.remote-controls/2") == 0) return &s_remote;
    if (strcmp(id, "clap.tail") == 0) return &s_tail;
    if (strcmp(id, "clap.latency") == 0) return &s_latency;
    return NULL;
}
static void p_main(const clap_plugin_t *p) { (void)p; }

static uint32_t f_count(const void *f) { (void)f; return 1; }
static const clap_plugin_descriptor_t *f_desc(const void *f, uint32_t idx) { (void)f; return idx == 0 ? &s_desc : NULL; }
static const clap_plugin_t *f_create(const void *f, const clap_host_t *h, const char *id) {
    (void)f; (void)h;
    if (strcmp(id, s_desc.id) != 0) return NULL;
    clap_plugin_t *pl = (clap_plugin_t *)calloc(1, sizeof(clap_plugin_t));
    my_state_t *st = (my_state_t *)calloc(1, sizeof(my_state_t));
    st->gain = 1.0;
    pl->desc = &s_desc;
    pl->plugin_data = st;
    pl->init = p_init;
    pl->destroy = p_destroy;
    pl->activate = p_activate;
    pl->deactivate = p_deactivate;
    pl->start_processing = p_start;
    pl->stop_processing = p_stop;
    pl->reset = p_reset;
    pl->process = p_process;
    pl->get_extension = p_get_ext;
    pl->on_main_thread = p_main;
    return pl;
}
static const clap_plugin_factory_t s_factory = { f_count, f_desc, f_create };
static bool e_init(const char *path) { (void)path; return true; }
static void e_deinit(void) {}
static const void *e_get_factory(const char *id) {
    return strcmp(id, "clap.plugin-factory") == 0 ? &s_factory : NULL;
}

__attribute__((visibility("default")))
const clap_plugin_entry_t clap_entry = { { 1, 2, 2 }, e_init, e_deinit, e_get_factory };
"#;
        must_ok(fs::write(&c_src_path, c_code), "write test clap C source");

        let status = must_ok(
            Command::new("cc")
                .args(["-shared", "-fPIC", "-O2", "-o"])
                .arg(&clap_path)
                .arg(&c_src_path)
                .status(),
            "invoke cc to compile test .clap",
        );
        assert!(status.success(), "cc failed to compile real test .clap DSO");

        // 1. Recursive `.clap` directory scanner finds nested `.clap`.
        let scanned = scan_clap_directory(&tmp_dir);
        assert_eq!(scanned.len(), 1);
        assert_eq!(scanned[0].path, clap_path);

        // 2. Real in-process probe extracts descriptor, remote controls, latency, tail.
        let probed = must_ok(probe_clap_in_process(&clap_path), "probe real .clap");
        assert_eq!(probed.len(), 1);
        assert_eq!(probed[0].id, "org.sp16live.test.c_gain");
        assert_eq!(probed[0].param_count, 1);
        assert_eq!(probed[0].remote_pages.len(), 1);
        assert_eq!(probed[0].remote_pages[0].param_ids[0], 42);

        // 3. Load real DynClapPlugin, test params, state save/load, and AudioEngine RT processing!
        let mut dyn_plugin = must_ok(DynClapPlugin::open(&clap_path, 0), "open DynClapPlugin");
        assert_eq!(dyn_plugin.latency_samples(), 16);
        assert_eq!(dyn_plugin.tail_samples(), 128);
        assert_eq!(dyn_plugin.mapped_knob_param_id(0), Some(42));
        assert!((dyn_plugin.read_param_value(42).unwrap_or(0.0) - 1.0).abs() < 1e-6);

        // Process with K1 = 0.25 -> mapped [0..2] => gain = 0.5x!
        let mut l = [0.8f32; BLOCK_FRAMES];
        let mut r = [0.8f32; BLOCK_FRAMES];
        dyn_plugin.process(&mut l, &mut r, &[0.25, 0.5, 0.5, 0.5, 0.5, 1.0]);
        assert!(
            (l[0] - 0.4).abs() < 1e-5,
            "expected 0.4x gain, got {}",
            l[0]
        );

        // Save state -> overwrite param -> reload state -> gain restored to 0.5!
        let mut saved = Vec::new();
        dyn_plugin.save_state(&mut saved);
        assert_eq!(saved.len(), 8);
        dyn_plugin.process(&mut l, &mut r, &[1.0, 0.5, 0.5, 0.5, 0.5, 1.0]);
        assert!((dyn_plugin.read_param_value(42).unwrap_or(0.0) - 2.0).abs() < 1e-6);
        assert!(dyn_plugin.load_state(&saved));
        assert!((dyn_plugin.read_param_value(42).unwrap_or(0.0) - 0.5).abs() < 1e-6);

        // 4. Host live inside AudioEngine Track FX with 0 RT heap allocs!
        let mut engine = AudioEngine::new();
        let r0 = RackId::from_const(0);
        let t0 = TrackId::from_const(0);
        let fx_target = must_some(track_fx_target(r0, t0, 0), "target");
        let dc = [0.6f32; 2048];
        must_ok(engine.load_track_sample_mono(r0, t0, &dc), "load");
        let mut rt_slot = ClapSlotRuntime::new(Box::new(dyn_plugin));
        rt_slot.set_remote_control(0, 0.25); // 0.5x gain
        must_ok(
            engine.load_clap_fx(fx_target, rt_slot),
            "load live CLAP FX into engine",
        );

        engine.apply_command(RtCommand::TriggerTrack {
            rack: r0,
            track: t0,
            velocity: 127,
            pitch_semitones: 0,
            sample_offset: 0,
        });

        rt_audit::reset_rt_alloc_count();
        rt_audit::enter_rt_scope();
        let out = engine.process_block_with_elapsed_us(300.0).clone();
        rt_audit::exit_rt_scope();
        assert_eq!(
            rt_audit::rt_alloc_count(),
            0,
            "live C CLAP DSO processing allocated on RT thread!"
        );
        // Expected 0.6 * 0.5 = 0.30 amplitude on Main L/R.
        assert!(
            (out.main_l[10] - 0.30).abs() < 0.03,
            "expected ~0.30 from live CLAP DSO, got {}",
            out.main_l[10]
        );

        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn wave2a_multi_format_codecs_wav_aiff_flac_kaiser_resample_and_stem_export() {
        use std::fs;

        // 1. WAV Pcm16 / Pcm24 / Float32 roundtrips + 48 kHz -> 44.1 kHz Kaiser-sinc pitch test!
        let sr48 = 48_000u32;
        let freq_hz = 440.0f32;
        let len48 = 4_800usize; // 0.1 s @ 48 kHz
        let mut s48_l = Vec::with_capacity(len48);
        let mut s48_r = Vec::with_capacity(len48);
        for i in 0..len48 {
            let ph = (TAU * freq_hz * (i as f32)) / (sr48 as f32);
            s48_l.push(0.75 * ph.sin());
            s48_r.push(0.50 * ph.sin());
        }

        for depth in [WavBitDepth::Pcm16, WavBitDepth::Pcm24, WavBitDepth::Float32] {
            let wav_bytes = encode_wav_stereo_bytes(&s48_l, &s48_r, sr48, depth);
            let dec = must_ok(decode_audio_bytes(&wav_bytes), "decode WAV");
            assert_eq!(dec.format, SampleFormat::Wav);
            assert_eq!(dec.original_sample_rate, sr48);
            assert_eq!(dec.sample_rate, 44_100);
            assert!(dec.resampled);
            assert!(!dec.overview_peaks.is_empty());
            assert!(
                (dec.frame_count() as isize - 4410).abs() <= 2,
                "unexpected resampled len {}",
                dec.frame_count()
            );
            let mut zc = 0usize;
            for i in 500..3900 {
                if dec.left[i - 1] <= 0.0 && dec.left[i] > 0.0 {
                    zc += 1;
                }
            }
            let measured_hz = (zc as f32) * 44_100.0 / 3400.0;
            assert!(
                (measured_hz - freq_hz).abs() < 3.0,
                "48kHz->44.1kHz pitch error: measured {measured_hz} Hz vs {freq_hz} Hz"
            );
        }

        // 2. AIFF (80-bit extended 44100 Hz BE PCM16).
        let ext_44k1 = encode_extended_80(44_100.0);
        assert!((decode_extended_80(&ext_44k1) - 44_100.0).abs() < 1e-6);

        let aiff_frames = 128u32;
        let mut aiff = Vec::new();
        let ssnd_size = 8 + aiff_frames * 4;
        let form_size = 4 + (8 + 18) + (8 + ssnd_size);
        aiff.extend_from_slice(b"FORM");
        aiff.extend_from_slice(&form_size.to_be_bytes());
        aiff.extend_from_slice(b"AIFF");
        aiff.extend_from_slice(b"COMM");
        aiff.extend_from_slice(&18u32.to_be_bytes());
        aiff.extend_from_slice(&2u16.to_be_bytes());
        aiff.extend_from_slice(&aiff_frames.to_be_bytes());
        aiff.extend_from_slice(&16u16.to_be_bytes());
        aiff.extend_from_slice(&ext_44k1);
        aiff.extend_from_slice(b"SSND");
        aiff.extend_from_slice(&ssnd_size.to_be_bytes());
        aiff.extend_from_slice(&0u32.to_be_bytes());
        aiff.extend_from_slice(&0u32.to_be_bytes());
        for i in 0..aiff_frames {
            let v = (((i as f32) / 16.0).sin() * 16_384.0) as i16;
            aiff.extend_from_slice(&v.to_be_bytes());
            aiff.extend_from_slice(&(-v).to_be_bytes());
        }
        let dec_aiff = must_ok(decode_audio_bytes(&aiff), "decode AIFF");
        assert_eq!(dec_aiff.format, SampleFormat::Aiff);
        assert_eq!(dec_aiff.frame_count(), 128);
        assert!(!dec_aiff.resampled);
        assert!((dec_aiff.left[4] + dec_aiff.right[4]).abs() < 1e-4);

        // 3. RFC 9639 FLAC real stream: STREAMINFO + CONSTANT ch0 + FIXED order 1 + Rice ch1 + CRCs.
        let mut flac = Vec::new();
        flac.extend_from_slice(b"fLaC");
        flac.push(0x80);
        flac.extend_from_slice(&[0x00, 0x00, 0x22]);
        let mut si = [0u8; 34];
        si[0..2].copy_from_slice(&16u16.to_be_bytes());
        si[2..4].copy_from_slice(&16u16.to_be_bytes());
        let packed: u64 = (44_100u64 << 44) | ((2u64 - 1) << 41) | ((16u64 - 1) << 36) | 16u64;
        si[10..18].copy_from_slice(&packed.to_be_bytes());
        flac.extend_from_slice(&si);

        let frame_start = flac.len();
        flac.push(0xFF);
        flac.push(0xF8);
        flac.push(0x69);
        flac.push(0x18);
        flac.push(0x00);
        flac.push(15);
        let crc8 = flac_crc8(&flac[frame_start..]);
        flac.push(crc8);
        flac.push(0x00);
        flac.extend_from_slice(&16_384i16.to_be_bytes());
        flac.push(0x12);
        flac.extend_from_slice(&8_192i16.to_be_bytes());
        flac.extend_from_slice(&[0x00, 0x3F, 0xFF, 0x80]);
        let crc16 = flac_crc16(&flac[frame_start..]);
        flac.extend_from_slice(&crc16.to_be_bytes());

        let dec_flac = must_ok(decode_audio_bytes(&flac), "decode RFC 9639 FLAC");
        assert_eq!(dec_flac.format, SampleFormat::Flac);
        assert_eq!(dec_flac.frame_count(), 16);
        assert!((dec_flac.left[0] - 0.5).abs() < 1e-4);
        assert!((dec_flac.right[15] - 0.25).abs() < 1e-4);

        // 4. WavFileWriter + render_offline_stems end-to-end verification!
        let stem_dir = std::env::temp_dir().join(format!("sp16live-stems-{}", std::process::id()));
        let mut engine = AudioEngine::new();
        let r0 = RackId::from_const(0);
        let t0 = TrackId::from_const(0);
        let tone: Vec<f32> = (0..2048)
            .map(|i| 0.5 * (TAU * 440.0 * (i as f32) / 44_100.0).sin())
            .collect();
        must_ok(engine.load_track_sample_mono(r0, t0, &tone), "load");
        engine.apply_command(RtCommand::TriggerTrack {
            rack: r0,
            track: t0,
            velocity: 127,
            pitch_semitones: 0,
            sample_offset: 0,
        });
        let report = must_ok(
            render_offline_stems(
                &mut engine,
                &StemRenderConfig {
                    output_dir: stem_dir.clone(),
                    prefix: "take01".to_owned(),
                    total_frames: 256,
                    bit_depth: WavBitDepth::Pcm24,
                    rack_stems_mask: 0b0001,
                },
            ),
            "render offline stems",
        );
        assert_eq!(report.frames_rendered, 256);
        assert!(report.master_peak > 0.2);
        assert_eq!(report.rack_stems.len(), 1);
        let master_dec = must_ok(decode_audio_file(&report.master_wav), "re-read master WAV");
        assert_eq!(master_dec.frame_count(), 256);
        assert!(peak_abs(&master_dec.left) > 0.2);
        let _ = fs::remove_dir_all(&stem_dir);
    }

    #[test]
    fn wave2a_disk_streamer_and_sample_buffer_memory_budget_retention() {
        use sp16_core::{BudgetPool, MemoryBudget};
        use std::sync::Arc;
        use std::time::{Duration, Instant};

        // 1. SampleBuffer retains persistent MemoryBudget reservation until dropped!
        let budget = Arc::new(MemoryBudget::new());
        let pcm = vec![0.25f32; 4_096];
        let buf = must_ok(
            SampleBuffer::from_mono(&pcm)
                .with_overview_peaks(64)
                .try_with_arc_budget(Arc::clone(&budget)),
            "reserve sample pool",
        );
        let expected_bytes = buf.resident_bytes();
        assert_eq!(expected_bytes, 4_096 * 2 * 4);
        assert_eq!(buf.budgeted_bytes(), expected_bytes);
        assert_eq!(buf.overview_peaks().len(), 64);
        assert_eq!(budget.used(BudgetPool::SamplePool), expected_bytes);

        let mut bank = SampleBank::new();
        assert!(bank.insert(0, buf));
        assert_eq!(bank.total_budgeted_bytes(), expected_bytes);
        bank.remove(0);
        assert_eq!(
            budget.used(BudgetPool::SamplePool),
            0,
            "MemoryBudget must automatically release when SampleBuffer drops!"
        );

        // 2. Core 1 DiskStreamer streams stereo audio through consumer-acked StreamRing!
        assert!(DiskStreamer::should_stream_from_disk(
            DISK_STREAM_THRESHOLD_FRAMES
        ));
        assert!(!DiskStreamer::should_stream_from_disk(
            DISK_STREAM_THRESHOLD_FRAMES - 1
        ));

        let left: Arc<[f32]> =
            Arc::from((0..8_192).map(|i| (i as f32) * 0.0001).collect::<Vec<_>>());
        let right: Arc<[f32]> =
            Arc::from((0..8_192).map(|i| -(i as f32) * 0.0001).collect::<Vec<_>>());
        let streamer = must_ok(
            DiskStreamer::spawn(DiskStreamSource::MemoryStereo { left, right }, 2_048),
            "spawn Core 1 DiskStreamer",
        );
        streamer.start(false);

        let deadline = Instant::now() + Duration::from_secs(2);
        let mut total_read = 0usize;
        let mut out_l = [0.0f32; BLOCK_FRAMES];
        let mut out_r = [0.0f32; BLOCK_FRAMES];
        while total_read < 8_192 && Instant::now() < deadline {
            if streamer.available_frames() == 0 {
                std::thread::sleep(Duration::from_millis(2));
                continue;
            }
            let n = streamer.read_stereo_block(&mut out_l, &mut out_r);
            for i in 0..n {
                let idx = total_read + i;
                assert!((out_l[i] - (idx as f32) * 0.0001).abs() < 1e-6);
                assert!((out_r[i] + (idx as f32) * 0.0001).abs() < 1e-6);
            }
            total_read += n;
        }
        assert_eq!(total_read, 8_192);
        assert!(streamer.streamed_frames() >= 8_192);
    }

    #[test]
    fn wave2a_full_seq_dsp_flagship_fx_4s_delay_visuals_stretch_and_live_lfo() {
        use sp16_dsp::{
            DelayMode, LfoMode, LfoShape, ModDest, ModSource, SamplerQuality, TempoDivision,
        };
        use sp16_seq::{ChordType, ScaleKind, StepEvent, StepKind};

        let mut engine = AudioEngine::new();
        let r0 = RackId::from_const(0);
        let t0 = TrackId::from_const(0);
        let t1 = TrackId::from_const(1);

        let sine: Vec<f32> = (0..8_192)
            .map(|i| 0.7 * (TAU * 440.0 * (i as f32) / 44_100.0).sin())
            .collect();
        must_ok(engine.load_track_sample_mono(r0, t0, &sine), "load t0");
        must_ok(engine.load_track_sample_mono(r0, t1, &sine), "load t1");

        // 1. Rich PatternData: Step 0 = Full trigger (short gate -> NoteOffScheduler),
        //    Step 1 = ParamOnly P-lock (sets pan = -0.75 WITHOUT retriggering voice!).
        let mut ev0 = StepEvent::trigger(110);
        ev0.gate_ticks = 60;
        engine.apply_command(RtCommand::SetStepEvent {
            rack: r0,
            track: t0,
            step: StepIdx::from_const(0),
            event: ev0,
        });
        let mut ev1 = StepEvent::param_only();
        // Normalized P-lock domain `0..=1` maps pan `0.125 -> -0.75` (`v * 2 - 1`).
        let _ = ev1.set_plock(1, 0.125);
        engine.apply_command(RtCommand::SetStepEvent {
            rack: r0,
            track: t0,
            step: StepIdx::from_const(1),
            event: ev1,
        });

        // 2. Flagship FX + 4,000 ms DelayBuffer + FxVisualSnapshot on focused FX slot!
        let fx0 = must_some(track_fx_target(r0, t0, 0), "fx0");
        let fx1 = must_some(track_fx_target(r0, t0, 1), "fx1");
        must_ok(engine.assign_fx(fx0, StockFxKind::Delay), "assign Delay");
        must_ok(
            engine.assign_fx(fx1, StockFxKind::AutoFilter),
            "assign AutoFilter",
        );
        assert!(engine.track_fx.slot_has_4s_delay_buffer(r0, t0, 0));
        engine.apply_command(RtCommand::SetFxDelayMode {
            target: fx0,
            mode: DelayMode::Tape,
        });
        engine.apply_command(RtCommand::SetFxTempoSync {
            target: fx0,
            enabled: true,
            division: TempoDivision::EighthDotted,
        });
        engine.apply_command(RtCommand::SetFocusedFxTarget(fx1));

        // 3. Slice region + Sinc16 + WSOLA + Live 8-shape tempo-synced LFO -> ModMatrix!
        engine.apply_command(RtCommand::SetTrackRegion {
            rack: r0,
            track: t1,
            region: SliceRegion::new(512, 4096, 512),
        });
        engine.apply_command(RtCommand::SetTrackSamplerQuality {
            rack: r0,
            track: t1,
            quality: SamplerQuality::Sinc16,
        });
        engine.apply_command(RtCommand::SetTrackStretch {
            rack: r0,
            track: t1,
            mode: StretchMode::Wsola,
            ratio: 1.25,
        });
        assert!(engine.set_mod_slot(r0, t0, 0, ModSource::Lfo1, ModDest::Pan, 0.4, true));
        engine.apply_command(RtCommand::SetTrackLfo {
            rack: r0,
            track: t0,
            lfo_index: 0,
            shape: LfoShape::Sine,
            mode: LfoMode::Free,
            rate_hz: 4.0,
            tempo_sync: false,
            beats_per_cycle: 1.0,
        });

        // 4. ScaleEngine 4-voice chord pad trigger!
        engine.apply_command(RtCommand::SetScale {
            kind: ScaleKind::NaturalMinor,
            root: 0,
            octave_shift: 0,
            chord: ChordType::Seventh,
            inversion: 0,
        });
        engine.apply_command(RtCommand::TriggerScalePad {
            rack: r0,
            track: t1,
            pad_index: 0,
            velocity: 100,
        });
        assert_eq!(engine.voices.active_voice_count(), 4);

        // 5. Play sequencer and verify MidiOut (Start + Clock + NoteOn + NoteOff), P-lock, & FxVisualSnapshot!
        engine.apply_command(RtCommand::SetBpmX100(18_000));
        engine.apply_command(RtCommand::Play);
        let mut saw_start = false;
        let mut saw_clock = false;
        let mut saw_note_on = false;
        let mut saw_note_off = false;
        for _ in 0..80 {
            let _ = engine.process_block_with_elapsed_us(300.0);
            while let Some(ev) = engine.pop_midi_out() {
                match ev {
                    MidiOutEvent::Start => saw_start = true,
                    MidiOutEvent::Clock { .. } => saw_clock = true,
                    MidiOutEvent::NoteOn { .. } => saw_note_on = true,
                    MidiOutEvent::NoteOff { .. } => saw_note_off = true,
                    _ => {}
                }
            }
        }
        assert!(saw_start && saw_clock && saw_note_on && saw_note_off);
        assert!(
            (engine.track_config(r0, t0).pan - (-0.75)).abs() < 1e-5,
            "StepKind::ParamOnly P-lock did not apply pan=-0.75"
        );
        assert!(
            engine.last_telemetry().focused_fx_visual.filter_cutoff_hz > 20.0,
            "AutoFilter FxVisualSnapshot must populate RtTelemetry.focused_fx_visual"
        );
        let _ = StepKind::ParamOnly;
    }

    #[test]
    fn wave2a_five_stream_io_prophet6_live_ping_cal_and_live_sampler_overdub_bpm() {
        let mut engine = AudioEngine::new();
        let silent = [0.0f32; BLOCK_FRAMES];

        // 1. Live hardware Prophet-6 ping calibration via `process_block_io` & `process_ping_cal_block`.
        engine.start_prophet6_ping_cal();
        assert!(engine.prophet6.is_ping_cal_active());
        let out_cal = engine
            .process_block_io(&silent, &silent, &silent, &silent)
            .clone();
        assert!(peak_abs(&out_cal.p6_send_l) > 0.2);

        let mut p6 = Prophet6Arbiter::new();
        p6.start_hardware_ping_cal();
        let mut send_hist = Vec::new();
        let mut final_rep = None;
        for blk in 0..8 {
            let mut s_l = [0.0f32; BLOCK_FRAMES];
            let mut s_r = [0.0f32; BLOCK_FRAMES];
            let mut probe_peek = p6;
            let mut peek_l = [0.0f32; BLOCK_FRAMES];
            let mut peek_r = [0.0f32; BLOCK_FRAMES];
            let _ = probe_peek.process_ping_cal_block(&silent, &silent, &mut peek_l, &mut peek_r);
            send_hist.extend_from_slice(&peek_l);

            let mut hw_r = [0.0f32; BLOCK_FRAMES];
            for (i, slot) in hw_r.iter_mut().enumerate() {
                let global_i = blk * BLOCK_FRAMES + i;
                if global_i >= 36 {
                    *slot = -0.92 * send_hist[global_i - 36];
                }
            }
            if let Some(rep) = p6.process_ping_cal_block(&hw_r, &hw_r, &mut s_l, &mut s_r) {
                final_rep = Some(rep);
            }
        }
        let rep = must_some(final_rep, "live hardware ping calibration completed");
        assert_eq!(rep.measured_lag_samples, 36);
        assert!(rep.signed_correlation < -0.90);
        assert!(rep.inverted_return_valid);

        // 2. LiveSampler: threshold trigger + pre-roll + Overdub cosine seam + retro + BpmDetector!
        let mut sampler = LiveSampler::with_capacities(44_100 * 4, 4_096);
        sampler.set_source(LiveSamplerSource::LineIn);
        sampler.set_pre_roll_frames(128);
        sampler.arm_threshold(0.2, Some(512));

        let pre_blk = [0.05f32; BLOCK_FRAMES];
        for _ in 0..4 {
            sampler.process_block(&pre_blk, &pre_blk, &silent, &silent, false);
        }
        assert_eq!(sampler.state(), LiveSamplerState::ArmedThreshold);

        let loud_blk = [0.6f32; BLOCK_FRAMES];
        for _ in 0..8 {
            sampler.process_block(&loud_blk, &loud_blk, &silent, &silent, false);
        }
        assert_eq!(sampler.state(), LiveSamplerState::Idle);
        assert_eq!(sampler.captured_frames(), 512);
        let cap = must_some(sampler.extract_sample_buffer(), "extracted sample");
        assert!(
            (cap.left()[0] - 0.05).abs() < 1e-5,
            "pre-roll transient missing"
        );
        assert!((cap.left()[200] - 0.60).abs() < 1e-5);

        assert!(sampler.start_overdub());
        let dub_blk = [0.2f32; BLOCK_FRAMES];
        for _ in 0..8 {
            sampler.process_block(&dub_blk, &dub_blk, &silent, &silent, false);
        }
        sampler.stop();
        let dubbed = must_some(sampler.extract_sample_buffer(), "dubbed sample");
        assert!(
            dubbed.left()[200] > 0.70,
            "overdub must sum cleanly onto captured audio"
        );
        let retro = must_some(sampler.capture_retro_buffer(256), "retro capture");
        assert_eq!(retro.len(), 256);

        let total_bpm_blks = (44_100 * 3) / BLOCK_FRAMES;
        for blk in 0..total_bpm_blks {
            let mut click_blk = [0.0f32; BLOCK_FRAMES];
            for (i, s) in click_blk.iter_mut().enumerate() {
                let sample_idx = blk * BLOCK_FRAMES + i;
                let beat_pos = sample_idx % 22_050;
                if beat_pos < 200 {
                    let decay = 1.0 - (beat_pos as f32) / 200.0;
                    *s = 0.9 * decay * (TAU * 1_000.0 * (beat_pos as f32) / 44_100.0).sin();
                }
            }
            sampler.process_block(&click_blk, &click_blk, &silent, &silent, false);
        }
        let est = must_some(sampler.analyze_live_bpm(), "detect 120 BPM");
        assert!(
            (est.bpm - 120.0).abs() < 2.5,
            "expected ~120 BPM from live click track, got {:.2}",
            est.bpm
        );
    }
}
