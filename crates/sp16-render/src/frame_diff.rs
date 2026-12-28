//! Automatic order-preserving `FrameDiff` dirty-rectangle engine for `RenderPlan`
//! and `ProRenderPlan`.
//!
//! Compares each command's 64-bit FNV-1a fingerprint and screen-clamped bounding box
//! against the previous frame, emitting minimal coalesced `DamageTracker` rectangles
//! and guaranteeing `0` raster work on idle frames.

use sp16_core::ScreenId;
use sp16_ui::{ColorRgba8, DrawCmd, RectI16, RenderPlan, SCREEN_H, SCREEN_W};

use crate::pro::{ProDrawCmd, ProRenderPlan};
use crate::DamageTracker;

const FNV_OFFSET_BASIS: u64 = 0xCBF2_9CE4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01B3;

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
struct CmdFingerprint {
    hash: u64,
    bounds: RectI16,
}

/// Stateful order-preserving command differ emitting minimal `DamageTracker` rectangles.
#[derive(Clone, Debug, Default)]
pub struct FrameDiff {
    prev: Vec<CmdFingerprint>,
    scratch: Vec<CmdFingerprint>,
    prev_screen: Option<ScreenId>,
    initialized: bool,
    idle_frames_skipped: u64,
    total_frames_diffed: u64,
}

impl FrameDiff {
    pub fn new() -> Self {
        Self {
            prev: Vec::with_capacity(128),
            scratch: Vec::with_capacity(128),
            prev_screen: None,
            initialized: false,
            idle_frames_skipped: 0,
            total_frames_diffed: 0,
        }
    }

    /// Forces the next diffed frame to emit a full-screen redraw.
    pub fn reset(&mut self) {
        self.prev.clear();
        self.prev_screen = None;
        self.initialized = false;
    }

    #[inline]
    pub const fn idle_frames_skipped(&self) -> u64 {
        self.idle_frames_skipped
    }

    #[inline]
    pub const fn total_frames_diffed(&self) -> u64 {
        self.total_frames_diffed
    }

    /// Computes minimal dirty rectangles for a legacy `RenderPlan`.
    pub fn diff_render_plan(&mut self, plan: &RenderPlan) -> DamageTracker {
        self.scratch.clear();
        self.scratch.reserve(plan.commands.len());
        for cmd in &plan.commands {
            self.scratch.push(CmdFingerprint {
                hash: hash_draw_cmd(cmd),
                bounds: draw_cmd_bounds(cmd),
            });
        }
        self.finalize_diff(plan.active_screen, plan.full_redraw)
    }

    /// Computes minimal dirty rectangles for a `ProRenderPlan`.
    pub fn diff_pro_plan(&mut self, plan: &ProRenderPlan) -> DamageTracker {
        self.scratch.clear();
        self.scratch.reserve(plan.commands.len());
        let mut clip_stack: Vec<RectI16> = Vec::with_capacity(4);
        let mut cur_clip = RectI16::FULL_SCREEN;

        for cmd in &plan.commands {
            let bounds = match cmd {
                ProDrawCmd::PushClip { rect } => {
                    let next = cur_clip.intersect(rect.clamp_to_screen());
                    clip_stack.push(cur_clip);
                    cur_clip = next;
                    next
                }
                ProDrawCmd::PopClip => {
                    let old = cur_clip;
                    cur_clip = clip_stack.pop().unwrap_or(RectI16::FULL_SCREEN);
                    old
                }
                _ => cmd.bounds().intersect(cur_clip),
            };
            self.scratch.push(CmdFingerprint {
                hash: hash_pro_cmd(cmd, cur_clip),
                bounds,
            });
        }
        self.finalize_diff(plan.active_screen, plan.full_redraw)
    }

