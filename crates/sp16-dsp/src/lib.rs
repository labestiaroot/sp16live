#![no_std]
#![deny(unsafe_code)]

pub mod analysis;
pub mod crossfade;
pub mod envelope;
pub mod flagship_fx;
pub mod fx;
pub mod fx_visual;
pub mod lfo;
pub mod math;
pub mod mod_matrix;
#[cfg(test)]
mod neon;
mod neon_ffi;
pub mod prophet6;
pub mod sampler;
pub mod stretch;
pub mod studio_fx;
pub mod svf;
pub mod wave_edit;
pub mod xy_fx;
pub use xy_fx::XyFxProcessor;

pub use analysis::{
    compute_overview_peaks, compute_overview_peaks_range, snap_to_zero_crossing, BeatTracker,
    BeatTrackerGrid, BeatTrackerState, BpmDetector, BpmEstimate, OnsetEnvelope, WaveformPeak,
    BPM_DETECT_MAX, BPM_DETECT_MIN, BPM_MAX_ONSET_FRAMES, ONSET_HOP_SAMPLES, ONSET_WIN_SAMPLES,
};
pub use crossfade::{
    EqualPowerCrossfade, SelectorFade, FX_REORDER_XFADE_SAMPLES, SELECTOR_FADE_SAMPLES,
};
pub use envelope::{AhdsrEnvelope, AhdsrParams, AhdsrStage};
pub use flagship_fx::{
    AutoFilterFx, BeatRepeatFx, FlangerFx, MasterLimiterFx, PhaserFx, UtilityFx, VintagePitchFx,
    BEAT_REPEAT_INLINE_MAX_SLICE, BEAT_REPEAT_RING_LEN, FLANGER_RING_LEN,
    LIMITER_LOOKAHEAD_SAMPLES, LIMITER_RING_LEN, PHASER_STAGES, VINTAGE_PITCH_RING_LEN,
};
pub use fx::{
    CrusherFilterPos, FxParams, FxProcessor, FxSlotBinding, StockBitcrusherFx, StockChorusFx,
    StockCompDetectorMode, StockCompFx, StockDelayFx, StockDriveFx, StockEq2Fx, StockFilterFx,
    StockFxInstance, StockFxKind, StockLofiFx, StockReverbFx, StockStereoWidthFx, TailState,
    CHORUS_RING_LEN, DELAY_RING_LEN, SILENCE_THRESHOLD_LINEAR, STOCK_REVERB_PREDELAY_LEN,
};
pub use fx_visual::{
    biquad_mag_db, eval_eq_curve_64, eval_reverb_decay_32, eval_svf_curve_64, walsh_hadamard_8,
    DelayBuffer, DelayMode, FilterSlope, FxVisualSnapshot, TempoDivision, DELAY_4S_LEN,
    DELAY_DIGITAL_XFADE_SAMPLES, DELAY_MAX_MS, FX_VISUAL_BINS, FX_VISUAL_CURVE_POINTS,
};
pub use lfo::{Lfo, LfoMode, LfoShape, LFO_DEFAULT_SMOOTH_HZ, LFO_MAX_RATE_HZ, LFO_MIN_RATE_HZ};
pub use math::{
    atan2_f32, db_to_linear, equal_power_gains, linear_to_db, scrub_f32, scrub_non_finite_block,
    scrub_stereo_block, semitones_to_ratio, wrap_pi_f32, F32_ABS_MASK, F32_EXP_MASK,
};
pub use mod_matrix::{
    ModDest, ModEvalOutput, ModMatrixGrid, ModSlot, ModSlotKind, ModSource, ModSourcesInput,
    TrackModMatrix, MOD_FX_PARAM_COUNT, MOD_SLOTS_PER_TRACK,
};
pub use neon_ffi::NeonBiquad;
pub use prophet6::{
    is_valid_inverted_return, prepare_send_block, prepare_send_block_in_place,
    recover_return_block, recover_return_block_in_place, signed_ping_correlation,
    Prophet6HandoffFade, P6_HANDOFF_SAMPLES, P6_LAG_SAMPLES, P6_RETURN_GAIN, P6_SEND_GAIN,
};
pub use sampler::{
    HermiteSamplerVoice, PlaybackMode, SamplerQuality, VoiceOwner, LOOP_SEAM_XFADE_FRAMES,
    VOICE_STEAL_FADE_SAMPLES,
};
pub use sp16_core::{FxSlotId, FxSlotTarget, RackId, SendBusId, SoundTarget, TrackId};
pub use stretch::{
    fft_1024_in_place, PvocStretcher, ScratchScrubber, WsolaStretcher, PVOC_BINS, PVOC_FFT_SIZE,
    PVOC_SYNTH_HOP, SCRATCH_DIR_XFADE_FRAMES, STRETCH_MAX_RATIO, STRETCH_MIN_RATIO,
    WSOLA_SEARCH_DELTA, WSOLA_SYNTH_HOP, WSOLA_WIN_SIZE,
};
pub use studio_fx::{
    compute_spectrum_32, CompDetectorMode, DuckerMode, EqBandKind, EqBandParams, ReverbAlgo,
    SaturatorMode, SidechainCycleError, SidechainEdge, SidechainGraph, SidechainNode,
    SidechainTapPoint, StudioCompFx, StudioDuckerFx, StudioEqFx, StudioFxInstance, StudioFxKind,
    StudioMultiDelayFx, StudioMultiReverbFx, StudioSaturatorFx, COMP_DEFAULT_HYSTERESIS_DB,
    COMP_LOOKAHEAD_SAMPLES, COMP_RMS_WIN_SAMPLES, MAX_SIDECHAIN_SOURCES_PER_NODE,
    SIDECHAIN_NODE_COUNT, STUDIO_DELAY_RING_LEN, STUDIO_REVERB_PREDELAY_LEN,
};
pub use svf::{SvfFilter, SvfMode, SVF_MAX_FREQ_HZ, SVF_MAX_RES, SVF_MIN_FREQ_HZ, SVF_MIN_RES};
pub use wave_edit::{
    wave_auto_slice_transients, wave_fade_in_out, wave_normalize_peak, wave_normalize_peak_to,
    wave_resample_scale, wave_reverse_in_place, wave_trim_in_place, wave_trim_range, FadeCurve,
    ResampleQuality, WAVE_MAX_AUTO_SLICES, WAVE_NORMALIZE_TARGET_PEAK,
};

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

/// Process a stereo pair of buffers in-place through 2 parallel DF2T biquads using
/// ARMv7 NEON 2-lane SIMD (with exact C11 scalar fallback).
#[inline]
pub fn biquad_process_stereo(
    st_l: &mut NeonBiquad,
    st_r: &mut NeonBiquad,
    buf_l: &mut [f32],
    buf_r: &mut [f32],
) {
    neon_ffi::biquad_stereo_block_f32(st_l, st_r, buf_l, buf_r);
}

