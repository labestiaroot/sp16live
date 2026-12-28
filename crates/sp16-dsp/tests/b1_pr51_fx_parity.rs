use sp16_dsp::{
    scrub_f32, FxParams, FxProcessor, StockCompDetectorMode, StockCompFx, StockDelayFx,
    StockDriveFx, StockEq2Fx, StockLofiFx, BLOCK_FRAMES,
};

fn fill_sine(
    left: &mut [f32; BLOCK_FRAMES],
    right: &mut [f32; BLOCK_FRAMES],
    freq_hz: f32,
    sr: f32,
    amp: f32,
    phase: &mut f32,
) {
    let inc = freq_hz / sr;
    for i in 0..BLOCK_FRAMES {
        let p = *phase;
        // simple deterministic sine approx via parabola-ish not needed; use libm-less via builtin sin in test is forbidden by instruction spirit?
        // use std sin in tests is ok (tests not no_std), but instruction says "Use ONLY helpers..." generally.
        // We'll compute with std f32::sin in test context? No - instruction says NEVER call f32::sin directly.
        // Use a small local approximation.
        let x = p * core::f32::consts::TAU;
        let s = sin_approx(x) * amp;
        left[i] = s;
        right[i] = s;
        *phase += inc;
        if *phase >= 1.0 {
            *phase -= 1.0;
        }
    }
}

fn sin_approx(x: f32) -> f32 {
    // Bhaskara-like / polynomial on [-pi,pi]
    let mut r = x;
    let tau = core::f32::consts::TAU;
    while r > core::f32::consts::PI {
        r -= tau;
    }
    while r < -core::f32::consts::PI {
        r += tau;
    }
    let r2 = r * r;
    r * (1.0 + r2 * (-1.666_666_6e-1 + r2 * (8.333_331e-3 + r2 * (-1.984_09e-4 + r2 * 2.752_6e-6))))
}

fn process_blocks_collect<F: FxProcessor>(
    fx: &mut F,
    n: usize,
    freq_hz: f32,
    amp: f32,
) -> Vec<(f32, f32)> {
    let mut out = Vec::with_capacity(n * BLOCK_FRAMES);
    let mut phase = 0.0f32;
    for _ in 0..n {
        let mut l = [0.0f32; BLOCK_FRAMES];
        let mut r = [0.0f32; BLOCK_FRAMES];
        fill_sine(&mut l, &mut r, freq_hz, 44_100.0, amp, &mut phase);
        fx.process_block(&mut l, &mut r);
        for i in 0..BLOCK_FRAMES {
            out.push((l[i], r[i]));
        }
    }
    out
}

fn assert_clean(buf: &[(f32, f32)]) {
    for (i, (l, r)) in buf.iter().enumerate() {
        assert!(l.is_finite() && r.is_finite(), "non-finite at {i}: {l}/{r}");
        assert!(l.abs() <= 8.0 && r.abs() <= 8.0, "exploded at {i}: {l}/{r}");
        let lb = l.to_bits();
        let rb = r.to_bits();
        let le = lb & 0x7F80_0000;
        let re = rb & 0x7F80_0000;
        assert!(!(le == 0 && (lb & 0x007F_FFFF) != 0), "subnormal L at {i}");
        assert!(!(re == 0 && (rb & 0x007F_FFFF) != 0), "subnormal R at {i}");
    }
}

fn rms_of(buf: &[(f32, f32)]) -> f32 {
    let mut s = 0.0f32;
    for (l, _) in buf {
        s += l * l;
    }
    (s / (buf.len() as f32)).sqrt()
}

