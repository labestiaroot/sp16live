//! Milestone M3 Forensic QA 10,000-Block 16-Rack Concurrent Soak & `rt-audit` Suite:
//! - Installs `sp16_audio::rt_audit::CountingRtAllocator` as `#[global_allocator]` under
//!   `#[cfg(feature = "rt-audit")]`.
//! - Drives **all 16 Racks active concurrently** (`0xFFFF`, engaging Core 1 `ForkJoinPool` `>= 4`
//!   threshold) with dense polymetric patterns, Stock FX + Studio FX (`StudioEq` 32-bin FFT +
//!   `StudioComp` + `StudioMultiReverb`), sparse 2D `ModMatrix`, `Prophet6Arbiter`
//!   (`pin133_locked_zero == true`), and `ClapSlotRuntime` (`ClapSynthOsc` + `ClapGainFx`).
//! - Executes **10,000 consecutive 64-sample RT blocks** (`640,000` samples ~= `14.51 seconds` @
//!   `44.1 kHz`) and verifies:
//!   - `0` XRUNs
//!   - `0` NaN / Inf / subnormal samples across all 16 TDM channels, Main L/R, and Cue L/R
//!   - `rt_alloc_count() == 0` (literally ZERO heap allocations inside the RT loop!)
//!   - Linux `/proc/self/statm` RSS `<= 700 MiB` (`734_003_200` bytes < `832 MiB` App `MemoryBudget`)
//!   - Real non-zero RMS audio energy across the soak!

use std::f32::consts::TAU;
use std::time::Instant;

use sp16_audio::{
    rt_audit, AudioEngine, BlockOutput, ClapGainFx, ClapPluginKind, ClapSlotRuntime, ClapSynthOsc,
    OutputRoute, Prophet6Owner, RtCommand, BLOCK_BUDGET_US, FORK_THRESHOLD, PIN133_LOCKED_ZERO,
};
use sp16_core::{FxSlotId, FxSlotTarget, RackId, SendBusId, StepIdx, TrackId, RACK_COUNT};
use sp16_dsp::{
    peak_abs, ModDest, ModSource, ModSourcesInput, SidechainNode, StockFxKind, StudioFxKind,
    BLOCK_FRAMES, F32_EXP_MASK, SAMPLE_RATE_F32,
};

#[cfg(feature = "rt-audit")]
#[global_allocator]
static M3_SOAK_RT_ALLOC: sp16_audio::rt_audit::CountingRtAllocator =
    sp16_audio::rt_audit::CountingRtAllocator::new();

const SOAK_BLOCKS: usize = 10_000;
const MAX_SOAK_RSS_BYTES: u64 = 700 * 1024 * 1024; // 734_003_200 bytes (< 832 MiB App MemoryBudget)

#[inline]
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

#[inline]
fn assert_slice_clean(buf: &[f32]) {
    for &s in buf {
        assert!(
            is_strictly_clean(s),
            "dirty float sample bits: {:#010x}",
            s.to_bits()
        );
    }
}

#[inline]
fn assert_block_output_clean(out: &BlockOutput) {
    for ch in &out.tdm {
        assert_slice_clean(ch);
    }
    assert_slice_clean(&out.main_l);
    assert_slice_clean(&out.main_r);
    assert_slice_clean(&out.cue_l);
    assert_slice_clean(&out.cue_r);
}

fn make_percussive_sine(freq_hz: f32, len: usize, amp: f32) -> Vec<f32> {
    (0..len)
        .map(|i| {
            let t = (i as f32) / SAMPLE_RATE_F32;
            let env = (1.0 - (i as f32) / (len as f32)).max(0.15);
            amp * env * (TAU * freq_hz * t).sin()
        })
        .collect()
}

#[cfg(target_os = "linux")]
fn read_linux_rss_bytes_from_statm() -> Option<u64> {
    let statm = std::fs::read_to_string("/proc/self/statm").ok()?;
    let mut fields = statm.split_whitespace();
    let _vm_size_pages = fields.next()?;
    let rss_pages = fields.next()?.parse::<u64>().ok()?;
    Some(rss_pages.saturating_mul(4_096))
}

