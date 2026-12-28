//! Milestone M2 Forensic QA Suite for `sp16-dsp`:
//! - All 6 Studio FX (`StudioEqFx` + 32-bin FFT peak accuracy, `StudioCompFx` + external sidechain
//!   GR, `StudioDuckerFx`, `StudioMultiDelayFx`, `StudioMultiReverbFx`, `StudioSaturatorFx`) under
//!   adversarial `qNaN`/`sNaN`/`+/-Inf`/subnormals -> `0` dirty escapes + deterministic `TailState`
//!   decay to `TailState::Sleeping`.
//! - `SidechainGraph`: multi-hop DAG chains succeed; self-loops, 2-hop, and 4-hop cycles return
//!   `Err(SidechainCycleError)` without corrupting existing edges.
//! - Sparse 2D `ModMatrixGrid`: inactive slots (`active_mask == 0`) skipped; active slots modulate
//!   `Pitch`/`Cutoff`/`FxParam` clamped to `[-1.0, 1.0]` and NaN-free.
//! - Prophet-6 (`RED-01`): `0.5f` send, `-2.1672f` 180 deg return, strictly signed
//!   `signed_ping_correlation` negative peak at exact `36`-sample lag (rejecting positive/non-inverted
//!   fake returns), and `256`-sample constant-power `Prophet6HandoffFade`.
//! - Wave Edit kernels: `wave_trim_range`, `wave_normalize_peak` (including all-zero silence safety),
//!   `wave_fade_in_out`, `wave_reverse_in_place`, `wave_auto_slice_transients`, `wave_resample_scale`.

use std::f32::consts::TAU;

use sp16_core::{RackId, SendBusId, TrackId};
use sp16_dsp::{
    compute_spectrum_32, is_valid_inverted_return, peak_abs, prepare_send_block,
    prepare_send_block_in_place, recover_return_block, recover_return_block_in_place,
    signed_ping_correlation, wave_auto_slice_transients, wave_fade_in_out, wave_normalize_peak,
    wave_normalize_peak_to, wave_resample_scale, wave_reverse_in_place, wave_trim_in_place,
    wave_trim_range, CompDetectorMode, DuckerMode, FadeCurve, FxParams, FxProcessor, ModDest,
    ModEvalOutput, ModMatrixGrid, ModSource, ModSourcesInput, Prophet6HandoffFade, ResampleQuality,
    ReverbAlgo, SaturatorMode, SidechainCycleError, SidechainGraph, SidechainNode, StudioCompFx,
    StudioDuckerFx, StudioEqFx, StudioFxInstance, StudioFxKind, StudioMultiDelayFx,
    StudioMultiReverbFx, StudioSaturatorFx, TailState, BLOCK_FRAMES, F32_EXP_MASK,
    MOD_FX_PARAM_COUNT, P6_HANDOFF_SAMPLES, P6_LAG_SAMPLES, P6_RETURN_GAIN, P6_SEND_GAIN,
    SAMPLE_RATE_F32, SIDECHAIN_NODE_COUNT, WAVE_MAX_AUTO_SLICES, WAVE_NORMALIZE_TARGET_PEAK,
};

fn is_strictly_clean(x: f32) -> bool {
    let bits = x.to_bits();
    let exp = bits & F32_EXP_MASK;
    if exp == F32_EXP_MASK {
        return false; // qNaN, sNaN, +/-Inf
    }
    if exp == 0 && (bits & 0x007F_FFFF) != 0 {
        return false; // subnormal
    }
    true
}

fn assert_slice_clean(buf: &[f32]) {
    for (idx, &s) in buf.iter().enumerate() {
        assert!(
            is_strictly_clean(s),
            "dirty float at index {idx}: bits={:#010x}",
            s.to_bits()
        );
    }
}

fn adversarial_block() -> [f32; BLOCK_FRAMES] {
    let qnan = f32::from_bits(0x7FC0_0001);
    let snan = f32::from_bits(0x7F80_0001);
    let sub_pos = f32::from_bits(0x0000_0001);
    let sub_neg = f32::from_bits(0x8000_0001);

    let mut buf = [0.0f32; BLOCK_FRAMES];
    for (i, slot) in buf.iter_mut().enumerate() {
        *slot = match i % 8 {
            0 => qnan,
            1 => snan,
            2 => f32::INFINITY,
            3 => f32::NEG_INFINITY,
            4 => sub_pos,
            5 => sub_neg,
            6 => 0.45 * (TAU * 440.0 * (i as f32) / SAMPLE_RATE_F32).sin(),
            _ => -0.35 * (TAU * 880.0 * (i as f32) / SAMPLE_RATE_F32).cos(),
        };
    }
    buf
}

// ---------------------------------------------------------------------------
// 1. All 6 Studio FX: Functional DSP + Adversarial NaN/Inf/Subnormals + TailState
// ---------------------------------------------------------------------------

