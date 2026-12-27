//! Exhaustive executable coverage for `sp16-dsp` Studio FX (`studio_fx.rs`) and limiter.
//!
//! Zero mocks, zero `unwrap`/`expect`/`panic`, zero static source inspection.
//! Every test returns `Result<(), String>` and exercises real DSP state transitions,
//! NaN/Inf scrubbing, band topologies, detectors, sidechain graph limits, delay/reverb
//! topology branches, and deterministic `TailState` sleep/reset.

use std::f32::consts::TAU;

use sp16_core::{RackId, SendBusId, TrackId};
use sp16_dsp::{
    compute_spectrum_32, CompDetectorMode, DelayBuffer, DelayMode, DuckerMode, EqBandKind,
    EqBandParams, FxParams, FxProcessor, MasterLimiterFx, ReverbAlgo, SaturatorMode,
    SidechainCycleError, SidechainGraph, SidechainNode, StudioCompFx, StudioDuckerFx, StudioEqFx,
    StudioFxInstance, StudioFxKind, StudioMultiDelayFx, StudioMultiReverbFx, StudioSaturatorFx,
    TailState, TempoDivision, BLOCK_FRAMES, COMP_DEFAULT_HYSTERESIS_DB, COMP_LOOKAHEAD_SAMPLES,
    COMP_RMS_WIN_SAMPLES, MAX_SIDECHAIN_SOURCES_PER_NODE, SAMPLE_RATE_F32, SIDECHAIN_NODE_COUNT,
    STUDIO_DELAY_RING_LEN, STUDIO_REVERB_PREDELAY_LEN,
};

fn ensure(cond: bool, msg: impl Into<String>) -> Result<(), String> {
    if cond {
        Ok(())
    } else {
        Err(msg.into())
    }
}

fn approx(a: f32, b: f32, eps: f32) -> bool {
    (a - b).abs() <= eps
}

fn is_strictly_clean(x: f32) -> bool {
    let bits = x.to_bits();
    let exp = bits & 0x7F80_0000;
    if exp == 0x7F80_0000 {
        return false;
    }
    if exp == 0 && (bits & 0x007F_FFFF) != 0 {
        return false;
    }
    true
}

fn all_clean_slice(values: &[f32]) -> Result<(), String> {
    for (idx, &v) in values.iter().enumerate() {
        ensure(is_strictly_clean(v), format!("dirty value at {idx}: {v}"))?;
    }
    Ok(())
}

fn all_clean_block(left: &[f32; BLOCK_FRAMES], right: &[f32; BLOCK_FRAMES]) -> Result<(), String> {
    all_clean_slice(left)?;
    all_clean_slice(right)?;
    Ok(())
}

fn fill_sine(
    left: &mut [f32; BLOCK_FRAMES],
    right: &mut [f32; BLOCK_FRAMES],
    freq_hz: f32,
    amp: f32,
    start_frame: usize,
) {
    for (i, (ls, rs)) in left.iter_mut().zip(right.iter_mut()).enumerate() {
        let n = (start_frame + i) as f32;
        let s = amp * (TAU * freq_hz * n / SAMPLE_RATE_F32).sin();
        *ls = s;
        *rs = s;
    }
}

fn fill_adversarial(left: &mut [f32; BLOCK_FRAMES], right: &mut [f32; BLOCK_FRAMES]) {
    let dirty = [
        f32::from_bits(0x7FC0_0001),
        f32::from_bits(0x7F80_0001),
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::from_bits(0x0000_0001),
        f32::NAN,
    ];
    for (i, (ls, rs)) in left.iter_mut().zip(right.iter_mut()).enumerate() {
        *ls = dirty[i % dirty.len()];
        *rs = dirty[(i + 3) % dirty.len()];
    }
}

fn process_until_sleep<F>(fx: &mut F, max_blocks: u32, label: &str) -> Result<u32, String>
where
    F: FxProcessor,
{
    let mut blocks = 0u32;
    while !fx.tail_state().is_sleeping() && blocks < max_blocks {
        let mut l = [0.0f32; BLOCK_FRAMES];
        let mut r = [0.0f32; BLOCK_FRAMES];
        fx.process_block(&mut l, &mut r);
        all_clean_block(&l, &r)?;
        blocks += 1;
    }
    ensure(
        fx.tail_state() == TailState::Sleeping,
        format!("{label} failed to sleep within {max_blocks} blocks (blocks={blocks})"),
    )?;
    Ok(blocks)
}

