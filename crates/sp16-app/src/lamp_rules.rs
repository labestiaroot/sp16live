//! Expressive SP-16 Front Panel LED Choreography (`TX[1..=107]`, clamped `<= 74`).
//!
//! Pure `#![forbid(unsafe_code)]` LED synthesizer driving:
//! - Steps `1..=16` (`TX[1..=48]`, Panel LEDs `16..=31`): active triggers, cosine-pulsing
//!   p-locked/trigless steps, running white step playhead chase, held-step p-lock highlight,
//!   and 2 Hz pending-pattern blink.
//! - Pads `1..=16` (`TX[49..=96]`, Pad LEDs `0..=15`): rack/track palette, `(1 - t)^4` white
//!   strike flash decay, cosine pulse on solo & Arm Mute Latch staged pads, 2 Hz blink on
//!   queued/pending pattern, and mode-aware colors (`TrackTrigger`, `Mute`, `Slice`,
//!   `Chromatic`/Scale, `Pattern`, `RackSelect`).
//! - Touch Strip 8 LEDs (`TX[98]`): mode-aware meter/cursor for `Pitch`, `Repeat`, `Scratch`,
//!   `User1`, `User2`, plus `Hold` indicator.
//! - Monochrome LEDs (`TX[97..=101]`) & hardware DIM flags (`TX[105..=107]`) via `MonoLed`.

use std::f32::consts::TAU;

use sp16_core::panel::MonoLed;
use sp16_core::{
    DimLevel, LampFrame, PadMode, ScreenId, RACK_COUNT, SPI_DIMMER_MAX, SPI_DIMMER_MIN,
    SPI_LED_RGB_MAX, TRACK_COUNT,
};
use sp16_model::{AppModel, StepKind, TouchStripMode};

/// Duration of the `(1 - t)^4` crisp white pad hit-flash decay in milliseconds.
pub const HIT_FLASH_DURATION_MS: u64 = 180;

/// 16 distinct, studio-calibrated RGB rack colors pre-scaled within `0..=74`.
const RACK_LED_PALETTE: [[u8; 3]; RACK_COUNT] = [
    [74, 24, 6],  // R01: Warm Amber/Orange
    [6, 56, 74],  // R02: Studio Cyan
    [74, 14, 48], // R03: Magenta
    [14, 70, 26], // R04: Emerald
    [70, 56, 6],  // R05: Gold
    [22, 34, 74], // R06: Cobalt Blue
    [74, 12, 12], // R07: Crimson
    [48, 22, 74], // R08: Violet
    [10, 70, 56], // R09: Teal
    [74, 40, 12], // R10: Tangerine
    [44, 70, 10], // R11: Lime
    [70, 28, 62], // R12: Rose
    [16, 48, 74], // R13: Azure
    [74, 64, 24], // R14: Sand Gold
    [58, 16, 74], // R15: Purple
    [24, 74, 42], // R16: Mint
];

/// Dynamic panel runtime cues passed alongside `AppModel` into [`LampRules::render`].
#[derive(Copy, Clone, Debug)]
pub struct LampDynamicContext {
    /// Monotonic wall-clock time in milliseconds.
    pub now_ms: u64,
    /// Legacy 0..63 wrapped playhead step (kept for compatibility; absolute step is preferred).
    pub playhead_step: u8,
    /// Absolute RT sequencer playhead step from `global_tick` (wraps per pattern length).
    pub playhead_abs_step: u64,
    /// Active 16-step sequencer page (`0..=3`, corresponding to Bar 1..4).
    pub seq_page: u8,
    /// Currently held physical step key (`0..15`) for p-lock editing, if any.
    pub held_step: Option<u8>,
    /// True while physical `SCENE` button is held.
    pub scene_held: bool,
    /// True while physical `TRACK` button is held.
    pub track_held: bool,
    /// True while physical `PATTERN` button is held.
    pub pattern_held: bool,
    /// True while physical `MUTE` button is held.
    pub mute_held: bool,
    /// True while Live Recording is armed/active.
    pub live_rec_active: bool,
    /// True while Prophet-6 return signal is clipping (`>= 0.95` peak).
    pub afs_overload: bool,
    /// Live touch-strip contact flag (`AD7147`).
    pub strip_contact: bool,
    /// Live touch-strip normalized position (`0.0..=1.0`).
    pub strip_pos_01: f32,
    /// HardMute fail-safe override (exit / panic).
    pub hard_mute: bool,
    /// Standby ACK (`TX[103]`, true ONLY during final `poweroff`).
    pub standby_req: bool,
}

impl Default for LampDynamicContext {
    fn default() -> Self {
        Self {
            now_ms: 0,
            playhead_step: 0,
            playhead_abs_step: 0,
            seq_page: 0,
            held_step: None,
            scene_held: false,
            track_held: false,
            pattern_held: false,
            mute_held: false,
            live_rec_active: false,
            afs_overload: false,
            strip_contact: false,
            strip_pos_01: 0.5,
            hard_mute: false,
            standby_req: false,
        }
    }
}

/// Stateful LED choreography engine tracking per-pad hit-flash timestamps and animation phase.
#[derive(Clone, Debug)]
pub struct LampRules {
    pad_hit_ms: [Option<u64>; TRACK_COUNT],
    pad_hit_vel: [u8; TRACK_COUNT],
}

impl Default for LampRules {
    fn default() -> Self {
        Self::new()
    }
}

impl LampRules {
    pub const fn new() -> Self {
        Self {
            pad_hit_ms: [None; TRACK_COUNT],
            pad_hit_vel: [0; TRACK_COUNT],
        }
    }

    /// Records a pad strike or sequencer trigger for `(1 - t)^4` crisp white hit-flash decay.
    pub fn trigger_pad_flash(&mut self, pad_idx: usize, velocity: u8, now_ms: u64) {
        if pad_idx < TRACK_COUNT {
            self.pad_hit_ms[pad_idx] = Some(now_ms);
            self.pad_hit_vel[pad_idx] = velocity.clamp(1, 127);
        }
    }

    /// Computes the `(1 - t)^4` normalized white hit-flash intensity (`0.0..=1.0`) for `pad_idx`.
    pub fn pad_flash_intensity(&self, pad_idx: usize, now_ms: u64) -> f32 {
        if pad_idx >= TRACK_COUNT {
            return 0.0;
        }
        let Some(hit_ms) = self.pad_hit_ms[pad_idx] else {
            return 0.0;
        };
        let elapsed = now_ms.saturating_sub(hit_ms);
        if elapsed >= HIT_FLASH_DURATION_MS {
            return 0.0;
        }
        let t = (elapsed as f32) / (HIT_FLASH_DURATION_MS as f32);
        let inv = (1.0 - t).clamp(0.0, 1.0);
        let inv2 = inv * inv;
        let curve = inv2 * inv2; // (1 - t)^4
        let vel_scale = 0.45 + 0.55 * (f32::from(self.pad_hit_vel[pad_idx]) / 127.0);
        (curve * vel_scale).clamp(0.0, 1.0)
    }

