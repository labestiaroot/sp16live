//! Shared FX configuration enums, 4,000 ms external stereo delay storage (`DelayBuffer`),
//! 8-line Walsh-Hadamard FDN butterfly, and per-FX real-time visual telemetry
//! (`FxVisualSnapshot`) for `sp16-ui`.
//!
//! Strictly `#![no_std]`, zero heap allocations, IEEE-754 NaN/Inf/subnormal scrubbed.

use crate::math::{
    clamp_f32, clamp_unit, cos_f32, exp2_f32, linear_to_db, map_exp_freq, scrub_f32, sin_f32,
    sqrt_f32, tan_f32, PI, TAU,
};
use crate::neon_ffi::NeonBiquad;
use crate::svf::SvfMode;
use crate::SAMPLE_RATE_F32;

/// Number of log-spaced frequency points in [`FxVisualSnapshot::eq_curve`] and `filter_curve`.
pub const FX_VISUAL_CURVE_POINTS: usize = 64;
/// Number of spectrum / decay / transfer-curve bins in [`FxVisualSnapshot`].
pub const FX_VISUAL_BINS: usize = 32;

/// Stereo 4,000 ms delay storage length (`176,640` frames = `4,005.4 ms` @ `44.1 kHz`).
pub const DELAY_4S_LEN: usize = 176_640;
/// Maximum delay time supported by [`DelayBuffer`] (`4,000.0 ms`).
pub const DELAY_MAX_MS: f32 = 4_000.0;
/// Digital delay clickless equal-power crossfade length (`706` samples ~= `16.0 ms` @ `44.1 kHz`).
pub const DELAY_DIGITAL_XFADE_SAMPLES: u16 = 706;

/// Orthogonal normalization constant `1 / sqrt(8)` for the 8-line Walsh-Hadamard matrix.
pub const INV_SQRT8: f32 = 0.353_553_38_f32;

/// Delay interpolation & time-change topology for `StockDelayFx` and `StudioMultiDelayFx`.
#[repr(u8)]
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum DelayMode {
    /// Clean digital delay with 16 ms (`706`-sample) equal-power dual-tap crossfade on time changes.
    #[default]
    Digital = 0,
    /// Analog tape delay with moving-head pitch glide, soft saturation, wow modulation, and LP damping.
    Tape = 1,
}

/// Filter roll-off slope for `StockFilterFx` and `AutoFilterFx`.
#[repr(u8)]
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum FilterSlope {
    /// 2-pole (`12 dB/oct`) single ZDF SVF stage.
    #[default]
    Slope12Db = 0,
    /// 4-pole (`24 dB/oct`) cascaded dual ZDF SVF stages.
    Slope24Db = 1,
}

/// Canonical tempo-sync rhythmic divisions spanning `1/16` through `8 beats` (2 bars).
#[repr(u8)]
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum TempoDivision {
    /// 1/32 note (`0.125` beats) — used by BeatRepeat/fast modulation.
    ThirtySecond = 0,
    /// 1/16 note (`0.25` beats).
    Sixteenth = 1,
    /// 1/8 triplet (`1/3` beats).
    EighthTriplet = 2,
    /// 1/8 note (`0.5` beats).
    Eighth = 3,
    /// Dotted 1/8 note (`0.75` beats).
    #[default]
    EighthDotted = 4,
    /// 1/4 triplet (`2/3` beats).
    QuarterTriplet = 5,
    /// 1/4 note (`1.0` beat).
    Quarter = 6,
    /// Dotted 1/4 note (`1.5` beats).
    QuarterDotted = 7,
    /// 1/2 note (`2.0` beats).
    Half = 8,
    /// 1 bar (`4.0` beats).
    Bar1 = 9,
    /// 2 bars (`8.0` beats).
    Bar2 = 10,
}

impl TempoDivision {
    pub const ALL: [Self; 11] = [
        Self::ThirtySecond,
        Self::Sixteenth,
        Self::EighthTriplet,
        Self::Eighth,
        Self::EighthDotted,
        Self::QuarterTriplet,
        Self::Quarter,
        Self::QuarterDotted,
        Self::Half,
        Self::Bar1,
        Self::Bar2,
    ];

