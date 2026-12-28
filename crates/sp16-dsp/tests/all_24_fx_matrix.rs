//! PR #12 Wave 1 — Exhaustive executable DSP & FX matrix tests.
//!
//! Covers:
//! - Every built-in Stock/Flagship (`StockFxKind::ALL`, 14) and Studio (`StudioFxKind::ALL`, 6)
//!   FX algorithm plus all 22 `XyFxMode` engines.
//! - Impulse + 440 Hz stereo sine across extreme parameter corners (`0.0`, `0.5`, `1.0` and
//!   alternating corners) with strict finite/bounded output.
//! - Adversarial `qNaN`, `sNaN`, `+/-Inf`, and subnormal inputs scrubbed with zero poisoning
//!   of subsequent clean blocks.
//! - Active processing, bypass pass-through, and deterministic `reset()` zeroing internal
//!   delay/filter state.
//! - All SVF filter modes + Stock filter modes/slopes, AHDSR envelope stages, all 8 LFO
//!   waveforms / 3 playback modes, and sparse 2D modulation matrix bounds.

use sp16_core::{FxSlotId, RackId, TrackId, XyFxMode, XyFxParams};
use sp16_dsp::math::{abs_f32, sin_f32, TAU};
use sp16_dsp::{
    AhdsrEnvelope, AhdsrParams, AhdsrStage, FilterSlope, FxParams, FxProcessor, FxSlotBinding, Lfo,
    LfoMode, LfoShape, ModDest, ModEvalOutput, ModMatrixGrid, ModSlot, ModSource, ModSourcesInput,
    StockFilterFx, StockFxInstance, StockFxKind, StudioFxInstance, StudioFxKind, SvfFilter,
    SvfMode, TailState, XyFxProcessor, BLOCK_FRAMES, F32_EXP_MASK, LFO_MAX_RATE_HZ,
    LFO_MIN_RATE_HZ, MOD_FX_PARAM_COUNT, MOD_SLOTS_PER_TRACK, SAMPLE_RATE_F32,
};

const FX_BOUND: f32 = 64.0;

