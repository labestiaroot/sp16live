//! Equal-power clickless crossfaders for route switching (`SelectorFade`, 64 samples)
//! and FX slot reordering (`EqualPowerCrossfade`, 441 samples / 10 ms at 44.1 kHz).

use crate::math::{equal_power_gains, scrub_f32, scrub_non_finite_block};
use crate::BLOCK_FRAMES;

/// Fixed 64-sample (1 block) equal-power crossfade length for `SelectorFade` route switching.
pub const SELECTOR_FADE_SAMPLES: usize = BLOCK_FRAMES;

/// Default 441-sample (10 ms @ 44.1 kHz) equal-power crossfade length for clickless FX reorder (`WF-07`/`WF-08`).
pub const FX_REORDER_XFADE_SAMPLES: usize = 441;

/// 64-sample equal-power crossfade state machine for click-free route/source switching.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct SelectorFade {
    current_route: u8,
    previous_route: u8,
    pos: usize,
    active: bool,
}

impl SelectorFade {
    /// Create a settled `SelectorFade` on route `0`.
    #[inline]
    pub const fn new() -> Self {
        Self::with_route(0)
    }

    /// Create a settled `SelectorFade` on an initial route index.
    #[inline]
    pub const fn with_route(route: u8) -> Self {
        Self {
            current_route: route,
            previous_route: route,
            pos: SELECTOR_FADE_SAMPLES,
            active: false,
        }
    }

    /// Trigger a 64-sample crossfade from the previous signal to the new signal.
    #[inline]
    pub fn start(&mut self) {
        self.pos = 0;
        self.active = true;
    }

    /// Alias for [`Self::start`].
    #[inline]
    pub fn trigger(&mut self) {
        self.start();
    }

    /// Switch to `next_route`, arming a 64-sample click-free crossfade if the route changed.
    #[inline]
    pub fn switch_to(&mut self, next_route: u8) {
        if next_route != self.current_route {
            self.previous_route = self.current_route;
            self.current_route = next_route;
            self.pos = 0;
            self.active = true;
        }
    }

    /// Currently targeted route index.
    #[inline]
    pub const fn current_route(&self) -> u8 {
        self.current_route
    }

    /// Previous route index being faded out.
    #[inline]
    pub const fn previous_route(&self) -> u8 {
        self.previous_route
    }

    /// Returns `true` while a 64-sample crossfade is in progress.
    #[inline]
    pub const fn is_fading(&self) -> bool {
        self.active
    }

    /// Remaining samples in the active crossfade (`0` when settled).
    #[inline]
    pub const fn remaining_samples(&self) -> usize {
        if self.active {
            SELECTOR_FADE_SAMPLES.saturating_sub(self.pos)
        } else {
            0
        }
    }

    /// Normalized fade progress in `[0.0, 1.0]`.
    #[inline]
    pub fn progress(&self) -> f32 {
        if !self.active || self.pos >= SELECTOR_FADE_SAMPLES {
            1.0
        } else {
            (self.pos as f32) / (SELECTOR_FADE_SAMPLES as f32)
        }
    }

    /// Immediately settle on the current route with zero remaining fade.
    #[inline]
    pub fn reset(&mut self) {
        self.previous_route = self.current_route;
        self.pos = SELECTOR_FADE_SAMPLES;
        self.active = false;
    }

    /// Advance by one sample and return equal-power gains `(gain_from, gain_to)`
    /// satisfying `gain_from^2 + gain_to^2 ~= 1.0`.
    #[inline]
    pub fn next_gains(&mut self) -> (f32, f32) {
        if !self.active {
            return (0.0, 1.0);
        }
        let step = self.pos + 1;
        let t = (step as f32) / (SELECTOR_FADE_SAMPLES as f32);
        self.pos = step;
        if self.pos >= SELECTOR_FADE_SAMPLES {
            self.active = false;
            self.previous_route = self.current_route;
        }
        equal_power_gains(t)
    }

    /// Process a 64-sample mono block crossfading from `from` to `to` into `out`.
    pub fn process_block_mono(
        &mut self,
        from: &[f32; BLOCK_FRAMES],
        to: &[f32; BLOCK_FRAMES],
        out: &mut [f32; BLOCK_FRAMES],
    ) {
        for i in 0..BLOCK_FRAMES {
            let (ga, gb) = self.next_gains();
            let a = scrub_f32(from[i]);
            let b = scrub_f32(to[i]);
            out[i] = a * ga + b * gb;
        }
        let _ = scrub_non_finite_block(out);
    }

