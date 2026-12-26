//! Deterministic sample-accurate AHDSR envelope generator (`#![no_std]`, zero alloc).

use crate::math::{clamp_unit, scrub_f32, scrub_non_finite_block};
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
        }
    }

    #[inline]
    fn sanitized(mut self) -> Self {
        self.sustain_level = clamp_unit(self.sustain_level);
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
        }
    }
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
                let len = self.params.attack_samples.max(1);
                let step = self.stage_pos.saturating_add(1);
                let t = (step as f32) / (len as f32);
                self.level = clamp_unit(
                    self.stage_start_level + (self.velocity - self.stage_start_level) * t,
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
                let len = self.params.decay_samples.max(1);
                let target = scrub_f32(self.velocity * self.params.sustain_level);
                let step = self.stage_pos.saturating_add(1);
                let t = (step as f32) / (len as f32);
                self.level =
                    clamp_unit(self.stage_start_level + (target - self.stage_start_level) * t);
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
                let len = self.params.release_samples.max(1);
                let step = self.stage_pos.saturating_add(1);
                let rem_ratio = 1.0 - ((step as f32) / (len as f32));
                self.level = clamp_unit(self.stage_start_level * rem_ratio);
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
