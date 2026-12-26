#![no_std]
#![deny(unsafe_code)]

pub mod crossfade;
pub mod envelope;
pub mod fx;
pub mod lfo;
pub mod math;
mod neon_ffi;
pub mod sampler;
pub mod svf;

pub use crossfade::{
    EqualPowerCrossfade, SelectorFade, FX_REORDER_XFADE_SAMPLES, SELECTOR_FADE_SAMPLES,
};
pub use envelope::{AhdsrEnvelope, AhdsrParams, AhdsrStage};
pub use fx::{
    FxParams, FxProcessor, FxSlotBinding, StockBitcrusherFx, StockChorusFx, StockDelayFx,
    StockDriveFx, StockFilterFx, StockFxInstance, StockFxKind, StockReverbFx, StockStereoWidthFx,
    TailState, CHORUS_RING_LEN, DELAY_RING_LEN, SILENCE_THRESHOLD_LINEAR,
};
pub use lfo::{Lfo, LfoShape, LFO_MAX_RATE_HZ, LFO_MIN_RATE_HZ};
pub use math::{
    equal_power_gains, scrub_f32, scrub_non_finite_block, scrub_stereo_block, semitones_to_ratio,
    F32_ABS_MASK, F32_EXP_MASK,
};
pub use neon_ffi::NeonBiquad;
pub use sampler::{HermiteSamplerVoice, PlaybackMode, VoiceOwner, VOICE_STEAL_FADE_SAMPLES};
pub use sp16_core::{FxSlotId, FxSlotTarget, RackId, SendBusId, SoundTarget, TrackId};
pub use svf::{SvfFilter, SvfMode, SVF_MAX_FREQ_HZ, SVF_MAX_RES, SVF_MIN_FREQ_HZ, SVF_MIN_RES};

/// Canonical alias for bounded FX slot index (`sp16_core::FxSlotId`).
pub type FxSlotIndex = FxSlotId;

/// Prophet-6 analog filter (DSF) verified send attenuation (`0.5f`).
pub const DSF_SEND_GAIN: f32 = 0.5;
/// Prophet-6 analog filter (DSF) verified return recovery + `180 deg` invert (`-2.1672f`).
pub const DSF_RETURN_GAIN: f32 = -2.1672;
/// Fixed RT DSP audio block geometry (`64` stereo frames @ `44.1 kHz` = `1,451.25 us`).
pub const BLOCK_FRAMES: usize = 64;
/// Canonical SP-16 Triple-SSI hardware sample rate (`44,100 Hz`, PLL4 `45.1584 MHz`).
pub const SAMPLE_RATE_HZ: u32 = 44_100;
/// Canonical SP-16 sample rate as `f32`.
pub const SAMPLE_RATE_F32: f32 = SAMPLE_RATE_HZ as f32;
/// Canonical SP-16 sample rate as `f64`.
pub const SAMPLE_RATE_F64: f64 = SAMPLE_RATE_HZ as f64;

#[repr(C, align(16))]
#[derive(Copy, Clone, Debug)]
pub struct Block64Stereo {
    pub left: [f32; BLOCK_FRAMES],
    pub right: [f32; BLOCK_FRAMES],
}

impl Block64Stereo {
    #[inline]
    pub const fn silent() -> Self {
        Self {
            left: [0.0; BLOCK_FRAMES],
            right: [0.0; BLOCK_FRAMES],
        }
    }

    #[inline]
    pub fn sanitize_clamp(&mut self, limit: f32) -> usize {
        sanitize_clamp(&mut self.left, limit) + sanitize_clamp(&mut self.right, limit)
    }

    #[inline]
    pub fn scrub_non_finite(&mut self) -> usize {
        scrub_stereo_block(&mut self.left, &mut self.right)
    }

    #[inline]
    pub fn peak_abs(&self) -> f32 {
        let l = peak_abs(&self.left);
        let r = peak_abs(&self.right);
        if l >= r {
            l
        } else {
            r
        }
    }
}