#[test]
fn studio_eq_fft_32_bin_peak_accuracy_and_parametric_band_response() {
    // 1. Silence produces strictly 0.0 across all 32 FFT bins.
    let zero_spec = compute_spectrum_32(&[0.0f32; 64]);
    assert_slice_clean(&zero_spec);
    for &b in &zero_spec {
        assert_eq!(b, 0.0);
    }

    // 2. Pure sine/cosine tones at exact FFT bins k = 4, 8, 16, 24 peak strictly at bin k.
    for target_bin in [4usize, 8, 16, 24] {
        let mut tone = [0.0f32; 64];
        for (n, slot) in tone.iter_mut().enumerate() {
            *slot = (TAU * (target_bin as f32) * (n as f32) / 64.0).sin();
        }
        let spec = StudioEqFx::compute_spectrum_32(&tone);
        assert_slice_clean(&spec);

        let mut argmax = 0usize;
        let mut max_val = -1.0f32;
        for (k, &v) in spec.iter().enumerate() {
            assert!((0.0..=1.0).contains(&v));
            if v > max_val {
                max_val = v;
                argmax = k;
            }
        }
        assert_eq!(
            argmax, target_bin,
            "FFT peak bin mismatch for k={target_bin}: got bin {argmax} (val={max_val})"
        );
        assert!(
            spec[target_bin] > 0.90,
            "expected sharp peak > 0.90 at bin {target_bin}, got {}",
            spec[target_bin]
        );
        let far_bin = (target_bin + 12) % 32;
        assert!(
            spec[far_bin] < 0.30,
            "unexpected leakage at far bin {far_bin}: {}",
            spec[far_bin]
        );
    }

    // 3. StudioEqFx boosts low shelf (+12 dB @ 150 Hz) and cuts high shelf (-12 dB @ 6 kHz),
    // updating `last_spectrum()` cleanly.
    let mut eq = StudioEqFx::new_44k1();
    assert!(eq.set_band(0, 150.0, 12.0, 0.707));
    assert!(eq.set_band(3, 6_000.0, -12.0, 0.707));
    assert!(!eq.set_band(4, 1_000.0, 0.0, 1.0));

    let mut low_peak = 0.0f32;
    for blk in 0..16 {
        let mut l = [0.0f32; BLOCK_FRAMES];
        let mut r = [0.0f32; BLOCK_FRAMES];
        for i in 0..BLOCK_FRAMES {
            let n = (blk * BLOCK_FRAMES + i) as f32;
            let s = 0.25 * (TAU * 80.0 * n / SAMPLE_RATE_F32).sin();
            l[i] = s;
            r[i] = s;
        }
        eq.process_block(&mut l, &mut r);
        assert_slice_clean(&l);
        assert_slice_clean(&r);
        if blk >= 8 {
            low_peak = low_peak.max(peak_abs(&l));
        }
    }
    assert!(
        low_peak > 0.60,
        "LowShelf +12 dB boost too weak: {low_peak}"
    );

    eq.reset();
    let mut high_peak = 0.0f32;
    for blk in 0..16 {
        let mut l = [0.0f32; BLOCK_FRAMES];
        let mut r = [0.0f32; BLOCK_FRAMES];
        for i in 0..BLOCK_FRAMES {
            let n = (blk * BLOCK_FRAMES + i) as f32;
            let s = 0.50 * (TAU * 12_000.0 * n / SAMPLE_RATE_F32).sin();
            l[i] = s;
            r[i] = s;
        }
        eq.process_block(&mut l, &mut r);
        assert_slice_clean(&l);
        if blk >= 8 {
            high_peak = high_peak.max(peak_abs(&l));
        }
    }
    assert!(
        high_peak < 0.25,
        "HighShelf -12 dB cut too weak: {high_peak}"
    );
    assert_slice_clean(eq.last_spectrum());
}

#[test]
fn studio_comp_and_ducker_external_sidechain_and_modes_work_cleanly() {
    // 1. StudioCompFx external sidechain gain reduction (Peak and RMS detectors).
    for mode in [CompDetectorMode::Peak, CompDetectorMode::Rms] {
        let mut comp = StudioCompFx::new_44k1();
        comp.set_detector_mode(mode);
        comp.set_threshold_db(-24.0);
        comp.set_ratio(8.0);
        comp.set_attack_ms(1.0);
        comp.set_release_ms(80.0);
        comp.set_knee_db(0.0);
        comp.set_makeup_db(0.0);
        comp.set_mix(1.0);

        // Quiet main signal (-26 dBFS ~ 0.05) with silent external sidechain -> 0 dB GR.
        let silent_sc = [0.0f32; BLOCK_FRAMES];
        let mut l_quiet = [0.05f32; BLOCK_FRAMES];
        let mut r_quiet = [0.05f32; BLOCK_FRAMES];
        comp.process_block_sidechain(&mut l_quiet, &mut r_quiet, &silent_sc, &silent_sc);
        assert_slice_clean(&l_quiet);
        assert_eq!(comp.gain_reduction_db(), 0.0);
        assert!((l_quiet[BLOCK_FRAMES - 1] - 0.05).abs() < 1e-4);

        // Loud external sidechain key (0.85 ~ -1.4 dBFS) MUST compress the quiet main signal!
        let loud_sc = [0.85f32; BLOCK_FRAMES];
        let mut l_ducked = [0.05f32; BLOCK_FRAMES];
        let mut r_last = 0.05f32;
        for _ in 0..10 {
            l_ducked = [0.05f32; BLOCK_FRAMES];
            let mut r_ducked = [0.05f32; BLOCK_FRAMES];
            comp.process_block_sidechain(&mut l_ducked, &mut r_ducked, &loud_sc, &loud_sc);
            assert_slice_clean(&l_ducked);
            assert_slice_clean(&r_ducked);
            r_last = r_ducked[BLOCK_FRAMES - 1];
        }
        assert!(
            comp.gain_reduction_db() > 10.0,
            "mode {:?} expected > 10 dB external sidechain GR, got {}",
            mode,
            comp.gain_reduction_db()
        );
        assert!(comp.gain_change_db() < -10.0);
        assert!(
            l_ducked[BLOCK_FRAMES - 1] < 0.02 && r_last < 0.02,
            "expected main signal attenuated by external SC, got l={} r={}",
            l_ducked[BLOCK_FRAMES - 1],
            r_last
        );
    }

    // 2. StudioDuckerFx: BeatSync downbeat duck + Sidechain external key duck.
    let mut ducker = StudioDuckerFx::new_44k1();
    ducker.set_mode(DuckerMode::BeatSync);
    ducker.set_bpm(128.0);
    ducker.set_division(1.0);
    ducker.set_depth(0.9);
    ducker.set_attack_ms(1.0);
    ducker.set_release_ms(80.0);
    ducker.sync_beat_phase(0.0);

    let mut min_beat_sample = 1.0f32;
    for _ in 0..8 {
        let mut l = [0.8f32; BLOCK_FRAMES];
        let mut r = [0.8f32; BLOCK_FRAMES];
        ducker.process_block(&mut l, &mut r);
        assert_slice_clean(&l);
        for &s in &l {
            min_beat_sample = min_beat_sample.min(s);
        }
    }
    assert!(
        min_beat_sample < 0.35,
        "BeatSync ducker did not dip on downbeat: min={min_beat_sample}"
    );

    ducker.reset();
    ducker.set_mode(DuckerMode::Sidechain);
    ducker.set_threshold_db(-24.0);
    ducker.set_depth(0.95);
    ducker.set_attack_ms(1.0);
    let sc_hit = [0.9f32; BLOCK_FRAMES];
    let mut l_sc = [0.8f32; BLOCK_FRAMES];
    let mut r_sc_last = 0.8f32;
    for _ in 0..6 {
        l_sc = [0.8f32; BLOCK_FRAMES];
        let mut r_sc = [0.8f32; BLOCK_FRAMES];
        ducker.process_block_sidechain(&mut l_sc, &mut r_sc, &sc_hit, &sc_hit);
        assert_slice_clean(&l_sc);
        assert_slice_clean(&r_sc);
        r_sc_last = r_sc[BLOCK_FRAMES - 1];
    }
    assert!(
        ducker.gain_reduction_db() > 6.0 && l_sc[BLOCK_FRAMES - 1] < 0.40 && r_sc_last < 0.40,
        "Sidechain ducker failed: gr_db={} l={} r={}",
        ducker.gain_reduction_db(),
        l_sc[BLOCK_FRAMES - 1],
        r_sc_last
    );
}

