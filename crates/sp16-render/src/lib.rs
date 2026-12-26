#![deny(unsafe_code)]

use sp16_core::SPI_LED_RGB_MAX;
use sp16_ui::{RectI16, RenderPlan, SCREEN_H, SCREEN_W};

pub const MAX_DAMAGE_RECTS: usize = 16;

#[derive(Clone, Eq, PartialEq, Debug)]
pub struct DamageTracker {
    rects: [RectI16; MAX_DAMAGE_RECTS],
    len: usize,
}

impl DamageTracker {
    #[inline]
    pub const fn new() -> Self {
        Self {
            rects: [RectI16::new(0, 0, 0, 0); MAX_DAMAGE_RECTS],
            len: 0,
        }
    }

    #[inline]
    pub fn rects(&self) -> &[RectI16] {
        &self.rects[..self.len]
    }

    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    #[inline]
    pub fn clear(&mut self) {
        self.len = 0;
    }

    pub fn mark_full_screen(&mut self) {
        self.rects[0] = RectI16::FULL_SCREEN;
        self.len = 1;
    }

    pub fn mark_dirty(&mut self, raw: RectI16) {
        let mut rect = raw.clamp_to_screen();
        if rect.is_empty() {
            return;
        }

        let mut merged_any = true;
        while merged_any {
            merged_any = false;
            let mut idx = 0;
            while idx < self.len {
                if self.rects[idx].intersects(rect) {
                    rect = self.rects[idx].union(rect).clamp_to_screen();
                    self.len -= 1;
                    self.rects[idx] = self.rects[self.len];
                    merged_any = true;
                } else {
                    idx += 1;
                }
            }
        }

        if self.len < MAX_DAMAGE_RECTS {
            self.rects[self.len] = rect;
            self.len += 1;
            return;
        }

        let mut best_idx = 0;
        let mut best_overhead = u32::MAX;
        for (idx, existing) in self.rects[..self.len].iter().enumerate() {
            let candidate = existing.union(rect);
            let overhead = candidate.area().saturating_sub(existing.area());
            if overhead < best_overhead {
                best_overhead = overhead;
                best_idx = idx;
            }
        }
        self.rects[best_idx] = self.rects[best_idx].union(rect).clamp_to_screen();
    }
}

impl Default for DamageTracker {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum RenderError {
    TooManyDamageRects(usize),
    RectOutOfBounds(RectI16),
    UnsafeLedLevel(u8),
}

pub trait RendererBackend {
    type Error;

    fn submit(&mut self, plan: &RenderPlan, damage: &[RectI16]) -> Result<usize, Self::Error>;
}

#[derive(Copy, Clone, Eq, PartialEq, Debug, Default)]
pub struct HeadlessRenderer {
    frames_submitted: u64,
    commands_executed: u64,
    last_revision: u64,
}

impl HeadlessRenderer {
    #[inline]
    pub const fn new() -> Self {
        Self {
            frames_submitted: 0,
            commands_executed: 0,
            last_revision: 0,
        }
    }

    #[inline]
    pub const fn frames_submitted(&self) -> u64 {
        self.frames_submitted
    }

    #[inline]
    pub const fn commands_executed(&self) -> u64 {
        self.commands_executed
    }

    #[inline]
    pub const fn last_revision(&self) -> u64 {
        self.last_revision
    }
}

impl RendererBackend for HeadlessRenderer {
    type Error = RenderError;

    fn submit(&mut self, plan: &RenderPlan, damage: &[RectI16]) -> Result<usize, Self::Error> {
        if damage.len() > MAX_DAMAGE_RECTS {
            return Err(RenderError::TooManyDamageRects(damage.len()));
        }
        for &rect in damage {
            if rect.x < 0
                || rect.y < 0
                || rect.right() > i32::from(SCREEN_W)
                || rect.bottom() > i32::from(SCREEN_H)
            {
                return Err(RenderError::RectOutOfBounds(rect));
            }
        }
        for rgb in plan
            .lamp_frame
            .pads_rgb
            .iter()
            .chain(plan.lamp_frame.step_rgb.iter())
        {
            for &ch in rgb {
                if ch > SPI_LED_RGB_MAX {
                    return Err(RenderError::UnsafeLedLevel(ch));
                }
            }
        }

        let cmd_count = plan.commands.len();
        self.frames_submitted = self.frames_submitted.saturating_add(1);
        self.commands_executed = self.commands_executed.saturating_add(cmd_count as u64);
        self.last_revision = plan.frame_revision;
        Ok(cmd_count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sp16_core::{LampFrame, ScreenId};
    use sp16_ui::{ColorRgba8, DrawCmd};

    #[test]
    fn damage_tracker_coalesces_and_never_exceeds_16_rects() {
        let mut tracker = DamageTracker::new();
        for row in 0..10i16 {
            for col in 0..5i16 {
                tracker.mark_dirty(RectI16::new(col * 150, row * 45, 20, 20));
            }
        }
        assert!(!tracker.is_empty());
        assert!(tracker.rects().len() <= MAX_DAMAGE_RECTS);

        tracker.clear();
        tracker.mark_dirty(RectI16::new(10, 10, 40, 40));
        tracker.mark_dirty(RectI16::new(30, 30, 40, 40));
        assert_eq!(tracker.rects(), &[RectI16::new(10, 10, 60, 60)]);
    }

    #[test]
    fn headless_renderer_accepts_valid_plan_and_damage() {
        let plan = RenderPlan {
            frame_revision: 1,
            active_screen: ScreenId::Home,
            full_redraw: true,
            dirty_rects: vec![RectI16::FULL_SCREEN],
            commands: vec![DrawCmd::Clear {
                color: ColorRgba8::rgb(0, 0, 0),
            }],
            touch_targets: vec![RectI16::new(0, 416, 200, 64)],
            lamp_frame: LampFrame::new(),
        };
        let mut tracker = DamageTracker::new();
        tracker.mark_full_screen();

        let mut backend = HeadlessRenderer::new();
        let submitted = backend.submit(&plan, tracker.rects());
        assert_eq!(submitted, Ok(1));
        assert_eq!(backend.frames_submitted(), 1);
    }
}