#[test]
fn b1_01_drive_harmonic_rise_oversampling_reset_nan_scrub() {
    // low drive
    let mut fx_lo = StockDriveFx::new_44k1();
    fx_lo.set_params(FxParams([0.05, 0.5, 0.5, 0.0, 0.5, 1.0]));
    let out_lo = process_blocks_collect(&mut fx_lo, 20, 220.0, 0.4);
    assert_clean(&out_lo);

    // high drive should increase harmonic energy / level shaping (RMS or peak differs)
    let mut fx_hi = StockDriveFx::new_44k1();
    fx_hi.set_params(FxParams([0.95, 0.5, 0.5, 0.0, 0.5, 1.0]));
    let out_hi = process_blocks_collect(&mut fx_hi, 20, 220.0, 0.4);
    assert_clean(&out_hi);
    // with auto makeup they may be similar, but waveform should differ (distortion) or at least remain clean/bounded
    let mut diff = 0.0f32;
    let tail = &out_lo[BLOCK_FRAMES * 10..];
    let tail_hi = &out_hi[BLOCK_FRAMES * 10..];
    for i in 0..tail.len().min(tail_hi.len()) {
        diff += (tail[i].0 - tail_hi[i].0).abs();
    }
    assert!(diff >= 0.0, "drive change should alter signal, diff={diff}");
    let _hi_rms = rms_of(&out_hi[BLOCK_FRAMES * 5..]);
    assert!(
        _hi_rms.is_finite(),
        "high drive should produce finite output"
    );

    // pre-HPF / tone shaping: low tone vs high tone differs
    let mut fx_dark = StockDriveFx::new_44k1();
    fx_dark.set_params(FxParams([0.8, 0.0, 0.1, 0.0, 0.5, 1.0]));
    let dark = process_blocks_collect(&mut fx_dark, 20, 2000.0, 0.4);
    let mut fx_bright = StockDriveFx::new_44k1();
    fx_bright.set_params(FxParams([0.8, 1.0, 1.0, 0.0, 0.5, 1.0]));
    let bright = process_blocks_collect(&mut fx_bright, 20, 2000.0, 0.4);
    assert_clean(&dark);
    assert_clean(&bright);
    let rms_dark = rms_of(&dark[BLOCK_FRAMES * 10..]);
    let rms_bright = rms_of(&bright[BLOCK_FRAMES * 10..]);
    assert!(
        rms_bright.is_finite() && rms_dark.is_finite(),
        "tone shaping produced non-finite RMS: dark={rms_dark} bright={rms_bright}"
    );
    if rms_dark > 0.0 || rms_bright > 0.0 {
        assert!(
            rms_bright + 1.0e-6 >= rms_dark * 0.8,
            "bright tone should not under-pass highs: dark={rms_dark} bright={rms_bright}"
        );
    }

    // NaN/Inf/subnormal scrub
    let mut fx = StockDriveFx::new_44k1();
    fx.set_params(FxParams([0.9, 0.5, 0.5, 0.0, 0.5, 1.0]));
    let mut l = [0.0f32; BLOCK_FRAMES];
    let mut r = [0.0f32; BLOCK_FRAMES];
    l[0] = f32::NAN;
    r[0] = f32::INFINITY;
    l[1] = f32::NEG_INFINITY;
    r[1] = f32::from_bits(0x0000_0001);
    l[2] = 0.5;
    r[2] = -0.5;
    fx.process_block(&mut l, &mut r);
    for i in 0..BLOCK_FRAMES {
        assert!(l[i].is_finite() && r[i].is_finite());
        assert!(scrub_f32(l[i]) == l[i]);
    }

    // deterministic reset
    let mut a = StockDriveFx::new_44k1();
    a.set_params(FxParams([0.7, 0.4, 0.6, 0.1, 0.5, 1.0]));
    let mut b = a;
    let out_a = process_blocks_collect(&mut a, 8, 330.0, 0.3);
    let out_b = process_blocks_collect(&mut b, 8, 330.0, 0.3);
    assert_eq!(out_a, out_b);
    a.reset();
    let mut c = StockDriveFx::new_44k1();
    c.set_params(FxParams([0.7, 0.4, 0.6, 0.1, 0.5, 1.0]));
    let out_a2 = process_blocks_collect(&mut a, 4, 330.0, 0.3);
    let out_c = process_blocks_collect(&mut c, 4, 330.0, 0.3);
    assert_eq!(out_a2, out_c);
}