/// Process 4 independent buffers in-place through 4 parallel DF2T biquads using
/// ARMv7 NEON 4-lane SIMD (with exact C11 scalar fallback).
#[inline]
pub fn biquad_process_quad(
    states: &mut [NeonBiquad; 4],
    ch0: &mut [f32],
    ch1: &mut [f32],
    ch2: &mut [f32],
    ch3: &mut [f32],
) {
    neon_ffi::biquad_quad_block_f32(states, ch0, ch1, ch2, ch3);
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

/// Block-level 4-point cubic Hermite resampler (supports bidirectional positive/negative ratio)
/// using ARMv7 NEON 4-wide SIMD (with exact C11 scalar fallback).
#[inline]
pub fn resample_hermite_block(
    src: &[f32],
    dst: &mut [f32],
    start_pos: f64,
    ratio: f64,
) -> (usize, f64) {
    neon_ffi::resample_hermite_block_f32(src, dst, start_pos, ratio)
}

/// Block-level 16-tap Kaiser-windowed (`beta=6.5`) polyphase sinc16 resampler (supports
/// bidirectional positive/negative ratio) using ARMv7 NEON 4x4 vector dot-product SIMD.
#[inline]
pub fn resample_sinc16_block(
    src: &[f32],
    dst: &mut [f32],
    start_pos: f64,
    ratio: f64,
) -> (usize, f64) {
    neon_ffi::resample_sinc16_block_f32(src, dst, start_pos, ratio)
}

#[cfg(test)]
mod tests {
    #[test]
    fn sidechain_tap_point_prefader_vs_postfader_selects_distinct_source() {
        let mut graph = SidechainGraph::new();
        let src = SidechainNode::Track {
            rack: RackId::from_const(0),
            track: TrackId::from_const(0),
        };
        let dst = SidechainNode::Track {
            rack: RackId::from_const(0),
            track: TrackId::from_const(1),
        };
        let _ = graph.connect_tap(src, dst, SidechainTapPoint::PreFader);
        assert_eq!(graph.tap_for(src, dst), SidechainTapPoint::PreFader);
        let _ = graph.connect_tap(src, dst, SidechainTapPoint::PostInsert);
        assert_eq!(graph.tap_for(src, dst), SidechainTapPoint::PostInsert);
        let _ = graph.connect_tap(src, dst, SidechainTapPoint::PostFader);
        assert_eq!(graph.tap_for(src, dst), SidechainTapPoint::PostFader);
    }

    #[test]
    fn mod_matrix_supports_pitchbend_motion_ribbon_and_override() {
        let mut m = TrackModMatrix::new();
        assert!(m.set_slot(0, ModSource::PitchBend, ModDest::Pitch, 1.0, true));
        let out = m.evaluate(&ModSourcesInput {
            pitch_bend: 0.5,
            ..ModSourcesInput::ZERO
        });
        assert!((out.pitch - 0.5).abs() < 1e-6);

        let mut m2 = TrackModMatrix::new();
        assert!(m2.set_slot(0, ModSource::Motion, ModDest::Cutoff, 0.25, true));
        assert!(m2.set_slot(1, ModSource::Ribbon, ModDest::Level, -0.5, true));
        let out2 = m2.evaluate(&ModSourcesInput {
            motion: 1.0,
            ribbon: 1.0,
            ..ModSourcesInput::ZERO
        });
        assert!((out2.cutoff - 0.25).abs() < 1e-6);
        assert!((out2.level + 0.5).abs() < 1e-6);

        let mut m3 = TrackModMatrix::new();
        m3.set_slot_with_kind(
            0,
            ModSource::Lfo1,
            ModDest::Pan,
            0.5,
            true,
            ModSlotKind::Override,
        );
        let out3 = m3.evaluate(&ModSourcesInput {
            lfo1: 1.0,
            ribbon: -1.0,
            ..ModSourcesInput::ZERO
        });
        assert!((out3.pan - 0.5).abs() < 1e-6);
        let _ = ModSlotKind::Override;
    }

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
    fn dsf_conditioning_scrubs_post_multiply_overflow_to_zero() {
        let input = [f32::MAX, -f32::MAX, f32::MAX, -f32::MAX];
        let mut send = [f32::NAN; 4];
        let mut ret = [f32::NAN; 4];

        dsf_condition_send(&input, &mut send);
        dsf_condition_return(&input, &mut ret);

        for &v in &send {
            assert!(v.is_finite());
            assert!((v.to_bits() & F32_EXP_MASK) != F32_EXP_MASK);
        }
        for &v in &ret {
            assert!(v.is_finite());
            assert_eq!(v.to_bits(), 0);
        }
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
                StockFxKind::Flanger => FxParams([0.2, 0.75, 0.2, 0.6, 0.5, 0.5]),
                StockFxKind::VintagePitch => FxParams([0.65, 0.5, 0.2, 0.3, 0.4, 0.5]),
                StockFxKind::MasterLimiter => FxParams([0.1, 0.9, 0.1, 0.2, 1.0, 0.5]),
                StockFxKind::BeatRepeat => FxParams([0.0, 0.2, 0.8, 0.1, 0.1, 0.5]),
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

            // 2. Feed 2 active stereo blocks (128 frames) + embedded NaN and verify Active state & clean output.
            // MasterLimiter latency-aligns dry/wet through its 88-sample look-ahead (> BLOCK_FRAMES).
            let mut peak_across_blocks = 0.0f32;
            for block in 0..2 {
                let mut left = [0.0f32; BLOCK_FRAMES];
                let mut right = [0.0f32; BLOCK_FRAMES];
                for i in 0..BLOCK_FRAMES {
                    let frame = (block * BLOCK_FRAMES + i) as f32;
                    left[i] = 0.5 * sin_f32(TAU * 440.0 * frame / SAMPLE_RATE_F32);
                    right[i] = 0.35 * sin_f32(TAU * 660.0 * frame / SAMPLE_RATE_F32);
                }
                if block == 0 {
                    left[7] = f32::NAN;
                    right[9] = f32::INFINITY;
                }
                fx.process_block(&mut left, &mut right);
                assert_block_clean(&left);
                assert_block_clean(&right);
                assert_eq!(fx.tail_state(), TailState::Active);
                peak_across_blocks = peak_across_blocks
                    .max(peak_abs(&left))
                    .max(peak_abs(&right));
            }
            assert!(peak_across_blocks > 1e-3);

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

    #[test]
    fn studio_eq_biquad_response_and_32_bin_fft_spectrum() {
        // Silence -> all 32 FFT bins must be 0.0 and strictly clean.
        let silence = [0.0f32; 64];
        let spec_zero = compute_spectrum_32(&silence);
        assert_block_clean(&spec_zero);
        for &b in &spec_zero {
            assert_eq!(b, 0.0);
        }

        // Pure cosine at bin k = 8 should peak sharply at bin 8 (> 0.95).
        let mut tone = [0.0f32; 64];
        for (n, s) in tone.iter_mut().enumerate() {
            *s = crate::math::cos_f32(TAU * 8.0 * (n as f32) / 64.0);
        }
        let spec = StudioEqFx::compute_spectrum_32(&tone);
        assert_block_clean(&spec);
        assert!(spec[8] > 0.95, "expected bin 8 peak, got {}", spec[8]);
        assert!(spec[0] < 0.25);
        assert!(spec[24] < 0.25);

        // NaN/Inf/subnormal injection must stay clean and within [0.0, 1.0].
        let mut dirty = tone;
        dirty[0] = f32::NAN;
        dirty[3] = f32::INFINITY;
        dirty[7] = f32::NEG_INFINITY;
        dirty[11] = f32::from_bits(0x0000_0001);
        let spec_dirty = compute_spectrum_32(&dirty);
        assert_block_clean(&spec_dirty);
        for &b in &spec_dirty {
            assert!((0.0..=1.0).contains(&b));
        }

        // StudioEqFx: LowShelf +12 dB boosts 100 Hz; HighShelf -12 dB attenuates 12 kHz.
        let mut eq = StudioEqFx::new_44k1();
        assert!(eq.set_band(0, 150.0, 12.0, 0.707));
        assert!(eq.set_band(3, 6_000.0, -12.0, 0.707));
        assert!(!eq.set_band(4, 1_000.0, 0.0, 1.0));

        let mut low_out_peak = 0.0f32;
        let mut high_out_peak = 0.0f32;
        for blk in 0..16 {
            let mut l = [0.0f32; BLOCK_FRAMES];
            let mut r = [0.0f32; BLOCK_FRAMES];
            for i in 0..BLOCK_FRAMES {
                let n = (blk * BLOCK_FRAMES + i) as f32;
                let s = 0.25 * sin_f32(TAU * 80.0 * n / SAMPLE_RATE_F32);
                l[i] = s;
                r[i] = s;
            }
            eq.process_block(&mut l, &mut r);
            assert_block_clean(&l);
            if blk >= 8 {
                low_out_peak = low_out_peak.max(peak_abs(&l));
            }
        }
        assert!(
            low_out_peak > 0.60,
            "expected +12 dB LowShelf boost on 80 Hz (in=0.25), got {low_out_peak}"
        );

        eq.reset();
        for blk in 0..16 {
            let mut l = [0.0f32; BLOCK_FRAMES];
            let mut r = [0.0f32; BLOCK_FRAMES];
            for i in 0..BLOCK_FRAMES {
                let n = (blk * BLOCK_FRAMES + i) as f32;
                let s = 0.5 * sin_f32(TAU * 12_000.0 * n / SAMPLE_RATE_F32);
                l[i] = s;
                r[i] = s;
            }
            eq.process_block(&mut l, &mut r);
            assert_block_clean(&l);
            if blk >= 8 {
                high_out_peak = high_out_peak.max(peak_abs(&l));
            }
        }
        assert!(
            high_out_peak < 0.20,
            "expected -12 dB HighShelf cut on 12 kHz (in=0.5), got {high_out_peak}"
        );
    }

    #[test]
    fn studio_comp_compresses_meters_gr_and_supports_external_sidechain() {
        let mut comp = StudioCompFx::new_44k1();
        comp.set_detector_mode(CompDetectorMode::Peak);
        comp.set_threshold_db(-18.0);
        comp.set_ratio(6.0);
        comp.set_attack_ms(1.0);
        comp.set_release_ms(50.0);
        comp.set_knee_db(4.0);
        comp.set_makeup_db(0.0);
        comp.set_mix(1.0);

        // Quiet signal below threshold -> zero gain reduction.
        let mut ql = [0.02f32; BLOCK_FRAMES];
        let mut qr = [0.02f32; BLOCK_FRAMES];
        comp.process_block(&mut ql, &mut qr);
        assert_eq!(comp.gain_reduction_db(), 0.0);
        assert!(abs_f32(ql[BLOCK_FRAMES - 1] - 0.02) < 1e-4);

        // Loud external sidechain key ducks a quiet carrier signal strongly.
        let sc_loud = [0.95f32; BLOCK_FRAMES];
        let mut last_carrier_l = 0.1f32;
        for _ in 0..10 {
            let mut carrier_l = [0.1f32; BLOCK_FRAMES];
            let mut carrier_r = [0.1f32; BLOCK_FRAMES];
            comp.process_block_sidechain(&mut carrier_l, &mut carrier_r, &sc_loud, &sc_loud);
            assert_block_clean(&carrier_l);
            assert_block_clean(&carrier_r);
            last_carrier_l = carrier_l[BLOCK_FRAMES - 1];
        }
        assert!(
            comp.gain_reduction_db() > 10.0,
            "expected >10 dB GR, got {}",
            comp.gain_reduction_db()
        );
        assert!(
            last_carrier_l < 0.035,
            "expected sidechain ducking on carrier, got {last_carrier_l}"
        );

        // StudioDuckerFx: Sidechain mode ducks on loud key and BeatSync mode dips at downbeat.
        let mut ducker = StudioDuckerFx::new_44k1();
        ducker.set_mode(DuckerMode::Sidechain);
        ducker.set_depth(0.9);
        ducker.set_threshold_db(-24.0);
        for _ in 0..8 {
            let mut dl = [0.5f32; BLOCK_FRAMES];
            let mut dr = [0.5f32; BLOCK_FRAMES];
            ducker.process_block_sidechain(&mut dl, &mut dr, &sc_loud, &sc_loud);
            assert_block_clean(&dl);
            assert_block_clean(&dr);
        }
        assert!(
            ducker.current_gain() < 0.35 && ducker.gain_reduction_db() > 9.0,
            "expected strong sidechain duck, gain={}, gr={}",
            ducker.current_gain(),
            ducker.gain_reduction_db()
        );

        ducker.reset();
        ducker.set_mode(DuckerMode::BeatSync);
        ducker.set_bpm(120.0);
        ducker.set_division(1.0);
        ducker.sync_beat_phase(0.02);
        for _ in 0..6 {
            let mut bl = [0.5f32; BLOCK_FRAMES];
            let mut br = [0.5f32; BLOCK_FRAMES];
            ducker.process_block(&mut bl, &mut br);
            assert_block_clean(&bl);
        }
        assert!(
            ducker.current_gain() < 0.5,
            "expected beat-synced downbeat dip, gain={}",
            ducker.current_gain()
        );
    }

    #[test]
    fn sidechain_graph_rejects_self_loops_and_multi_hop_cycles_atomically() {
        let mut graph = SidechainGraph::new();
        let r0 = SidechainNode::Rack(RackId::from_const(0));
        let r1 = SidechainNode::Rack(RackId::from_const(1));
        let r2 = SidechainNode::Rack(RackId::from_const(2));
        let t00 = SidechainNode::Track {
            rack: RackId::from_const(0),
            track: TrackId::from_const(0),
        };
        let t01 = SidechainNode::Track {
            rack: RackId::from_const(0),
            track: TrackId::from_const(1),
        };
        let send_a = SidechainNode::Send(SendBusId::from_const(0));

        // Self-loop rejected deterministically.
        assert_eq!(
            graph.connect(t00, t00),
            Err(SidechainCycleError::SelfLoop(t00))
        );
        assert_eq!(graph.edge_count(), 0);

        // Valid multi-rack chain R0 -> R1 -> R2 and Track/Send/Master fan-out.
        assert_eq!(graph.connect(r0, r1), Ok(()));
        assert_eq!(graph.connect(r1, r2), Ok(()));
        assert_eq!(graph.connect(t00, t01), Ok(()));
        assert_eq!(graph.connect(t01, send_a), Ok(()));
        assert_eq!(graph.connect(send_a, SidechainNode::Master), Ok(()));
        assert_eq!(graph.edge_count(), 5);
        assert!(graph.is_acyclic());

        // Multi-hop cycle R2 -> R0 must be rejected without mutating existing graph (INV-V3-15).
        assert_eq!(
            graph.connect(r2, r0),
            Err(SidechainCycleError::CycleDetected { src: r2, dst: r0 })
        );
        assert_eq!(graph.edge_count(), 5);
        assert!(!graph.has_edge(r2, r0));
        assert!(graph.has_edge(r0, r1));
        assert!(graph.has_edge(r1, r2));
        assert!(graph.is_acyclic());

        // Direct 2-hop cycle Master -> t00 rejected.
        assert_eq!(
            graph.connect(SidechainNode::Master, t00),
            Err(SidechainCycleError::CycleDetected {
                src: SidechainNode::Master,
                dst: t00
            })
        );

        // Removing r1 -> r2 breaks the chain so r2 -> r0 is now safely acyclic.
        assert!(graph.disconnect(r1, r2));
        assert_eq!(graph.connect(r2, r0), Ok(()));
        assert!(graph.is_acyclic());
    }

    #[test]
    fn sidechain_graph_rejects_17th_incoming_source_deterministically() {
        let mut graph = SidechainGraph::new();
        let dst = SidechainNode::Rack(RackId::from_const(2));
        let mut sources = [SidechainNode::Master; MAX_SIDECHAIN_SOURCES_PER_NODE + 1];
        for (t, slot) in sources.iter_mut().enumerate().take(16) {
            *slot = SidechainNode::Track {
                rack: RackId::from_const(0),
                track: TrackId::clamped(t as u8),
            };
        }
        sources[16] = SidechainNode::Track {
            rack: RackId::from_const(1),
            track: TrackId::from_const(0),
        };

        for &src in sources.iter().take(MAX_SIDECHAIN_SOURCES_PER_NODE) {
            assert_eq!(graph.connect(src, dst), Ok(()));
        }
        assert_eq!(graph.edge_count(), MAX_SIDECHAIN_SOURCES_PER_NODE);

        // 17th incoming edge MUST return a deterministic error, not silently truncate.
        let seventeenth = sources[MAX_SIDECHAIN_SOURCES_PER_NODE];
        assert_eq!(
            graph.connect(seventeenth, dst),
            Err(SidechainCycleError::TooManySources(dst))
        );
        assert_eq!(graph.edge_count(), MAX_SIDECHAIN_SOURCES_PER_NODE);
        assert!(!graph.has_edge(seventeenth, dst));
        assert!(graph.is_acyclic());
    }

    #[test]
    fn all_six_studio_fx_process_scrub_nan_and_sleep_deterministically() {
        for kind in StudioFxKind::ALL {
            let mut fx = StudioFxInstance::new(kind);
            assert_eq!(fx.kind(), kind);
            assert_eq!(fx.tail_state(), TailState::Sleeping);

            let params = match kind {
                StudioFxKind::MultiDelay => FxParams([0.05, 0.25, 0.7, 0.7, 0.15, 0.5]),
                StudioFxKind::MultiReverb => FxParams([0.1, 0.05, 0.6, 0.4, 0.5, 0.5]),
                StudioFxKind::Ducker => FxParams([0.8, 0.2, 0.2, 0.4, 0.0, 1.0]),
                _ => FxParams([0.6, 0.4, 0.5, 0.5, 0.5, 1.0]),
            };
            fx.set_params(params);

            // Sleeping scrub check.
            let mut dirty_l = [0.0f32; BLOCK_FRAMES];
            let mut dirty_r = [0.0f32; BLOCK_FRAMES];
            dirty_l[0] = f32::NAN;
            dirty_l[2] = f32::INFINITY;
            dirty_r[4] = f32::NEG_INFINITY;
            dirty_r[6] = f32::from_bits(0x0000_0001);
            fx.process_block(&mut dirty_l, &mut dirty_r);
            assert_block_clean(&dirty_l);
            assert_block_clean(&dirty_r);
            assert_eq!(fx.tail_state(), TailState::Sleeping);

            // Active block with injected NaN/Inf.
            let mut left = [0.0f32; BLOCK_FRAMES];
            let mut right = [0.0f32; BLOCK_FRAMES];
            for i in 0..BLOCK_FRAMES {
                left[i] = 0.5 * sin_f32(TAU * 440.0 * (i as f32) / SAMPLE_RATE_F32);
                right[i] = 0.35 * sin_f32(TAU * 660.0 * (i as f32) / SAMPLE_RATE_F32);
            }
            left[5] = f32::NAN;
            right[11] = f32::INFINITY;
            fx.process_block(&mut left, &mut right);
            assert_block_clean(&left);
            assert_block_clean(&right);
            assert_eq!(fx.tail_state(), TailState::Active);

            // Drain to deterministic Sleeping state.
            let mut blocks = 0u32;
            let mut saw_tail = false;
            while !fx.tail_state().is_sleeping() && blocks < 6_000 {
                let mut sl = [0.0f32; BLOCK_FRAMES];
                let mut sr = [0.0f32; BLOCK_FRAMES];
                fx.process_block(&mut sl, &mut sr);
                assert_block_clean(&sl);
                assert_block_clean(&sr);
                if peak_abs(&sl) > 1e-4 || peak_abs(&sr) > 1e-4 {
                    saw_tail = true;
                }
                blocks += 1;
            }
            assert_eq!(
                fx.tail_state(),
                TailState::Sleeping,
                "Studio FX {kind:?} failed to sleep in {blocks} blocks"
            );
            if matches!(kind, StudioFxKind::MultiDelay | StudioFxKind::MultiReverb) {
                assert!(saw_tail, "Studio FX {kind:?} emitted no tail energy");
            }
        }

        // Saturator Foldback/Tube/Tape stay cleanly bounded even on huge +/- 50.0 drive input.
        let mut sat = StudioSaturatorFx::new_44k1();
        for mode in [
            SaturatorMode::Tape,
            SaturatorMode::Tube,
            SaturatorMode::Foldback,
        ] {
            sat.set_mode(mode);
            sat.reset();
            let mut l = [50.0f32; BLOCK_FRAMES];
            let mut r = [-50.0f32; BLOCK_FRAMES];
            l[3] = f32::NAN;
            sat.process_block(&mut l, &mut r);
            assert_block_clean(&l);
            assert_block_clean(&r);
            assert!(peak_abs(&l) <= 2.5);
            assert!(peak_abs(&r) <= 2.5);
        }
    }

    #[test]
    fn mod_matrix_sparse_active_mask_bipolar_clamp_and_2d_isolation() {
        let mut grid = ModMatrixGrid::new();
        let r0 = RackId::from_const(0);
        let r3 = RackId::from_const(3);
        let t0 = TrackId::from_const(0);
        let t7 = TrackId::from_const(7);

        // Empty track returns zero immediately.
        assert_eq!(grid.active_mask(r3, t7), 0);
        let inputs = ModSourcesInput {
            lfo1: 0.5,
            lfo2: -1.0,
            ahdsr: 0.8,
            velocity: 1.0,
            touch_strip: 0.25,
            macro1: 1.0,
            macro2: f32::NAN,
            macro3: 0.0,
            pitch_bend: 0.0,
            motion: 0.0,
            ribbon: 0.0,
        };
        assert_eq!(grid.evaluate_track(r3, t7, &inputs), ModEvalOutput::ZERO);

        // Configure sparse slots on (R03, T07), including out-of-range depth clamping and NaN depth.
        assert!(grid.set_slot(r3, t7, 1, ModSource::Lfo1, ModDest::Cutoff, 2.5, true));
        assert!(grid.set_slot(r3, t7, 5, ModSource::Lfo2, ModDest::Pitch, -0.5, true));
        assert!(grid.set_slot(
            r3,
            t7,
            12,
            ModSource::Macro1,
            ModDest::FxParam(4),
            0.75,
            true
        ));
        // NaN depth -> clamped to 0.0 -> inactive bit!
        assert!(grid.set_slot(r3, t7, 2, ModSource::Macro2, ModDest::Level, f32::NAN, true));
        // Disabled slot -> inactive bit!
        assert!(grid.set_slot(r3, t7, 3, ModSource::Velocity, ModDest::Pan, 0.9, false));

        let expected_mask = (1u16 << 1) | (1u16 << 5) | (1u16 << 12);
        assert_eq!(grid.active_mask(r3, t7), expected_mask);
        assert_eq!(grid.active_mask(r0, t0), 0);
        assert_eq!(grid.total_active_slots(), 3);

        let out = grid.evaluate_track(r3, t7, &inputs);
        // slot 1: lfo1(0.5) * clamped_depth(1.0) = 0.5
        assert!(abs_f32(out.cutoff - 0.5) < 1e-6);
        // slot 5: lfo2(-1.0) * depth(-0.5) = +0.5
        assert!(abs_f32(out.pitch - 0.5) < 1e-6);
        // slot 12: macro1(1.0) * 0.75 = 0.75
        assert!(abs_f32(out.get(ModDest::FxParam(4)) - 0.75) < 1e-6);
        // Untouched destinations stay 0.0
        assert_eq!(out.level, 0.0);
        assert_eq!(out.pan, 0.0);
        assert_eq!(grid.evaluate_track(r0, t0, &inputs), ModEvalOutput::ZERO);
    }

    #[test]
    fn prophet6_send_return_signed_ping_and_256_sample_handoff() {
        assert_eq!(P6_SEND_GAIN, 0.5);
        assert_eq!(P6_RETURN_GAIN, 2.1672);
        assert_eq!(P6_LAG_SAMPLES, 36);
        assert_eq!(P6_HANDOFF_SAMPLES, 256);

        // Send scales by 0.5, clamps to [-1, 1], scrubs NaN.
        let src = [4.0f32, -0.5, f32::NAN, 0.4];
        let mut send_out = [0.0f32; 4];
        prepare_send_block(&src, &mut send_out);
        assert_block_clean(&send_out);
        assert_eq!(send_out[0], 1.0);
        assert!(abs_f32(send_out[1] - (-0.25)) < 1e-6);
        assert_eq!(send_out[2], 0.0);
        assert!(abs_f32(send_out[3] - 0.2) < 1e-6);

        // Return applies 180-deg phase inversion (-2.1672) and scrubs NaN.
        let ret_in = [-0.461_424_9_f32, f32::INFINITY, 0.1, 0.0];
        let mut ret_out = [0.0f32; 4];
        recover_return_block(&ret_in, &mut ret_out);
        assert_block_clean(&ret_out);
        assert!(abs_f32(ret_out[0] - 1.0) < 1e-4);
        assert_eq!(ret_out[1], 0.0);
        assert!(abs_f32(ret_out[2] - (-0.21672)) < 1e-5);

        // Strictly signed ping correlation (NO abs()!): detect lag=36 with negative polarity.
        let mut ping_send = [0.0f32; 256];
        for (i, s) in ping_send.iter_mut().enumerate().take(96) {
            // Chirp-like impulse burst for sharp correlation peak.
            *s = sin_f32(TAU * (1.0 + (i as f32) * 0.08) * (i as f32) / 32.0);
        }
        let mut ping_ret_inv = [0.0f32; 256];
        let mut ping_ret_pos = [0.0f32; 256];
        for i in 0..(256 - P6_LAG_SAMPLES) {
            ping_ret_inv[i + P6_LAG_SAMPLES] = -0.4614 * ping_send[i];
            ping_ret_pos[i + P6_LAG_SAMPLES] = 0.4614 * ping_send[i];
        }

        let (lag_inv, corr_inv) = signed_ping_correlation(&ping_send, &ping_ret_inv, 64);
        assert_eq!(lag_inv, P6_LAG_SAMPLES);
        assert!(corr_inv < -0.99, "expected negative corr, got {corr_inv}");
        assert!(is_valid_inverted_return(lag_inv, corr_inv));

        let (lag_pos, corr_pos) = signed_ping_correlation(&ping_send, &ping_ret_pos, 64);
        assert_eq!(lag_pos, P6_LAG_SAMPLES);
        assert!(corr_pos > 0.99, "expected positive corr, got {corr_pos}");
        assert!(!is_valid_inverted_return(lag_pos, corr_pos));

        // 256-sample equal-power AFS handoff finishes in exactly 4 blocks of 64.
        let mut handoff = Prophet6HandoffFade::new();
        assert_eq!(handoff.length_samples(), 256);
        handoff.trigger_handoff();
        assert!(handoff.is_active());
        let a = [1.0f32; BLOCK_FRAMES];
        let b = [0.0f32; BLOCK_FRAMES];
        let mut ol = [0.0f32; BLOCK_FRAMES];
        let mut or = [0.0f32; BLOCK_FRAMES];
        let mut blocks = 0usize;
        while handoff.is_active() {
            handoff.process_block_stereo(&a, &a, &b, &b, &mut ol, &mut or);
            assert_block_clean(&ol);
            assert_block_clean(&or);
            blocks += 1;
        }
        assert_eq!(blocks, 4);
        assert_eq!(handoff.remaining_samples(), 0);
        assert!(ol[BLOCK_FRAMES - 1] < 1e-5);
    }

    #[test]
    fn wave_edit_trim_normalize_fade_reverse_slice_and_resample() {
        // Trim range with NaN scrubbing and clamping.
        let src = [0.1f32, 0.2, f32::NAN, 0.4, 0.5, 0.6];
        let mut trimmed = [0.0f32; 8];
        let n = wave_trim_range(&src, 1, 5, &mut trimmed);
        assert_eq!(n, 4);
        assert_block_clean(&trimmed[..n]);
        assert_eq!(trimmed[0], 0.2);
        assert_eq!(trimmed[1], 0.0);
        assert_eq!(trimmed[2], 0.4);
        assert_eq!(trimmed[3], 0.5);

        // Normalize peak hits 0.99; silence safely returns 0.0 with no NaN.
        let mut buf = [0.0f32, 0.25, -0.5, 0.1];
        let gain = wave_normalize_peak(&mut buf);
        assert!(abs_f32(gain - (0.99 / 0.5)) < 1e-4);
        assert!(abs_f32(peak_abs(&buf) - 0.99) < 1e-4);

        let mut silent = [0.0f32; 32];
        assert_eq!(wave_normalize_peak(&mut silent), 0.0);
        assert_block_clean(&silent);

        // Fade in/out equal-power zeros endpoints cleanly.
        let mut ones = [1.0f32; 64];
        wave_fade_in_out(&mut ones, 16, 16, FadeCurve::EqualPower);
        assert_block_clean(&ones);
        assert_eq!(ones[0], 0.0);
        assert_eq!(ones[63], 0.0);
        assert!(abs_f32(ones[32] - 1.0) < 1e-6);

        // Reverse in place.
        let mut rev = [1.0f32, 2.0, f32::NAN, 4.0];
        wave_reverse_in_place(&mut rev);
        assert_block_clean(&rev);
        assert_eq!(rev, [4.0, 0.0, 2.0, 1.0]);

        // Auto-slice transients: 4 sharp drum bursts in a 4096-frame loop.
        let mut loop_buf = [0.0f32; 4_096];
        let hits = [0usize, 1_024, 2_048, 3_072];
        for &h in &hits {
            for k in 0..256 {
                let env = 1.0 - (k as f32) / 256.0;
                loop_buf[h + k] = env * sin_f32(TAU * 220.0 * (k as f32) / SAMPLE_RATE_F32);
            }
        }
        let mut slices = [0usize; 16];
        let found = wave_auto_slice_transients(&loop_buf, 0.6, &mut slices);
        assert_eq!(found, 4, "slices={:?}", &slices[..found]);
        for (i, &expected) in hits.iter().enumerate() {
            let diff = slices[i].abs_diff(expected);
            assert!(
                diff <= 64,
                "slice {i}: got {}, expected {expected}",
                slices[i]
            );
        }
        // Silent buffer yields 0 slices.
        assert_eq!(wave_auto_slice_transients(&silent, 0.8, &mut slices), 0);

        // Resample scale: 2.0x halves frame count; 0.5x doubles; invalid ratio returns 0.
        let mut ramp = [0.0f32; 64];
        for (i, s) in ramp.iter_mut().enumerate() {
            *s = (i as f32) / 64.0;
        }
        let mut scaled = [0.0f32; 128];
        let w2 = wave_resample_scale(&ramp, &mut scaled, 2.0, ResampleQuality::Hermite);
        assert_eq!(w2, 32);
        assert_block_clean(&scaled[..w2]);
        assert!(abs_f32(scaled[10] - (20.0 / 64.0)) < 1e-4);

        let w_half = wave_resample_scale(&ramp, &mut scaled, 0.5, ResampleQuality::Linear);
        assert_eq!(w_half, 128);
        assert_block_clean(&scaled[..w_half]);
        assert!(abs_f32(scaled[20] - (10.0 / 64.0)) < 1e-4);

        assert_eq!(
            wave_resample_scale(&ramp, &mut scaled, 0.0, ResampleQuality::Linear),
            0
        );
        assert_eq!(
            wave_resample_scale(&ramp, &mut scaled, f64::NAN, ResampleQuality::Hermite),
            0
        );
        let w_sinc = wave_resample_scale(&ramp, &mut scaled, 2.0, ResampleQuality::Sinc16);
        assert_eq!(w_sinc, 32);
        assert_block_clean(&scaled[..w_sinc]);
    }

    #[test]
    fn neon_stereo_quad_biquad_and_block_hermite_sinc16_resamplers_match_and_scrub() {
        // Stereo 2-lane biquad matches independent mono biquad bit-for-bit.
        let mut st_l = NeonBiquad {
            b0: 0.25,
            b1: 0.5,
            b2: 0.25,
            a1: -0.2,
            a2: 0.05,
            z1: 0.0,
            z2: 0.0,
        };
        let mut st_r = st_l;
        let mut ref_l = st_l;
        let mut ref_r = st_r;

        let mut bl = [0.0f32; 64];
        let mut br = [0.0f32; 64];
        for i in 0..64 {
            bl[i] = sin_f32(TAU * 440.0 * (i as f32) / SAMPLE_RATE_F32);
            br[i] = sin_f32(TAU * 880.0 * (i as f32) / SAMPLE_RATE_F32);
        }
        bl[3] = f32::NAN;
        br[7] = f32::INFINITY;
        let mut ref_bl = bl;
        let mut ref_br = br;

        biquad_process_stereo(&mut st_l, &mut st_r, &mut bl, &mut br);
        biquad_process(&mut ref_l, &mut ref_bl);
        biquad_process(&mut ref_r, &mut ref_br);
        assert_block_clean(&bl);
        assert_block_clean(&br);
        for i in 0..64 {
            assert!(abs_f32(bl[i] - ref_bl[i]) < 1e-6);
            assert!(abs_f32(br[i] - ref_br[i]) < 1e-6);
        }

        // Quad 4-lane biquad matches independent lanes.
        let mut quad = [NeonBiquad {
            b0: 0.3,
            b1: 0.4,
            b2: 0.3,
            a1: -0.15,
            a2: 0.04,
            z1: 0.0,
            z2: 0.0,
        }; 4];
        let mut c0 = [0.5f32; 32];
        let mut c1 = [-0.5f32; 32];
        let mut c2 = [0.25f32; 32];
        let mut c3 = [f32::NAN; 32];
        biquad_process_quad(&mut quad, &mut c0, &mut c1, &mut c2, &mut c3);
        assert_block_clean(&c0);
        assert_block_clean(&c1);
        assert_block_clean(&c2);
        assert_block_clean(&c3);
        assert!(abs_f32(c0[31] + c1[31]) < 1e-5);
        assert_eq!(c3[31], 0.0);

        // Block Hermite4 and 16-tap Kaiser sinc16 preserve low-frequency sine accurately.
        let mut src = [0.0f32; 256];
        for (i, s) in src.iter_mut().enumerate() {
            *s = sin_f32(TAU * 500.0 * (i as f32) / SAMPLE_RATE_F32);
        }
        let mut dst_h = [0.0f32; 64];
        let mut dst_s = [0.0f32; 64];
        let (wh, end_h) = resample_hermite_block(&src, &mut dst_h, 20.3, 1.25);
        let (ws, end_s) = resample_sinc16_block(&src, &mut dst_s, 20.3, 1.25);
        assert_eq!(wh, 64);
        assert_eq!(ws, 64);
        assert!((end_h - end_s).abs() < 1e-9);
        assert_block_clean(&dst_h);
        assert_block_clean(&dst_s);
        for i in 0..64 {
            let expected =
                sin_f32(TAU * 500.0 * ((20.3 + (i as f64) * 1.25) as f32) / SAMPLE_RATE_F32);
            assert!(abs_f32(dst_s[i] - expected) < 2e-3, "sinc16 err at {i}");
            assert!(abs_f32(dst_h[i] - expected) < 5e-3, "hermite4 err at {i}");
        }
    }

    #[test]
    fn upgraded_sampler_sinc16_loop_seam_xfade_reverse_loop_pingpong_and_trigger_region() {
        let mut sample = [0.0f32; 512];
        for (i, s) in sample.iter_mut().enumerate() {
            *s = sin_f32(TAU * 440.0 * (i as f32) / SAMPLE_RATE_F32);
        }

        // trigger_region + Sinc16 + ReverseLoop
        let mut v = HermiteSamplerVoice::new();
        v.set_quality(SamplerQuality::Sinc16);
        v.trigger_region(64, 384, 128, PlaybackMode::ReverseLoop, 0.0, 0.9);
        assert_eq!(v.start_frame(), 64);
        assert_eq!(v.end_frame(), 384);
        assert_eq!(v.loop_start(), 128);
        let mut out = [0.0f32; BLOCK_FRAMES];
        for _ in 0..10 {
            assert_eq!(v.render_block(&sample, &mut out), BLOCK_FRAMES);
            assert!(v.is_active());
            assert_block_clean(&out);
        }

        // PingPong oscillates cleanly inside [loop_start, end)
        v.set_quality(SamplerQuality::Hermite4);
        v.trigger_region(0, 200, 40, PlaybackMode::PingPong, 5.0, 1.0);
        for _ in 0..12 {
            assert_eq!(v.render_block(&sample, &mut out), BLOCK_FRAMES);
            assert!(v.is_active());
            assert_block_clean(&out);
            assert!(v.phase() >= 0.0 && v.phase() < 200.0);
        }
    }

    #[test]
    fn wsola_pvoc_and_scratch_scrubber_produce_clean_continuous_audio() {
        let mut src = [0.0f32; 4_096];
        for (i, s) in src.iter_mut().enumerate() {
            *s = 0.6 * sin_f32(TAU * 330.0 * (i as f32) / SAMPLE_RATE_F32)
                + 0.3 * sin_f32(TAU * 660.0 * (i as f32) / SAMPLE_RATE_F32);
        }

        // WSOLA 1.5x time stretch + +3 st pitch
        let mut wsola = WsolaStretcher::new();
        wsola.set_time_stretch(1.5);
        wsola.set_pitch_semitones(3.0);
        wsola.trigger(0, src.len(), true);
        let mut out_l = [0.0f32; BLOCK_FRAMES];
        let mut out_r = [0.0f32; BLOCK_FRAMES];
        let mut w_energy = 0.0f32;
        for _ in 0..24 {
            let n = wsola.process_block(&src, &src, &mut out_l, &mut out_r);
            assert_eq!(n, BLOCK_FRAMES);
            assert_block_clean(&out_l);
            assert_block_clean(&out_r);
            w_energy = w_energy.max(peak_abs(&out_l));
        }
        assert!(w_energy > 0.15, "WSOLA output silent: {w_energy}");

        // Phase Vocoder (1024-pt FFT + Laroche-Dolson IPL) 2.0x time stretch
        let mut pvoc = PvocStretcher::new();
        pvoc.set_time_stretch(2.0);
        pvoc.set_pitch_ratio(1.0);
        pvoc.trigger(0, src.len(), true);
        let mut p_energy = 0.0f32;
        for _ in 0..24 {
            let n = pvoc.process_block(&src, &src, &mut out_l, &mut out_r);
            assert_eq!(n, BLOCK_FRAMES);
            assert_block_clean(&out_l);
            assert_block_clean(&out_r);
            p_energy = p_energy.max(peak_abs(&out_l));
        }
        assert!(p_energy > 0.15, "PVoc output silent: {p_energy}");

        // ScratchScrubber bidirectional reversal with inertia
        let mut scratch = ScratchScrubber::new_44k1();
        scratch.set_region(0, src.len(), true);
        scratch.set_inertia(0.2);
        scratch.touch_down(0.5);
        scratch.touch_move(0.8, 128.0);
        scratch.process_block(&src, &src, &mut out_l, &mut out_r);
        assert_block_clean(&out_l);
        // Reverse direction cleanly
        scratch.set_velocity(-2.0);
        for _ in 0..6 {
            scratch.process_block(&src, &src, &mut out_l, &mut out_r);
            assert_block_clean(&out_l);
            assert_block_clean(&out_r);
        }
        assert!(scratch.velocity() < 0.0);
        scratch.touch_release();
        for _ in 0..16 {
            scratch.process_block(&src, &src, &mut out_l, &mut out_r);
            assert_block_clean(&out_l);
        }
        assert!(scratch.velocity() > 0.0);
    }

    #[test]
    fn flagship_fx_suite_4s_delay_lookahead_comp_limiter_and_visual_snapshots() {
        // 1. MasterLimiterFx: 2 ms look-ahead brickwall enforces -1.0 dBFS ceiling on hot input.
        let mut lim = MasterLimiterFx::new_44k1();
        lim.set_input_gain_db(12.0);
        lim.set_ceiling_db(-1.0);
        lim.set_release_ms(40.0);
        let ceil_lin = db_to_linear(-1.0);
        let mut max_out = 0.0f32;
        for blk in 0..12 {
            let mut l = [0.0f32; BLOCK_FRAMES];
            let mut r = [0.0f32; BLOCK_FRAMES];
            for i in 0..BLOCK_FRAMES {
                let n = (blk * BLOCK_FRAMES + i) as f32;
                let s = 0.9 * sin_f32(TAU * 1_000.0 * n / SAMPLE_RATE_F32);
                l[i] = s;
                r[i] = s;
            }
            lim.process_block(&mut l, &mut r);
            assert_block_clean(&l);
            assert_block_clean(&r);
            max_out = max_out.max(peak_abs(&l)).max(peak_abs(&r));
        }
        assert!(
            max_out <= ceil_lin + 1e-4,
            "Limiter exceeded ceiling: {max_out} > {ceil_lin}"
        );
        assert!(lim.gain_reduction_db() > 6.0);
        assert!(lim.visual_snapshot().comp_gr_db > 6.0);

        // 2. StudioCompFx with 2 ms (88-sample) look-ahead, hold, and IN/OUT/GR metering.
        let mut comp = StudioCompFx::new_with_lookahead(SAMPLE_RATE_F32);
        assert_eq!(comp.lookahead_samples(), COMP_LOOKAHEAD_SAMPLES);
        comp.set_threshold_db(-18.0);
        comp.set_ratio(6.0);
        comp.set_hold_ms(10.0);
        for _ in 0..8 {
            let mut l = [0.7f32; BLOCK_FRAMES];
            let mut r = [0.7f32; BLOCK_FRAMES];
            comp.process_block(&mut l, &mut r);
            assert_block_clean(&l);
        }
        assert!(comp.input_level_db() > -6.0);
        assert!(comp.gain_reduction_db() > 5.0);
        let comp_snap = comp.visual_snapshot();
        assert!(comp_snap.comp_transfer[31] < 0.0);

        // 3. UtilityFx: phase correlation (+1 for mono, -1 for inverted L/R).
        let mut util = UtilityFx::new_44k1();
        util.set_dc_block(false);
        for _ in 0..20 {
            let mut l = [0.0f32; BLOCK_FRAMES];
            let mut r = [0.0f32; BLOCK_FRAMES];
            for i in 0..BLOCK_FRAMES {
                let s = 0.5 * sin_f32(TAU * 440.0 * (i as f32) / SAMPLE_RATE_F32);
                l[i] = s;
                r[i] = s;
            }
            util.process_block(&mut l, &mut r);
        }
        assert!(util.correlation() > 0.95);
        util.set_phase_invert(true, false);
        for _ in 0..80 {
            let mut l = [0.0f32; BLOCK_FRAMES];
            let mut r = [0.0f32; BLOCK_FRAMES];
            for i in 0..BLOCK_FRAMES {
                let s = 0.5 * sin_f32(TAU * 440.0 * (i as f32) / SAMPLE_RATE_F32);
                l[i] = s;
                r[i] = s;
            }
            util.process_block(&mut l, &mut r);
        }
        assert!(util.correlation() < -0.7);

        // 4. StockFilterFx 24 dB/oct + visual response curve
        let mut filt = StockFilterFx::new_44k1();
        filt.set_slope(FilterSlope::Slope24Db);
        filt.set_params(FxParams([0.25, 0.3, 0.0, 0.0, 0.5, 1.0]));
        let fsnap = filt.visual_snapshot();
        assert!(fsnap.filter_slope_24db);
        assert!(fsnap.filter_curve[0] > fsnap.filter_curve[63] + 20.0);

        // 5. StockBitcrusherFx Pre/Post resonant SVF + preamp drive
        let mut bc = StockBitcrusherFx::new_44k1();
        bc.set_filter_pos(CrusherFilterPos::Pre);
        bc.set_filter_config(SvfMode::BandPass, 0.5);
        bc.set_preamp_drive(4.0);
        let mut bcl = [0.5f32; BLOCK_FRAMES];
        let mut bcr = [-0.5f32; BLOCK_FRAMES];
        bc.process_block(&mut bcl, &mut bcr);
        assert_block_clean(&bcl);
        assert_block_clean(&bcr);

        // 6. StockDelayFx Tape mode & TempoSync + 16 ms Digital xfade
        let mut dly = StockDelayFx::new_44k1();
        dly.set_tempo_sync(true, 120.0, TempoDivision::Quarter);
        assert!(abs_f32(dly.target_delay_ms() - 500.0) < 1.0);
        dly.set_delay_mode(DelayMode::Tape);
        let mut dl = [0.0f32; BLOCK_FRAMES];
        let mut dr = [0.0f32; BLOCK_FRAMES];
        dl[0] = 0.8;
        dr[0] = 0.8;
        dly.process_block(&mut dl, &mut dr);
        assert_block_clean(&dl);
        assert!(dly.visual_snapshot().delay_is_tape);

        // 7. Flanger, Phaser, VintagePitch, AutoFilter, BeatRepeat visual snapshots & audio
        let mut flg = FlangerFx::new_44k1();
        flg.set_tempo_sync(true, 128.0, TempoDivision::Bar1);
        let mut phs = PhaserFx::new_44k1();
        phs.set_tempo_sync(true, 128.0, TempoDivision::Half);
        let mut vpt = VintagePitchFx::new_44k1();
        vpt.set_pitch(7.0, 0.0);
        vpt.set_age(0.8);
        let mut af = AutoFilterFx::new_44k1();
        af.set_slope(FilterSlope::Slope24Db);
        let mut br = BeatRepeatFx::new_44k1();
        br.set_bpm(120.0);
        br.set_division(TempoDivision::Sixteenth);
        for blk in 0..8 {
            let mut l = [0.5f32; BLOCK_FRAMES];
            let mut r = [0.5f32; BLOCK_FRAMES];
            if blk == 4 {
                br.set_repeat_active(true);
            }
            flg.process_block(&mut l, &mut r);
            phs.process_block(&mut l, &mut r);
            vpt.process_block(&mut l, &mut r);
            af.process_block(&mut l, &mut r);
            br.process_block(&mut l, &mut r);
            assert_block_clean(&l);
            assert_block_clean(&r);
        }
        assert!(vpt.visual_snapshot().pitch_ratio > 1.4);
        assert!(af.visual_snapshot().filter_slope_24db);
        assert!(br.is_repeating());
    }

    #[test]
    fn upgraded_8_shape_lfo_and_bpm_analysis_and_waveform_pyramid() {
        // 1. All 8 LFO shapes + OneShot mode + tempo sync
        let mut lfo = Lfo::new_44k1();
        assert_eq!(LfoShape::ALL.len(), 8);
        for shape in LfoShape::ALL {
            lfo.set_shape(shape);
            lfo.set_rate_hz(8.0);
            lfo.reset();
            for _ in 0..4_000 {
                let v = lfo.next_sample();
                assert!(is_strictly_clean(v));
                assert!((-1.0..=1.0).contains(&v));
            }
        }
        lfo.set_tempo_sync(true, 120.0, 1.0);
        assert!(abs_f32(lfo.rate_hz() - 2.0) < 1e-4);
        lfo.set_mode(LfoMode::OneShot);
        lfo.set_rate_hz(20.0);
        lfo.trigger();
        assert!(!lfo.is_finished());
        for _ in 0..3_000 {
            let _ = lfo.next_sample();
        }
        assert!(lfo.is_finished());

        // 2. BpmDetector on synthetic 120 BPM click track (3.5 seconds @ 44.1 kHz)
        let mut click = [0.0f32; 154_350];
        let beat_samples = 22_050usize; // 120 BPM exact
        let mut pos = 0usize;
        while pos + 256 < click.len() {
            for k in 0..256 {
                let env = 1.0 - (k as f32) / 256.0;
                click[pos + k] = env * sin_f32(TAU * 150.0 * (k as f32) / SAMPLE_RATE_F32);
            }
            pos += beat_samples;
        }
        let mut detector = BpmDetector::new_44k1();
        let est = detector.detect(&click);
        assert!(est.is_some(), "BPM detector returned None on 120 BPM track");
        if let Some(e) = est {
            assert!(
                abs_f32(e.bpm - 120.0) < 2.5,
                "expected ~120 BPM, got {}",
                e.bpm
            );
            assert!(e.confidence > 0.3);
        }

        // 3. snap_to_zero_crossing & compute_overview_peaks
        let mut sine = [0.0f32; 256];
        for (i, s) in sine.iter_mut().enumerate() {
            *s = sin_f32(TAU * 4.0 * (i as f32) / 256.0);
        }
        let snapped = snap_to_zero_crossing(&sine, 62, 10);
        assert!(
            abs_f32(sine[snapped]) < 0.06,
            "snapped={snapped} val={}",
            sine[snapped]
        );

        let mut peaks = [WaveformPeak::default(); 32];
        let written = compute_overview_peaks(&sine, &mut peaks);
        assert_eq!(written, 32);
        let max_p = peaks.iter().fold(0.0f32, |a, p| a.max(p.max));
        let min_p = peaks.iter().fold(0.0f32, |a, p| a.min(p.min));
        assert!(max_p > 0.9 && min_p < -0.9);
    }

    #[test]
    fn delay_buffer_4000ms_exact_echo_timing_on_stock_and_studio_delay() {
        extern crate alloc;
        use alloc::vec;

        // Verify full 4,000 ms (176,400 samples @ 44.1 kHz) echo timing with zero stack blowup.
        let mut buf_l = vec![0.0_f32; DELAY_4S_LEN];
        let mut buf_r = vec![0.0_f32; DELAY_4S_LEN];
        let mut w_idx = 0usize;

        let mut dly = StockDelayFx::new_44k1();
        dly.set_params(FxParams([0.0, 0.0, 1.0, 0.0, 0.0, 1.0]));
        dly.set_delay_ms(4_000.0);

        let mut l = [0.0f32; BLOCK_FRAMES];
        let mut r = [0.0f32; BLOCK_FRAMES];
        l[0] = 1.0;
        r[0] = 1.0;
        dly.process_block_with_slices(&mut l, &mut r, &mut buf_l, &mut buf_r, &mut w_idx);

        // 176,400 / 64 = 2,756 blocks + 16 samples offset.
        let mut echo_peak_frame = None;
        for blk in 1..2_765usize {
            let mut sl = [0.0f32; BLOCK_FRAMES];
            let mut sr = [0.0f32; BLOCK_FRAMES];
            dly.process_block_with_slices(&mut sl, &mut sr, &mut buf_l, &mut buf_r, &mut w_idx);
            for (k, &v) in sl.iter().enumerate() {
                if v > 0.5 && echo_peak_frame.is_none() {
                    echo_peak_frame = Some(blk * BLOCK_FRAMES + k);
                }
            }
        }
        assert_eq!(echo_peak_frame, Some(176_400));

        // StudioMultiDelayFx with 4,000 ms external slices.
        buf_l.fill(0.0);
        buf_r.fill(0.0);
        w_idx = 0;
        let mut sdly = StudioMultiDelayFx::new_44k1();
        sdly.set_params(FxParams([0.0, 0.0, 0.0, 1.0, 0.0, 1.0]));
        sdly.set_delay_ms(4_000.0);
        l = [0.0f32; BLOCK_FRAMES];
        r = [0.0f32; BLOCK_FRAMES];
        l[0] = 1.0;
        r[0] = 1.0;
        sdly.process_block_with_slices(&mut l, &mut r, &mut buf_l, &mut buf_r, &mut w_idx);
        let mut studio_echo_found = false;
        for _ in 1..2_765usize {
            let mut sl = [0.0f32; BLOCK_FRAMES];
            let mut sr = [0.0f32; BLOCK_FRAMES];
            sdly.process_block_with_slices(&mut sl, &mut sr, &mut buf_l, &mut buf_r, &mut w_idx);
            if peak_abs(&sl) > 0.2 {
                studio_echo_found = true;
            }
        }
        assert!(studio_echo_found, "StudioMultiDelayFx 4000ms echo missing");
    }
}