    /// Duration in quarter-note beats (`0.125..=8.0`).
    #[inline]
    pub const fn beats(self) -> f32 {
        match self {
            Self::ThirtySecond => 0.125,
            Self::Sixteenth => 0.25,
            Self::EighthTriplet => 1.0 / 3.0,
            Self::Eighth => 0.5,
            Self::EighthDotted => 0.75,
            Self::QuarterTriplet => 2.0 / 3.0,
            Self::Quarter => 1.0,
            Self::QuarterDotted => 1.5,
            Self::Half => 2.0,
            Self::Bar1 => 4.0,
            Self::Bar2 => 8.0,
        }
    }

    /// Convert division at `bpm` (`20..=300`) and `sample_rate` into exact sample count.
    #[inline]
    pub fn to_samples(self, bpm: f32, sample_rate: f32) -> f32 {
        let clamped_bpm = clamp_f32(bpm, 20.0, 300.0);
        let sr = if sample_rate >= 1_000.0 && sample_rate.is_finite() {
            sample_rate
        } else {
            SAMPLE_RATE_F32
        };
        scrub_f32((60.0 / clamped_bpm) * self.beats() * sr)
    }

    /// Convert division at `bpm` (`20..=300`) into cycle frequency in Hz.
    #[inline]
    pub fn to_hz(self, bpm: f32) -> f32 {
        let clamped_bpm = clamp_f32(bpm, 20.0, 300.0);
        scrub_f32((clamped_bpm / 60.0) / self.beats())
    }

    /// Map normalized `[0.0..=1.0]` knob position onto `1/16..=2 bars` (`Sixteenth..=Bar2`).
    #[inline]
    pub fn from_norm_delay(norm: f32) -> Self {
        const TABLE: [TempoDivision; 10] = [
            TempoDivision::Sixteenth,
            TempoDivision::EighthTriplet,
            TempoDivision::Eighth,
            TempoDivision::EighthDotted,
            TempoDivision::QuarterTriplet,
            TempoDivision::Quarter,
            TempoDivision::QuarterDotted,
            TempoDivision::Half,
            TempoDivision::Bar1,
            TempoDivision::Bar2,
        ];
        let u = clamp_unit(norm);
        let idx = ((u * 9.999) as usize).min(TABLE.len() - 1);
        TABLE[idx]
    }
}

/// Caller-owned stereo 4,000 ms delay buffer (`176,640` stereo frames ~= `1.35 MiB`).
///
/// Designed for heap (`Box`) or static pool allocation outside the RT stack so
/// `StockDelayFx`, `StudioMultiDelayFx`, and `BeatRepeatFx` support full `4,000 ms`
/// stereo delay @ `44.1 kHz` with zero RT heap allocations and zero stack overflow risk.
#[derive(Clone, Debug)]
pub struct DelayBuffer {
    pub buf_l: [f32; DELAY_4S_LEN],
    pub buf_r: [f32; DELAY_4S_LEN],
    pub write_idx: usize,
}

impl DelayBuffer {
    /// Zeroed static-friendly 4,000 ms stereo delay buffer (lives directly in `.bss`).
    pub const ZERO: Self = Self::new();

    /// Construct a zeroed 4,000 ms stereo delay buffer.
    pub const fn new() -> Self {
        Self {
            buf_l: [0.0; DELAY_4S_LEN],
            buf_r: [0.0; DELAY_4S_LEN],
            write_idx: 0,
        }
    }

    /// Clear both stereo channels and reset write pointer.
    pub fn reset(&mut self) {
        self.buf_l.fill(0.0);
        self.buf_r.fill(0.0);
        self.write_idx = 0;
    }

    #[inline]
    pub const fn capacity(&self) -> usize {
        DELAY_4S_LEN
    }

    /// Fractional linear read from channel slice at `delay_samples` behind `write_idx`.
    #[inline]
    pub fn read_frac_l(&self, delay_samples: f32) -> f32 {
        read_ring_frac(&self.buf_l, self.write_idx, delay_samples)
    }

    /// Fractional linear read from right channel at `delay_samples` behind `write_idx`.
    #[inline]
    pub fn read_frac_r(&self, delay_samples: f32) -> f32 {
        read_ring_frac(&self.buf_r, self.write_idx, delay_samples)
    }

    #[inline]
    pub fn write_and_advance(&mut self, sample_l: f32, sample_r: f32) {
        self.buf_l[self.write_idx] = scrub_f32(sample_l);
        self.buf_r[self.write_idx] = scrub_f32(sample_r);
        self.write_idx += 1;
        if self.write_idx >= DELAY_4S_LEN {
            self.write_idx = 0;
        }
    }
}