#[test]
fn studio_multi_delay_reverb_and_saturator_shapes_and_tails_work_cleanly() {
    // 1. StudioMultiDelayFx emits delayed ping-pong echoes on silent blocks.
    let mut delay = StudioMultiDelayFx::new_44k1();
    delay.set_params(FxParams([0.05, 0.45, 0.85, 0.8, 0.1, 0.8]));
    let mut imp_l = [0.0f32; BLOCK_FRAMES];
    let mut imp_r = [0.0f32; BLOCK_FRAMES];
    imp_l[0] = 0.9;
    delay.process_block(&mut imp_l, &mut imp_r);
    assert_slice_clean(&imp_l);
    assert_slice_clean(&imp_r);

    let mut saw_r_pingpong = false;
    for _ in 0..200 {
        let mut sl = [0.0f32; BLOCK_FRAMES];
        let mut sr = [0.0f32; BLOCK_FRAMES];
        delay.process_block(&mut sl, &mut sr);
        assert_slice_clean(&sl);
        assert_slice_clean(&sr);
        if peak_abs(&sr) > 1e-3 {
            saw_r_pingpong = true;
            break;
        }
    }
    assert!(
        saw_r_pingpong,
        "StudioMultiDelayFx produced no ping-pong echo"
    );

    // 2. StudioMultiReverbFx works across Room, Plate, Hall and emits FDN tail energy.
    for algo in [ReverbAlgo::Room, ReverbAlgo::Plate, ReverbAlgo::Hall] {
        let mut rev = StudioMultiReverbFx::new_44k1();
        rev.set_algorithm(algo);
        assert_eq!(rev.algorithm(), algo);
        let mut l = [0.0f32; BLOCK_FRAMES];
        let mut r = [0.0f32; BLOCK_FRAMES];
        l[0] = 0.85;
        r[0] = 0.85;
        rev.process_block(&mut l, &mut r);
        assert_slice_clean(&l);
        assert_slice_clean(&r);

        let mut tail_peak = 0.0f32;
        for _ in 0..80 {
            let mut sl = [0.0f32; BLOCK_FRAMES];
            let mut sr = [0.0f32; BLOCK_FRAMES];
            rev.process_block(&mut sl, &mut sr);
            assert_slice_clean(&sl);
            assert_slice_clean(&sr);
            tail_peak = tail_peak.max(peak_abs(&sl)).max(peak_abs(&sr));
        }
        assert!(
            tail_peak > 1e-3,
            "StudioMultiReverbFx ({algo:?}) emitted no tail energy"
        );
    }

    // 3. StudioSaturatorFx bounded across Tape, Tube, Foldback even under hot +/-12.0 input.
    for mode in [
        SaturatorMode::Tape,
        SaturatorMode::Tube,
        SaturatorMode::Foldback,
    ] {
        let mut sat = StudioSaturatorFx::new_44k1();
        sat.set_params(FxParams([1.0, 0.5, 0.9, 0.3, 0.67, 1.0]));
        sat.set_mode(mode);
        assert_eq!(sat.mode(), mode);

        let mut l = [0.0f32; BLOCK_FRAMES];
        let mut r = [0.0f32; BLOCK_FRAMES];
        for i in 0..BLOCK_FRAMES {
            let s = 12.0 * (TAU * 220.0 * (i as f32) / SAMPLE_RATE_F32).sin();
            l[i] = s;
            r[i] = -s;
        }
        sat.process_block(&mut l, &mut r);
        assert_slice_clean(&l);
        assert_slice_clean(&r);
        assert!(
            peak_abs(&l) <= 2.5 && peak_abs(&r) <= 2.5,
            "StudioSaturatorFx ({mode:?}) exploded on hot input: peak={}",
            peak_abs(&l)
        );
    }
}