    /// Smooth cosine pulse in `[min_scale, 1.0]` at `freq_hz`.
    #[inline]
    pub fn cosine_pulse(now_ms: u64, freq_hz: f32, min_scale: f32) -> f32 {
        let secs = (now_ms as f32) * 0.001;
        let wave = 0.5 + 0.5 * (TAU * freq_hz * secs).cos();
        (min_scale + (1.0 - min_scale) * wave).clamp(0.0, 1.0)
    }

    /// Deterministic 2 Hz square blink (`250 ms` on / `250 ms` off) for queued/pending patterns.
    #[inline]
    pub const fn blink_2hz(now_ms: u64) -> bool {
        ((now_ms / 250) & 1) == 0
    }

    /// Renders a complete hardware-clamped `LampFrame` from `AppModel` and `LampDynamicContext`.
    pub fn render(&self, model: &AppModel, ctx: &LampDynamicContext) -> LampFrame {
        let mut frame = LampFrame::new();
        frame.dimmer = DimLevel::clamped(model.config().led_dimmer).get();
        frame.hard_mute = ctx.hard_mute;
        frame.standby_req = ctx.standby_req;

        if ctx.hard_mute {
            frame.clamp_in_place();
            return frame;
        }

        let focus = model.focus();
        let focused_rack_idx = focus.focused_rack.index();
        let selected_track_idx = focus.selected_track.index();
        let focused_rack = &model.racks()[focused_rack_idx];
        let rack_color = RACK_LED_PALETTE[focused_rack_idx];
        let solo_pulse = Self::cosine_pulse(ctx.now_ms, 1.8, 0.25);
        let plock_pulse = Self::cosine_pulse(ctx.now_ms, 1.5, 0.30);
        let blink_2hz = Self::blink_2hz(ctx.now_ms);

        // 1. Pads 1..=16 (`TX[1..=48]`)
        let show_racks_on_pads = ctx.scene_held
            || model.rack_layer_view()
            || matches!(focus.pad_mode, PadMode::RackSelect | PadMode::Scene);

        if show_racks_on_pads {
            for r_idx in 0..RACK_COUNT {
                let rack = &model.racks()[r_idx];
                let base = RACK_LED_PALETTE[r_idx];
                let mut rgb = if rack.mute {
                    scale_rgb(base, 0.12)
                } else if rack.solo {
                    scale_rgb(base, solo_pulse)
                } else if r_idx == focused_rack_idx {
                    blend_white(base, 0.45)
                } else {
                    scale_rgb(base, 0.55)
                };
                if rack.queued_pattern.is_some() && !blink_2hz {
                    rgb = scale_rgb(rgb, 0.25);
                }
                let flash = self.pad_flash_intensity(r_idx, ctx.now_ms);
                frame.pads_rgb[r_idx] = blend_white(rgb, flash);
            }
        } else if ctx.pattern_held || focus.pad_mode == PadMode::Pattern {
            for (p_idx, pad_slot) in frame.pads_rgb.iter_mut().enumerate() {
                let p_u8 = p_idx as u8;
                let is_active = focused_rack.active_pattern == p_u8;
                let is_queued = focused_rack.queued_pattern == Some(p_u8);
                let has_data = focused_rack
                    .tracks
                    .iter()
                    .any(|t| t.pattern(p_u8).is_some_and(|pat| !pat.is_default_empty()));
                let rgb = if is_queued {
                    if blink_2hz {
                        [74, 74, 74]
                    } else {
                        scale_rgb(rack_color, 0.20)
                    }
                } else if is_active {
                    blend_white(rack_color, 0.35)
                } else if has_data {
                    scale_rgb(rack_color, 0.32)
                } else {
                    [4, 4, 6]
                };
                *pad_slot = rgb;
            }
        } else if ctx.mute_held || focus.pad_mode == PadMode::Mute {
            let latch = model.arm_mute_latch();
            for (t_idx, pad_slot) in frame.pads_rgb.iter_mut().enumerate() {
                let trk = &focused_rack.tracks[t_idx];
                let staged = latch.armed
                    && (latch.staged_track_toggle_masks[focused_rack_idx] & (1u16 << t_idx)) != 0;
                let rgb = if staged {
                    scale_rgb([74, 48, 4], solo_pulse)
                } else if trk.mute {
                    [18, 2, 2]
                } else if trk.solo {
                    scale_rgb([10, 74, 24], solo_pulse)
                } else {
                    [8, 56, 18]
                };
                *pad_slot = rgb;
            }
        } else if focus.pad_mode == PadMode::Slice {
            let trk = &focused_rack.tracks[selected_track_idx];
            let slice_count = trk.slice_markers.len().max(1);
            let bank_offset = usize::from(ctx.seq_page.min(3)) * TRACK_COUNT;
            for (pad_idx, pad_slot) in frame.pads_rgb.iter_mut().enumerate() {
                let slice_idx = bank_offset + pad_idx;
                let base = if slice_idx < slice_count {
                    [12, 58, 74]
                } else {
                    [4, 6, 8]
                };
                let flash = self.pad_flash_intensity(pad_idx, ctx.now_ms);
                *pad_slot = blend_white(base, flash);
            }
        } else if focus.pad_mode == PadMode::Chromatic {
            let sc = model.scale_chord();
            let intervals = sc.scale.intervals();
            let deg_count = intervals.len().max(1);
            for (pad_idx, pad_slot) in frame.pads_rgb.iter_mut().enumerate() {
                let is_root = (pad_idx % deg_count) == 0;
                let base = if is_root {
                    [18, 68, 74]
                } else {
                    scale_rgb(rack_color, 0.65)
                };
                let flash = self.pad_flash_intensity(pad_idx, ctx.now_ms);
                *pad_slot = blend_white(base, flash);
            }
        } else {
            // Default TrackTrigger (or Track-hold silent select)
            for (t_idx, pad_slot) in frame.pads_rgb.iter_mut().enumerate() {
                let trk = &focused_rack.tracks[t_idx];
                let has_sample = trk.sample_id.is_some();
                let base = if trk.mute {
                    [12, 2, 2]
                } else if trk.solo {
                    scale_rgb(rack_color, solo_pulse)
                } else if t_idx == selected_track_idx {
                    blend_white(rack_color, 0.42)
                } else if has_sample {
                    scale_rgb(rack_color, 0.58)
                } else {
                    [5, 6, 8]
                };
                let flash = self.pad_flash_intensity(t_idx, ctx.now_ms);
                *pad_slot = blend_white(base, flash);
            }
        }

        // 2. Steps 1..=16 (`TX[1..=48]`, Panel LEDs `16..=31`)
        let active_pat = focused_rack.active_pattern;
        let selected_track = &focused_rack.tracks[selected_track_idx];
        let pat_data = selected_track.pattern_or_default(active_pat);
        let pat_len = usize::from(pat_data.length.clamp(1, 64));
        let abs_playhead = if ctx.playhead_abs_step != 0 || ctx.playhead_step == 0 {
            ctx.playhead_abs_step
        } else {
            u64::from(ctx.playhead_step)
        };
        let page = ctx.seq_page.min(3);
        let page_offset = usize::from(page) * 16;
        let playhead_in_page = if model.is_playing() {
            let ph = (abs_playhead % (pat_len as u64)) as usize;
            if ph >= page_offset && ph < page_offset + 16 {
                Some(ph - page_offset)
            } else {
                None
            }
        } else {
            None
        };

        for (s_idx, step_slot) in frame.step_rgb.iter_mut().enumerate() {
            if ctx.pattern_held {
                let p_u8 = s_idx as u8;
                let is_active = focused_rack.active_pattern == p_u8;
                let is_queued = focused_rack.queued_pattern == Some(p_u8);
                *step_slot = if is_queued {
                    if blink_2hz {
                        [74, 74, 74]
                    } else {
                        scale_rgb(rack_color, 0.2)
                    }
                } else if is_active {
                    [74, 48, 8]
                } else {
                    [6, 6, 10]
                };
                continue;
            }

            let abs_step = page_offset + s_idx;
            let in_len = abs_step < pat_len;
            let step = &pat_data.steps[abs_step.min(63)];
            let has_plock = step.p_locks.iter().any(Option::is_some);

            let rgb = if ctx.held_step == Some(s_idx as u8) {
                [24, 74, 74]
            } else if playhead_in_page == Some(s_idx) {
                // Crisp running white playhead chase!
                [74, 74, 74]
            } else if !in_len {
                [0, 0, 0]
            } else if step.kind == StepKind::Tie || (step.active && has_plock) {
                // Cosine-pulsing cyan/magenta indicator for p-locked & tie/param-only steps
                scale_rgb([64, 16, 74], plock_pulse)
            } else if step.active {
                match step.kind {
                    StepKind::Accent => [74, 58, 12],
                    _ => [74, 34, 6],
                }
            } else if (s_idx & 3) == 0 {
                // Subtle downbeat quarter-note guide
                [6, 8, 12]
            } else {
                [0, 0, 0]
            };
            *step_slot = rgb;
        }

        // 3. 8 Touch Strip LEDs (`TX[98]`)
        let ts = model.touch_strip();
        let pos = if ctx.strip_contact {
            ctx.strip_pos_01
        } else {
            ts.position
        };
        let strip_mask = compute_strip_led_mask(ts.mode, pos, ctx.strip_contact || ts.hold);
        frame.set_strip_leds(strip_mask);

        // 4. Monochrome LEDs (`TX[97..=101]`) & Hardware DIM flags (`TX[105..=107]`)
        let active_bars = pat_len.div_ceil(16).clamp(1, 4);
        let playing_bar = if model.is_playing() {
            Some(((abs_playhead % (pat_len as u64)) as usize) / 16)
        } else {
            None
        };
        let bar_leds = [MonoLed::Bar1, MonoLed::Bar2, MonoLed::Bar3, MonoLed::Bar4];
        let bar_pos_leds = [
            MonoLed::BarPos1,
            MonoLed::BarPos2,
            MonoLed::BarPos3,
            MonoLed::BarPos4,
        ];
        for b in 0..4usize {
            let is_viewed = b == usize::from(page);
            let exists = b < active_bars;
            set_frame_mono(&mut frame, bar_leds[b], is_viewed || exists, !is_viewed);
            let is_play_bar = playing_bar == Some(b);
            set_frame_mono(&mut frame, bar_pos_leds[b], is_play_bar, false);
        }

        // TX[99] + TX[106] DIM
        set_frame_mono(&mut frame, MonoLed::StripHold, ts.hold, false);
        let any_mute = focused_rack.tracks.iter().any(|t| t.mute);
        set_frame_mono(
            &mut frame,
            MonoLed::Mute,
            focus.pad_mode == PadMode::Mute || ctx.mute_held || any_mute,
            focus.pad_mode != PadMode::Mute && !ctx.mute_held,
        );
        set_frame_mono(
            &mut frame,
            MonoLed::Slice,
            focus.pad_mode == PadMode::Slice,
            false,
        );
        set_frame_mono(
            &mut frame,
            MonoLed::Scale,
            focus.pad_mode == PadMode::Chromatic || model.scale_chord().enabled,
            focus.pad_mode != PadMode::Chromatic,
        );
        set_frame_mono(
            &mut frame,
            MonoLed::Track,
            focus.pads_silent || ctx.track_held || model.active_screen() == ScreenId::TrackView,
            !focus.pads_silent && !ctx.track_held,
        );
        set_frame_mono(&mut frame, MonoLed::Stop, !model.is_playing(), true);
        let rec_lit = ctx.live_rec_active || model.wave_edit().recording;
        set_frame_mono(
            &mut frame,
            MonoLed::Rec,
            rec_lit && (!model.wave_edit().recording || blink_2hz),
            false,
        );

        // TX[100] + TX[107] DIM
        match ts.mode {
            TouchStripMode::Pitch => {
                set_frame_mono(&mut frame, MonoLed::StripModePitch, true, false)
            }
            TouchStripMode::Repeat => {
                set_frame_mono(&mut frame, MonoLed::StripModeRepeat, true, false)
            }
            TouchStripMode::Scratch => {
                // Scratch lights Pitch + Repeat together so all 5 strip modes are visually distinct.
                set_frame_mono(&mut frame, MonoLed::StripModePitch, true, false);
                set_frame_mono(&mut frame, MonoLed::StripModeRepeat, true, false);
            }
            TouchStripMode::User1 => {
                set_frame_mono(&mut frame, MonoLed::StripModeUser1, true, false)
            }
            TouchStripMode::User2 => {
                set_frame_mono(&mut frame, MonoLed::StripModeUser2, true, false)
            }
        }
        set_frame_mono(&mut frame, MonoLed::Play, true, !model.is_playing());
        let any_queued = model.racks().iter().any(|r| r.queued_pattern.is_some());
        let pat_on = if any_queued {
            blink_2hz
        } else {
            ctx.pattern_held || model.active_screen() == ScreenId::Sequencer
        };
        set_frame_mono(
            &mut frame,
            MonoLed::Pattern,
            pat_on,
            !any_queued && !ctx.pattern_held,
        );
        set_frame_mono(
            &mut frame,
            MonoLed::Scene,
            ctx.scene_held || model.rack_layer_view() || model.active_screen() == ScreenId::Mixer,
            !ctx.scene_held && !model.rack_layer_view(),
        );

        // TX[101]: Prophet-6 AFS Active & Overload
        let p6 = model.prophet6();
        let afs_active = p6.owner != sp16_model::Prophet6Owner::None && !p6.bypassed;
        set_frame_mono(&mut frame, MonoLed::AfsActive, afs_active, false);
        set_frame_mono(&mut frame, MonoLed::AfsOver, ctx.afs_overload, false);

        frame.dimmer = frame.dimmer.clamp(SPI_DIMMER_MIN, SPI_DIMMER_MAX);
        frame.clamp_in_place();
        frame
    }
}

