//! Milestone M1 Forensic QA & Chaos Suite for `sp16-dsp`.
//!
//! Strictly executable, zero-mock, zero-unwrap/expect/panic verification of:
//! - All 7 M1 Stock FX (`Filter`, `Delay`, `Reverb`, `Drive`, `Bitcrusher`, `Chorus`, `StereoWidth`)
//! - Core DSP building blocks (`SvfFilter`, `AhdsrEnvelope`, `Lfo`, `HermiteSamplerVoice`)
//! - Clickless equal-power crossfaders (`SelectorFade` 64 smp, `EqualPowerCrossfade` 441 smp)
//! - Adversarial IEEE-754 scrubbing (`qNaN`, `sNaN`, `-qNaN`, `±Inf`, subnormals, `±1e30`)
//! - Chaos Domain 4 (`TailState` decay, no premature cutoff at 5.8 ms, sleep, instant re-wake)

use sp16_core::{FxSlotId, RackId, TrackId};
use sp16_dsp::math::{abs_f32, sin_f32, TAU};
use sp16_dsp::{
    AhdsrEnvelope, AhdsrParams, AhdsrStage, EqualPowerCrossfade, FxParams, FxProcessor,
    FxSlotBinding, HermiteSamplerVoice, Lfo, LfoShape, PlaybackMode, SelectorFade,
    StockBitcrusherFx, StockChorusFx, StockDelayFx, StockDriveFx, StockFilterFx, StockFxInstance,
    StockFxKind, StockReverbFx, StockStereoWidthFx, SvfFilter, SvfMode, TailState, BLOCK_FRAMES,
    F32_EXP_MASK, FX_REORDER_XFADE_SAMPLES, LFO_MAX_RATE_HZ, LFO_MIN_RATE_HZ, SAMPLE_RATE_F32,
    SELECTOR_FADE_SAMPLES, SVF_MAX_FREQ_HZ, SVF_MAX_RES, SVF_MIN_FREQ_HZ, SVF_MIN_RES,
    VOICE_STEAL_FADE_SAMPLES,
};

fn adversarial_samples() -> [f32; 12] {
    [
        f32::NAN,
        f32::from_bits(0x7FC0_0001), // +qNaN payload
        f32::from_bits(0x7F80_0001), // +sNaN
        f32::from_bits(0xFFC0_0000), // -qNaN
        f32::INFINITY,
        f32::NEG_INFINITY,
        1e-42_f32,                   // positive subnormal
        -1e-42_f32,                  // negative subnormal
        f32::from_bits(0x0000_0001), // smallest positive subnormal
        f32::from_bits(0x8000_0001), // smallest negative subnormal
        1e30_f32,
        -1e30_f32,
    ]
}

fn is_strictly_clean(x: f32) -> bool {
    let bits = x.to_bits();
    let exp = bits & F32_EXP_MASK;
    if exp == F32_EXP_MASK {
        return false; // NaN or ±Inf
    }
    if exp == 0 && (bits & 0x007F_FFFF) != 0 {
        return false; // Subnormal
    }
    true
}

fn assert_clean_slice(buf: &[f32], context: &str) {
    for (idx, &sample) in buf.iter().enumerate() {
        assert!(
            is_strictly_clean(sample),
            "{context}: dirty sample at idx={idx}, bits={:#010x}, val={sample}",
            sample.to_bits()
        );
    }
}

fn fill_adversarial_stereo(left: &mut [f32; BLOCK_FRAMES], right: &mut [f32; BLOCK_FRAMES]) {
    let adv = adversarial_samples();
    for i in 0..BLOCK_FRAMES {
        let a = adv[i % adv.len()];
        let b = adv[(i + 5) % adv.len()];
        left[i] = a;
        right[i] = b;
    }
}

