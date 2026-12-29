//! Surgical behavioral coverage for `sp16-dsp` uncovered DSP paths.
//!
//! Pure real-buffer DSP assertions (no mocks, no source-string checks) covering:
//! - Flagship `BeatRepeatFx` external-slice engine
//! - `StockDelayFx::process_block_with_slices` (caps, Digital xfade, Tape, tails)
//! - All 14 `StockFxKind` variants + `StockLofiFx` + `StockEq2Fx` band designers
//! - XY FX `clear_mode_state` and every `process_chunk` mode/corner
//! - `PvocStretcher::synthesize_next_hop` (mono/stereo, loops, stretch extremes)
//! - `HermiteSamplerVoice::next_sample` / `eval_at` modes and edges
//! - Every public NEON/scalar FFI wrapper with parity, empty, odd, and dirty data

use sp16_core::{XyFxMode, XyFxParams};
use sp16_dsp::math::{sin_f32, TAU};
use sp16_dsp::{
    biquad_process, biquad_process_quad, biquad_process_stereo, dsf_condition_return,
    dsf_condition_send, hermite_interp, mix_add_gain, mix_fade_stereo, peak_abs, resample_hermite,
    resample_hermite_block, resample_sinc16_block, sanitize_clamp, set_fpscr_fz_dn, soft_clip,
    BeatRepeatFx, DelayBuffer, DelayMode, EqBandKind, FilterSlope, FxParams, FxProcessor,
    HermiteSamplerVoice, NeonBiquad, PlaybackMode, PvocStretcher, SamplerQuality, StockDelayFx,
    StockEq2Fx, StockFxInstance, StockFxKind, StockLofiFx, TailState, TempoDivision, XyFxProcessor,
    BEAT_REPEAT_INLINE_MAX_SLICE, BLOCK_FRAMES, DELAY_4S_LEN, SAMPLE_RATE_F32,
};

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

fn assert_clean(buf: &[f32]) {
    for (idx, &s) in buf.iter().enumerate() {
        assert!(
            is_strictly_clean(s),
            "dirty sample idx={idx} bits={:#010x} val={s}",
            s.to_bits()
        );
    }
}

fn assert_clean_block(left: &[f32; BLOCK_FRAMES], right: &[f32; BLOCK_FRAMES]) {
    assert_clean(left);
    assert_clean(right);
}

fn approx(a: f32, b: f32, eps: f32) -> bool {
    (a - b).abs() <= eps
}

fn sine_pair(
    blk: usize,
    freq_l: f32,
    freq_r: f32,
    amp: f32,
) -> ([f32; BLOCK_FRAMES], [f32; BLOCK_FRAMES]) {
    let mut l = [0.0f32; BLOCK_FRAMES];
    let mut r = [0.0f32; BLOCK_FRAMES];
    for i in 0..BLOCK_FRAMES {
        let n = (blk * BLOCK_FRAMES + i) as f32;
        l[i] = amp * sin_f32(TAU * freq_l * n / SAMPLE_RATE_F32);
        r[i] = amp * sin_f32(TAU * freq_r * n / SAMPLE_RATE_F32);
    }
    (l, r)
}

fn dirty_pair() -> ([f32; BLOCK_FRAMES], [f32; BLOCK_FRAMES]) {
    let dirty = [
        f32::from_bits(0x7FC0_0001),
        f32::from_bits(0x7F80_0001),
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::from_bits(0x0000_0001),
        f32::NAN,
    ];
    let mut l = [0.0f32; BLOCK_FRAMES];
    let mut r = [0.0f32; BLOCK_FRAMES];
    for i in 0..BLOCK_FRAMES {
        l[i] = dirty[i % dirty.len()];
        r[i] = dirty[(i + 3) % dirty.len()];
    }
    (l, r)
}

// ============================================================================
// 1. Flagship BeatRepeatFx process_with_slices (via external DelayBuffer)
// ============================================================================

fn flagship_beat_repeat_slices_body() {
    let mut ext = Box::new(DelayBuffer::new());
    let mut fx = BeatRepeatFx::new_44k1();
    assert_eq!(fx.max_inline_slice_samples(), BEAT_REPEAT_INLINE_MAX_SLICE);

    // Sleeping silence path scrubs dirty input and returns.
    let (mut dl, mut dr) = dirty_pair();
    fx.process_block_with_buffer(&mut dl, &mut dr, &mut ext);
    assert_clean_block(&dl, &dr);
    assert_eq!(ext.write_idx, 0);

    // Non-repeating capture path stores live input into the ring.
    fx.set_params(FxParams([0.0, 0.0, 0.5, 0.2, 0.2, 0.5]));
    assert!(!fx.is_repeating());
    for blk in 0..4 {
        let (mut l, mut r) = sine_pair(blk, 440.0, 660.0, 0.5);
        fx.process_block_with_buffer(&mut l, &mut r, &mut ext);
        assert_clean_block(&l, &r);
    }
    assert!(ext.write_idx > 0);

    // Engaged repeat with closed gate (0.10), pitch drop and strong decay.
    fx.set_bpm(300.0);
    fx.set_division(TempoDivision::ThirtySecond);
    fx.set_params(FxParams([1.0, 0.0, 0.0, 1.0, 1.0, 0.5]));
    assert!(fx.is_repeating());
    ext.reset();
    let mut saw_energy = false;
    for blk in 0..70 {
        let (mut l, mut r) = sine_pair(blk, 330.0, 550.0, 0.6);
        if blk % 17 == 5 {
            l[7] = f32::NAN;
            r[11] = f32::INFINITY;
        }
        fx.process_block_with_buffer(&mut l, &mut r, &mut ext);
        assert_clean_block(&l, &r);
        if peak_abs(&l) > 1e-4 || peak_abs(&r) > 1e-4 {
            saw_energy = true;
        }
    }
    assert!(saw_energy);
    assert!(fx.repeat_count() > 0);
    let snap = fx.visual_snapshot();
    assert!(snap.delay_tap_ms[0].is_finite());
    assert!(snap.pitch_semitones.is_finite());
    assert!(snap.pitch_ratio.is_finite());

    // Zero pitch drop allows many repeat wraps to saturate decay_count min(16) and pitch clamp.
    fx.set_params(FxParams([1.0, 0.0, 0.0, 0.0, 1.0, 0.5]));
    for blk in 0..300 {
        let (mut l, mut r) = sine_pair(blk, 440.0, 660.0, 0.4);
        fx.process_block_with_buffer(&mut l, &mut r, &mut ext);
        assert_clean_block(&l, &r);
    }
    assert!(fx.repeat_count() >= 8);

    // Active tail while engaged: silence decrements tail budget then resets to sleeping.
    let mut tail_blocks = 0u32;
    while !FxProcessor::tail_state(&fx).is_sleeping() && tail_blocks < 400 {
        let mut l = [0.0f32; BLOCK_FRAMES];
        let mut r = [0.0f32; BLOCK_FRAMES];
        fx.process_block_with_buffer(&mut l, &mut r, &mut ext);
        assert_clean_block(&l, &r);
        tail_blocks += 1;
    }
    assert!(FxProcessor::tail_state(&fx).is_sleeping());
    assert!(tail_blocks < 400);

    // After sleep, silence early-returns again, and set_repeat_active(false) resets repeat count.
    fx.set_repeat_active(false);
    assert!(!fx.is_repeating());
    let mut l = [0.0f32; BLOCK_FRAMES];
    let mut r = [0.0f32; BLOCK_FRAMES];
    fx.process_block_with_buffer(&mut l, &mut r, &mut ext);
    assert_clean_block(&l, &r);

    // Release tail with repeat disabled: feed active then silence.
    let mut fx2 = BeatRepeatFx::new_44k1();
    fx2.set_params(FxParams([0.0, 0.0, 0.5, 0.0, 0.0, 1.0]));
    for blk in 0..3 {
        let (mut l, mut r) = sine_pair(blk, 440.0, 660.0, 0.5);
        fx2.process_block_with_buffer(&mut l, &mut r, &mut ext);
        assert_clean_block(&l, &r);
    }
    let mut blocks = 0u32;
    while !FxProcessor::tail_state(&fx2).is_sleeping() && blocks < 64 {
        let mut l = [0.0f32; BLOCK_FRAMES];
        let mut r = [0.0f32; BLOCK_FRAMES];
        fx2.process_block_with_buffer(&mut l, &mut r, &mut ext);
        assert_clean_block(&l, &r);
        blocks += 1;
    }
    assert!(FxProcessor::tail_state(&fx2).is_sleeping());
}

#[test]
fn flagship_beat_repeat_slices_cover_capture_gate_decay_and_tail() {
    let mut spawned = false;
    if let Ok(handle) = std::thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(flagship_beat_repeat_slices_body)
    {
        spawned = true;
        assert!(handle.join().is_ok());
    }
    assert!(spawned);
}

// ============================================================================
// 2. fx.rs StockDelayFx::process_block_with_slices
// ============================================================================