impl Default for DelayBuffer {
    fn default() -> Self {
        Self::new()
    }
}

/// Arbitrary-length ring-buffer fractional linear read (supports non-power-of-two lengths cleanly).
#[inline]
pub(crate) fn read_ring_frac(buf: &[f32], write_idx: usize, delay_samples: f32) -> f32 {
    let len = buf.len();
    if len < 4 {
        return 0.0;
    }
    let max_d = (len - 3) as f32;
    let clamped = clamp_f32(delay_samples, 1.0, max_d);
    let whole = clamped as usize;
    let frac = clamped - (whole as f32);
    let idx0 = if write_idx >= whole {
        write_idx - whole
    } else {
        write_idx + len - whole
    };
    let idx1 = if idx0 == 0 { len - 1 } else { idx0 - 1 };
    let s0 = scrub_f32(buf[idx0]);
    let s1 = scrub_f32(buf[idx1]);
    scrub_f32(s0 + (s1 - s0) * frac)
}

/// Fast orthogonal 8-line Walsh-Hadamard transform (`H_8 / sqrt(8)`, `||H_8/sqrt(8)||_2 == 1`).
#[inline]
pub fn walsh_hadamard_8(x: &mut [f32; 8]) {
    // Stage 1: stride 1
    let (a0, a1) = (x[0] + x[1], x[0] - x[1]);
    let (a2, a3) = (x[2] + x[3], x[2] - x[3]);
    let (a4, a5) = (x[4] + x[5], x[4] - x[5]);
    let (a6, a7) = (x[6] + x[7], x[6] - x[7]);

    // Stage 2: stride 2
    let (b0, b2) = (a0 + a2, a0 - a2);
    let (b1, b3) = (a1 + a3, a1 - a3);
    let (b4, b6) = (a4 + a6, a4 - a6);
    let (b5, b7) = (a5 + a7, a5 - a7);

    // Stage 3: stride 4 + orthogonal 1/sqrt(8) scaling
    x[0] = scrub_f32((b0 + b4) * INV_SQRT8);
    x[4] = scrub_f32((b0 - b4) * INV_SQRT8);
    x[1] = scrub_f32((b1 + b5) * INV_SQRT8);
    x[5] = scrub_f32((b1 - b5) * INV_SQRT8);
    x[2] = scrub_f32((b2 + b6) * INV_SQRT8);
    x[6] = scrub_f32((b2 - b6) * INV_SQRT8);
    x[3] = scrub_f32((b3 + b7) * INV_SQRT8);
    x[7] = scrub_f32((b3 - b7) * INV_SQRT8);
}

// ============================================================================
// Per-FX Real-Time Visual Telemetry Snapshot (`FxVisualSnapshot`)
// ============================================================================