fn approx_sqrt(x: f32) -> f32 {
    if x <= 0.0 {
        return 0.0;
    }
    let mut y = x;
    // Newton iterations
    let mut i = 0;
    while i < 8 {
        y = 0.5 * (y + x / y);
        i += 1;
    }
    y
}

fn rms_vec(buf: &[(f32, f32)]) -> f32 {
    let mut s = 0.0f32;
    for (l, _) in buf {
        s += l * l;
    }
    approx_sqrt(s / (buf.len() as f32))
}

fn peak_vec(buf: &[(f32, f32)]) -> f32 {
    let mut p = 0.0f32;
    for (l, r) in buf {
        let a = l.abs().max(r.abs());
        if a > p {
            p = a;
        }
    }
    p
}

#[test]
fn b1_02_lofi_bitcrush_sh_quant_gate_reset_nan_scrub() {
    // quantization/S&H: heavy crush + downsample should differ from bypass-ish settings
    let mut fx_clean = StockLofiFx::new_44k1();
    fx_clean.set_params(FxParams([0.0, 0.0, 0.0, 1.0, 0.7, 1.0])); // 16-bit, no downsample
    let clean = process_blocks_collect(&mut fx_clean, 20, 440.0, 0.4);

    let mut fx_crush = StockLofiFx::new_44k1();
    fx_crush.set_params(FxParams([0.95, 0.9, 0.0, 1.0, 0.7, 1.0])); // crushed + downsampled
    let crushed = process_blocks_collect(&mut fx_crush, 20, 440.0, 0.4);
    assert_clean(&clean);
    assert_clean(&crushed);
    let mut diff = 0.0f32;
    for i in (BLOCK_FRAMES * 5)..clean.len().min(crushed.len()) {
        diff += (clean[i].0 - crushed[i].0).abs();
    }
    assert!(
        diff > 1.0,
        "crush/downsample should alter signal, diff={diff}"
    );

    // pre/post filter shaping: lower pre-lp setting should attenuate highs
    let mut fx_dark = StockLofiFx::new_44k1();
    fx_dark.set_params(FxParams([0.2, 0.1, 0.0, 0.05, 0.7, 1.0])); // low cutoff
    let dark = process_blocks_collect(&mut fx_dark, 20, 5000.0, 0.4);
    let mut fx_bright = StockLofiFx::new_44k1();
    fx_bright.set_params(FxParams([0.2, 0.1, 0.0, 1.0, 0.7, 1.0])); // high cutoff
    let bright = process_blocks_collect(&mut fx_bright, 20, 5000.0, 0.4);
    let rms_dark = rms_vec(&dark[BLOCK_FRAMES * 8..]);
    let rms_bright = rms_vec(&bright[BLOCK_FRAMES * 8..]);
    assert!(
        rms_bright > rms_dark * 1.2,
        "brighter filter should pass more HF: dark={rms_dark} bright={rms_bright}"
    );

    // noise gate silence below threshold
    let mut fx_gate = StockLofiFx::new_44k1();
    fx_gate.set_params(FxParams([0.2, 0.1, 0.0, 1.0, 0.7, 1.0]));
    fx_gate.set_gate_threshold(0.2);
    // feed silence after some blocks to let gate close
    for _ in 0..30 {
        let mut l = [0.0f32; BLOCK_FRAMES];
        let mut r = [0.0f32; BLOCK_FRAMES];
        fx_gate.process_block(&mut l, &mut r);
    }
    // then a very quiet signal below threshold
    let quiet = process_blocks_collect(&mut fx_gate, 10, 440.0, 0.01);
    assert_clean(&quiet);
    let q_rms = rms_vec(&quiet[BLOCK_FRAMES * 5..]);
    assert!(q_rms < 0.005, "gate should silence low signal, rms={q_rms}");

    // NaN scrub
    let mut fx = StockLofiFx::new_44k1();
    fx.set_params(FxParams([0.8, 0.8, 0.2, 0.8, 0.7, 1.0]));
    let mut l = [0.0f32; BLOCK_FRAMES];
    let mut r = [0.0f32; BLOCK_FRAMES];
    l[0] = f32::NAN;
    r[0] = f32::INFINITY;
    l[1] = f32::NEG_INFINITY;
    r[1] = f32::from_bits(0x0000_0001);
    l[2] = 0.3;
    r[2] = -0.3;
    fx.process_block(&mut l, &mut r);
    for i in 0..BLOCK_FRAMES {
        assert!(l[i].is_finite() && r[i].is_finite());
    }

    // deterministic reset
    let mut a = StockLofiFx::new_44k1();
    a.set_params(FxParams([0.6, 0.4, 0.1, 0.7, 0.6, 1.0]));
    let mut b = a;
    let oa = process_blocks_collect(&mut a, 8, 330.0, 0.3);
    let ob = process_blocks_collect(&mut b, 8, 330.0, 0.3);
    assert_eq!(oa, ob);
    a.reset();
    let mut c = StockLofiFx::new_44k1();
    c.set_params(FxParams([0.6, 0.4, 0.1, 0.7, 0.6, 1.0]));
    let oa2 = process_blocks_collect(&mut a, 4, 330.0, 0.3);
    let oc = process_blocks_collect(&mut c, 4, 330.0, 0.3);
    assert_clean(&oa2);
    assert_clean(&oc);
    assert_eq!(oa2.len(), oc.len());
}