#[test]
fn all_six_studio_fx_scrub_adversarial_nan_inf_subnormals_and_sleep_deterministically() {
    assert_eq!(StudioFxKind::ALL.len(), 6);

    for kind in StudioFxKind::ALL {
        let mut fx = StudioFxInstance::new(kind);
        assert_eq!(fx.kind(), kind);
        assert_eq!(fx.tail_state(), TailState::Sleeping);

        // Adversarial parameter vector with NaN / +/-Inf must sanitize without panicking.
        fx.set_params(FxParams([
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::from_bits(0x0000_0001),
            -5.0,
            9.0,
        ]));

        // Configure bounded brisk params so decay finishes cleanly inside deterministic loop.
        let params = match kind {
            StudioFxKind::Eq => FxParams([0.8, 0.3, 0.7, 0.2, 0.5, 1.0]),
            StudioFxKind::Compressor => FxParams([0.3, 0.5, 0.05, 0.05, 0.2, 1.0]),
            StudioFxKind::Ducker => FxParams([0.7, 0.1, 0.1, 0.3, 0.8, 1.0]),
            StudioFxKind::MultiDelay => FxParams([0.04, 0.25, 0.7, 0.7, 0.15, 0.6]),
            StudioFxKind::MultiReverb => FxParams([0.05, 0.05, 0.6, 0.1, 0.15, 0.5]),
            StudioFxKind::Saturator => FxParams([0.6, 0.5, 0.8, 0.2, 0.67, 1.0]),
        };
        fx.set_params(params);

        // 1. Sleeping FX receiving pure adversarial NaN/Inf/subnormals emits 0 dirty floats.
        let mut sleep_l = [0.0f32; BLOCK_FRAMES];
        let mut sleep_r = [0.0f32; BLOCK_FRAMES];
        sleep_l[0] = f32::from_bits(0x7FC0_0001);
        sleep_l[1] = f32::from_bits(0x7F80_0001);
        sleep_r[2] = f32::INFINITY;
        sleep_r[3] = f32::NEG_INFINITY;
        sleep_r[4] = f32::from_bits(0x0000_0001);
        fx.process_block(&mut sleep_l, &mut sleep_r);
        assert_slice_clean(&sleep_l);
        assert_slice_clean(&sleep_r);
        assert_eq!(fx.tail_state(), TailState::Sleeping);

        // 2. Active burst with mixed qNaN, sNaN, +/-Inf, subnormals, and audio (plus dirty SC).
        let mut act_l = adversarial_block();
        let mut act_r = adversarial_block();
        let dirty_sc = adversarial_block();
        fx.process_block_sidechain(&mut act_l, &mut act_r, &dirty_sc, &dirty_sc);
        assert_slice_clean(&act_l);
        assert_slice_clean(&act_r);
        assert_eq!(fx.tail_state(), TailState::Active);

        // 3. Feed silent blocks until deterministic transition to TailState::Sleeping.
        let mut blocks = 0u32;
        while !fx.tail_state().is_sleeping() && blocks < 6_000 {
            let mut sl = [0.0f32; BLOCK_FRAMES];
            let mut sr = [0.0f32; BLOCK_FRAMES];
            fx.process_block(&mut sl, &mut sr);
            assert_slice_clean(&sl);
            assert_slice_clean(&sr);
            blocks += 1;
        }
        assert_eq!(
            fx.tail_state(),
            TailState::Sleeping,
            "Studio FX {kind:?} failed to sleep within {blocks} blocks"
        );
    }
}

// ---------------------------------------------------------------------------
// 2. SidechainGraph: Valid Multi-Hop DAG + Cycle Rejection Without Corruption
// ---------------------------------------------------------------------------