/// Zero-allocation `#![no_std]` real-time DSP telemetry snapshot for `sp16-ui` visualizers.
///
/// Covers EQ magnitude curve (64 pts) + 32-bin FFT, Compressor/Limiter IN/GR/OUT + transfer
/// curve, Delay tap timings, Reverb decay envelope, Filter response curve, LFO phase,
/// Pitch grain ratio, and Stereo correlation.
#[derive(Copy, Clone, PartialEq, Debug)]
pub struct FxVisualSnapshot {
    /// 64-point log-frequency EQ magnitude response in dB (`[-24.0..=+24.0]`, `20 Hz..20 kHz`).
    pub eq_curve: [f32; FX_VISUAL_CURVE_POINTS],
    /// 32-bin Hann-windowed FFT magnitude spectrum normalized to `[0.0..=1.0]`.
    pub spectrum_32: [f32; FX_VISUAL_BINS],
    /// Compressor / Limiter input level in dBFS (`[-120.0..=+24.0]`).
    pub comp_in_db: f32,
    /// Compressor / Limiter output level in dBFS (`[-120.0..=+24.0]`).
    pub comp_out_db: f32,
    /// Compressor / Limiter gain reduction in dB (`>= 0.0`).
    pub comp_gr_db: f32,
    /// 32-point static dynamics transfer curve (output dBFS for inputs `-60..=0 dBFS`).
    pub comp_transfer: [f32; FX_VISUAL_BINS],
    /// Up to 4 active delay tap times in milliseconds (`0.0..=4000.0`).
    pub delay_tap_ms: [f32; 4],
    /// Relative amplitudes of the 4 delay taps (`0.0..=1.0`).
    pub delay_tap_gain: [f32; 4],
    /// Delay feedback factor (`0.0..=1.0`).
    pub delay_feedback: f32,
    /// `true` when delay is operating in Tape mode.
    pub delay_is_tape: bool,
    /// 32-point normalized reverb RT60 decay envelope (`0.0..=1.0`).
    pub reverb_decay_env: [f32; FX_VISUAL_BINS],
    /// Reverb pre-delay in milliseconds.
    pub reverb_predelay_ms: f32,
    /// Reverb nominal RT60 decay time in seconds.
    pub reverb_rt60_s: f32,
    /// 64-point log-frequency filter magnitude response in dB (`[-36.0..=+24.0]`, `20 Hz..20 kHz`).
    pub filter_curve: [f32; FX_VISUAL_CURVE_POINTS],
    /// Current filter cutoff frequency in Hz.
    pub filter_cutoff_hz: f32,
    /// Current filter resonance (`0.0..=0.98`).
    pub filter_res: f32,
    /// `true` when filter is in 24 dB/oct 4-pole mode.
    pub filter_slope_24db: bool,
    /// Active LFO normalized phase in `[0.0, 1.0)`.
    pub lfo_phase: f32,
    /// Active LFO bipolar value in `[-1.0, 1.0]`.
    pub lfo_value: f32,
    /// Pitch shifter / harmonizer grain ratio (`0.5..=2.0`, `1.0` = unity).
    pub pitch_ratio: f32,
    /// Pitch shift in semitones (`-12.0..=+12.0`).
    pub pitch_semitones: f32,
    /// Vintage pitch `AGE` macro (`0.0..=1.0`).
    pub pitch_age: f32,
    /// Live stereo phase correlation meter (`-1.0` = out of phase, `0.0` = decorrelated, `+1.0` = mono).
    pub stereo_correlation: f32,
    /// Stereo width factor (`0.0..=2.0`).
    pub stereo_width: f32,
}

impl FxVisualSnapshot {
    pub const fn empty() -> Self {
        Self {
            eq_curve: [0.0; FX_VISUAL_CURVE_POINTS],
            spectrum_32: [0.0; FX_VISUAL_BINS],
            comp_in_db: -120.0,
            comp_out_db: -120.0,
            comp_gr_db: 0.0,
            comp_transfer: [0.0; FX_VISUAL_BINS],
            delay_tap_ms: [0.0; 4],
            delay_tap_gain: [0.0; 4],
            delay_feedback: 0.0,
            delay_is_tape: false,
            reverb_decay_env: [0.0; FX_VISUAL_BINS],
            reverb_predelay_ms: 0.0,
            reverb_rt60_s: 0.0,
            filter_curve: [0.0; FX_VISUAL_CURVE_POINTS],
            filter_cutoff_hz: 1_000.0,
            filter_res: 0.0,
            filter_slope_24db: false,
            lfo_phase: 0.0,
            lfo_value: 0.0,
            pitch_ratio: 1.0,
            pitch_semitones: 0.0,
            pitch_age: 0.0,
            stereo_correlation: 1.0,
            stereo_width: 1.0,
        }
    }
}

impl Default for FxVisualSnapshot {
    fn default() -> Self {
        Self::empty()
    }
}

/// Evaluate exact digital biquad magnitude response `20 * log10(|H(e^{jw})|)` in dB.
pub fn biquad_mag_db(bq: &NeonBiquad, freq_hz: f32, sample_rate: f32) -> f32 {
    let sr = if sample_rate >= 1_000.0 && sample_rate.is_finite() {
        sample_rate
    } else {
        SAMPLE_RATE_F32
    };
    let w = TAU * clamp_f32(freq_hz, 10.0, sr * 0.49) / sr;
    let cw = cos_f32(w);
    let sw = sin_f32(w);
    let c2w = cos_f32(2.0 * w);
    let s2w = sin_f32(2.0 * w);

    let nr = bq.b0 + bq.b1 * cw + bq.b2 * c2w;
    let ni = -(bq.b1 * sw + bq.b2 * s2w);
    let dr = 1.0 + bq.a1 * cw + bq.a2 * c2w;
    let di = -(bq.a1 * sw + bq.a2 * s2w);

    let num2 = nr * nr + ni * ni;
    let den2 = (dr * dr + di * di).max(1.0e-12);
    let mag = sqrt_f32(num2 / den2);
    clamp_f32(linear_to_db(mag), -36.0, 24.0)
}

