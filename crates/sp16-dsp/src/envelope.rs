//! Deterministic sample-accurate AHDSR envelope generator (`#![no_std]`, zero alloc).

use crate::math::{
    clamp_f32, clamp_unit, exp2_f32, log2_approx_f32, scrub_f32, scrub_non_finite_block,
};
use crate::BLOCK_FRAMES;

/// Current phase of [`AhdsrEnvelope`].
#[repr(u8)]
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum AhdsrStage {
    #[default]
    Idle = 0,
    Attack = 1,
    Hold = 2,
    Decay = 3,
    Sustain = 4,
    Release = 5,
}

/// Sample-domain parameters for [`AhdsrEnvelope`].
#[derive(Copy, Clone, PartialEq, Debug)]
pub struct AhdsrParams {
    pub attack_samples: u32,
    pub hold_samples: u32,
    pub decay_samples: u32,
    /// Normalized sustain target in `[0.0, 1.0]` scaled by trigger velocity.
    pub sustain_level: f32,
    pub release_samples: u32,
    /// Envelope curvature in `[-1.0, 1.0]`: `0.0` = linear, positive = fast/expressive,
    /// negative = slow/logarithmic.
    pub curve: f32,
}

impl AhdsrParams {
    #[inline]
    pub const fn new(
        attack_samples: u32,
        hold_samples: u32,
        decay_samples: u32,
        sustain_level: f32,
        release_samples: u32,
    ) -> Self {
        Self {
            attack_samples,
            hold_samples,
            decay_samples,
            sustain_level,
            release_samples,
            curve: 0.0,
        }
    }

    /// Returns a copy with the envelope curvature set (`-1.0..=1.0`, `0.0` = linear).
    #[inline]
    pub const fn with_curve(mut self, curve: f32) -> Self {
        self.curve = curve;
        self
    }

    #[inline]
    fn sanitized(mut self) -> Self {
        self.sustain_level = clamp_unit(self.sustain_level);
        self.curve = clamp_f32(self.curve, -1.0, 1.0);
        self
    }
}

impl Default for AhdsrParams {
    fn default() -> Self {
        Self {
            attack_samples: 44,
            hold_samples: 0,
            decay_samples: 4_410,
            sustain_level: 0.7,
            release_samples: 4_410,
            curve: 0.0,
        }
    }
}

/// Deterministic `no_std` power shaping for envelope progress `t in [0.0, 1.0]`.
#[inline]
fn shape_progress(t: f32, exponent: f32) -> f32 {
    let u = clamp_unit(t);
    if u <= 0.0 {
        return 0.0;
    }
    if u >= 1.0 {
        return 1.0;
    }
    if (exponent - 1.0).abs() <= f32::EPSILON {
        return u;
    }
    clamp_unit(exp2_f32(exponent * log2_approx_f32(u)))
}

/// Attack-Hold-Decay-Sustain-Release envelope generator operating in integer sample counts.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct AhdsrEnvelope {
    params: AhdsrParams,
    stage: AhdsrStage,
    level: f32,
    velocity: f32,
    stage_start_level: f32,
    stage_pos: u32,
}

impl AhdsrEnvelope {
    /// Construct an idle envelope with sanitized parameters.
    pub fn new(params: AhdsrParams) -> Self {
        Self {
            params: params.sanitized(),
            stage: AhdsrStage::Idle,
            level: 0.0,
            velocity: 0.0,
            stage_start_level: 0.0,
            stage_pos: 0,
        }
    }

    /// Update envelope parameters without disrupting active playback.
    #[inline]
    pub fn set_params(&mut self, params: AhdsrParams) {
        self.params = params.sanitized();
    }

    #[inline]
    pub const fn params(&self) -> AhdsrParams {
        self.params
    }

    #[inline]
    pub const fn stage(&self) -> AhdsrStage {
        self.stage
    }

    /// Returns `true` when the envelope has completed release (or was never triggered).
    #[inline]
    pub const fn is_idle(&self) -> bool {
        matches!(self.stage, AhdsrStage::Idle)
    }

    /// Current envelope output amplitude in `[0.0, 1.0]`.
    #[inline]
    pub const fn current_level(&self) -> f32 {
        self.level
    }