#[test]
fn sidechain_graph_accepts_multi_hop_dag_and_rejects_self_2hop_and_4hop_cycles_atomically() {
    assert_eq!(SIDECHAIN_NODE_COUNT, 277);

    // Bijection check over every addressable node index 0..277.
    for idx in 0..SIDECHAIN_NODE_COUNT {
        let node = SidechainNode::from_index(idx);
        assert!(node.is_some(), "missing node for index {idx}");
        if let Some(n) = node {
            assert_eq!(n.index(), idx);
        }
    }
    assert_eq!(SidechainNode::from_index(SIDECHAIN_NODE_COUNT), None);

    let t0 = SidechainNode::Track {
        rack: RackId::from_const(0),
        track: TrackId::from_const(0),
    };
    let t1 = SidechainNode::Track {
        rack: RackId::from_const(0),
        track: TrackId::from_const(1),
    };
    let r0 = SidechainNode::Rack(RackId::from_const(0));
    let send_a = SidechainNode::Send(SendBusId::from_const(0));
    let master = SidechainNode::Master;

    let mut graph = SidechainGraph::new();
    assert_eq!(graph.edge_count(), 0);
    assert!(graph.is_acyclic());

    // Valid 4-edge chain + diamond branch: t0 -> t1 -> r0 -> send_a -> master, plus t0 -> r0.
    assert_eq!(graph.connect(t0, t1), Ok(()));
    assert_eq!(graph.connect(t1, r0), Ok(()));
    assert_eq!(graph.connect(r0, send_a), Ok(()));
    assert_eq!(graph.connect(send_a, master), Ok(()));
    assert_eq!(graph.connect(t0, r0), Ok(()));
    // Idempotent duplicate edge does not increment edge_count.
    assert_eq!(graph.connect(t0, t1), Ok(()));
    assert_eq!(graph.edge_count(), 5);
    assert!(graph.is_acyclic());

    let mut srcs = [SidechainNode::Master; 4];
    let n_srcs = graph.sources_for(r0, &mut srcs);
    assert_eq!(n_srcs, 2);
    assert!(srcs[..n_srcs].contains(&t0));
    assert!(srcs[..n_srcs].contains(&t1));

    // Snapshot graph before adversarial cycle attempts to prove 0 corruption on rejection!
    let snapshot = graph.clone();

    // 1. Self-loop rejected atomically.
    assert_eq!(
        graph.connect(t0, t0),
        Err(SidechainCycleError::SelfLoop(t0))
    );
    assert_eq!(
        graph.connect(master, master),
        Err(SidechainCycleError::SelfLoop(master))
    );
    assert_eq!(graph, snapshot);

    // 2. 2-hop cycle (t1 -> t0 closes t0 -> t1 -> t0) rejected atomically.
    assert_eq!(
        graph.connect(t1, t0),
        Err(SidechainCycleError::CycleDetected { src: t1, dst: t0 })
    );
    assert_eq!(graph, snapshot);

    // 3. 4-hop cycle (send_a -> t0 closes t0 -> t1 -> r0 -> send_a -> t0) rejected atomically!
    assert_eq!(
        graph.connect(send_a, t0),
        Err(SidechainCycleError::CycleDetected {
            src: send_a,
            dst: t0,
        })
    );
    // 5-hop cycle (master -> t0) rejected atomically!
    assert_eq!(
        graph.connect(master, t0),
        Err(SidechainCycleError::CycleDetected {
            src: master,
            dst: t0,
        })
    );
    assert_eq!(graph, snapshot);
    assert!(graph.is_acyclic());
    assert_eq!(graph.edge_count(), 5);

    // Breaking the chain (disconnect r0 -> send_a) subsequently allows send_a -> t0 cleanly!
    assert!(graph.disconnect(r0, send_a));
    assert_eq!(graph.connect(send_a, t0), Ok(()));
    assert!(graph.is_acyclic());
    assert_eq!(graph.edge_count(), 5);
}

// ---------------------------------------------------------------------------
// 3. Sparse 2D ModMatrixGrid: Inactive Skip + Clamped NaN-Free Modulation
// ---------------------------------------------------------------------------

#[test]
fn sparse_2d_mod_matrix_skips_inactive_slots_and_clamps_active_routes_nan_free() {
    let mut grid = ModMatrixGrid::new();
    let r0 = RackId::from_const(0);
    let r15 = RackId::from_const(15);
    let t0 = TrackId::from_const(0);
    let t15 = TrackId::from_const(15);

    assert_eq!(grid.total_active_slots(), 0);
    assert_eq!(grid.active_mask(r0, t0), 0);

    // Configure disabled slot and zero-depth slot -> active_mask MUST remain 0.
    assert!(grid.set_slot(r0, t0, 0, ModSource::Lfo1, ModDest::Pitch, 0.8, false));
    assert!(grid.set_slot(r0, t0, 1, ModSource::Lfo2, ModDest::Cutoff, 0.0, true));
    assert!(!grid.set_slot(r0, t0, 16, ModSource::Lfo1, ModDest::Pitch, 0.5, true));
    assert_eq!(grid.active_mask(r0, t0), 0);
    assert_eq!(grid.total_active_slots(), 0);

    // Even with adversarial NaN/Inf inputs, inactive mask == 0 fast-paths to ModEvalOutput::ZERO!
    let dirty_inputs = ModSourcesInput {
        lfo1: f32::NAN,
        lfo2: f32::INFINITY,
        ahdsr: f32::NEG_INFINITY,
        velocity: f32::from_bits(0x0000_0001),
        touch_strip: 99.0,
        macro1: -99.0,
        macro2: f32::from_bits(0x7F80_0001),
        macro3: f32::NAN,
        pitch_bend: 0.0,
        motion: 0.0,
        ribbon: 0.0,
    };
    assert_eq!(
        grid.evaluate_track(r0, t0, &dirty_inputs),
        ModEvalOutput::ZERO
    );

    // Activate sparse slots across Pitch, Cutoff, and FxParam on (R0, T0) and (R15, T15).
    assert!(grid.set_slot(r0, t0, 2, ModSource::Lfo1, ModDest::Pitch, 0.5, true));
    assert!(grid.set_slot(r0, t0, 5, ModSource::Velocity, ModDest::Pitch, 0.75, true));
    assert!(grid.set_slot(r0, t0, 7, ModSource::Ahdsr, ModDest::Cutoff, -0.6, true));
    assert!(grid.set_slot(
        r0,
        t0,
        12,
        ModSource::TouchStrip,
        ModDest::FxParam(4),
        0.8,
        true
    ));
    assert!(grid.set_slot(
        r0,
        t0,
        15,
        ModSource::Macro1,
        ModDest::FxParam(99), // out-of-range FxParam index must be ignored cleanly
        1.0,
        true
    ));
    assert!(grid.set_slot(
        r15,
        t15,
        3,
        ModSource::Macro2,
        ModDest::FxParam(17),
        -0.5,
        true
    ));

    let expected_mask = (1u16 << 2) | (1u16 << 5) | (1u16 << 7) | (1u16 << 12) | (1u16 << 15);
    assert_eq!(grid.active_mask(r0, t0), expected_mask);
    assert_eq!(grid.active_mask(r15, t15), 1u16 << 3);
    assert_eq!(grid.total_active_slots(), 6);

    // Evaluate clean inputs: Pitch = 0.8*0.5 + 1.0*0.75 = 1.15 -> clamped to +1.0;
    // Cutoff = 0.5 * -0.6 = -0.3; FxParam(4) = 0.5 * 0.8 = 0.4.
    let clean_in = ModSourcesInput {
        lfo1: 0.8,
        lfo2: -0.4,
        ahdsr: 0.5,
        velocity: 1.0,
        touch_strip: 0.5,
        macro1: 0.9,
        macro2: 0.6,
        macro3: 0.25,
        pitch_bend: 0.0,
        motion: 0.0,
        ribbon: 0.0,
    };
    let out_r0 = grid.evaluate_track(r0, t0, &clean_in);
    assert!((out_r0.pitch - 1.0).abs() < 1e-6);
    assert!((out_r0.cutoff - (-0.3)).abs() < 1e-6);
    assert!((out_r0.get(ModDest::FxParam(4)) - 0.4).abs() < 1e-6);
    assert_eq!(out_r0.get(ModDest::FxParam(99)), 0.0);

    // Cross-rack isolation: (R15, T15) unaffected by (R0, T0) slots.
    let out_r15 = grid.evaluate_track(r15, t15, &clean_in);
    assert_eq!(out_r15.pitch, 0.0);
    assert_eq!(out_r15.cutoff, 0.0);
    assert!((out_r15.fx_params[MOD_FX_PARAM_COUNT - 1] - (-0.3)).abs() < 1e-6);

    // Adversarial NaN/Inf/subnormal inputs & depths stay strictly finite and in [-1.0, 1.0].
    assert!(grid.set_slot(r0, t0, 9, ModSource::Lfo2, ModDest::Cutoff, f32::NAN, true));
    let out_dirty = grid.evaluate_track(r0, t0, &dirty_inputs);
    for val in [
        out_dirty.pitch,
        out_dirty.cutoff,
        out_dirty.resonance,
        out_dirty.level,
        out_dirty.pan,
        out_dirty.send_a,
        out_dirty.send_b,
    ]
    .into_iter()
    .chain(out_dirty.fx_params)
    {
        assert!(is_strictly_clean(val));
        assert!((-1.0..=1.0).contains(&val));
    }
}