    fn finalize_diff(&mut self, screen: ScreenId, force_full: bool) -> DamageTracker {
        self.total_frames_diffed = self.total_frames_diffed.saturating_add(1);
        let mut tracker = DamageTracker::new();

        let screen_changed = self.prev_screen != Some(screen);
        if !self.initialized || force_full || screen_changed {
            tracker.mark_full_screen();
            std::mem::swap(&mut self.prev, &mut self.scratch);
            self.prev_screen = Some(screen);
            self.initialized = true;
            return tracker;
        }

        if self.prev == self.scratch {
            self.idle_frames_skipped = self.idle_frames_skipped.saturating_add(1);
            return tracker;
        }

        if self.prev.len() == self.scratch.len() {
            // In-place update fast path: only dirty commands that changed at index `i`.
            for (old_fp, new_fp) in self.prev.iter().zip(self.scratch.iter()) {
                if old_fp != new_fp {
                    if !old_fp.bounds.is_empty() {
                        tracker.mark_dirty(old_fp.bounds);
                    }
                    if !new_fp.bounds.is_empty() {
                        tracker.mark_dirty(new_fp.bounds);
                    }
                }
            }
        } else {
            // Order-preserving prefix/suffix diff for insertions/removals (modals, dynamic lists).
            let min_len = self.prev.len().min(self.scratch.len());
            let mut prefix = 0usize;
            while prefix < min_len && self.prev[prefix] == self.scratch[prefix] {
                prefix += 1;
            }
            let max_suffix = min_len - prefix;
            let mut suffix = 0usize;
            while suffix < max_suffix
                && self.prev[self.prev.len() - 1 - suffix]
                    == self.scratch[self.scratch.len() - 1 - suffix]
            {
                suffix += 1;
            }

            let old_end = self.prev.len() - suffix;
            for fp in &self.prev[prefix..old_end] {
                if !fp.bounds.is_empty() {
                    tracker.mark_dirty(fp.bounds);
                }
            }
            let new_end = self.scratch.len() - suffix;
            for fp in &self.scratch[prefix..new_end] {
                if !fp.bounds.is_empty() {
                    tracker.mark_dirty(fp.bounds);
                }
            }
        }

        std::mem::swap(&mut self.prev, &mut self.scratch);
        self.prev_screen = Some(screen);
        tracker
    }
}

struct Fnv64(u64);

impl Fnv64 {
    #[inline]
    const fn new() -> Self {
        Self(FNV_OFFSET_BASIS)
    }

    #[inline]
    fn write_bytes(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 ^= u64::from(b);
            self.0 = self.0.wrapping_mul(FNV_PRIME);
        }
    }

    #[inline]
    fn u8(&mut self, v: u8) {
        self.write_bytes(&[v]);
    }

    #[inline]
    fn i16(&mut self, v: i16) {
        self.write_bytes(&v.to_le_bytes());
    }

    #[inline]
    fn u16(&mut self, v: u16) {
        self.write_bytes(&v.to_le_bytes());
    }

    #[inline]
    fn f32(&mut self, v: f32) {
        let bits = if v == 0.0 { 0u32 } else { v.to_bits() };
        self.write_bytes(&bits.to_le_bytes());
    }

    #[inline]
    fn rect(&mut self, r: RectI16) {
        self.i16(r.x);
        self.i16(r.y);
        self.u16(r.w);
        self.u16(r.h);
    }

    #[inline]
    fn color(&mut self, c: ColorRgba8) {
        self.write_bytes(&[c.r, c.g, c.b, c.a]);
    }

    #[inline]
    const fn finish(self) -> u64 {
        self.0
    }
}

fn draw_cmd_bounds(cmd: &DrawCmd) -> RectI16 {
    match cmd {
        DrawCmd::Clear { .. } => RectI16::FULL_SCREEN,
        DrawCmd::FillRect { rect, .. }
        | DrawCmd::StrokeRect { rect, .. }
        | DrawCmd::TextLabel { rect, .. }
        | DrawCmd::FillRoundedRect { rect, .. }
        | DrawCmd::StrokeRoundedRect { rect, .. }
        | DrawCmd::FillGradientRect { rect, .. }
        | DrawCmd::Polyline { bounds: rect, .. }
        | DrawCmd::Waveform { rect, .. }
        | DrawCmd::Icon { rect, .. }
        | DrawCmd::StyledText { rect, .. }
        | DrawCmd::BlitRgba { rect, .. }
        | DrawCmd::ConsoleFader { rect, .. }
        | DrawCmd::LedMeter { rect, .. }
        | DrawCmd::FooterSlider { rect, .. } => rect.clamp_to_screen(),
        DrawCmd::DropShadow { rect, blur, .. } => {
            let blur = f32::from((*blur).min(64));
            let pad = (blur * 1.25).ceil() as i32;
            let x0 = (i32::from(rect.x) - pad).clamp(0, i32::from(SCREEN_W));
            let y0 = (i32::from(rect.y) - pad).clamp(0, i32::from(SCREEN_H));
            let x1 = (rect.right() + pad).clamp(0, i32::from(SCREEN_W));
            let y1 = (rect.bottom() + pad).clamp(0, i32::from(SCREEN_H));
            if x1 <= x0 || y1 <= y0 {
                RectI16::new(0, 0, 0, 0)
            } else {
                RectI16::new(x0 as i16, y0 as i16, (x1 - x0) as u16, (y1 - y0) as u16)
            }
        }
        DrawCmd::KnobArc { cx, cy, radius, .. } | DrawCmd::MiniRingKnob { cx, cy, radius, .. } => {
            let r = i32::from(*radius).saturating_add(4);
            let x0 = (i32::from(*cx) - r).clamp(0, i32::from(SCREEN_W));
            let y0 = (i32::from(*cy) - r).clamp(0, i32::from(SCREEN_H));
            let x1 = (i32::from(*cx) + r + 1).clamp(0, i32::from(SCREEN_W));
            let y1 = (i32::from(*cy) + r + 1).clamp(0, i32::from(SCREEN_H));
            if x1 <= x0 || y1 <= y0 {
                RectI16::new(0, 0, 0, 0)
            } else {
                RectI16::new(x0 as i16, y0 as i16, (x1 - x0) as u16, (y1 - y0) as u16)
            }
        }
        DrawCmd::Crosshair { cx, cy, radius, .. } => {
            let r = i32::from(*radius).saturating_add(2);
            let x0 = (i32::from(*cx) - r).clamp(0, i32::from(SCREEN_W));
            let y0 = (i32::from(*cy) - r).clamp(0, i32::from(SCREEN_H));
            let x1 = (i32::from(*cx) + r + 1).clamp(0, i32::from(SCREEN_W));
            let y1 = (i32::from(*cy) + r + 1).clamp(0, i32::from(SCREEN_H));
            if x1 <= x0 || y1 <= y0 {
                RectI16::new(0, 0, 0, 0)
            } else {
                RectI16::new(x0 as i16, y0 as i16, (x1 - x0) as u16, (y1 - y0) as u16)
            }
        }
    }
}