impl Default for Block64Stereo {
    fn default() -> Self {
        Self::silent()
    }
}

/// Enable ARMv7 VFPv3 `FPSCR.FZ | FPSCR.DN` (`0x0300_0000`) on RT threads.
#[inline]
pub fn set_fpscr_fz_dn() -> u32 {
    neon_ffi::set_fpscr_fz_dn()
}

/// Replace `qNaN`, `sNaN`, `+/-Inf`, and subnormals with `+0.0f` and clamp to `[-limit, limit]`.
#[inline]
pub fn sanitize_clamp(buf: &mut [f32], limit: f32) -> usize {
    neon_ffi::sanitize_clamp_f32(buf, limit)
}

/// NaN-safe peak absolute amplitude across `buf`.
#[inline]
pub fn peak_abs(buf: &[f32]) -> f32 {
    neon_ffi::peak_abs_f32(buf)
}

/// Accumulate `dst[i] += src[i] * gain`.
#[inline]
pub fn mix_add_gain(dst: &mut [f32], src: &[f32], gain: f32) {
    neon_ffi::mix_add_gain_f32(dst, src, gain);
}

/// Linearly faded stereo accumulation from `gain_start` to `gain_end`.
#[inline]
pub fn mix_fade_stereo(
    dst_l: &mut [f32],
    dst_r: &mut [f32],
    src_l: &[f32],
    src_r: &[f32],
    gain_start: f32,
    gain_end: f32,
) {
    neon_ffi::mix_fade_stereo_f32(dst_l, dst_r, src_l, src_r, gain_start, gain_end);
}

/// In-place NaN-safe smooth soft clipper bounded to `[-1.0, 1.0]`.
#[inline]
pub fn soft_clip(buf: &mut [f32], drive: f32) {
    neon_ffi::soft_clip_f32(buf, drive);
}

/// Apply Prophet-6 DSF send attenuation (`0.5f`) with NaN/subnormal scrub.
#[inline]
pub fn dsf_condition_send(input: &[f32], output: &mut [f32]) {
    neon_ffi::dsf_condition_send_f32(input, output);
}

/// Apply Prophet-6 DSF return gain recovery + 180-deg invert (`-2.1672f`).
#[inline]
pub fn dsf_condition_return(input: &[f32], output: &mut [f32]) {
    neon_ffi::dsf_condition_return_f32(input, output);
}

/// Process a Direct Form II Transposed biquad filter block with NaN/subnormal scrub.
#[inline]
pub fn biquad_process(state: &mut NeonBiquad, buf: &mut [f32]) {
    neon_ffi::biquad_block_f32(state, buf);
}

/// Single-sample 4-point cubic Hermite interpolation via `sp16_neon_hermite_interp_f32`.
#[inline]
pub fn hermite_interp(y0: f32, y1: f32, y2: f32, y3: f32, t: f32) -> f32 {
    neon_ffi::hermite_interp_f32(y0, y1, y2, y3, t)
}