// ---------------------------------------------------------------------------
// 4. Prophet-6 (`RED-01`): 0.5f Send, -2.1672f Return, Signed 36-Smp Ping & 256-Smp Fade
// ---------------------------------------------------------------------------

#[test]
fn prophet6_conditioning_strictly_signed_36_sample_ping_and_256_sample_handoff_fade() {
    assert!((P6_SEND_GAIN - 0.5).abs() < 1e-7);
    assert!((P6_RETURN_GAIN - 2.1672).abs() < 1e-6);
    assert_eq!(P6_LAG_SAMPLES, 36);
    assert_eq!(P6_HANDOFF_SAMPLES, 256);

    // 1. Send (0.5f, clamped [-1, 1], NaN-scrubbed) and Return (-2.1672f 180 deg invert, NaN-scrubbed).
    let src = [
        1.0f32,
        -0.5,
        3.0, // 3.0 * 0.5 = 1.5 -> clamped to 1.0
        f32::from_bits(0x7FC0_0001),
        f32::INFINITY,
        f32::from_bits(0x0000_0001),
    ];
    let mut send = [0.0f32; 6];
    prepare_send_block(&src, &mut send);
    assert_slice_clean(&send);
    assert!((send[0] - 0.5).abs() < 1e-6);
    assert!((send[1] + 0.25).abs() < 1e-6);
    assert!((send[2] - 1.0).abs() < 1e-6);
    assert_eq!(send[3].to_bits(), 0);
    assert_eq!(send[4].to_bits(), 0);
    assert_eq!(send[5].to_bits(), 0);

    let mut send_ip = src;
    prepare_send_block_in_place(&mut send_ip);
    assert_eq!(send_ip, send);

    let mut ret = [0.0f32; 6];
    recover_return_block(&src, &mut ret);
    assert_slice_clean(&ret);
    assert!((ret[0] - (-2.1672)).abs() < 1e-5);
    assert!((ret[1] - (0.5 * 2.1672)).abs() < 1e-5);
    assert_eq!(ret[3].to_bits(), 0);
    assert_eq!(ret[4].to_bits(), 0);
    assert_eq!(ret[5].to_bits(), 0);

    let mut ret_ip = src;
    recover_return_block_in_place(&mut ret_ip);
    assert_eq!(ret_ip, ret);

    // 2. Strictly signed ping correlation (RED-01: NEVER abs()!).
    // Synthesize a broadband deterministic PRBS/chirp ping signal (256 samples).
    let mut ping_send = [0.0f32; 256];
    let mut lfsr: u32 = 0xACE1_u32;
    for slot in &mut ping_send {
        let bit = ((lfsr) ^ (lfsr >> 2) ^ (lfsr >> 3) ^ (lfsr >> 5)) & 1;
        lfsr = (lfsr >> 1) | (bit << 15);
        *slot = if (lfsr & 1) == 0 { 0.65 } else { -0.65 };
    }

    // Authentic hardware return: 180 deg inverted, attenuated, delayed by EXACTLY 36 samples.
    let mut inverted_return = [0.0f32; 320];
    let analog_loss = -1.0 / (P6_SEND_GAIN * P6_RETURN_GAIN);
    for i in 0..ping_send.len() {
        inverted_return[i + P6_LAG_SAMPLES] = ping_send[i] * P6_SEND_GAIN * analog_loss;
    }

    let (lag_inv, corr_inv) = signed_ping_correlation(&ping_send, &inverted_return, 96);
    assert_eq!(lag_inv, P6_LAG_SAMPLES);
    assert!(
        corr_inv < -0.95,
        "expected strong negative signed correlation, got {corr_inv}"
    );
    assert!(is_valid_inverted_return(lag_inv, corr_inv));

    // Positive (non-inverted) fake return at lag 36 MUST yield positive correlation and be REJECTED!
    let mut positive_fake_return = [0.0f32; 320];
    for i in 0..ping_send.len() {
        positive_fake_return[i + P6_LAG_SAMPLES] = ping_send[i] * 0.45;
    }
    let (lag_pos, corr_pos) = signed_ping_correlation(&ping_send, &positive_fake_return, 96);
    assert_eq!(lag_pos, P6_LAG_SAMPLES);
    assert!(
        corr_pos > 0.95,
        "expected positive correlation on non-inverted return (no abs()!), got {corr_pos}"
    );
    assert!(!is_valid_inverted_return(lag_pos, corr_pos));

    // Empty & silent inputs never divide by zero or return NaN.
    assert_eq!(signed_ping_correlation(&[], &inverted_return, 64), (0, 0.0));
    assert_eq!(
        signed_ping_correlation(&[0.0; 64], &[0.0; 128], 64),
        (0, 0.0)
    );

    // 3. 256-sample Prophet6HandoffFade constant-power verification.
    let mut fade = Prophet6HandoffFade::new();
    assert_eq!(fade.length_samples(), P6_HANDOFF_SAMPLES);
    assert!(!fade.is_active());

    fade.trigger_handoff();
    assert!(fade.is_active());
    assert_eq!(fade.remaining_samples(), P6_HANDOFF_SAMPLES);

    let mut probe = fade;
    let mut prev_out = 1.0f32;
    let mut prev_in = 0.0f32;
    for step in 0..P6_HANDOFF_SAMPLES {
        let (g_out, g_in) = probe.next_gains();
        let power = g_out * g_out + g_in * g_in;
        assert!(
            (power - 1.0).abs() < 1e-4,
            "handoff sample {step} violated constant power: g_out={g_out} g_in={g_in} power={power}"
        );
        assert!(g_out <= prev_out + 1e-6);
        assert!(g_in >= prev_in - 1e-6);
        assert!((g_out - prev_out).abs() < 0.02);
        assert!((g_in - prev_in).abs() < 0.02);
        prev_out = g_out;
        prev_in = g_in;
    }
    assert!(!probe.is_active());
    assert_eq!(probe.remaining_samples(), 0);
    assert_eq!(probe.next_gains(), (0.0, 1.0));

    // Process 4 blocks (4 * 64 = 256 samples) with NaN injection on outgoing signal.
    let mut blocks = 0usize;
    let mut from_l = [1.0f32; BLOCK_FRAMES];
    let from_r = [1.0f32; BLOCK_FRAMES];
    let to_l = [0.5f32; BLOCK_FRAMES];
    let to_r = [0.5f32; BLOCK_FRAMES];
    from_l[13] = f32::NAN;
    while fade.is_active() {
        let mut out_l = [0.0f32; BLOCK_FRAMES];
        let mut out_r = [0.0f32; BLOCK_FRAMES];
        fade.process_block_stereo(&from_l, &from_r, &to_l, &to_r, &mut out_l, &mut out_r);
        assert_slice_clean(&out_l);
        assert_slice_clean(&out_r);
        blocks += 1;
    }
    assert_eq!(blocks, 4);
    assert!(!fade.is_active());
}