    /// Trigger the envelope with normalized `velocity` in `[0.0, 1.0]`.
    ///
    /// Retriggering from a non-zero level ramps smoothly from the current amplitude
    /// to avoid clicks.
    pub fn trigger(&mut self, velocity: f32) {
        let vel = clamp_unit(velocity);
        if vel <= 0.0 {
            self.reset();
            return;
        }
        self.velocity = vel;
        self.stage_pos = 0;

        if self.params.attack_samples > 0 {
            self.stage_start_level = clamp_unit(self.level);
            self.stage = AhdsrStage::Attack;
        } else {
            self.level = vel;
            self.enter_post_attack();
        }
    }

    /// Begin the release stage from the current envelope level.
    pub fn release(&mut self) {
        if self.stage == AhdsrStage::Idle {
            return;
        }
        self.stage_pos = 0;
        if self.params.release_samples == 0 {
            self.level = 0.0;
            self.stage = AhdsrStage::Idle;
        } else {
            self.stage_start_level = clamp_unit(self.level);
            self.stage = AhdsrStage::Release;
        }
    }

    /// Immediately return the envelope to `Idle` at `0.0`.
    #[inline]
    pub fn reset(&mut self) {
        self.stage = AhdsrStage::Idle;
        self.level = 0.0;
        self.velocity = 0.0;
        self.stage_start_level = 0.0;
        self.stage_pos = 0;
    }

    #[inline]
    fn enter_post_attack(&mut self) {
        self.stage_pos = 0;
        if self.params.hold_samples > 0 {
            self.stage = AhdsrStage::Hold;
        } else if self.params.decay_samples > 0 {
            self.stage_start_level = self.velocity;
            self.stage = AhdsrStage::Decay;
        } else {
            self.level = scrub_f32(self.velocity * self.params.sustain_level);
            self.stage = AhdsrStage::Sustain;
        }
    }

    /// Advance the envelope by one sample and return the scrubbed level in `[0.0, 1.0]`.
    #[inline]
    pub fn next_sample(&mut self) -> f32 {
        match self.stage {
            AhdsrStage::Idle => {
                self.level = 0.0;
                0.0
            }
            AhdsrStage::Attack => {
                let len = self.params.attack_samples;
                if len == 0 {
                    self.level = self.velocity;
                    self.enter_post_attack();
                    return self.level;
                }
                let step = self.stage_pos.saturating_add(1);
                let t = (step as f32) / (len as f32);
                let shaped = shape_progress(t, 1.0 - self.params.curve * 0.5);
                self.level = clamp_unit(
                    self.stage_start_level + (self.velocity - self.stage_start_level) * shaped,
                );
                self.stage_pos = step;
                if step >= len {
                    self.level = self.velocity;
                    self.enter_post_attack();
                }
                self.level
            }
            AhdsrStage::Hold => {
                let len = self.params.hold_samples;
                self.level = self.velocity;
                let step = self.stage_pos.saturating_add(1);
                self.stage_pos = step;
                if step >= len {
                    self.stage_pos = 0;
                    if self.params.decay_samples > 0 {
                        self.stage_start_level = self.velocity;
                        self.stage = AhdsrStage::Decay;
                    } else {
                        self.level = scrub_f32(self.velocity * self.params.sustain_level);
                        self.stage = AhdsrStage::Sustain;
                    }
                }
                self.level
            }
            AhdsrStage::Decay => {
                let len = self.params.decay_samples;
                let target = scrub_f32(self.velocity * self.params.sustain_level);
                if len == 0 {
                    self.level = target;
                    self.stage_pos = 0;
                    self.stage = AhdsrStage::Sustain;
                    return self.level;
                }
                let step = self.stage_pos.saturating_add(1);
                let t = (step as f32) / (len as f32);
                let remaining = shape_progress(1.0 - t, 1.0 + self.params.curve * 0.8);
                self.level = clamp_unit(target + (self.stage_start_level - target) * remaining);
                self.stage_pos = step;
                if step >= len {
                    self.level = target;
                    self.stage_pos = 0;
                    self.stage = AhdsrStage::Sustain;
                }
                self.level
            }
            AhdsrStage::Sustain => {
                self.level = clamp_unit(self.velocity * self.params.sustain_level);
                self.level
            }
            AhdsrStage::Release => {
                let len = self.params.release_samples;
                if len == 0 {
                    self.level = 0.0;
                    self.stage_pos = 0;
                    self.stage = AhdsrStage::Idle;
                    return 0.0;
                }
                let step = self.stage_pos.saturating_add(1);
                let remaining = shape_progress(
                    1.0 - (step as f32) / (len as f32),
                    1.0 + self.params.curve * 0.8,
                );
                self.level = clamp_unit(self.stage_start_level * remaining);
                self.stage_pos = step;
                if step >= len {
                    self.level = 0.0;
                    self.stage_pos = 0;
                    self.stage = AhdsrStage::Idle;
                }
                self.level
            }
        }
    }

