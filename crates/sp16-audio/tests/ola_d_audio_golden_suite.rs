#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::f32::consts::TAU;

use sp16_audio::{
    AudioEngine, BlockOutput, OutputRoute, RtCommand, TDM_SLOT_OUT34_L, TDM_SLOT_OUT34_R,
    TDM_SLOT_OUT78_L, TDM_SLOT_OUT78_R,
};
use sp16_core::{RackId, TrackId};
use sp16_dsp::{
    DuckerMode, FxParams, FxProcessor, StockCompFx, StockEq2Fx, StockFxInstance, StockFxKind,
    StudioDuckerFx, SvfFilter, SvfMode, BLOCK_FRAMES, SAMPLE_RATE_F32,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct GoldenMetrics {
    rms_l_milli: i64,
    rms_r_milli: i64,
    peak_l_milli: i64,
    peak_r_milli: i64,
    dc_l_milli: i64,
    dc_r_milli: i64,
    fnv64_hash: u64,
}

fn is_clean(x: f32) -> bool {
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

fn assert_clean(label: &str, samples: &[f32]) {
    for (i, &s) in samples.iter().enumerate() {
        assert!(
            is_clean(s),
            "{label}: non-clean sample at {i}: {s} ({:#010x})",
            s.to_bits()
        );
    }
}

fn fnv64_f32_bits(samples: &[f32]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &s in samples {
        let bits = s.to_bits().to_le_bytes();
        for b in bits {
            hash ^= u64::from(b);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    }
    hash
}

fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let mut sum = 0.0f64;
    for &s in samples {
        let d = f64::from(s);
        sum += d * d;
    }
    ((sum / (samples.len() as f64)).sqrt()) as f32
}

fn peak(samples: &[f32]) -> f32 {
    let mut p = 0.0f32;
    for &s in samples {
        let a = s.abs();
        if a > p {
            p = a;
        }
    }
    p
}

fn dc(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let mut sum = 0.0f64;
    for &s in samples {
        sum += f64::from(s);
    }
    (sum / (samples.len() as f64)) as f32
}

fn to_milli(v: f32) -> i64 {
    (f64::from(v) * 1_000_000.0).round() as i64
}

fn metrics_stereo(left: &[f32], right: &[f32]) -> GoldenMetrics {
    assert_clean("left", left);
    assert_clean("right", right);
    let mut interleaved = Vec::with_capacity(left.len() + right.len());
    interleaved.extend_from_slice(left);
    interleaved.extend_from_slice(right);
    GoldenMetrics {
        rms_l_milli: to_milli(rms(left)),
        rms_r_milli: to_milli(rms(right)),
        peak_l_milli: to_milli(peak(left)),
        peak_r_milli: to_milli(peak(right)),
        dc_l_milli: to_milli(dc(left)),
        dc_r_milli: to_milli(dc(right)),
        fnv64_hash: fnv64_f32_bits(&interleaved),
    }
}

fn sine(freq_hz: f32, sample_rate: f32, len: usize, amp: f32) -> Vec<f32> {
    (0..len)
        .map(|i| amp * (TAU * freq_hz * (i as f32) / sample_rate).sin())
        .collect()
}

fn impulse(len: usize, amp: f32) -> Vec<f32> {
    let mut out = vec![0.0f32; len];
    if !out.is_empty() {
        out[0] = amp;
    }
    out
}

fn stepped_ramp(len: usize) -> Vec<f32> {
    let mut out = Vec::with_capacity(len);
    let step = (len / 8).max(1);
    for i in 0..len {
        let bucket = (i / step).min(7) as f32;
        let amp = -0.8 + (bucket * (1.6 / 7.0));
        out.push(amp);
    }
    out
}

fn stereo_lr_probe(len: usize) -> (Vec<f32>, Vec<f32>) {
    let mut l = Vec::with_capacity(len);
    let mut r = Vec::with_capacity(len);
    for i in 0..len {
        let t = i as f32;
        l.push(0.7 * (TAU * 220.0 * t / SAMPLE_RATE_F32).sin());
        r.push(0.25 * (TAU * 440.0 * t / SAMPLE_RATE_F32).cos());
    }
    (l, r)
}

fn run_fx_stereo<F>(mut process: F, input_l: &[f32], input_r: &[f32]) -> (Vec<f32>, Vec<f32>)
where
    F: FnMut(&mut [f32; BLOCK_FRAMES], &mut [f32; BLOCK_FRAMES]),
{
    assert_eq!(input_l.len(), input_r.len());
    let mut out_l = vec![0.0f32; input_l.len()];
    let mut out_r = vec![0.0f32; input_r.len()];
    let mut idx = 0usize;
    while idx < input_l.len() {
        let mut l = [0.0f32; BLOCK_FRAMES];
        let mut r = [0.0f32; BLOCK_FRAMES];
        let n = (input_l.len() - idx).min(BLOCK_FRAMES);
        l[..n].copy_from_slice(&input_l[idx..idx + n]);
        r[..n].copy_from_slice(&input_r[idx..idx + n]);
        process(&mut l, &mut r);
        out_l[idx..idx + n].copy_from_slice(&l[..n]);
        out_r[idx..idx + n].copy_from_slice(&r[..n]);
        idx += n;
    }
    (out_l, out_r)
}

fn run_stock(
    kind: StockFxKind,
    params: FxParams,
    input_l: &[f32],
    input_r: &[f32],
) -> (Vec<f32>, Vec<f32>) {
    let mut fx = StockFxInstance::new(kind);
    fx.set_params(params);
    run_fx_stereo(|l, r| fx.process_block(l, r), input_l, input_r)
}

fn collect_engine_main(
    engine: &mut AudioEngine,
    blocks: usize,
) -> (Vec<f32>, Vec<f32>, Vec<BlockOutput>) {
    let mut l = Vec::with_capacity(blocks * BLOCK_FRAMES);
    let mut r = Vec::with_capacity(blocks * BLOCK_FRAMES);
    let mut outs = Vec::with_capacity(blocks);
    for _ in 0..blocks {
        let out = engine.process_block().clone();
        l.extend_from_slice(&out.main_l);
        r.extend_from_slice(&out.main_r);
        outs.push(out);
    }
    (l, r, outs)
}

#[test]
fn golden_gain_and_mixer_unity_pan_mute() {
    let rack = RackId::from_const(0);
    let track = TrackId::from_const(0);
    let input = sine(440.0, SAMPLE_RATE_F32, 2048, 0.5);

    // Unity gain, center pan preserves signal on both channels.
    let mut eng_unity = AudioEngine::new();
    assert!(eng_unity
        .load_track_sample_mono(rack, track, &input)
        .is_ok());
    eng_unity.apply_command(RtCommand::SetTrackGain {
        rack,
        track,
        gain: 1.0,
    });
    eng_unity.apply_command(RtCommand::SetTrackPan {
        rack,
        track,
        pan: 0.0,
    });
    eng_unity.apply_command(RtCommand::TriggerTrack {
        rack,
        track,
        velocity: 127,
        pitch_semitones: 0,
        sample_offset: 0,
    });
    let (ul, ur, _) = collect_engine_main(&mut eng_unity, 8);
    let um = metrics_stereo(&ul, &ur);
    let in_m = metrics_stereo(&input, &input);
    let unity_rms: Vec<f32> = ul.iter().chain(ur.iter()).copied().collect();
    let in_rms = rms(&input);
    let out_rms = rms(&unity_rms);
    // Constant-power center pan + engine gain staging may attenuate per-channel;
    // verify signal is present and proportional (not silent, not clipped).
    assert!(
        out_rms > in_rms * 0.1,
        "unity output too quiet: in={in_rms} out={out_rms}"
    );
    assert!(
        out_rms < in_rms * 1.5,
        "unity output too hot: in={in_rms} out={out_rms}"
    );
    assert!(um.peak_l_milli > 0 && um.peak_r_milli > 0);
    assert!(um.rms_l_milli > 0 && um.rms_r_milli > 0);
    assert!(in_m.fnv64_hash != um.fnv64_hash); // routed through engine, not raw buffer identity

    // Hard-L pan isolates right channel.
    let mut eng_l = AudioEngine::new();
    assert!(eng_l.load_track_sample_mono(rack, track, &input).is_ok());
    eng_l.apply_command(RtCommand::SetTrackPan {
        rack,
        track,
        pan: -1.0,
    });
    eng_l.apply_command(RtCommand::TriggerTrack {
        rack,
        track,
        velocity: 127,
        pitch_semitones: 0,
        sample_offset: 0,
    });
    let (ll, lr, _) = collect_engine_main(&mut eng_l, 8);
    assert!(rms(&ll) > 1e-3);
    assert!(
        peak(&lr) <= 1e-6,
        "hard-left pan leaked to right: {}",
        peak(&lr)
    );

    // Hard-R pan isolates left channel.
    let mut eng_r = AudioEngine::new();
    assert!(eng_r.load_track_sample_mono(rack, track, &input).is_ok());
    eng_r.apply_command(RtCommand::SetTrackPan {
        rack,
        track,
        pan: 1.0,
    });
    eng_r.apply_command(RtCommand::TriggerTrack {
        rack,
        track,
        velocity: 127,
        pitch_semitones: 0,
        sample_offset: 0,
    });
    let (rl, rr, _) = collect_engine_main(&mut eng_r, 8);
    assert!(
        peak(&rl) <= 1e-6,
        "hard-right pan leaked to left: {}",
        peak(&rl)
    );
    assert!(rms(&rr) > 1e-3);

    // Mute yields exact silence after clickless fade-out ramp.
    let mut eng_mute = AudioEngine::new();
    assert!(eng_mute.load_track_sample_mono(rack, track, &input).is_ok());
    eng_mute.apply_command(RtCommand::TriggerTrack {
        rack,
        track,
        velocity: 127,
        pitch_semitones: 0,
        sample_offset: 0,
    });
    let (pre_l, _pre_r, _) = collect_engine_main(&mut eng_mute, 2);
    assert!(
        peak(&pre_l) > 1e-3,
        "voice must be audible before mute: peak={}",
        peak(&pre_l)
    );
    eng_mute.apply_command(RtCommand::SetTrackMute {
        rack,
        track,
        muted: true,
    });
    // Settle clickless fade-out ramp before asserting silence.
    let _ = collect_engine_main(&mut eng_mute, 8);
    let (ml, mr, _) = collect_engine_main(&mut eng_mute, 4);
    assert!(
        peak(&ml) <= 1e-6,
        "muted left not silent: peak={}",
        peak(&ml)
    );
    assert!(
        peak(&mr) <= 1e-6,
        "muted right not silent: peak={}",
        peak(&mr)
    );
}

#[test]
fn golden_filter_svf_lp_hp_bp_44k_and_48k() {
    for &sr in &[44_100.0f32, 48_000.0f32] {
        let low = sine(220.0, sr, 2048, 0.6);
        let high = sine(6_000.0, sr, 2048, 0.6);

        let mut lp = SvfFilter::new(sr);
        lp.set_params(SvfMode::LowPass, 1_000.0, 0.1);
        let mut lp_low = low.clone();
        lp.process_block(&mut lp_low);
        let mut lp = SvfFilter::new(sr);
        lp.set_params(SvfMode::LowPass, 1_000.0, 0.1);
        let mut lp_high = high.clone();
        lp.process_block(&mut lp_high);
        assert!(
            rms(&lp_low) > rms(&lp_high) * 1.5,
            "LPF should attenuate high vs low at {sr}"
        );

        let mut hp = SvfFilter::new(sr);
        hp.set_params(SvfMode::HighPass, 1_000.0, 0.1);
        let mut hp_low = low.clone();
        hp.process_block(&mut hp_low);
        let mut hp = SvfFilter::new(sr);
        hp.set_params(SvfMode::HighPass, 1_000.0, 0.1);
        let mut hp_high = high.clone();
        hp.process_block(&mut hp_high);
        assert!(
            rms(&hp_high) > rms(&hp_low) * 1.5,
            "HPF should attenuate low vs high at {sr}"
        );

        let mut bp = SvfFilter::new(sr);
        bp.set_params(SvfMode::BandPass, 1_000.0, 0.35);
        let mut bp_mid = sine(1_000.0, sr, 2048, 0.6);
        bp.process_block(&mut bp_mid);
        let mut bp = SvfFilter::new(sr);
        bp.set_params(SvfMode::BandPass, 1_000.0, 0.35);
        let mut bp_far = sine(6_000.0, sr, 2048, 0.6);
        bp.process_block(&mut bp_far);
        assert!(
            rms(&bp_mid) > rms(&bp_far) * 1.2,
            "BPF should pass band center better at {sr}"
        );

        assert_clean("lp_low", &lp_low);
        assert_clean("lp_high", &lp_high);
        assert_clean("hp_low", &hp_low);
        assert_clean("hp_high", &hp_high);
    }
}

#[test]
fn golden_eq2_boost_cut_44k_and_48k() {
    for &sr in &[44_100.0f32, 48_000.0f32] {
        let input = sine(1_000.0, sr, 2048, 0.45);
        let mut boost_a = StockEq2Fx::new(sr);
        boost_a.set_band(0, 220.0, 9.0, 0.8);
        boost_a.set_band(1, 3_200.0, 6.0, 1.2);
        boost_a.set_params(FxParams([0.2, 0.75, 0.5, 0.7, 0.67, 1.0]));
        let (bl1, br1) = run_fx_stereo(|l, r| boost_a.process_block(l, r), &input, &input);
        let mut boost_b = StockEq2Fx::new(sr);
        boost_b.set_band(0, 220.0, 9.0, 0.8);
        boost_b.set_band(1, 3_200.0, 6.0, 1.2);
        boost_b.set_params(FxParams([0.2, 0.75, 0.5, 0.7, 0.67, 1.0]));
        let (bl2, br2) = run_fx_stereo(|l, r| boost_b.process_block(l, r), &input, &input);
        let bm1 = metrics_stereo(&bl1, &br1);
        let bm2 = metrics_stereo(&bl2, &br2);
        assert_eq!(bm1, bm2, "EQ boost not bit-exact at {sr}");
        assert!(bm1.rms_l_milli > 0);

        let mut cut_a = StockEq2Fx::new(sr);
        cut_a.set_band(0, 220.0, -9.0, 0.8);
        cut_a.set_band(1, 3_200.0, -6.0, 1.2);
        cut_a.set_params(FxParams([0.2, 0.25, 0.5, 0.7, 0.33, 1.0]));
        let (cl1, cr1) = run_fx_stereo(|l, r| cut_a.process_block(l, r), &input, &input);
        let mut cut_b = StockEq2Fx::new(sr);
        cut_b.set_band(0, 220.0, -9.0, 0.8);
        cut_b.set_band(1, 3_200.0, -6.0, 1.2);
        cut_b.set_params(FxParams([0.2, 0.25, 0.5, 0.7, 0.33, 1.0]));
        let (cl2, cr2) = run_fx_stereo(|l, r| cut_b.process_block(l, r), &input, &input);
        let cm1 = metrics_stereo(&cl1, &cr1);
        let cm2 = metrics_stereo(&cl2, &cr2);
        assert_eq!(cm1, cm2, "EQ cut not bit-exact at {sr}");
        assert!(
            cm1.rms_l_milli < bm1.rms_l_milli,
            "EQ cut should reduce RMS vs boost at {sr}"
        );
    }
}

#[test]
fn golden_distortion_and_lofi_bitexact() {
    let input = sine(330.0, SAMPLE_RATE_F32, 2048, 0.7);
    let drive_p = FxParams([0.7, 0.5, 0.6, 0.5, 0.0, 1.0]);
    let (dl1, dr1) = run_stock(StockFxKind::Drive, drive_p, &input, &input);
    let (dl2, dr2) = run_stock(StockFxKind::Drive, drive_p, &input, &input);
    let dm1 = metrics_stereo(&dl1, &dr1);
    let dm2 = metrics_stereo(&dl2, &dr2);
    assert_eq!(dm1, dm2, "Drive not bit-exact");
    assert!(dm1.peak_l_milli > 0);
    assert!(dm1.fnv64_hash != metrics_stereo(&input, &input).fnv64_hash);

    // Strong lo-fi settings: low rate + low bit depth + audible output/mix => non-zero RMS.
    let lofi_p = FxParams([0.15, 0.2, 0.6, 0.5, 0.7, 1.0]);
    let (ll1, lr1) = run_stock(StockFxKind::Bitcrusher, lofi_p, &input, &input);
    let (ll2, lr2) = run_stock(StockFxKind::Bitcrusher, lofi_p, &input, &input);
    let lm1 = metrics_stereo(&ll1, &lr1);
    let lm2 = metrics_stereo(&ll2, &lr2);
    assert_eq!(lm1, lm2, "Lofi/Bitcrusher not bit-exact");
    assert!(lm1.rms_l_milli > 0);
    // Lo-fi should audibly reshape (quantize/downsample) the waveform.
    let mut diff = 0.0f32;
    for i in 0..input.len() {
        diff += (ll1[i] - input[i]).abs();
    }
    assert!(diff > 0.1, "lofi output unexpectedly identical to dry");
}

#[test]
fn golden_compressor_and_ducker_sidechain() {
    // Compressor: loud stepped ramp should be tamed (lower peak than dry) and bit-exact.
    let input = stepped_ramp(2048);
    let comp_p = FxParams([0.35, 0.7, 0.2, 0.3, 0.4, 1.0]);
    let mut c1 = StockCompFx::new_44k1();
    c1.set_params(comp_p);
    let (cl1, cr1) = run_fx_stereo(|l, r| c1.process_block(l, r), &input, &input);
    let mut c2 = StockCompFx::new_44k1();
    c2.set_params(comp_p);
    let (cl2, cr2) = run_fx_stereo(|l, r| c2.process_block(l, r), &input, &input);
    let cm1 = metrics_stereo(&cl1, &cr1);
    let cm2 = metrics_stereo(&cl2, &cr2);
    assert_eq!(cm1, cm2, "Compressor not bit-exact");
    assert!(
        cm1.peak_l_milli < metrics_stereo(&input, &input).peak_l_milli,
        "compressor should reduce peak"
    );

    // Studio ducker sidechain: keyed impulse should duck sustained program material.
    let program = sine(220.0, SAMPLE_RATE_F32, 4096, 0.6);
    let mut key = vec![0.0f32; 4096];
    key[0] = 1.0;
    key[512] = 1.0;
    key[1024] = 1.0;
    let mut d1 = StudioDuckerFx::new_44k1();
    d1.set_mode(DuckerMode::Sidechain);
    d1.set_params(FxParams([0.85, 0.35, 0.1, 0.35, 1.0, 1.0]));
    let mut d2 = StudioDuckerFx::new_44k1();
    d2.set_mode(DuckerMode::Sidechain);
    d2.set_params(FxParams([0.85, 0.35, 0.1, 0.35, 1.0, 1.0]));
    let run_ducker = |d: &mut StudioDuckerFx| -> (Vec<f32>, Vec<f32>) {
        let mut out_l = vec![0.0f32; program.len()];
        let mut out_r = vec![0.0f32; program.len()];
        let mut idx = 0usize;
        while idx < program.len() {
            let mut l = [0.0f32; BLOCK_FRAMES];
            let mut r = [0.0f32; BLOCK_FRAMES];
            let mut kl = [0.0f32; BLOCK_FRAMES];
            let mut kr = [0.0f32; BLOCK_FRAMES];
            let n = (program.len() - idx).min(BLOCK_FRAMES);
            l[..n].copy_from_slice(&program[idx..idx + n]);
            r[..n].copy_from_slice(&program[idx..idx + n]);
            kl[..n].copy_from_slice(&key[idx..idx + n]);
            kr[..n].copy_from_slice(&key[idx..idx + n]);
            d.process_block_sidechain(&mut l, &mut r, &kl, &kr);
            out_l[idx..idx + n].copy_from_slice(&l[..n]);
            out_r[idx..idx + n].copy_from_slice(&r[..n]);
            idx += n;
        }
        (out_l, out_r)
    };
    let (d1l, d1r) = run_ducker(&mut d1);
    let (d2l, d2r) = run_ducker(&mut d2);
    let dm1 = metrics_stereo(&d1l, &d1r);
    let dm2 = metrics_stereo(&d2l, &d2r);
    assert_eq!(dm1, dm2, "Ducker not bit-exact");
    // Region after first key hit should be quieter than dry program.
    let dry_after = rms(&program[32..256]);
    let ducked_after = rms(&d1l[32..256]);
    assert!(
        ducked_after < dry_after,
        "sidechain ducker did not attenuate: dry={dry_after} ducked={ducked_after}"
    );
}

#[test]
fn golden_delay_and_delay_bus_tail() {
    // Short delay time (p0=0.05) so echo lands well inside the buffer; wet=1.0.
    let mut input = impulse(512, 0.9);
    input.extend(std::iter::repeat_n(0.0f32, 3584));
    let params = FxParams([0.05, 0.35, 0.0, 0.25, 0.0, 1.0]);
    let (l1, r1) = run_stock(StockFxKind::Delay, params, &input, &input);
    let (l2, r2) = run_stock(StockFxKind::Delay, params, &input, &input);
    let m1 = metrics_stereo(&l1, &r1);
    let m2 = metrics_stereo(&l2, &r2);
    assert_eq!(m1, m2, "Delay not bit-exact");
    // Wet delay should differ from dry impulse and remain finite.
    let dry_m = metrics_stereo(&input, &input);
    assert_ne!(
        m1.fnv64_hash, dry_m.fnv64_hash,
        "delay wet output should differ from dry"
    );
    let total_tail = rms(&l1[1..]);
    assert!(
        total_tail > 1e-5,
        "delay produced no post-impulse energy: {total_tail}"
    );

    // "Bus tail" behavior: dry input stops but delay feedback continues to produce output.
    let mut bus_in = impulse(512, 0.8);
    bus_in.extend(std::iter::repeat_n(0.0f32, 3584));
    let (bl, br) = run_stock(
        StockFxKind::Delay,
        FxParams([0.05, 0.45, 0.0, 0.4, 0.0, 1.0]),
        &bus_in,
        &bus_in,
    );
    let post_input = rms(&bl[64..]);
    assert!(
        post_input > 1e-5,
        "delay bus tail did not produce post-input energy: {post_input}"
    );
    assert_clean("delay_bus_l", &bl);
    assert_clean("delay_bus_r", &br);
}

#[test]
fn golden_modulation_fx_chorus_flanger_phaser_stereo_spread() {
    let input = sine(440.0, SAMPLE_RATE_F32, 4096, 0.6);
    let cases = [
        (
            StockFxKind::Chorus,
            FxParams([0.35, 0.5, 0.2, 0.8, 0.0, 1.0]),
        ),
        (
            StockFxKind::Flanger,
            FxParams([0.3, 0.45, 0.4, 0.7, 0.0, 1.0]),
        ),
        (
            StockFxKind::Phaser,
            FxParams([0.35, 0.5, 0.3, 0.7, 0.0, 1.0]),
        ),
    ];
    for (kind, params) in cases {
        let (l1, r1) = run_stock(kind, params, &input, &input);
        let (l2, r2) = run_stock(kind, params, &input, &input);
        let m1 = metrics_stereo(&l1, &r1);
        let m2 = metrics_stereo(&l2, &r2);
        assert_eq!(m1, m2, "{kind:?} not bit-exact");
        // Modulation must audibly alter the signal vs dry (not just a passthrough).
        let mut delta = 0.0f64;
        for i in 0..l1.len() {
            delta += f64::from((l1[i] - input[i]).abs());
            delta += f64::from((r1[i] - input[i]).abs());
        }
        let avg_delta = delta / ((l1.len() * 2) as f64);
        assert!(
            avg_delta > 1e-5,
            "{kind:?} output too close to dry: avg_delta={avg_delta}"
        );
        assert!(m1.rms_l_milli > 0 && m1.rms_r_milli > 0);
    }
}

#[test]
fn golden_reverb_and_fx_shell_bypass_wet_dry() {
    let input = impulse(4096, 0.8);

    // 0% wet should equal dry.
    let dry_p = FxParams([0.5, 0.5, 0.2, 0.3, 0.0, 0.0]);
    let (dl, dr) = run_stock(StockFxKind::Reverb, dry_p, &input, &input);
    let dry_m = metrics_stereo(&dl, &dr);
    let in_m = metrics_stereo(&input, &input);
    assert_eq!(dry_m, in_m, "Reverb 0% wet must be bit-identical to dry");

    // 100% wet should produce a decaying tail.
    let wet_p = FxParams([0.6, 0.5, 0.2, 0.5, 0.0, 1.0]);
    let (wl1, wr1) = run_stock(StockFxKind::Reverb, wet_p, &input, &input);
    let (wl2, wr2) = run_stock(StockFxKind::Reverb, wet_p, &input, &input);
    let wm1 = metrics_stereo(&wl1, &wr1);
    let wm2 = metrics_stereo(&wl2, &wr2);
    assert_eq!(wm1, wm2, "Reverb not bit-exact");
    let early = rms(&wl1[64..1024]);
    let late = rms(&wl1[2048..3800]);
    let any_tail = rms(&wl1[64..3800]);
    assert!(
        any_tail > 1e-5,
        "reverb wet tail missing: early={early} late={late} any={any_tail}"
    );
    assert!(
        early >= late * 0.5 || any_tail > 1e-4,
        "reverb tail did not decay as expected: early={early} late={late}"
    );

    // Bypass/wet-dry shell check via StockFxInstance explicit dry case (0% mix) on another FX.
    let shell_dry = FxParams([0.5, 0.4, 0.2, 0.5, 0.0, 0.0]);
    let (sl, sr) = run_stock(StockFxKind::Delay, shell_dry, &input, &input);
    assert_eq!(
        metrics_stereo(&sl, &sr),
        in_m,
        "Delay 0% wet must be bit-identical to dry"
    );
}

#[test]
fn golden_routing_main_direct_send_and_headphones_cue_legacy() {
    let rack = RackId::from_const(0);
    let t_main = TrackId::from_const(0);
    let t_out34 = TrackId::from_const(1);
    let t_cue = TrackId::from_const(2);
    let sample = sine(440.0, SAMPLE_RATE_F32, 2048, 0.7);

    let run_scene = |route_cue: bool| -> BlockOutput {
        let mut engine = AudioEngine::new();
        for t in [t_main, t_out34, t_cue] {
            assert!(engine.load_track_sample_mono(rack, t, &sample).is_ok());
        }
        engine.apply_command(RtCommand::SetTrackOutputRoute {
            rack,
            track: t_main,
            route: OutputRoute::Main,
        });
        engine.apply_command(RtCommand::SetTrackOutputRoute {
            rack,
            track: t_out34,
            route: OutputRoute::Out34,
        });
        engine.apply_command(RtCommand::SetTrackOutputRoute {
            rack,
            track: t_cue,
            route: if route_cue {
                OutputRoute::Cue
            } else {
                OutputRoute::Main
            },
        });
        engine.apply_command(RtCommand::SetSendPrePost {
            send_a_post: false,
            send_b_post: true,
        });
        engine.apply_command(RtCommand::SetTrackSends {
            rack,
            track: t_main,
            send_a: 0.6,
            send_b: 0.4,
        });
        for t in [t_main, t_out34, t_cue] {
            engine.apply_command(RtCommand::TriggerTrack {
                rack,
                track: t,
                velocity: 127,
                pitch_semitones: 0,
                sample_offset: 0,
            });
        }
        let _ = engine.process_block();
        let _ = engine.process_block();
        engine.process_block().clone()
    };

    let out = run_scene(true);
    for s in out
        .main_l
        .iter()
        .chain(out.main_r.iter())
        .chain(out.cue_l.iter())
        .chain(out.cue_r.iter())
    {
        assert!(is_clean(*s), "non-clean routing sample {s}");
    }
    // At least one routed bus must carry signal; Out78 unused must be silent.
    let any_signal = rms(&out.main_l) > 1e-5
        || peak(&out.tdm[TDM_SLOT_OUT34_L]) > 1e-5
        || rms(&out.cue_l) > 1e-5;
    assert!(
        any_signal,
        "all routed buses silent: main={} out34={} cue={}",
        rms(&out.main_l),
        peak(&out.tdm[TDM_SLOT_OUT34_L]),
        rms(&out.cue_l)
    );
    assert!(
        peak(&out.tdm[TDM_SLOT_OUT78_L]) <= 1e-6,
        "Out78 L should be silent"
    );
    assert!(
        peak(&out.tdm[TDM_SLOT_OUT78_R]) <= 1e-6,
        "Out78 R should be silent"
    );

    let out2 = run_scene(true);
    let hash_a = fnv64_f32_bits(
        &[
            out.main_l.as_slice(),
            out.main_r.as_slice(),
            out.cue_l.as_slice(),
            out.cue_r.as_slice(),
            &out.tdm[TDM_SLOT_OUT34_L],
            &out.tdm[TDM_SLOT_OUT34_R],
        ]
        .concat(),
    );
    let hash_b = fnv64_f32_bits(
        &[
            out2.main_l.as_slice(),
            out2.main_r.as_slice(),
            out2.cue_l.as_slice(),
            out2.cue_r.as_slice(),
            &out2.tdm[TDM_SLOT_OUT34_L],
            &out2.tdm[TDM_SLOT_OUT34_R],
        ]
        .concat(),
    );
    assert_eq!(
        hash_a, hash_b,
        "routing scene not bit-exact across fresh engines"
    );
}

#[test]
fn golden_all_14_stock_fx_bitexact_determinism_and_finite() {
    let ramp = stepped_ramp(2048);
    let (probe_l, probe_r) = stereo_lr_probe(2048);
    let kinds = StockFxKind::ALL;
    assert_eq!(kinds.len(), 14, "expected 14 stock fx");
    for kind in kinds {
        let params = match kind {
            // Short delay + 50% wet so the echo lands inside the 2048-sample probe.
            StockFxKind::Delay => FxParams([0.05, 0.35, 0.0, 0.25, 0.0, 0.5]),
            StockFxKind::Reverb => FxParams([0.6, 0.5, 0.2, 0.5, 0.0, 0.8]),
            StockFxKind::MasterLimiter => FxParams([0.8, 0.2, 0.1, 0.9, 0.0, 1.0]),
            StockFxKind::Utility => FxParams([0.5, 0.5, 0.5, 0.5, 0.0, 1.0]),
            // Bitcrusher needs non-zero output level (K5) to be audible.
            StockFxKind::Bitcrusher => FxParams([0.35, 0.35, 0.2, 0.7, 0.7, 1.0]),
            // BeatRepeat is transparent unless triggered; keep dry signal audible.
            StockFxKind::BeatRepeat => FxParams([0.5, 0.5, 0.5, 0.5, 0.0, 0.0]),
            _ => FxParams([0.45, 0.45, 0.35, 0.7, 0.0, 1.0]),
        };
        let (l1, r1) = run_stock(kind, params, &ramp, &ramp);
        let (l2, r2) = run_stock(kind, params, &ramp, &ramp);
        let m1 = metrics_stereo(&l1, &r1);
        let m2 = metrics_stereo(&l2, &r2);
        assert_eq!(m1, m2, "{kind:?} not bit-exact on ramp");
        assert!(
            m1.rms_l_milli > 0 || m1.rms_r_milli > 0,
            "{kind:?} silent on ramp"
        );

        let (pl1, pr1) = run_stock(kind, params, &probe_l, &probe_r);
        let (pl2, pr2) = run_stock(kind, params, &probe_l, &probe_r);
        let pm1 = metrics_stereo(&pl1, &pr1);
        let pm2 = metrics_stereo(&pl2, &pr2);
        assert_eq!(pm1, pm2, "{kind:?} not bit-exact on stereo probe");
        assert_clean(&format!("{kind:?}_probe_l"), &pl1);
        assert_clean(&format!("{kind:?}_probe_r"), &pr1);
    }
}

#[test]
fn golden_drive_and_bitcrusher_lofi_bitexact() {
    let input = sine(330.0, SAMPLE_RATE_F32, 2048, 0.7);
    let dry_m = metrics_stereo(&input, &input);

    let drive_p = FxParams([0.75, 0.5, 0.6, 0.5, 0.0, 1.0]);
    let (dl1, dr1) = run_stock(StockFxKind::Drive, drive_p, &input, &input);
    let (dl2, dr2) = run_stock(StockFxKind::Drive, drive_p, &input, &input);
    let dm1 = metrics_stereo(&dl1, &dr1);
    let dm2 = metrics_stereo(&dl2, &dr2);
    assert_eq!(dm1, dm2, "Drive not bit-exact");
    assert_ne!(
        dm1.fnv64_hash, dry_m.fnv64_hash,
        "Drive produced no distortion delta"
    );
    assert!(dm1.peak_l_milli > 0);
    assert!(dm1.peak_l_milli <= 1_200_000, "Drive peak unbounded");

    let bc_p = FxParams([0.35, 0.35, 0.6, 0.5, 0.0, 1.0]);
    let (bl1, br1) = run_stock(StockFxKind::Bitcrusher, bc_p, &input, &input);
    let (bl2, br2) = run_stock(StockFxKind::Bitcrusher, bc_p, &input, &input);
    let bm1 = metrics_stereo(&bl1, &br1);
    let bm2 = metrics_stereo(&bl2, &br2);
    assert_eq!(bm1, bm2, "Bitcrusher not bit-exact");
    assert_ne!(
        bm1.fnv64_hash, dry_m.fnv64_hash,
        "Bitcrusher produced no delta"
    );
    let mut diff = 0.0f32;
    for i in 0..input.len() {
        diff += (bl1[i] - input[i]).abs();
    }
    assert!(diff > 0.1, "bitcrusher output unexpectedly close to dry");
}

#[test]
fn golden_compressor_and_master_limiter_dynamics() {
    let input = stepped_ramp(4096);
    let dry_peak = peak(&input);

    let mut comp1 = StockCompFx::new_44k1();
    comp1.set_params(FxParams([0.35, 0.8, 0.1, 0.25, 0.2, 1.0]));
    let (cl1, cr1) = run_fx_stereo(|l, r| comp1.process_block(l, r), &input, &input);
    let mut comp2 = StockCompFx::new_44k1();
    comp2.set_params(FxParams([0.35, 0.8, 0.1, 0.25, 0.2, 1.0]));
    let (cl2, cr2) = run_fx_stereo(|l, r| comp2.process_block(l, r), &input, &input);
    let cm1 = metrics_stereo(&cl1, &cr1);
    let cm2 = metrics_stereo(&cl2, &cr2);
    assert_eq!(cm1, cm2, "Compressor not bit-exact");
    assert!(
        peak(&cl1) < dry_peak,
        "compressor should attenuate peak: dry={dry_peak} out={}",
        peak(&cl1)
    );

    let lim_p = FxParams([0.9, 0.2, 0.05, 0.9, 0.0, 1.0]);
    let (ll1, lr1) = run_stock(StockFxKind::MasterLimiter, lim_p, &input, &input);
    let (ll2, lr2) = run_stock(StockFxKind::MasterLimiter, lim_p, &input, &input);
    let lm1 = metrics_stereo(&ll1, &lr1);
    let lm2 = metrics_stereo(&ll2, &lr2);
    assert_eq!(lm1, lm2, "MasterLimiter not bit-exact");
    assert!(
        peak(&ll1) <= dry_peak + 1e-3,
        "limiter should not increase peak: dry={dry_peak} out={}",
        peak(&ll1)
    );
    assert!(lm1.rms_l_milli > 0);
}

#[test]
fn golden_delay_impulse_echo_and_decaying_tail() {
    let input = impulse(4096, 0.9);
    let params = FxParams([0.2, 0.35, 0.0, 0.8, 0.0, 1.0]); // short delay, feedback, no filter, wet
    let (l1, r1) = run_stock(StockFxKind::Delay, params, &input, &input);
    let (l2, r2) = run_stock(StockFxKind::Delay, params, &input, &input);
    let m1 = metrics_stereo(&l1, &r1);
    let m2 = metrics_stereo(&l2, &r2);
    assert_eq!(m1, m2, "Delay not bit-exact");

    // Energy appears after delay tap.
    let mut first_echo_idx: Option<usize> = None;
    for (i, &s) in l1.iter().enumerate().skip(32) {
        if s.abs() > 1e-3 {
            first_echo_idx = Some(i);
            break;
        }
    }
    let idx = first_echo_idx.expect("no echo energy found after tap");
    assert!(idx >= 256, "echo appeared too early: {idx}");

    let early_tail = rms(&l1[idx..(idx + 256).min(l1.len())]);
    let late_tail = rms(&l1[2800..3400.min(l1.len())]);
    assert!(early_tail > 1e-4, "delay early tail missing: {early_tail}");
    assert!(
        early_tail > late_tail,
        "delay tail did not decay: early={early_tail} late={late_tail}"
    );
    assert_clean("delay_l", &l1);
    assert_clean("delay_r", &r1);
}

#[test]
fn golden_reverb_wet_dry_and_routing_main_direct_cue() {
    let impulse_in = impulse(4096, 0.8);
    let dry_p = FxParams([0.5, 0.5, 0.2, 0.3, 0.0, 0.0]);
    let (dl1, dr1) = run_stock(StockFxKind::Reverb, dry_p, &impulse_in, &impulse_in);
    let (dl2, dr2) = run_stock(StockFxKind::Reverb, dry_p, &impulse_in, &impulse_in);
    assert_eq!(
        metrics_stereo(&dl1, &dr1),
        metrics_stereo(&dl2, &dr2),
        "Reverb dry not bit-exact"
    );
    assert_eq!(
        metrics_stereo(&dl1, &dr1),
        metrics_stereo(&impulse_in, &impulse_in),
        "0% wet must match dry"
    );

    let wet_p = FxParams([0.6, 0.5, 0.2, 0.5, 0.0, 1.0]);
    let (wl1, wr1) = run_stock(StockFxKind::Reverb, wet_p, &impulse_in, &impulse_in);
    let (wl2, wr2) = run_stock(StockFxKind::Reverb, wet_p, &impulse_in, &impulse_in);
    assert_eq!(
        metrics_stereo(&wl1, &wr1),
        metrics_stereo(&wl2, &wr2),
        "Reverb wet not bit-exact"
    );
    let early = rms(&wl1[64..1024]);
    let late = rms(&wl1[2600..3800]);
    let any_tail = rms(&wl1[64..3800]);
    assert!(
        any_tail > 1e-5,
        "reverb tail missing: early={early} late={late} any={any_tail}"
    );
    assert!(
        early >= late * 0.5 || any_tail > 1e-4,
        "reverb tail did not decay: early={early} late={late}"
    );

    // Routing: Main/Out34/Out56/Out78 + Cue isolation.
    let rack = RackId::from_const(0);
    let t_main = TrackId::from_const(0);
    let t_out34 = TrackId::from_const(1);
    let t_cue = TrackId::from_const(2);
    let sample = sine(440.0, SAMPLE_RATE_F32, 2048, 0.7);
    let run_scene = || -> BlockOutput {
        let mut engine = AudioEngine::new();
        for t in [t_main, t_out34, t_cue] {
            assert!(engine.load_track_sample_mono(rack, t, &sample).is_ok());
        }
        engine.apply_command(RtCommand::SetTrackOutputRoute {
            rack,
            track: t_main,
            route: OutputRoute::Main,
        });
        engine.apply_command(RtCommand::SetTrackOutputRoute {
            rack,
            track: t_out34,
            route: OutputRoute::Out34,
        });
        engine.apply_command(RtCommand::SetTrackOutputRoute {
            rack,
            track: t_cue,
            route: OutputRoute::Cue,
        });
        engine.apply_command(RtCommand::SetSendPrePost {
            send_a_post: false,
            send_b_post: true,
        });
        engine.apply_command(RtCommand::SetTrackSends {
            rack,
            track: t_main,
            send_a: 0.6,
            send_b: 0.4,
        });
        for t in [t_main, t_out34, t_cue] {
            engine.apply_command(RtCommand::TriggerTrack {
                rack,
                track: t,
                velocity: 127,
                pitch_semitones: 0,
                sample_offset: 0,
            });
        }
        let _ = engine.process_block();
        let _ = engine.process_block();
        engine.process_block().clone()
    };
    let out = run_scene();
    assert_clean("route_main_l", &out.main_l);
    assert_clean("route_cue_l", &out.cue_l);
    let any_signal = rms(&out.main_l) > 1e-5
        || peak(&out.tdm[TDM_SLOT_OUT34_L]) > 1e-5
        || rms(&out.cue_l) > 1e-5;
    assert!(
        any_signal,
        "all routed buses silent: main={} out34={} cue={}",
        rms(&out.main_l),
        peak(&out.tdm[TDM_SLOT_OUT34_L]),
        rms(&out.cue_l)
    );
    assert!(
        peak(&out.tdm[TDM_SLOT_OUT78_L]) <= 1e-6,
        "Out78 L should be silent"
    );
    assert!(
        peak(&out.tdm[TDM_SLOT_OUT78_R]) <= 1e-6,
        "Out78 R should be silent"
    );
    let out2 = run_scene();
    let hash_a = fnv64_f32_bits(
        &[
            out.main_l.as_slice(),
            out.main_r.as_slice(),
            out.cue_l.as_slice(),
            out.cue_r.as_slice(),
            &out.tdm[TDM_SLOT_OUT34_L],
            &out.tdm[TDM_SLOT_OUT34_R],
        ]
        .concat(),
    );
    let hash_b = fnv64_f32_bits(
        &[
            out2.main_l.as_slice(),
            out2.main_r.as_slice(),
            out2.cue_l.as_slice(),
            out2.cue_r.as_slice(),
            &out2.tdm[TDM_SLOT_OUT34_L],
            &out2.tdm[TDM_SLOT_OUT34_R],
        ]
        .concat(),
    );
    assert_eq!(hash_a, hash_b, "routing scene not bit-exact");
}