fn hash_draw_cmd(cmd: &DrawCmd) -> u64 {
    let mut h = Fnv64::new();
    match cmd {
        DrawCmd::Clear { color } => {
            h.u8(1);
            h.color(*color);
        }
        DrawCmd::FillRect { rect, color } => {
            h.u8(2);
            h.rect(*rect);
            h.color(*color);
        }
        DrawCmd::StrokeRect {
            rect,
            color,
            thickness,
        } => {
            h.u8(3);
            h.rect(*rect);
            h.color(*color);
            h.u8(*thickness);
        }
        DrawCmd::TextLabel {
            rect,
            text,
            color,
            size,
        } => {
            h.u8(4);
            h.rect(*rect);
            h.color(*color);
            h.u8(size.px());
            h.write_bytes(text.as_bytes());
        }
        DrawCmd::Crosshair {
            cx,
            cy,
            radius,
            color,
        } => {
            h.u8(5);
            h.i16(*cx);
            h.i16(*cy);
            h.u16(*radius);
            h.color(*color);
        }
        DrawCmd::FillRoundedRect {
            rect,
            radius,
            color,
        } => {
            h.u8(6);
            h.rect(*rect);
            h.u8(*radius);
            h.color(*color);
        }
        DrawCmd::StrokeRoundedRect {
            rect,
            radius,
            stroke_width,
            color,
        } => {
            h.u8(7);
            h.rect(*rect);
            h.u8(*radius);
            h.u8(*stroke_width);
            h.color(*color);
        }
        DrawCmd::FillGradientRect {
            rect,
            radius,
            top_color,
            bottom_color,
        } => {
            h.u8(8);
            h.rect(*rect);
            h.u8(*radius);
            h.color(*top_color);
            h.color(*bottom_color);
        }
        DrawCmd::DropShadow {
            rect,
            radius,
            blur,
            color,
        } => {
            h.u8(9);
            h.rect(*rect);
            h.u8(*radius);
            h.u8(*blur);
            h.color(*color);
        }
        DrawCmd::Polyline {
            bounds,
            points,
            thickness,
            color,
            fill_under,
        } => {
            h.u8(10);
            h.rect(*bounds);
            h.u8(*thickness);
            h.color(*color);
            match fill_under {
                Some(fc) => {
                    h.u8(1);
                    h.color(*fc);
                }
                None => h.u8(0),
            }
            h.u16(points.len().min(usize::from(u16::MAX)) as u16);
            for &(px, py) in points {
                h.i16(px);
                h.i16(py);
            }
        }
        DrawCmd::KnobArc {
            cx,
            cy,
            radius,
            value_01,
            bipolar,
            accent,
            track_bg,
        } => {
            h.u8(11);
            h.i16(*cx);
            h.i16(*cy);
            h.u8(*radius);
            h.f32(*value_01);
            h.u8(u8::from(*bipolar));
            h.color(*accent);
            h.color(*track_bg);
        }
        DrawCmd::Waveform {
            rect,
            peaks,
            fill_color,
            crest_color,
            zero_color,
        } => {
            h.u8(12);
            h.rect(*rect);
            h.color(*fill_color);
            h.color(*crest_color);
            h.color(*zero_color);
            h.u16(peaks.len().min(usize::from(u16::MAX)) as u16);
            for &(lo, hi) in peaks {
                h.write_bytes(&[lo as u8, hi as u8]);
            }
        }
        DrawCmd::Icon { icon, rect, color } => {
            h.u8(13);
            h.u8(*icon as u8);
            h.rect(*rect);
            h.color(*color);
        }
        DrawCmd::StyledText {
            rect,
            text,
            style,
            align,
            color,
        } => {
            h.u8(14);
            h.rect(*rect);
            h.u8(*style as u8);
            h.u8(*align as u8);
            h.color(*color);
            h.write_bytes(text.as_bytes());
        }
        DrawCmd::BlitRgba {
            rect,
            width,
            height,
            pixels,
        } => {
            h.u8(15);
            h.rect(*rect);
            h.u16(*width);
            h.u16(*height);
            h.write_bytes(pixels);
        }
        DrawCmd::ConsoleFader {
            rect,
            value_01,
            active,
        } => {
            h.u8(16);
            h.rect(*rect);
            h.f32(*value_01);
            h.u8(u8::from(*active));
        }
        DrawCmd::LedMeter {
            rect,
            level_01,
            peak_01,
            low_color,
            mid_color,
            high_color,
        } => {
            h.u8(17);
            h.rect(*rect);
            h.f32(*level_01);
            h.f32(*peak_01);
            h.color(*low_color);
            h.color(*mid_color);
            h.color(*high_color);
        }
        DrawCmd::MiniRingKnob {
            cx,
            cy,
            radius,
            value_01,
            bipolar,
            letter,
            active_arc,
            bg,
        } => {
            h.u8(18);
            h.i16(*cx);
            h.i16(*cy);
            h.u8(*radius);
            h.f32(*value_01);
            h.u8(u8::from(*bipolar));
            h.write_bytes(&(*letter as u32).to_le_bytes());
            h.color(*active_arc);
            h.color(*bg);
        }
        DrawCmd::FooterSlider {
            rect,
            value_01,
            bipolar,
            stepped_enum,
            active_color,
            track_color,
        } => {
            h.u8(19);
            h.rect(*rect);
            h.f32(*value_01);
            h.u8(u8::from(*bipolar));
            h.u8(u8::from(*stepped_enum));
            h.color(*active_color);
            h.color(*track_color);
        }
    }
    h.finish()
}