/// 4-point cubic Hermite fractional resampler returning `(frames_written, end_pos)`.
#[inline]
pub fn resample_hermite(src: &[f32], dst: &mut [f32], start_pos: f64, ratio: f64) -> (usize, f64) {
    neon_ffi::resample_hermite_f32(src, dst, start_pos, ratio)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::{abs_f32, sin_f32, TAU};

    fn is_strictly_clean(x: f32) -> bool {
        let exp = x.to_bits() & F32_EXP_MASK;
        if exp == F32_EXP_MASK {
            return false; // NaN or Inf
        }
        if exp == 0 && (x.to_bits() & 0x007F_FFFF) != 0 {
            return false; // subnormal
        }
        true
    }

    fn assert_block_clean(buf: &[f32]) {
        for &s in buf {
            assert!(
                is_strictly_clean(s),
                "dirty sample bits: {:#010x}",
                s.to_bits()
            );
        }
    }

    #[test]
    fn sanitize_clamp_scrubs_qnan_snan_inf_and_subnormals() {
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
            0.75,
            3.25,
        ];

        let nf = sanitize_clamp(&mut buf, 1.0);
        assert_eq!(nf, 4);
        assert_eq!(buf[0].to_bits(), 0);
        assert_eq!(buf[1].to_bits(), 0);
        assert_eq!(buf[2].to_bits(), 0);
        assert_eq!(buf[3].to_bits(), 0);
        assert_eq!(buf[4].to_bits(), 0);
        assert_eq!(buf[5], -1.0);
        assert_eq!(buf[6], 0.75);
        assert_eq!(buf[7], 1.0);
        assert_eq!(peak_abs(&buf), 1.0);
    }

    #[test]
    fn dsf_conditioning_applies_send_half_and_inverted_return_gain() {
        let input = [1.0f32, -0.5, f32::NAN, 0.25];
        let mut send = [0.0f32; 4];
        let mut ret = [0.0f32; 4];

        dsf_condition_send(&input, &mut send);
        dsf_condition_return(&input, &mut ret);

        assert!(abs_f32(send[0] - 0.5) < 1e-6);
        assert!(abs_f32(send[1] + 0.25) < 1e-6);
        assert_eq!(send[2].to_bits(), 0);
        assert!(abs_f32(send[3] - 0.125) < 1e-6);

        assert!(abs_f32(ret[0] - DSF_RETURN_GAIN) < 1e-5);
        assert!(abs_f32(ret[1] - (-0.5 * DSF_RETURN_GAIN)) < 1e-5);
        assert_eq!(ret[2].to_bits(), 0);
    }

    #[test]
    fn biquad_and_hermite_remain_finite() {
        let mut bq = NeonBiquad {
            b0: 0.5,
            b1: 0.5,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
            z1: 0.0,
            z2: 0.0,
        };
        let mut sig = [f32::NAN, 1.0, 1.0, 1.0];
        biquad_process(&mut bq, &mut sig);
        assert_block_clean(&sig);

        let src = [0.0f32, 0.25, 0.5, 0.75, 1.0];
        let mut dst = [0.0f32; 4];
        let (written, end_pos) = resample_hermite(&src, &mut dst, 0.0, 1.0);
        assert_eq!(written, 4);
        assert!((end_pos - 4.0) * (end_pos - 4.0) < 1e-12);
        assert!(abs_f32(dst[2] - 0.5) < 1e-5);

        let h = hermite_interp(0.0, 0.25, 0.5, 0.75, 0.5);
        assert!(abs_f32(h - 0.375) < 1e-5);
        assert_eq!(
            hermite_interp(f32::NAN, 0.0, 0.0, 0.0, f32::NAN).to_bits(),
            0
        );
    }

    #[test]
    fn selector_fade_is_64_sample_equal_power_click_free() {
        let mut sf = SelectorFade::new();
        assert!(!sf.is_fading());
        sf.switch_to(2);
        assert!(sf.is_fading());
        assert_eq!(sf.remaining_samples(), 64);

        let from = [1.0f32; BLOCK_FRAMES];
        let to = [0.0f32; BLOCK_FRAMES];
        let mut out = [0.0f32; BLOCK_FRAMES];

        // Verify equal-power property directly via next_gains on a clone.
        let mut probe = sf;
        let mut prev_ga = 1.0f32;
        let mut prev_gb = 0.0f32;
        for _ in 0..SELECTOR_FADE_SAMPLES {
            let (ga, gb) = probe.next_gains();
            let power = ga * ga + gb * gb;
            assert!(abs_f32(power - 1.0) < 1e-4, "power={power}");
            assert!(ga <= prev_ga + 1e-6);
            assert!(gb >= prev_gb - 1e-6);
            assert!(abs_f32(ga - prev_ga) < 0.03);
            assert!(abs_f32(gb - prev_gb) < 0.03);
            prev_ga = ga;
            prev_gb = gb;
        }
        assert!(!probe.is_fading());
        assert_eq!(probe.next_gains(), (0.0, 1.0));

        // Process stereo with NaN injection on source and confirm clean click-free output.
        let mut from_bad = from;
        from_bad[10] = f32::NAN;
        sf.process_block_mono(&from_bad, &to, &mut out);
        assert!(!sf.is_fading());
        assert_block_clean(&out);
        assert!(out[0] > 0.95);
        assert!(out[BLOCK_FRAMES - 1] < 1e-5);
    }

    #[test]
    fn equal_power_crossfade_441_samples_spans_10ms_smoothly() {
        let mut xf = EqualPowerCrossfade::new();
        assert_eq!(xf.length_samples(), 441);
        assert!(!xf.is_active());

        xf.trigger();
        assert!(xf.is_active());
        assert_eq!(xf.remaining_samples(), 441);

        let a = [1.0f32; BLOCK_FRAMES];
        let b = [1.0f32; BLOCK_FRAMES];
        let mut out_l = [0.0f32; BLOCK_FRAMES];
        let mut out_r = [0.0f32; BLOCK_FRAMES];

        let mut total_blocks = 0usize;
        let mut prev_sample = 1.0f32;
        while xf.is_active() {
            xf.process_block_stereo(&a, &a, &b, &b, &mut out_l, &mut out_r);
            assert_block_clean(&out_l);
            assert_block_clean(&out_r);
            for &s in &out_l {
                // Constant DC signal across equal-power fade peaks at sqrt(2) ~= 1.414 without clicks.
                assert!((0.99..=1.42).contains(&s));
                assert!(abs_f32(s - prev_sample) < 0.02);
                prev_sample = s;
            }
            total_blocks += 1;
        }
        // ceil(441 / 64) == 7 blocks
        assert_eq!(total_blocks, 7);
        assert_eq!(xf.remaining_samples(), 0);
    }

    #[test]
    fn svf_filter_clamps_bounds_and_attenuates_across_all_modes() {
        let mut svf = SvfFilter::new(SAMPLE_RATE_F32);
        svf.set_params(SvfMode::LowPass, 5.0, 5.0);
        assert_eq!(svf.cutoff_hz(), SVF_MIN_FREQ_HZ);
        assert_eq!(svf.resonance(), SVF_MAX_RES);

        svf.set_params(SvfMode::HighPass, 99_999.0, -1.0);
        assert_eq!(svf.cutoff_hz(), SVF_MAX_FREQ_HZ);
        assert_eq!(svf.resonance(), SVF_MIN_RES);

        // LowPass at 500 Hz must pass DC (1.0) and heavily attenuate 12 kHz sine.
        svf.set_params(SvfMode::LowPass, 500.0, 0.25);
        svf.reset();
        let mut dc_out = 0.0f32;
        for _ in 0..2048 {
            dc_out = svf.process_sample(1.0);
        }
        assert!(abs_f32(dc_out - 1.0) < 0.02, "LP DC gain={dc_out}");

        svf.reset();
        let mut hf_peak = 0.0f32;
        for n in 0..2048 {
            let s = sin_f32(TAU * 12_000.0 * (n as f32) / SAMPLE_RATE_F32);
            let y = svf.process_sample(s);
            if n > 512 {
                hf_peak = hf_peak.max(abs_f32(y));
            }
        }
        assert!(hf_peak < 0.05, "LP 12kHz leak={hf_peak}");

        // HighPass at 4 kHz must reject DC and pass 12 kHz.
        svf.set_params(SvfMode::HighPass, 4_000.0, 0.2);
        svf.reset();
        let mut hp_dc = 0.0f32;
        for _ in 0..2048 {
            hp_dc = svf.process_sample(1.0);
        }
        assert!(abs_f32(hp_dc) < 0.01, "HP DC leak={hp_dc}");

        // Stress all 4 modes at max resonance with NaN/Inf injection.
        for mode in [
            SvfMode::LowPass,
            SvfMode::HighPass,
            SvfMode::BandPass,
            SvfMode::Notch,
        ] {
            svf.set_params(mode, 18_000.0, 0.98);
            svf.reset();
            let mut block = [0.0f32; BLOCK_FRAMES];
            block[0] = f32::NAN;
            block[1] = f32::INFINITY;
            block[2] = 0.5;
            block[3] = f32::from_bits(0x0000_0001);
            svf.process_block(&mut block);
            assert_block_clean(&block);
        }
    }

    #[test]
    fn ahdsr_envelope_tracks_all_stages_accurately() {
        let mut env = AhdsrEnvelope::new(AhdsrParams::new(10, 5, 10, 0.5, 8));
        assert!(env.is_idle());
        assert_eq!(env.next_sample(), 0.0);

        env.trigger(0.8);
        assert!(!env.is_idle());
        assert_eq!(env.stage(), AhdsrStage::Attack);

        // 10 attack samples -> rises monotonically to 0.8
        let mut last = 0.0f32;
        for _ in 0..10 {
            let v = env.next_sample();
            assert!(v >= last);
            last = v;
        }
        assert!(abs_f32(last - 0.8) < 1e-5);
        assert_eq!(env.stage(), AhdsrStage::Hold);

        // 5 hold samples -> constant 0.8
        for _ in 0..5 {
            assert!(abs_f32(env.next_sample() - 0.8) < 1e-5);
        }
        assert_eq!(env.stage(), AhdsrStage::Decay);

        // 10 decay samples -> falls monotonically to 0.8 * 0.5 = 0.4
        let mut d_last = 0.8f32;
        for _ in 0..10 {
            let v = env.next_sample();
            assert!(v <= d_last + 1e-6);
            d_last = v;
        }
        assert!(abs_f32(d_last - 0.4) < 1e-5);
        assert_eq!(env.stage(), AhdsrStage::Sustain);
        assert!(abs_f32(env.next_sample() - 0.4) < 1e-5);

        // 8 release samples -> falls to 0.0 and Idle
        env.release();
        assert_eq!(env.stage(), AhdsrStage::Release);
        let mut r_last = 0.4f32;
        for _ in 0..8 {
            let v = env.next_sample();
            assert!(v <= r_last + 1e-6);
            r_last = v;
        }
        assert_eq!(r_last, 0.0);
        assert!(env.is_idle());
    }

    #[test]
    fn lfo_waveforms_bounds_rate_clamp_and_phase_sync() {
        let mut lfo = Lfo::new(SAMPLE_RATE_F32);
        lfo.set_rate_hz(0.001);
        assert_eq!(lfo.rate_hz(), LFO_MIN_RATE_HZ);
        lfo.set_rate_hz(500.0);
        assert_eq!(lfo.rate_hz(), LFO_MAX_RATE_HZ);

        for shape in [
            LfoShape::Sine,
            LfoShape::Triangle,
            LfoShape::Saw,
            LfoShape::Square,
            LfoShape::SampleHold,
        ] {
            lfo.set_shape(shape);
            lfo.set_rate_hz(10.0);
            lfo.reset();
            let mut min_v = 2.0f32;
            let mut max_v = -2.0f32;
            for _ in 0..10_000 {
                let s = lfo.next_sample();
                assert!(is_strictly_clean(s));
                assert!((-1.0..=1.0).contains(&s), "out of bipolar range: {s}");
                if s < min_v {
                    min_v = s;
                }
                if s > max_v {
                    max_v = s;
                }
            }
            assert!(min_v < -0.5, "shape {shape:?} min={min_v}");
            assert!(max_v > 0.5, "shape {shape:?} max={max_v}");
        }

        // Phase sync determinism
        lfo.set_shape(LfoShape::Saw);
        lfo.sync_phase(0.25);
        let a = lfo.next_sample();
        lfo.sync_phase(0.25);
        let b = lfo.next_sample();
        assert_eq!(a, b);
        assert!(abs_f32(a - (-0.5)) < 1e-5);
    }

    #[test]
    fn hermite_sampler_voice_modes_pitch_and_fade_out_16() {
        // Linear ramp sample of 128 frames: sample[i] = i / 128.0
        let mut sample = [0.0f32; 128];
        for (i, slot) in sample.iter_mut().enumerate() {
            *slot = (i as f32) / 128.0;
        }

        // One-shot at +12 semitones (ratio == 2.0) finishes in 64 output frames.
        let mut v = HermiteSamplerVoice::new();
        v.set_owner(RackId::from_const(3), TrackId::from_const(7));
        assert_eq!(v.owner().rack.get(), 3);
        assert_eq!(v.owner().track.get(), 7);
        v.set_pitch(12.0, 0.0);
        assert!((v.pitch_ratio() - 2.0) * (v.pitch_ratio() - 2.0) < 1e-12);
        v.trigger(sample.len(), PlaybackMode::OneShot, 1.0);
        let mut out = [0.0f32; BLOCK_FRAMES];
        let rendered = v.render_block(&sample, &mut out);
        assert_eq!(rendered, 64);
        assert!(!v.is_active());
        assert_block_clean(&out);
        assert!(abs_f32(out[10] - (20.0 / 128.0)) < 1e-4);

        // Reverse mode starts at end and counts downward.
        v.set_pitch(0.0, 0.0);
        v.trigger(sample.len(), PlaybackMode::Reverse, 1.0);
        let rendered_rev = v.render_block(&sample, &mut out);
        assert_eq!(rendered_rev, 64);
        assert!(v.is_active());
        assert!(out[0] > out[63]);

        // Loop mode runs continuously across many blocks.
        v.trigger(32, PlaybackMode::Loop, 1.0);
        for _ in 0..8 {
            let n = v.render_block(&sample[..32], &mut out);
            assert_eq!(n, BLOCK_FRAMES);
            assert!(v.is_active());
            assert_block_clean(&out);
        }

        // fade_out_16 voice-steal ramp finishes cleanly in exactly 16 samples at 0.0.
        let dc = [1.0f32; 128];
        v.trigger(dc.len(), PlaybackMode::Loop, 1.0);
        v.fade_out_16();
        assert!(v.is_fading_out());
        let mut steal_out = [0.0f32; BLOCK_FRAMES];
        let n_steal = v.render_block(&dc, &mut steal_out);
        assert_eq!(n_steal, VOICE_STEAL_FADE_SAMPLES);
        assert!(!v.is_active());
        assert!(abs_f32(steal_out[0] - (15.0 / 16.0)) < 1e-5);
        assert_eq!(steal_out[15], 0.0);
        assert_eq!(steal_out[16], 0.0);
    }

    #[test]
    fn all_seven_stock_fx_process_scrub_nan_and_sleep_deterministically() {
        let binding = FxSlotBinding::track_slot(
            RackId::from_const(1),
            TrackId::from_const(2),
            FxSlotIndex::from_const(0),
            StockFxKind::Delay,
        );
        assert_eq!(binding.kind, StockFxKind::Delay);

        for kind in StockFxKind::ALL {
            let mut fx = StockFxInstance::new(kind);
            assert_eq!(fx.kind(), kind);
            assert_eq!(fx.tail_state(), TailState::Sleeping);

            // Configure brisk parameters so tail sleep finishes fast in unit test.
            let params = match kind {
                StockFxKind::Delay => FxParams([0.05, 0.2, 0.7, 0.3, 0.1, 0.5]),
                StockFxKind::Reverb => FxParams([0.1, 0.6, 0.5, 0.5, 0.8, 0.5]),
                StockFxKind::Chorus => FxParams([0.3, 0.5, 0.2, 0.1, 0.5, 0.5]),
                StockFxKind::StereoWidth => FxParams([0.8, 0.5, 0.5, 0.2, 0.5, 1.0]),
                _ => FxParams([0.5, 0.3, 0.1, 0.5, 0.5, 1.0]),
            };
            fx.set_params(params);

            // 1. Sleeping FX must still scrub NaN/Inf/subnormals without letting them escape.
            let mut dirty_l = [0.0f32; BLOCK_FRAMES];
            let mut dirty_r = [0.0f32; BLOCK_FRAMES];
            dirty_l[0] = f32::NAN;
            dirty_l[1] = f32::INFINITY;
            dirty_r[2] = f32::NEG_INFINITY;
            dirty_r[3] = f32::from_bits(0x0000_0001);
            fx.process_block(&mut dirty_l, &mut dirty_r);
            assert_block_clean(&dirty_l);
            assert_block_clean(&dirty_r);
            assert_eq!(fx.tail_state(), TailState::Sleeping);

            // 2. Feed an active stereo test signal + embedded NaN and verify Active state & clean output.
            let mut left = [0.0f32; BLOCK_FRAMES];
            let mut right = [0.0f32; BLOCK_FRAMES];
            for i in 0..BLOCK_FRAMES {
                left[i] = 0.5 * sin_f32(TAU * 440.0 * (i as f32) / SAMPLE_RATE_F32);
                right[i] = 0.35 * sin_f32(TAU * 660.0 * (i as f32) / SAMPLE_RATE_F32);
            }
            left[7] = f32::NAN;
            right[9] = f32::INFINITY;
            fx.process_block(&mut left, &mut right);
            assert_block_clean(&left);
            assert_block_clean(&right);
            assert_eq!(fx.tail_state(), TailState::Active);
            assert!(peak_abs(&left) > 1e-3 || peak_abs(&right) > 1e-3);

            // 3. Feed silent blocks until the FX deterministically transitions to Sleeping.
            let mut blocks = 0u32;
            let mut saw_echo_energy = false;
            while !fx.tail_state().is_sleeping() && blocks < 6_000 {
                let mut sl = [0.0f32; BLOCK_FRAMES];
                let mut sr = [0.0f32; BLOCK_FRAMES];
                fx.process_block(&mut sl, &mut sr);
                assert_block_clean(&sl);
                assert_block_clean(&sr);
                if peak_abs(&sl) > 1e-4 || peak_abs(&sr) > 1e-4 {
                    saw_echo_energy = true;
                }
                blocks += 1;
            }
            assert_eq!(
                fx.tail_state(),
                TailState::Sleeping,
                "FX {kind:?} did not sleep within {blocks} blocks"
            );

            // Delay and Reverb MUST emit non-zero tail energy during silent input blocks.
            if matches!(kind, StockFxKind::Delay | StockFxKind::Reverb) {
                assert!(saw_echo_energy, "FX {kind:?} produced no tail energy");
            }
        }
    }

    #[test]
    fn stereo_width_mono_collapse_and_wide_expansion() {
        let mut sw = StockStereoWidthFx::new_44k1();
        // K1=0.0 => width=0.0 (pure mono), K2=0.5 (mid 1.0), K3=0.5 (side 1.0), K5=0.5 (center), K6=1.0 (wet)
        sw.set_params(FxParams([0.0, 0.5, 0.5, 0.0, 0.5, 1.0]));
        let mut left = [0.8f32; BLOCK_FRAMES];
        let mut right = [-0.2f32; BLOCK_FRAMES];
        sw.process_block(&mut left, &mut right);
        for i in 0..BLOCK_FRAMES {
            // mid = (0.8 + -0.2) * 0.5 = 0.3 on both L and R
            assert!(abs_f32(left[i] - 0.3) < 1e-5);
            assert!(abs_f32(right[i] - 0.3) < 1e-5);
        }

        // K1=1.0 => width=2.0 (2x side expansion)
        sw.set_params(FxParams([1.0, 0.5, 0.5, 0.0, 0.5, 1.0]));
        let mut left2 = [0.8f32; BLOCK_FRAMES];
        let mut right2 = [-0.2f32; BLOCK_FRAMES];
        sw.process_block(&mut left2, &mut right2);
        // mid = 0.3, side = 0.5 * 2.0 = 1.0 => L = 1.3, R = -0.7
        assert!(abs_f32(left2[0] - 1.3) < 1e-5);
        assert!(abs_f32(right2[0] - (-0.7)) < 1e-5);
    }

    #[test]
    fn drive_bitcrusher_and_chorus_produce_expected_dsp_transforms() {
        // Drive saturates loud input cleanly without blowing up past output gain.
        let mut drive = StockDriveFx::new_44k1();
        drive.set_params(FxParams([1.0, 1.0, 0.0, 2.0 / 3.0, 0.0, 1.0]));
        let mut dl = [4.0f32; BLOCK_FRAMES];
        let mut dr = [-4.0f32; BLOCK_FRAMES];
        drive.process_block(&mut dl, &mut dr);
        assert_block_clean(&dl);
        assert_block_clean(&dr);
        assert!(peak_abs(&dl) <= 1.05 && dl[BLOCK_FRAMES - 1] > 0.8);
        assert!(dr[BLOCK_FRAMES - 1] < -0.8);

        // Bitcrusher at 32x downsample holds constant steps across adjacent frames.
        let mut bc = StockBitcrusherFx::new_44k1();
        bc.set_params(FxParams([0.9, 1.0, 0.0, 1.0, 2.0 / 3.0, 1.0]));
        let mut bl = [0.0f32; BLOCK_FRAMES];
        let mut br = [0.0f32; BLOCK_FRAMES];
        for i in 0..BLOCK_FRAMES {
            let v = sin_f32(TAU * 440.0 * (i as f32) / SAMPLE_RATE_F32);
            bl[i] = v;
            br[i] = v;
        }
        bc.process_block(&mut bl, &mut br);
        assert_block_clean(&bl);
        // Between decimation holds (samples 4..20), staircase steps flatten slope dramatically.
        let mut flat_steps = 0usize;
        for i in 2..BLOCK_FRAMES {
            if abs_f32(bl[i] - bl[i - 1]) < 0.02 {
                flat_steps += 1;
            }
        }
        assert!(
            flat_steps > 30,
            "expected staircase holds, got {flat_steps}"
        );

        // Chorus produces decorrelated L/R output from identical mono input due to quadrature LFOs.
        let mut ch = StockChorusFx::new_44k1();
        ch.set_params(FxParams([0.4, 0.8, 0.3, 0.0, 0.5, 1.0]));
        let mut max_lr_diff = 0.0f32;
        for blk in 0..16 {
            let mut cl = [0.0f32; BLOCK_FRAMES];
            let mut cr = [0.0f32; BLOCK_FRAMES];
            for i in 0..BLOCK_FRAMES {
                let n = (blk * BLOCK_FRAMES + i) as f32;
                let s = 0.5 * sin_f32(TAU * 330.0 * n / SAMPLE_RATE_F32);
                cl[i] = s;
                cr[i] = s;
            }
            ch.process_block(&mut cl, &mut cr);
            assert_block_clean(&cl);
            assert_block_clean(&cr);
            for i in 0..BLOCK_FRAMES {
                max_lr_diff = max_lr_diff.max(abs_f32(cl[i] - cr[i]));
            }
        }
        assert!(
            max_lr_diff > 0.05,
            "expected quadrature stereo spread, got max_lr_diff={max_lr_diff}"
        );
    }
}