/// Evaluate 64-point log-frequency composite EQ curve across `20 Hz..20 kHz` for 4 cascaded biquads.
pub fn eval_eq_curve_64(
    biquads: &[NeonBiquad; 4],
    sample_rate: f32,
) -> [f32; FX_VISUAL_CURVE_POINTS] {
    let mut curve = [0.0_f32; FX_VISUAL_CURVE_POINTS];
    let denom = (FX_VISUAL_CURVE_POINTS - 1) as f32;
    for (i, slot) in curve.iter_mut().enumerate() {
        let freq = map_exp_freq((i as f32) / denom, 20.0, 20_000.0);
        let mut total_db = 0.0_f32;
        for bq in biquads {
            total_db += biquad_mag_db(bq, freq, sample_rate);
        }
        *slot = clamp_f32(total_db, -24.0, 24.0);
    }
    curve
}

/// Evaluate 64-point log-frequency SVF response curve (`12 dB` or `24 dB/oct`) across `20 Hz..20 kHz`.
pub fn eval_svf_curve_64(
    mode: SvfMode,
    cutoff_hz: f32,
    resonance: f32,
    slope: FilterSlope,
    sample_rate: f32,
) -> [f32; FX_VISUAL_CURVE_POINTS] {
    let sr = if sample_rate >= 1_000.0 && sample_rate.is_finite() {
        sample_rate
    } else {
        SAMPLE_RATE_F32
    };
    let g_c = tan_f32(PI * clamp_f32(cutoff_hz, 20.0, sr * 0.49) / sr).max(1.0e-5);
    let k = clamp_f32(2.0 - 2.0 * clamp_f32(resonance, 0.0, 0.98), 0.04, 2.0);
    let stages = match slope {
        FilterSlope::Slope12Db => 1.0_f32,
        FilterSlope::Slope24Db => 2.0_f32,
    };

    let mut curve = [0.0_f32; FX_VISUAL_CURVE_POINTS];
    let denom = (FX_VISUAL_CURVE_POINTS - 1) as f32;
    for (i, slot) in curve.iter_mut().enumerate() {
        let freq = map_exp_freq((i as f32) / denom, 20.0, 20_000.0);
        let g_w = tan_f32(PI * clamp_f32(freq, 20.0, sr * 0.49) / sr);
        // Bilinear warped normalized frequency r = tan(pi*f/sr) / tan(pi*fc/sr)
        let r = g_w / g_c;
        let r2 = r * r;
        let den_re = 1.0 - r2;
        let den_im = k * r;
        let den_mag = sqrt_f32(den_re * den_re + den_im * den_im).max(1.0e-6);

        let num_mag = match mode {
            SvfMode::LowPass => 1.0,
            SvfMode::HighPass => r2,
            SvfMode::BandPass => r,
            SvfMode::Notch => sqrt_f32(den_re * den_re),
        };
        let stage_db = linear_to_db(num_mag / den_mag);
        *slot = clamp_f32(stage_db * stages, -36.0, 24.0);
    }
    curve
}

/// Evaluate 32-point reverb decay envelope (`0.0..=1.0`) over a 4-second display window.
pub fn eval_reverb_decay_32(rt60_s: f32, predelay_ms: f32) -> [f32; FX_VISUAL_BINS] {
    let mut env = [0.0_f32; FX_VISUAL_BINS];
    let rt60 = clamp_f32(rt60_s, 0.1, 16.0);
    let pre_s = clamp_f32(predelay_ms, 0.0, 250.0) * 0.001;
    let span_s = 4.0_f32;
    let denom = (FX_VISUAL_BINS - 1) as f32;
    for (i, slot) in env.iter_mut().enumerate() {
        let t = ((i as f32) / denom) * span_s;
        if t < pre_s {
            *slot = 0.0;
        } else {
            let dt = t - pre_s;
            // 10^(-3 * dt / rt60) = 2^(-9.965784 * dt / rt60)
            *slot = clamp_unit(exp2_f32(-9.965_784 * dt / rt60));
        }
    }
    env
}