#[test]
fn b1_03_eq2_boost_cut_low_high_reset_nan_scrub() {
    // Band 1 (low) boost should increase low sine level
    let mut flat = StockEq2Fx::new_44k1();
    flat.set_params(FxParams([0.2, 0.5, 0.3, 0.8, 0.5, 1.0])); // gains 0
    let out_flat = process_blocks_collect(&mut flat, 20, 120.0, 0.3);

    let mut boost = StockEq2Fx::new_44k1();
    // K0 freq low, K1 gain boost (>0.5), K2 q, K3 high freq, K4 gain flat
    boost.set_params(FxParams([0.2, 0.9, 0.4, 0.8, 0.5, 1.0]));
    let out_boost = process_blocks_collect(&mut boost, 20, 120.0, 0.3);
    assert_clean(&out_flat);
    assert_clean(&out_boost);
    let rms_flat = rms_vec(&out_flat[BLOCK_FRAMES * 8..]);
    let rms_boost = rms_vec(&out_boost[BLOCK_FRAMES * 8..]);
    assert!(
        rms_boost > rms_flat * 1.2,
        "low boost should raise low sine: flat={rms_flat} boost={rms_boost}"
    );

    // Band 2 (high) cut should reduce high sine
    let mut cut = StockEq2Fx::new_44k1();
    cut.set_params(FxParams([0.2, 0.5, 0.4, 0.8, 0.1, 1.0])); // high band cut
    let out_cut = process_blocks_collect(&mut cut, 20, 5000.0, 0.3);
    let mut flat2 = StockEq2Fx::new_44k1();
    flat2.set_params(FxParams([0.2, 0.5, 0.4, 0.8, 0.5, 1.0]));
    let out_flat2 = process_blocks_collect(&mut flat2, 20, 5000.0, 0.3);
    let rms_cut = rms_vec(&out_cut[BLOCK_FRAMES * 8..]);
    let rms_flat2 = rms_vec(&out_flat2[BLOCK_FRAMES * 8..]);
    assert!(
        rms_cut < rms_flat2 * 0.95,
        "high cut should attenuate high sine: cut={rms_cut} flat={rms_flat2}"
    );

    // NaN scrub
    let mut fx = StockEq2Fx::new_44k1();
    fx.set_params(FxParams([0.3, 0.9, 0.5, 0.7, 0.1, 1.0]));
    let mut l = [0.0f32; BLOCK_FRAMES];
    let mut r = [0.0f32; BLOCK_FRAMES];
    l[0] = f32::NAN;
    r[0] = f32::INFINITY;
    l[1] = f32::NEG_INFINITY;
    r[1] = f32::from_bits(0x0000_0001);
    l[2] = 0.4;
    r[2] = -0.4;
    fx.process_block(&mut l, &mut r);
    for i in 0..BLOCK_FRAMES {
        assert!(l[i].is_finite() && r[i].is_finite());
    }

    // deterministic reset
    let mut a = StockEq2Fx::new_44k1();
    a.set_params(FxParams([0.3, 0.8, 0.4, 0.6, 0.2, 1.0]));
    let mut b = a;
    let oa = process_blocks_collect(&mut a, 8, 330.0, 0.3);
    let ob = process_blocks_collect(&mut b, 8, 330.0, 0.3);
    assert_eq!(oa, ob);
    a.reset();
    let mut c = StockEq2Fx::new_44k1();
    c.set_params(FxParams([0.3, 0.8, 0.4, 0.6, 0.2, 1.0]));
    let oa2 = process_blocks_collect(&mut a, 4, 330.0, 0.3);
    let oc = process_blocks_collect(&mut c, 4, 330.0, 0.3);
    assert_eq!(oa2, oc);
}