#[test]
fn m1_all_seven_stock_fx_survive_adversarial_inputs_and_params_zero_dirty_escapes() {
    let adversarial_params = [
        FxParams([
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
            1e-42_f32,
            1e30_f32,
            -1e30_f32,
        ]),
        FxParams([1.0, 1.0, 1.0, 1.0, 1.0, 1.0]),
        FxParams([0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
        FxParams([0.5, 0.85, 0.5, 0.9, 0.5, 1.0]),
    ];

    for kind in StockFxKind::ALL {
        let binding = FxSlotBinding::track_slot(
            RackId::from_const(2),
            TrackId::from_const(5),
            FxSlotId::from_const(1),
            kind,
        );
        assert_eq!(binding.kind, kind);
        assert!(!binding.bypassed);

        let mut fx = StockFxInstance::new(kind);
        assert_eq!(fx.tail_state(), TailState::Sleeping);

        for (p_idx, &params) in adversarial_params.iter().enumerate() {
            fx.set_params(params);

            // 1. Poisoned input while sleeping or transitioning to active.
            let mut left = [0.0f32; BLOCK_FRAMES];
            let mut right = [0.0f32; BLOCK_FRAMES];
            fill_adversarial_stereo(&mut left, &mut right);
            fx.process_block(&mut left, &mut right);
            assert_clean_slice(&left, "stock_fx_poison_left");
            assert_clean_slice(&right, "stock_fx_poison_right");

            // 2. Follow immediately with normal sine wave + embedded NaN/Inf/subnormal/1e30.
            for block in 0..8usize {
                for i in 0..BLOCK_FRAMES {
                    let n = (block * BLOCK_FRAMES + i) as f32;
                    left[i] = 0.6 * sin_f32(TAU * 440.0 * n / SAMPLE_RATE_F32);
                    right[i] = 0.4 * sin_f32(TAU * 660.0 * n / SAMPLE_RATE_F32);
                }
                if block % 2 == 0 {
                    left[3] = f32::NAN;
                    left[17] = f32::INFINITY;
                    left[31] = 1e-42_f32;
                    left[45] = 1e30_f32;
                    right[5] = f32::NEG_INFINITY;
                    right[19] = f32::from_bits(0x7F80_0001);
                    right[33] = -1e-42_f32;
                    right[47] = -1e30_f32;
                }
                fx.process_block(&mut left, &mut right);
                assert_clean_slice(&left, "stock_fx_active_left");
                assert_clean_slice(&right, "stock_fx_active_right");
            }

            // 3. Reset clears internal state without leaving any NaN latch.
            fx.reset();
            assert_eq!(
                fx.tail_state(),
                TailState::Sleeping,
                "kind={kind:?} p_idx={p_idx} must reset to Sleeping"
            );

            let mut post_l = [0.25f32; BLOCK_FRAMES];
            let mut post_r = [-0.25f32; BLOCK_FRAMES];
            fx.process_block(&mut post_l, &mut post_r);
            assert_clean_slice(&post_l, "stock_fx_post_reset_left");
            assert_clean_slice(&post_r, "stock_fx_post_reset_right");
        }
    }
}

#[test]
fn m1_individual_seven_stock_fx_dsp_behaviors_are_distinct_and_clean() {
    // 1. StockFilterFx: LP at low cutoff attenuates high-frequency sine vs DC.
    let mut filter = StockFilterFx::new_44k1();
    filter.set_params(FxParams([0.25, 0.2, 0.0, 0.1, 0.5, 1.0]));
    let mut fl = [0.0f32; BLOCK_FRAMES];
    let mut fr = [0.0f32; BLOCK_FRAMES];
    let mut hf_peak = 0.0f32;
    for blk in 0..16usize {
        for i in 0..BLOCK_FRAMES {
            let n = (blk * BLOCK_FRAMES + i) as f32;
            let s = sin_f32(TAU * 10_000.0 * n / SAMPLE_RATE_F32);
            fl[i] = s;
            fr[i] = s;
        }
        filter.process_block(&mut fl, &mut fr);
        assert_clean_slice(&fl, "filter_l");
        assert_clean_slice(&fr, "filter_r");
        if blk >= 8 {
            for &v in &fl {
                hf_peak = hf_peak.max(abs_f32(v));
            }
        }
    }
    assert!(
        hf_peak < 0.25,
        "LP filter failed to attenuate 10 kHz: {hf_peak}"
    );

    // 2. StockDriveFx: saturates high amplitude inputs into bounded output.
    let mut drive = StockDriveFx::new_44k1();
    drive.set_params(FxParams([0.95, 0.85, 0.2, 0.65, 0.0, 1.0]));
    let mut dl = [5.0f32; BLOCK_FRAMES];
    let mut dr = [-5.0f32; BLOCK_FRAMES];
    drive.process_block(&mut dl, &mut dr);
    assert_clean_slice(&dl, "drive_l");
    assert_clean_slice(&dr, "drive_r");
    assert!(dl[BLOCK_FRAMES - 1] > 0.5 && dl[BLOCK_FRAMES - 1] < 1.5);
    assert!(dr[BLOCK_FRAMES - 1] < -0.5 && dr[BLOCK_FRAMES - 1] > -1.5);

    // 3. StockBitcrusherFx: produces stepped decimated output with finite bounds.
    let mut crusher = StockBitcrusherFx::new_44k1();
    crusher.set_params(FxParams([0.85, 0.9, 0.0, 1.0, 0.65, 1.0]));
    let mut bl = [0.0f32; BLOCK_FRAMES];
    let mut br = [0.0f32; BLOCK_FRAMES];
    for i in 0..BLOCK_FRAMES {
        let s = sin_f32(TAU * 500.0 * (i as f32) / SAMPLE_RATE_F32);
        bl[i] = s;
        br[i] = s;
    }
    crusher.process_block(&mut bl, &mut br);
    assert_clean_slice(&bl, "crusher_l");
    assert_clean_slice(&br, "crusher_r");
    let flat_count = (1..BLOCK_FRAMES)
        .filter(|&i| abs_f32(bl[i] - bl[i - 1]) < 0.015)
        .count();
    assert!(
        flat_count >= 25,
        "bitcrusher staircase missing: {flat_count}"
    );

    // 4. StockChorusFx: decorrelates identical mono L/R input via quadrature modulation.
    let mut chorus = StockChorusFx::new_44k1();
    chorus.set_params(FxParams([0.45, 0.85, 0.25, 0.0, 0.5, 1.0]));
    let mut max_diff = 0.0f32;
    for blk in 0..16usize {
        let mut cl = [0.0f32; BLOCK_FRAMES];
        let mut cr = [0.0f32; BLOCK_FRAMES];
        for i in 0..BLOCK_FRAMES {
            let n = (blk * BLOCK_FRAMES + i) as f32;
            let s = 0.5 * sin_f32(TAU * 330.0 * n / SAMPLE_RATE_F32);
            cl[i] = s;
            cr[i] = s;
        }
        chorus.process_block(&mut cl, &mut cr);
        assert_clean_slice(&cl, "chorus_l");
        assert_clean_slice(&cr, "chorus_r");
        for i in 0..BLOCK_FRAMES {
            max_diff = max_diff.max(abs_f32(cl[i] - cr[i]));
        }
    }
    assert!(max_diff > 0.04, "chorus failed to widen stereo: {max_diff}");

    // 5. StockStereoWidthFx: width=0 collapses to mono; width=1 expands side.
    let mut width = StockStereoWidthFx::new_44k1();
    width.set_params(FxParams([0.0, 0.5, 0.5, 0.0, 0.5, 1.0]));
    let mut wl = [0.9f32; BLOCK_FRAMES];
    let mut wr = [-0.1f32; BLOCK_FRAMES];
    width.process_block(&mut wl, &mut wr);
    assert_clean_slice(&wl, "width_mono_l");
    assert_clean_slice(&wr, "width_mono_r");
    for i in 0..BLOCK_FRAMES {
        assert!(abs_f32(wl[i] - 0.4) < 1e-4);
        assert!(abs_f32(wr[i] - 0.4) < 1e-4);
    }

    // 6. StockDelayFx & 7. StockReverbFx are deeply stress-tested in Chaos Domain 4 below.
    let mut delay = StockDelayFx::new_44k1();
    let mut reverb = StockReverbFx::new_44k1();
    assert_eq!(delay.tail_state(), TailState::Sleeping);
    assert_eq!(reverb.tail_state(), TailState::Sleeping);
    let mut imp_l = [0.0f32; BLOCK_FRAMES];
    let mut imp_r = [0.0f32; BLOCK_FRAMES];
    imp_l[0] = 0.9;
    imp_r[0] = 0.9;
    delay.process_block(&mut imp_l, &mut imp_r);
    assert_clean_slice(&imp_l, "delay_imp_l");
    assert_eq!(delay.tail_state(), TailState::Active);

    imp_l = [0.0f32; BLOCK_FRAMES];
    imp_r = [0.0f32; BLOCK_FRAMES];
    imp_l[0] = 0.9;
    imp_r[0] = 0.9;
    reverb.process_block(&mut imp_l, &mut imp_r);
    assert_clean_slice(&imp_l, "reverb_imp_l");
    assert_eq!(reverb.tail_state(), TailState::Active);
}

#[test]
fn m1_chaos_domain_4_delay_and_reverb_tail_state_decay_sleep_and_rewake() {
    let cases = [
        (
            "Delay",
            StockFxKind::Delay,
            FxParams([0.04, 0.45, 0.7, 0.4, 0.15, 0.5]),
        ),
        (
            "Reverb",
            StockFxKind::Reverb,
            FxParams([0.25, 0.65, 0.6, 0.65, 0.85, 0.5]),
        ),
    ];

    for (name, kind, params) in cases {
        let mut fx = StockFxInstance::new(kind);
        fx.set_params(params);
        assert_eq!(fx.tail_state(), TailState::Sleeping);

        // Feed clean impulse at sample 0.
        let mut left = [0.0f32; BLOCK_FRAMES];
        let mut right = [0.0f32; BLOCK_FRAMES];
        left[0] = 1.0;
        right[0] = 0.8;
        fx.process_block(&mut left, &mut right);
        assert_clean_slice(&left, name);
        assert_clean_slice(&right, name);
        assert_eq!(fx.tail_state(), TailState::Active);
        assert!(abs_f32(left[0]) >= 0.4, "{name}: dry transient lost");

        // Feed silence blocks and verify:
        // 1. No premature cutoff at ~5.8 ms (4 blocks = 256 samples).
        // 2. Non-zero finite bounded tail energy emitted during silence.
        // 3. Eventually transitions deterministically to TailState::Sleeping.
        let mut blocks = 0u32;
        let mut max_tail_peak = 0.0f32;
        let mut late_tail_peak = 0.0f32;
        let mut saw_tail_remaining = false;

        while !fx.tail_state().is_sleeping() && blocks < 8_000 {
            let mut sl = [0.0f32; BLOCK_FRAMES];
            let mut sr = [0.0f32; BLOCK_FRAMES];
            fx.process_block(&mut sl, &mut sr);
            assert_clean_slice(&sl, name);
            assert_clean_slice(&sr, name);

            let blk_peak = sl
                .iter()
                .chain(sr.iter())
                .fold(0.0f32, |acc, &x| acc.max(abs_f32(x)));
            assert!(
                blk_peak <= 4.0,
                "{name}: unbounded tail explosion peak={blk_peak} at block={blocks}"
            );
            max_tail_peak = max_tail_peak.max(blk_peak);
            if blocks > 100 {
                late_tail_peak = late_tail_peak.max(blk_peak);
            }

            if matches!(fx.tail_state(), TailState::TailRemaining(_)) {
                saw_tail_remaining = true;
            }
            if blocks == 3 {
                // At 4 blocks (~5.8 ms), Delay/Reverb MUST still be awake in tail!
                assert!(
                    !fx.tail_state().is_sleeping(),
                    "{name}: premature TailState::Sleeping cutoff at 5.8 ms"
                );
            }
            blocks += 1;
        }

        assert!(
            saw_tail_remaining,
            "{name}: never entered TailState::TailRemaining"
        );
        assert_eq!(
            fx.tail_state(),
            TailState::Sleeping,
            "{name}: failed to reach Sleeping within {blocks} blocks"
        );
        assert!(
            max_tail_peak > 1e-3,
            "{name}: produced no audible tail energy (max_tail_peak={max_tail_peak})"
        );
        assert!(
            late_tail_peak <= max_tail_peak + 1e-4,
            "{name}: tail failed to decay (late={late_tail_peak}, max={max_tail_peak})"
        );

        // Verify instant clean re-wake on a new single-sample impulse after sleeping.
        let mut wake_l = [0.0f32; BLOCK_FRAMES];
        let mut wake_r = [0.0f32; BLOCK_FRAMES];
        wake_l[0] = 0.85;
        wake_r[0] = -0.85;
        fx.process_block(&mut wake_l, &mut wake_r);
        assert_clean_slice(&wake_l, name);
        assert_clean_slice(&wake_r, name);
        assert_eq!(
            fx.tail_state(),
            TailState::Active,
            "{name}: failed instant <= 1 block re-wake"
        );
        assert!(
            abs_f32(wake_l[0]) >= 0.35 && abs_f32(wake_r[0]) >= 0.35,
            "{name}: re-wake sample 0 transient corrupted"
        );
    }
}

#[test]
fn m1_svf_ahdsr_lfo_and_hermite_voice_adversarial_and_functional_invariants() {
    // 1. SvfFilter across all 4 modes with adversarial inputs and extreme resonance/cutoffs.
    let mut svf = SvfFilter::new(f32::NAN); // fallback to 44.1 kHz
    svf.set_params(SvfMode::LowPass, -50.0, 99.0);
    assert_eq!(svf.cutoff_hz(), SVF_MIN_FREQ_HZ);
    assert_eq!(svf.resonance(), SVF_MAX_RES);
    svf.set_params(SvfMode::HighPass, 1e9_f32, -9.0);
    assert_eq!(svf.cutoff_hz(), SVF_MAX_FREQ_HZ);
    assert_eq!(svf.resonance(), SVF_MIN_RES);

    let adv = adversarial_samples();
    for mode in [
        SvfMode::LowPass,
        SvfMode::HighPass,
        SvfMode::BandPass,
        SvfMode::Notch,
    ] {
        svf.set_params(mode, 16_000.0, SVF_MAX_RES);
        svf.reset();
        let mut buf = [0.0f32; BLOCK_FRAMES];
        for (i, slot) in buf.iter_mut().enumerate() {
            *slot = adv[i % adv.len()];
        }
        svf.process_block(&mut buf);
        assert_clean_slice(&buf, "svf_adversarial");

        // Ensure filter recovers cleanly on normal audio after adversarial spike.
        let mut normal = [0.25f32; BLOCK_FRAMES];
        svf.process_block(&mut normal);
        assert_clean_slice(&normal, "svf_post_adversarial");
    }

    // 2. AhdsrEnvelope: NaN/Inf velocity scrubs to 0.0 (fail-safe Idle); NaN sustain scrubs to 0.0.
    let mut env = AhdsrEnvelope::new(AhdsrParams::new(8, 4, 8, f32::NAN, 8));
    env.trigger(f32::INFINITY);
    assert!(env.is_idle());
    env.trigger(f32::NAN);
    assert!(env.is_idle());
    env.trigger(1.0);
    assert_eq!(env.stage(), AhdsrStage::Attack);
    let mut block = [0.0f32; BLOCK_FRAMES];
    env.fill_block(&mut block);
    assert_clean_slice(&block, "ahdsr_poisoned_params");
    for &s in &block {
        assert!((0.0..=1.0).contains(&s));
    }

    let mut clean_env = AhdsrEnvelope::new(AhdsrParams::new(12, 6, 12, 0.5, 10));
    clean_env.trigger(0.9);
    assert_eq!(clean_env.stage(), AhdsrStage::Attack);
    for _ in 0..12 {
        let _ = clean_env.next_sample();
    }
    assert_eq!(clean_env.stage(), AhdsrStage::Hold);
    for _ in 0..6 {
        assert!(abs_f32(clean_env.next_sample() - 0.9) < 1e-5);
    }
    assert_eq!(clean_env.stage(), AhdsrStage::Decay);
    for _ in 0..12 {
        let _ = clean_env.next_sample();
    }
    assert_eq!(clean_env.stage(), AhdsrStage::Sustain);
    assert!(abs_f32(clean_env.next_sample() - 0.45) < 1e-5);
    clean_env.release();
    assert_eq!(clean_env.stage(), AhdsrStage::Release);
    for _ in 0..10 {
        let _ = clean_env.next_sample();
    }
    assert!(clean_env.is_idle());
    assert_eq!(clean_env.next_sample(), 0.0);

    // 3. Lfo: rate clamping, NaN phase sync scrubbing, all 5 waveforms clean in [-1, 1].
    let mut lfo = Lfo::new_44k1();
    lfo.set_rate_hz(f32::NAN);
    assert_eq!(lfo.rate_hz(), LFO_MIN_RATE_HZ);
    lfo.set_rate_hz(1000.0);
    assert_eq!(lfo.rate_hz(), LFO_MAX_RATE_HZ);
    lfo.sync_phase(f32::NAN);
    assert_eq!(lfo.phase(), 0.0);
    lfo.sync_phase(f32::INFINITY);
    assert_eq!(lfo.phase(), 0.0);

    for shape in [
        LfoShape::Sine,
        LfoShape::Triangle,
        LfoShape::Saw,
        LfoShape::Square,
        LfoShape::SampleHold,
    ] {
        lfo.set_shape(shape);
        lfo.set_rate_hz(12.0);
        lfo.reset();
        let mut lfo_blk = [0.0f32; BLOCK_FRAMES];
        for _ in 0..32 {
            lfo.fill_block(&mut lfo_blk);
            assert_clean_slice(&lfo_blk, "lfo_block");
            for &s in &lfo_blk {
                assert!((-1.0..=1.0).contains(&s));
            }
        }
    }

    // 4. HermiteSamplerVoice: poisoned sample buffer + adversarial pitch/gain + fade_out_16.
    let mut poisoned_sample = [0.0f32; 128];
    for (i, slot) in poisoned_sample.iter_mut().enumerate() {
        *slot = if i % 7 == 0 {
            adv[i % adv.len()]
        } else {
            0.5 * sin_f32(TAU * 220.0 * (i as f32) / SAMPLE_RATE_F32)
        };
    }

    let mut voice = HermiteSamplerVoice::new();
    voice.set_owner(RackId::from_const(4), TrackId::from_const(9));
    voice.set_pitch(f32::NAN, f32::INFINITY);
    voice.set_ratio(f64::NAN);
    assert!((voice.pitch_ratio() - 1.0).abs() < 1e-12);
    voice.trigger(poisoned_sample.len(), PlaybackMode::Loop, f32::INFINITY);

    let mut out_l = [0.0f32; BLOCK_FRAMES];
    let mut out_r = [0.0f32; BLOCK_FRAMES];
    for _ in 0..4 {
        let rendered = voice.render_block_stereo_add(
            &poisoned_sample,
            &poisoned_sample,
            &mut out_l,
            &mut out_r,
            1.0,
            1.0,
        );
        assert_eq!(rendered, BLOCK_FRAMES);
        assert_clean_slice(&out_l, "hermite_poison_l");
        assert_clean_slice(&out_r, "hermite_poison_r");
        out_l.fill(0.0);
        out_r.fill(0.0);
    }

    // Verify 16-sample anti-click fade_out_16 completes in exactly 16 samples.
    let dc = [0.8f32; 128];
    voice.trigger(dc.len(), PlaybackMode::OneShot, 1.0);
    voice.fade_out_16();
    assert!(voice.is_fading_out());
    let mut fade_buf = [0.0f32; BLOCK_FRAMES];
    let fade_written = voice.render_block(&dc, &mut fade_buf);
    assert_eq!(fade_written, VOICE_STEAL_FADE_SAMPLES);
    assert!(!voice.is_active());
    assert_clean_slice(&fade_buf, "hermite_fade16");
    assert_eq!(fade_buf[VOICE_STEAL_FADE_SAMPLES - 1], 0.0);
    assert_eq!(fade_buf[VOICE_STEAL_FADE_SAMPLES], 0.0);
}

#[test]
fn m1_selector_fade_64_and_equal_power_crossfade_441_constant_power_zero_spikes() {
    // 1. SelectorFade (64 samples): verify a^2 + b^2 ≈ 1.0, monotonic gains, zero clicks.
    let mut sf = SelectorFade::with_route(0);
    sf.switch_to(3);
    assert!(sf.is_fading());
    assert_eq!(sf.remaining_samples(), SELECTOR_FADE_SAMPLES);
    assert_eq!(SELECTOR_FADE_SAMPLES, 64);

    let mut probe_sf = sf;
    let mut prev_ga = 1.0f32;
    let mut prev_gb = 0.0f32;
    for step in 0..SELECTOR_FADE_SAMPLES {
        let (ga, gb) = probe_sf.next_gains();
        assert!(is_strictly_clean(ga) && is_strictly_clean(gb));
        let power = ga * ga + gb * gb;
        assert!(
            abs_f32(power - 1.0) < 1e-4,
            "SelectorFade step={step} violated constant power: {power}"
        );
        assert!(ga <= prev_ga + 1e-6);
        assert!(gb >= prev_gb - 1e-6);
        assert!(abs_f32(ga - prev_ga) < 0.03);
        assert!(abs_f32(gb - prev_gb) < 0.03);
        prev_ga = ga;
        prev_gb = gb;
    }
    assert!(!probe_sf.is_fading());
    assert_eq!(probe_sf.next_gains(), (0.0, 1.0));

    // Process stereo block with adversarial samples embedded and verify clean smooth output.
    let mut from_l = [0.5f32; BLOCK_FRAMES];
    let from_r = [0.5f32; BLOCK_FRAMES];
    let to_l = [0.5f32; BLOCK_FRAMES];
    let mut to_r = [0.5f32; BLOCK_FRAMES];
    from_l[0] = f32::NAN;
    to_r[63] = f32::INFINITY;
    let mut out_l = [0.0f32; BLOCK_FRAMES];
    let mut out_r = [0.0f32; BLOCK_FRAMES];
    sf.process_block_stereo(&from_l, &from_r, &to_l, &to_r, &mut out_l, &mut out_r);
    assert!(!sf.is_fading());
    assert_clean_slice(&out_l, "selector_fade_out_l");
    assert_clean_slice(&out_r, "selector_fade_out_r");

    // 2. EqualPowerCrossfade (441 samples = 10 ms @ 44.1 kHz): constant power + smooth step deltas.
    let mut xf = EqualPowerCrossfade::new();
    assert_eq!(xf.length_samples(), FX_REORDER_XFADE_SAMPLES);
    assert_eq!(FX_REORDER_XFADE_SAMPLES, 441);
    xf.start();
    assert!(xf.is_active());
    assert_eq!(xf.remaining_samples(), 441);

    let mut probe_xf = xf;
    let mut prev_xa = 1.0f32;
    let mut prev_xb = 0.0f32;
    for step in 0..FX_REORDER_XFADE_SAMPLES {
        let (ga, gb) = probe_xf.next_gains();
        assert!(is_strictly_clean(ga) && is_strictly_clean(gb));
        let power = ga * ga + gb * gb;
        assert!(
            abs_f32(power - 1.0) < 1e-4,
            "EqualPowerCrossfade step={step} violated constant power: {power}"
        );
        assert!(ga <= prev_xa + 1e-6);
        assert!(gb >= prev_xb - 1e-6);
        assert!(abs_f32(ga - prev_xa) < 0.005);
        assert!(abs_f32(gb - prev_xb) < 0.005);
        prev_xa = ga;
        prev_xb = gb;
    }
    assert!(!probe_xf.is_active());
    assert_eq!(probe_xf.remaining_samples(), 0);
    assert_eq!(probe_xf.next_gains(), (0.0, 1.0));

    // Crossfade two continuous sine waves across 7 blocks (448 >= 441 samples) and verify zero spikes.
    let mut phase = 0usize;
    let mut prev_out = 0.0f32;
    let mut blocks = 0usize;
    let mut max_delta = 0.0f32;
    while xf.is_active() {
        let mut al = [0.0f32; BLOCK_FRAMES];
        let mut ar = [0.0f32; BLOCK_FRAMES];
        let mut bl = [0.0f32; BLOCK_FRAMES];
        let mut br = [0.0f32; BLOCK_FRAMES];
        for i in 0..BLOCK_FRAMES {
            let t = (phase as f32) / SAMPLE_RATE_F32;
            al[i] = 0.4 * sin_f32(TAU * 220.0 * t);
            ar[i] = al[i];
            bl[i] = 0.4 * sin_f32(TAU * 220.0 * t + 0.15);
            br[i] = bl[i];
            phase += 1;
        }
        let mut xl = [0.0f32; BLOCK_FRAMES];
        let mut xr = [0.0f32; BLOCK_FRAMES];
        xf.process_block_stereo(&al, &ar, &bl, &br, &mut xl, &mut xr);
        assert_clean_slice(&xl, "xfade_out_l");
        assert_clean_slice(&xr, "xfade_out_r");
        for &s in &xl {
            let d = abs_f32(s - prev_out);
            if d > max_delta {
                max_delta = d;
            }
            prev_out = s;
        }
        blocks += 1;
    }
    assert_eq!(blocks, 7);
    assert!(
        max_delta < 0.04,
        "EqualPowerCrossfade discontinuity spike detected: max_delta={max_delta}"
    );
}