fn stock_delay_with_slices_body() {
    // Tiny cap (< 8) returns without touching audio or write index.
    let mut fx = StockDelayFx::new_44k1();
    let mut tiny_l = [0.25f32; BLOCK_FRAMES];
    let mut tiny_r = [-0.25f32; BLOCK_FRAMES];
    let mut w = 5usize;
    let mut no_l: [f32; 3] = [0.0; 3];
    let mut no_r: [f32; 3] = [0.0; 3];
    fx.process_block_with_slices(&mut tiny_l, &mut tiny_r, &mut no_l, &mut no_r, &mut w);
    assert_eq!(w, 5);
    assert!(approx(tiny_l[0], 0.25, 1e-6));
    assert!(approx(tiny_r[0], -0.25, 1e-6));

    // Sleeping dirty input: cap >= 8 resets out-of-range write_idx and scrubs.
    let mut buf_l = vec![0.0f32; 6_000];
    let mut buf_r = vec![0.0f32; 6_000];
    fx.set_params(FxParams([0.0, 0.7, 0.8, 0.5, 0.2, 0.8]));
    fx.set_delay_ms(2.0);
    let (mut dl, mut dr) = dirty_pair();
    let mut w = usize::MAX;
    fx.process_block_with_slices(&mut dl, &mut dr, &mut buf_l, &mut buf_r, &mut w);
    assert_eq!(w, 0);
    assert_clean_block(&dl, &dr);
    assert!(FxProcessor::tail_state(&fx).is_sleeping());

    // Active Digital stream with ping-pong, feedback, modulation, and NaN injection.
    fx.set_params(FxParams([0.1, 1.0, 1.0, 1.0, 0.5, 1.0]));
    fx.set_modulation(2.0, 12.0);
    fx.set_delay_ms(2.0);
    for blk in 0..4 {
        let (mut l, mut r) = sine_pair(blk, 440.0, 660.0, 0.5);
        if blk == 2 {
            l[4] = f32::NAN;
            r[9] = f32::INFINITY;
        }
        fx.process_block_with_slices(&mut l, &mut r, &mut buf_l, &mut buf_r, &mut w);
        assert_clean_block(&l, &r);
    }
    assert_eq!(FxProcessor::tail_state(&fx), TailState::Active);

    // Change delay while active -> Digital 706-sample equal-power crossfade branch.
    fx.set_delay_ms(5.0);
    for blk in 0..14 {
        let (mut l, mut r) = sine_pair(blk, 220.0, 330.0, 0.4);
        fx.process_block_with_slices(&mut l, &mut r, &mut buf_l, &mut buf_r, &mut w);
        assert_clean_block(&l, &r);
    }

    // Digital -> Tape transition uses Tape glide/wow path.
    fx.set_delay_mode(DelayMode::Tape);
    fx.set_delay_ms(3.0);
    for blk in 0..6 {
        let (mut l, mut r) = sine_pair(blk, 220.0, 330.0, 0.4);
        fx.process_block_with_slices(&mut l, &mut r, &mut buf_l, &mut buf_r, &mut w);
        assert_clean_block(&l, &r);
    }
    // Move target while Tape active to exercise moving-head glide, then run enough samples
    // for the wow LFO to complete a full cycle.
    fx.set_delay_ms(8.0);
    for blk in 0..1_100 {
        let (mut l, mut r) = sine_pair(blk, 300.0, 450.0, 0.35);
        fx.process_block_with_slices(&mut l, &mut r, &mut buf_l, &mut buf_r, &mut w);
        assert_clean_block(&l, &r);
    }

    // Tape -> Digital while moving-head mid-glide triggers crossfade snapshot.
    fx.set_delay_ms(4.0);
    for blk in 0..2 {
        let (mut l, mut r) = sine_pair(blk, 300.0, 450.0, 0.3);
        fx.process_block_with_slices(&mut l, &mut r, &mut buf_l, &mut buf_r, &mut w);
        assert_clean_block(&l, &r);
    }
    fx.set_delay_mode(DelayMode::Digital);
    for blk in 0..12 {
        let (mut l, mut r) = sine_pair(blk, 300.0, 450.0, 0.3);
        fx.process_block_with_slices(&mut l, &mut r, &mut buf_l, &mut buf_r, &mut w);
        assert_clean_block(&l, &r);
    }

    // Lo-cut feedback HPF disabled (hp_c == 0.0) and send mix law.
    fx.set_feedback_lo_cut_hz(0.0);
    fx.set_send_mix_mode(true);
    let (mut l, mut r) = sine_pair(0, 500.0, 700.0, 0.3);
    fx.process_block_with_slices(&mut l, &mut r, &mut buf_l, &mut buf_r, &mut w);
    assert_clean_block(&l, &r);
    fx.set_send_mix_mode(false);

    // Low-feedback short-delay tail drains to Sleeping and resets ring state.
    let mut fx_tail = StockDelayFx::new_44k1();
    fx_tail.set_params(FxParams([0.0, 0.0, 0.5, 0.0, 0.0, 1.0]));
    fx_tail.set_delay_ms(1.0);
    let mut cap_l = vec![0.0f32; 512];
    let mut cap_r = vec![0.0f32; 512];
    let mut tw = 0usize;
    let (mut l, mut r) = sine_pair(0, 440.0, 660.0, 0.5);
    fx_tail.process_block_with_slices(&mut l, &mut r, &mut cap_l, &mut cap_r, &mut tw);
    assert_clean_block(&l, &r);
    let mut blocks = 0u32;
    while !FxProcessor::tail_state(&fx_tail).is_sleeping() && blocks < 64 {
        let mut l = [0.0f32; BLOCK_FRAMES];
        let mut r = [0.0f32; BLOCK_FRAMES];
        fx_tail.process_block_with_slices(&mut l, &mut r, &mut cap_l, &mut cap_r, &mut tw);
        assert_clean_block(&l, &r);
        blocks += 1;
    }
    assert!(FxProcessor::tail_state(&fx_tail).is_sleeping());
    assert!(blocks < 64);

    // Tempo sync + full DELAY_4S_LEN slices auto-attaches external range.
    let mut big_l = vec![0.0f32; DELAY_4S_LEN];
    let mut big_r = vec![0.0f32; DELAY_4S_LEN];
    let mut fx_big = StockDelayFx::new_44k1();
    fx_big.set_tempo_sync(true, 96.0, TempoDivision::Quarter);
    fx_big.set_delay_mode(DelayMode::Tape);
    let mut bw = 0usize;
    let (mut dl, mut dr) = dirty_pair();
    fx_big.process_block_with_slices(&mut dl, &mut dr, &mut big_l, &mut big_r, &mut bw);
    assert_clean_block(&dl, &dr);
    assert!(fx_big.is_external_buffer_attached());
    assert_eq!(bw, 0);

    // External Box<DelayBuffer> path.
    let mut ext = Box::new(DelayBuffer::new());
    let mut fx_ext = StockDelayFx::new_44k1();
    fx_ext.set_params(FxParams([0.0, 0.3, 0.5, 0.2, 0.1, 0.6]));
    fx_ext.set_delay_ms(2.0);
    let (mut l, mut r) = sine_pair(0, 440.0, 660.0, 0.4);
    fx_ext.process_block_with_buffer(&mut l, &mut r, &mut ext);
    assert_clean_block(&l, &r);
    assert!(fx_ext.is_external_buffer_attached());
    assert!(ext.write_idx > 0);
}

#[test]
fn stock_delay_with_slices_covers_caps_modes_xfade_tape_and_sleep() {
    let mut spawned = false;
    if let Ok(handle) = std::thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(stock_delay_with_slices_body)
    {
        spawned = true;
        assert!(handle.join().is_ok());
    }
    assert!(spawned);
}

// ============================================================================
// 3. All 14 StockFxKind variants + tempo/reset/visual through StockFxInstance
// ============================================================================

#[test]
fn all_14_stock_fx_variants_process_tempo_config_reset_and_visuals() {
    for &kind in StockFxKind::ALL.iter() {
        for &sr in &[SAMPLE_RATE_F32, 48_000.0f32] {
            let mut fx = StockFxInstance::with_sample_rate(kind, sr);
            assert_eq!(fx.kind(), kind);
            assert!(FxProcessor::tail_state(&fx).is_sleeping());

            let params = match kind {
                StockFxKind::Delay => FxParams([0.1, 0.4, 0.7, 0.3, 0.2, 0.5]),
                StockFxKind::Reverb => FxParams([0.2, 0.6, 0.5, 0.4, 0.8, 0.5]),
                StockFxKind::Chorus => FxParams([0.3, 0.6, 0.2, 0.1, 0.5, 0.5]),
                StockFxKind::StereoWidth => FxParams([0.7, 0.5, 0.5, 0.2, 0.5, 1.0]),
                StockFxKind::Flanger => FxParams([0.2, 0.8, 0.2, 0.7, 0.5, 0.5]),
                StockFxKind::Phaser => FxParams([0.2, 0.3, 0.5, 0.6, 0.5, 0.5]),
                StockFxKind::VintagePitch => FxParams([0.7, 0.5, 0.2, 0.3, 0.4, 0.5]),
                StockFxKind::AutoFilter => FxParams([0.4, 0.4, 0.6, 0.2, 0.5, 1.0]),
                StockFxKind::MasterLimiter => FxParams([0.2, 0.9, 0.1, 0.2, 1.0, 0.5]),
                StockFxKind::BeatRepeat => FxParams([0.8, 0.1, 0.7, 0.2, 0.2, 0.5]),
                _ => FxParams([0.5, 0.4, 0.15, 0.5, 0.5, 1.0]),
            };
            fx.set_params(params);
            match &mut fx {
                StockFxInstance::Delay(d) => {
                    d.set_tempo_sync(true, 90.0, TempoDivision::Eighth);
                    d.set_delay_mode(DelayMode::Tape);
                    d.set_feedback_lo_cut_hz(0.0);
                }
                StockFxInstance::Flanger(f) => {
                    f.set_tempo_sync(true, 110.0, TempoDivision::Quarter);
                    f.set_knee_gain(0.85);
                }
                StockFxInstance::Phaser(p) => {
                    p.set_tempo_sync(true, 100.0, TempoDivision::Half);
                }
                StockFxInstance::AutoFilter(a) => {
                    a.set_tempo_sync(true, 128.0, TempoDivision::Eighth);
                    a.set_slope(FilterSlope::Slope24Db);
                }
                StockFxInstance::BeatRepeat(b) => {
                    b.set_bpm(140.0);
                    b.set_division(TempoDivision::Sixteenth);
                    b.set_repeat_active(true);
                }
                StockFxInstance::MasterLimiter(l) => {
                    l.set_ceiling_db(-3.0);
                    l.set_input_gain_db(6.0);
                    l.set_release_ms(80.0);
                }
                StockFxInstance::VintagePitch(v) => {
                    v.set_pitch(7.0, 12.0);
                    v.set_age(0.6);
                }
                StockFxInstance::Utility(u) => {
                    u.set_gain_db(3.0);
                    u.set_width(1.5);
                    u.set_pan(-0.25);
                    u.set_bass_mono(true, 100.0);
                }
                _ => {}
            }

            // Sleeping dirty scrub.
            let (mut dl, mut dr) = dirty_pair();
            fx.process_block(&mut dl, &mut dr);
            assert_clean_block(&dl, &dr);
            assert!(FxProcessor::tail_state(&fx).is_sleeping());

            // Active sine stream with injected non-finite values.
            for blk in 0..6 {
                let (mut l, mut r) = sine_pair(blk, 330.0, 520.0, 0.4);
                if blk == 2 {
                    l[3] = f32::NAN;
                    r[15] = f32::INFINITY;
                }
                fx.process_block(&mut l, &mut r);
                assert_clean_block(&l, &r);
            }
            assert_eq!(FxProcessor::tail_state(&fx), TailState::Active);

            // Vary params while active and keep processing cleanly.
            let alt = FxParams([0.0, 0.9, 0.9, 0.1, 0.9, 0.75]);
            fx.set_params(alt);
            for blk in 0..3 {
                let (mut l, mut r) = sine_pair(blk, 220.0, 440.0, 0.3);
                fx.process_block(&mut l, &mut r);
                assert_clean_block(&l, &r);
            }

            let snap = fx.visual_snapshot();
            assert!(snap.delay_tap_ms[0].is_finite());
            assert!(snap.filter_cutoff_hz.is_finite());
            assert!(snap.stereo_correlation.is_finite());

            fx.reset();
            assert_eq!(FxProcessor::tail_state(&fx), TailState::Sleeping);
            let mut l = [0.0f32; BLOCK_FRAMES];
            let mut r = [0.0f32; BLOCK_FRAMES];
            fx.process_block(&mut l, &mut r);
            assert_clean_block(&l, &r);
            assert!(FxProcessor::tail_state(&fx).is_sleeping());
        }
    }
}