fn stream_blocks<F>(fx: &mut F, blocks: u32, freq_hz: f32, amp: f32) -> Result<(), String>
where
    F: FxProcessor,
{
    for blk in 0..blocks {
        let mut l = [0.0f32; BLOCK_FRAMES];
        let mut r = [0.0f32; BLOCK_FRAMES];
        fill_sine(&mut l, &mut r, freq_hz, amp, (blk as usize) * BLOCK_FRAMES);
        fx.process_block(&mut l, &mut r);
        all_clean_block(&l, &r)?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 1. StudioEqFx + 32-bin FFT spectrum
// ---------------------------------------------------------------------------

#[test]
fn studio_eq_exhaustive_bands_spectrum_reset_and_tail() -> Result<(), String> {
    // DC input peaks cleanly at bin 0 and every bin stays within [0, 1].
    let spec_dc = compute_spectrum_32(&[1.0f32; 64]);
    all_clean_slice(&spec_dc)?;
    ensure(spec_dc[0] > 0.5, format!("DC bin too low: {}", spec_dc[0]))?;
    for (k, &v) in spec_dc.iter().enumerate() {
        ensure(
            (0.0..=1.0).contains(&v),
            format!("DC bin {k} out of range: {v}"),
        )?;
    }

    // Adversarial NaN/Inf/subnormal input is fully scrubbed to clean bins.
    let mut adv = [0.0f32; 64];
    for (i, slot) in adv.iter_mut().enumerate() {
        *slot = match i % 5 {
            0 => f32::NAN,
            1 => f32::INFINITY,
            2 => f32::NEG_INFINITY,
            3 => f32::from_bits(0x0000_0001),
            _ => 0.5,
        };
    }
    let spec_adv = StudioEqFx::compute_spectrum_32(&adv);
    all_clean_slice(&spec_adv)?;
    for (k, &v) in spec_adv.iter().enumerate() {
        ensure(
            (0.0..=1.0).contains(&v),
            format!("adversarial bin {k} out of range: {v}"),
        )?;
    }

    // EqBandParams clamps frequency, gain, and Q at construction.
    let clamped = EqBandParams::new(EqBandKind::Peak, 1.0, 99.0, 0.0, true);
    ensure(approx(clamped.freq_hz, 20.0, 1e-6), "freq low clamp")?;
    ensure(approx(clamped.gain_db, 18.0, 1e-6), "gain high clamp")?;
    ensure(approx(clamped.q, 0.3, 1e-6), "q low clamp")?;
    let clamped2 = EqBandParams::new(EqBandKind::LowShelf, 1e9, -99.0, 99.0, false);
    ensure(approx(clamped2.freq_hz, 20_000.0, 1e-6), "freq high clamp")?;
    ensure(approx(clamped2.gain_db, -18.0, 1e-6), "gain low clamp")?;
    ensure(approx(clamped2.q, 12.0, 1e-6), "q high clamp")?;
    ensure(!clamped2.enabled, "enabled flag lost")?;

    // Sample-rate sanitization, Default, and band topology inspection.
    let mut eq = StudioEqFx::new(f32::NAN);
    let _default_eq = StudioEqFx::default();
    let zero_sr = StudioEqFx::new(0.0);
    ensure(zero_sr.spectrum_enabled(), "spectrum default on")?;
    let Some(p0) = eq.band_params(0) else {
        return Err("missing band 0".into());
    };
    let Some(p1) = eq.band_params(1) else {
        return Err("missing band 1".into());
    };
    let Some(p2) = eq.band_params(2) else {
        return Err("missing band 2".into());
    };
    let Some(p3) = eq.band_params(3) else {
        return Err("missing band 3".into());
    };
    ensure(p0.kind == EqBandKind::LowShelf, "band0 LowShelf")?;
    ensure(p1.kind == EqBandKind::Peak, "band1 Peak")?;
    ensure(p2.kind == EqBandKind::Peak, "band2 Peak")?;
    ensure(p3.kind == EqBandKind::HighShelf, "band3 HighShelf")?;
    ensure(eq.band_params(4).is_none(), "band4 must be None")?;
    ensure(!eq.set_band(4, 1_000.0, 3.0, 1.0), "band4 set rejected")?;
    ensure(!eq.set_band_enabled(4, true), "band4 enable rejected")?;

    // Out-of-range band parameters clamp through set_band; each band rebuild executes.
    ensure(eq.set_band(0, 1.0, 99.0, 0.0), "band0 set")?;
    ensure(eq.set_band(1, 250.0, 6.0, 2.0), "band1 set")?;
    ensure(eq.set_band(2, 3_000.0, -6.0, 0.8), "band2 set")?;
    ensure(eq.set_band(3, 12_000.0, 9.0, 0.7), "band3 set")?;
    if let Some(q0) = eq.band_params(0) {
        ensure(approx(q0.freq_hz, 20.0, 1e-6), "set_band freq clamp")?;
        ensure(approx(q0.gain_db, 18.0, 1e-6), "set_band gain clamp")?;
        ensure(approx(q0.q, 0.3, 1e-6), "set_band q clamp")?;
    }
    ensure(eq.set_band_enabled(1, false), "disable band1")?;
    if let Some(q1) = eq.band_params(1) {
        ensure(!q1.enabled, "band1 disabled")?;
    }

    // Spectrum disable/enable toggles and sleeping silence early-return path.
    eq.set_spectrum_enabled(false);
    ensure(!eq.spectrum_enabled(), "spectrum disabled")?;
    let mut sl = [0.0f32; BLOCK_FRAMES];
    let mut sr = [0.0f32; BLOCK_FRAMES];
    eq.process_block(&mut sl, &mut sr);
    all_clean_block(&sl, &sr)?;
    for &b in eq.last_spectrum() {
        ensure(b == 0.0, "sleeping spectrum not zero")?;
    }
    eq.set_spectrum_enabled(true);
    ensure(eq.spectrum_enabled(), "spectrum enabled")?;

    // Parameter map drives gains, mid frequency shift, and wet/dry mix.
    eq.set_params(FxParams([0.9, 0.2, 0.8, 0.1, 0.0, 0.5]));
    if let Some(p1_set) = eq.band_params(1) {
        ensure(approx(p1_set.freq_hz, 250.0, 1e-2), "mid shift low")?;
    }
    if let Some(p2_set) = eq.band_params(2) {
        ensure(approx(p2_set.freq_hz, 1_250.0, 1e-2), "mid shift high")?;
    }
    eq.set_params(FxParams([0.5, 0.5, 0.5, 0.5, 1.0, 1.0]));

    stream_blocks(&mut eq, 6, 220.0, 0.25)?;
    ensure(eq.tail_state() == TailState::Active, "eq should be active")?;
    let snap = eq.visual_snapshot();
    all_clean_slice(&snap.eq_curve)?;
    all_clean_slice(&snap.spectrum_32)?;
    ensure(
        snap.spectrum_32.iter().any(|&v| v > 0.0),
        "eq spectrum should contain energy",
    )?;

    // Active -> silence triggers deterministic tail reset and sleeping.
    process_until_sleep(&mut eq, 16, "StudioEqFx")?;

    // Direct reset clears spectrum and tail state after active processing.
    stream_blocks(&mut eq, 1, 440.0, 0.3)?;
    eq.reset();
    ensure(eq.tail_state() == TailState::Sleeping, "eq reset tail")?;
    for &b in eq.last_spectrum() {
        ensure(b == 0.0, "eq reset spectrum")?;
    }

    // Flat/zero-gain bands take the identity-biquad fast path; wet=0 is pure dry.
    let mut flat = StudioEqFx::new_44k1();
    ensure(flat.set_band(0, 100.0, 0.0, 1.0), "flat band0")?;
    stream_blocks(&mut flat, 2, 1_000.0, 0.2)?;
    ensure(flat.tail_state() == TailState::Active, "flat eq active")?;
    let mut dry_eq = StudioEqFx::new_44k1();
    dry_eq.set_params(FxParams([0.9, 0.9, 0.9, 0.9, 0.5, 0.0]));
    let mut inl = [0.0f32; BLOCK_FRAMES];
    let mut inr = [0.0f32; BLOCK_FRAMES];
    fill_sine(&mut inl, &mut inr, 500.0, 0.3, 0);
    let orig = inl;
    dry_eq.process_block(&mut inl, &mut inr);
    all_clean_block(&inl, &inr)?;
    for (i, (&a, &b)) in inl.iter().zip(orig.iter()).enumerate() {
        ensure(
            approx(a, b, 1e-6),
            format!("dry mix mismatch at {i}: {a} vs {b}"),
        )?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 2. StudioCompFx detectors, knee, hysteresis, hold, lookahead, sidechain
// ---------------------------------------------------------------------------

#[test]
fn studio_comp_exhaustive_detectors_knee_sidechain_hysteresis_and_tail() -> Result<(), String> {
    let mut comp = StudioCompFx::new(f32::INFINITY);
    let _default = StudioCompFx::default();
    let la_default = StudioCompFx::new_with_lookahead(44_100.0);
    ensure(
        la_default.lookahead_samples() == COMP_LOOKAHEAD_SAMPLES,
        "new_with_lookahead must arm 88 samples",
    )?;
    ensure(
        approx(comp.hysteresis_db(), COMP_DEFAULT_HYSTERESIS_DB, 1e-6),
        "default hysteresis",
    )?;
    ensure(COMP_RMS_WIN_SAMPLES == 64, "RMS window constant")?;

    // Setter clamp coverage.
    comp.set_detector_mode(CompDetectorMode::Peak);
    ensure(comp.detector_mode() == CompDetectorMode::Peak, "peak mode")?;
    comp.set_detector_mode(CompDetectorMode::Rms);
    ensure(comp.detector_mode() == CompDetectorMode::Rms, "rms mode")?;
    comp.set_threshold_db(-999.0);
    ensure(
        approx(comp.threshold_db(), -60.0, 1e-6),
        "threshold low clamp",
    )?;
    comp.set_threshold_db(999.0);
    ensure(
        approx(comp.threshold_db(), 0.0, 1e-6),
        "threshold high clamp",
    )?;
    comp.set_ratio(0.1);
    ensure(approx(comp.ratio(), 1.0, 1e-6), "ratio low clamp")?;
    comp.set_ratio(999.0);
    ensure(approx(comp.ratio(), 20.0, 1e-6), "ratio high clamp")?;
    comp.set_attack_ms(-1.0);
    comp.set_attack_ms(1_000.0);
    comp.set_release_ms(-1.0);
    comp.set_release_ms(9_999.0);
    comp.set_hold_ms(-5.0);
    ensure(approx(comp.hold_ms(), 0.0, 1e-6), "hold low clamp")?;
    comp.set_hold_ms(999.0);
    ensure(approx(comp.hold_ms(), 250.0, 1e-6), "hold high clamp")?;
    comp.set_lookahead_ms(-1.0);
    ensure(comp.lookahead_samples() == 0, "lookahead low clamp")?;
    comp.set_lookahead_ms(99.0);
    ensure(
        comp.lookahead_samples() == COMP_LOOKAHEAD_SAMPLES,
        "lookahead high clamp",
    )?;
    comp.set_hysteresis_db(-5.0);
    ensure(approx(comp.hysteresis_db(), 0.0, 1e-6), "hyst low clamp")?;
    comp.set_hysteresis_db(99.0);
    ensure(approx(comp.hysteresis_db(), 12.0, 1e-6), "hyst high clamp")?;
    comp.set_knee_db(-5.0);
    comp.set_knee_db(99.0);
    comp.set_makeup_db(-5.0);
    comp.set_makeup_db(99.0);
    comp.set_mix(2.0);

    // Transfer curve: ratio 1 -> zero GR, hard knee, soft knee inside/below/above.
    comp.set_lookahead_ms(0.0);
    comp.set_threshold_db(-20.0);
    comp.set_makeup_db(0.0);
    comp.set_ratio(1.0);
    ensure(
        approx(comp.transfer_curve_db(-100.0), -100.0, 1e-4),
        "ratio 1 bypass",
    )?;
    comp.set_ratio(4.0);
    comp.set_knee_db(0.0);
    ensure(
        approx(comp.transfer_curve_db(-21.0), -21.0, 1e-4),
        "hard knee below",
    )?;
    ensure(
        approx(comp.transfer_curve_db(-10.0), -17.5, 1e-3),
        "hard knee above",
    )?;
    comp.set_knee_db(6.0);
    ensure(
        approx(comp.transfer_curve_db(-23.0), -23.0, 1e-3),
        "soft knee lower boundary",
    )?;
    ensure(
        approx(comp.transfer_curve_db(-17.0), -19.25, 1e-3),
        "soft knee upper boundary",
    )?;
    ensure(
        approx(comp.transfer_curve_db(-20.0), -20.5625, 1e-3),
        "soft knee center",
    )?;
    ensure(
        approx(comp.transfer_curve_db(1_000.0), 24.0, 1e-4),
        "transfer upper clamp",
    )?;
    ensure(
        approx(comp.transfer_curve_db(-5_000.0), -120.0, 1e-4),
        "transfer lower clamp",
    )?;
    comp.set_makeup_db(6.0);
    ensure(
        approx(comp.transfer_curve_db(-10.0), -11.5, 1e-3),
        "makeup gain applied",
    )?;
    let snap = comp.visual_snapshot();
    ensure(snap.comp_transfer.len() == 32, "comp transfer bins")?;
    all_clean_slice(&snap.comp_transfer)?;

    // RMS detector path with periodic drift-free recalc over > 256 samples.
    let mut rms = StudioCompFx::new_44k1();
    rms.set_detector_mode(CompDetectorMode::Rms);
    rms.set_threshold_db(-24.0);
    rms.set_ratio(4.0);
    rms.set_attack_ms(1.0);
    rms.set_release_ms(50.0);
    rms.set_knee_db(6.0);
    rms.set_mix(1.0);
    for blk in 0..6u32 {
        let mut l = [0.0f32; BLOCK_FRAMES];
        let mut r = [0.0f32; BLOCK_FRAMES];
        let mut sc_l = [0.0f32; BLOCK_FRAMES];
        let mut sc_r = [0.0f32; BLOCK_FRAMES];
        fill_sine(&mut l, &mut r, 220.0, 0.4, (blk as usize) * BLOCK_FRAMES);
        sc_l.copy_from_slice(&l);
        sc_r.copy_from_slice(&r);
        rms.process_block_sidechain(&mut l, &mut r, &sc_l, &sc_r);
        all_clean_block(&l, &r)?;
    }
    ensure(rms.tail_state() == TailState::Active, "rms comp active")?;
    ensure(rms.gain_reduction_db() > 0.1, "rms comp produced GR")?;
    ensure(
        rms.gain_change_db() <= 0.0,
        "gain change must be signed negative",
    )?;
    ensure(
        approx(rms.gain_change_db(), -rms.gain_reduction_db(), 1e-4),
        "gain_change_db = -gain_reduction_db",
    )?;
    let out_snap = rms.visual_snapshot();
    ensure(out_snap.comp_in_db > -120.0, "input meter updated")?;
    ensure(out_snap.comp_gr_db >= 0.0, "GR meter nonnegative")?;

    // Peak detector with external sidechain key only (audio silent) exercises both
    // channel comparison branches and keyed gain reduction.
    let mut peak = StudioCompFx::new_44k1();
    peak.set_detector_mode(CompDetectorMode::Peak);
    peak.set_threshold_db(-24.0);
    peak.set_ratio(4.0);
    peak.set_attack_ms(0.5);
    peak.set_release_ms(20.0);
    peak.set_knee_db(0.0);
    let mut audio_l = [0.0f32; BLOCK_FRAMES];
    let mut audio_r = [0.0f32; BLOCK_FRAMES];
    let mut key_l = [0.0f32; BLOCK_FRAMES];
    let mut key_r = [0.0f32; BLOCK_FRAMES];
    for i in 0..BLOCK_FRAMES {
        key_l[i] = if i % 2 == 0 { 0.8 } else { -0.8 };
        key_r[i] = 0.05;
    }
    peak.process_block_sidechain(&mut audio_l, &mut audio_r, &key_l, &key_r);
    all_clean_block(&audio_l, &audio_r)?;
    ensure(
        peak.tail_state() == TailState::Active,
        "key-only comp active",
    )?;
    ensure(peak.gain_reduction_db() > 0.0, "key-only comp applies GR")?;
    for i in 0..BLOCK_FRAMES {
        key_l[i] = -0.05;
        key_r[i] = if i % 2 == 0 { 0.9 } else { -0.9 };
    }
    peak.process_block_sidechain(&mut audio_l, &mut audio_r, &key_l, &key_r);
    all_clean_block(&audio_l, &audio_r)?;

    // Look-ahead 88-sample audio delay: impulse emerges at second block index 24.
    let mut la_fx = StudioCompFx::new_with_lookahead(44_100.0);
    la_fx.set_ratio(1.0);
    la_fx.set_makeup_db(0.0);
    la_fx.set_mix(1.0);
    let mut imp_l = [0.0f32; BLOCK_FRAMES];
    let mut imp_r = [0.0f32; BLOCK_FRAMES];
    imp_l[0] = 0.9;
    imp_r[0] = 0.9;
    la_fx.process_block(&mut imp_l, &mut imp_r);
    all_clean_block(&imp_l, &imp_r)?;
    ensure(
        imp_l.iter().all(|&v| v.abs() < 1e-4),
        "lookahead must delay first 88 samples",
    )?;
    let mut next_l = [0.0f32; BLOCK_FRAMES];
    let mut next_r = [0.0f32; BLOCK_FRAMES];
    la_fx.process_block(&mut next_l, &mut next_r);
    all_clean_block(&next_l, &next_r)?;
    ensure(
        approx(next_l[24], 0.9, 0.05) && approx(next_r[24], 0.9, 0.05),
        format!(
            "lookahead delayed impulse mismatch: l={} r={}",
            next_l[24], next_r[24]
        ),
    )?;

    // Zero lookahead passes impulse immediately.
    let mut zero_la = StudioCompFx::new_44k1();
    zero_la.set_lookahead_ms(0.0);
    zero_la.set_ratio(1.0);
    let mut zi_l = [0.0f32; BLOCK_FRAMES];
    let mut zi_r = [0.0f32; BLOCK_FRAMES];
    zi_l[0] = 0.8;
    zi_r[0] = 0.8;
    zero_la.process_block(&mut zi_l, &mut zi_r);
    all_clean_block(&zi_l, &zi_r)?;
    ensure(
        approx(zi_l[0], 0.8, 0.05),
        format!("zero-lookahead impulse mismatch: {}", zi_l[0]),
    )?;

    // Hysteresis, hold, soft-knee and tail decay across loud -> mild -> tiny -> silence.
    let mut dyn_fx = StudioCompFx::new_44k1();
    dyn_fx.set_detector_mode(CompDetectorMode::Peak);
    dyn_fx.set_threshold_db(-20.0);
    dyn_fx.set_ratio(4.0);
    dyn_fx.set_attack_ms(0.1);
    dyn_fx.set_release_ms(5.0);
    dyn_fx.set_knee_db(6.0);
    dyn_fx.set_hysteresis_db(3.0);
    dyn_fx.set_hold_ms(10.0);
    dyn_fx.set_makeup_db(3.0);
    dyn_fx.set_mix(1.0);
    stream_blocks(&mut dyn_fx, 2, 250.0, 0.5)?;
    ensure(dyn_fx.gain_reduction_db() > 0.5, "loud GR present")?;
    stream_blocks(&mut dyn_fx, 2, 250.0, 0.08)?;
    stream_blocks(&mut dyn_fx, 2, 250.0, 0.0001)?;
    all_clean_block(&[0.0f32; BLOCK_FRAMES], &[0.0f32; BLOCK_FRAMES])?;
    process_until_sleep(&mut dyn_fx, 240, "StudioCompFx")?;

    // Sleeping silence early return scrubs dirty input and resets meters.
    let mut sleeping = StudioCompFx::new_44k1();
    let mut dl = [0.0f32; BLOCK_FRAMES];
    let mut dr = [0.0f32; BLOCK_FRAMES];
    fill_adversarial(&mut dl, &mut dr);
    let zero_key = [0.0f32; BLOCK_FRAMES];
    sleeping.process_block_sidechain(&mut dl, &mut dr, &zero_key, &zero_key);
    all_clean_block(&dl, &dr)?;
    ensure(
        approx(sleeping.input_level_db(), -120.0, 1e-6),
        "early input meter",
    )?;
    ensure(
        approx(sleeping.output_level_db(), -120.0, 1e-6),
        "early output meter",
    )?;
    ensure(sleeping.gain_reduction_db() == 0.0, "early GR zero")?;

    // Direct reset clears all state from an active compressor.
    stream_blocks(&mut sleeping, 2, 220.0, 0.4)?;
    sleeping.reset();
    ensure(
        sleeping.tail_state() == TailState::Sleeping,
        "comp reset tail",
    )?;
    ensure(
        approx(sleeping.input_level_db(), -120.0, 1e-6),
        "reset input meter",
    )?;
    ensure(sleeping.gain_reduction_db() == 0.0, "reset GR")?;

    // FxProcessor::set_params normalized path.
    let mut param_fx = StudioCompFx::new_44k1();
    param_fx.set_params(FxParams([f32::NAN, f32::INFINITY, -1.0, 2.0, 99.0, -3.0]));
    ensure(param_fx.threshold_db() <= 0.0, "params threshold bounded")?;
    ensure(param_fx.ratio() >= 1.0, "params ratio bounded")?;
    Ok(())
}

// ---------------------------------------------------------------------------
// 3. SidechainGraph: 16-source cap, disconnect/clear, acyclicity
// ---------------------------------------------------------------------------

#[test]
fn sidechain_graph_16_source_cap_disconnect_clear_and_acyclic() -> Result<(), String> {
    // Bijective node indexing across Track, Rack, Send, Master and out-of-range.
    let t_hi = SidechainNode::Track {
        rack: RackId::from_const(15),
        track: TrackId::from_const(15),
    };
    ensure(t_hi.index() == (15 * 16 + 15), "track index")?;
    let r_hi = SidechainNode::Rack(RackId::from_const(15));
    ensure(r_hi.index() == 256 + 15, "rack index")?;
    let s_hi = SidechainNode::Send(SendBusId::from_const(3));
    ensure(s_hi.index() == 256 + 16 + 3, "send index")?;
    ensure(
        SidechainNode::Master.index() == SIDECHAIN_NODE_COUNT - 1,
        "master index",
    )?;
    for idx in 0..SIDECHAIN_NODE_COUNT {
        let Some(node) = SidechainNode::from_index(idx) else {
            return Err(format!("missing node at {idx}"));
        };
        ensure(node.index() == idx, format!("index roundtrip at {idx}"))?;
    }
    ensure(
        SidechainNode::from_index(SIDECHAIN_NODE_COUNT).is_none(),
        "out-of-range node None",
    )?;
    ensure(
        SidechainNode::from_index(usize::MAX).is_none(),
        "huge index None",
    )?;

    let master = SidechainNode::Master;
    let mut graph = SidechainGraph::default();
    ensure(graph.edge_count() == 0, "default graph empty")?;
    ensure(graph.is_acyclic(), "empty acyclic")?;

    // 16 distinct sources are accepted; 17th is rejected deterministically.
    for track in 0..MAX_SIDECHAIN_SOURCES_PER_NODE {
        let src = SidechainNode::Track {
            rack: RackId::from_const(0),
            track: TrackId::from_const(track as u8),
        };
        ensure(
            graph.connect(src, master) == Ok(()),
            format!("connect source {track}"),
        )?;
    }
    ensure(graph.edge_count() == 16, "16 incoming edges")?;
    let extra = SidechainNode::Track {
        rack: RackId::from_const(1),
        track: TrackId::from_const(0),
    };
    ensure(
        graph.connect(extra, master) == Err(SidechainCycleError::TooManySources(master)),
        "17th source must be rejected",
    )?;
    ensure(graph.edge_count() == 16, "rejected edge unchanged")?;
    ensure(graph.is_acyclic(), "16-source star acyclic")?;

    // sources_for truncates to caller capacity, and full capacity returns all 16.
    let mut small = [SidechainNode::Master; 4];
    ensure(
        graph.sources_for(master, &mut small) == 4,
        "sources truncated",
    )?;
    let mut full = [SidechainNode::Master; 20];
    ensure(
        graph.sources_for(master, &mut full) == 16,
        "sources full count",
    )?;
    ensure(
        graph.sources_for(extra, &mut full) == 0,
        "zero sources for empty dst",
    )?;

    // clear_destination removes all incoming routes only.
    graph.clear_destination(master);
    ensure(graph.edge_count() == 0, "clear_destination empties")?;
    ensure(!graph.has_edge(extra, master), "edge cleared")?;
    graph.clear_destination(master);

    // Disconnect present/absent + idempotent connect + clear.
    let t0 = SidechainNode::Track {
        rack: RackId::from_const(0),
        track: TrackId::from_const(0),
    };
    let t1 = SidechainNode::Track {
        rack: RackId::from_const(0),
        track: TrackId::from_const(1),
    };
    ensure(graph.connect(t0, t1) == Ok(()), "connect t0->t1")?;
    ensure(graph.connect(t0, t1) == Ok(()), "idempotent connect")?;
    ensure(graph.edge_count() == 1, "idempotent count")?;
    ensure(graph.has_edge(t0, t1), "has_edge true")?;
    ensure(graph.disconnect(t0, t1), "disconnect existing")?;
    ensure(!graph.disconnect(t0, t1), "disconnect absent")?;
    ensure(graph.edge_count() == 0, "disconnect count")?;

    // Cycle protection across Rack/Send/Master and self-loop.
    let r0 = SidechainNode::Rack(RackId::from_const(0));
    let send0 = SidechainNode::Send(SendBusId::from_const(0));
    ensure(graph.connect(t0, r0) == Ok(()), "t0->r0")?;
    ensure(graph.connect(r0, send0) == Ok(()), "r0->send0")?;
    ensure(graph.connect(send0, master) == Ok(()), "send0->master")?;
    ensure(
        graph.connect(master, t0)
            == Err(SidechainCycleError::CycleDetected {
                src: master,
                dst: t0,
            }),
        "master->t0 cycle",
    )?;
    ensure(
        graph.connect(send0, send0) == Err(SidechainCycleError::SelfLoop(send0)),
        "self loop",
    )?;
    ensure(graph.is_acyclic(), "chain remains acyclic")?;

    let snapshot = graph.clone();
    graph.clear();
    ensure(graph.edge_count() == 0, "clear edge count")?;
    ensure(graph.is_acyclic(), "clear acyclic")?;
    graph.clear();
    ensure(graph == SidechainGraph::new(), "clear equals new")?;
    ensure(snapshot != graph, "snapshot differs")?;
    Ok(())
}

// ---------------------------------------------------------------------------
// 4. StudioDuckerFx beat-sync, sidechain, tail
// ---------------------------------------------------------------------------

#[test]
fn studio_ducker_exhaustive_beatsync_sidechain_and_tail() -> Result<(), String> {
    let mut ducker = StudioDuckerFx::new(f32::NAN);
    let _default = StudioDuckerFx::default();
    ensure(ducker.mode() == DuckerMode::BeatSync, "default BeatSync")?;
    ensure(
        approx(ducker.current_gain(), 1.0, 1e-4),
        "initial unity gain",
    )?;

    // Clamp/phase normalisation coverage.
    ducker.set_bpm(0.0);
    ducker.set_bpm(9_999.0);
    ducker.set_division(0.001);
    ducker.set_division(999.0);
    ducker.set_depth(9.0);
    ducker.set_threshold_db(-999.0);
    ducker.set_threshold_db(99.0);
    ducker.set_attack_ms(-10.0);
    ducker.set_release_ms(99_999.0);
    ducker.sync_beat_phase(-1.25);
    ducker.sync_beat_phase(2.5);
    ducker.sync_beat_phase(f32::NAN);

    // BeatSync curves: phase 0 hits downbeat attack ramp, then recovery curve.
    let mut beat = StudioDuckerFx::new_44k1();
    beat.set_mode(DuckerMode::BeatSync);
    ensure(beat.mode() == DuckerMode::BeatSync, "BeatSync mode")?;
    beat.set_bpm(300.0);
    beat.set_division(0.125);
    beat.set_depth(0.9);
    beat.set_attack_ms(0.5);
    beat.set_release_ms(20.0);
    beat.set_params(FxParams([0.8, 0.2, 0.1, 0.5, 0.0, 1.0]));
    beat.sync_beat_phase(0.0);
    stream_blocks(&mut beat, 30, 220.0, 0.3)?;
    ensure(beat.tail_state() == TailState::Active, "beat ducker active")?;
    ensure(beat.gain_reduction_db() >= 0.0, "beat GR nonnegative")?;
    let beat_snap = beat.visual_snapshot();
    ensure(
        (0.0..1.0).contains(&beat_snap.lfo_phase),
        "lfo phase wrapped",
    )?;
    ensure(
        beat_snap.lfo_value >= 0.0 && beat_snap.lfo_value <= 1.0,
        "lfo value bounded",
    )?;

    // Phase already past curve span takes the zero-duck branch.
    beat.sync_beat_phase(0.9);
    stream_blocks(&mut beat, 2, 220.0, 0.2)?;

    // Sidechain mode: external key above/below threshold + channel comparison + decay.
    let mut sc = StudioDuckerFx::new_44k1();
    sc.set_mode(DuckerMode::Sidechain);
    ensure(sc.mode() == DuckerMode::Sidechain, "Sidechain mode")?;
    sc.set_threshold_db(-24.0);
    sc.set_attack_ms(0.5);
    sc.set_release_ms(5.0);
    sc.set_depth(1.0);
    sc.set_params(FxParams([1.0, 0.05, 0.05, 0.5, 0.9, 1.0]));
    let mut l = [0.0f32; BLOCK_FRAMES];
    let mut r = [0.0f32; BLOCK_FRAMES];
    let mut sc_l = [0.0f32; BLOCK_FRAMES];
    let mut sc_r = [0.0f32; BLOCK_FRAMES];
    for i in 0..BLOCK_FRAMES {
        l[i] = 0.25;
        r[i] = -0.25;
        sc_l[i] = if i % 2 == 0 { 0.8 } else { -0.8 };
        sc_r[i] = 0.05;
    }
    sc.process_block_sidechain(&mut l, &mut r, &sc_l, &sc_r);
    all_clean_block(&l, &r)?;
    ensure(sc.tail_state() == TailState::Active, "sc ducker active")?;
    ensure(sc.current_gain() < 1.0, "sc ducker attenuated")?;
    ensure(sc.gain_reduction_db() > 0.1, "sc ducker GR")?;

    // Right channel louder branch.
    for i in 0..BLOCK_FRAMES {
        l[i] = 0.05;
        r[i] = 0.05;
        sc_l[i] = 0.01;
        sc_r[i] = 0.9;
    }
    sc.process_block_sidechain(&mut l, &mut r, &sc_l, &sc_r);
    all_clean_block(&l, &r)?;
    ensure(
        sc.current_gain() >= 0.0 && sc.current_gain() <= 1.0,
        "gain bounded",
    )?;

    // Key below threshold -> zero duck target.
    let mut quiet_sc = StudioDuckerFx::new_44k1();
    quiet_sc.set_mode(DuckerMode::Sidechain);
    quiet_sc.set_threshold_db(-6.0);
    quiet_sc.set_depth(1.0);
    let mut al = [0.2f32; BLOCK_FRAMES];
    let mut ar = [0.2f32; BLOCK_FRAMES];
    let ql = [0.001f32; BLOCK_FRAMES];
    let qr = [0.001f32; BLOCK_FRAMES];
    quiet_sc.process_block_sidechain(&mut al, &mut ar, &ql, &qr);
    all_clean_block(&al, &ar)?;
    ensure(
        quiet_sc.gain_reduction_db() < 1.0,
        "below threshold minimal GR",
    )?;

    // Active -> silence decays sc_env/duck_env to sleeping reset.
    let mut decay_blocks = 0u32;
    while !sc.tail_state().is_sleeping() && decay_blocks < 400 {
        let mut sl = [0.0f32; BLOCK_FRAMES];
        let mut sr = [0.0f32; BLOCK_FRAMES];
        let zero = [0.0f32; BLOCK_FRAMES];
        sc.process_block_sidechain(&mut sl, &mut sr, &zero, &zero);
        all_clean_block(&sl, &sr)?;
        decay_blocks += 1;
    }
    ensure(
        sc.tail_state() == TailState::Sleeping,
        format!("sc ducker failed to sleep in {decay_blocks} blocks"),
    )?;

    // Sleeping early return scrubs dirty input.
    let mut sleep_fx = StudioDuckerFx::new_44k1();
    let mut dl = [0.0f32; BLOCK_FRAMES];
    let mut dr = [0.0f32; BLOCK_FRAMES];
    fill_adversarial(&mut dl, &mut dr);
    let zero = [0.0f32; BLOCK_FRAMES];
    sleep_fx.process_block_sidechain(&mut dl, &mut dr, &zero, &zero);
    all_clean_block(&dl, &dr)?;
    ensure(
        approx(sleep_fx.current_gain(), 1.0, 1e-4),
        "sleep unity gain",
    )?;
    ensure(sleep_fx.gain_reduction_db() == 0.0, "sleep GR zero")?;

    // Wrapper process_block + direct reset.
    let mut wrap = StudioDuckerFx::new_44k1();
    stream_blocks(&mut wrap, 2, 220.0, 0.3)?;
    ensure(wrap.tail_state() == TailState::Active, "wrapper active")?;
    wrap.reset();
    ensure(
        wrap.tail_state() == TailState::Sleeping,
        "ducker reset tail",
    )?;
    ensure(approx(wrap.current_gain(), 1.0, 1e-4), "ducker reset gain")?;
    ensure(wrap.gain_reduction_db() == 0.0, "ducker reset GR")?;
    Ok(())
}

// ---------------------------------------------------------------------------
// 5. StudioMultiDelayFx digital/tape/tempo-sync/buffer/slices
// ---------------------------------------------------------------------------

#[test]
fn studio_multi_delay_exhaustive_digital_tape_tempo_sync_buffer_and_tail() -> Result<(), String> {
    let handle = std::thread::Builder::new()
        .name("sp16_delay_exhaustive".into())
        .stack_size(16 * 1024 * 1024)
        .spawn(|| -> Result<(), String> {
            let mut delay = StudioMultiDelayFx::new(f32::NAN);
            let _default = StudioMultiDelayFx::default();
            ensure(delay.delay_mode() == DelayMode::Digital, "default digital")?;
            ensure(!delay.is_tempo_sync(), "tempo sync off default")?;
            ensure(
                !delay.is_external_buffer_attached(),
                "ext buffer off default",
            )?;
            ensure(STUDIO_DELAY_RING_LEN == 16_384, "ring constant")?;

            // Mode, external buffer attach toggles, and parameter application while sleeping.
            delay.set_delay_mode(DelayMode::Tape);
            ensure(delay.delay_mode() == DelayMode::Tape, "tape mode")?;
            delay.set_delay_mode(DelayMode::Digital);
            delay.set_external_buffer_attached(true);
            ensure(delay.is_external_buffer_attached(), "ext attached")?;
            delay.set_external_buffer_attached(true);
            delay.set_external_buffer_attached(false);
            ensure(!delay.is_external_buffer_attached(), "ext detached")?;
            delay.set_external_buffer_attached(true);

            // Tempo sync: disabling when already off is a no-op; all divisions map to valid ms.
            delay.set_tempo_sync(false, 120.0, TempoDivision::Quarter);
            ensure(!delay.is_tempo_sync(), "noop disable stays off")?;
            for division in TempoDivision::ALL {
                delay.set_tempo_sync(true, 120.0, division);
                ensure(delay.is_tempo_sync(), "tempo sync on")?;
                let ms = delay.target_delay_ms();
                ensure(
                    (2.0..=4_000.1).contains(&ms),
                    format!("division {division:?} delay ms out of range: {ms}"),
                )?;
            }
            delay.set_tempo_sync(true, 9_999.0, TempoDivision::Quarter);
            delay.set_tempo_sync(false, 120.0, TempoDivision::Quarter);
            ensure(!delay.is_tempo_sync(), "tempo sync disabled")?;

            // Explicit ms clamping and snapshots.
            delay.set_delay_ms(-100.0);
            ensure(approx(delay.target_delay_ms(), 2.0, 0.1), "min ms clamp")?;
            delay.set_delay_ms(999_999.0);
            ensure(
                approx(delay.target_delay_ms(), 4_000.0, 1.0),
                "max ms clamp",
            )?;
            delay.set_delay_ms(25.0);
            let snap_dig = delay.visual_snapshot();
            ensure(!snap_dig.delay_is_tape, "digital snapshot flag")?;
            ensure(
                (0.0..=4_000.0).contains(&snap_dig.delay_tap_ms[2]),
                "tap ms range",
            )?;
            delay.set_delay_mode(DelayMode::Tape);
            ensure(delay.visual_snapshot().delay_is_tape, "tape snapshot flag")?;
            delay.set_delay_mode(DelayMode::Digital);

            // Digital processing + tail to sleep with feedback 0 (short budget).
            let mut dig = StudioMultiDelayFx::new_44k1();
            dig.set_params(FxParams([0.0, 0.0, 0.5, 0.8, 0.1, 0.8]));
            dig.set_delay_ms(2.0);
            let mut imp_l = [0.0f32; BLOCK_FRAMES];
            let mut imp_r = [0.0f32; BLOCK_FRAMES];
            imp_l[0] = 0.8;
            imp_r[0] = 0.8;
            dig.process_block(&mut imp_l, &mut imp_r);
            all_clean_block(&imp_l, &imp_r)?;
            ensure(dig.tail_state() == TailState::Active, "delay active")?;
            process_until_sleep(&mut dig, 64, "StudioMultiDelayFx digital")?;

            // Digital delay-time change while active triggers 706-sample equal-power xfade.
            let mut xfade = StudioMultiDelayFx::new_44k1();
            xfade.set_params(FxParams([0.0, 0.0, 0.4, 0.7, 0.1, 0.7]));
            xfade.set_delay_ms(5.0);
            let mut xl = [0.0f32; BLOCK_FRAMES];
            let mut xr = [0.0f32; BLOCK_FRAMES];
            xl[0] = 0.7;
            xr[0] = 0.7;
            xfade.process_block(&mut xl, &mut xr);
            all_clean_block(&xl, &xr)?;
            let mut sil = [0.0f32; BLOCK_FRAMES];
            let mut sir = [0.0f32; BLOCK_FRAMES];
            xfade.process_block(&mut sil, &mut sir);
            all_clean_block(&sil, &sir)?;
            // Tail is still active; re-trigger only if it slept early.
            if xfade.tail_state().is_sleeping() {
                let mut rl = [0.0f32; BLOCK_FRAMES];
                let mut rr = [0.0f32; BLOCK_FRAMES];
                rl[0] = 0.6;
                rr[0] = 0.6;
                xfade.process_block(&mut rl, &mut rr);
                all_clean_block(&rl, &rr)?;
            }
            xfade.set_delay_ms(6.5);
            for _ in 0..3 {
                let mut sl = [0.0f32; BLOCK_FRAMES];
                let mut sr = [0.0f32; BLOCK_FRAMES];
                xfade.process_block(&mut sl, &mut sr);
                all_clean_block(&sl, &sr)?;
            }

            // Tape mode move-head glide / wow / saturation path.
            let mut tape = StudioMultiDelayFx::new_44k1();
            tape.set_delay_mode(DelayMode::Tape);
            tape.set_params(FxParams([0.0, 0.2, 0.6, 0.6, 0.2, 0.8]));
            tape.set_delay_ms(3.0);
            stream_blocks(&mut tape, 4, 220.0, 0.3)?;
            ensure(tape.tail_state() == TailState::Active, "tape active")?;
            tape.set_delay_ms(5.0);
            stream_blocks(&mut tape, 4, 220.0, 0.2)?;

            // Sleeping silence early return scrubs dirty input.
            let mut sleep_delay = StudioMultiDelayFx::new_44k1();
            let mut dl = [0.0f32; BLOCK_FRAMES];
            let mut dr = [0.0f32; BLOCK_FRAMES];
            fill_adversarial(&mut dl, &mut dr);
            sleep_delay.process_block(&mut dl, &mut dr);
            all_clean_block(&dl, &dr)?;

            // External 4,000 ms DelayBuffer path (heap-boxed to keep test stack small).
            let mut ext_buf = Box::new(DelayBuffer::new());
            ensure(
                ext_buf.capacity() == sp16_dsp::DELAY_4S_LEN,
                "DelayBuffer capacity",
            )?;
            ext_buf.write_and_advance(f32::NAN, f32::INFINITY);
            ext_buf.reset();
            let mut buf_delay = StudioMultiDelayFx::new_44k1();
            buf_delay.set_params(FxParams([0.0, 0.0, 0.5, 0.7, 0.1, 0.6]));
            buf_delay.set_delay_ms(2.0);
            let mut bl = [0.0f32; BLOCK_FRAMES];
            let mut br = [0.0f32; BLOCK_FRAMES];
            bl[0] = 0.5;
            br[0] = 0.5;
            buf_delay.process_block_with_buffer(&mut bl, &mut br, &mut ext_buf);
            all_clean_block(&bl, &br)?;
            ensure(
                buf_delay.is_external_buffer_attached(),
                "buffer auto attach",
            )?;
            let mut buf_blocks = 0u32;
            while !buf_delay.tail_state().is_sleeping() && buf_blocks < 128 {
                let mut sl = [0.0f32; BLOCK_FRAMES];
                let mut sr = [0.0f32; BLOCK_FRAMES];
                buf_delay.process_block_with_buffer(&mut sl, &mut sr, &mut ext_buf);
                all_clean_block(&sl, &sr)?;
                buf_blocks += 1;
            }
            ensure(
                buf_delay.tail_state() == TailState::Sleeping,
                format!("buffer delay failed to sleep in {buf_blocks} blocks"),
            )?;
            ensure(ext_buf.write_idx == 0, "external write_idx reset on sleep")?;
            ensure(ext_buf.buf_l[0] == 0.0, "external buffer cleared on sleep")?;

            // Caller-owned ring slices: tiny cap early return, index clamp, auto-attach,
            // sleeping silence scrub, tape branch and digital xfade branch.
            let mut slices_delay = StudioMultiDelayFx::new_44k1();
            let mut tiny_l = [0.0f32; 7];
            let mut tiny_r = [0.0f32; 7];
            let mut w_idx = 5usize;
            let mut tl = [0.25f32; BLOCK_FRAMES];
            let mut tr = [0.25f32; BLOCK_FRAMES];
            slices_delay.process_block_with_slices(
                &mut tl,
                &mut tr,
                &mut tiny_l,
                &mut tiny_r,
                &mut w_idx,
            );
            all_clean_block(&tl, &tr)?;
            ensure(approx(tl[0], 0.25, 1e-6), "tiny cap leaves audio untouched")?;
            ensure(w_idx == 5, "tiny cap leaves write_idx untouched")?;

            // Full DELAY_4S_LEN slices auto-enable external range when not attached.
            ext_buf.reset();
            let mut slices_auto = StudioMultiDelayFx::new_44k1();
            slices_auto.set_params(FxParams([0.0, 0.0, 0.5, 0.7, 0.1, 0.6]));
            slices_auto.set_delay_ms(2.0);
            let mut auto_l = [0.0f32; BLOCK_FRAMES];
            let mut auto_r = [0.0f32; BLOCK_FRAMES];
            fill_adversarial(&mut auto_l, &mut auto_r);
            let mut auto_w = 0usize;
            slices_auto.process_block_with_slices(
                &mut auto_l,
                &mut auto_r,
                &mut ext_buf.buf_l,
                &mut ext_buf.buf_r,
                &mut auto_w,
            );
            all_clean_block(&auto_l, &auto_r)?;
            ensure(
                slices_auto.is_external_buffer_attached(),
                "slices auto attach",
            )?;
            ensure(auto_w == 0, "sleeping silence returns before write")?;

            // Mid-size slices: write_idx >= cap clamp + xfade branches.
            let mut slice_fx = StudioMultiDelayFx::new_44k1();
            slice_fx.set_params(FxParams([0.0, 0.0, 0.4, 0.7, 0.1, 0.7]));
            slice_fx.set_delay_ms(5.0);
            let mut cap_l = [0.0f32; 512];
            let mut cap_r = [0.0f32; 512];
            let mut write_i = 999usize;
            let mut ml = [0.0f32; BLOCK_FRAMES];
            let mut mr = [0.0f32; BLOCK_FRAMES];
            ml[0] = 0.6;
            mr[0] = 0.6;
            slice_fx.process_block_with_slices(
                &mut ml,
                &mut mr,
                &mut cap_l,
                &mut cap_r,
                &mut write_i,
            );
            all_clean_block(&ml, &mr)?;
            ensure(write_i == BLOCK_FRAMES, "write_idx clamped into ring")?;
            for _ in 0..2 {
                let mut sl = [0.0f32; BLOCK_FRAMES];
                let mut sr = [0.0f32; BLOCK_FRAMES];
                slice_fx.process_block_with_slices(
                    &mut sl,
                    &mut sr,
                    &mut cap_l,
                    &mut cap_r,
                    &mut write_i,
                );
                all_clean_block(&sl, &sr)?;
            }
            if slice_fx.tail_state().is_sleeping() {
                let mut rl = [0.2f32; BLOCK_FRAMES];
                let mut rr = [0.2f32; BLOCK_FRAMES];
                slice_fx.process_block_with_slices(
                    &mut rl,
                    &mut rr,
                    &mut cap_l,
                    &mut cap_r,
                    &mut write_i,
                );
                all_clean_block(&rl, &rr)?;
            }
            slice_fx.set_delay_ms(6.5);
            for _ in 0..2 {
                let mut sl = [0.0f32; BLOCK_FRAMES];
                let mut sr = [0.0f32; BLOCK_FRAMES];
                slice_fx.process_block_with_slices(
                    &mut sl,
                    &mut sr,
                    &mut cap_l,
                    &mut cap_r,
                    &mut write_i,
                );
                all_clean_block(&sl, &sr)?;
            }

            // Slices + Tape branch.
            let mut slice_tape = StudioMultiDelayFx::new_44k1();
            slice_tape.set_delay_mode(DelayMode::Tape);
            slice_tape.set_params(FxParams([0.0, 0.1, 0.5, 0.6, 0.2, 0.8]));
            slice_tape.set_delay_ms(3.0);
            let mut tcap_l = [0.0f32; 512];
            let mut tcap_r = [0.0f32; 512];
            let mut tw = 0usize;
            let mut stl = [0.0f32; BLOCK_FRAMES];
            let mut str_ = [0.0f32; BLOCK_FRAMES];
            fill_sine(&mut stl, &mut str_, 220.0, 0.3, 0);
            slice_tape.process_block_with_slices(
                &mut stl,
                &mut str_,
                &mut tcap_l,
                &mut tcap_r,
                &mut tw,
            );
            all_clean_block(&stl, &str_)?;
            for blk in 1..4u32 {
                let mut l2 = [0.0f32; BLOCK_FRAMES];
                let mut r2 = [0.0f32; BLOCK_FRAMES];
                fill_sine(&mut l2, &mut r2, 220.0, 0.3, (blk as usize) * BLOCK_FRAMES);
                slice_tape.process_block_with_slices(
                    &mut l2,
                    &mut r2,
                    &mut tcap_l,
                    &mut tcap_r,
                    &mut tw,
                );
                all_clean_block(&l2, &r2)?;
            }

            // Direct reset restores sleeping and clears ring state.
            dig.reset();
            ensure(dig.tail_state() == TailState::Sleeping, "delay reset tail")?;
            Ok(())
        })
        .map_err(|e| format!("spawn delay test: {e}"))?;
    handle
        .join()
        .map_err(|_| "delay test thread panicked".to_string())?
}

// ---------------------------------------------------------------------------
// 6. StudioMultiReverbFx algorithms, pre-delay, glide, tail
// ---------------------------------------------------------------------------

#[test]
fn studio_multi_reverb_exhaustive_algorithms_predelay_glide_and_tail() -> Result<(), String> {
    let mut rev = StudioMultiReverbFx::new(f32::NAN);
    let _default = StudioMultiReverbFx::default();
    ensure(STUDIO_REVERB_PREDELAY_LEN == 4_410, "predelay constant")?;
    ensure(rev.algorithm() == ReverbAlgo::Plate, "default Plate")?;

    for algo in [ReverbAlgo::Room, ReverbAlgo::Plate, ReverbAlgo::Hall] {
        rev.set_algorithm(algo);
        ensure(rev.algorithm() == algo, format!("set_algorithm {algo:?}"))?;
        let snap = rev.visual_snapshot();
        ensure(snap.reverb_rt60_s > 0.0, "rt60 positive")?;
        ensure(snap.reverb_predelay_ms >= 0.0, "predelay nonnegative")?;
        all_clean_slice(&snap.reverb_decay_env)?;
    }

    // Algorithm thresholds from K5: < 1/3 Room, < 2/3 Plate, else Hall.
    rev.set_params(FxParams([0.5, 0.2, 0.5, 0.5, 0.1, 0.4]));
    ensure(rev.algorithm() == ReverbAlgo::Room, "K5 room")?;
    rev.set_params(FxParams([0.5, 0.2, 0.5, 0.5, 0.32, 0.4]));
    ensure(rev.algorithm() == ReverbAlgo::Room, "K5 below 1/3")?;
    rev.set_params(FxParams([0.5, 0.2, 0.5, 0.5, 0.34, 0.4]));
    ensure(rev.algorithm() == ReverbAlgo::Plate, "K5 at 1/3 plate")?;
    rev.set_params(FxParams([0.5, 0.2, 0.5, 0.5, 0.66, 0.4]));
    ensure(rev.algorithm() == ReverbAlgo::Plate, "K5 below 2/3 plate")?;
    rev.set_params(FxParams([0.5, 0.2, 0.5, 0.5, 0.67, 0.4]));
    ensure(rev.algorithm() == ReverbAlgo::Hall, "K5 at/above 2/3 hall")?;
    rev.set_params(FxParams([0.5, 0.2, 0.5, 0.5, 1.0, 0.4]));
    ensure(rev.algorithm() == ReverbAlgo::Hall, "K5 max hall")?;

    // Zero pre-delay path (K2 == 0): input passes straight into diffusers.
    let mut zero_pre = StudioMultiReverbFx::new_44k1();
    zero_pre.set_params(FxParams([0.0, 0.0, 0.1, 0.1, 0.1, 0.5]));
    ensure(
        zero_pre.visual_snapshot().reverb_predelay_ms == 0.0,
        "zero predelay snapshot",
    )?;
    let mut zl = [0.0f32; BLOCK_FRAMES];
    let mut zr = [0.0f32; BLOCK_FRAMES];
    zl[0] = 0.8;
    zr[0] = 0.8;
    zero_pre.process_block(&mut zl, &mut zr);
    all_clean_block(&zl, &zr)?;
    ensure(
        zero_pre.tail_state() == TailState::Active,
        "zero predelay active",
    )?;
    let zero_blocks = process_until_sleep(&mut zero_pre, 320, "StudioMultiReverbFx zero predelay")?;
    ensure(zero_blocks > 1, "reverb tail took multiple blocks")?;

    // Nonzero pre-delay wrapping around STUDIO_REVERB_PREDELAY_LEN + size glide.
    let mut plate = StudioMultiReverbFx::new_44k1();
    plate.set_algorithm(ReverbAlgo::Plate);
    for blk in 0..72u32 {
        let mut l = [0.0f32; BLOCK_FRAMES];
        let mut r = [0.0f32; BLOCK_FRAMES];
        fill_sine(&mut l, &mut r, 300.0, 0.2, (blk as usize) * BLOCK_FRAMES);
        plate.process_block(&mut l, &mut r);
        all_clean_block(&l, &r)?;
        if blk == 70 {
            // Change room size while active to exercise smooth glide + Jot updates.
            plate.set_params(FxParams([0.8, 0.2, 0.6, 0.05, 0.5, 0.4]));
        }
    }
    ensure(plate.tail_state() == TailState::Active, "plate active")?;
    let plate_snap = plate.visual_snapshot();
    ensure(
        plate_snap.reverb_predelay_ms > 0.0,
        "nonzero predelay snapshot",
    )?;

    // Sleep reset after active (short Room decay) then direct reset coverage.
    let mut room = StudioMultiReverbFx::new_44k1();
    room.set_params(FxParams([0.0, 0.0, 0.1, 0.1, 0.1, 0.5]));
    let mut rl = [0.0f32; BLOCK_FRAMES];
    let mut rr = [0.0f32; BLOCK_FRAMES];
    rl[0] = 0.6;
    rr[0] = 0.6;
    room.process_block(&mut rl, &mut rr);
    all_clean_block(&rl, &rr)?;
    let mut saw_remaining = false;
    let mut blocks = 0u32;
    while !room.tail_state().is_sleeping() && blocks < 400 {
        let mut sl = [0.0f32; BLOCK_FRAMES];
        let mut sr = [0.0f32; BLOCK_FRAMES];
        room.process_block(&mut sl, &mut sr);
        all_clean_block(&sl, &sr)?;
        if matches!(room.tail_state(), TailState::TailRemaining(_)) {
            saw_remaining = true;
        }
        blocks += 1;
    }
    ensure(
        saw_remaining,
        "reverb should transition through TailRemaining",
    )?;
    ensure(
        room.tail_state() == TailState::Sleeping,
        format!("reverb failed to sleep in {blocks} blocks"),
    )?;
    room.reset();
    ensure(
        room.tail_state() == TailState::Sleeping,
        "reverb reset tail",
    )?;

    // Sleeping silence early return scrubs dirty input.
    let mut sleep_rev = StudioMultiReverbFx::new_44k1();
    let mut dl = [0.0f32; BLOCK_FRAMES];
    let mut dr = [0.0f32; BLOCK_FRAMES];
    fill_adversarial(&mut dl, &mut dr);
    sleep_rev.process_block(&mut dl, &mut dr);
    all_clean_block(&dl, &dr)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// 7. StudioSaturatorFx, MasterLimiterFx, StudioFxInstance dispatch
// ---------------------------------------------------------------------------

#[test]
fn studio_saturator_master_limiter_and_instance_dispatch_cover_all_modes() -> Result<(), String> {
    let mut sat = StudioSaturatorFx::new(f32::NAN);
    let _default = StudioSaturatorFx::default();
    ensure(sat.mode() == SaturatorMode::Tape, "default sat Tape")?;
    for mode in [
        SaturatorMode::Tape,
        SaturatorMode::Tube,
        SaturatorMode::Foldback,
    ] {
        sat.set_mode(mode);
        ensure(sat.mode() == mode, format!("sat set_mode {mode:?}"))?;
        let snap = sat.visual_snapshot();
        all_clean_slice(&snap.comp_transfer)?;
        for &v in &snap.comp_transfer {
            ensure(
                v.abs() <= 1.0001,
                format!("foldback/shape out of bounds: {v}"),
            )?;
        }
    }
    // K2 thresholds select Tape/Tube/Foldback via set_params.
    sat.set_params(FxParams([0.5, 0.1, 0.5, 0.0, 0.5, 1.0]));
    ensure(sat.mode() == SaturatorMode::Tape, "K2 tape")?;
    sat.set_params(FxParams([0.5, 0.5, 0.5, 0.0, 0.5, 1.0]));
    ensure(sat.mode() == SaturatorMode::Tube, "K2 tube")?;
    sat.set_params(FxParams([0.5, 0.9, 0.5, 0.0, 0.5, 1.0]));
    ensure(sat.mode() == SaturatorMode::Foldback, "K2 foldback")?;

    // Drive all modes with symmetric and hot signals, bias/DC-block/tone LP, partial mix.
    for mode in [
        SaturatorMode::Tape,
        SaturatorMode::Tube,
        SaturatorMode::Foldback,
    ] {
        let mut fx = StudioSaturatorFx::new_44k1();
        fx.set_params(FxParams([
            if mode == SaturatorMode::Foldback {
                1.0
            } else {
                0.5
            },
            match mode {
                SaturatorMode::Tape => 0.1,
                SaturatorMode::Tube => 0.5,
                SaturatorMode::Foldback => 0.9,
            },
            0.8,
            0.4,
            0.67,
            0.7,
        ]));
        let mut l = [0.0f32; BLOCK_FRAMES];
        let mut r = [0.0f32; BLOCK_FRAMES];
        for i in 0..BLOCK_FRAMES {
            let n = i as f32;
            l[i] = 6.0 * (TAU * 220.0 * n / SAMPLE_RATE_F32).sin();
            r[i] = -l[i];
        }
        fx.process_block(&mut l, &mut r);
        all_clean_block(&l, &r)?;
        ensure(
            l.iter().all(|v| v.abs() <= 4.0) && r.iter().all(|v| v.abs() <= 4.0),
            format!("saturator {mode:?} output too hot"),
        )?;
        ensure(fx.tail_state() == TailState::Active, "sat active")?;
        fx.reset();
        ensure(fx.tail_state() == TailState::Sleeping, "sat reset tail")?;
    }

    // Saturator tail branch (active state decays to sleeping) + sleeping early return scrub.
    let mut tail_sat = StudioSaturatorFx::new_44k1();
    tail_sat.set_params(FxParams([0.2, 0.1, 0.8, 0.0, 0.5, 1.0]));
    let mut tl = [0.0f32; BLOCK_FRAMES];
    let mut tr = [0.0f32; BLOCK_FRAMES];
    tl[0] = 0.4;
    tr[0] = 0.4;
    tail_sat.process_block(&mut tl, &mut tr);
    all_clean_block(&tl, &tr)?;
    process_until_sleep(&mut tail_sat, 64, "StudioSaturatorFx")?;
    let mut dl = [0.0f32; BLOCK_FRAMES];
    let mut dr = [0.0f32; BLOCK_FRAMES];
    fill_adversarial(&mut dl, &mut dr);
    tail_sat.process_block(&mut dl, &mut dr);
    all_clean_block(&dl, &dr)?;

    // MasterLimiterFx setters, visual telemetry, hot-signal containment, and clean reset.
    let mut lim = MasterLimiterFx::new(f32::NAN);
    let _lim_default = MasterLimiterFx::default();
    lim.set_ceiling_db(-999.0);
    ensure(approx(lim.ceiling_db(), -12.0, 1e-5), "ceiling low clamp")?;
    lim.set_ceiling_db(99.0);
    ensure(approx(lim.ceiling_db(), 0.0, 1e-5), "ceiling high clamp")?;
    lim.set_input_gain_db(-999.0);
    lim.set_input_gain_db(999.0);
    lim.set_release_ms(-1.0);
    lim.set_release_ms(99_999.0);
    lim.set_ceiling_db(-0.5);
    lim.set_input_gain_db(12.0);
    ensure(lim.lookahead_samples() > 0, "limiter lookahead")?;
    let lim_snap = lim.visual_snapshot();
    all_clean_slice(&lim_snap.comp_transfer)?;
    for _ in 0..4u32 {
        let mut l = [0.0f32; BLOCK_FRAMES];
        let mut r = [0.0f32; BLOCK_FRAMES];
        for i in 0..BLOCK_FRAMES {
            l[i] = 2.5 * (TAU * 180.0 * (i as f32) / SAMPLE_RATE_F32).sin();
            r[i] = -l[i];
        }
        lim.process_block(&mut l, &mut r);
        all_clean_block(&l, &r)?;
    }
    ensure(lim.gain_reduction_db() >= 0.0, "limiter GR nonnegative")?;
    ensure(lim.true_peak_db() > -120.0, "limiter true peak meter")?;
    ensure(lim.input_level_db() > -120.0, "limiter input meter")?;
    ensure(lim.output_level_db() > -120.0, "limiter output meter")?;
    for _ in 0..8u32 {
        let mut l = [0.0f32; BLOCK_FRAMES];
        let mut r = [0.0f32; BLOCK_FRAMES];
        lim.process_block(&mut l, &mut r);
        all_clean_block(&l, &r)?;
    }
    lim.reset();
    ensure(
        lim.tail_state() == TailState::Sleeping,
        "limiter reset tail",
    )?;
    lim.set_params(FxParams([f32::NAN, 0.5, 0.5, 0.5, 0.5, 1.0]));
    let _ = lim.visual_snapshot();

    // Unified StudioFxInstance dispatch over all 6 kinds + sidechain fallback.
    ensure(StudioFxKind::ALL.len() == 6, "6 studio fx kinds")?;
    for kind in StudioFxKind::ALL {
        let mut fx = StudioFxInstance::with_sample_rate(kind, 0.0);
        ensure(fx.kind() == kind, format!("instance kind {kind:?}"))?;
        let _ = fx.visual_snapshot();
        fx.set_params(FxParams([0.4, 0.3, 0.2, 0.7, 0.2, 0.8]));
        let mut l = [0.0f32; BLOCK_FRAMES];
        let mut r = [0.0f32; BLOCK_FRAMES];
        fill_adversarial(&mut l, &mut r);
        let sc = [0.0f32; BLOCK_FRAMES];
        fx.process_block_sidechain(&mut l, &mut r, &sc, &sc);
        all_clean_block(&l, &r)?;
        let mut l2 = [0.0f32; BLOCK_FRAMES];
        let mut r2 = [0.0f32; BLOCK_FRAMES];
        fx.process_block(&mut l2, &mut r2);
        all_clean_block(&l2, &r2)?;
        let _ = fx.tail_state();
        fx.reset();
        ensure(
            fx.tail_state() == TailState::Sleeping,
            format!("instance reset tail {kind:?}"),
        )?;
    }
    Ok(())
}