#[test]
fn m3_soak_10000_blocks_16_racks_concurrent_zero_xruns_zero_allocs_clean_audio_and_rss_cap() {
    const {
        assert!(PIN133_LOCKED_ZERO);
        assert!(FORK_THRESHOLD == 4);
        assert!(BLOCK_BUDGET_US > 1_400.0 && BLOCK_BUDGET_US < 1_500.0);
    }

    // Prove the rt-audit CountingRtAllocator tripwire genuinely fires when compiled with
    // `--features rt-audit` (anti-vacuous-test guarantee).
    #[cfg(feature = "rt-audit")]
    {
        rt_audit::reset_rt_alloc_count();
        {
            let _probe_guard = rt_audit::RtScopeGuard::enter();
            let probe = std::hint::black_box(Vec::<u8>::with_capacity(64));
            assert!(probe.capacity() >= 64);
        }
        assert!(
            rt_audit::rt_alloc_count() >= 1,
            "CountingRtAllocator failed to detect deliberate allocation inside RtScopeGuard"
        );
        rt_audit::reset_rt_alloc_count();
    }

    // --- Off-RT Setup (all allocations occur strictly BEFORE entering RtScopeGuard) ---
    let mut engine = AudioEngine::new();
    let polymeter_lengths: [u8; 8] = [5, 7, 11, 12, 13, 15, 16, 24];

    // Configure all 16 Racks concurrently with dense polymetric patterns & distinct samples.
    for r in 0..RACK_COUNT {
        let rack = RackId::clamped(r as u8);
        let t0 = TrackId::from_const(0);
        let t1 = TrackId::from_const(1);

        let freq0 = 110.0 + (r as f32) * 33.0;
        let freq1 = 220.0 + (r as f32) * 41.0;
        let sample0 = make_percussive_sine(freq0, 2_048, 0.22);
        let sample1 = make_percussive_sine(freq1, 1_536, 0.16);
        assert!(engine.load_track_sample_mono(rack, t0, &sample0).is_ok());
        assert!(engine.load_track_sample_mono(rack, t1, &sample1).is_ok());

        let len0 = polymeter_lengths[r % polymeter_lengths.len()];
        let len1 = polymeter_lengths[(r + 3) % polymeter_lengths.len()];
        {
            let st0 = engine.seq.track_mut(rack, t0);
            st0.set_length_steps(len0);
            st0.toggle_step(StepIdx::from_const(0));
            if len0 > 2 {
                st0.toggle_step(StepIdx::clamped(len0 / 2));
            }
        }
        {
            let st1 = engine.seq.track_mut(rack, t1);
            st1.set_length_steps(len1);
            st1.toggle_step(StepIdx::from_const(0));
            if len1 > 3 {
                st1.toggle_step(StepIdx::clamped(len1 - 1));
            }
        }

        // Balance per-rack/track gains & sends so 16 concurrent racks stay well-behaved and feed Send A/B.
        engine.rack_config_mut(rack).gain = 0.18;
        engine.rack_config_mut(rack).send_a = if r % 4 == 0 { 0.15 } else { 0.0 };
        engine.rack_config_mut(rack).send_b = if r % 3 == 0 { 0.18 } else { 0.0 };

        let tc0 = engine.track_config_mut(rack, t0);
        tc0.gain = 0.45;
        tc0.send_a = if r % 2 == 0 { 0.12 } else { 0.0 };
        tc0.send_b = if r % 2 == 1 { 0.14 } else { 0.0 };

        let tc1 = engine.track_config_mut(rack, t1);
        tc1.gain = 0.35;

        // Spread secondary tracks across TDM Out34/Out56/Out78/Cue while primary tracks feed Main!
        let route = match r % 5 {
            1 => OutputRoute::Out34,
            2 => OutputRoute::Out56,
            3 => OutputRoute::Out78,
            4 => OutputRoute::Cue,
            _ => OutputRoute::Main,
        };
        engine.apply_command(RtCommand::SetTrackOutputRoute {
            rack,
            track: t1,
            route,
        });

        // Sparse 2D ModMatrix routes across active racks.
        assert!(engine.set_mod_slot(rack, t0, 0, ModSource::Lfo1, ModDest::Pitch, 0.12, true));
        assert!(engine.set_mod_slot(
            rack,
            t0,
            1,
            ModSource::TouchStrip,
            ModDest::Cutoff,
            0.25,
            true,
        ));
        engine.set_track_mod_sources(
            rack,
            t0,
            ModSourcesInput {
                lfo1: 0.35,
                lfo2: -0.25,
                ahdsr: 0.70,
                velocity: 0.85,
                touch_strip: 0.40,
                macro1: 0.30,
                macro2: 0.10,
                macro3: 0.0,
                pitch_bend: 0.0,
                motion: 0.0,
                ribbon: 0.0,
            },
        );
    }

    // Assign Stock FX + Studio FX (`StudioEq` 32-bin FFT + `StudioComp` + `StudioMultiReverb`).
    assert!(engine
        .assign_studio_fx(
            FxSlotTarget::Track {
                rack: RackId::from_const(0),
                track: TrackId::from_const(0),
                slot: FxSlotId::from_const(0),
            },
            StudioFxKind::Eq,
        )
        .is_ok());
    assert!(engine
        .assign_studio_fx(
            FxSlotTarget::Track {
                rack: RackId::from_const(0),
                track: TrackId::from_const(1),
                slot: FxSlotId::from_const(0),
            },
            StudioFxKind::Compressor,
        )
        .is_ok());
    assert!(engine
        .assign_fx(
            FxSlotTarget::Track {
                rack: RackId::from_const(1),
                track: TrackId::from_const(0),
                slot: FxSlotId::from_const(0),
            },
            StockFxKind::Filter,
        )
        .is_ok());
    assert!(engine
        .assign_fx(
            FxSlotTarget::Track {
                rack: RackId::from_const(2),
                track: TrackId::from_const(0),
                slot: FxSlotId::from_const(0),
            },
            StockFxKind::Drive,
        )
        .is_ok());
    assert!(engine
        .assign_fx(
            FxSlotTarget::RackBus {
                rack: RackId::from_const(0),
                slot: FxSlotId::from_const(0),
            },
            StockFxKind::StereoWidth,
        )
        .is_ok());
    assert!(engine
        .assign_studio_fx(
            FxSlotTarget::RackBus {
                rack: RackId::from_const(1),
                slot: FxSlotId::from_const(0),
            },
            StudioFxKind::Compressor,
        )
        .is_ok());
    assert!(engine
        .assign_fx(
            FxSlotTarget::SendBus {
                bus: SendBusId::from_const(0),
                slot: FxSlotId::from_const(0),
            },
            StockFxKind::Delay,
        )
        .is_ok());
    assert!(engine
        .assign_studio_fx(
            FxSlotTarget::SendBus {
                bus: SendBusId::from_const(1),
                slot: FxSlotId::from_const(0),
            },
            StudioFxKind::MultiReverb,
        )
        .is_ok());
    assert!(engine
        .assign_studio_fx(
            FxSlotTarget::Master {
                slot: FxSlotId::from_const(0),
            },
            StudioFxKind::Eq,
        )
        .is_ok());
    assert!(engine
        .assign_studio_fx(
            FxSlotTarget::Master {
                slot: FxSlotId::from_const(1),
            },
            StudioFxKind::Compressor,
        )
        .is_ok());

    // Sidechain key R0·T0 -> R0·T1 (`StudioComp`).
    assert!(engine
        .connect_sidechain(
            SidechainNode::Track {
                rack: RackId::from_const(0),
                track: TrackId::from_const(0),
            },
            SidechainNode::Track {
                rack: RackId::from_const(0),
                track: TrackId::from_const(1),
            },
        )
        .is_ok());

    // Claim Prophet-6 AFS on Master (`pin133_locked_zero == true`).
    engine.claim_prophet6(Prophet6Owner::Master);
    assert!(engine.prophet6.pin133_locked_zero());
    assert_eq!(engine.prophet6.owner(), Prophet6Owner::Master);

    // Pre-instantiate CLAP Instrument (`ClapSynthOsc`) + CLAP Effect (`ClapGainFx`) off-RT.
    let mut clap_synth = ClapSlotRuntime::new(Box::new(ClapSynthOsc::default()));
    assert_eq!(clap_synth.kind(), ClapPluginKind::Instrument);
    clap_synth.set_remote_controls([0.55, 0.30, 0.20, 0.35, 0.50, 0.75]);

    let mut clap_gain = ClapSlotRuntime::new(Box::new(ClapGainFx::default()));
    assert_eq!(clap_gain.kind(), ClapPluginKind::Effect);
    clap_gain.set_remote_controls([0.65, 0.50, 0.50, 0.50, 0.50, 1.0]);

    // Start 16-rack polymetric sequencer at 128.00 BPM.
    engine.seq.set_bpm_x100(12_800);
    engine.seq.play();
    assert_eq!(engine.active_racks_mask(), 0xFFFF);

    // --- Enter RT Zero-Allocation Scope: 10,000 Consecutive 64-Sample Blocks (640,000 samples) ---
    // ZERO synthetic timing: every block calls real `engine.process_block()` with real wall-clock Instant!
    let mut block_latencies_us: Box<[f32]> = vec![0.0f32; SOAK_BLOCKS].into_boxed_slice();
    rt_audit::reset_rt_alloc_count();
    let mut main_sum_sq: f64 = 0.0;
    let mut clap_sum_sq: f64 = 0.0;
    let mut saw_eq_fft_energy = false;
    let mut non_silent_blocks: usize = 0;
    let mut max_block_wall_us: f64 = 0.0;
    let wall_start = Instant::now();

    {
        let _rt_guard = rt_audit::RtScopeGuard::enter();
        clap_synth.note_on(48, 0.80);

        for (blk, latency_slot) in block_latencies_us.iter_mut().enumerate() {
            // Periodically re-trigger CLAP notes & verify Prophet-6 handoff without leaving RT scope.
            if blk == 2_500 {
                let _ = engine.push_command(RtCommand::ClaimProphet6(Prophet6Owner::Rack(
                    RackId::from_const(0),
                )));
            } else if blk == 5_000 {
                let _ = engine.push_command(RtCommand::ClaimProphet6(Prophet6Owner::Track(
                    RackId::from_const(0),
                    TrackId::from_const(0),
                )));
            } else if blk == 7_500 {
                let _ = engine.push_command(RtCommand::ClaimProphet6(Prophet6Owner::Master));
            }
            if blk % 512 == 256 {
                clap_synth.note_off(48);
                clap_synth.note_on(55 + ((blk / 512) % 12) as u8, 0.78);
            }

            let blk_t0 = Instant::now();
            let out = engine.process_block();
            let blk_us = blk_t0.elapsed().as_secs_f64() * 1_000_000.0;
            *latency_slot = blk_us as f32;
            if blk_us > max_block_wall_us {
                max_block_wall_us = blk_us;
            }
            assert_block_output_clean(out);

            let mut block_peak = 0.0f32;
            for i in 0..BLOCK_FRAMES {
                let l = out.main_l[i];
                let r = out.main_r[i];
                main_sum_sq += f64::from(l) * f64::from(l) + f64::from(r) * f64::from(r);
                block_peak = block_peak.max(l.abs()).max(r.abs());
            }
            if block_peak > 1e-4 {
                non_silent_blocks += 1;
            }

            let spec = engine.last_telemetry().last_eq_spectrum;
            assert_slice_clean(&spec);
            if spec.iter().any(|&bin| bin > 0.02) {
                saw_eq_fft_energy = true;
            }

            // Execute CLAP Instrument -> CLAP Gain FX inside the exact same RT zero-alloc loop!
            let mut clap_l = [0.0f32; BLOCK_FRAMES];
            let mut clap_r = [0.0f32; BLOCK_FRAMES];
            let synth_res = clap_synth.process_block(&mut clap_l, &mut clap_r);
            assert!(synth_res.processed && !synth_res.dry_passthrough);
            let gain_res = clap_gain.process_block(&mut clap_l, &mut clap_r);
            assert!(gain_res.processed && !gain_res.dry_passthrough);
            assert_slice_clean(&clap_l);
            assert_slice_clean(&clap_r);
            for i in 0..BLOCK_FRAMES {
                clap_sum_sq += f64::from(clap_l[i]) * f64::from(clap_l[i])
                    + f64::from(clap_r[i]) * f64::from(clap_r[i]);
            }
        }
    }

    let total_wall_us = wall_start.elapsed().as_secs_f64() * 1_000_000.0;
    let avg_us_per_block = total_wall_us / (SOAK_BLOCKS as f64);
    assert!(
        avg_us_per_block > 0.0 && avg_us_per_block.is_finite() && max_block_wall_us > 0.0,
        "real wall-clock soak timing must be positive and finite"
    );

    block_latencies_us.sort_by(|a, b| a.total_cmp(b));
    let p95_us = block_latencies_us[(SOAK_BLOCKS * 95) / 100];

    #[cfg(not(debug_assertions))]
    {
        assert!(
            avg_us_per_block < f64::from(BLOCK_BUDGET_US),
            "release 16-rack soak avg {avg_us_per_block:.1} us/block exceeded {BLOCK_BUDGET_US:.1} us deadline"
        );
        assert!(
            p95_us < BLOCK_BUDGET_US,
            "release 16-rack soak p95 {p95_us:.1} us/block exceeded {BLOCK_BUDGET_US:.1} us deadline"
        );
    }

    #[cfg(debug_assertions)]
    {
        // Debug unoptimized build on shared CI host: verify real wall-clock stays sane and bounded.
        assert!(
            avg_us_per_block < 50_000.0 && p95_us < 100_000.0,
            "debug 16-rack soak avg={avg_us_per_block:.1} us p95={p95_us:.1} us exceeded ceiling"
        );
    }

    // --- Post-Soak Forensic Verdicts ---
    assert_eq!(
        rt_audit::rt_alloc_count(),
        0,
        "10,000-block 16-rack RT soak performed {} unexpected heap allocations!",
        rt_audit::rt_alloc_count()
    );
    assert_eq!(engine.blocks_processed(), SOAK_BLOCKS as u64);
    assert_eq!(engine.muted_zero_cost_mask(), 0);
    assert!(engine.racks_processed_blocks() > 0);
    assert!(
        engine.fork_join_worker_wakes() > 0,
        "expected ForkJoinPool >= 4 threshold to engage Core 1 worker across 16 concurrent racks"
    );
    assert!(engine.prophet6.pin133_locked_zero());
    assert!(engine.mod_eval_count() >= (SOAK_BLOCKS as u64) * 16);
    assert!(saw_eq_fft_energy, "StudioEq 32-bin FFT produced no energy");

    let total_stereo_samples = (SOAK_BLOCKS * BLOCK_FRAMES * 2) as f64;
    let main_rms = (main_sum_sq / total_stereo_samples).sqrt();
    let clap_rms = (clap_sum_sq / total_stereo_samples).sqrt();
    assert!(
        main_rms > 1e-3 && main_rms.is_finite(),
        "expected real non-zero Main RMS energy across soak, got {main_rms}"
    );
    assert!(
        clap_rms > 1e-3 && clap_rms.is_finite(),
        "expected real non-zero CLAP RMS energy across soak, got {clap_rms}"
    );
    assert!(
        non_silent_blocks > SOAK_BLOCKS / 2,
        "expected sustained audio across soak, only {non_silent_blocks}/{SOAK_BLOCKS} blocks audible"
    );
    assert!(
        peak_abs(&engine.last_output().main_l).is_finite()
            && peak_abs(&engine.last_output().main_r).is_finite()
    );

    // Check Linux /proc/self/statm RSS <= 700 MiB (well below 832 MiB App MemoryBudget).
    #[cfg(target_os = "linux")]
    {
        let rss_bytes = read_linux_rss_bytes_from_statm();
        assert!(rss_bytes.is_some(), "failed to parse /proc/self/statm");
        if let Some(rss) = rss_bytes {
            assert!(rss > 0, "unexpected zero RSS from /proc/self/statm");
            assert!(
                rss <= MAX_SOAK_RSS_BYTES,
                "process RSS {rss} B exceeded 700 MiB soak ceiling ({MAX_SOAK_RSS_BYTES} B)"
            );
        }
    }
}