/// Maps `MonoLed::wire_location()` onto `LampFrame::mono_leds` (`TX[97..=101]`) and
/// `LampFrame::dim_flags` (`TX[105..=107]`).
fn set_frame_mono(frame: &mut LampFrame, led: MonoLed, on: bool, dim: bool) {
    let (tx_byte, bit, dim_tx_byte) = led.wire_location();
    if let Some(mono_idx) = tx_byte.checked_sub(97) {
        frame.set_mono_bit(mono_idx, bit, on);
    }
    if let Some(dim_byte) = dim_tx_byte {
        if let Some(dim_idx) = dim_byte.checked_sub(105) {
            frame.set_dim_bit(dim_idx, bit, on && dim);
        }
    }
}

/// Computes the 8-LED capacitive touch strip bitmask (`TX[98]`).
pub fn compute_strip_led_mask(mode: TouchStripMode, pos_01: f32, active: bool) -> u8 {
    let clamped = if pos_01.is_finite() {
        pos_01.clamp(0.0, 1.0)
    } else {
        0.5
    };
    let idx = ((clamped * 7.0).round() as u8).min(7);
    match mode {
        TouchStripMode::Pitch => {
            if !active && (clamped - 0.5).abs() < 0.08 {
                0b0001_1000 // center LEDs 4 & 5
            } else if idx >= 4 {
                let mut m = 0u8;
                for bit in 3..=idx {
                    m |= 1u8 << bit;
                }
                m
            } else {
                let mut m = 0u8;
                for bit in idx..=4 {
                    m |= 1u8 << bit;
                }
                m
            }
        }
        TouchStripMode::Repeat => {
            if active {
                1u8 << idx
            } else {
                0
            }
        }
        TouchStripMode::Scratch => 1u8 << idx,
        TouchStripMode::User1 | TouchStripMode::User2 => {
            if idx == 0 && !active {
                0x01
            } else {
                let mut m = 0u8;
                for bit in 0..=idx {
                    m |= 1u8 << bit;
                }
                m
            }
        }
    }
}