    /// Fill a 64-sample block with consecutive envelope values.
    pub fn fill_block(&mut self, out: &mut [f32; BLOCK_FRAMES]) {
        for sample in out.iter_mut() {
            *sample = self.next_sample();
        }
        let _ = scrub_non_finite_block(out);
    }
}

impl Default for AhdsrEnvelope {
    fn default() -> Self {
        Self::new(AhdsrParams::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ahdsr_curve_shapes_attack_decay_and_release_while_zero_ms_is_instant() {
        let mut instant = AhdsrEnvelope::new(AhdsrParams::new(0, 0, 0, 0.5, 0).with_curve(0.7));
        instant.trigger(1.0);
        assert_eq!(instant.stage(), AhdsrStage::Sustain);
        assert!((instant.next_sample() - 0.5).abs() < 1e-5);
        instant.release();
        assert_eq!(instant.stage(), AhdsrStage::Idle);
        assert_eq!(instant.next_sample(), 0.0);

        let mut linear = AhdsrEnvelope::new(AhdsrParams::new(8, 0, 0, 1.0, 8));
        let mut curved = AhdsrEnvelope::new(AhdsrParams::new(8, 0, 0, 1.0, 8).with_curve(0.8));
        linear.trigger(1.0);
        curved.trigger(1.0);
        for _ in 0..4 {
            let _ = linear.next_sample();
            let _ = curved.next_sample();
        }
        let lin_mid = linear.current_level();
        let curved_mid = curved.current_level();
        assert!((lin_mid - 0.5).abs() < 1e-3, "linear mid={lin_mid}");
        assert!(
            curved_mid > lin_mid + 0.05,
            "positive attack curve must rise faster (curved={curved_mid}, linear={lin_mid})"
        );

        let mut lin_decay = AhdsrEnvelope::new(AhdsrParams::new(0, 0, 8, 0.0, 8));
        let mut curve_decay = AhdsrEnvelope::new(AhdsrParams::new(0, 0, 8, 0.0, 8).with_curve(0.8));
        lin_decay.trigger(1.0);
        curve_decay.trigger(1.0);
        assert_eq!(lin_decay.stage(), AhdsrStage::Decay);
        for _ in 0..4 {
            let _ = lin_decay.next_sample();
            let _ = curve_decay.next_sample();
        }
        assert!((lin_decay.current_level() - 0.5).abs() < 1e-3);
        assert!(
            curve_decay.current_level() < lin_decay.current_level() - 0.05,
            "positive decay curve must decay faster"
        );

        let mut lin_rel = AhdsrEnvelope::new(AhdsrParams::new(0, 0, 0, 1.0, 8));
        let mut curve_rel = AhdsrEnvelope::new(AhdsrParams::new(0, 0, 0, 1.0, 8).with_curve(0.8));
        lin_rel.trigger(1.0);
        curve_rel.trigger(1.0);
        lin_rel.release();
        curve_rel.release();
        for _ in 0..4 {
            let _ = lin_rel.next_sample();
            let _ = curve_rel.next_sample();
        }
        assert!((lin_rel.current_level() - 0.5).abs() < 1e-3);
        assert!(curve_rel.current_level() < lin_rel.current_level() - 0.05);
    }

    #[test]
    fn ahdsr_curve_is_clamped_and_non_finite_safe() {
        let params = AhdsrParams::new(4, 0, 4, 0.5, 4).with_curve(9.0);
        let env = AhdsrEnvelope::new(params);
        assert_eq!(env.params().curve, 1.0);
        let nan_params = AhdsrParams::new(4, 0, 4, 0.5, 4).with_curve(f32::NAN);
        let nan_env = AhdsrEnvelope::new(nan_params);
        assert_eq!(nan_env.params().curve, 0.0);
    }
}