    /// Process a 64-sample stereo block crossfading from `(from_l, from_r)` to `(to_l, to_r)`.
    pub fn process_block_stereo(
        &mut self,
        from_l: &[f32; BLOCK_FRAMES],
        from_r: &[f32; BLOCK_FRAMES],
        to_l: &[f32; BLOCK_FRAMES],
        to_r: &[f32; BLOCK_FRAMES],
        out_l: &mut [f32; BLOCK_FRAMES],
        out_r: &mut [f32; BLOCK_FRAMES],
    ) {
        for i in 0..BLOCK_FRAMES {
            let (ga, gb) = self.next_gains();
            out_l[i] = scrub_f32(from_l[i]) * ga + scrub_f32(to_l[i]) * gb;
            out_r[i] = scrub_f32(from_r[i]) * ga + scrub_f32(to_r[i]) * gb;
        }
        let _ = scrub_non_finite_block(out_l);
        let _ = scrub_non_finite_block(out_r);
    }
}

impl Default for SelectorFade {
    fn default() -> Self {
        Self::new()
    }
}

/// Configurable-length equal-power crossfade defaulting to `441` samples (`10 ms` @ `44.1 kHz`)
/// for clickless FX slot reordering and hot-swapping (`WF-07` / `WF-08`).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct EqualPowerCrossfade {
    length: usize,
    pos: usize,
    active: bool,
}

impl EqualPowerCrossfade {
    /// Create a settled `EqualPowerCrossfade` with the canonical `441`-sample (`10 ms`) window.
    #[inline]
    pub const fn new() -> Self {
        Self::with_length(FX_REORDER_XFADE_SAMPLES)
    }

    /// Create a settled `EqualPowerCrossfade` with a custom length (`>= 1` sample).
    #[inline]
    pub const fn with_length(length: usize) -> Self {
        let len = if length == 0 { 1 } else { length };
        Self {
            length: len,
            pos: len,
            active: false,
        }
    }

    /// Configured crossfade length in samples.
    #[inline]
    pub const fn length_samples(&self) -> usize {
        self.length
    }

    /// Start a crossfade from branch `A` (old graph) to branch `B` (new graph).
    #[inline]
    pub fn start(&mut self) {
        self.pos = 0;
        self.active = true;
    }

    /// Alias for [`Self::start`].
    #[inline]
    pub fn trigger(&mut self) {
        self.start();
    }

    /// Returns `true` while crossfade is still ramping.
    #[inline]
    pub const fn is_active(&self) -> bool {
        self.active
    }

    /// Remaining crossfade samples (`0` once settled on branch `B`).
    #[inline]
    pub const fn remaining_samples(&self) -> usize {
        if self.active {
            self.length.saturating_sub(self.pos)
        } else {
            0
        }
    }

    /// Normalized progress in `[0.0, 1.0]`.
    #[inline]
    pub fn progress(&self) -> f32 {
        if !self.active || self.pos >= self.length {
            1.0
        } else {
            (self.pos as f32) / (self.length as f32)
        }
    }

    /// Immediately settle on branch `B`.
    #[inline]
    pub fn reset(&mut self) {
        self.pos = self.length;
        self.active = false;
    }

    /// Advance one sample and return equal-power gains `(gain_a, gain_b)`.
    #[inline]
    pub fn next_gains(&mut self) -> (f32, f32) {
        if !self.active {
            return (0.0, 1.0);
        }
        let step = self.pos + 1;
        let t = (step as f32) / (self.length as f32);
        self.pos = step;
        if self.pos >= self.length {
            self.active = false;
        }
        equal_power_gains(t)
    }

    /// Crossfade arbitrary-length mono slices from `a` to `b` into `out`.
    pub fn process_slices(&mut self, a: &[f32], b: &[f32], out: &mut [f32]) {
        let frames = a.len().min(b.len()).min(out.len());
        for i in 0..frames {
            let (ga, gb) = self.next_gains();
            out[i] = scrub_f32(a[i]) * ga + scrub_f32(b[i]) * gb;
        }
        let _ = scrub_non_finite_block(&mut out[..frames]);
    }

    /// Crossfade a stereo 64-frame block from `(a_l, a_r)` to `(b_l, b_r)` into `(out_l, out_r)`.
    pub fn process_block_stereo(
        &mut self,
        a_l: &[f32; BLOCK_FRAMES],
        a_r: &[f32; BLOCK_FRAMES],
        b_l: &[f32; BLOCK_FRAMES],
        b_r: &[f32; BLOCK_FRAMES],
        out_l: &mut [f32; BLOCK_FRAMES],
        out_r: &mut [f32; BLOCK_FRAMES],
    ) {
        for i in 0..BLOCK_FRAMES {
            let (ga, gb) = self.next_gains();
            out_l[i] = scrub_f32(a_l[i]) * ga + scrub_f32(b_l[i]) * gb;
            out_r[i] = scrub_f32(a_r[i]) * ga + scrub_f32(b_r[i]) * gb;
        }
        let _ = scrub_non_finite_block(out_l);
        let _ = scrub_non_finite_block(out_r);
    }
}

impl Default for EqualPowerCrossfade {
    fn default() -> Self {
        Self::new()
    }
}