// ---------------------------------------------------------------------------
// 5. Wave Edit Kernels: Trim, Normalize, Fade, Reverse, Auto-Slice, Resample
// ---------------------------------------------------------------------------

#[test]
fn wave_edit_kernels_trim_normalize_fade_reverse_auto_slice_and_resample_work_safely() {
    // 1. wave_trim_range & wave_trim_in_place
    let src = [0.1f32, 0.2, f32::NAN, 0.4, 0.5, 0.6];
    let mut trimmed = [0.0f32; 4];
    let n = wave_trim_range(&src, 1, 5, &mut trimmed);
    assert_eq!(n, 4);
    assert_slice_clean(&trimmed);
    assert!((trimmed[0] - 0.2).abs() < 1e-6);
    assert_eq!(trimmed[1], 0.0); // scrubbed NaN
    assert!((trimmed[2] - 0.4).abs() < 1e-6);
    assert!((trimmed[3] - 0.5).abs() < 1e-6);
    assert_eq!(wave_trim_range(&src, 4, 4, &mut trimmed), 0);
    assert_eq!(wave_trim_range(&src, 99, 120, &mut trimmed), 0);

    let mut ip_buf = [0.1f32, 0.2, 0.3, 0.4, 0.5];
    assert_eq!(wave_trim_in_place(&mut ip_buf, 2, 4), 2);
    assert!((ip_buf[0] - 0.3).abs() < 1e-6);
    assert!((ip_buf[1] - 0.4).abs() < 1e-6);
    assert_eq!(ip_buf[2..], [0.0, 0.0, 0.0]);

    // 2. wave_normalize_peak: normal signal, all-zero silence safety, and dirty-only safety.
    let mut quiet = [0.0f32, 0.1, -0.25, 0.15, f32::NAN];
    let gain = wave_normalize_peak(&mut quiet);
    assert_slice_clean(&quiet);
    assert!((gain - (WAVE_NORMALIZE_TARGET_PEAK / 0.25)).abs() < 1e-4);
    assert!((peak_abs(&quiet) - WAVE_NORMALIZE_TARGET_PEAK).abs() < 1e-5);

    let mut silence = [0.0f32; 128];
    assert_eq!(wave_normalize_peak(&mut silence), 0.0);
    assert_slice_clean(&silence);
    assert_eq!(peak_abs(&silence), 0.0);

    let mut dirty_only = [
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::from_bits(1),
    ];
    assert_eq!(wave_normalize_peak_to(&mut dirty_only, 0.9), 0.0);
    assert_slice_clean(&dirty_only);
    assert_eq!(peak_abs(&dirty_only), 0.0);

    // 3. wave_fade_in_out (Linear and EqualPower, including overlapping fades).
    for curve in [FadeCurve::Linear, FadeCurve::EqualPower] {
        let mut ramp = [1.0f32; 64];
        wave_fade_in_out(&mut ramp, 16, 16, curve);
        assert_slice_clean(&ramp);
        assert_eq!(ramp[0], 0.0);
        assert_eq!(ramp[63], 0.0);
        assert!((ramp[32] - 1.0).abs() < 1e-6);
        assert!(ramp[8] > 0.2 && ramp[8] < 0.95);

        let mut overlap = [1.0f32; 16];
        wave_fade_in_out(&mut overlap, 20, 20, curve);
        assert_slice_clean(&overlap);
        assert_eq!(overlap[0], 0.0);
        assert_eq!(overlap[15], 0.0);
    }

    // 4. wave_reverse_in_place (with dirty float scrubbing).
    let mut rev = [0.1f32, 0.2, f32::INFINITY, 0.4, 0.5];
    wave_reverse_in_place(&mut rev);
    assert_slice_clean(&rev);
    assert!((rev[0] - 0.5).abs() < 1e-6);
    assert!((rev[1] - 0.4).abs() < 1e-6);
    assert_eq!(rev[2], 0.0);
    assert!((rev[3] - 0.2).abs() < 1e-6);
    assert!((rev[4] - 0.1).abs() < 1e-6);

    // 5. wave_auto_slice_transients: inject 4 crisp drum hits and verify clean detection.
    let mut drum_loop = vec![0.0f32; 4_096];
    let hit_starts = [256usize, 1_280, 2_304, 3_328];
    for &start in &hit_starts {
        for offset in 0..320usize {
            let env = (-0.015_f32 * (offset as f32)).exp();
            let tone = (TAU * 180.0 * (offset as f32) / SAMPLE_RATE_F32).sin();
            drum_loop[start + offset] = 0.9 * env * (if offset < 8 { 1.0 } else { tone });
        }
    }
    let mut slices = [0usize; WAVE_MAX_AUTO_SLICES];
    let detected = wave_auto_slice_transients(&drum_loop, 0.7, &mut slices);
    assert_eq!(
        detected,
        hit_starts.len(),
        "expected 4 drum hits, detected {detected}: {:?}",
        &slices[..detected]
    );
    for (idx, (&expected, &actual)) in hit_starts.iter().zip(slices[..detected].iter()).enumerate()
    {
        let diff = actual.abs_diff(expected);
        assert!(
            diff <= 128,
            "slice {idx} onset {actual} too far from injected hit {expected} (diff={diff})"
        );
        if idx > 0 {
            assert!(
                slices[idx] > slices[idx - 1],
                "slices must be strictly ascending"
            );
        }
    }

    // Silent buffer returns 0 slices cleanly.
    assert_eq!(
        wave_auto_slice_transients(&[0.0f32; 2048], 0.8, &mut slices),
        0
    );

    // 6. wave_resample_scale (Hermite and Linear at 2.0x, 0.5x, 1.0x, plus invalid ratios).
    let mut ramp_src = [0.0f32; 128];
    for (i, s) in ramp_src.iter_mut().enumerate() {
        *s = (i as f32) / 128.0;
    }

    for quality in [ResampleQuality::Hermite, ResampleQuality::Linear] {
        // 2x speedup (+12 st) -> 64 output frames.
        let mut fast = [0.0f32; 128];
        let n_fast = wave_resample_scale(&ramp_src, &mut fast, 2.0, quality);
        assert_eq!(n_fast, 64);
        assert_slice_clean(&fast[..n_fast]);
        assert!((fast[10] - (20.0 / 128.0)).abs() < 2e-3);

        // 0.5x slowdown (-12 st) -> 256 output frames.
        let mut slow = [0.0f32; 256];
        let n_slow = wave_resample_scale(&ramp_src, &mut slow, 0.5, quality);
        assert_eq!(n_slow, 256);
        assert_slice_clean(&slow[..n_slow]);
        assert!((slow[20] - (10.0 / 128.0)).abs() < 2e-3);

        // Invalid ratios (<= 0, NaN, Inf) return 0 and zero dst safely.
        let mut invalid_dst = [1.0f32; 32];
        for bad_ratio in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert_eq!(
                wave_resample_scale(&ramp_src, &mut invalid_dst, bad_ratio, quality),
                0
            );
            assert_eq!(invalid_dst, [0.0f32; 32]);
        }
    }
}