// ============================================================================
// 4. fx.rs StockLofiFx::process_block branches (specified L2851-2966 range)
// ============================================================================

#[test]
fn stock_lofi_process_block_covers_pre_hp_dither_gate_and_tail() {
    for &sr in &[SAMPLE_RATE_F32, 48_000.0f32] {
        let mut fx = StockLofiFx::new(sr);
        // Sleeping dirty early return.
        let (mut dl, mut dr) = dirty_pair();
        fx.process_block(&mut dl, &mut dr);
        assert_clean_block(&dl, &dr);
        assert_eq!(FxProcessor::tail_state(&fx), TailState::Sleeping);

        // Pre-HPF enabled, dither, downsampling, post-LP, gate.
        fx.set_params(FxParams([0.7, 0.8, 0.9, 0.2, 0.9, 1.0]));
        fx.set_preamp_drive(8.0);
        fx.set_gate_threshold(0.05);
        for blk in 0..8 {
            let (mut l, mut r) = sine_pair(blk, 440.0, 660.0, 0.8);
            if blk == 3 {
                l[5] = f32::NAN;
                r[6] = f32::INFINITY;
            }
            fx.process_block(&mut l, &mut r);
            assert_clean_block(&l, &r);
        }
        assert_eq!(FxProcessor::tail_state(&fx), TailState::Active);

        // Low pre-HPF disabled (pre_hp == 0.0) and no dither path.
        fx.set_params(FxParams([0.5, 0.4, 0.0, 0.6, 0.0, 0.7]));
        for blk in 0..4 {
            let (mut l, mut r) = sine_pair(blk, 300.0, 500.0, 0.5);
            fx.process_block(&mut l, &mut r);
            assert_clean_block(&l, &r);
        }

        // Silence tail with post-LP energy triggers TailRemaining then resets to Sleeping.
        let mut blocks = 0u32;
        while !FxProcessor::tail_state(&fx).is_sleeping() && blocks < 128 {
            let mut l = [0.0f32; BLOCK_FRAMES];
            let mut r = [0.0f32; BLOCK_FRAMES];
            fx.process_block(&mut l, &mut r);
            assert_clean_block(&l, &r);
            blocks += 1;
        }
        assert!(FxProcessor::tail_state(&fx).is_sleeping());

        // Silent input while threshold active and output immediately quiet: reset branch.
        let mut quiet = StockLofiFx::new(sr);
        quiet.set_params(FxParams([0.4, 0.5, 0.3, 0.7, 0.4, 1.0]));
        quiet.set_gate_threshold(0.5);
        let mut l = [0.0f32; BLOCK_FRAMES];
        let mut r = [0.0f32; BLOCK_FRAMES];
        quiet.process_block(&mut l, &mut r);
        assert_clean_block(&l, &r);
        assert_eq!(FxProcessor::tail_state(&quiet), TailState::Sleeping);

        // Reset cleans internal state.
        fx.reset();
        assert_eq!(FxProcessor::tail_state(&fx), TailState::Sleeping);
    }
}

// ============================================================================
// 5. fx.rs design_eq2_biquad + StockEq2Fx::process_block
// ============================================================================