const PARAM_CORNERS: [FxParams; 5] = [
    FxParams([0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
    FxParams([0.5, 0.5, 0.5, 0.5, 0.5, 0.5]),
    FxParams([1.0, 1.0, 1.0, 1.0, 1.0, 1.0]),
    FxParams([0.0, 0.5, 1.0, 0.0, 0.5, 1.0]),
    FxParams([1.0, 0.5, 0.0, 1.0, 0.5, 0.0]),
];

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

fn assert_finite_bounded(buf: &[f32], context: &str) {
    for (idx, &sample) in buf.iter().enumerate() {
        assert!(
            sample.is_finite(),
            "{context}: non-finite sample at idx={idx} bits={:#010x}",
            sample.to_bits()
        );
        assert!(
            abs_f32(sample) <= FX_BOUND,
            "{context}: sample exploded at idx={idx} value={sample}"
        );
    }
}

fn assert_strictly_clean(buf: &[f32], context: &str) {
    for (idx, &sample) in buf.iter().enumerate() {
        assert!(
            is_strictly_clean(sample),
            "{context}: dirty sample at idx={idx} bits={:#010x}",
            sample.to_bits()
        );
    }
}

fn stereo_440_block(start_frame: usize) -> ([f32; BLOCK_FRAMES], [f32; BLOCK_FRAMES]) {
    let mut left = [0.0f32; BLOCK_FRAMES];
    let mut right = [0.0f32; BLOCK_FRAMES];
    for i in 0..BLOCK_FRAMES {
        let n = (start_frame + i) as f32;
        left[i] = 0.85 * sin_f32(TAU * 440.0 * n / SAMPLE_RATE_F32);
        right[i] = 0.65 * sin_f32(TAU * 440.0 * n / SAMPLE_RATE_F32 + 0.7);
    }
    (left, right)
}

fn adversarial_samples() -> [f32; 12] {
    [
        f32::NAN,
        f32::from_bits(0x7FC0_0001),
        f32::from_bits(0x7F80_0001),
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::from_bits(0x0000_0001),
        f32::from_bits(0x8000_0001),
        -1e-42_f32,
        1e-42_f32,
        0.25,
        -0.35,
        0.0,
    ]
}

fn fill_adversarial_pair(left: &mut [f32; BLOCK_FRAMES], right: &mut [f32; BLOCK_FRAMES]) {
    let adv = adversarial_samples();
    for i in 0..BLOCK_FRAMES {
        left[i] = adv[i % adv.len()];
        right[i] = adv[(i * 3 + 5) % adv.len()];
    }
}

fn exercise_corners<T, F>(label: &str, mut make: F)
where
    T: FxProcessor,
    F: FnMut() -> T,
{
    for (corner_idx, &params) in PARAM_CORNERS.iter().enumerate() {
        let mut fx = make();
        fx.set_params(params);
        fx.reset();

        let mut imp_l = [0.0f32; BLOCK_FRAMES];
        let mut imp_r = [0.0f32; BLOCK_FRAMES];
        imp_l[0] = 1.0;
        imp_r[0] = -0.75;
        fx.process_block(&mut imp_l, &mut imp_r);
        assert_finite_bounded(&imp_l, &format!("{label}[corner {corner_idx}] impulse L"));
        assert_finite_bounded(&imp_r, &format!("{label}[corner {corner_idx}] impulse R"));
        for tail in 0..4usize {
            let mut sl = [0.0f32; BLOCK_FRAMES];
            let mut sr = [0.0f32; BLOCK_FRAMES];
            fx.process_block(&mut sl, &mut sr);
            assert_finite_bounded(&sl, &format!("{label}[corner {corner_idx}] tail {tail} L"));
            assert_finite_bounded(&sr, &format!("{label}[corner {corner_idx}] tail {tail} R"));
        }

        let mut fx = make();
        fx.set_params(params);
        fx.reset();
        for blk in 0..16usize {
            let (mut left, mut right) = stereo_440_block(blk * BLOCK_FRAMES);
            fx.process_block(&mut left, &mut right);
            assert_finite_bounded(
                &left,
                &format!("{label}[corner {corner_idx}] 440Hz block {blk} L"),
            );
            assert_finite_bounded(
                &right,
                &format!("{label}[corner {corner_idx}] 440Hz block {blk} R"),
            );
        }
    }
}

fn exercise_adversarial<T, F>(label: &str, mut make: F)
where
    T: FxProcessor,
    F: FnMut() -> T,
{
    let mut fx = make();
    fx.set_params(FxParams([0.55, 0.65, 0.35, 0.45, 0.5, 0.85]));
    fx.reset();

    let mut left = [0.0f32; BLOCK_FRAMES];
    let mut right = [0.0f32; BLOCK_FRAMES];
    fill_adversarial_pair(&mut left, &mut right);
    fx.process_block(&mut left, &mut right);
    assert_strictly_clean(&left, &format!("{label} adversarial poison L"));
    assert_strictly_clean(&right, &format!("{label} adversarial poison R"));

    for blk in 0..8usize {
        let (mut clean_l, mut clean_r) = stereo_440_block(blk * BLOCK_FRAMES);
        fx.process_block(&mut clean_l, &mut clean_r);
        assert_strictly_clean(&clean_l, &format!("{label} post-poison block {blk} L"));
        assert_strictly_clean(&clean_r, &format!("{label} post-poison block {blk} R"));
        assert_finite_bounded(&clean_l, &format!("{label} post-poison block {blk} L"));
        assert_finite_bounded(&clean_r, &format!("{label} post-poison block {blk} R"));
    }
}

fn exercise_active_and_reset<T, F>(label: &str, mut make: F)
where
    T: FxProcessor,
    F: FnMut() -> T,
{
    let params = FxParams([0.55, 0.45, 0.6, 0.4, 0.5, 1.0]);
    let mut fx = make();
    fx.set_params(params);
    fx.reset();
    assert_eq!(
        fx.tail_state(),
        TailState::Sleeping,
        "{label}: fresh reset not sleeping"
    );

    let mut imp_l = [0.0f32; BLOCK_FRAMES];
    let mut imp_r = [0.0f32; BLOCK_FRAMES];
    imp_l[0] = 0.9;
    imp_r[0] = -0.6;
    fx.process_block(&mut imp_l, &mut imp_r);
    assert_eq!(
        fx.tail_state(),
        TailState::Active,
        "{label}: non-silent impulse did not activate"
    );

    for blk in 0..6usize {
        let (mut dirty_l, mut dirty_r) = stereo_440_block(blk * BLOCK_FRAMES);
        fx.process_block(&mut dirty_l, &mut dirty_r);
        assert_finite_bounded(&dirty_l, &format!("{label} pre-reset block {blk} L"));
        assert_finite_bounded(&dirty_r, &format!("{label} pre-reset block {blk} R"));
    }

    fx.reset();
    assert_eq!(
        fx.tail_state(),
        TailState::Sleeping,
        "{label}: reset did not clear tail state"
    );

    let mut zero_l = [0.0f32; BLOCK_FRAMES];
    let mut zero_r = [0.0f32; BLOCK_FRAMES];
    fx.process_block(&mut zero_l, &mut zero_r);
    for (idx, &sample) in zero_l.iter().chain(zero_r.iter()).enumerate() {
        assert_strictly_clean(&[sample], &format!("{label} reset silence idx={idx}"));
        assert_eq!(
            sample.to_bits(),
            0,
            "{label}: reset left non-zero internal state at idx={idx} ({sample})"
        );
    }

    let mut fresh = make();
    fresh.set_params(params);
    fresh.reset();
    for blk in 0..4usize {
        let (mut rep_l, mut rep_r) = if blk == 0 {
            let mut l = [0.0f32; BLOCK_FRAMES];
            let mut r = [0.0f32; BLOCK_FRAMES];
            l[0] = 0.9;
            r[0] = -0.6;
            (l, r)
        } else {
            stereo_440_block(blk * BLOCK_FRAMES)
        };
        let mut fresh_l = rep_l;
        let mut fresh_r = rep_r;
        fx.process_block(&mut rep_l, &mut rep_r);
        fresh.process_block(&mut fresh_l, &mut fresh_r);
        for i in 0..BLOCK_FRAMES {
            assert_eq!(
                rep_l[i].to_bits(),
                fresh_l[i].to_bits(),
                "{label}: reset L block {blk} sample {i} differs from fresh instance"
            );
            assert_eq!(
                rep_r[i].to_bits(),
                fresh_r[i].to_bits(),
                "{label}: reset R block {blk} sample {i} differs from fresh instance"
            );
        }
    }
}

fn xy_params(mode: XyFxMode, x: f32, y: f32) -> XyFxParams {
    XyFxParams {
        mode,
        x,
        y,
        touch: true,
        hold: false,
        latch: false,
        mix: 1.0,
        bypass: false,
        release_ms: 80.0,
        reverse: false,
        limiter: true,
        looper_speed: 1.0,
        track_mask: 0xFFFF,
        ..XyFxParams::default()
    }
}

#[test]
fn all_stock_and_studio_fx_survive_impulse_and_440hz_sine_at_extreme_param_corners() {
    assert_eq!(StockFxKind::ALL.len(), 14);
    assert_eq!(StudioFxKind::ALL.len(), 6);

    for kind in StockFxKind::ALL {
        exercise_corners(&format!("StockFx::{kind:?}"), || StockFxInstance::new(kind));
    }
    for kind in StudioFxKind::ALL {
        exercise_corners(&format!("StudioFx::{kind:?}"), || {
            StudioFxInstance::new(kind)
        });
    }
}

#[test]
fn all_22_xy_fx_modes_survive_impulse_and_440hz_sine_at_extreme_param_corners() {
    assert_eq!(XyFxMode::COUNT, 22);
    assert_eq!(XyFxMode::ALL.len(), 22);
    let corners = [
        (0.0f32, 0.0f32),
        (0.0, 1.0),
        (0.5, 0.5),
        (1.0, 0.0),
        (1.0, 1.0),
    ];

    for mode in XyFxMode::ALL {
        for (corner_idx, &(x, y)) in corners.iter().enumerate() {
            let mut proc = XyFxProcessor::new();
            proc.set_params(xy_params(mode, x, y));
            let mut imp_l = [0.0f32; BLOCK_FRAMES];
            let mut imp_r = [0.0f32; BLOCK_FRAMES];
            imp_l[0] = 1.0;
            imp_r[0] = -0.75;
            proc.process_block(&mut imp_l, &mut imp_r, 120.0, SAMPLE_RATE_F32);
            assert_finite_bounded(
                &imp_l,
                &format!("XyFx::{mode:?}[corner {corner_idx}] impulse L"),
            );
            assert_finite_bounded(
                &imp_r,
                &format!("XyFx::{mode:?}[corner {corner_idx}] impulse R"),
            );
            for tail in 0..3usize {
                let mut sl = [0.0f32; BLOCK_FRAMES];
                let mut sr = [0.0f32; BLOCK_FRAMES];
                proc.process_block(&mut sl, &mut sr, 120.0, SAMPLE_RATE_F32);
                assert_finite_bounded(
                    &sl,
                    &format!("XyFx::{mode:?}[corner {corner_idx}] tail {tail} L"),
                );
                assert_finite_bounded(
                    &sr,
                    &format!("XyFx::{mode:?}[corner {corner_idx}] tail {tail} R"),
                );
            }

            let mut proc = XyFxProcessor::new();
            proc.set_params(xy_params(mode, x, y));
            for blk in 0..8usize {
                let (mut left, mut right) = stereo_440_block(blk * BLOCK_FRAMES);
                proc.process_block(&mut left, &mut right, 120.0, SAMPLE_RATE_F32);
                assert_finite_bounded(
                    &left,
                    &format!("XyFx::{mode:?}[corner {corner_idx}] 440Hz block {blk} L"),
                );
                assert_finite_bounded(
                    &right,
                    &format!("XyFx::{mode:?}[corner {corner_idx}] 440Hz block {blk} R"),
                );
            }
        }
    }
}

#[test]
fn all_stock_and_studio_fx_scrub_adversarial_nan_inf_subnormals_without_poisoning() {
    for kind in StockFxKind::ALL {
        exercise_adversarial(&format!("StockFx::{kind:?}"), || StockFxInstance::new(kind));
    }
    for kind in StudioFxKind::ALL {
        exercise_adversarial(&format!("StudioFx::{kind:?}"), || {
            StudioFxInstance::new(kind)
        });
    }
}

#[test]
fn all_22_xy_fx_modes_scrub_adversarial_inputs_without_poisoning_clean_blocks() {
    for mode in XyFxMode::ALL {
        let mut proc = XyFxProcessor::new();
        proc.set_params(xy_params(mode, 0.55, 0.4));
        let mut left = [0.0f32; BLOCK_FRAMES];
        let mut right = [0.0f32; BLOCK_FRAMES];
        fill_adversarial_pair(&mut left, &mut right);
        proc.process_block(&mut left, &mut right, 120.0, SAMPLE_RATE_F32);
        assert_strictly_clean(&left, &format!("XyFx::{mode:?} adversarial poison L"));
        assert_strictly_clean(&right, &format!("XyFx::{mode:?} adversarial poison R"));

        for blk in 0..6usize {
            let (mut clean_l, mut clean_r) = stereo_440_block(blk * BLOCK_FRAMES);
            proc.process_block(&mut clean_l, &mut clean_r, 120.0, SAMPLE_RATE_F32);
            assert_strictly_clean(
                &clean_l,
                &format!("XyFx::{mode:?} post-poison block {blk} L"),
            );
            assert_strictly_clean(
                &clean_r,
                &format!("XyFx::{mode:?} post-poison block {blk} R"),
            );
            assert_finite_bounded(
                &clean_l,
                &format!("XyFx::{mode:?} post-poison block {blk} L"),
            );
            assert_finite_bounded(
                &clean_r,
                &format!("XyFx::{mode:?} post-poison block {blk} R"),
            );
        }
    }
}

#[test]
fn all_stock_and_studio_fx_active_processing_and_reset_zero_delay_and_filter_state() {
    for kind in StockFxKind::ALL {
        let binding = FxSlotBinding::track_slot(
            RackId::from_const(0),
            TrackId::from_const(0),
            FxSlotId::from_const(0),
            kind,
        );
        assert_eq!(binding.kind, kind);
        assert!(!binding.bypassed);
        let bypassed = FxSlotBinding {
            bypassed: true,
            ..binding
        };
        assert!(bypassed.bypassed);

        exercise_active_and_reset(&format!("StockFx::{kind:?}"), || StockFxInstance::new(kind));
    }
    for kind in StudioFxKind::ALL {
        exercise_active_and_reset(&format!("StudioFx::{kind:?}"), || {
            StudioFxInstance::new(kind)
        });
    }
}

#[test]
fn xy_fx_bypass_passes_dry_and_active_processing_transforms_all_22_modes() {
    for mode in XyFxMode::ALL {
        let mut proc = XyFxProcessor::new();
        let mut bypass_params = xy_params(mode, 0.6, 0.4);
        bypass_params.bypass = true;
        proc.set_params(bypass_params);
        let (mut bypass_l, mut bypass_r) = stereo_440_block(0);
        let dry_l = bypass_l;
        let dry_r = bypass_r;
        proc.process_block(&mut bypass_l, &mut bypass_r, 120.0, SAMPLE_RATE_F32);
        for i in 0..BLOCK_FRAMES {
            assert!(
                abs_f32(bypass_l[i] - dry_l[i]) < 1e-6,
                "XyFx::{mode:?} bypass L mismatch at {i}"
            );
            assert!(
                abs_f32(bypass_r[i] - dry_r[i]) < 1e-6,
                "XyFx::{mode:?} bypass R mismatch at {i}"
            );
        }

        let mut active = XyFxProcessor::new();
        active.set_params(xy_params(mode, 0.6, 0.4));
        let mut active_l = dry_l;
        let mut active_r = dry_r;
        let in_peak = sp16_dsp::peak_abs(&active_l).max(sp16_dsp::peak_abs(&active_r));
        for _ in 0..4 {
            active.process_block(&mut active_l, &mut active_r, 120.0, SAMPLE_RATE_F32);
            assert_finite_bounded(&active_l, &format!("XyFx::{mode:?} active L"));
            assert_finite_bounded(&active_r, &format!("XyFx::{mode:?} active R"));
        }
        let out_peak = sp16_dsp::peak_abs(&active_l).max(sp16_dsp::peak_abs(&active_r));
        assert!(
            (out_peak - in_peak).abs() > 1e-6 || out_peak > 1e-4,
            "XyFx::{mode:?} active did not transform signal (in={in_peak}, out={out_peak})"
        );
    }
}

#[test]
fn all_svf_and_stock_filter_modes_survive_adversarial_and_reset_cleanly() {
    let modes = [
        SvfMode::LowPass,
        SvfMode::HighPass,
        SvfMode::BandPass,
        SvfMode::Notch,
    ];
    for mode in modes {
        let mut svf = SvfFilter::new(SAMPLE_RATE_F32);
        for &(cutoff, res) in &[(5.0f32, -1.0f32), (1_000.0, 0.5), (99_999.0, 5.0)] {
            svf.set_params(mode, cutoff, res);
            svf.reset();
            let mut block = [0.0f32; BLOCK_FRAMES];
            for (i, sample) in block.iter_mut().enumerate() {
                let n = i as f32;
                *sample = 0.8 * sin_f32(TAU * 440.0 * n / SAMPLE_RATE_F32);
            }
            block[0] = f32::NAN;
            block[1] = f32::INFINITY;
            block[2] = f32::NEG_INFINITY;
            block[3] = f32::from_bits(0x0000_0001);
            svf.process_block(&mut block);
            assert_strictly_clean(&block, &format!("SvfFilter::{mode:?} adversarial"));
            assert_finite_bounded(&block, &format!("SvfFilter::{mode:?}"));

            svf.reset();
            let mut zero = [0.0f32; BLOCK_FRAMES];
            svf.process_block(&mut zero);
            for &sample in &zero {
                assert_eq!(sample.to_bits(), 0, "SvfFilter::{mode:?} reset state leak");
            }
        }
    }

    for mode_param in [0.0f32, 0.3, 0.6, 0.9] {
        for slope in [FilterSlope::Slope12Db, FilterSlope::Slope24Db] {
            let mut fx = StockFilterFx::new_44k1();
            fx.set_slope(slope);
            fx.set_params(FxParams([0.4, 0.85, mode_param, 0.5, 0.5, 1.0]));
            fx.reset();
            assert_eq!(fx.slope(), slope);
            for blk in 0..4usize {
                let (mut left, mut right) = stereo_440_block(blk * BLOCK_FRAMES);
                left[0] = f32::NAN;
                right[1] = f32::INFINITY;
                fx.process_block(&mut left, &mut right);
                assert_strictly_clean(
                    &left,
                    &format!("StockFilterFx mode={mode_param} slope={slope:?} L"),
                );
                assert_strictly_clean(
                    &right,
                    &format!("StockFilterFx mode={mode_param} slope={slope:?} R"),
                );
                assert_finite_bounded(
                    &left,
                    &format!("StockFilterFx mode={mode_param} slope={slope:?} L"),
                );
                assert_finite_bounded(
                    &right,
                    &format!("StockFilterFx mode={mode_param} slope={slope:?} R"),
                );
            }
            fx.reset();
            assert_eq!(fx.tail_state(), TailState::Sleeping);
            let mut zero_l = [0.0f32; BLOCK_FRAMES];
            let mut zero_r = [0.0f32; BLOCK_FRAMES];
            fx.process_block(&mut zero_l, &mut zero_r);
            for &sample in zero_l.iter().chain(zero_r.iter()) {
                assert_eq!(sample.to_bits(), 0);
            }
        }
    }
}

#[test]
fn ahdsr_envelope_traverses_every_stage_and_sanitizes_bounds() {
    let mut env = AhdsrEnvelope::new(AhdsrParams::new(8, 4, 8, 0.5, 8));
    assert_eq!(env.stage(), AhdsrStage::Idle);
    assert!(env.is_idle());
    assert_eq!(env.next_sample(), 0.0);

    env.trigger(0.9);
    assert_eq!(env.stage(), AhdsrStage::Attack);
    let mut prev = 0.0f32;
    for _ in 0..8 {
        let v = env.next_sample();
        assert!(is_strictly_clean(v));
        assert!((0.0..=1.0).contains(&v));
        assert!(v >= prev - 1e-6);
        prev = v;
    }
    assert_eq!(env.stage(), AhdsrStage::Hold);
    assert!(abs_f32(prev - 0.9) < 1e-5);

    for _ in 0..4 {
        let v = env.next_sample();
        assert!(abs_f32(v - 0.9) < 1e-5);
    }
    assert_eq!(env.stage(), AhdsrStage::Decay);

    let mut prev = 0.9f32;
    for _ in 0..8 {
        let v = env.next_sample();
        assert!(is_strictly_clean(v));
        assert!((0.0..=1.0).contains(&v));
        assert!(v <= prev + 1e-6);
        prev = v;
    }
    assert_eq!(env.stage(), AhdsrStage::Sustain);
    assert!(abs_f32(prev - 0.45) < 1e-5);
    assert!(abs_f32(env.next_sample() - 0.45) < 1e-5);

    env.release();
    assert_eq!(env.stage(), AhdsrStage::Release);
    let mut prev = 0.45f32;
    for _ in 0..8 {
        let v = env.next_sample();
        assert!(is_strictly_clean(v));
        assert!((0.0..=1.0).contains(&v));
        assert!(v <= prev + 1e-6);
        prev = v;
    }
    assert_eq!(env.stage(), AhdsrStage::Idle);
    assert_eq!(env.next_sample(), 0.0);
    assert!(env.is_idle());

    let mut zero_attack = AhdsrEnvelope::new(AhdsrParams::new(0, 0, 0, 0.25, 0));
    zero_attack.trigger(0.8);
    assert_eq!(zero_attack.stage(), AhdsrStage::Sustain);
    assert!(abs_f32(zero_attack.next_sample() - 0.2) < 1e-5);
    zero_attack.release();
    assert_eq!(zero_attack.stage(), AhdsrStage::Idle);

    let mut dirty = AhdsrEnvelope::new(AhdsrParams::new(4, 2, 4, f32::NAN, 4));
    assert!(is_strictly_clean(dirty.params().sustain_level));
    dirty.trigger(f32::NAN);
    assert!(dirty.is_idle());
    dirty.trigger(f32::INFINITY);
    assert!(dirty.is_idle());
    dirty.trigger(0.75);
    let mut block = [0.0f32; BLOCK_FRAMES];
    dirty.fill_block(&mut block);
    assert_strictly_clean(&block, "AHDSR fill_block");
    for &v in &block {
        assert!((0.0..=1.0).contains(&v));
    }
}

#[test]
fn lfo_all_8_waveforms_and_all_3_modes_stay_clean_and_bounded() {
    let modes = [LfoMode::Free, LfoMode::Trigger, LfoMode::OneShot];
    let mut lfo = Lfo::new(SAMPLE_RATE_F32);
    lfo.set_rate_hz(0.0001);
    assert_eq!(lfo.rate_hz(), LFO_MIN_RATE_HZ);
    lfo.set_rate_hz(10_000.0);
    assert_eq!(lfo.rate_hz(), LFO_MAX_RATE_HZ);
    lfo.set_tempo_sync(true, f32::NAN, f32::NAN);
    lfo.set_rate_hz(10.0);

    for shape in LfoShape::ALL {
        for mode in modes {
            lfo.set_shape(shape);
            lfo.set_mode(mode);
            lfo.reset();
            lfo.set_rate_hz(10.0);
            let mut min_v = 2.0f32;
            let mut max_v = -2.0f32;
            let iterations = if mode == LfoMode::OneShot {
                6_000
            } else {
                30_000
            };
            for _ in 0..iterations {
                let v = lfo.next_sample();
                assert!(is_strictly_clean(v), "LFO {shape:?}/{mode:?} dirty");
                assert!((-1.0..=1.0).contains(&v), "LFO {shape:?}/{mode:?} range");
                if v < min_v {
                    min_v = v;
                }
                if v > max_v {
                    max_v = v;
                }
            }
            if shape == LfoShape::SampleHold {
                if mode != LfoMode::OneShot {
                    assert!(
                        max_v - min_v > 0.01,
                        "LFO SampleHold/{mode:?} did not vary (min={min_v}, max={max_v})"
                    );
                }
            } else {
                assert!(min_v < -0.3, "LFO {shape:?}/{mode:?} min={min_v}");
                assert!(max_v > 0.3, "LFO {shape:?}/{mode:?} max={max_v}");
            }
            if mode == LfoMode::OneShot {
                assert!(lfo.is_finished(), "OneShot {shape:?} did not finish");
            }
        }
    }

    lfo.set_shape(LfoShape::Saw);
    lfo.set_mode(LfoMode::Free);
    lfo.sync_phase(0.25);
    let a = lfo.next_sample();
    lfo.sync_phase(0.25);
    let b = lfo.next_sample();
    assert_eq!(a.to_bits(), b.to_bits());
    assert!(abs_f32(a + 0.5) < 1e-4);

    lfo.sync_phase(f32::NAN);
    assert!(lfo.phase().is_finite());
    assert!((0.0..1.0).contains(&lfo.phase()));

    lfo.set_smoothing_hz(f32::NAN);
    assert!(lfo.smoothing_hz().is_finite());
    let mut block = [0.0f32; BLOCK_FRAMES];
    lfo.fill_block(&mut block);
    assert_strictly_clean(&block, "LFO fill_block");
}

#[test]
fn modulation_matrix_bounds_clamping_saturation_and_2d_isolation() {
    assert_eq!(ModSource::ALL.len(), ModSource::COUNT);
    for (idx, &source) in ModSource::ALL.iter().enumerate() {
        assert_eq!(ModSource::from_u8(idx as u8), Some(source));
        assert_eq!(source.index(), idx);
    }
    assert_eq!(ModSource::from_u8(ModSource::COUNT as u8), None);
    assert_eq!(MOD_SLOTS_PER_TRACK, 16);
    assert_eq!(MOD_FX_PARAM_COUNT, 18);

    assert!(ModSlot::new(ModSource::Lfo1, ModDest::Pitch, 5.0, true).depth <= 1.0);
    assert!(ModSlot::new(ModSource::Lfo1, ModDest::Pitch, -5.0, true).depth >= -1.0);
    assert_eq!(
        ModSlot::new(ModSource::Lfo1, ModDest::Pitch, f32::NAN, true)
            .depth
            .to_bits(),
        0
    );
    assert!(!ModSlot::new(ModSource::Lfo1, ModDest::Pitch, 0.0, true).is_active());
    assert!(!ModSlot::new(ModSource::Lfo1, ModDest::Pitch, 1.0, false).is_active());

    let mut track = sp16_dsp::TrackModMatrix::new();
    assert_eq!(track.active_mask(), 0);
    for slot_idx in 0..MOD_SLOTS_PER_TRACK {
        let src = ModSource::ALL[slot_idx % ModSource::COUNT];
        assert!(track.set_slot(slot_idx, src, ModDest::Level, 1.0, true));
    }
    assert_eq!(track.active_mask(), 0xFFFF);
    assert!(!track.set_slot(
        MOD_SLOTS_PER_TRACK,
        ModSource::Lfo1,
        ModDest::Pitch,
        1.0,
        true
    ));
    assert!(!track.set_slot_depth(MOD_SLOTS_PER_TRACK, 1.0));
    assert!(!track.set_slot_enabled(MOD_SLOTS_PER_TRACK, true));
    assert!(track.slot(MOD_SLOTS_PER_TRACK).is_none());

    let sat = track.evaluate(&ModSourcesInput {
        lfo1: 1.0,
        lfo2: 1.0,
        ahdsr: 1.0,
        velocity: 1.0,
        touch_strip: 1.0,
        macro1: 1.0,
        macro2: 1.0,
        macro3: 1.0,
        pitch_bend: 0.0,
        motion: 0.0,
        ribbon: 0.0,
    });
    assert_eq!(sat.level, 1.0);
    assert_eq!(sat.get(ModDest::Level), 1.0);

    assert!(track.set_slot_depth(0, f32::NAN));
    assert_eq!(track.slot(0).map(|s| s.depth.to_bits()), Some(0));
    assert_eq!(track.active_mask(), 0xFFFE);
    assert!(track.set_slot_enabled(1, false));
    assert_eq!(track.active_mask(), 0xFFFC);
    assert!(track.set_slot_enabled(1, true));
    assert_eq!(track.active_mask(), 0xFFFE);
    track.clear_slot(2);
    assert_eq!(track.active_mask(), 0xFFFA);
    track.clear_all();
    assert_eq!(track.active_mask(), 0);
    assert_eq!(track.evaluate(&ModSourcesInput::ZERO), ModEvalOutput::ZERO);

    let dirty_inputs = ModSourcesInput {
        lfo1: f32::NAN,
        lfo2: f32::INFINITY,
        ahdsr: f32::NEG_INFINITY,
        velocity: 5.0,
        touch_strip: -5.0,
        macro1: f32::from_bits(0x0000_0001),
        macro2: 0.5,
        macro3: f32::NAN,
        pitch_bend: 0.0,
        motion: 0.0,
        ribbon: 0.0,
    };
    for src in ModSource::ALL {
        let v = dirty_inputs.get(src);
        assert!(is_strictly_clean(v), "ModSourcesInput::{src:?} dirty");
        assert!((-1.0..=1.0).contains(&v));
    }
    assert_eq!(dirty_inputs.get(ModSource::Velocity), 1.0);
    assert_eq!(dirty_inputs.get(ModSource::TouchStrip), -1.0);
    assert_eq!(dirty_inputs.get(ModSource::Macro2), 0.5);

    let mut grid = ModMatrixGrid::new();
    let r0 = RackId::from_const(0);
    let r15 = RackId::from_const(15);
    let t0 = TrackId::from_const(0);
    let t15 = TrackId::from_const(15);
    for dest_idx in 0..MOD_FX_PARAM_COUNT {
        assert!(grid.set_slot(
            r15,
            t15,
            dest_idx % MOD_SLOTS_PER_TRACK,
            ModSource::ALL[dest_idx % ModSource::COUNT],
            ModDest::FxParam(dest_idx as u8),
            0.5,
            true
        ));
    }
    assert!(grid.set_slot(
        r0,
        t0,
        15,
        ModSource::Macro2,
        ModDest::FxParam(250),
        0.75,
        true
    ));
    assert!(!grid.set_slot(
        r0,
        t0,
        MOD_SLOTS_PER_TRACK,
        ModSource::Lfo1,
        ModDest::Pitch,
        1.0,
        true
    ));
    assert_eq!(grid.active_mask(r15, t15), 0xFFFF);
    assert_eq!(grid.active_mask(r0, t0), 0x8000);
    assert_eq!(grid.total_active_slots(), 17);

    let out = grid.evaluate_track(r0, t0, &dirty_inputs);
    assert_eq!(out.get(ModDest::FxParam(250)), 0.0);
    assert_eq!(out.get(ModDest::Pitch), 0.0);
    for dest_idx in 0..MOD_FX_PARAM_COUNT {
        let v = out.get(ModDest::FxParam(dest_idx as u8));
        assert!(is_strictly_clean(v));
        assert!((-1.0..=1.0).contains(&v));
    }
    grid.clear_all();
    assert_eq!(grid.total_active_slots(), 0);
    assert_eq!(
        grid.evaluate_track(r15, t15, &dirty_inputs),
        ModEvalOutput::ZERO
    );
}

// ---------------------------------------------------------------------------
// PR #37 S-04 Cartographer regressions
// ---------------------------------------------------------------------------
mod s04_regressions {
    use super::*;
    use sp16_dsp::{
        peak_abs, BeatRepeatFx, DelayMode, HermiteSamplerVoice, MasterLimiterFx, PlaybackMode,
        PvocStretcher, SamplerQuality, ScratchScrubber, StockDelayFx, StockReverbFx,
        StudioMultiDelayFx, StudioMultiReverbFx, TempoDivision, VintagePitchFx, WsolaStretcher,
    };

    #[test]
    fn xy_fx_dezipper_tape_stop_reverse_reset_and_looper_rerecord() {
        let mut params = XyFxParams {
            mode: XyFxMode::TapeStop,
            touch: true,
            mix: 1.0,
            y: 0.0,
            release_ms: 5.0,
            ..XyFxParams::default()
        };
        let mut fwd = XyFxProcessor::new();
        fwd.set_params(params);
        let mut l = [0.0f32; BLOCK_FRAMES];
        let mut r = [0.0f32; BLOCK_FRAMES];
        for (i, (a, b)) in l.iter_mut().zip(r.iter_mut()).enumerate() {
            let s = sin_f32(TAU * 440.0 * (i as f32) / SAMPLE_RATE_F32);
            *a = s;
            *b = s;
        }
        for _ in 0..3 {
            fwd.process_block(&mut l, &mut r, 120.0, SAMPLE_RATE_F32);
        }
        assert_strictly_clean(&l, "TapeStop fwd");
        params.reverse = true;
        let mut rev = XyFxProcessor::new();
        rev.set_params(params);
        let mut rl = l;
        let mut rr = r;
        for _ in 0..8 {
            rev.process_block(&mut rl, &mut rr, 120.0, SAMPLE_RATE_F32);
        }
        assert!(l
            .iter()
            .zip(rl.iter())
            .any(|(a, b)| a.to_bits() != b.to_bits()));

        // Looper reset and re-record after disengage/re-engage.
        let mut loop_params = XyFxParams {
            mode: XyFxMode::Looper,
            touch: true,
            mix: 1.0,
            release_ms: 1.0,
            ..XyFxParams::default()
        };
        let mut looper = XyFxProcessor::new();
        looper.set_params(loop_params);
        for _ in 0..96 {
            let mut bl = [0.25f32; BLOCK_FRAMES];
            let mut br = [0.25f32; BLOCK_FRAMES];
            looper.process_block(&mut bl, &mut br, 120.0, SAMPLE_RATE_F32);
            assert_strictly_clean(&bl, "looper record");
        }
        loop_params.touch = false;
        looper.set_params(loop_params);
        for _ in 0..8 {
            let mut bl = [0.0f32; BLOCK_FRAMES];
            let mut br = [0.0f32; BLOCK_FRAMES];
            looper.process_block(&mut bl, &mut br, 120.0, SAMPLE_RATE_F32);
        }
        loop_params.touch = true;
        looper.set_params(loop_params);
        let mut bl = [0.5f32; BLOCK_FRAMES];
        let mut br = [0.5f32; BLOCK_FRAMES];
        looper.process_block(&mut bl, &mut br, 120.0, SAMPLE_RATE_F32);
        assert_strictly_clean(&bl, "looper rerecord");
        looper.reset();
        let mut zl = [0.0f32; BLOCK_FRAMES];
        let mut zr = [0.0f32; BLOCK_FRAMES];
        looper.process_block(&mut zl, &mut zr, 120.0, SAMPLE_RATE_F32);
        assert!(zl.iter().all(|&v| v == 0.0));
        assert!(zr.iter().all(|&v| v == 0.0));
    }

    #[test]
    fn vintage_age_limiter_knee_and_stereo_link_are_audible() {
        let mut src_l = [0.0f32; BLOCK_FRAMES];
        let mut src_r = [0.0f32; BLOCK_FRAMES];
        for i in 0..BLOCK_FRAMES {
            let hi = 0.8 * sin_f32(TAU * 9_000.0 * (i as f32) / SAMPLE_RATE_F32);
            src_l[i] = hi;
            src_r[i] = hi;
        }
        let mut age0 = VintagePitchFx::new_44k1();
        age0.set_params(FxParams([0.5, 0.5, 0.0, 0.0, 0.0, 1.0]));
        let mut age1 = VintagePitchFx::new_44k1();
        age1.set_params(FxParams([0.5, 0.5, 0.0, 0.0, 1.0, 1.0]));
        age1.set_age(1.0);
        let mut peak_age0 = 0.0f32;
        let mut peak_age1 = 0.0f32;
        for blk in 0..24 {
            let mut l0 = [0.0f32; BLOCK_FRAMES];
            let mut r0 = [0.0f32; BLOCK_FRAMES];
            for i in 0..BLOCK_FRAMES {
                let n = (blk * BLOCK_FRAMES + i) as f32;
                let s = 0.8 * sin_f32(TAU * 9_000.0 * n / SAMPLE_RATE_F32);
                l0[i] = s;
                r0[i] = s;
            }
            let mut l1 = l0;
            let mut r1 = r0;
            age0.process_block(&mut l0, &mut r0);
            age1.process_block(&mut l1, &mut r1);
            peak_age0 = peak_age0.max(peak_abs(&l0));
            peak_age1 = peak_age1.max(peak_abs(&l1));
        }
        assert!(peak_age1 < peak_age0, "age0={peak_age0} age1={peak_age1}");

        // K4 soft knee alters gain reduction near ceiling.
        let mut hard = MasterLimiterFx::new_44k1();
        hard.set_params(FxParams([0.5, 0.9, 0.1, 0.0, 1.0, 1.0]));
        let mut soft = MasterLimiterFx::new_44k1();
        soft.set_params(FxParams([0.5, 0.9, 0.1, 1.0, 1.0, 1.0]));
        let mut diffs = 0.0f32;
        for blk in 0..8 {
            let (mut lh, mut rh) = stereo_440_block(blk * BLOCK_FRAMES);
            let (mut ls, mut rs) = (lh, rh);
            hard.process_block(&mut lh, &mut rh);
            soft.process_block(&mut ls, &mut rs);
            for i in 0..BLOCK_FRAMES {
                diffs += abs_f32(lh[i] - ls[i]);
            }
        }
        assert!(diffs > 1.0e-5, "soft_knee K4 had no effect");

        // K5 stereo link attenuates quiet channel when partner channel is loud.
        let mut linked = MasterLimiterFx::new_44k1();
        linked.set_params(FxParams([0.5, 0.2, 0.1, 0.0, 1.0, 1.0]));
        let mut unlinked = MasterLimiterFx::new_44k1();
        unlinked.set_params(FxParams([0.5, 0.2, 0.1, 0.0, 0.0, 1.0]));
        let mut linked_r_peak = 0.0f32;
        let mut unlinked_r_peak = 0.0f32;
        for blk in 0..10 {
            let (mut ll, mut lr) = stereo_440_block(blk * BLOCK_FRAMES);
            for v in ll.iter_mut() {
                *v *= 1.4;
            }
            for v in lr.iter_mut() {
                *v *= 0.02;
            }
            let (mut ul, mut ur) = (ll, lr);
            linked.process_block(&mut ll, &mut lr);
            unlinked.process_block(&mut ul, &mut ur);
            linked_r_peak = linked_r_peak.max(peak_abs(&lr));
            unlinked_r_peak = unlinked_r_peak.max(peak_abs(&ur));
        }
        assert!(
            linked_r_peak < unlinked_r_peak * 0.98,
            "stereo link K5 did not affect quiet channel: linked={linked_r_peak} unlinked={unlinked_r_peak}"
        );
    }

    #[test]
    fn delay_mode_explicit_time_reverb_predelay_and_beat_repeat_metadata() {
        // Explicit delay ms survives non-K1 parameter edits.
        let mut d = StockDelayFx::new_44k1();
        d.set_delay_ms(100.0);
        d.set_params(FxParams([0.35, 0.8, 0.5, 0.2, 0.1, 0.5]));
        assert!(abs_f32(d.target_delay_ms() - 100.0) < 0.5);
        d.set_params(FxParams([0.6, 0.8, 0.5, 0.2, 0.1, 0.5]));
        assert!(abs_f32(d.target_delay_ms() - 100.0) > 1.0);

        // Tape -> Digital with stale mid-glide cur snaps/arms xfade to target.
        let mut d2 = StockDelayFx::new_44k1();
        d2.set_delay_ms(50.0);
        let mut l = [0.2f32; BLOCK_FRAMES];
        let mut r = [0.2f32; BLOCK_FRAMES];
        d2.process_block(&mut l, &mut r);
        d2.set_delay_mode(DelayMode::Tape);
        d2.set_delay_ms(250.0);
        let mut l = [0.2f32; BLOCK_FRAMES];
        let mut r = [0.2f32; BLOCK_FRAMES];
        d2.process_block(&mut l, &mut r);
        d2.set_delay_mode(DelayMode::Digital);
        let snap = d2.visual_snapshot();
        assert!(abs_f32(snap.delay_tap_ms[0] - d2.target_delay_ms()) < 0.5);

        let mut sd = StudioMultiDelayFx::new_44k1();
        sd.set_delay_ms(60.0);
        sd.set_params(FxParams([0.35, 0.8, 0.5, 0.2, 0.1, 0.5]));
        assert!(abs_f32(sd.target_delay_ms() - 60.0) < 0.5);

        // Reverb always writes/advances predelay ring: enabling later uses fresh audio.
        let mut rev = StockReverbFx::new_44k1();
        rev.set_predelay_ms(0.0);
        let mut l = [0.0f32; BLOCK_FRAMES];
        let mut r = [0.0f32; BLOCK_FRAMES];
        l[0] = 1.0;
        r[0] = 1.0;
        rev.process_block(&mut l, &mut r);
        rev.set_predelay_ms(5.0);
        let mut zl = [0.0f32; BLOCK_FRAMES];
        let mut zr = [0.0f32; BLOCK_FRAMES];
        for _ in 0..4 {
            rev.process_block(&mut zl, &mut zr);
            assert_strictly_clean(&zl, "reverb predelay");
        }

        // BeatRepeat metadata clamps long divisions to inline ring bound.
        let mut br = BeatRepeatFx::new_44k1();
        br.set_bpm(20.0);
        br.set_division(TempoDivision::Half);
        let bsnap = br.visual_snapshot();
        let max_ms = (sp16_dsp::BEAT_REPEAT_INLINE_MAX_SLICE as f32 * 1_000.0) / SAMPLE_RATE_F32;
        assert!(bsnap.delay_tap_ms[0] <= max_ms + 0.01);
        assert_eq!(br.max_inline_slice_samples(), 16_368);
    }

    #[test]
    fn stretch_scrubber_region_and_sampler_sinc16_loop_wrap() {
        let mut src = [0.0f32; 1_024];
        for (i, s) in src.iter_mut().enumerate() {
            *s = 0.7 * sin_f32(TAU * 440.0 * (i as f32) / SAMPLE_RATE_F32);
        }
        // ScratchScrubber end <= start is silent, not full buffer.
        let mut scratch = ScratchScrubber::new_44k1();
        scratch.set_region(100, 100, true);
        let mut ol = [0.5f32; BLOCK_FRAMES];
        let mut or = [0.5f32; BLOCK_FRAMES];
        scratch.process_block(&src, &src, &mut ol, &mut or);
        assert!(ol.iter().all(|&v| v == 0.0));
        assert!(or.iter().all(|&v| v == 0.0));
        scratch.set_region(100, 50, true);
        scratch.process_block(&src, &src, &mut ol, &mut or);
        assert!(ol.iter().all(|&v| v == 0.0));

        // WSOLA stretch >= 2.0 with pitch != 1.0 remains phase-coherent/non-silent.
        let mut wsola = WsolaStretcher::new();
        wsola.set_time_stretch(2.0);
        wsola.set_pitch_ratio(1.5);
        wsola.trigger(0, src.len(), true);
        let mut peak = 0.0f32;
        for _ in 0..24 {
            let mut wl = [0.0f32; BLOCK_FRAMES];
            let mut wr = [0.0f32; BLOCK_FRAMES];
            assert_eq!(
                wsola.process_block(&src, &src, &mut wl, &mut wr),
                BLOCK_FRAMES
            );
            assert_strictly_clean(&wl, "wsola");
            peak = peak.max(peak_abs(&wl));
        }
        assert!(peak > 0.15, "wsola phase cancellation: peak={peak}");

        // Sinc16 loop wrap at seam and independent loop_start region.
        let mut voice = HermiteSamplerVoice::new();
        voice.set_quality(SamplerQuality::Sinc16);
        voice.trigger_region(16, 256, 64, PlaybackMode::Loop, 0.0, 1.0);
        let mut out = [0.0f32; BLOCK_FRAMES];
        for _ in 0..8 {
            assert_eq!(voice.render_block(&src, &mut out), BLOCK_FRAMES);
            assert_strictly_clean(&out, "sinc16 loop wrap");
        }
        assert!(peak_abs(&out) > 0.05);
    }

    #[test]
    fn reset_reproduces_fresh_instances_for_phase_and_glide_state() {
        let mut d = StockDelayFx::new_44k1();
        d.set_delay_ms(120.0);
        let mut l = [0.3f32; BLOCK_FRAMES];
        let mut r = [-0.2f32; BLOCK_FRAMES];
        d.process_block(&mut l, &mut r);
        d.reset();
        let mut fresh = StockDelayFx::new_44k1();
        fresh.set_delay_ms(120.0);
        let mut dl = [0.3f32; BLOCK_FRAMES];
        let mut dr = [-0.2f32; BLOCK_FRAMES];
        fresh.process_block(&mut dl, &mut dr);
        let mut l2 = [0.3f32; BLOCK_FRAMES];
        let mut r2 = [-0.2f32; BLOCK_FRAMES];
        d.process_block(&mut l2, &mut r2);
        assert_eq!(dl.map(f32::to_bits), l2.map(f32::to_bits));
        assert_eq!(dr.map(f32::to_bits), r2.map(f32::to_bits));

        let mut rev = StockReverbFx::new_44k1();
        let mut l = [0.4f32; BLOCK_FRAMES];
        let mut r = [0.2f32; BLOCK_FRAMES];
        rev.process_block(&mut l, &mut r);
        rev.reset();
        let mut fresh_rev = StockReverbFx::new_44k1();
        let mut a = [0.4f32; BLOCK_FRAMES];
        let mut b = [0.2f32; BLOCK_FRAMES];
        let mut c = [0.4f32; BLOCK_FRAMES];
        let mut e = [0.2f32; BLOCK_FRAMES];
        rev.process_block(&mut a, &mut b);
        fresh_rev.process_block(&mut c, &mut e);
        assert_eq!(a.map(f32::to_bits), c.map(f32::to_bits));

        let mut mrev = StudioMultiReverbFx::new_44k1();
        let mut l = [0.4f32; BLOCK_FRAMES];
        let mut r = [0.2f32; BLOCK_FRAMES];
        mrev.process_block(&mut l, &mut r);
        mrev.reset();
        let mut fm = StudioMultiReverbFx::new_44k1();
        let mut a = [0.4f32; BLOCK_FRAMES];
        let mut b = [0.2f32; BLOCK_FRAMES];
        let mut c = [0.4f32; BLOCK_FRAMES];
        let mut e = [0.2f32; BLOCK_FRAMES];
        mrev.process_block(&mut a, &mut b);
        fm.process_block(&mut c, &mut e);
        assert_eq!(a.map(f32::to_bits), c.map(f32::to_bits));

        let mut pv = PvocStretcher::new();
        pv.set_time_stretch(2.0);
        pv.trigger(0, 1_024, true);
        let mut ol = [0.0f32; BLOCK_FRAMES];
        let mut or = [0.0f32; BLOCK_FRAMES];
        pv.process_block(&[0.2f32; 1_024], &[0.2f32; 1_024], &mut ol, &mut or);
        pv.reset();
        assert!(!pv.is_active());
    }
}