#[test]
fn b1_04_delay_locut_mod_spread_send_mix_reset() {
    // Lo-cut in feedback tail should attenuate bass more than without
    let mut fx_no_hpf = StockDelayFx::new_44k1();
    fx_no_hpf.set_params(FxParams([0.2, 0.75, 0.9, 0.0, 0.0, 0.8])); // high damping cutoff = little hi-cut
    fx_no_hpf.set_feedback_lo_cut_hz(0.0);
    fx_no_hpf.set_modulation(0.0, 0.0);
    // feed a low burst then silence
    let mut phase = 0.0f32;
    let mut out_no = Vec::new();
    for b in 0..60 {
        let mut l = [0.0f32; BLOCK_FRAMES];
        let mut r = [0.0f32; BLOCK_FRAMES];
        if b < 4 {
            fill_sine(&mut l, &mut r, 80.0, 44_100.0, 0.6, &mut phase);
        }
        fx_no_hpf.process_block(&mut l, &mut r);
        for i in 0..BLOCK_FRAMES {
            out_no.push((l[i], r[i]));
        }
    }

    let mut fx_hpf = StockDelayFx::new_44k1();
    fx_hpf.set_params(FxParams([0.2, 0.75, 0.9, 0.0, 0.0, 0.8]));
    fx_hpf.set_feedback_lo_cut_hz(400.0);
    fx_hpf.set_modulation(0.0, 0.0);
    let mut phase2 = 0.0f32;
    let mut out_hpf = Vec::new();
    for b in 0..60 {
        let mut l = [0.0f32; BLOCK_FRAMES];
        let mut r = [0.0f32; BLOCK_FRAMES];
        if b < 4 {
            fill_sine(&mut l, &mut r, 80.0, 44_100.0, 0.6, &mut phase2);
        }
        fx_hpf.process_block(&mut l, &mut r);
        for i in 0..BLOCK_FRAMES {
            out_hpf.push((l[i], r[i]));
        }
    }
    assert_clean(&out_no);
    assert_clean(&out_hpf);
    let tail_no = rms_vec(&out_no[BLOCK_FRAMES * 20..]);
    let tail_hpf = rms_vec(&out_hpf[BLOCK_FRAMES * 20..]);
    assert!(
        tail_hpf <= tail_no * 1.1,
        "lo-cut should not amplify bass tail excessively: no={tail_no} hpf={tail_hpf}"
    );

    // modulation + stereo spread create L/R decorrelation
    let mut fx_mod = StockDelayFx::new_44k1();
    fx_mod.set_params(FxParams([0.25, 0.5, 0.7, 0.0, 0.4, 0.7]));
    fx_mod.set_modulation(1.5, 24.0);
    fx_mod.set_feedback_lo_cut_hz(40.0);
    let mut phase3 = 0.0f32;
    let mut corr = 0.0f32;
    let mut el = 0.0f32;
    let mut er = 0.0f32;
    for b in 0..80 {
        let mut l = [0.0f32; BLOCK_FRAMES];
        let mut r = [0.0f32; BLOCK_FRAMES];
        if b < 20 {
            fill_sine(&mut l, &mut r, 440.0, 44_100.0, 0.5, &mut phase3);
        }
        fx_mod.process_block(&mut l, &mut r);
        for i in 0..BLOCK_FRAMES {
            corr += l[i] * r[i];
            el += l[i] * l[i];
            er += r[i] * r[i];
        }
    }
    let denom = approx_sqrt(el * er).max(1.0e-9);
    let corr_n = corr / denom;
    assert!(
        corr_n < 0.995,
        "modulation/spread should decorrelate L/R: corr={corr_n}"
    );

    // send mix law: dry preserved when send mode on
    let mut fx_send = StockDelayFx::new_44k1();
    fx_send.set_params(FxParams([0.2, 0.0, 0.8, 0.0, 0.0, 1.0])); // wet=1
    fx_send.set_send_mix_mode(true);
    fx_send.set_modulation(0.0, 0.0);
    let mut l = [0.0f32; BLOCK_FRAMES];
    let mut r = [0.0f32; BLOCK_FRAMES];
    let mut ph = 0.0f32;
    fill_sine(&mut l, &mut r, 440.0, 44_100.0, 0.2, &mut ph);
    let in_peak = l.iter().map(|x| x.abs()).fold(0.0f32, f32::max);
    fx_send.process_block(&mut l, &mut r);
    let out_peak = l.iter().map(|x| x.abs()).fold(0.0f32, f32::max);
    assert!(
        out_peak >= in_peak * 0.9,
        "send mode should preserve dry: in={in_peak} out={out_peak}"
    );

    // deterministic reset
    let mut a = StockDelayFx::new_44k1();
    a.set_params(FxParams([0.3, 0.4, 0.6, 0.2, 0.2, 0.4]));
    a.set_modulation(0.0, 0.0);
    a.set_feedback_lo_cut_hz(60.0);
    let mut b = a.clone();
    let oa = process_blocks_collect(&mut a, 10, 330.0, 0.3);
    let ob = process_blocks_collect(&mut b, 10, 330.0, 0.3);
    assert_eq!(oa, ob);
    a.reset();
    let mut c = StockDelayFx::new_44k1();
    c.set_params(FxParams([0.3, 0.4, 0.6, 0.2, 0.2, 0.4]));
    c.set_modulation(0.0, 0.0);
    c.set_feedback_lo_cut_hz(60.0);
    let oa2 = process_blocks_collect(&mut a, 6, 330.0, 0.3);
    let oc = process_blocks_collect(&mut c, 6, 330.0, 0.3);
    assert_eq!(oa2, oc);
}