#[inline]
fn scale_rgb(rgb: [u8; 3], scale: f32) -> [u8; 3] {
    let s = scale.clamp(0.0, 1.0);
    [
        ((f32::from(rgb[0]) * s).round() as u8).min(SPI_LED_RGB_MAX),
        ((f32::from(rgb[1]) * s).round() as u8).min(SPI_LED_RGB_MAX),
        ((f32::from(rgb[2]) * s).round() as u8).min(SPI_LED_RGB_MAX),
    ]
}

#[inline]
fn blend_white(rgb: [u8; 3], amount: f32) -> [u8; 3] {
    let a = amount.clamp(0.0, 1.0);
    let max_f = f32::from(SPI_LED_RGB_MAX);
    [
        ((f32::from(rgb[0]) + (max_f - f32::from(rgb[0])) * a).round() as u8).min(SPI_LED_RGB_MAX),
        ((f32::from(rgb[1]) + (max_f - f32::from(rgb[1])) * a).round() as u8).min(SPI_LED_RGB_MAX),
        ((f32::from(rgb[2]) + (max_f - f32::from(rgb[2])) * a).round() as u8).min(SPI_LED_RGB_MAX),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use sp16_core::{PanelTxFrame, RackId, TrackId};
    use sp16_model::{Command, Prophet6Owner, StepData};

    #[test]
    fn hit_flash_follows_quartic_decay_and_clamps_le_74() {
        let mut rules = LampRules::new();
        rules.trigger_pad_flash(0, 127, 1_000);
        let at_0 = rules.pad_flash_intensity(0, 1_000);
        let at_90 = rules.pad_flash_intensity(0, 1_090);
        let at_180 = rules.pad_flash_intensity(0, 1_180);
        assert!((at_0 - 1.0).abs() < 1e-4);
        // (1 - 0.5)^4 = 0.0625
        assert!((at_90 - 0.0625).abs() < 1e-3);
        assert_eq!(at_180, 0.0);

        let model = AppModel::new();
        let frame = rules.render(
            &model,
            &LampDynamicContext {
                now_ms: 1_000,
                ..LampDynamicContext::default()
            },
        );
        assert_eq!(frame.pads_rgb[0], [74, 74, 74]);
        for rgb in frame.pads_rgb.iter().chain(frame.step_rgb.iter()) {
            assert!(rgb[0] <= SPI_LED_RGB_MAX);
            assert!(rgb[1] <= SPI_LED_RGB_MAX);
            assert!(rgb[2] <= SPI_LED_RGB_MAX);
        }
    }

    #[test]
    fn playhead_chase_plock_pulse_pending_blink_and_mono_leds_encode_to_tx_frame() {
        let mut model = AppModel::new();
        model.dispatch(Command::TogglePlay);
        model.dispatch(Command::ToggleStep {
            rack: RackId::ZERO,
            track: TrackId::ZERO,
            pattern: 0,
            step: 1,
        });
        model.dispatch(Command::SetStepPLock {
            rack: RackId::ZERO,
            track: TrackId::ZERO,
            pattern: 0,
            step: 1,
            param_idx: 0,
            value: Some(0.8),
        });
        model.dispatch(Command::QueuePattern {
            rack: RackId::ZERO,
            pattern: 2,
        });
        model.dispatch(Command::Prophet6Claim(Prophet6Owner::Master));
        model.dispatch(Command::SetTouchStripMode(TouchStripMode::User1));

        let rules = LampRules::new();
        let frame_on = rules.render(
            &model,
            &LampDynamicContext {
                now_ms: 100, // 2 Hz blink ON
                playhead_step: 4,
                playhead_abs_step: 4,
                seq_page: 0,
                afs_overload: true,
                strip_contact: true,
                strip_pos_01: 0.75,
                ..LampDynamicContext::default()
            },
        );
        let frame_off = rules.render(
            &model,
            &LampDynamicContext {
                now_ms: 300, // 2 Hz blink OFF
                playhead_step: 4,
                playhead_abs_step: 4,
                seq_page: 0,
                afs_overload: true,
                strip_contact: true,
                strip_pos_01: 0.75,
                ..LampDynamicContext::default()
            },
        );

        // Running white playhead at step 4.
        assert_eq!(frame_on.step_rgb[4], [74, 74, 74]);
        // P-locked step 1 has non-zero pulsing purple/magenta color and varies over time.
        assert!(frame_on.step_rgb[1][0] > 0 && frame_on.step_rgb[1][2] > 0);
        assert_ne!(frame_on.step_rgb[1], frame_off.step_rgb[1]);

        // Pattern mono LED (`TX[100] bit 5`) blinks at 2 Hz when pattern queued!
        let tx_on = PanelTxFrame::from_lamp_frame(&frame_on).seal();
        let tx_off = PanelTxFrame::from_lamp_frame(&frame_off).seal();
        assert_ne!(tx_on[100] & (1 << 5), 0);
        assert_eq!(tx_off[100] & (1 << 5), 0);

        // Strip LEDs (`TX[98]`), Play (`TX[100] bit 4`), AFS Active (`TX[101] bit 3`), AFS Over (`TX[101] bit 1`).
        assert_ne!(tx_on[98], 0);
        assert_ne!(tx_on[100] & (1 << 4), 0);
        assert_ne!(tx_on[101] & (1 << 3), 0);
        assert_ne!(tx_on[101] & (1 << 1), 0);
        assert_eq!(tx_on[119], 0xAA);
    }

    #[test]
    fn slice_mode_leds_reflect_64_slice_banks_across_bars() {
        let mut model = AppModel::new();
        model.dispatch(Command::SetPadMode(PadMode::Slice));
        let markers: Vec<usize> = (0..20).map(|i| i * 1_000).collect();
        model.dispatch(Command::SetTrackSlices {
            rack: RackId::ZERO,
            track: TrackId::ZERO,
            markers,
        });

        let rules = LampRules::new();
        // Bank 1 (seq_page = 1 -> slices 16..31): slices 16..19 lit (`[12, 58, 74]`), slice 20 dim (`[4, 6, 8]`).
        let bank1 = rules.render(
            &model,
            &LampDynamicContext {
                seq_page: 1,
                ..LampDynamicContext::default()
            },
        );
        assert_eq!(bank1.pads_rgb[0], [12, 58, 74]);
        assert_eq!(bank1.pads_rgb[3], [12, 58, 74]);
        assert_eq!(bank1.pads_rgb[4], [4, 6, 8]);
    }

    #[test]
    fn lamp_playhead_wraps_polymeter_pattern_lengths_past_step_64() {
        for (pat_len, abs_step, expected_local) in [
            (7u8, 7u64, 0usize), // 7 wraps exactly to 0
            (7, 65, 2),          // 65 % 7 = 2
            (12, 64, 4),         // 64 % 12 = 4
            (24, 70, 22),        // 70 % 24 = 22
        ] {
            let mut model = AppModel::new();
            model.dispatch(Command::SetTrackPatternLength {
                rack: RackId::ZERO,
                track: TrackId::ZERO,
                len: pat_len,
            });
            model.dispatch(Command::TogglePlay);
            let rules = LampRules::new();
            let ctx = LampDynamicContext {
                now_ms: 0,
                playhead_step: (abs_step % 64) as u8,
                playhead_abs_step: abs_step,
                seq_page: (expected_local / 16) as u8,
                ..LampDynamicContext::default()
            };
            let frame = rules.render(&model, &ctx);
            let local = expected_local % 16;
            assert_eq!(
                frame.step_rgb[local],
                [74, 74, 74],
                "pat_len={pat_len} abs_step={abs_step} expected playhead at local step {local}"
            );
        }
    }

    #[test]
    fn pad_modes_cover_racks_pattern_mute_latch_slice_chromatic_and_track_trigger() {
        let r0 = RackId::from_const(0);
        let r1 = RackId::from_const(1);
        let r2 = RackId::from_const(2);
        let t0 = TrackId::from_const(0);
        let t1 = TrackId::from_const(1);
        let t2 = TrackId::from_const(2);
        let t3 = TrackId::from_const(3);

        // Rack view: muted / solo / focused+queued / normal palette + queued blink.
        let mut model = AppModel::new();
        model.dispatch(Command::RackMute {
            rack: r0,
            muted: true,
        });
        model.dispatch(Command::RackSolo {
            rack: r1,
            solo: true,
        });
        model.dispatch(Command::QueuePattern {
            rack: r2,
            pattern: 2,
        });
        model.dispatch(Command::SelectRack(r2));
        let mut rules = LampRules::new();
        let rack_view = rules.render(
            &model,
            &LampDynamicContext {
                now_ms: 0,
                scene_held: true,
                ..LampDynamicContext::default()
            },
        );
        assert_eq!(rack_view.pads_rgb[0], scale_rgb(RACK_LED_PALETTE[0], 0.12));
        assert_eq!(rack_view.pads_rgb[1], RACK_LED_PALETTE[1]);
        assert_eq!(
            rack_view.pads_rgb[2],
            blend_white(RACK_LED_PALETTE[2], 0.45)
        );
        assert_eq!(rack_view.pads_rgb[3], scale_rgb(RACK_LED_PALETTE[3], 0.55));

        rules.trigger_pad_flash(3, 127, 0);
        let rack_flash = rules.render(
            &model,
            &LampDynamicContext {
                now_ms: 0,
                scene_held: true,
                ..LampDynamicContext::default()
            },
        );
        assert_eq!(rack_flash.pads_rgb[3], [74, 74, 74]);

        let rack_blink_off = rules.render(
            &model,
            &LampDynamicContext {
                now_ms: 300,
                scene_held: true,
                ..LampDynamicContext::default()
            },
        );
        assert_eq!(
            rack_blink_off.pads_rgb[2],
            scale_rgb(blend_white(RACK_LED_PALETTE[2], 0.45), 0.25)
        );

        // RackSelect and Scene pad modes show racks even without SCENE held.
        for mode in [PadMode::RackSelect, PadMode::Scene] {
            let mut m = AppModel::new();
            m.dispatch(Command::SetPadMode(mode));
            let f = rules.render(&m, &LampDynamicContext::default());
            assert_eq!(f.pads_rgb[0], blend_white(RACK_LED_PALETTE[0], 0.45));
        }

        // Pattern launch pad view: queued blink, active, has_data, empty.
        let mut model = AppModel::new();
        model.dispatch(Command::SetPadMode(PadMode::Pattern));
        model.dispatch(Command::QueuePattern {
            rack: r0,
            pattern: 1,
        });
        model.dispatch(Command::ToggleStep {
            rack: r0,
            track: t0,
            pattern: 2,
            step: 0,
        });
        let rules = LampRules::new();
        let pattern_on = rules.render(
            &model,
            &LampDynamicContext {
                now_ms: 0,
                ..LampDynamicContext::default()
            },
        );
        assert_eq!(
            pattern_on.pads_rgb[0],
            blend_white(RACK_LED_PALETTE[0], 0.35)
        );
        assert_eq!(pattern_on.pads_rgb[1], [74, 74, 74]);
        assert_eq!(pattern_on.pads_rgb[2], scale_rgb(RACK_LED_PALETTE[0], 0.32));
        assert_eq!(pattern_on.pads_rgb[15], [4, 4, 6]);
        let pattern_off = rules.render(
            &model,
            &LampDynamicContext {
                now_ms: 300,
                ..LampDynamicContext::default()
            },
        );
        assert_eq!(
            pattern_off.pads_rgb[1],
            scale_rgb(RACK_LED_PALETTE[0], 0.20)
        );

        // Arm Mute Latch staged pad pulse + mute/solo/normal track pads.
        let mut model = AppModel::new();
        model.dispatch(Command::ArmMuteEnter);
        model.dispatch(Command::ArmMuteToggleTrack(r0, t0));
        model.dispatch(Command::SetTrackMute {
            rack: r0,
            track: t1,
            muted: true,
        });
        model.dispatch(Command::TrackSolo {
            rack: r0,
            track: t2,
            solo: true,
        });
        model.dispatch(Command::SetPadMode(PadMode::Mute));
        let mute_frame = LampRules::new().render(
            &model,
            &LampDynamicContext {
                now_ms: 0,
                ..LampDynamicContext::default()
            },
        );
        assert_eq!(mute_frame.pads_rgb[0], [74, 48, 4]);
        assert_eq!(mute_frame.pads_rgb[1], [18, 2, 2]);
        assert_eq!(mute_frame.pads_rgb[2], [10, 74, 24]);
        assert_eq!(mute_frame.pads_rgb[3], [8, 56, 18]);

        // Slice bank clamp with flash on top of dim base.
        let mut model = AppModel::new();
        model.dispatch(Command::SetPadMode(PadMode::Slice));
        model.dispatch(Command::SetTrackSlices {
            rack: r0,
            track: t0,
            markers: vec![0, 100],
        });
        let mut rules = LampRules::new();
        rules.trigger_pad_flash(0, 127, 0);
        let slice_page = rules.render(
            &model,
            &LampDynamicContext {
                now_ms: 0,
                seq_page: 9,
                ..LampDynamicContext::default()
            },
        );
        assert_eq!(slice_page.pads_rgb[0], [74, 74, 74]);
        assert_eq!(slice_page.pads_rgb[1], [4, 6, 8]);

        // Chromatic scale-degree palette.
        let mut model = AppModel::new();
        model.dispatch(Command::SetPadMode(PadMode::Chromatic));
        let chromatic = LampRules::new().render(&model, &LampDynamicContext::default());
        assert_eq!(chromatic.pads_rgb[0], [18, 68, 74]);
        assert_eq!(chromatic.pads_rgb[1], scale_rgb(RACK_LED_PALETTE[0], 0.65));
        assert_eq!(chromatic.pads_rgb[7], [18, 68, 74]);

        // Default TrackTrigger: sample present, mute, solo, selected track, empty.
        let mut model = AppModel::new();
        model.dispatch(Command::SetTrackSample {
            rack: r0,
            track: t0,
            sample_id: Some("kick.wav".to_owned()),
        });
        model.dispatch(Command::SetTrackMute {
            rack: r0,
            track: t1,
            muted: true,
        });
        model.dispatch(Command::TrackSolo {
            rack: r0,
            track: t2,
            solo: true,
        });
        model.dispatch(Command::SelectTrack(t3));
        let mut rules = LampRules::new();
        rules.trigger_pad_flash(0, 127, 0);
        let fl = rules.render(
            &model,
            &LampDynamicContext {
                now_ms: 0,
                ..LampDynamicContext::default()
            },
        );
        assert_eq!(fl.pads_rgb[0], [74, 74, 74]);
        let expired = rules.render(
            &model,
            &LampDynamicContext {
                now_ms: HIT_FLASH_DURATION_MS,
                ..LampDynamicContext::default()
            },
        );
        assert_eq!(expired.pads_rgb[0], scale_rgb(RACK_LED_PALETTE[0], 0.58));
        assert_eq!(expired.pads_rgb[1], [12, 2, 2]);
        assert_eq!(
            expired.pads_rgb[2],
            scale_rgb(
                RACK_LED_PALETTE[0],
                LampRules::cosine_pulse(HIT_FLASH_DURATION_MS, 1.8, 0.25)
            )
        );
        assert_eq!(expired.pads_rgb[3], blend_white(RACK_LED_PALETTE[0], 0.42));
        assert_eq!(expired.pads_rgb[4], [5, 6, 8]);
    }

    #[test]
    fn steps_pattern_held_held_plock_tie_accent_guides_and_page_clamp() {
        let r0 = RackId::from_const(0);
        let t0 = TrackId::from_const(0);
        let mut model = AppModel::new();
        model.dispatch(Command::SetTrackPatternLength {
            rack: r0,
            track: t0,
            len: 10,
        });
        model.dispatch(Command::ToggleStep {
            rack: r0,
            track: t0,
            pattern: 0,
            step: 0,
        });
        let mut accent = StepData::trigger(100);
        accent.kind = StepKind::Accent;
        model.dispatch(Command::SetStepData {
            rack: r0,
            track: t0,
            pattern: 0,
            step: 1,
            data: accent,
        });
        let mut tie = StepData::trigger(100);
        tie.kind = StepKind::Tie;
        model.dispatch(Command::SetStepData {
            rack: r0,
            track: t0,
            pattern: 0,
            step: 2,
            data: tie,
        });
        model.dispatch(Command::ToggleStep {
            rack: r0,
            track: t0,
            pattern: 0,
            step: 3,
        });
        model.dispatch(Command::SetStepPLock {
            rack: r0,
            track: t0,
            pattern: 0,
            step: 3,
            param_idx: 0,
            value: Some(0.5),
        });

        let rules = LampRules::new();
        let base = rules.render(
            &model,
            &LampDynamicContext {
                now_ms: 0,
                seq_page: 0,
                ..LampDynamicContext::default()
            },
        );
        assert_eq!(base.step_rgb[0], [74, 34, 6]);
        assert_eq!(base.step_rgb[1], [74, 58, 12]);
        assert!(base.step_rgb[2][0] > 0 && base.step_rgb[2][2] > 0);
        assert!(base.step_rgb[3][0] > 0 && base.step_rgb[3][2] > 0);
        assert_eq!(base.step_rgb[4], [6, 8, 12]);
        assert_eq!(base.step_rgb[5], [0, 0, 0]);
        assert_eq!(base.step_rgb[8], [6, 8, 12]);

        let held = rules.render(
            &model,
            &LampDynamicContext {
                now_ms: 0,
                held_step: Some(3),
                ..LampDynamicContext::default()
            },
        );
        assert_eq!(held.step_rgb[3], [24, 74, 74]);

        model.dispatch(Command::TogglePlay);
        let playing = rules.render(
            &model,
            &LampDynamicContext {
                now_ms: 0,
                playhead_abs_step: 5,
                playhead_step: 5,
                ..LampDynamicContext::default()
            },
        );
        assert_eq!(playing.step_rgb[5], [74, 74, 74]);

        let legacy = rules.render(
            &model,
            &LampDynamicContext {
                now_ms: 0,
                playhead_abs_step: 0,
                playhead_step: 5,
                ..LampDynamicContext::default()
            },
        );
        assert_eq!(legacy.step_rgb[5], [74, 74, 74]);

        let page1 = rules.render(
            &model,
            &LampDynamicContext {
                now_ms: 0,
                playhead_abs_step: 5,
                seq_page: 1,
                ..LampDynamicContext::default()
            },
        );
        assert!(page1.step_rgb.iter().all(|rgb| *rgb == [0, 0, 0]));

        let clamped_page = rules.render(
            &model,
            &LampDynamicContext {
                now_ms: 0,
                seq_page: 9,
                ..LampDynamicContext::default()
            },
        );
        assert!(clamped_page.step_rgb.iter().all(|rgb| *rgb == [0, 0, 0]));

        let mut model = AppModel::new();
        model.dispatch(Command::QueuePattern {
            rack: r0,
            pattern: 2,
        });
        let rules = LampRules::new();
        let on = rules.render(
            &model,
            &LampDynamicContext {
                now_ms: 0,
                pattern_held: true,
                ..LampDynamicContext::default()
            },
        );
        assert_eq!(on.step_rgb[0], [74, 48, 8]);
        assert_eq!(on.step_rgb[1], [6, 6, 10]);
        assert_eq!(on.step_rgb[2], [74, 74, 74]);
        let off = rules.render(
            &model,
            &LampDynamicContext {
                now_ms: 300,
                pattern_held: true,
                ..LampDynamicContext::default()
            },
        );
        assert_eq!(off.step_rgb[2], scale_rgb(RACK_LED_PALETTE[0], 0.2));
    }

    #[test]
    fn strip_modes_mono_leds_bars_rec_play_stop_afs_and_dimmer_clamping() {
        assert_eq!(
            compute_strip_led_mask(TouchStripMode::Pitch, 0.5, false),
            0b0001_1000
        );
        assert_eq!(
            compute_strip_led_mask(TouchStripMode::Pitch, 0.8, false),
            0b0111_1000
        );
        assert_eq!(
            compute_strip_led_mask(TouchStripMode::Pitch, 0.1, false),
            0b0001_1110
        );
        assert_eq!(
            compute_strip_led_mask(TouchStripMode::Repeat, 0.3, true),
            1 << 2
        );
        assert_eq!(
            compute_strip_led_mask(TouchStripMode::Repeat, 0.3, false),
            0
        );
        assert_eq!(
            compute_strip_led_mask(TouchStripMode::Scratch, 1.0, false),
            1 << 7
        );
        assert_eq!(
            compute_strip_led_mask(TouchStripMode::User1, 0.0, false),
            0x01
        );
        assert_eq!(
            compute_strip_led_mask(TouchStripMode::User2, 0.3, false),
            0b0000_0111
        );
        assert_eq!(
            compute_strip_led_mask(TouchStripMode::Pitch, f32::NAN, false),
            0b0001_1000
        );

        let rules = LampRules::new();
        for (mode, expected_bits) in [
            (TouchStripMode::Pitch, 0x01u8),
            (TouchStripMode::Repeat, 0x02),
            (TouchStripMode::Scratch, 0x03),
            (TouchStripMode::User1, 0x04),
            (TouchStripMode::User2, 0x08),
        ] {
            let mut model = AppModel::new();
            model.dispatch(Command::SetTouchStripMode(mode));
            let frame = rules.render(
                &model,
                &LampDynamicContext {
                    strip_contact: true,
                    strip_pos_01: 0.9,
                    ..LampDynamicContext::default()
                },
            );
            let tx = PanelTxFrame::from_lamp_frame(&frame).seal();
            assert_eq!(tx[100] & 0x0F, expected_bits, "strip mode {mode:?}");
        }

        // Strip Hold + mono Mute/Scale/Slice/Track/Scene/Pattern DIM flags.
        let mut model = AppModel::new();
        model.dispatch(Command::SetTouchStripHold(true));
        model.dispatch(Command::TrackMute {
            rack: RackId::from_const(0),
            track: TrackId::from_const(0),
            muted: true,
        });
        model.dispatch(Command::SetPadMode(PadMode::Mute));
        let frame = rules.render(&model, &LampDynamicContext::default());
        let tx = PanelTxFrame::from_lamp_frame(&frame).seal();
        assert_ne!(tx[99] & (1 << 0), 0);
        assert_ne!(tx[99] & (1 << 1), 0);
        assert_eq!(tx[106] & (1 << 1), 0);
        assert_eq!(tx[106] & (1 << 0), 0);

        model.dispatch(Command::SetPadMode(PadMode::TrackTrigger));
        let dim_mute_tx =
            PanelTxFrame::from_lamp_frame(&rules.render(&model, &LampDynamicContext::default()))
                .seal();
        assert_ne!(dim_mute_tx[106] & (1 << 1), 0);

        model.dispatch(Command::SetPadMode(PadMode::Slice));
        let slice_frame = rules.render(&model, &LampDynamicContext::default());
        let slice_tx = PanelTxFrame::from_lamp_frame(&slice_frame).seal();
        assert_ne!(slice_tx[99] & (1 << 2), 0);

        let mut scale_model = AppModel::new();
        scale_model.dispatch(Command::SetScaleChordConfig(sp16_model::ScaleChordConfig {
            enabled: true,
            ..sp16_model::ScaleChordConfig::new()
        }));
        let scale_frame = rules.render(&scale_model, &LampDynamicContext::default());
        let scale_tx = PanelTxFrame::from_lamp_frame(&scale_frame).seal();
        assert_ne!(scale_tx[99] & (1 << 3), 0);
        assert_ne!(scale_tx[106] & (1 << 3), 0);

        let mut screen_model = AppModel::new();
        screen_model.dispatch(Command::SetScreen(ScreenId::TrackView));
        let track_frame = rules.render(&screen_model, &LampDynamicContext::default());
        let track_tx = PanelTxFrame::from_lamp_frame(&track_frame).seal();
        assert_ne!(track_tx[99] & (1 << 4), 0);
        assert_ne!(track_tx[106] & (1 << 4), 0);

        screen_model.dispatch(Command::SetScreen(ScreenId::Sequencer));
        let seq_frame = rules.render(&screen_model, &LampDynamicContext::default());
        let seq_tx = PanelTxFrame::from_lamp_frame(&seq_frame).seal();
        assert_ne!(seq_tx[100] & (1 << 5), 0);
        assert_ne!(seq_tx[107] & (1 << 5), 0);

        screen_model.dispatch(Command::SetScreen(ScreenId::Mixer));
        let mix_frame = rules.render(&screen_model, &LampDynamicContext::default());
        let mix_tx = PanelTxFrame::from_lamp_frame(&mix_frame).seal();
        assert_ne!(mix_tx[100] & (1 << 6), 0);
        assert_ne!(mix_tx[107] & (1 << 6), 0);

        // 48-step pattern => 3 bars exist; page 1 viewed; playing bar 2.
        let mut bar_model = AppModel::new();
        bar_model.dispatch(Command::SetTrackPatternLength {
            rack: RackId::from_const(0),
            track: TrackId::from_const(0),
            len: 48,
        });
        let bar_frame = rules.render(
            &bar_model,
            &LampDynamicContext {
                seq_page: 1,
                ..LampDynamicContext::default()
            },
        );
        assert_eq!(bar_frame.mono_leds[0] & 0xF0, 0b0111_0000);
        assert_eq!(bar_frame.dim_flags[0] & 0xF0, 0b0101_0000);
        bar_model.dispatch(Command::TogglePlay);
        let play_frame = rules.render(
            &bar_model,
            &LampDynamicContext {
                seq_page: 1,
                playhead_abs_step: 20,
                playhead_step: 20,
                ..LampDynamicContext::default()
            },
        );
        assert_eq!(play_frame.mono_leds[0] & 0x0F, 1 << 1);
        let stopped_tx = PanelTxFrame::from_lamp_frame(&bar_frame).seal();
        assert_ne!(stopped_tx[99] & (1 << 5), 0);
        assert_ne!(stopped_tx[100] & (1 << 4), 0);
        assert_ne!(stopped_tx[107] & (1 << 4), 0);
        let play_tx = PanelTxFrame::from_lamp_frame(&play_frame).seal();
        assert_eq!(play_tx[99] & (1 << 5), 0);
        assert_ne!(play_tx[100] & (1 << 4), 0);
        assert_eq!(play_tx[107] & (1 << 4), 0);

        // Recording / live-rec blink + AFS owner/bypass/overload cues.
        let mut rec_model = AppModel::new();
        rec_model.dispatch(Command::WaveEditStartRecord);
        let rec_on = PanelTxFrame::from_lamp_frame(&rules.render(
            &rec_model,
            &LampDynamicContext {
                now_ms: 0,
                ..LampDynamicContext::default()
            },
        ))
        .seal();
        assert_ne!(rec_on[99] & (1 << 6), 0);
        let rec_off = PanelTxFrame::from_lamp_frame(&rules.render(
            &rec_model,
            &LampDynamicContext {
                now_ms: 300,
                ..LampDynamicContext::default()
            },
        ))
        .seal();
        assert_eq!(rec_off[99] & (1 << 6), 0);
        rec_model.dispatch(Command::WaveEditStopRecord);
        let live_rec = PanelTxFrame::from_lamp_frame(&rules.render(
            &rec_model,
            &LampDynamicContext {
                live_rec_active: true,
                now_ms: 300,
                ..LampDynamicContext::default()
            },
        ))
        .seal();
        assert_ne!(live_rec[99] & (1 << 6), 0);

        let mut afs_model = AppModel::new();
        afs_model.dispatch(Command::Prophet6Claim(Prophet6Owner::Master));
        let afs_on = PanelTxFrame::from_lamp_frame(&rules.render(
            &afs_model,
            &LampDynamicContext {
                afs_overload: true,
                ..LampDynamicContext::default()
            },
        ))
        .seal();
        assert_ne!(afs_on[101] & (1 << 3), 0);
        assert_ne!(afs_on[101] & (1 << 1), 0);
        afs_model.dispatch(Command::Prophet6SetBypass(true));
        let afs_bypassed = PanelTxFrame::from_lamp_frame(
            &rules.render(&afs_model, &LampDynamicContext::default()),
        )
        .seal();
        assert_eq!(afs_bypassed[101] & (1 << 3), 0);

        // Dimmer clamping + hard-mute early return + standby ack.
        let mut dim_model = AppModel::new();
        dim_model.dispatch(Command::SetLedDimmer(1));
        let dim_low = rules.render(&dim_model, &LampDynamicContext::default());
        assert_eq!(dim_low.dimmer, SPI_DIMMER_MIN);
        dim_model.dispatch(Command::SetLedDimmer(99));
        let dim_high = rules.render(&dim_model, &LampDynamicContext::default());
        assert_eq!(dim_high.dimmer, SPI_DIMMER_MAX);
        let hard_mute = rules.render(
            &dim_model,
            &LampDynamicContext {
                hard_mute: true,
                standby_req: true,
                ..LampDynamicContext::default()
            },
        );
        assert!(hard_mute.hard_mute);
        assert!(hard_mute.standby_req);
        assert!(hard_mute.pads_rgb.iter().all(|rgb| *rgb == [0, 0, 0]));
        assert!(hard_mute.step_rgb.iter().all(|rgb| *rgb == [0, 0, 0]));
        for frame in [&dim_low, &dim_high, &hard_mute] {
            for rgb in frame.pads_rgb.iter().chain(frame.step_rgb.iter()) {
                assert!(rgb[0] <= SPI_LED_RGB_MAX);
                assert!(rgb[1] <= SPI_LED_RGB_MAX);
                assert!(rgb[2] <= SPI_LED_RGB_MAX);
            }
        }
    }
}