fn hash_pro_cmd(cmd: &ProDrawCmd, active_clip: RectI16) -> u64 {
    let mut h = Fnv64::new();
    h.rect(active_clip);
    match cmd {
        ProDrawCmd::Clear { color } => {
            h.u8(10);
            h.color(*color);
        }
        ProDrawCmd::FillRect { rect, color } => {
            h.u8(11);
            h.rect(*rect);
            h.color(*color);
        }
        ProDrawCmd::StrokeRect {
            rect,
            color,
            thickness,
        } => {
            h.u8(12);
            h.rect(*rect);
            h.color(*color);
            h.u8(*thickness);
        }
        ProDrawCmd::FillRoundedRect {
            rect,
            radius_px,
            color,
        } => {
            h.u8(13);
            h.rect(*rect);
            h.f32(*radius_px);
            h.color(*color);
        }
        ProDrawCmd::StrokeRoundedRect {
            rect,
            radius_px,
            stroke_px,
            color,
        } => {
            h.u8(14);
            h.rect(*rect);
            h.f32(*radius_px);
            h.f32(*stroke_px);
            h.color(*color);
        }
        ProDrawCmd::FillVerticalGradient {
            rect,
            radius_px,
            top_color,
            bottom_color,
        } => {
            h.u8(15);
            h.rect(*rect);
            h.f32(*radius_px);
            h.color(*top_color);
            h.color(*bottom_color);
        }
        ProDrawCmd::DropShadow {
            rect,
            radius_px,
            blur_px,
            color,
        } => {
            h.u8(16);
            h.rect(*rect);
            h.f32(*radius_px);
            h.f32(*blur_px);
            h.color(*color);
        }
        ProDrawCmd::LineAa {
            x0,
            y0,
            x1,
            y1,
            thickness,
            color,
        } => {
            h.u8(17);
            h.f32(*x0);
            h.f32(*y0);
            h.f32(*x1);
            h.f32(*y1);
            h.f32(*thickness);
            h.color(*color);
        }
        ProDrawCmd::PolylineAa {
            bounds,
            points,
            thickness,
            color,
            fill_under_color,
        } => {
            h.u8(18);
            h.rect(*bounds);
            h.f32(*thickness);
            h.color(*color);
            match fill_under_color {
                Some(fc) => {
                    h.u8(1);
                    h.color(*fc);
                }
                None => h.u8(0),
            }
            h.u16(points.len().min(usize::from(u16::MAX)) as u16);
            for &(px, py) in points {
                h.f32(px);
                h.f32(py);
            }
        }
        ProDrawCmd::ArcAa {
            cx,
            cy,
            radius,
            thickness,
            start_deg,
            end_deg,
            color,
        } => {
            h.u8(19);
            h.f32(*cx);
            h.f32(*cy);
            h.f32(*radius);
            h.f32(*thickness);
            h.f32(*start_deg);
            h.f32(*end_deg);
            h.color(*color);
        }
        ProDrawCmd::KnobArc {
            cx,
            cy,
            radius,
            value_01,
            bipolar,
            accent,
            track_bg,
        } => {
            h.u8(20);
            h.f32(*cx);
            h.f32(*cy);
            h.f32(*radius);
            h.f32(*value_01);
            h.u8(u8::from(*bipolar));
            h.color(*accent);
            h.color(*track_bg);
        }
        ProDrawCmd::Waveform {
            rect,
            peaks,
            fill_color,
            crest_color,
            zero_color,
        } => {
            h.u8(21);
            h.rect(*rect);
            h.color(*fill_color);
            h.color(*crest_color);
            h.color(*zero_color);
            h.u16(peaks.len().min(usize::from(u16::MAX)) as u16);
            for &(lo, hi) in peaks {
                h.write_bytes(&[lo as u8, hi as u8]);
            }
        }
        ProDrawCmd::Icon { icon, rect, color } => {
            h.u8(22);
            h.u8(*icon as u8);
            h.rect(*rect);
            h.color(*color);
        }
        ProDrawCmd::Text {
            rect,
            text,
            color,
            style,
            align,
            ellipsis,
        } => {
            h.u8(23);
            h.rect(*rect);
            h.color(*color);
            h.u8(*style as u8);
            h.u8(*align as u8);
            h.u8(u8::from(*ellipsis));
            h.write_bytes(text.as_bytes());
        }
        ProDrawCmd::Crosshair {
            cx,
            cy,
            radius,
            color,
        } => {
            h.u8(24);
            h.i16(*cx);
            h.i16(*cy);
            h.u16(*radius);
            h.color(*color);
        }
        ProDrawCmd::BlitRgba {
            dst_rect,
            src_w,
            src_h,
            rgba,
        } => {
            h.u8(25);
            h.rect(*dst_rect);
            h.u16(*src_w);
            h.u16(*src_h);
            h.write_bytes(rgba);
        }
        ProDrawCmd::PushClip { rect } => {
            h.u8(26);
            h.rect(*rect);
        }
        ProDrawCmd::PopClip => {
            h.u8(27);
        }
        ProDrawCmd::DocumentIcon { rect, color } => {
            h.u8(28);
            h.rect(*rect);
            h.color(*color);
        }
        ProDrawCmd::ConsoleFader {
            rect,
            value_01,
            active,
        } => {
            h.u8(29);
            h.rect(*rect);
            h.f32(*value_01);
            h.u8(u8::from(*active));
        }
        ProDrawCmd::LedMeter {
            rect,
            level_01,
            peak_01,
            low_color,
            mid_color,
            high_color,
        } => {
            h.u8(30);
            h.rect(*rect);
            h.f32(*level_01);
            h.f32(*peak_01);
            h.color(*low_color);
            h.color(*mid_color);
            h.color(*high_color);
        }
        ProDrawCmd::MiniRingKnob {
            cx,
            cy,
            radius,
            value_01,
            bipolar,
            letter,
            active_arc,
            bg,
        } => {
            h.u8(31);
            h.f32(*cx);
            h.f32(*cy);
            h.f32(*radius);
            h.f32(*value_01);
            h.u8(u8::from(*bipolar));
            h.write_bytes(&(*letter as u32).to_le_bytes());
            h.color(*active_arc);
            h.color(*bg);
        }
        ProDrawCmd::FooterSlider {
            rect,
            value_01,
            bipolar,
            stepped_enum,
            active_color,
            track_color,
        } => {
            h.u8(32);
            h.rect(*rect);
            h.f32(*value_01);
            h.u8(u8::from(*bipolar));
            h.u8(u8::from(*stepped_enum));
            h.color(*active_color);
            h.color(*track_color);
        }
    }
    h.finish()
}