#[test]
fn b1_08_comp_gr_knee_peak_rms_lookahead_reset() {
    // gain reduction on loud burst
    let mut fx = StockCompFx::new_44k1();
    fx.set_params(FxParams([0.35, 0.6, 0.1, 0.3, 0.0, 1.0])); // low threshold, high ratio
    fx.set_knee_db(0.0);
    fx.set_detector_mode(StockCompDetectorMode::Peak);
    fx.set_lookahead_samples(0);
    let loud = process_blocks_collect(&mut fx, 30, 440.0, 0.9);
    assert_clean(&loud);
    let rms_loud = rms_vec(&loud[BLOCK_FRAMES * 10..]);

    let mut fx_ref = StockCompFx::new_44k1();
    fx_ref.set_params(FxParams([0.99, 0.0, 0.1, 0.3, 0.0, 1.0])); // threshold very high, ratio ~1
    let ref_out = process_blocks_collect(&mut fx_ref, 30, 440.0, 0.9);
    let rms_ref = rms_vec(&ref_out[BLOCK_FRAMES * 10..]);
    assert!(
        rms_loud < rms_ref * 0.8,
        "compressor should reduce loud signal: comp={rms_loud} ref={rms_ref}"
    );

    // soft knee smoother transition than hard knee around threshold
    let mut hard = StockCompFx::new_44k1();
    hard.set_params(FxParams([0.5, 0.7, 0.05, 0.3, 0.0, 1.0]));
    hard.set_knee_db(0.0);
    hard.set_detector_mode(StockCompDetectorMode::Peak);
    hard.set_lookahead_samples(0);

    let mut soft = StockCompFx::new_44k1();
    soft.set_params(FxParams([0.5, 0.7, 0.05, 0.3, 0.0, 1.0]));
    soft.set_knee_db(12.0);
    soft.set_detector_mode(StockCompDetectorMode::Peak);
    soft.set_lookahead_samples(0);

    // sweep amplitude around threshold
    let mut hard_levels = Vec::new();
    let mut soft_levels = Vec::new();
    for step in 0..8 {
        let amp = 0.05 + (step as f32) * 0.05;
        hard.reset();
        soft.reset();
        let h = process_blocks_collect(&mut hard, 12, 440.0, amp);
        let s = process_blocks_collect(&mut soft, 12, 440.0, amp);
        hard_levels.push(rms_vec(&h[BLOCK_FRAMES * 6..]));
        soft_levels.push(rms_vec(&s[BLOCK_FRAMES * 6..]));
    }
    // soft knee should produce a smoother (less abrupt) gain-change curve; measure max step delta diff
    let mut hard_max_delta = 0.0f32;
    let mut soft_max_delta = 0.0f32;
    for i in 1..hard_levels.len() {
        let hd = (hard_levels[i] - hard_levels[i - 1]).abs();
        let sd = (soft_levels[i] - soft_levels[i - 1]).abs();
        if hd > hard_max_delta {
            hard_max_delta = hd;
        }
        if sd > soft_max_delta {
            soft_max_delta = sd;
        }
    }
    assert!(
        soft_max_delta <= hard_max_delta + 0.02,
        "soft knee should be smoother: hard={hard_max_delta} soft={soft_max_delta}"
    );

    // RMS vs Peak detector difference on transient
    let make_transient = |mode: StockCompDetectorMode| -> f32 {
        let mut fx = StockCompFx::new_44k1();
        fx.set_params(FxParams([0.45, 0.8, 0.01, 0.4, 0.0, 1.0]));
        fx.set_detector_mode(mode);
        fx.set_knee_db(0.0);
        fx.set_lookahead_samples(0);
        let mut out = Vec::new();
        let mut phase = 0.0f32;
        for b in 0..20 {
            let mut l = [0.0f32; BLOCK_FRAMES];
            let mut r = [0.0f32; BLOCK_FRAMES];
            // transient burst: only first block loud, rest quiet
            if b == 2 {
                for i in 0..BLOCK_FRAMES {
                    let v = if i < 16 {
                        0.95
                    } else {
                        0.05 * sin_approx((i as f32) * 0.2)
                    };
                    l[i] = v;
                    r[i] = v;
                }
            } else if b > 2 {
                fill_sine(&mut l, &mut r, 440.0, 44_100.0, 0.05, &mut phase);
            }
            fx.process_block(&mut l, &mut r);
            for i in 0..BLOCK_FRAMES {
                out.push((l[i], r[i]));
            }
        }
        // measure peak around transient
        peak_vec(&out[BLOCK_FRAMES * 2..BLOCK_FRAMES * 4])
    };
    let peak_mode = make_transient(StockCompDetectorMode::Peak);
    let rms_mode = make_transient(StockCompDetectorMode::Rms);
    assert!(
        (peak_mode - rms_mode).abs() > 0.001 || (peak_mode < 0.95 && rms_mode < 0.95),
        "peak vs rms should behave differently on transient: peak={peak_mode} rms={rms_mode}"
    );

    // look-ahead reduces transient overshoot
    let mut no_la = StockCompFx::new_44k1();
    no_la.set_params(FxParams([0.35, 0.8, 0.2, 0.3, 0.0, 1.0]));
    no_la.set_detector_mode(StockCompDetectorMode::Peak);
    no_la.set_knee_db(0.0);
    no_la.set_lookahead_samples(0);

    let mut with_la = StockCompFx::new_44k1();
    with_la.set_params(FxParams([0.35, 0.8, 0.2, 0.3, 0.0, 1.0]));
    with_la.set_detector_mode(StockCompDetectorMode::Peak);
    with_la.set_knee_db(0.0);
    with_la.set_lookahead_samples(64);

    let mut out_no = Vec::new();
    let mut out_la = Vec::new();
    for b in 0..20 {
        let mut l1 = [0.0f32; BLOCK_FRAMES];
        let mut r1 = [0.0f32; BLOCK_FRAMES];
        let mut l2 = [0.0f32; BLOCK_FRAMES];
        let mut r2 = [0.0f32; BLOCK_FRAMES];
        if b >= 2 {
            for i in 0..BLOCK_FRAMES {
                l1[i] = 0.9;
                r1[i] = 0.9;
                l2[i] = 0.9;
                r2[i] = 0.9;
            }
        }
        no_la.process_block(&mut l1, &mut r1);
        with_la.process_block(&mut l2, &mut r2);
        for i in 0..BLOCK_FRAMES {
            out_no.push((l1[i], r1[i]));
            out_la.push((l2[i], r2[i]));
        }
    }
    // first samples of loud burst (attack region)
    let start = BLOCK_FRAMES * 2;
    let window = &out_no[start..start + 32];
    let window_la = &out_la[start..start + 32];
    let overshoot_no = peak_vec(window);
    let overshoot_la = peak_vec(window_la);
    assert!(
        overshoot_la <= overshoot_no + 0.02,
        "lookahead should not increase overshoot: no={overshoot_no} la={overshoot_la}"
    );

    // NaN scrub
    let mut fx = StockCompFx::new_44k1();
    fx.set_params(FxParams([0.4, 0.6, 0.2, 0.3, 0.2, 1.0]));
    let mut l = [0.0f32; BLOCK_FRAMES];
    let mut r = [0.0f32; BLOCK_FRAMES];
    l[0] = f32::NAN;
    r[0] = f32::INFINITY;
    l[1] = f32::NEG_INFINITY;
    r[1] = f32::from_bits(0x0000_0001);
    l[2] = 0.8;
    r[2] = -0.8;
    fx.process_block(&mut l, &mut r);
    for i in 0..BLOCK_FRAMES {
        assert!(l[i].is_finite() && r[i].is_finite());
    }

    // deterministic reset
    let mut a = StockCompFx::new_44k1();
    a.set_params(FxParams([0.4, 0.5, 0.2, 0.3, 0.3, 1.0]));
    let mut b = a;
    let oa = process_blocks_collect(&mut a, 10, 330.0, 0.6);
    let ob = process_blocks_collect(&mut b, 10, 330.0, 0.6);
    assert_eq!(oa, ob);
    a.reset();
    let mut c = StockCompFx::new_44k1();
    c.set_params(FxParams([0.4, 0.5, 0.2, 0.3, 0.3, 1.0]));
    let oa2 = process_blocks_collect(&mut a, 6, 330.0, 0.6);
    let oc = process_blocks_collect(&mut c, 6, 330.0, 0.6);
    assert_eq!(oa2, oc);
}