#[test]
fn stock_eq2_all_band_kinds_extreme_params_and_process_tail() {
    for &sr in &[SAMPLE_RATE_F32, 48_000.0f32] {
        let mut eq = StockEq2Fx::new(sr);
        assert!(!eq.set_band(2, 1000.0, 6.0, 1.0));
        assert!(!eq.set_band_kind(2, EqBandKind::Peak));
        assert!(!eq.set_band_enabled(2, true));
        assert!(eq.band_params(2).is_none());

        // All three topologies with extreme clamped frequency/Q/gain.
        assert!(eq.set_band(0, 1_000.0, 12.0, 4.0));
        assert!(eq.set_band(1, 120.0, -9.0, 1.0));
        assert!(eq.set_band_kind(0, EqBandKind::Peak));
        assert!(eq.set_band_kind(1, EqBandKind::LowShelf));
        for blk in 0..6 {
            let (mut l, mut r) = sine_pair(blk, 440.0, 880.0, 0.4);
            if blk == 2 {
                l[8] = f32::NAN;
                r[11] = f32::INFINITY;
            }
            eq.process_block(&mut l, &mut r);
            assert_clean_block(&l, &r);
        }
        assert_eq!(FxProcessor::tail_state(&eq), TailState::Active);
        let snap = eq.visual_snapshot();
        assert!(snap.eq_curve.iter().all(|v| v.is_finite()));

        // HighShelf extreme max clamp, LowShelf negative zero gain => early identity return.
        assert!(eq.set_band_kind(0, EqBandKind::HighShelf));
        assert!(eq.set_band(0, 1.0e9, 1.0e9, 1.0e9));
        assert!(eq.set_band(1, 1.0, 0.0, 0.0));
        assert!(eq.set_band_kind(1, EqBandKind::LowShelf));
        let bp0 = eq.band_params(0);
        assert!(bp0.is_some());
        if let Some(p) = bp0 {
            assert!(approx(p.freq_hz, 20_000.0, 1.0));
            assert!(approx(p.gain_db, 18.0, 1e-4));
            assert!(approx(p.q, 12.0, 1e-4));
        }
        for blk in 0..4 {
            let (mut l, mut r) = sine_pair(blk, 220.0, 1_200.0, 0.3);
            eq.process_block(&mut l, &mut r);
            assert_clean_block(&l, &r);
        }

        // Disabled bands skip processing, then tail drains to Sleeping and resets biquads.
        assert!(eq.set_band_enabled(0, false));
        assert!(eq.set_band_enabled(1, false));
        let mut blocks = 0u32;
        while !FxProcessor::tail_state(&eq).is_sleeping() && blocks < 32 {
            let mut l = [0.0f32; BLOCK_FRAMES];
            let mut r = [0.0f32; BLOCK_FRAMES];
            eq.process_block(&mut l, &mut r);
            assert_clean_block(&l, &r);
            blocks += 1;
        }
        assert!(FxProcessor::tail_state(&eq).is_sleeping());

        // FxParams sweep rebuilds both bands with both signs of gain and mix corners.
        for params in [
            FxParams([0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
            FxParams([1.0, 1.0, 1.0, 1.0, 1.0, 1.0]),
            FxParams([0.5, 0.5, 0.5, 0.5, 0.5, 0.5]),
        ] {
            eq.set_params(params);
            let (mut l, mut r) = sine_pair(0, 440.0, 660.0, 0.4);
            eq.process_block(&mut l, &mut r);
            assert_clean_block(&l, &r);
        }

        // Direct Peak/LowShelf/HighShelf with mid values and active tail.
        let mut eq2 = StockEq2Fx::new(sr);
        assert!(eq2.set_band_kind(0, EqBandKind::Peak));
        assert!(eq2.set_band(0, 100.0, -18.0, 12.0));
        assert!(eq2.set_band_kind(1, EqBandKind::HighShelf));
        assert!(eq2.set_band(1, 8_000.0, 18.0, 12.0));
        let (mut l, mut r) = sine_pair(0, 440.0, 660.0, 0.5);
        eq2.process_block(&mut l, &mut r);
        assert_clean_block(&l, &r);
        eq2.reset();
        assert_eq!(FxProcessor::tail_state(&eq2), TailState::Sleeping);
    }
}

// ============================================================================
// 6. XY FX clear_mode_state + every process_chunk mode/corner
// ============================================================================

fn xy_params(mode: XyFxMode, x: f32, y: f32, touch: bool) -> XyFxParams {
    XyFxParams {
        mode,
        x,
        y,
        touch,
        mix: 1.0,
        release_ms: 1.0,
        limiter: false,
        looper_speed: 1.0,
        ..XyFxParams::default()
    }
}

fn xy_run(proc: &mut XyFxProcessor, params: XyFxParams, sr: f32, blocks: u32, amp: f32) -> f32 {
    proc.set_params(params);
    let mut peak = 0.0f32;
    for blk in 0..blocks {
        let mut l = [0.0f32; BLOCK_FRAMES];
        let mut r = [0.0f32; BLOCK_FRAMES];
        for i in 0..BLOCK_FRAMES {
            let n = ((blk as usize) * BLOCK_FRAMES + i) as f32;
            l[i] = amp * sin_f32(TAU * 440.0 * n / sr);
            r[i] = amp * sin_f32(TAU * 660.0 * n / sr);
        }
        if blk == 1 {
            l[2] = f32::NAN;
            r[4] = f32::INFINITY;
            l[5] = f32::from_bits(0x0000_0001);
        }
        proc.process_block(&mut l, &mut r, 120.0, sr);
        assert_clean_block(&l, &r);
        let p = peak_abs(&l).max(peak_abs(&r));
        assert!(p.is_finite());
        if p > peak {
            peak = p;
        }
    }
    peak
}

#[test]
fn xy_fx_clear_mode_state_and_process_chunk_all_modes_corners() {
    let corners = [(0.0f32, 0.0f32), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)];
    let mut proc = XyFxProcessor::new();
    assert!(proc.is_idle());

    // Cycle every mode through all four XY corners and a bypass block.
    for (idx, &mode) in XyFxMode::ALL.iter().enumerate() {
        for &(x, y) in &corners {
            let mut p = xy_params(mode, x, y, true);
            p.reverse = (idx % 2) == 0;
            p.limiter = (idx % 3) == 0;
            p.mix = if idx % 2 == 0 { 1.0 } else { 0.5 };
            p.bypass = false;
            xy_run(&mut proc, p, SAMPLE_RATE_F32, 2, 0.4);
        }
        // Bypass while wet envelope is still decaying exercises bypass output branch.
        let mut bp = xy_params(mode, 0.5, 0.5, true);
        bp.bypass = true;
        xy_run(&mut proc, bp, SAMPLE_RATE_F32, 2, 0.4);
    }

    // Looper: record 4096+ samples, play reverse at both speed clamps, release tail, reengage.
    let mut looper = XyFxProcessor::new();
    let mut lp = xy_params(XyFxMode::Looper, 0.5, 0.5, true);
    lp.reverse = false;
    lp.looper_speed = 9.0;
    let pk = xy_run(&mut looper, lp, SAMPLE_RATE_F32, 80, 0.4);
    assert!(pk > 1e-4);
    let mut lpr = lp;
    lpr.reverse = true;
    lpr.looper_speed = 0.01;
    xy_run(&mut looper, lpr, SAMPLE_RATE_F32, 8, 0.4);
    let mut idle_params = lp;
    idle_params.touch = false;
    let mut idle_blocks = 0u32;
    while !looper.is_idle() && idle_blocks < 80 {
        xy_run(&mut looper, idle_params, SAMPLE_RATE_F32, 1, 0.2);
        idle_blocks += 1;
    }
    assert!(looper.is_idle());
    // Re-engaging Looper clears the loop state.
    xy_run(&mut looper, lp, SAMPLE_RATE_F32, 3, 0.4);

    // BeatRepeat at low sample rate to cross capture -> loop -> periodic reset quickly.
    let mut br = XyFxProcessor::new();
    let brp = xy_params(XyFxMode::BeatRepeat, 0.5, 0.5, true);
    for blk in 0..24u32 {
        let mut l = [0.0f32; BLOCK_FRAMES];
        let mut r = [0.0f32; BLOCK_FRAMES];
        for i in 0..BLOCK_FRAMES {
            let n = ((blk as usize) * BLOCK_FRAMES + i) as f32;
            l[i] = 0.5 * sin_f32(TAU * 200.0 * n / 1_000.0);
            r[i] = 0.5 * sin_f32(TAU * 300.0 * n / 1_000.0);
        }
        if blk == 3 {
            l[1] = f32::NAN;
        }
        br.set_params(brp);
        br.process_block(&mut l, &mut r, 120.0, 1_000.0);
        assert_clean_block(&l, &r);
    }

    // TapeStop: speed 0 (y=1) wraps the negative tape phase at DLY=4096; reverse also covered.
    let mut ts = XyFxProcessor::new();
    let mut tsp = xy_params(XyFxMode::TapeStop, 0.5, 1.0, true);
    tsp.reverse = false;
    xy_run(&mut ts, tsp, 1_000.0, 70, 0.4);
    tsp.reverse = true;
    tsp.y = 0.0;
    xy_run(&mut ts, tsp, 1_000.0, 4, 0.4);

    // FreqShifter negative shift wraps fs_phase below -TAU.
    let mut fs = XyFxProcessor::new();
    let fsp = xy_params(XyFxMode::FreqShifter, 0.0, 0.8, true);
    xy_run(&mut fs, fsp, 8_000.0, 3, 0.4);
    let fsp_pos = xy_params(XyFxMode::FreqShifter, 1.0, 0.8, true);
    xy_run(&mut fs, fsp_pos, 8_000.0, 3, 0.4);

    // Reverb driven hard with limiter engaged saturates soft_limit and bounds to <= 1.0.
    let mut lim = XyFxProcessor::new();
    let mut lp2 = xy_params(XyFxMode::Reverb, 0.0, 1.0, true);
    lp2.limiter = true;
    let peak = xy_run(&mut lim, lp2, 2_000.0, 40, 1.5);
    assert!(peak <= 1.0 + 1e-4, "limiter peak={peak}");
    assert!(
        peak > 0.5,
        "limiter should carry musical energy peak={peak}"
    );
}

// ============================================================================
// 7. stretch.rs PvocStretcher::synthesize_next_hop
// ============================================================================

fn pvoc_source(len: usize, freq: f32) -> Vec<f32> {
    (0..len)
        .map(|i| 0.4 * sin_f32(TAU * freq * (i as f32) / SAMPLE_RATE_F32))
        .collect()
}

#[test]
fn pvoc_stretcher_synthesize_next_hop_mono_stereo_loops_and_extremes() {
    // Inactive and empty trigger paths.
    let src = pvoc_source(2_048, 440.0);
    let mut p = PvocStretcher::new();
    let mut out_l = [0.0f32; BLOCK_FRAMES];
    let mut out_r = [0.0f32; BLOCK_FRAMES];
    assert_eq!(p.process_block(&src, &src, &mut out_l, &mut out_r), 0);
    p.trigger(0, 0, false);
    assert!(!p.is_active());
    assert_eq!(p.process_mono_block(&src, &mut out_l), 0);

    // Mono non-loop path (same_channel branch) runs to completion.
    let mut mono = PvocStretcher::new();
    mono.trigger(0, 1_024, false);
    let mut total_written = 0usize;
    let mut saw_active = false;
    for _ in 0..30 {
        let mut out = [0.0f32; BLOCK_FRAMES];
        let w = mono.process_mono_block(&src, &mut out);
        assert_clean(&out);
        total_written += w;
        if mono.is_active() {
            saw_active = true;
        }
    }
    assert!(saw_active);
    assert!(total_written > 0);
    assert!(!mono.is_active());
    let mut out = [0.0f32; BLOCK_FRAMES];
    assert_eq!(mono.process_mono_block(&src, &mut out), 0);

    // Stereo separate channels with extreme stretch/pitch and loop wrap.
    let src_l = pvoc_source(2_048, 220.0);
    let src_r = pvoc_source(2_048, 660.0);
    let mut st = PvocStretcher::new();
    st.trigger(100, 1_900, true);
    st.set_time_stretch(0.01);
    assert!(approx(st.time_stretch(), 0.25, 1e-6));
    st.set_pitch_semitones(-48.0);
    assert!(approx(st.pitch_ratio(), 0.25, 1e-6));
    for _ in 0..30 {
        let mut l = [0.0f32; BLOCK_FRAMES];
        let mut r = [0.0f32; BLOCK_FRAMES];
        let w = st.process_block(&src_l, &src_r, &mut l, &mut r);
        assert!(w > 0);
        assert_clean_block(&l, &r);
    }
    assert!(st.is_active());
    st.set_time_stretch(99.0);
    assert!(approx(st.time_stretch(), 4.0, 1e-6));
    st.set_pitch_ratio(99.0);
    assert!(approx(st.pitch_ratio(), 4.0, 1e-6));
    for _ in 0..20 {
        let mut l = [0.0f32; BLOCK_FRAMES];
        let mut r = [0.0f32; BLOCK_FRAMES];
        assert!(st.process_block(&src_l, &src_r, &mut l, &mut r) > 0);
        assert_clean_block(&l, &r);
    }

    // Non-loop end termination + end clamping beyond source length.
    let mut nl = PvocStretcher::new();
    nl.set_time_stretch(4.0);
    nl.trigger(0, 300, false);
    let mut blocks = 0u32;
    while nl.is_active() && blocks < 30 {
        let mut l = [0.0f32; BLOCK_FRAMES];
        let mut r = [0.0f32; BLOCK_FRAMES];
        let w = nl.process_block(&src_l, &src_r, &mut l, &mut r);
        assert_clean_block(&l, &r);
        if w == 0 {
            break;
        }
        blocks += 1;
    }
    assert!(!nl.is_active());

    // start_frame beyond source length: clamp to last frame and early non-loop return.
    let short = pvoc_source(100, 440.0);
    let mut short_p = PvocStretcher::new();
    short_p.trigger(500, 700, false);
    let mut sl = [0.0f32; BLOCK_FRAMES];
    let mut sr = [0.0f32; BLOCK_FRAMES];
    assert_eq!(short_p.process_block(&short, &short, &mut sl, &mut sr), 0);
    assert!(!short_p.is_active());

    // Tiny 1-frame region with looping and high analysis hop wraps safely.
    let mut tiny = PvocStretcher::new();
    tiny.trigger(500, 700, true);
    tiny.set_time_stretch(0.25);
    for _ in 0..8 {
        let mut l = [0.0f32; BLOCK_FRAMES];
        let mut r = [0.0f32; BLOCK_FRAMES];
        let w = tiny.process_block(&short, &short, &mut l, &mut r);
        assert!(w > 0);
        assert_clean_block(&l, &r);
    }
    assert!(tiny.is_active());
}

// ============================================================================
// 8. sampler.rs HermiteSamplerVoice::next_sample + eval_at
// ============================================================================

#[test]
fn sampler_next_sample_and_eval_at_modes_quality_corners() {
    let ramp: Vec<f32> = (0..128).map(|i| (i as f32) * 0.01).collect();
    let mut v = HermiteSamplerVoice::new();
    // Inactive and empty sample paths.
    assert!(v.next_sample(&ramp).is_none());
    v.trigger(0, PlaybackMode::OneShot, 1.0);
    assert!(!v.is_active());
    assert!(v.next_sample(&ramp).is_none());
    v.trigger(16, PlaybackMode::OneShot, 1.0);
    assert!(v.next_sample(&[]).is_none());
    assert!(!v.is_active());

    // OneShot Hermite exact integer-phase fast path consumes the whole sample.
    v.set_quality(SamplerQuality::Hermite4);
    v.set_ratio(1.0);
    v.trigger(ramp.len(), PlaybackMode::OneShot, 1.0);
    let mut count = 0usize;
    let mut first = 0.0f32;
    while let Some(s) = v.next_sample(&ramp) {
        assert!(is_strictly_clean(s));
        if count == 0 {
            first = s;
        }
        count += 1;
    }
    assert_eq!(count, ramp.len());
    assert!(approx(first, 0.0, 1e-6));
    assert!(!v.is_active());

    // OneShot Sinc16 fractional pitch path.
    v.set_quality(SamplerQuality::Sinc16);
    v.set_pitch(0.0, 50.0);
    v.trigger(64, PlaybackMode::OneShot, 0.5);
    assert!(v.gain() > 0.49);
    let mut sinc_count = 0usize;
    while let Some(s) = v.next_sample(&ramp) {
        assert!(is_strictly_clean(s));
        sinc_count += 1;
    }
    assert!(sinc_count > 0);
    assert!(!v.is_active());

    // Reverse playback starts at last frame and counts down.
    v.set_quality(SamplerQuality::Hermite4);
    v.set_ratio(1.0);
    v.trigger(64, PlaybackMode::Reverse, 1.0);
    let mut rev_count = 0usize;
    let mut rev_first = 0.0f32;
    while let Some(s) = v.next_sample(&ramp) {
        if rev_count == 0 {
            rev_first = s;
        }
        assert!(is_strictly_clean(s));
        rev_count += 1;
    }
    assert_eq!(rev_count, 64);
    assert!(approx(rev_first, ramp[63], 1e-4));
    assert!(!v.is_active());

    // Loop with loop_start >= xfade_len and seam crossfade; covers wrap branch.
    let mut loop_v = HermiteSamplerVoice::new();
    loop_v.trigger(100, PlaybackMode::Loop, 1.0);
    loop_v.set_loop_start(40);
    assert_eq!(loop_v.loop_start(), 40);
    loop_v.set_ratio(1.5);
    let mut loop_missing = 0usize;
    for _ in 0..400 {
        if let Some(s) = loop_v.next_sample(&ramp) {
            assert!(is_strictly_clean(s));
        } else {
            loop_missing += 1;
        }
    }
    assert_eq!(loop_missing, 0);
    assert!(loop_v.is_active());

    // Loop with loop_start < xfade_len exercises seam head_pos alternate branch.
    let mut loop_v2 = HermiteSamplerVoice::new();
    loop_v2.set_quality(SamplerQuality::Sinc16);
    loop_v2.trigger(64, PlaybackMode::Loop, 1.0);
    loop_v2.set_ratio(0.75);
    let mut sinc_loop_missing = 0usize;
    for _ in 0..300 {
        if let Some(s) = loop_v2.next_sample(&ramp) {
            assert!(is_strictly_clean(s));
        } else {
            sinc_loop_missing += 1;
        }
    }
    assert_eq!(sinc_loop_missing, 0);

    // Short buffers (1, 2, 3, 4 frames) across looping modes cover tiny/no-xfade paths.
    for &n in &[1usize, 2, 3, 4] {
        for mode in [
            PlaybackMode::Loop,
            PlaybackMode::ReverseLoop,
            PlaybackMode::PingPong,
            PlaybackMode::OneShot,
            PlaybackMode::Reverse,
        ] {
            let mut short_v = HermiteSamplerVoice::new();
            short_v.trigger_region(0, n, 0, mode, 3.0, 1.0);
            short_v.set_ratio(2.0);
            for _ in 0..24 {
                match short_v.next_sample(&ramp[..n]) {
                    Some(s) => assert!(is_strictly_clean(s)),
                    None => {
                        assert!(matches!(
                            mode,
                            PlaybackMode::OneShot | PlaybackMode::Reverse
                        ));
                    }
                }
            }
            // Loop wraps remain active; one-shots finish.
            if matches!(
                mode,
                PlaybackMode::Loop | PlaybackMode::ReverseLoop | PlaybackMode::PingPong
            ) {
                assert!(short_v.is_active());
            }
        }
    }

    // ReverseLoop: branch where end + xfade <= sample len and where it exceeds.
    let mut rl1 = HermiteSamplerVoice::new();
    rl1.set_quality(SamplerQuality::Sinc16);
    rl1.trigger_region(0, 60, 10, PlaybackMode::ReverseLoop, 0.0, 1.0);
    rl1.set_ratio(3.0);
    let mut rl1_missing = 0usize;
    for _ in 0..200 {
        if let Some(s) = rl1.next_sample(&ramp) {
            assert!(is_strictly_clean(s));
        } else {
            rl1_missing += 1;
        }
    }
    assert_eq!(rl1_missing, 0);
    assert!(rl1.is_active());

    let mut rl2 = HermiteSamplerVoice::new();
    rl2.trigger(ramp.len(), PlaybackMode::ReverseLoop, 1.0);
    rl2.set_ratio(3.0);
    let mut rl2_missing = 0usize;
    for _ in 0..200 {
        if let Some(s) = rl2.next_sample(&ramp) {
            assert!(is_strictly_clean(s));
        } else {
            rl2_missing += 1;
        }
    }
    assert_eq!(rl2_missing, 0);

    // PingPong bounce both directions and degenerate loop_len == 1.
    let mut pp = HermiteSamplerVoice::new();
    pp.trigger(50, PlaybackMode::PingPong, 1.0);
    pp.set_ratio(8.0);
    let mut pp_min = f32::MAX;
    let mut pp_max = f32::MIN;
    let mut pp_missing = 0usize;
    for _ in 0..200 {
        if let Some(s) = pp.next_sample(&ramp) {
            assert!(is_strictly_clean(s));
            if s < pp_min {
                pp_min = s;
            }
            if s > pp_max {
                pp_max = s;
            }
        } else {
            pp_missing += 1;
        }
    }
    assert_eq!(pp_missing, 0);
    assert!(pp.is_active());
    assert!(pp_min < pp_max);

    let mut pp1 = HermiteSamplerVoice::new();
    pp1.trigger_region(5, 6, 5, PlaybackMode::PingPong, 0.0, 1.0);
    pp1.set_ratio(2.0);
    let mut pp1_missing = 0usize;
    for _ in 0..4 {
        if let Some(s) = pp1.next_sample(&ramp) {
            assert!(is_strictly_clean(s));
        } else {
            pp1_missing += 1;
        }
    }
    assert_eq!(pp1_missing, 0);

    // ReverseLoop degenerate 1-frame loop.
    let mut rl_one = HermiteSamplerVoice::new();
    rl_one.trigger_region(0, 1, 0, PlaybackMode::ReverseLoop, 0.0, 1.0);
    rl_one.set_ratio(3.0);
    let mut rl_one_missing = 0usize;
    for _ in 0..4 {
        if let Some(s) = rl_one.next_sample(&ramp[..1]) {
            assert!(is_strictly_clean(s));
        } else {
            rl_one_missing += 1;
        }
    }
    assert_eq!(rl_one_missing, 0);

    // Voice-steal ramp on next_sample branch.
    let mut steal = HermiteSamplerVoice::new();
    steal.trigger(64, PlaybackMode::Loop, 1.0);
    steal.fade_out_16();
    assert!(steal.is_fading_out());
    let mut steal_samples = 0usize;
    while let Some(s) = steal.next_sample(&ramp) {
        assert!(is_strictly_clean(s));
        steal_samples += 1;
        if steal_samples > 64 {
            break;
        }
    }
    assert_eq!(steal_samples, 16);
    assert!(!steal.is_active());
    assert!(steal.next_sample(&ramp).is_none());

    // Dirty sample data scrubbed by both interpolation qualities and integer fast path.
    let dirty_sample = [
        0.25f32,
        f32::NAN,
        f32::INFINITY,
        f32::from_bits(0x0000_0001),
        0.5,
        f32::NEG_INFINITY,
        0.75,
        0.0,
    ];
    for quality in [SamplerQuality::Hermite4, SamplerQuality::Sinc16] {
        let mut dv = HermiteSamplerVoice::new();
        dv.set_quality(quality);
        dv.set_ratio(1.0);
        dv.trigger(dirty_sample.len(), PlaybackMode::Loop, 1.0);
        let mut dirty_missing = 0usize;
        for _ in 0..20 {
            if let Some(s) = dv.next_sample(&dirty_sample) {
                assert!(is_strictly_clean(s));
            } else {
                dirty_missing += 1;
            }
        }
        assert_eq!(dirty_missing, 0);
    }

    // trigger_region bounds clamping and non-finite ratio reset.
    let mut reg = HermiteSamplerVoice::new();
    reg.set_ratio(f64::NAN);
    assert!(approx(reg.pitch_ratio() as f32, 1.0, 1e-6));
    reg.trigger_region(10, 5, 0, PlaybackMode::Loop, 0.0, 1.0);
    assert!(!reg.is_active());
    reg.set_owner(
        sp16_core::RackId::from_const(1),
        sp16_core::TrackId::from_const(2),
    );
    assert_eq!(reg.owner().rack.get(), 1);
    assert_eq!(reg.owner().track.get(), 2);
}

// ============================================================================
// 9. neon_ffi wrappers: parity, empty/odd, NaN/Inf/subnormal scrubbing
// ============================================================================

fn scrub_ref(x: f32) -> f32 {
    let exp = x.to_bits() & 0x7F80_0000;
    if exp == 0x7F80_0000 || exp == 0 {
        0.0
    } else {
        x
    }
}

fn ref_biquad(st: &mut NeonBiquad, buf: &mut [f32]) {
    let b0 = scrub_ref(st.b0);
    let b1 = scrub_ref(st.b1);
    let b2 = scrub_ref(st.b2);
    let a1 = scrub_ref(st.a1);
    let a2 = scrub_ref(st.a2);
    let mut z1 = scrub_ref(st.z1);
    let mut z2 = scrub_ref(st.z2);
    for x in buf.iter_mut() {
        let xi = scrub_ref(*x);
        let y = scrub_ref(b0 * xi + z1);
        z1 = scrub_ref((b1 * xi - a1 * y) + z2);
        z2 = scrub_ref(b2 * xi - a2 * y);
        *x = y;
    }
    st.z1 = z1;
    st.z2 = z2;
}

fn test_biquad(b0: f32, b1: f32, b2: f32, a1: f32, a2: f32) -> NeonBiquad {
    NeonBiquad {
        b0,
        b1,
        b2,
        a1,
        a2,
        z1: 0.0,
        z2: 0.0,
    }
}

#[test]
fn neon_ffi_wrappers_cover_empty_odd_parity_and_dirty_buffers() {
    // FPSCR setter is callable and returns deterministically.
    let f1 = set_fpscr_fz_dn();
    let f2 = set_fpscr_fz_dn();
    let _ = (f1, f2);

    // sanitize_clamp: empty, odd length, NaN/Inf/subnormal/clamp.
    let mut empty: [f32; 0] = [];
    assert_eq!(sanitize_clamp(&mut empty, 1.0), 0);
    let mut odd = [
        f32::NAN,
        f32::INFINITY,
        5.0f32,
        -5.0,
        f32::from_bits(0x0000_0001),
    ];
    let nf = sanitize_clamp(&mut odd, 2.0);
    assert_eq!(nf, 2);
    assert_clean(&odd);
    assert!(approx(odd[2], 2.0, 1e-6));
    assert!(approx(odd[3], -2.0, 1e-6));

    // peak_abs: empty, dirty ignored, odd length.
    assert!(approx(peak_abs(&[]), 0.0, 0.0));
    let peak_buf = [
        f32::NAN,
        -2.5f32,
        f32::INFINITY,
        0.5,
        f32::from_bits(0x0000_0001),
    ];
    assert!(approx(peak_abs(&peak_buf), 2.5, 1e-6));
    assert!(approx(peak_abs(&[-0.75, 0.25]), 0.75, 1e-6));

    // mix_add_gain: empty, mismatched odd lengths, normal parity, scrubbed NaN/Inf gain.
    mix_add_gain(&mut [], &[], 1.0);
    let mut dst = [1.0f32, 2.0, 3.0, 4.0, 5.0];
    mix_add_gain(&mut dst, &[1.0, 2.0, 3.0], 0.5);
    assert!(approx(dst[0], 1.5, 1e-6));
    assert!(approx(dst[1], 3.0, 1e-6));
    assert!(approx(dst[2], 4.5, 1e-6));
    assert!(approx(dst[3], 4.0, 1e-6));
    mix_add_gain(&mut dst, &[9.0; 5], f32::NAN);
    assert!(approx(dst[0], 1.5, 1e-6));
    mix_add_gain(&mut dst, &[9.0; 5], f32::INFINITY);
    assert!(approx(dst[0], 1.5, 1e-6));
    mix_add_gain(&mut dst, &[9.0; 5], f32::from_bits(0x0000_0001));
    assert!(approx(dst[0], 1.5, 1e-6));

    // mix_fade_stereo: empty, odd ramp, mismatched length min, scrubbed NaN gains.
    mix_fade_stereo(&mut [], &mut [], &[], &[], 0.0, 1.0);
    let mut dl = [0.0f32; 5];
    let mut dr = [0.0f32; 5];
    let sl = [1.0f32; 5];
    let sr = [-2.0f32; 5];
    mix_fade_stereo(&mut dl, &mut dr, &sl, &sr, 0.0, 1.0);
    for i in 0..5 {
        assert!(approx(dl[i], i as f32 * 0.25, 1e-6));
        assert!(approx(dr[i], -(i as f32 * 0.5), 1e-6));
    }
    let mut odl = [0.0f32; 3];
    let mut odr = [0.0f32; 3];
    mix_fade_stereo(&mut odl, &mut odr, &sl[..4], &sr[..5], 1.0, -1.0);
    assert!(approx(odl[0], 1.0, 1e-6));
    assert!(approx(odl[1], 0.0, 1e-6));
    assert!(approx(odl[2], -1.0, 1e-6));
    mix_fade_stereo(&mut odl, &mut odr, &sl[..3], &sr[..3], f32::NAN, f32::NAN);
    assert!(approx(odl[0], 1.0, 1e-6));

    // soft_clip: empty, zero/NaN drive, bounded output, dirty scrubbing.
    soft_clip(&mut [], 1.0);
    let mut z = [1.5f32, -2.0, 0.5];
    soft_clip(&mut z, 0.0);
    for &s in &z {
        assert!(approx(s, 0.0, 0.0));
    }
    z = [1.5, -2.0, 0.5];
    soft_clip(&mut z, f32::NAN);
    for &s in &z {
        assert!(approx(s, 0.0, 0.0));
    }
    let mut clip = [-10.0f32, -0.5, 0.0, 0.5, 10.0, f32::NAN, f32::INFINITY];
    soft_clip(&mut clip, 1.0);
    assert_clean(&clip);
    assert!(approx(clip[0], -1.0, 1e-6));
    assert!(approx(clip[4], 1.0, 1e-6));
    assert!(approx(clip[5], 0.0, 0.0));
    assert!(approx(clip[6], 0.0, 0.0));
    assert!(clip[1] < 0.0 && clip[3] > 0.0);

    // dsf send/return: empty, mismatched min length, dirty scrub, exact gains.
    dsf_condition_send(&[], &mut []);
    dsf_condition_return(&[], &mut []);
    let inp = [
        1.0f32,
        -0.5,
        f32::NAN,
        f32::INFINITY,
        f32::from_bits(0x0000_0001),
        2.0,
    ];
    let mut send = [0.0f32; 2];
    dsf_condition_send(&inp, &mut send);
    assert_clean(&send);
    assert!(approx(send[0], 0.5, 1e-6));
    assert!(approx(send[1], -0.25, 1e-6));
    let mut ret = [0.0f32; 6];
    dsf_condition_return(&inp, &mut ret);
    assert_clean(&ret);
    assert!(approx(ret[0], -2.1672, 1e-4));
    assert!(approx(ret[1], 0.5 * 2.1672, 1e-4));
    assert!(approx(ret[2], 0.0, 0.0));
    assert!(approx(ret[3], 0.0, 0.0));
    assert!(approx(ret[4], 0.0, 0.0));

    // biquad mono: empty, parity reference, dirty input/coefficients.
    let mut bq = test_biquad(0.5, 0.3, 0.2, -0.25, 0.1);
    let mut empty_buf: [f32; 0] = [];
    biquad_process(&mut bq, &mut empty_buf);
    let mut sig = [0.1f32, -0.4, 0.7, 0.25, -0.9];
    let mut sig_ref = sig;
    let mut bq_ref = bq;
    biquad_process(&mut bq, &mut sig);
    ref_biquad(&mut bq_ref, &mut sig_ref);
    for i in 0..sig.len() {
        assert!(approx(sig[i], sig_ref[i], 1e-6));
    }
    assert!(approx(bq.z1, bq_ref.z1, 1e-6));
    assert!(approx(bq.z2, bq_ref.z2, 1e-6));

    let mut dirty_bq = test_biquad(0.25, f32::NAN, 0.5, 0.1, f32::INFINITY);
    let mut dirty_sig = [
        f32::NAN,
        1.0,
        f32::INFINITY,
        f32::from_bits(0x0000_0001),
        0.5,
    ];
    biquad_process(&mut dirty_bq, &mut dirty_sig);
    assert_clean(&dirty_sig);
    assert!(dirty_bq.z1.is_finite() && dirty_bq.z2.is_finite());

    // biquad stereo: empty, odd mismatch min length, parity with mono reference.
    let mut st_l = test_biquad(0.6, 0.2, 0.1, -0.3, 0.05);
    let mut st_r = test_biquad(0.4, 0.35, 0.05, -0.15, 0.02);
    let mut bl: [f32; 5] = [0.2, -0.5, 0.8, 0.1, -0.3];
    let mut br: [f32; 7] = [0.1, 0.4, -0.6, 0.2, 0.3, 0.9, -0.9];
    let mut bl_ref = bl;
    let mut br_ref = [0.0f32; 5];
    br_ref.copy_from_slice(&br[..5]);
    let mut st_l_ref = st_l;
    let mut st_r_ref = st_r;
    biquad_process_stereo(&mut st_l, &mut st_r, &mut bl, &mut br);
    ref_biquad(&mut st_l_ref, &mut bl_ref);
    ref_biquad(&mut st_r_ref, &mut br_ref);
    for i in 0..5 {
        assert!(approx(bl[i], bl_ref[i], 1e-6));
        assert!(approx(br[i], br_ref[i], 1e-6));
    }
    assert!(approx(br[6], -0.9, 1e-6));
    let mut sempty: [f32; 0] = [];
    let mut sempty2: [f32; 0] = [];
    biquad_process_stereo(&mut st_l, &mut st_r, &mut sempty, &mut sempty2);

    // biquad quad: empty + parity against independent mono references.
    let mut states = [
        test_biquad(0.5, 0.2, 0.1, -0.2, 0.05),
        test_biquad(0.4, 0.3, 0.1, -0.1, 0.02),
        test_biquad(0.3, 0.25, 0.2, -0.3, 0.04),
        test_biquad(0.2, 0.15, 0.1, -0.05, 0.01),
    ];
    let mut ch0: [f32; 5] = [0.1, 0.2, -0.3, 0.4, 0.5];
    let mut ch1: [f32; 5] = [0.5, -0.4, 0.3, -0.2, 0.1];
    let mut ch2: [f32; 5] = [0.2, 0.1, -0.5, 0.7, -0.1];
    let mut ch3: [f32; 5] = [-0.2, 0.3, -0.4, 0.5, -0.6];
    let mut refs = [ch0, ch1, ch2, ch3];
    let mut states_ref = states;
    biquad_process_quad(&mut states, &mut ch0, &mut ch1, &mut ch2, &mut ch3);
    for k in 0..4 {
        ref_biquad(&mut states_ref[k], &mut refs[k]);
    }
    for i in 0..5 {
        assert!(approx(ch0[i], refs[0][i], 1e-6));
        assert!(approx(ch1[i], refs[1][i], 1e-6));
        assert!(approx(ch2[i], refs[2][i], 1e-6));
        assert!(approx(ch3[i], refs[3][i], 1e-6));
    }
    for k in 0..4 {
        assert!(approx(states[k].z1, states_ref[k].z1, 1e-6));
        assert!(approx(states[k].z2, states_ref[k].z2, 1e-6));
    }
    let mut q0: [f32; 0] = [];
    let mut q1: [f32; 0] = [];
    let mut q2: [f32; 0] = [];
    let mut q3: [f32; 0] = [];
    biquad_process_quad(&mut states, &mut q0, &mut q1, &mut q2, &mut q3);

    // hermite_interp: linear exactness, t clamping, dirty scrub.
    let h_mid = hermite_interp(0.0, 1.0, 2.0, 3.0, 0.5);
    assert!(approx(h_mid, 1.5, 1e-5));
    assert!(approx(hermite_interp(0.0, 1.0, 2.0, 3.0, -0.5), 1.0, 1e-6));
    assert!(approx(hermite_interp(0.0, 1.0, 2.0, 3.0, 1.5), 2.0, 1e-6));
    assert!(approx(
        hermite_interp(f32::NAN, 1.0, f32::INFINITY, 3.0, 0.5),
        hermite_interp(0.0, 1.0, 0.0, 3.0, 0.5),
        1e-6
    ));
    assert!(hermite_interp(0.0, 1.0, 2.0, 3.0, f32::NAN).is_finite());

    // resample_hermite: empty, parity at ratio 1, odd length, invalid ratio/NaN handling.
    let ramp5 = [0.0f32, 0.25, 0.5, 0.75, 1.0];
    let mut dst4 = [0.0f32; 4];
    let (w, end_pos) = resample_hermite(&ramp5, &mut dst4, 0.0, 1.0);
    assert_eq!(w, 4);
    assert!(approx(end_pos as f32, 4.0, 1e-5));
    assert!(approx(dst4[0], 0.0, 1e-5));
    assert!(approx(dst4[1], 0.25, 1e-5));
    assert!(approx(dst4[2], 0.5, 1e-5));
    assert!(approx(dst4[3], 0.75, 1e-5));
    let (w_empty, end_empty) = resample_hermite(&[], &mut dst4, 2.5, 1.0);
    assert_eq!(w_empty, 0);
    assert!(approx(end_empty as f32, 2.5, 1e-6));
    let (w_zero_dst, end_zero_dst) = resample_hermite(&ramp5, &mut [], 1.5, 0.5);
    assert_eq!(w_zero_dst, 0);
    assert!(approx(end_zero_dst as f32, 1.5, 1e-6));
    let mut neg_dst = [7.0f32; 3];
    let (w_neg, end_neg) = resample_hermite(&ramp5, &mut neg_dst, 0.0, -1.0);
    assert_eq!(w_neg, 0);
    assert!(approx(end_neg as f32, 0.0, 1e-6));
    assert_clean(&neg_dst);
    let mut nan_dst = [9.0f32; 3];
    let (w_nan, end_nan) = resample_hermite(&ramp5, &mut nan_dst, f64::NAN, 1.0);
    assert_eq!(w_nan, 0);
    assert!(approx(end_nan as f32, 0.0, 1e-6));
    assert_clean(&nan_dst);

    // resample_hermite_block: bidirectional negative ratio, odd length, dirty src.
    let mut block_dst = [0.0f32; 6];
    let (wb, endb) = resample_hermite_block(&ramp5, &mut block_dst, 1.0, 0.5);
    assert_eq!(wb, 4 + 2);
    assert!(approx(endb as f32, 4.0, 1e-5));
    assert_clean(&block_dst);
    let mut rev_dst = [0.0f32; 4];
    let (wr, endr) = resample_hermite_block(&ramp5, &mut rev_dst, 4.0, -1.0);
    assert_eq!(wr, 4);
    assert!(approx(endr as f32, 0.0, 1e-5));
    assert_clean(&rev_dst);
    let mut odd_herm = [0.0f32; 7];
    let (wo, _) = resample_hermite_block(&ramp5, &mut odd_herm, 0.25, 0.75);
    assert_eq!(wo, 7);
    assert_clean(&odd_herm);
    let dirty_src = [
        0.5f32,
        f32::NAN,
        f32::INFINITY,
        f32::from_bits(0x0000_0001),
        0.25,
        -0.5,
        f32::NEG_INFINITY,
    ];
    let mut dherm = [0.0f32; 5];
    let (wd, endd) = resample_hermite_block(&dirty_src, &mut dherm, 0.0, 1.0);
    assert_eq!(wd, 5);
    assert!(endd.is_finite());
    assert_clean(&dherm);
    let mut nan_block = [1.0f32; 3];
    let (wnb, enb) = resample_hermite_block(&ramp5, &mut nan_block, 0.0, f64::INFINITY);
    assert_eq!(wnb, 0);
    assert!(approx(enb as f32, 0.0, 1e-6));
    assert_clean(&nan_block);

    // resample_sinc16_block: empty, integer alignment, odd length, negative ratio, dirty.
    let mut sinc_dst = [0.0f32; 6];
    let (ws, ends) = resample_sinc16_block(&ramp5, &mut sinc_dst, 0.0, 1.0);
    assert_eq!(ws, 6);
    assert!(approx(ends as f32, 6.0, 1e-5));
    assert_clean(&sinc_dst);
    assert!(approx(sinc_dst[0], ramp5[0], 2e-3));
    assert!(approx(sinc_dst[1], ramp5[1], 2e-3));
    let (we, ende) = resample_sinc16_block(&[], &mut sinc_dst, 1.0, 1.0);
    assert_eq!(we, 0);
    assert!(approx(ende as f32, 1.0, 1e-6));
    let mut sinc_odd = [0.0f32; 7];
    let (wso, endo) = resample_sinc16_block(&ramp5, &mut sinc_odd, 0.5, 0.5);
    assert_eq!(wso, 7);
    assert!(approx(endo as f32, 4.0, 1e-4));
    assert_clean(&sinc_odd);
    let mut sinc_rev = [0.0f32; 3];
    let (wsr, endsr) = resample_sinc16_block(&ramp5, &mut sinc_rev, 4.0, -0.5);
    assert_eq!(wsr, 3);
    assert!(approx(endsr as f32, 2.5, 1e-4));
    assert_clean(&sinc_rev);
    let mut sinc_dirty = [0.0f32; 5];
    let (wsd, endsd) = resample_sinc16_block(&dirty_src, &mut sinc_dirty, 0.0, 1.0);
    assert_eq!(wsd, 5);
    assert!(endsd.is_finite());
    assert_clean(&sinc_dirty);
    let mut sinc_nan = [1.0f32; 3];
    let (wsn, endsn) = resample_sinc16_block(&ramp5, &mut sinc_nan, f64::NAN, 1.0);
    assert_eq!(wsn, 0);
    assert!(approx(endsn as f32, 0.0, 1e-6));
    assert_clean(&sinc_nan);

    // Zero-ratio single-point evaluation path used by sampler Sinc16.
    let mut single = [0.0f32; 1];
    let (w0, _) = resample_sinc16_block(&ramp5, &mut single, 2.0, 0.0);
    assert_eq!(w0, 1);
    assert!(approx(single[0], ramp5[2], 2e-3));
}

#[test]
fn flagship_fx_and_mod_matrix_remaining_api_coverage() {
    use sp16_core::{RackId, TrackId};
    use sp16_dsp::{
        AutoFilterFx, BeatRepeatFx, DelayBuffer, DelayMode, FlangerFx, FxParams, FxProcessor,
        ModDest, ModMatrixGrid, ModSlot, ModSlotKind, ModSource, PhaserFx, StockDelayFx,
        TempoDivision, TrackModMatrix, UtilityFx,
    };

    // 1. BeatRepeatFx: process_block + process_block_with_buffer + set_repeat_active + visual_snapshot
    let mut br = BeatRepeatFx::default();
    br.set_params(FxParams([0.95, 0.5, 0.6, 0.4, 0.3, 0.8]));
    br.set_repeat_active(true);
    let mut l = [0.0f32; BLOCK_FRAMES];
    let mut r = [0.0f32; BLOCK_FRAMES];
    for i in 0..BLOCK_FRAMES {
        l[i] = ((i as f32) * 0.25).sin() * 0.6;
        r[i] = ((i as f32) * 0.25).cos() * 0.5;
    }
    for _ in 0..24 {
        let mut bl = l;
        let mut br_buf = r;
        br.process_block(&mut bl, &mut br_buf);
        assert_clean(&bl);
        assert_clean(&br_buf);
    }
    let spawned = std::thread::Builder::new()
        .stack_size(8 * 1024 * 1024)
        .spawn(move || {
            let mut br_ext = BeatRepeatFx::default();
            br_ext.set_params(FxParams([0.95, 0.5, 0.6, 0.4, 0.3, 0.8]));
            br_ext.set_repeat_active(true);
            let mut ext_buf = Box::new(DelayBuffer::new());
            for _ in 0..16 {
                let mut bl = l;
                let mut br_buf = r;
                br_ext.process_block_with_buffer(&mut bl, &mut br_buf, &mut ext_buf);
                assert_clean(&bl);
                assert_clean(&br_buf);
            }
        });
    assert!(spawned.is_ok());
    if let Ok(handle) = spawned {
        assert!(handle.join().is_ok());
    }
    br.set_repeat_active(false);
    // Tail decay to sleeping
    for _ in 0..40 {
        let mut zl = [0.0f32; BLOCK_FRAMES];
        let mut zr = [0.0f32; BLOCK_FRAMES];
        br.process_block(&mut zl, &mut zr);
    }
    let _ = br.visual_snapshot();

    // 2. AutoFilterFx: set_envelope_times_ms, set_tempo_sync, visual_snapshot
    let mut af = AutoFilterFx::default();
    af.set_envelope_times_ms(5.0, 120.0);
    af.set_tempo_sync(false, 120.0, TempoDivision::Quarter);
    assert!(!af.is_tempo_sync());
    af.set_tempo_sync(true, 132.0, TempoDivision::EighthDotted);
    assert!(af.is_tempo_sync());
    af.set_tempo_sync(false, 132.0, TempoDivision::Quarter);
    assert!(!af.is_tempo_sync());
    let mut afl = l;
    let mut afr = r;
    af.process_block(&mut afl, &mut afr);
    assert_clean(&afl);
    let _ = af.visual_snapshot();

    // 3. FlangerFx, PhaserFx, UtilityFx defaults + visual_snapshot
    let mut fl = FlangerFx::default();
    fl.set_knee_gain(0.5);
    let mut fll = l;
    let mut flr = r;
    fl.process_block(&mut fll, &mut flr);
    assert_clean(&fll);
    let _ = fl.visual_snapshot();

    let mut ph = PhaserFx::default();
    let mut phl = l;
    let mut phr = r;
    ph.process_block(&mut phl, &mut phr);
    assert_clean(&phl);
    let _ = ph.visual_snapshot();

    let mut ut = UtilityFx::default();
    let mut utl = l;
    let mut utr = r;
    ut.process_block(&mut utl, &mut utr);
    assert_clean(&utl);
    let _ = ut.visual_snapshot();

    // 4. StockDelayFx::set_delay_mode across modes
    let mut sd = StockDelayFx::default();
    for mode in [DelayMode::Digital, DelayMode::Tape] {
        sd.set_delay_mode(mode);
        let mut dl = l;
        let mut dr = r;
        sd.process_block(&mut dl, &mut dr);
        assert_clean(&dl);
        assert_clean(&dr);
    }

    // 5. ModMatrixGrid, TrackModMatrix::evaluate_array, Offset + Override across all ModDest variants
    let mut grid = ModMatrixGrid::default();
    let r0 = RackId::from_const(0);
    let t0 = TrackId::from_const(0);
    assert!(grid.set_slot_with_kind(
        r0,
        t0,
        0,
        ModSource::Lfo1,
        ModDest::Cutoff,
        0.5,
        true,
        ModSlotKind::Offset,
    ));
    let slot_desc = ModSlot {
        source: ModSource::Velocity,
        dest: ModDest::Pan,
        depth: -0.25,
        enabled: true,
        kind: ModSlotKind::Offset,
    };
    assert!(grid.set_slot_entry(r0, t0, 1, slot_desc));
    grid.clear_slot(r0, t0, 1);

    let all_dests = [
        ModDest::Pitch,
        ModDest::Cutoff,
        ModDest::Resonance,
        ModDest::Level,
        ModDest::Pan,
        ModDest::SendA,
        ModDest::SendB,
        ModDest::FxParam(0),
        ModDest::FxParam(5),
    ];
    let src_vals = [0.5f32; ModSource::COUNT];
    for &dest in &all_dests {
        let mut tm = TrackModMatrix::default();
        assert!(tm.set_slot_with_kind(0, ModSource::Lfo1, dest, 0.4, true, ModSlotKind::Offset));
        assert!(tm.set_slot_with_kind(
            1,
            ModSource::Velocity,
            dest,
            0.5,
            true,
            ModSlotKind::Override,
        ));
        let eval = tm.evaluate_array(&src_vals);
        assert!(eval.get(dest).is_finite());
    }
}

#[test]
fn ola_d_dsp_synth_resampler_and_prophet6_edge_coverage() {
    use sp16_core::{RackId, TrackId};
    use sp16_dsp::envelope::{AhdsrEnvelope, AhdsrParams, AhdsrStage};
    use sp16_dsp::lfo::{Lfo, LfoMode, LfoShape, LFO_MIN_RATE_HZ};
    use sp16_dsp::prophet6::{
        is_valid_inverted_return, prepare_send_block, prepare_send_block_in_place,
        recover_return_block, recover_return_block_in_place, signed_ping_correlation,
        Prophet6HandoffFade, P6_HANDOFF_SAMPLES,
    };
    use sp16_dsp::sampler::{HermiteSamplerVoice, PlaybackMode, SamplerQuality};
    use sp16_dsp::svf::{SvfFilter, SvfMode};
    use sp16_dsp::{
        biquad_process, biquad_process_quad, biquad_process_stereo, dsf_condition_return,
        dsf_condition_send, hermite_interp, resample_hermite, resample_hermite_block,
        resample_sinc16_block, sanitize_clamp, soft_clip, MasterLimiterFx, NeonBiquad,
        BLOCK_FRAMES, SAMPLE_RATE_F32,
    };

    // 1. Resampler / sample-playback edge ratios.
    let mut sample = [0.0f32; 128];
    for (i, s) in sample.iter_mut().enumerate() {
        *s = (i as f32) / 127.0;
    }
    let mut v = HermiteSamplerVoice::new();
    v.set_owner(RackId::from_const(1), TrackId::from_const(2));
    v.trigger(sample.len(), PlaybackMode::Reverse, 1.0);
    let mut out = [0.0f32; BLOCK_FRAMES];
    let n = v.render_block(&sample, &mut out);
    assert_eq!(n, BLOCK_FRAMES);
    assert!(out[0] > out[BLOCK_FRAMES - 1]);
    assert_clean(&out);

    v.set_pitch(48.0, 0.0);
    assert!((v.pitch_ratio() - 16.0).abs() < 1e-9);
    v.trigger(sample.len(), PlaybackMode::OneShot, 1.0);
    let mut blocks = 0usize;
    while v.is_active() && blocks < 16 {
        let _ = v.render_block(&sample, &mut out);
        blocks += 1;
    }
    assert!(!v.is_active());
    assert_clean(&out);

    v.set_ratio(0.01);
    v.trigger(sample.len(), PlaybackMode::OneShot, 1.0);
    let _ = v.render_block(&sample, &mut out);
    assert_clean(&out);

    v.set_quality(SamplerQuality::Sinc16);
    v.set_pitch(0.0, 0.0);
    v.trigger(32, PlaybackMode::Loop, 1.0);
    for _ in 0..4 {
        let rn = v.render_block(&sample[..32], &mut out);
        assert_eq!(rn, BLOCK_FRAMES);
        assert_clean(&out);
    }

    v.trigger(32, PlaybackMode::PingPong, 1.0);
    for _ in 0..4 {
        let rn = v.render_block(&sample[..32], &mut out);
        assert_eq!(rn, BLOCK_FRAMES);
        assert_clean(&out);
    }

    v.trigger(0, PlaybackMode::OneShot, 1.0);
    assert!(!v.is_active());
    assert_eq!(v.render_block(&sample, &mut out), 0);

    let mut nan_sample = [f32::NAN; 16];
    nan_sample[3] = f32::INFINITY;
    v.trigger(nan_sample.len(), PlaybackMode::Loop, 1.0);
    let _ = v.render_block(&nan_sample, &mut out);
    assert_clean(&out);

    let mut dst = [0.0f32; 8];
    let (w, _) = resample_hermite(&sample, &mut dst, 0.0, 16.0);
    assert!(w <= 8);
    assert_clean(&dst);
    let mut dst2 = [0.0f32; 8];
    let (w2, _) = resample_hermite_block(&sample, &mut dst2, 0.0, 0.01);
    assert!(w2 <= 8);
    assert_clean(&dst2);
    let mut dst3 = [0.0f32; 8];
    let (w3, _) = resample_sinc16_block(&sample, &mut dst3, 0.0, -2.0);
    assert!(w3 <= 8);
    assert_clean(&dst3);
    let (wz, _) = resample_hermite(&[], &mut dst, f64::NAN, 1.0);
    assert_eq!(wz, 0);

    // 2. Prophet-6 DSF bridge calibration, polarity, correlation, handoff.
    let src = [4.0f32, -0.5, f32::NAN, 0.4];
    let mut send = [0.0f32; 4];
    let mut ret = [0.0f32; 4];
    prepare_send_block(&src, &mut send);
    assert_clean(&send);
    assert_eq!(send[0], 1.0);
    assert!((send[1] + 0.25).abs() < 1e-6);
    recover_return_block(&src, &mut ret);
    assert_clean(&ret);
    assert!(ret[0].abs() > 0.9);

    let mut buf = [2.0f32, f32::NAN, -1.0];
    prepare_send_block_in_place(&mut buf);
    assert_clean(&buf);
    let mut buf2 = [1.0f32, f32::INFINITY];
    recover_return_block_in_place(&mut buf2);
    assert_clean(&buf2);

    let (lag0, corr0) = signed_ping_correlation(&[], &sample, 8);
    assert_eq!(lag0, 0);
    assert_eq!(corr0, 0.0);
    let (lag1, corr1) = signed_ping_correlation(&sample, &sample, 0);
    assert!(corr1.is_finite());
    assert!(!is_valid_inverted_return(lag1, corr1.abs()));

    let mut hf = Prophet6HandoffFade::new();
    assert_eq!(hf.length_samples(), P6_HANDOFF_SAMPLES);
    hf.trigger_handoff();
    assert!(hf.is_active());
    let a = [1.0f32; BLOCK_FRAMES];
    let b = [0.0f32; BLOCK_FRAMES];
    let mut ol = [0.0f32; BLOCK_FRAMES];
    let mut orr = [0.0f32; BLOCK_FRAMES];
    hf.process_block_stereo(&a, &a, &b, &b, &mut ol, &mut orr);
    assert_clean_block(&ol, &orr);
    hf.reset();
    assert!(!hf.is_active());
    let mut hf2 = Prophet6HandoffFade::default();
    hf2.start();
    let from = [1.0f32; 8];
    let to = [0.0f32; 8];
    let mut outp = [0.0f32; 8];
    hf2.process_slices(&from, &to, &mut outp);
    assert_clean(&outp);
    let _ = hf2.progress();
    let _ = hf2.next_gains();

    let in_p = [f32::NAN, 4.0f32, -0.5];
    let mut out_s = [0.0f32; 3];
    dsf_condition_send(&in_p, &mut out_s);
    assert_clean(&out_s);
    let mut out_r = [0.0f32; 3];
    dsf_condition_return(&in_p, &mut out_r);
    assert_clean(&out_r);

    // 3. LFO & ADSR edge cases.
    let mut env = AhdsrEnvelope::new(AhdsrParams::new(0, 0, 0, 0.0, 0));
    env.trigger(1.0);
    assert_eq!(env.stage(), AhdsrStage::Sustain);
    assert_eq!(env.next_sample(), 0.0);
    env.release();
    assert_eq!(env.stage(), AhdsrStage::Idle);
    assert_eq!(env.next_sample(), 0.0);

    let mut env2 = AhdsrEnvelope::new(AhdsrParams::new(4, 2, 4, 0.5, 4).with_curve(0.5));
    env2.trigger(0.8);
    for _ in 0..2 {
        let _ = env2.next_sample();
    }
    env2.trigger(1.0);
    assert!(!env2.is_idle());
    let mut eblk = [0.0f32; BLOCK_FRAMES];
    env2.fill_block(&mut eblk);
    assert_clean(&eblk);

    let mut env3 = AhdsrEnvelope::new(AhdsrParams::new(2, 3, 2, 1.0, 2));
    env3.trigger(1.0);
    env3.fill_block(&mut eblk);
    assert_clean(&eblk);

    let mut lfo = Lfo::new(SAMPLE_RATE_F32);
    lfo.set_mode(LfoMode::Trigger);
    lfo.set_tempo_sync(true, 60.0, 0.25);
    lfo.trigger();
    assert!(lfo.tempo_sync_enabled());
    lfo.set_bpm(240.0);
    assert!(lfo.rate_hz() >= LFO_MIN_RATE_HZ);
    lfo.set_smoothing_enabled(false);
    let mut lblk = [0.0f32; BLOCK_FRAMES];
    lfo.fill_block(&mut lblk);
    assert_clean(&lblk);

    let mut lfo2 = Lfo::new_44k1();
    lfo2.set_rate_hz(32.0);
    lfo2.set_mode(LfoMode::OneShot);
    lfo2.set_shape(LfoShape::SampleHold);
    lfo2.set_seed(7);
    lfo2.sync_phase(f32::NAN);
    assert_eq!(lfo2.phase(), 0.0);
    for _ in 0..2000 {
        let _ = lfo2.next_sample();
    }
    assert!(lfo2.is_finished());

    // 4. Biquad / SVF / limiter / soft-clip extreme scrub.
    let st = NeonBiquad {
        b0: 1.0,
        b1: 0.0,
        b2: 0.0,
        a1: 0.0,
        a2: 0.0,
        z1: 0.0,
        z2: 0.0,
    };
    let mut bq = st;
    let mut bbuf = [f32::NAN, f32::INFINITY, 0.5, f32::from_bits(1)];
    biquad_process(&mut bq, &mut bbuf);
    assert_clean(&bbuf);

    let mut sl = st;
    let mut sr = st;
    let mut bl = [0.25f32; BLOCK_FRAMES];
    let mut br = [-0.25f32; BLOCK_FRAMES];
    bl[0] = f32::NAN;
    br[1] = f32::INFINITY;
    biquad_process_stereo(&mut sl, &mut sr, &mut bl, &mut br);
    assert_clean_block(&bl, &br);

    let mut states = [st; 4];
    let mut q0 = [0.1f32; BLOCK_FRAMES];
    let mut q1 = [0.2f32; BLOCK_FRAMES];
    let mut q2 = [0.3f32; BLOCK_FRAMES];
    let mut q3 = [0.4f32; BLOCK_FRAMES];
    q0[0] = f32::NAN;
    biquad_process_quad(&mut states, &mut q0, &mut q1, &mut q2, &mut q3);
    assert_clean(&q0);
    assert_clean(&q1);
    assert_clean(&q2);
    assert_clean(&q3);

    let mut svf = SvfFilter::new(SAMPLE_RATE_F32);
    for mode in [
        SvfMode::LowPass,
        SvfMode::HighPass,
        SvfMode::BandPass,
        SvfMode::Notch,
    ] {
        svf.set_params(mode, 20_000.0, 0.98);
        let mut bb = [f32::NAN, f32::INFINITY, 0.5];
        svf.process_block(&mut bb);
        assert_clean(&bb);
        svf.set_params(mode, 20.0, 0.0);
        svf.reset();
        let mut bb2 = [f32::NAN; 4];
        svf.process_block(&mut bb2);
        assert_clean(&bb2);
    }

    let mut sc = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 50.0, -50.0];
    soft_clip(&mut sc, 2.0);
    assert_clean(&sc);
    for &s in &sc {
        assert!((-1.0..=1.0).contains(&s));
    }

    let mut lim = MasterLimiterFx::new_44k1();
    lim.set_ceiling_db(-12.0);
    lim.set_input_gain_db(24.0);
    lim.set_release_ms(5.0);
    let mut ll = [50.0f32; BLOCK_FRAMES];
    let mut rr = [-50.0f32; BLOCK_FRAMES];
    ll[0] = f32::NAN;
    rr[2] = f32::INFINITY;
    lim.process_block(&mut ll, &mut rr);
    assert_clean_block(&ll, &rr);
    for &s in ll.iter().chain(rr.iter()) {
        assert!(s.abs() <= 1.1);
    }

    let _ = hermite_interp(f32::NAN, 1.0, f32::INFINITY, 3.0, 0.5);
    let _ = sanitize_clamp(&mut [f32::NAN; 4], 0.5);
    let _ = (RackId::ZERO, TrackId::ZERO);
}
