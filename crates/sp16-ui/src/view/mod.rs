//! Modular flagship studio `800 x 480` pure Elm/TEA view projection (`PRD §6 & §7`).
//!
//! Enforces:
//! - Exact `70 + 350 + 60 = 480 px` persistent obsidian studio chrome on all screens
//!   except fullscreen `ScreenId::TouchCal` (`INV-V3-05`).
//! - Dynamic `K1..K6` rotary footer with 270° anti-aliased `KnobArc` dials and studio units.
//! - Primary interactive `TouchTarget`s strictly `>= 44 x 40` with zero pairwise overlap,
//!   plus 16-channel simultaneous compact Mixer targets and continuous `DragTarget`s.
//! - `LampFrame` LED channels strictly clamped `<= 74` and dimmer `1..=4`.

mod browser_utility;
mod buses;
pub(crate) mod fx_visuals;
mod home;
mod mixer;
mod popups_extra;
mod sampling;
mod sequencer;
mod track;
mod xyfx;

use sp16_core::{
    LampFrame, PadMode, RackId, ScreenId, TrackId, RACK_COUNT, SPI_LED_RGB_MAX, TRACK_COUNT,
};
use sp16_model::{
    AppSnapshot, ExitRequest, FxDescriptorId, FxSlotState, HeaderTelemetryMode, KnobParam, LfoDest,
    MixerLevel, ModalSnapshot, OutputRoute, BUILTIN_FX_CATALOG, KNOB_COUNT,
};

use crate::msg::{DragKind, DragTarget, HomeViewMode, TrackChainNode, UiState};
use crate::theme::{
    format_freq_hz, format_gain_db, format_ms, format_pan, rack_color, swatch_to_led, ACCENT_AMBER,
    ACCENT_BLUE, ACCENT_GREEN, ACCENT_MOD, ACCENT_RED, BG_BODY, BG_CANVAS, BG_CARD_SEL, BG_HEADER,
    BG_METER_TRACK, BG_MODAL, BORDER_HAIRLINE, BORDER_STRONG, SHADOW_MODAL, SURFACE_2, SURFACE_3,
    TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
};
use crate::{
    ColorRgba8, DrawCmd, FontSize, RectI16, RenderPlan, TouchTarget, UiIcon, UiMsg, UiTextAlign,
    UiTextStyle, BODY_H, FOOTER_H, HEADER_H, SCREEN_W,
};

pub(crate) const HEADER_Y: i16 = 0;
pub(crate) const BODY_Y: i16 = HEADER_H as i16;
pub(crate) const FOOTER_Y: i16 = (HEADER_H + BODY_H) as i16;

/// Live DSP visual metrics injected via [`TelemetrySnapshot`] to drive real FX analyzers.
#[derive(Copy, Clone, PartialEq, Debug)]
pub struct FxVisualSnapshot {
    /// Input peak level (`0.0..=1.0`) for dynamics/saturation meters.
    pub input_level: f32,
    /// Output peak level (`0.0..=1.0`) for dynamics/saturation meters.
    pub output_level: f32,
    /// Instantaneous gain reduction in dB (`0.0..=24.0`) for Comp / Limiter / Ducker.
    pub gain_reduction_db: f32,
    /// Live LFO phase (`0.0..=1.0`) for LFO / Chorus / Flanger / Phaser / AutoFilter.
    pub lfo_phase_01: f32,
    /// Stereo correlation (`-1.0..=1.0`) for Stereo Width / Utility scope.
    pub stereo_corr: f32,
    /// Live sidechain envelope (`0.0..=1.0`) for Ducker.
    pub sidechain_env: f32,
}

impl Default for FxVisualSnapshot {
    fn default() -> Self {
        Self {
            input_level: 0.0,
            output_level: 0.0,
            gain_reduction_db: 0.0,
            lfo_phase_01: 0.0,
            stereo_corr: 0.85,
            sidechain_env: 0.0,
        }
    }
}

/// Optional live RT audio & hardware telemetry snapshot injected into [`view_with_telemetry`].
///
/// Pure `Copy` data container (zero hardware I/O). Calling [`view`] automatically derives
/// deterministic active/muted VU levels and `muted_zero_cost_mask` from [`AppSnapshot`].
#[derive(Copy, Clone, PartialEq, Debug)]
pub struct TelemetrySnapshot {
    /// Per-rack left peak meter level (`0..=100` percent).
    pub rack_vu: [u8; RACK_COUNT],
    /// Per-rack right peak meter level (`0..=100` percent).
    pub rack_vu_r: [u8; RACK_COUNT],
    /// Per-rack peak-hold marker (`0..=100` percent).
    pub rack_peak_hold: [u8; RACK_COUNT],
    /// Per-track left peak meter level (`0..=100` percent) for the active rack.
    pub track_vu: [u8; TRACK_COUNT],
    /// Per-track right peak meter level (`0..=100` percent) for the active rack.
    pub track_vu_r: [u8; TRACK_COUNT],
    /// Per-track peak-hold marker (`0..=100` percent).
    pub track_peak_hold: [u8; TRACK_COUNT],
    /// Global Send A return peak (`0..=100`, L/R).
    pub send_a_vu: u8,
    pub send_a_vu_r: u8,
    /// Global Send B return peak (`0..=100`, L/R).
    pub send_b_vu: u8,
    pub send_b_vu_r: u8,
    /// Master bus peak (`0..=100`, L/R + peak hold).
    pub master_vu: u8,
    pub master_vu_r: u8,
    pub master_peak_hold: u8,
    /// Bitmask of racks in `MutedZeroCost` (`bit r == 1` -> `0%` DSP CPU, `INV-V3-02`).
    pub muted_zero_cost_mask: u16,
    /// Rolling DSP load percentage (`0..=100`).
    pub dsp_load_pct: u8,
    /// Live 32-bin FFT magnitude spectrum (`0.0..=1.0`) rendered in Track View for `StudioEq`.
    pub eq_spectrum: [f32; 32],
    /// SoC thermal sensor readout in °C.
    pub thermal_c: f32,
    /// Live MemoryBudget usage in MiB (out of `832 MiB` App budget).
    pub ram_used_mib: u16,
    pub ram_budget_mib: u16,
    /// Transport Bar:Beat:Step readout (1-based) and 0..63 sequencer playhead step.
    pub bar: u16,
    pub beat: u8,
    pub step: u8,
    pub playhead_step: u8,
    /// Live DSP visualizer metrics.
    pub fx_visual: FxVisualSnapshot,
    /// Latest locked off-RT detected input BPM (if any).
    pub detected_input_bpm: Option<f32>,
}

impl Default for TelemetrySnapshot {
    fn default() -> Self {
        Self {
            rack_vu: [0; RACK_COUNT],
            rack_vu_r: [0; RACK_COUNT],
            rack_peak_hold: [0; RACK_COUNT],
            track_vu: [0; TRACK_COUNT],
            track_vu_r: [0; TRACK_COUNT],
            track_peak_hold: [0; TRACK_COUNT],
            send_a_vu: 0,
            send_a_vu_r: 0,
            send_b_vu: 0,
            send_b_vu_r: 0,
            master_vu: 0,
            master_vu_r: 0,
            master_peak_hold: 0,
            muted_zero_cost_mask: 0,
            dsp_load_pct: 0,
            eq_spectrum: [0.0; 32],
            thermal_c: 42.5,
            ram_used_mib: 96,
            ram_budget_mib: 832,
            bar: 1,
            beat: 1,
            step: 1,
            playhead_step: 0,
            fx_visual: FxVisualSnapshot::default(),
            detected_input_bpm: None,
        }
    }
}

impl TelemetrySnapshot {
    /// Deterministically derives live stereo VU meter levels, peak hold, and muted zero-cost
    /// flags strictly from `AppSnapshot` state.
    pub fn from_snapshot(snap: &AppSnapshot) -> Self {
        let mut out = Self::default();
        let any_rack_solo = snap.racks.iter().any(|r| r.solo);
        let mut active_racks: u8 = 0;
        let mut max_rack_vu: u8 = 0;
        let mut max_send_a: u8 = 0;
        let mut max_send_b: u8 = 0;

        for (r_idx, rack) in snap.racks.iter().enumerate() {
            let rack_silenced = rack.mute || (any_rack_solo && !rack.solo);
            let any_track_solo = rack.tracks.iter().any(|t| t.solo);
            let audible_tracks = rack
                .tracks
                .iter()
                .filter(|t| !t.mute && (!any_track_solo || t.solo) && t.volume > 0.0)
                .count();
            let has_content = rack
                .tracks
                .iter()
                .any(|t| t.sample_id.is_some() || t.fx_slots.iter().any(|f| !f.is_empty()));

            if rack_silenced {
                out.muted_zero_cost_mask |= 1u16 << r_idx;
                out.rack_vu[r_idx] = 0;
                out.rack_vu_r[r_idx] = 0;
                out.rack_peak_hold[r_idx] = 0;
            } else {
                active_racks = active_racks.saturating_add(1);
                if snap.playing && audible_tracks > 0 && rack.volume > 0.0 {
                    let vol_pct = ((rack.volume.clamp(0.0, 2.0) * 50.0) as u8).min(100);
                    let vu = if has_content {
                        vol_pct.clamp(24, 96)
                    } else {
                        0
                    };
                    out.rack_vu[r_idx] = vu;
                    out.rack_vu_r[r_idx] = vu.saturating_sub(2);
                    out.rack_peak_hold[r_idx] = if vu > 0 {
                        vu.saturating_add(4).min(100)
                    } else {
                        0
                    };
                    if vu > max_rack_vu {
                        max_rack_vu = vu;
                    }
                    for trk in &rack.tracks {
                        if !trk.mute && (!any_track_solo || trk.solo) {
                            let sa = ((trk.send_a.clamp(0.0, 1.0) * (vu as f32)) as u8).min(100);
                            let sb = ((trk.send_b.clamp(0.0, 1.0) * (vu as f32)) as u8).min(100);
                            if sa > max_send_a {
                                max_send_a = sa;
                            }
                            if sb > max_send_b {
                                max_send_b = sb;
                            }
                        }
                    }
                }
            }
        }

        let track_rack_idx = match snap.mixer_level {
            MixerLevel::RackTracks(r) if snap.active_screen == ScreenId::Mixer => r.index(),
            _ => snap.focus.focused_rack.index(),
        };
        let rack = &snap.racks[track_rack_idx];
        let rack_silenced = rack.mute || (any_rack_solo && !rack.solo);
        let any_track_solo = rack.tracks.iter().any(|t| t.solo);
        for (t_idx, trk) in rack.tracks.iter().enumerate() {
            let silenced = rack_silenced || trk.mute || (any_track_solo && !trk.solo);
            if silenced || !snap.playing || trk.volume <= 0.0 || rack.volume <= 0.0 {
                out.track_vu[t_idx] = 0;
                out.track_vu_r[t_idx] = 0;
                out.track_peak_hold[t_idx] = 0;
            } else {
                let scaled = (trk.volume.clamp(0.0, 2.0) * rack.volume.clamp(0.0, 2.0) * 45.0)
                    .clamp(0.0, 100.0) as u8;
                let vu = if trk.sample_id.is_some() {
                    scaled.clamp(28, 96)
                } else {
                    0
                };
                let pan = trk.pan.clamp(-1.0, 1.0);
                let l_scale = (1.0 - pan.max(0.0) * 0.5).clamp(0.3, 1.0);
                let r_scale = (1.0 - (-pan).max(0.0) * 0.5).clamp(0.3, 1.0);
                out.track_vu[t_idx] = ((vu as f32) * l_scale).round() as u8;
                out.track_vu_r[t_idx] = ((vu as f32) * r_scale).round() as u8;
                out.track_peak_hold[t_idx] = if vu > 0 {
                    vu.saturating_add(4).min(100)
                } else {
                    0
                };
            }
        }

        if snap.playing {
            let mst_scale = snap.global_buses.master_volume.clamp(0.0, 2.0);
            out.master_vu = ((max_rack_vu as f32) * mst_scale).clamp(0.0, 100.0) as u8;
            out.master_vu_r = out.master_vu.saturating_sub(2);
            out.master_peak_hold = out.master_vu.saturating_add(3).min(100);
            out.send_a_vu = ((max_send_a as f32) * snap.global_buses.send_a_return.clamp(0.0, 2.0))
                .clamp(0.0, 100.0) as u8;
            out.send_a_vu_r = out.send_a_vu.saturating_sub(2);
            out.send_b_vu = ((max_send_b as f32) * snap.global_buses.send_b_return.clamp(0.0, 2.0))
                .clamp(0.0, 100.0) as u8;
            out.send_b_vu_r = out.send_b_vu.saturating_sub(2);
            out.dsp_load_pct = (active_racks.saturating_mul(4)).min(95);
            out.fx_visual.input_level = f32::from(out.master_vu) / 100.0;
            out.fx_visual.output_level = f32::from(out.master_vu.saturating_sub(4)) / 100.0;
            out.fx_visual.gain_reduction_db = (out.fx_visual.input_level * 8.0).clamp(0.0, 18.0);
            out.fx_visual.sidechain_env = out.fx_visual.input_level;
            let step_idx = (snap.revision % 64) as u8;
            out.playhead_step = step_idx;
            out.bar = ((snap.revision / 16) % 999) as u16 + 1;
            out.beat = ((step_idx / 4) % 4) + 1;
            out.step = (step_idx % 4) + 1;
            out.fx_visual.lfo_phase_01 = ((snap.revision % 32) as f32) / 32.0;
        }

        out
    }

    #[inline]
    pub const fn is_rack_zero_cost(&self, rack_idx: usize) -> bool {
        rack_idx < RACK_COUNT && (self.muted_zero_cost_mask & (1u16 << rack_idx)) != 0
    }
}

pub(crate) struct PlanBuilder {
    pub(crate) commands: Vec<DrawCmd>,
    pub(crate) touch_targets: Vec<RectI16>,
    pub(crate) hit_targets: Vec<TouchTarget>,
    pub(crate) compact_hit_targets: Vec<TouchTarget>,
    pub(crate) drag_targets: Vec<DragTarget>,
}

impl PlanBuilder {
    pub(crate) fn new() -> Self {
        Self {
            commands: Vec::with_capacity(512),
            touch_targets: Vec::with_capacity(96),
            hit_targets: Vec::with_capacity(96),
            compact_hit_targets: Vec::with_capacity(128),
            drag_targets: Vec::with_capacity(48),
        }
    }

    pub(crate) fn clear(&mut self, color: ColorRgba8) {
        self.commands.push(DrawCmd::Clear { color });
    }

    pub(crate) fn fill(&mut self, rect: RectI16, color: ColorRgba8) {
        let clamped = rect.clamp_to_screen();
        if !clamped.is_empty() {
            self.commands.push(DrawCmd::FillRect {
                rect: clamped,
                color,
            });
        }
    }

    pub(crate) fn fill_rounded(&mut self, rect: RectI16, radius: u8, color: ColorRgba8) {
        let clamped = rect.clamp_to_screen();
        if !clamped.is_empty() {
            self.commands.push(DrawCmd::FillRoundedRect {
                rect: clamped,
                radius,
                color,
            });
        }
    }

    pub(crate) fn stroke_rounded(
        &mut self,
        rect: RectI16,
        radius: u8,
        stroke_width: u8,
        color: ColorRgba8,
    ) {
        let clamped = rect.clamp_to_screen();
        if !clamped.is_empty() {
            self.commands.push(DrawCmd::StrokeRoundedRect {
                rect: clamped,
                radius,
                stroke_width: stroke_width.max(1),
                color,
            });
        }
    }

    pub(crate) fn shadow(&mut self, rect: RectI16, radius: u8, blur: u8, color: ColorRgba8) {
        let clamped = rect.clamp_to_screen();
        if !clamped.is_empty() {
            self.commands.push(DrawCmd::DropShadow {
                rect: clamped,
                radius,
                blur,
                color,
            });
        }
    }

    pub(crate) fn polyline(
        &mut self,
        bounds: RectI16,
        points: Vec<(i16, i16)>,
        thickness: u8,
        color: ColorRgba8,
        fill_under: Option<ColorRgba8>,
    ) {
        let clamped = bounds.clamp_to_screen();
        if !clamped.is_empty() && points.len() >= 2 {
            self.commands.push(DrawCmd::Polyline {
                bounds: clamped,
                points,
                thickness: thickness.max(1),
                color,
                fill_under,
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    #[allow(dead_code)]
    pub(crate) fn knob_arc(
        &mut self,
        cx: i16,
        cy: i16,
        radius: u8,
        value_01: f32,
        bipolar: bool,
        accent: ColorRgba8,
        track_bg: ColorRgba8,
    ) {
        self.commands.push(DrawCmd::KnobArc {
            cx,
            cy,
            radius,
            value_01: if value_01.is_finite() {
                value_01.clamp(0.0, 1.0)
            } else {
                0.0
            },
            bipolar,
            accent,
            track_bg,
        });
    }

    pub(crate) fn waveform(
        &mut self,
        rect: RectI16,
        peaks: Vec<(i8, i8)>,
        fill_color: ColorRgba8,
        crest_color: ColorRgba8,
        zero_color: ColorRgba8,
    ) {
        let clamped = rect.clamp_to_screen();
        if !clamped.is_empty() {
            self.commands.push(DrawCmd::Waveform {
                rect: clamped,
                peaks,
                fill_color,
                crest_color,
                zero_color,
            });
        }
    }

    pub(crate) fn icon(&mut self, icon: UiIcon, rect: RectI16, color: ColorRgba8) {
        let clamped = rect.clamp_to_screen();
        if !clamped.is_empty() {
            self.commands.push(DrawCmd::Icon {
                icon,
                rect: clamped,
                color,
            });
        }
    }

    pub(crate) fn styled_text(
        &mut self,
        rect: RectI16,
        text: impl Into<String>,
        style: UiTextStyle,
        align: UiTextAlign,
        color: ColorRgba8,
    ) {
        let clamped = rect.clamp_to_screen();
        if !clamped.is_empty() {
            self.commands.push(DrawCmd::StyledText {
                rect: clamped,
                text: text.into(),
                style,
                align,
                color,
            });
        }
    }

    pub(crate) fn label(
        &mut self,
        rect: RectI16,
        text: impl Into<String>,
        color: ColorRgba8,
        size: FontSize,
    ) {
        let clamped = rect.clamp_to_screen();
        if !clamped.is_empty() {
            self.commands.push(DrawCmd::TextLabel {
                rect: clamped,
                text: text.into(),
                color,
                size,
            });
        }
    }

    pub(crate) fn crosshair(&mut self, cx: i16, cy: i16, radius: u16, color: ColorRgba8) {
        self.commands.push(DrawCmd::Crosshair {
            cx,
            cy,
            radius,
            color,
        });
    }

    pub(crate) fn blit_rgba(&mut self, rect: RectI16, width: u16, height: u16, pixels: Vec<u8>) {
        let clamped = rect.clamp_to_screen();
        if !clamped.is_empty() && width > 0 && height > 0 {
            self.commands.push(DrawCmd::BlitRgba {
                rect: clamped,
                width,
                height,
                pixels,
            });
        }
    }

    pub(crate) fn console_fader(&mut self, rect: RectI16, value_01: f32, active: bool) {
        let clamped = rect.clamp_to_screen();
        if !clamped.is_empty() {
            self.commands.push(DrawCmd::ConsoleFader {
                rect: clamped,
                value_01: if value_01.is_finite() {
                    value_01.clamp(0.0, 1.0)
                } else {
                    0.0
                },
                active,
            });
        }
    }

    pub(crate) fn led_meter(
        &mut self,
        rect: RectI16,
        level_01: f32,
        peak_01: f32,
        low_color: ColorRgba8,
        mid_color: ColorRgba8,
        high_color: ColorRgba8,
    ) {
        let clamped = rect.clamp_to_screen();
        if !clamped.is_empty() {
            self.commands.push(DrawCmd::LedMeter {
                rect: clamped,
                level_01: if level_01.is_finite() {
                    level_01.clamp(0.0, 1.0)
                } else {
                    0.0
                },
                peak_01: if peak_01.is_finite() {
                    peak_01.clamp(0.0, 1.0)
                } else {
                    0.0
                },
                low_color,
                mid_color,
                high_color,
            });
        }
    }

    #[allow(dead_code)]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn mini_ring_knob(
        &mut self,
        cx: i16,
        cy: i16,
        radius: u8,
        value_01: f32,
        bipolar: bool,
        letter: char,
        active_arc: ColorRgba8,
        bg: ColorRgba8,
    ) {
        self.commands.push(DrawCmd::MiniRingKnob {
            cx,
            cy,
            radius,
            value_01: if value_01.is_finite() {
                value_01.clamp(0.0, 1.0)
            } else {
                0.0
            },
            bipolar,
            letter,
            active_arc,
            bg,
        });
    }

    #[allow(dead_code)]
    pub(crate) fn footer_slider(
        &mut self,
        rect: RectI16,
        value_01: f32,
        bipolar: bool,
        stepped_enum: bool,
        active_color: ColorRgba8,
        track_color: ColorRgba8,
    ) {
        let clamped = rect.clamp_to_screen();
        if !clamped.is_empty() {
            self.commands.push(DrawCmd::FooterSlider {
                rect: clamped,
                value_01: if value_01.is_finite() {
                    value_01.clamp(0.0, 1.0)
                } else {
                    0.0
                },
                bipolar,
                stepped_enum,
                active_color,
                track_color,
            });
        }
    }

    pub(crate) fn add_target(&mut self, rect: RectI16, action: UiMsg) {
        let clamped = rect.clamp_to_screen();
        if clamped.meets_touch_target() {
            self.touch_targets.push(clamped);
            self.hit_targets.push(TouchTarget {
                rect: clamped,
                action,
            });
        }
    }

    /// Registers a compact high-density touch target (used for the 16 simultaneous
    /// 40 px Mixer channel strips across 800 px without breaking primary `>= 44x40` targets).
    pub(crate) fn add_compact_target(&mut self, rect: RectI16, action: UiMsg) {
        let clamped = rect.clamp_to_screen();
        if !clamped.is_empty() {
            self.compact_hit_targets.push(TouchTarget {
                rect: clamped,
                action,
            });
        }
    }

    pub(crate) fn add_drag_target(&mut self, rect: RectI16, kind: DragKind) {
        let clamped = rect.clamp_to_screen();
        if !clamped.is_empty() {
            self.drag_targets.push(DragTarget {
                rect: clamped,
                kind,
            });
        }
    }

    /// Renders a flat matte `sixteen-ui` hardware card with crisp `1 px` hairline border.
    pub(crate) fn studio_card(&mut self, rect: RectI16, active: bool, border: ColorRgba8) {
        let fill = if active { BG_CARD_SEL } else { SURFACE_2 };
        self.fill_rounded(rect, 4, fill);
        self.stroke_rounded(rect, 4, 1, border);
    }

    /// Renders a calm matte hardware button (`#1A1E25` fill + `1 px` `#2A303B` hairline at rest,
    /// `#569DFF29` blue selection tint + `1 px` `#569DFF` border when active).
    fn draw_matte_button(&mut self, rect: RectI16, text: impl Into<String>, active: bool) {
        let (fill, border, fg, style) = if active {
            (
                BG_CARD_SEL,
                ACCENT_BLUE,
                TEXT_PRIMARY,
                UiTextStyle::BodyStrong,
            )
        } else {
            (
                SURFACE_2,
                BORDER_HAIRLINE,
                TEXT_SECONDARY,
                UiTextStyle::Badge,
            )
        };
        self.fill_rounded(rect, 4, fill);
        self.stroke_rounded(rect, 4, 1, border);
        let text_rect = RectI16::new(
            rect.x + 4,
            rect.y + 2,
            rect.w.saturating_sub(8),
            rect.h.saturating_sub(4),
        );
        self.styled_text(text_rect, text, style, UiTextAlign::Center, fg);
    }

    pub(crate) fn matte_button(
        &mut self,
        rect: RectI16,
        text: impl Into<String>,
        active: bool,
        action: UiMsg,
    ) {
        self.draw_matte_button(rect, text, active);
        self.add_target(rect, action);
    }

    pub(crate) fn matte_button_compact(
        &mut self,
        rect: RectI16,
        text: impl Into<String>,
        active: bool,
        action: UiMsg,
    ) {
        self.draw_matte_button(rect, text, active);
        self.add_compact_target(rect, action);
    }

    fn draw_semantic_button(
        &mut self,
        rect: RectI16,
        text: impl Into<String>,
        active: bool,
        active_color: ColorRgba8,
    ) {
        let (fill, border, fg, style) = if active {
            (
                SURFACE_3,
                active_color,
                active_color,
                UiTextStyle::BodyStrong,
            )
        } else {
            (
                SURFACE_2,
                BORDER_HAIRLINE,
                TEXT_SECONDARY,
                UiTextStyle::Badge,
            )
        };
        self.fill_rounded(rect, 4, fill);
        self.stroke_rounded(rect, 4, 1, border);
        let text_rect = RectI16::new(
            rect.x + 4,
            rect.y + 2,
            rect.w.saturating_sub(8),
            rect.h.saturating_sub(4),
        );
        self.styled_text(text_rect, text, style, UiTextAlign::Center, fg);
    }

    /// Renders a hardware button that stays calm matte `#1A1E25`/`#2A303B` at rest and lights
    /// up with semantic `active_color` ONLY when `active == true`.
    pub(crate) fn semantic_button(
        &mut self,
        rect: RectI16,
        text: impl Into<String>,
        active: bool,
        active_color: ColorRgba8,
        action: UiMsg,
    ) {
        self.draw_semantic_button(rect, text, active, active_color);
        self.add_target(rect, action);
    }

    pub(crate) fn semantic_button_compact(
        &mut self,
        rect: RectI16,
        text: impl Into<String>,
        active: bool,
        active_color: ColorRgba8,
        action: UiMsg,
    ) {
        self.draw_semantic_button(rect, text, active, active_color);
        self.add_compact_target(rect, action);
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn icon_button(
        &mut self,
        rect: RectI16,
        icon: UiIcon,
        text: impl Into<String>,
        active: bool,
        accent: ColorRgba8,
        action: UiMsg,
    ) {
        let (fill, border, ic_col, fg) = if active {
            (BG_CARD_SEL, accent, accent, TEXT_PRIMARY)
        } else {
            (SURFACE_2, BORDER_HAIRLINE, TEXT_SECONDARY, TEXT_SECONDARY)
        };
        self.fill_rounded(rect, 4, fill);
        self.stroke_rounded(rect, 4, 1, border);
        if rect.h >= 30 && rect.w <= 56 {
            let ic_rect = RectI16::new(rect.x + (rect.w as i16 - 14) / 2, rect.y + 4, 14, 14);
            self.icon(icon, ic_rect, ic_col);
            let txt_rect = RectI16::new(
                rect.x + 1,
                rect.y + rect.h as i16 - 14,
                rect.w.saturating_sub(2),
                12,
            );
            self.styled_text(
                txt_rect,
                text,
                UiTextStyle::Caption,
                UiTextAlign::Center,
                fg,
            );
        } else {
            let ic_rect = RectI16::new(rect.x + 8, rect.y + (rect.h as i16 - 14) / 2, 14, 14);
            self.icon(icon, ic_rect, ic_col);
            let txt_rect = RectI16::new(
                rect.x + 26,
                rect.y + 2,
                rect.w.saturating_sub(32),
                rect.h.saturating_sub(4),
            );
            self.styled_text(
                txt_rect,
                text,
                UiTextStyle::Badge,
                UiTextAlign::Left,
                if active { TEXT_PRIMARY } else { fg },
            );
        }
        self.add_target(rect, action);
    }

    /// Draws a dual stereo vertical studio LED meter (`DrawCmd::LedMeter`, emerald/amber/red + crisp white peak tick).
    pub(crate) fn stereo_meter_v(
        &mut self,
        rect: RectI16,
        vu_l: u8,
        vu_r: u8,
        peak_hold: u8,
        muted: bool,
    ) {
        if rect.w < 4 || rect.h < 8 {
            return;
        }
        let gap = if rect.w >= 7 { 1 } else { 0 };
        let ch_w = ((rect.w - gap) / 2).max(2);
        let x_l = rect.x;
        let x_r = rect.x + ch_w as i16 + gap as i16;
        let pk = if muted {
            0.0
        } else {
            f32::from(peak_hold.min(100)) / 100.0
        };
        for (ch_x, vu) in [(x_l, vu_l), (x_r, vu_r)] {
            let lvl = if muted {
                0.0
            } else {
                f32::from(vu.min(100)) / 100.0
            };
            self.led_meter(
                RectI16::new(ch_x, rect.y, ch_w, rect.h),
                lvl,
                pk,
                ACCENT_GREEN,
                ACCENT_AMBER,
                ACCENT_RED,
            );
        }
    }

    /// Draws a slim horizontal studio level bar with emerald/amber/red thresholds.
    pub(crate) fn meter_bar_h(
        &mut self,
        rect: RectI16,
        vu_pct: u8,
        color_override: Option<ColorRgba8>,
    ) {
        self.fill_rounded(rect, 1, BG_METER_TRACK);
        if vu_pct == 0 {
            return;
        }
        let fill_w = ((u32::from(rect.w) * u32::from(vu_pct.min(100))) / 100) as u16;
        if fill_w > 0 {
            let col = color_override.unwrap_or(if vu_pct >= 95 {
                ACCENT_RED
            } else if vu_pct >= 82 {
                ACCENT_AMBER
            } else {
                ACCENT_GREEN
            });
            self.fill_rounded(RectI16::new(rect.x, rect.y, fill_w, rect.h), 1, col);
        }
    }
}

pub(crate) fn fx_descriptor_display_name(snap: &AppSnapshot, id: FxDescriptorId) -> String {
    for entry in BUILTIN_FX_CATALOG {
        if entry.id == id {
            return entry.name.to_owned();
        }
    }
    for desc in &snap.clap_catalog {
        if desc.descriptor_id() == id {
            return desc.name.clone();
        }
    }
    if id.is_plugin() {
        "CLAP PLUGIN".to_owned()
    } else {
        "FX".to_owned()
    }
}

pub(crate) fn fx_descriptor_name(desc: FxDescriptorId) -> String {
    for entry in BUILTIN_FX_CATALOG {
        if entry.id == desc {
            return entry.name.to_owned();
        }
    }
    if desc.is_plugin() {
        "CLAP PLUGIN".to_owned()
    } else {
        "FX".to_owned()
    }
}

pub(crate) fn fx_slot_label(snap: &AppSnapshot, slot: &FxSlotState) -> String {
    match slot.descriptor {
        Some(id) => {
            let name = fx_descriptor_display_name(snap, id);
            if slot.bypassed {
                format!("{name} [BYP]")
            } else {
                name
            }
        }
        None => "EMPTY".to_owned(),
    }
}

pub(crate) fn compact_sample_name(sample_id: &Option<String>, max_chars: usize) -> String {
    let Some(raw) = sample_id.as_deref() else {
        return "----".to_owned();
    };
    let tail = raw.rsplit('/').next().unwrap_or(raw);
    let stem = tail.split('.').next().unwrap_or(tail);
    let upper = stem.to_ascii_uppercase();
    if upper.chars().count() <= max_chars {
        upper
    } else {
        upper.chars().take(max_chars).collect()
    }
}

#[allow(dead_code)]
pub(crate) fn format_output_route(route: OutputRoute) -> &'static str {
    match route {
        OutputRoute::Main => "MAIN",
        OutputRoute::Out12 => "1-2",
        OutputRoute::Out34 => "3-4",
        OutputRoute::Out56 => "5-6",
        OutputRoute::Out78 => "7-8",
        OutputRoute::Cue => "CUE",
    }
}

pub(crate) fn lfo_dest_label(dest: LfoDest) -> &'static str {
    match dest {
        LfoDest::None => "NONE",
        LfoDest::Pitch => "PITCH",
        LfoDest::Cutoff => "CUTOFF",
        LfoDest::Resonance => "RESO",
        LfoDest::Volume => "VOLUME",
        LfoDest::Pan => "PAN",
        LfoDest::SendA => "SEND A",
        LfoDest::SendB => "SEND B",
        LfoDest::SampleStart => "START",
        LfoDest::Fx1Param1 => "FX1 P1",
    }
}

impl crate::msg::UiState {
    pub fn footer_breadcrumb(&self) -> String {
        if self.xy_fx_open
            || self.show_xy_fx
            || self.xy_fx_view
            || self.xy_fx_active
            || self.xy_fx_screen
        {
            "XY FX".to_owned()
        } else {
            match self.last_screen {
                Some(ScreenId::Home) => "HOME".to_owned(),
                Some(ScreenId::TrackView) => "TRACK".to_owned(),
                Some(ScreenId::Mixer) => "MIXER".to_owned(),
                Some(ScreenId::FxBuses) => "BUSES".to_owned(),
                Some(ScreenId::Sequencer) => "SEQ".to_owned(),
                Some(ScreenId::Arranger) => "SONG".to_owned(),
                Some(ScreenId::Sampling) => "SAMPLING".to_owned(),
                Some(ScreenId::SampleBrowser) => "BROWSER".to_owned(),
                Some(ScreenId::Utility) => "UTILITY".to_owned(),
                Some(ScreenId::TouchCal) => "TOUCH CAL".to_owned(),
                None => "READY".to_owned(),
            }
        }
    }
}

/// Pure Elm/TEA stateless view projection from immutable `AppSnapshot` to `800 x 480` `RenderPlan`.
pub fn view(snap: &AppSnapshot) -> RenderPlan {
    let telemetry = TelemetrySnapshot::from_snapshot(snap);
    let ui = UiState::from_snapshot(snap);
    view_ui(snap, &telemetry, &ui)
}

/// Pure Elm/TEA view projection accepting an explicit RT [`TelemetrySnapshot`].
pub fn view_with_telemetry(snap: &AppSnapshot, telemetry: &TelemetrySnapshot) -> RenderPlan {
    let ui = UiState::from_snapshot(snap);
    view_ui(snap, telemetry, &ui)
}

/// Flagship pure Elm/TEA view projection accepting [`AppSnapshot`], [`TelemetrySnapshot`],
/// and transient [`UiState`] (Split Mixer mode, SoftwareKeyboard, active submodes, CLAP GUI).
fn active_modal_dismiss(snap: &AppSnapshot, ui: &UiState) -> Option<UiMsg> {
    if ui.keyboard.open {
        Some(UiMsg::KeyboardCancel)
    } else if ui.preset_popup_open {
        Some(UiMsg::ClosePresetPopup)
    } else if ui.project_popup_open {
        Some(UiMsg::CloseProjectPopup)
    } else if ui.bpm_popup_open {
        Some(UiMsg::CloseBpmPopup)
    } else if ui.scale_popup_open {
        Some(UiMsg::CloseScalePopup)
    } else if ui.sidechain_popup_open {
        Some(UiMsg::CloseSidechainPopup)
    } else if ui.strip_param_popup_open {
        Some(UiMsg::CloseStripParamPopup)
    } else if ui.copy_popup.is_some() {
        Some(UiMsg::CloseCopyPopup)
    } else if ui.track_type_popup_open {
        Some(UiMsg::CloseTrackTypePopup)
    } else if ui.slice_grid_popup_open {
        Some(UiMsg::CloseSliceGridPopup)
    } else if ui.motion_param_popup_open {
        Some(UiMsg::CloseMotionParamPopup)
    } else if ui.any_extra_popup_open() {
        Some(UiMsg::CloseExtraPopups)
    } else if ui.progress_modal.is_some() {
        Some(UiMsg::NoOp)
    } else if ui.confirm_dialog.is_some() {
        Some(UiMsg::CancelConfirmDialog)
    } else {
        match snap.active_modal() {
            Some(ModalSnapshot::PowerSheet) => Some(UiMsg::PowerCancel),
            Some(ModalSnapshot::FxPicker) => Some(UiMsg::CloseFxPicker),
            Some(ModalSnapshot::ContextSheet) => Some(UiMsg::CloseContextSheet),
            Some(ModalSnapshot::Toast(_)) | None => None,
        }
    }
}

pub fn view_ui(snap: &AppSnapshot, telemetry: &TelemetrySnapshot, ui: &UiState) -> RenderPlan {
    let mut b = PlanBuilder::new();
    let lamp_frame = build_lamp_frame(snap);

    if snap.active_screen == ScreenId::TouchCal {
        browser_utility::render_touch_cal_fullscreen(&mut b, snap);
        return RenderPlan {
            frame_revision: snap.revision,
            active_screen: snap.active_screen,
            full_redraw: true,
            dirty_rects: vec![RectI16::FULL_SCREEN],
            commands: b.commands,
            touch_targets: b.touch_targets,
            hit_targets: b.hit_targets,
            compact_hit_targets: b.compact_hit_targets,
            drag_targets: b.drag_targets,
            lamp_frame,
        };
    }

    b.clear(BG_CANVAS);
    render_global_header(&mut b, snap, telemetry, ui);
    b.fill(RectI16::new(0, BODY_Y, SCREEN_W, BODY_H), BG_BODY);

    match snap.active_screen {
        ScreenId::Home => {
            if ui.home_mode == HomeViewMode::PerfStrip {
                sampling::render_touch_strip_body(&mut b, snap, ui);
            } else {
                home::render_home_body(&mut b, snap, telemetry, ui);
            }
        }
        ScreenId::TrackView => track::render_track_view_body(&mut b, snap, telemetry, ui),
        ScreenId::Mixer => mixer::render_mixer_body(&mut b, snap, telemetry, ui),
        ScreenId::FxBuses => {
            let xy_open = ui.xy_fx_open
                || ui.show_xy_fx
                || ui.xy_fx_view
                || ui.xy_fx_active
                || ui.xy_fx_screen;
            if xy_open {
                xyfx::render_xy_fx_body(&mut b, snap, telemetry, ui);
            } else {
                buses::render_buses_body(&mut b, snap, telemetry, ui);
            }
        }
        ScreenId::Sequencer => sequencer::render_sequencer_body(&mut b, snap, telemetry, ui),
        ScreenId::Arranger => sampling::render_arranger_body(&mut b, snap, telemetry),
        ScreenId::Sampling => sampling::render_sampling_body(&mut b, snap, telemetry, ui),
        ScreenId::SampleBrowser => browser_utility::render_sample_browser_body(&mut b, snap),
        ScreenId::Utility => browser_utility::render_utility_body(&mut b, snap, telemetry, ui),
        ScreenId::TouchCal => {}
    }

    let popup_or_modal_open = ui.keyboard.open
        || ui.preset_popup_open
        || ui.project_popup_open
        || ui.bpm_popup_open
        || ui.scale_popup_open
        || ui.sidechain_popup_open
        || ui.strip_param_popup_open
        || ui.copy_popup.is_some()
        || ui.track_type_popup_open
        || ui.slice_grid_popup_open
        || ui.motion_param_popup_open
        || ui.pitch_range_popup.open
        || ui.input_sources_popup.open
        || ui.midi_channels_popup.open
        || ui.adsr_setting_popup.open
        || ui.lfo_setting_popup.open
        || ui.lfo_shape_popup.open
        || ui.progress_modal.is_some()
        || ui.confirm_dialog.is_some()
        || snap.active_modal().is_some();
    let r_idx = snap.focus.focused_rack.index();
    let t_idx = snap.focus.selected_track.index();
    let trk = &snap.racks[r_idx].tracks[t_idx];
    let node = TrackChainNode::from_focus(snap.focus.rack_layer, trk.selected_fx_slot);
    let xy_open =
        ui.xy_fx_open || ui.show_xy_fx || ui.xy_fx_view || ui.xy_fx_active || ui.xy_fx_screen;
    let is_buses_outputs = snap.active_screen == ScreenId::FxBuses
        && !xy_open
        && ui.buses_tab == crate::BusesTab::Outputs;
    let is_track_menu = snap.active_screen == ScreenId::TrackView && node == TrackChainNode::Src;
    if !(is_buses_outputs && !popup_or_modal_open) {
        render_encoder_footer(&mut b, snap, ui);
    }
    if !popup_or_modal_open && (snap.active_screen == ScreenId::Utility || is_track_menu) {
        b.fill(RectI16::new(0, FOOTER_Y, SCREEN_W, 60), BG_CANVAS);
    }

    // Modals render inside body band y: 52..416 preserving header/footer (INV-V3-05).
    if let Some(dismiss) = active_modal_dismiss(snap, ui) {
        b.touch_targets.clear();
        b.hit_targets.clear();
        b.compact_hit_targets.clear();
        b.drag_targets.clear();
        b.add_target(RectI16::FULL_SCREEN, dismiss);
    }
    if ui.keyboard.open {
        browser_utility::render_software_keyboard_modal(&mut b, ui);
    } else if ui.preset_popup_open {
        browser_utility::render_preset_browser_popup(&mut b, snap, ui);
    } else if ui.project_popup_open {
        browser_utility::render_project_modal_popup(&mut b, snap);
    } else if ui.bpm_popup_open {
        browser_utility::render_bpm_quantize_popup(&mut b, snap, ui);
    } else if ui.scale_popup_open {
        browser_utility::render_scale_picker_popup(&mut b, snap);
    } else if ui.sidechain_popup_open {
        browser_utility::render_sidechain_source_popup(&mut b, ui);
    } else if ui.strip_param_popup_open {
        browser_utility::render_strip_param_popup(&mut b, ui);
    } else if ui.copy_popup.is_some() {
        browser_utility::render_copy_target_popup(&mut b, ui);
    } else if ui.track_type_popup_open {
        browser_utility::render_track_type_popup(&mut b, ui);
    } else if ui.slice_grid_popup_open {
        browser_utility::render_slice_grid_popup(&mut b, ui);
    } else if ui.motion_param_popup_open {
        browser_utility::render_motion_param_popup(&mut b, ui);
    } else if ui.pitch_range_popup.open
        || ui.input_sources_popup.open
        || ui.midi_channels_popup.open
        || ui.adsr_setting_popup.open
        || ui.lfo_setting_popup.open
        || ui.lfo_shape_popup.open
    {
        popups_extra::render_extra_popups(&mut b, ui);
    } else if ui.progress_modal.is_some() {
        browser_utility::render_progress_modal(&mut b, ui);
    } else if ui.confirm_dialog.is_some() {
        browser_utility::render_confirm_dialog_popup(&mut b, ui);
    } else if let Some(modal) = snap.active_modal() {
        match modal {
            ModalSnapshot::PowerSheet => browser_utility::render_power_sheet_modal(&mut b),
            ModalSnapshot::FxPicker => track::render_fx_picker_sheet(&mut b, snap),
            ModalSnapshot::ContextSheet => {
                browser_utility::render_context_sheet_modal(&mut b, snap)
            }
            ModalSnapshot::Toast(ref msg) => browser_utility::render_toast_banner(&mut b, msg),
        }
    }

    if let Some(ref message) = ui.toast_message {
        render_toast_pill(&mut b, message, ui.toast_kind);
    }

    let screen_changed = ui
        .last_screen
        .is_some_and(|prev| prev != snap.active_screen);
    let full_redraw = screen_changed
        || ui.keyboard.open
        || ui.preset_popup_open
        || ui.project_popup_open
        || ui.bpm_popup_open
        || ui.scale_popup_open
        || ui.sidechain_popup_open
        || ui.strip_param_popup_open
        || ui.copy_popup.is_some()
        || ui.track_type_popup_open
        || ui.slice_grid_popup_open
        || ui.motion_param_popup_open
        || ui.pitch_range_popup.open
        || ui.input_sources_popup.open
        || ui.midi_channels_popup.open
        || ui.adsr_setting_popup.open
        || ui.lfo_setting_popup.open
        || ui.lfo_shape_popup.open
        || ui.progress_modal.is_some()
        || ui.confirm_dialog.is_some()
        || ui.toast_message.is_some()
        || snap.fx_picker.open
        || snap.active_modal().is_some();
    let dirty_rects = if full_redraw {
        vec![RectI16::FULL_SCREEN]
    } else {
        vec![
            RectI16::new(0, 0, SCREEN_W, HEADER_H),
            RectI16::new(0, BODY_Y, SCREEN_W, BODY_H),
            RectI16::new(0, FOOTER_Y, SCREEN_W, FOOTER_H),
        ]
    };

    RenderPlan {
        frame_revision: snap.revision,
        active_screen: snap.active_screen,
        full_redraw,
        dirty_rects,
        commands: b.commands,
        touch_targets: b.touch_targets,
        hit_targets: b.hit_targets,
        compact_hit_targets: b.compact_hit_targets,
        drag_targets: b.drag_targets,
        lamp_frame,
    }
}

/// Non-blocking `x=150..650, y=4..22` top toast pill. Never clears underlying hit targets.
fn render_toast_pill(b: &mut PlanBuilder, message: &str, kind: u8) {
    let (accent, icon) = match kind {
        1 => (ACCENT_GREEN, Some(UiIcon::Check)),
        2 => (ACCENT_AMBER, Some(UiIcon::Warn)),
        3 => (ACCENT_RED, Some(UiIcon::Warn)),
        _ => (ACCENT_BLUE, None),
    };
    let pill = RectI16::new(150, 4, 500, 18);
    b.shadow(pill, 9, 4, SHADOW_MODAL);
    b.fill_rounded(pill, 9, BG_MODAL);
    b.stroke_rounded(pill, 9, 1, accent);
    if let Some(icon) = icon {
        b.icon(icon, RectI16::new(160, 7, 12, 12), accent);
    } else {
        b.fill_rounded(RectI16::new(162, 10, 6, 6), 3, accent);
    }
    b.styled_text(
        RectI16::new(178, 5, 462, 16),
        message,
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );
}

fn header_breadcrumb(snap: &AppSnapshot, ui: &UiState) -> String {
    let r_num = snap.focus.focused_rack.get() + 1;
    let t_num = snap.focus.selected_track.get() + 1;
    let trk =
        &snap.racks[snap.focus.focused_rack.index()].tracks[snap.focus.selected_track.index()];
    match snap.active_screen {
        ScreenId::Home => {
            if ui.home_mode == HomeViewMode::PerfStrip {
                "HOME > TOUCH STRIP".to_owned()
            } else {
                "HOME".to_owned()
            }
        }
        ScreenId::TrackView => {
            let node = TrackChainNode::from_focus(snap.focus.rack_layer, trk.selected_fx_slot);
            let tail = match node {
                TrackChainNode::Src => "SOURCE".to_owned(),
                TrackChainNode::Adsr => "AMP ENVELOPE".to_owned(),
                TrackChainNode::Lfo => "LFO & MOD".to_owned(),
                TrackChainNode::Fx1 | TrackChainNode::Fx2 | TrackChainNode::Fx3 => {
                    let slot = usize::from(trk.selected_fx_slot).min(2);
                    fx_slot_label(snap, &trk.fx_slots[slot])
                }
            };
            format!("HOME > R{r_num:02}·T{t_num:02} > {tail}")
        }
        ScreenId::Mixer => "HOME > MIXER".to_owned(),
        ScreenId::FxBuses => {
            let xy_open = ui.xy_fx_open
                || ui.show_xy_fx
                || ui.xy_fx_view
                || ui.xy_fx_active
                || ui.xy_fx_screen;
            if xy_open {
                "HOME > XY FX".to_owned()
            } else {
                "HOME > BUSES".to_owned()
            }
        }
        ScreenId::Sequencer => format!("HOME > R{r_num:02}·T{t_num:02} > SEQUENCER"),
        ScreenId::Arranger => "HOME > SONG".to_owned(),
        ScreenId::Sampling => format!("HOME > R{r_num:02}·T{t_num:02} > SAMPLING"),
        ScreenId::SampleBrowser => "HOME > BROWSER".to_owned(),
        ScreenId::Utility => format!("HOME > UTILITY > {}", snap.utility_tab.label()),
        ScreenId::TouchCal => "TOUCH CALIBRATION".to_owned(),
    }
}

fn render_global_header(
    b: &mut PlanBuilder,
    snap: &AppSnapshot,
    telemetry: &TelemetrySnapshot,
    ui: &UiState,
) {
    // Base FillRect preserves contract check (0, 0, 800, 52) on matte #090B0E.
    b.fill(RectI16::new(0, HEADER_Y, SCREEN_W, HEADER_H), BG_CANVAS);

    let r_idx = snap.focus.focused_rack.index();
    let t_idx = snap.focus.selected_track.index();
    let trk = &snap.racks[r_idx].tracks[t_idx];

    // -----------------------------------------------------------------------
    // Row 1 (y = 0..16, h = 16 px): Status & Breadcrumb Bar on #090B0E
    // -----------------------------------------------------------------------
    b.fill(
        RectI16::new(0, 19, SCREEN_W, 1),
        ColorRgba8::rgb(19, 22, 28),
    ); // #13161C hairline
    b.styled_text(
        RectI16::new(10, 1, 420, 14),
        header_breadcrumb(snap, ui),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );

    // Right indicators right-aligned x=790 pitch 30 (slots: 790,760,730,700,670,640,...)
    let (mode_txt, mode_bg, mode_fg) = if snap.wave_edit.recording {
        ("REC", ACCENT_RED, BG_CANVAS)
    } else if snap.shift_held {
        ("SHIFT", ACCENT_AMBER, BG_CANVAS)
    } else if snap.arm_mute_latch.armed {
        ("MUTE", ACCENT_AMBER, BG_CANVAS)
    } else if snap.playing {
        ("PLAY", SURFACE_2, TEXT_PRIMARY)
    } else {
        ("STOP", SURFACE_2, TEXT_SECONDARY)
    };
    let play_x = 790i16 - 18;
    b.icon(
        UiIcon::Play,
        RectI16::new(play_x, 3, 10, 10),
        if snap.playing {
            ACCENT_GREEN
        } else {
            TEXT_MUTED
        },
    );
    let dot_x = play_x - 30;
    b.fill_rounded(
        RectI16::new(dot_x + 12, 5, 6, 6),
        3,
        if snap.wave_edit.recording {
            ACCENT_RED
        } else {
            TEXT_MUTED
        },
    );
    let out_x = dot_x - 30;
    b.styled_text(
        RectI16::new(out_x, 1, 26, 14),
        "OUT",
        UiTextStyle::Caption,
        UiTextAlign::Right,
        if telemetry.master_vu > 4 {
            TEXT_SECONDARY
        } else {
            TEXT_MUTED
        },
    );
    let in_x = out_x - 30;
    b.styled_text(
        RectI16::new(in_x, 1, 18, 14),
        "IN",
        UiTextStyle::Caption,
        UiTextAlign::Right,
        if snap.wave_edit.recording {
            ACCENT_RED
        } else {
            TEXT_MUTED
        },
    );
    let pit_txt = if trk.stretch_mode == sp16_model::StretchMode::Off {
        "PIT"
    } else {
        "STR"
    };
    let pit_x = in_x - 30;
    b.styled_text(
        RectI16::new(pit_x, 1, 26, 14),
        pit_txt,
        UiTextStyle::Caption,
        UiTextAlign::Right,
        TEXT_SECONDARY,
    );
    let mode_x = pit_x - 48;
    let mode_pill = RectI16::new(mode_x, 2, 44, 12);
    b.fill_rounded(mode_pill, 2, mode_bg);
    if mode_bg == SURFACE_2 {
        b.stroke_rounded(mode_pill, 2, 1, BORDER_HAIRLINE);
    }
    b.styled_text(
        mode_pill,
        mode_txt,
        UiTextStyle::Caption,
        UiTextAlign::Center,
        mode_fg,
    );
    let tel_str = match snap.config.header_telemetry {
        HeaderTelemetryMode::Dsp => format!(
            "DSP {:>2}% {:.0}C",
            telemetry.dsp_load_pct, telemetry.thermal_c
        ),
        HeaderTelemetryMode::Cpu => format!(
            "RAM {}/{}M {:.0}C",
            telemetry.ram_used_mib, telemetry.ram_budget_mib, telemetry.thermal_c
        ),
        HeaderTelemetryMode::Off => format!("{:.0}C", telemetry.thermal_c),
    };
    let tel_col = if telemetry.thermal_c >= 75.0 || telemetry.dsp_load_pct >= 80 {
        ACCENT_AMBER
    } else {
        TEXT_SECONDARY
    };
    b.styled_text(
        RectI16::new(430, 1, (mode_x - 436).max(0) as u16, 14),
        tel_str,
        UiTextStyle::Caption,
        UiTextAlign::Right,
        tel_col,
    );

    // -----------------------------------------------------------------------
    // Row 2 (y = 20..70, h = 50 px): Context Bar on #13161B
    // -----------------------------------------------------------------------
    b.fill(RectI16::new(0, 20, SCREEN_W, 50), BG_HEADER);
    b.fill(
        RectI16::new(0, HEADER_H as i16 - 1, SCREEN_W, 1),
        BORDER_STRONG,
    );

    let card_y: i16 = 25;
    let card_h: u16 = 40;
    let hit_y: i16 = 25;
    let hit_h: u16 = 40;
    let draw_ctx_card =
        |b: &mut PlanBuilder, vis: RectI16, hit: RectI16, active: bool, action: UiMsg| {
            let fill = if active { BG_CARD_SEL } else { SURFACE_2 };
            let border = if active { ACCENT_BLUE } else { BORDER_HAIRLINE };
            b.fill_rounded(vis, 2, fill);
            b.stroke_rounded(vis, 2, 1, border);
            if active {
                b.fill(
                    RectI16::new(vis.x + 1, vis.y, vis.w.saturating_sub(2), 2),
                    ACCENT_BLUE,
                );
            }
            b.add_target(hit, action);
        };

    // 1. Project card
    let doc_vis = RectI16::new(10, card_y, 50, card_h);
    let doc_active = ui.project_popup_open || snap.context_sheet.open;
    draw_ctx_card(
        b,
        doc_vis,
        RectI16::new(10, hit_y, 50, hit_h),
        doc_active,
        UiMsg::OpenProjectPopup,
    );
    b.icon(
        UiIcon::Document,
        RectI16::new(10 + (50 - 15) / 2, 29, 15, 15),
        if doc_active {
            ACCENT_BLUE
        } else {
            TEXT_PRIMARY
        },
    );

    // 2. BPM card
    let bpm_vis = RectI16::new(65, card_y, 85, card_h);
    draw_ctx_card(
        b,
        bpm_vis,
        RectI16::new(65, hit_y, 85, hit_h),
        ui.bpm_popup_open,
        UiMsg::OpenBpmPopup,
    );
    b.styled_text(
        RectI16::new(65, 28, 85, 11),
        "BPM",
        UiTextStyle::Caption,
        UiTextAlign::Center,
        TEXT_SECONDARY,
    );
    let bpm_whole = snap.bpm_x100 / 100;
    let bpm_frac = (snap.bpm_x100 % 100) / 10;
    b.styled_text(
        RectI16::new(65, 43, 85, 18),
        format!("{bpm_whole}.{bpm_frac}"),
        UiTextStyle::Value,
        UiTextAlign::Center,
        TEXT_PRIMARY,
    );

    // 3. BAR:BEAT:STEP transport card
    let bbs_vis = RectI16::new(155, card_y, 130, card_h);
    draw_ctx_card(
        b,
        bbs_vis,
        RectI16::new(155, hit_y, 130, hit_h),
        false,
        UiMsg::TogglePlay,
    );
    b.styled_text(
        RectI16::new(155, 28, 130, 11),
        "BAR:BEAT:STEP",
        UiTextStyle::Caption,
        UiTextAlign::Center,
        TEXT_SECONDARY,
    );
    b.styled_text(
        RectI16::new(155, 43, 130, 18),
        format!(
            "{:03}:{:02}:{:02}",
            telemetry.bar, telemetry.beat, telemetry.step
        ),
        UiTextStyle::Value,
        UiTextAlign::Center,
        if snap.playing {
            ACCENT_GREEN
        } else {
            TEXT_PRIMARY
        },
    );

    // 4. Five nav/status cards (Global ContextBar is always visible & immutable across all screens).
    let xy_open =
        ui.xy_fx_open || ui.show_xy_fx || ui.xy_fx_view || ui.xy_fx_active || ui.xy_fx_screen;
    let is_device_fx = snap.active_screen == ScreenId::TrackView
        && matches!(
            TrackChainNode::from_focus(snap.focus.rack_layer, trk.selected_fx_slot),
            TrackChainNode::Fx1 | TrackChainNode::Fx2 | TrackChainNode::Fx3
        );
    let nav_items: [(ScreenId, UiIcon, &str, i16, u16); 5] = [
        (ScreenId::Mixer, UiIcon::Mixer, "MIXER", 290, 90),
        (ScreenId::FxBuses, UiIcon::Fx, "BUSES (19)", 385, 100),
        (ScreenId::FxBuses, UiIcon::Fx, "XY FX", 490, 100),
        (ScreenId::Arranger, UiIcon::Song, "SONG", 595, 90),
        (ScreenId::Utility, UiIcon::Utility, "UTILITY", 690, 100),
    ];
    for (screen, icon, label, x, w) in nav_items {
        let vis = RectI16::new(x, card_y, w, card_h);
        let active = if label == "BUSES (19)" {
            (snap.active_screen == ScreenId::FxBuses && !xy_open) || is_device_fx
        } else if label == "XY FX" {
            xy_open
        } else {
            snap.active_screen == screen
        };
        let target = if label == "XY FX" {
            UiMsg::OpenXyFx
        } else {
            UiMsg::NavScreen(screen)
        };
        let hit_rect = if snap.active_screen == ScreenId::Utility && screen == ScreenId::Utility {
            RectI16::new(746, hit_y, 44, hit_h)
        } else {
            RectI16::new(x, hit_y, w, hit_h)
        };
        draw_ctx_card(b, vis, hit_rect, active, target);
        b.icon(
            icon,
            RectI16::new(x + (w as i16 - 15) / 2, 29, 15, 15),
            if active { ACCENT_BLUE } else { TEXT_PRIMARY },
        );
        b.styled_text(
            RectI16::new(x + 1, 49, w.saturating_sub(2), 12),
            label,
            UiTextStyle::Caption,
            UiTextAlign::Center,
            if active { ACCENT_BLUE } else { TEXT_SECONDARY },
        );
    }
}

/// Dynamic parameter column descriptor for the `sixteen-ui` `64 px` `K1..K6` footer.
struct KnobDisplay {
    label: String,
    value_text: String,
    norm_01: f32,
    bipolar: bool,
    #[allow(dead_code)]
    stepped_enum: bool,
    lockable: bool,
}

fn knob_from_model(k: &KnobParam) -> KnobDisplay {
    let span = (k.max - k.min).max(1) as f32;
    let norm = ((k.value - k.min) as f32 / span).clamp(0.0, 1.0);
    let bipolar = k.min < 0 && k.max > 0;
    let value_text = if bipolar {
        if k.value == 0 {
            "C".to_owned()
        } else if k.value > 0 {
            format!("+{}", k.value)
        } else {
            format!("{}", k.value)
        }
    } else {
        format!("{}", k.value)
    };
    KnobDisplay {
        label: k.name.to_owned(),
        value_text,
        norm_01: norm,
        bipolar,
        stepped_enum: false,
        lockable: true,
    }
}

fn dynamic_footer_knobs(snap: &AppSnapshot, ui: &UiState) -> [KnobDisplay; KNOB_COUNT] {
    let r_idx = snap.focus.focused_rack.index();
    let t_idx = snap.focus.selected_track.index();
    let rack = &snap.racks[r_idx];
    let trk = &rack.tracks[t_idx];

    let xy_open =
        ui.xy_fx_open || ui.show_xy_fx || ui.xy_fx_view || ui.xy_fx_active || ui.xy_fx_screen;
    match (snap.active_screen, xy_open) {
        (ScreenId::FxBuses, true) => {
            let xy = ui.xy_fx;
            [
                KnobDisplay {
                    label: "EFFECT".to_owned(),
                    value_text: xy.mode.label().to_owned(),
                    norm_01: (xy.mode as u8 as f32) / 21.0,
                    bipolar: false,
                    stepped_enum: true,
                    lockable: true,
                },
                KnobDisplay {
                    label: "X".to_owned(),
                    value_text: format!("{:.2}", xy.x),
                    norm_01: xy.x,
                    bipolar: false,
                    stepped_enum: false,
                    lockable: true,
                },
                KnobDisplay {
                    label: "Y".to_owned(),
                    value_text: format!("{:.2}", xy.y),
                    norm_01: xy.y,
                    bipolar: false,
                    stepped_enum: false,
                    lockable: true,
                },
                KnobDisplay {
                    label: "MIX".to_owned(),
                    value_text: format!("{}%", (xy.mix * 100.0).round() as u16),
                    norm_01: xy.mix,
                    bipolar: false,
                    stepped_enum: false,
                    lockable: true,
                },
                KnobDisplay {
                    label: "HOLD/REL".to_owned(),
                    value_text: if xy.hold { "HOLD" } else { "REL" }.to_owned(),
                    norm_01: if xy.hold { 1.0 } else { 0.0 },
                    bipolar: false,
                    stepped_enum: true,
                    lockable: true,
                },
                KnobDisplay {
                    label: "TARGET".to_owned(),
                    value_text: match xy.target {
                        sp16_core::XyFxTarget::Master => "MST".to_owned(),
                        sp16_core::XyFxTarget::SendA => "S-A".to_owned(),
                        sp16_core::XyFxTarget::SendB => "S-B".to_owned(),
                        sp16_core::XyFxTarget::Rack(r) => format!("R{:02}", r + 1),
                        sp16_core::XyFxTarget::Track { rack, track } => {
                            format!("R{:02}T{:02}", rack + 1, track + 1)
                        }
                    },
                    norm_01: 0.5,
                    bipolar: false,
                    stepped_enum: true,
                    lockable: true,
                },
            ]
        }
        (ScreenId::FxBuses, false) => {
            let p6 = &snap.prophet6;
            let freq_hz = 20.0 * (1000.0_f32).powf(p6.cutoff.clamp(0.0, 1.0));
            let hpf_hz = 20.0 * (250.0_f32).powf(p6.hpf.clamp(0.0, 1.0));
            [
                KnobDisplay {
                    label: "CUTOFF".to_owned(),
                    value_text: format_freq_hz(freq_hz),
                    norm_01: p6.cutoff,
                    bipolar: false,
                    stepped_enum: false,
                    lockable: true,
                },
                KnobDisplay {
                    label: "RESO".to_owned(),
                    value_text: format!("{}%", (p6.resonance * 100.0).round() as u16),
                    norm_01: p6.resonance,
                    bipolar: false,
                    stepped_enum: false,
                    lockable: true,
                },
                KnobDisplay {
                    label: "DRIVE".to_owned(),
                    value_text: format!("{}%", (p6.drive * 100.0).round() as u16),
                    norm_01: p6.drive,
                    bipolar: false,
                    stepped_enum: false,
                    lockable: true,
                },
                KnobDisplay {
                    label: "HPF".to_owned(),
                    value_text: format_freq_hz(hpf_hz),
                    norm_01: p6.hpf,
                    bipolar: false,
                    stepped_enum: false,
                    lockable: true,
                },
                KnobDisplay {
                    label: "SEND A".to_owned(),
                    value_text: format_gain_db(sp16_model::bus_vol_u8_to_linear(snap.send_a_vol)),
                    norm_01: (f32::from(snap.send_a_vol.min(sp16_model::MAX_BUS_VOL))
                        / f32::from(sp16_model::MAX_BUS_VOL))
                    .clamp(0.0, 1.0),
                    bipolar: false,
                    stepped_enum: false,
                    lockable: false,
                },
                KnobDisplay {
                    label: "MASTER".to_owned(),
                    value_text: format_gain_db(sp16_model::bus_vol_u8_to_linear(snap.master_vol)),
                    norm_01: (f32::from(snap.master_vol.min(sp16_model::MAX_BUS_VOL))
                        / f32::from(sp16_model::MAX_BUS_VOL))
                    .clamp(0.0, 1.0),
                    bipolar: false,
                    stepped_enum: false,
                    lockable: false,
                },
            ]
        }
        (ScreenId::Mixer, _) => [
            KnobDisplay {
                label: "VOLUME".to_owned(),
                value_text: format_gain_db(trk.volume),
                norm_01: (trk.volume / 2.0).clamp(0.0, 1.0),
                bipolar: false,
                stepped_enum: false,
                lockable: true,
            },
            KnobDisplay {
                label: "PAN".to_owned(),
                value_text: format_pan(trk.pan),
                norm_01: ((trk.pan + 1.0) * 0.5).clamp(0.0, 1.0),
                bipolar: true,
                stepped_enum: false,
                lockable: true,
            },
            KnobDisplay {
                label: "SEND A".to_owned(),
                value_text: format!("{}%", (trk.send_a * 100.0).round() as u16),
                norm_01: trk.send_a,
                bipolar: false,
                stepped_enum: false,
                lockable: true,
            },
            KnobDisplay {
                label: "SEND B".to_owned(),
                value_text: format!("{}%", (trk.send_b * 100.0).round() as u16),
                norm_01: trk.send_b,
                bipolar: false,
                stepped_enum: false,
                lockable: false,
            },
            KnobDisplay {
                label: format!("R{:02} VOL", r_idx + 1),
                value_text: format_gain_db(rack.volume),
                norm_01: (rack.volume / 2.0).clamp(0.0, 1.0),
                bipolar: false,
                stepped_enum: false,
                lockable: false,
            },
            KnobDisplay {
                label: "MASTER".to_owned(),
                value_text: format_gain_db(sp16_model::bus_vol_u8_to_linear(snap.master_vol)),
                norm_01: (f32::from(snap.master_vol.min(sp16_model::MAX_BUS_VOL))
                    / f32::from(sp16_model::MAX_BUS_VOL))
                .clamp(0.0, 1.0),
                bipolar: false,
                stepped_enum: false,
                lockable: false,
            },
        ],
        (ScreenId::TrackView, _) => {
            let node = TrackChainNode::from_focus(snap.focus.rack_layer, trk.selected_fx_slot);
            match node {
                TrackChainNode::Adsr => {
                    let a = trk.adsr;
                    [
                        KnobDisplay {
                            label: "ATTACK".to_owned(),
                            value_text: format_ms(a.attack_ms),
                            norm_01: (a.attack_ms / 2_000.0).clamp(0.0, 1.0),
                            bipolar: false,
                            stepped_enum: false,
                            lockable: true,
                        },
                        KnobDisplay {
                            label: "HOLD".to_owned(),
                            value_text: format_ms(a.hold_ms),
                            norm_01: (a.hold_ms / 1_000.0).clamp(0.0, 1.0),
                            bipolar: false,
                            stepped_enum: false,
                            lockable: true,
                        },
                        KnobDisplay {
                            label: "DECAY".to_owned(),
                            value_text: format_ms(a.decay_ms),
                            norm_01: (a.decay_ms / 4_000.0).clamp(0.0, 1.0),
                            bipolar: false,
                            stepped_enum: false,
                            lockable: true,
                        },
                        KnobDisplay {
                            label: "SUSTAIN".to_owned(),
                            value_text: format!("{}%", (a.sustain * 100.0).round() as u16),
                            norm_01: a.sustain,
                            bipolar: false,
                            stepped_enum: false,
                            lockable: true,
                        },
                        KnobDisplay {
                            label: "RELEASE".to_owned(),
                            value_text: format_ms(a.release_ms),
                            norm_01: (a.release_ms / 4_000.0).clamp(0.0, 1.0),
                            bipolar: false,
                            stepped_enum: false,
                            lockable: true,
                        },
                        KnobDisplay {
                            label: "CURVE".to_owned(),
                            value_text: format!("{:+.0}%", a.curve * 100.0),
                            norm_01: ((a.curve + 1.0) * 0.5).clamp(0.0, 1.0),
                            bipolar: true,
                            stepped_enum: false,
                            lockable: false,
                        },
                    ]
                }
                TrackChainNode::Lfo => {
                    let lfo = trk.lfo;
                    [
                        KnobDisplay {
                            label: "RATE".to_owned(),
                            value_text: format!("{:.2} Hz", lfo.rate_hz),
                            norm_01: (lfo.rate_hz / 20.0).clamp(0.0, 1.0),
                            bipolar: false,
                            stepped_enum: false,
                            lockable: true,
                        },
                        KnobDisplay {
                            label: "DEPTH".to_owned(),
                            value_text: format!("{:+.0}%", lfo.depth * 100.0),
                            norm_01: ((lfo.depth + 1.0) * 0.5).clamp(0.0, 1.0),
                            bipolar: true,
                            stepped_enum: false,
                            lockable: true,
                        },
                        KnobDisplay {
                            label: "PHASE".to_owned(),
                            value_text: format!("{}°", lfo.phase_deg),
                            norm_01: f32::from(lfo.phase_deg) / 360.0,
                            bipolar: false,
                            stepped_enum: false,
                            lockable: false,
                        },
                        KnobDisplay {
                            label: "SHAPE".to_owned(),
                            value_text: lfo.shape.label().to_owned(),
                            norm_01: f32::from(lfo.shape.as_u8()) / 7.0,
                            bipolar: false,
                            stepped_enum: true,
                            lockable: false,
                        },
                        KnobDisplay {
                            label: "DEST".to_owned(),
                            value_text: lfo_dest_label(lfo.dest).to_owned(),
                            norm_01: f32::from(lfo.dest.as_u8()) / 9.0,
                            bipolar: false,
                            stepped_enum: true,
                            lockable: false,
                        },
                        KnobDisplay {
                            label: "MODE".to_owned(),
                            value_text: match lfo.mode {
                                sp16_model::LfoMode::Free => "FREE",
                                sp16_model::LfoMode::Trigger => "TRIG",
                                sp16_model::LfoMode::OneShot => "1-SHOT",
                                sp16_model::LfoMode::Sync => "SYNC",
                            }
                            .to_owned(),
                            norm_01: f32::from(lfo.mode.as_u8()) / 3.0,
                            bipolar: false,
                            stepped_enum: true,
                            lockable: false,
                        },
                    ]
                }
                TrackChainNode::Fx1 | TrackChainNode::Fx2 | TrackChainNode::Fx3 => {
                    let slot_idx = usize::from(trk.selected_fx_slot).min(2);
                    let slot = &trk.fx_slots[slot_idx];
                    let labels = fx_param_labels(snap, slot.descriptor);
                    core::array::from_fn(|i| {
                        let v = slot.params[i].clamp(0.0, 1.0);
                        let (txt, bip) = format_fx_param_value(slot.descriptor, i, v);
                        KnobDisplay {
                            label: labels[i].clone(),
                            value_text: txt,
                            norm_01: v,
                            bipolar: bip,
                            stepped_enum: false,
                            lockable: true,
                        }
                    })
                }
                TrackChainNode::Src => core::array::from_fn(|i| knob_from_model(&snap.knobs[i])),
            }
        }
        (ScreenId::Sequencer, _) => {
            let pat = trk.pattern_or_default(rack.active_pattern);
            let step = &pat.steps[usize::from(ui.seq_selected_step.min(63))];
            let swg = pat.swing_pct.unwrap_or(snap.swing_pct);
            [
                KnobDisplay {
                    label: "VELOCITY".to_owned(),
                    value_text: format!("{}", step.velocity),
                    norm_01: f32::from(step.velocity) / 127.0,
                    bipolar: false,
                    stepped_enum: false,
                    lockable: true,
                },
                KnobDisplay {
                    label: "PROB".to_owned(),
                    value_text: format!("{}%", step.probability),
                    norm_01: f32::from(step.probability) / 100.0,
                    bipolar: false,
                    stepped_enum: false,
                    lockable: true,
                },
                KnobDisplay {
                    label: "MICRO".to_owned(),
                    value_text: format!("{:+}", step.micro_offset),
                    norm_01: (f32::from(step.micro_offset) + 24.0) / 48.0,
                    bipolar: true,
                    stepped_enum: false,
                    lockable: true,
                },
                KnobDisplay {
                    label: "RATCHET".to_owned(),
                    value_text: format!("{}x", step.ratchet),
                    norm_01: f32::from(step.ratchet.saturating_sub(1)) / 7.0,
                    bipolar: false,
                    stepped_enum: true,
                    lockable: true,
                },
                KnobDisplay {
                    label: "LENGTH".to_owned(),
                    value_text: format!("{} ST", trk.pattern_length),
                    norm_01: f32::from(trk.pattern_length) / 64.0,
                    bipolar: false,
                    stepped_enum: false,
                    lockable: false,
                },
                KnobDisplay {
                    label: "SWING".to_owned(),
                    value_text: format!("{swg}%"),
                    norm_01: f32::from(swg.saturating_sub(50)) / 25.0,
                    bipolar: false,
                    stepped_enum: false,
                    lockable: false,
                },
            ]
        }
        (ScreenId::Sampling, _) => {
            let we = &snap.wave_edit;
            let total = we.total_frames.max(1) as f32;
            [
                KnobDisplay {
                    label: "START".to_owned(),
                    value_text: format!("{}", we.trim_start),
                    norm_01: (we.trim_start as f32 / total).clamp(0.0, 1.0),
                    bipolar: false,
                    stepped_enum: false,
                    lockable: false,
                },
                KnobDisplay {
                    label: "END".to_owned(),
                    value_text: format!("{}", we.trim_end),
                    norm_01: (we.trim_end as f32 / total).clamp(0.0, 1.0),
                    bipolar: false,
                    stepped_enum: false,
                    lockable: false,
                },
                KnobDisplay {
                    label: "SCALE".to_owned(),
                    value_text: format!("{}%", we.scale_pct),
                    norm_01: (f32::from(we.scale_pct.saturating_sub(25)) / 375.0).clamp(0.0, 1.0),
                    bipolar: false,
                    stepped_enum: false,
                    lockable: false,
                },
                KnobDisplay {
                    label: "SLICES".to_owned(),
                    value_text: format!("{}", ui.wave_slice_count),
                    norm_01: f32::from(ui.wave_slice_count) / 64.0,
                    bipolar: false,
                    stepped_enum: true,
                    lockable: false,
                },
                KnobDisplay {
                    label: "ZOOM".to_owned(),
                    value_text: format!("{}x", ui.wave_zoom),
                    norm_01: f32::from(ui.wave_zoom) / 8.0,
                    bipolar: false,
                    stepped_enum: true,
                    lockable: false,
                },
                KnobDisplay {
                    label: "STRETCH".to_owned(),
                    value_text: we.stretch_mode.label().to_owned(),
                    norm_01: match we.stretch_mode {
                        sp16_model::StretchMode::Off => 0.0,
                        sp16_model::StretchMode::Wsola => 0.33,
                        sp16_model::StretchMode::Pvoc => 0.66,
                        sp16_model::StretchMode::MasterTempo => 1.0,
                    },
                    bipolar: false,
                    stepped_enum: true,
                    lockable: false,
                },
            ]
        }
        (ScreenId::SampleBrowser, _) => [
            KnobDisplay {
                label: "STORAGE".to_owned(),
                value_text: match snap.sample_browser.root {
                    sp16_model::BrowserStorageRoot::Emmc => "EMMC",
                    sp16_model::BrowserStorageRoot::Usb => "USB",
                }
                .to_owned(),
                norm_01: if snap.sample_browser.root == sp16_model::BrowserStorageRoot::Usb {
                    1.0
                } else {
                    0.0
                },
                bipolar: false,
                stepped_enum: true,
                lockable: false,
            },
            KnobDisplay {
                label: "SORT".to_owned(),
                value_text: match snap.sample_browser.sort_order {
                    sp16_model::BrowserSortOrder::DirsFirst => "DIRS",
                    sp16_model::BrowserSortOrder::NameAsc => "A-Z",
                    sp16_model::BrowserSortOrder::NameDesc => "Z-A",
                    sp16_model::BrowserSortOrder::DurationAsc => "SHORT",
                    sp16_model::BrowserSortOrder::DurationDesc => "LONG",
                }
                .to_owned(),
                norm_01: 0.5,
                bipolar: false,
                stepped_enum: true,
                lockable: false,
            },
            KnobDisplay {
                label: "PREVIEW".to_owned(),
                value_text: if snap.sample_browser.preview_active {
                    "ON"
                } else {
                    "OFF"
                }
                .to_owned(),
                norm_01: if snap.sample_browser.preview_active {
                    1.0
                } else {
                    0.0
                },
                bipolar: false,
                stepped_enum: true,
                lockable: false,
            },
            KnobDisplay {
                label: "TARGET".to_owned(),
                value_text: format!(
                    "R{:02}·T{:02}",
                    snap.sample_browser.target.rack.get() + 1,
                    snap.sample_browser.target.track.get() + 1
                ),
                norm_01: f32::from(snap.sample_browser.target.track.get()) / 15.0,
                bipolar: false,
                stepped_enum: true,
                lockable: false,
            },
            KnobDisplay {
                label: "PREV VOL".to_owned(),
                value_text: format!(
                    "{}%",
                    (snap.sample_browser.preview_volume * 100.0).round() as u16
                ),
                norm_01: snap.sample_browser.preview_volume,
                bipolar: false,
                stepped_enum: false,
                lockable: false,
            },
            KnobDisplay {
                label: "FILES".to_owned(),
                value_text: format!("{}", snap.sample_browser.entries.len()),
                norm_01: (snap.sample_browser.entries.len() as f32 / 32.0).clamp(0.0, 1.0),
                bipolar: false,
                stepped_enum: false,
                lockable: false,
            },
        ],
        (ScreenId::Home, _) if ui.home_mode == HomeViewMode::PerfStrip => {
            let ts = &snap.touch_strip;
            [
                KnobDisplay {
                    label: "MODE".to_owned(),
                    value_text: ts.mode.label().to_owned(),
                    norm_01: f32::from(ts.mode.as_u8()) / 4.0,
                    bipolar: false,
                    stepped_enum: true,
                    lockable: false,
                },
                KnobDisplay {
                    label: "POS".to_owned(),
                    value_text: format!("{}%", (ts.position * 100.0).round() as u16),
                    norm_01: ts.position,
                    bipolar: ts.mode == sp16_model::TouchStripMode::Pitch,
                    stepped_enum: false,
                    lockable: false,
                },
                KnobDisplay {
                    label: "HOLD".to_owned(),
                    value_text: if ts.hold { "LOCKED" } else { "LIVE" }.to_owned(),
                    norm_01: if ts.hold { 1.0 } else { 0.0 },
                    bipolar: false,
                    stepped_enum: true,
                    lockable: false,
                },
                KnobDisplay {
                    label: "SCALE".to_owned(),
                    value_text: snap.scale_chord.scale.label().to_owned(),
                    norm_01: if snap.scale_chord.enabled { 1.0 } else { 0.0 },
                    bipolar: false,
                    stepped_enum: true,
                    lockable: false,
                },
                KnobDisplay {
                    label: "CHORD".to_owned(),
                    value_text: snap.scale_chord.chord_mode.label().to_owned(),
                    norm_01: if snap.scale_chord.chord_mode != sp16_model::ChordMode::Off {
                        1.0
                    } else {
                        0.0
                    },
                    bipolar: false,
                    stepped_enum: true,
                    lockable: false,
                },
                KnobDisplay {
                    label: "TARGETS".to_owned(),
                    value_text: format!(
                        "{}/8",
                        ts.user_targets.iter().filter(|t| t.enabled).count()
                    ),
                    norm_01: ts.user_targets.iter().filter(|t| t.enabled).count() as f32 / 8.0,
                    bipolar: false,
                    stepped_enum: false,
                    lockable: false,
                },
            ]
        }
        (ScreenId::Home, _) => {
            let trk = &snap.racks[snap.focus.focused_rack.index()].tracks
                [snap.focus.selected_track.index()];
            let loop_on = trk.loop_end > trk.loop_start;
            [
                KnobDisplay {
                    label: "VOLUME".to_owned(),
                    value_text: format!("{}", (trk.volume * 100.0).round() as u16),
                    norm_01: (trk.volume / 1.27).clamp(0.0, 1.0),
                    bipolar: false,
                    stepped_enum: false,
                    lockable: true,
                },
                KnobDisplay {
                    label: "PAN".to_owned(),
                    value_text: format_pan(trk.pan),
                    norm_01: ((trk.pan + 1.0) * 0.5).clamp(0.0, 1.0),
                    bipolar: true,
                    stepped_enum: false,
                    lockable: true,
                },
                KnobDisplay {
                    label: "PITCH".to_owned(),
                    value_text: format!("{:+.1}", trk.seq_settings.transpose as f32),
                    norm_01: ((trk.seq_settings.transpose as f32 + 24.0) / 48.0).clamp(0.0, 1.0),
                    bipolar: true,
                    stepped_enum: false,
                    lockable: true,
                },
                KnobDisplay {
                    label: "TIME STRETCH".to_owned(),
                    value_text: if trk.stretch_mode == sp16_model::StretchMode::Off {
                        "OFF".to_owned()
                    } else {
                        trk.stretch_mode.label().to_owned()
                    },
                    norm_01: if trk.stretch_mode == sp16_model::StretchMode::Off {
                        0.0
                    } else {
                        0.5
                    },
                    bipolar: false,
                    stepped_enum: true,
                    lockable: true,
                },
                KnobDisplay {
                    label: "LOOP".to_owned(),
                    value_text: if loop_on { "ON" } else { "OFF" }.to_owned(),
                    norm_01: if loop_on { 1.0 } else { 0.0 },
                    bipolar: false,
                    stepped_enum: true,
                    lockable: true,
                },
                KnobDisplay {
                    label: "TRIGGER MODE".to_owned(),
                    value_text: "ONE SHOT".to_owned(),
                    norm_01: 0.0,
                    bipolar: false,
                    stepped_enum: true,
                    lockable: true,
                },
            ]
        }
        _ => core::array::from_fn(|i| knob_from_model(&snap.knobs[i])),
    }
}

pub(crate) fn fx_param_labels(snap: &AppSnapshot, desc: Option<FxDescriptorId>) -> [String; 6] {
    if let Some(id) = desc {
        if id.is_plugin() {
            for plugin in &snap.clap_catalog {
                if plugin.descriptor_id() == id {
                    return plugin.remote_controls.clone();
                }
            }
        }
        let arr: [&str; 6] = match id {
            FxDescriptorId::STUDIO_EQ
            | FxDescriptorId::STOCK_MID_SIDE_EQ
            | FxDescriptorId::STUDIO_MID_SIDE_EQ => [
                "LOW GAIN",
                "LOW FREQ",
                "MID FREQ",
                "MID GAIN",
                "MID Q",
                "HIGH GAIN",
            ],
            FxDescriptorId::STUDIO_COMP
            | FxDescriptorId::STOCK_MULTIBAND_COMP
            | FxDescriptorId::STUDIO_MULTIBAND_COMP => [
                "THRESHOLD",
                "RATIO",
                "ATTACK",
                "RELEASE",
                "MAKEUP",
                "MIX RATIO",
            ],
            FxDescriptorId::STOCK_LIMITER | FxDescriptorId::STUDIO_LIMITER => {
                ["DRIVE", "CEILING", "RELEASE", "LOOKAHEAD", "SAT", "MIX"]
            }
            FxDescriptorId::STUDIO_DUCKER => ["ATTACK", "HOLD", "RELEASE", "DEPTH", "CURVE", "MIX"],
            FxDescriptorId::STOCK_DELAY
            | FxDescriptorId::STUDIO_MULTI_DELAY
            | FxDescriptorId::STOCK_TAPE_ECHO
            | FxDescriptorId::STUDIO_TAPE_ECHO => {
                ["TIME", "FEEDBACK", "HI CUT", "", "", "MIX RATIO"]
            }
            FxDescriptorId::STOCK_REVERB
            | FxDescriptorId::STUDIO_REVERB
            | FxDescriptorId::STOCK_SHIMMER_REVERB
            | FxDescriptorId::STUDIO_SHIMMER_REVERB => [
                "PRE DELAY",
                "ROOM SIZE",
                "TIME",
                "DAMPING",
                "SPREAD",
                "MIX RATIO",
            ],
            FxDescriptorId::STOCK_FILTER
            | FxDescriptorId::STOCK_FORMANT_FILTER
            | FxDescriptorId::STUDIO_FORMANT_FILTER => {
                ["CUT OFF", "GAIN", "RESONANCE", "GLIDE", "", "MIX RATIO"]
            }
            FxDescriptorId::STOCK_CHORUS
            | FxDescriptorId::STOCK_FLANGER
            | FxDescriptorId::STOCK_PHASER => {
                ["RATE", "DEPTH", "FEEDBACK", "DELAY", "PHASE", "MIX"]
            }
            FxDescriptorId::STUDIO_SATURATOR | FxDescriptorId::STOCK_DRIVE => {
                ["DRIVE", "TONE", "BIAS", "HPF", "OUTPUT", "MIX"]
            }
            FxDescriptorId::STOCK_BITCRUSHER | FxDescriptorId::STOCK_LOFI_VINYL => {
                ["BITS", "RATE", "NOISE", "FILTER", "WOBBLE", "MIX"]
            }
            FxDescriptorId::STOCK_STEREO_WIDTH => {
                ["GAIN", "WIDTH", "BASS MONO", "PAN", "PHASE", "MIX"]
            }
            _ => ["PARAM 1", "PARAM 2", "PARAM 3", "PARAM 4", "PARAM 5", "MIX"],
        };
        return core::array::from_fn(|i| arr[i].to_owned());
    }
    ["PARAM 1", "PARAM 2", "PARAM 3", "PARAM 4", "PARAM 5", "MIX"].map(str::to_owned)
}

fn format_fx_param_value(desc: Option<FxDescriptorId>, idx: usize, v: f32) -> (String, bool) {
    let pct = (v.clamp(0.0, 1.0) * 100.0).round() as u16;
    let Some(id) = desc else {
        return (format!("{pct}%"), false);
    };
    match id {
        FxDescriptorId::STUDIO_EQ
        | FxDescriptorId::STOCK_MID_SIDE_EQ
        | FxDescriptorId::STUDIO_MID_SIDE_EQ => match idx {
            0 | 3 | 5 => {
                let db = (v - 0.5) * 24.0;
                (format!("{db:+.1} dB"), true)
            }
            1 => (format_freq_hz(40.0 + v * 360.0), false),
            2 => (format_freq_hz(200.0 * (25.0_f32).powf(v)), false),
            4 => (format!("{:.2}", 0.3 + v * 5.7), false),
            _ => (format!("{pct}%"), false),
        },
        FxDescriptorId::STUDIO_COMP
        | FxDescriptorId::STUDIO_LIMITER
        | FxDescriptorId::STOCK_LIMITER => match idx {
            0 => (format!("{:.1} dB", -48.0 + v * 48.0), false),
            1 => (format!("{:.1}:1", 1.0 + v * 19.0), false),
            2 => (format_ms(0.5 + v * 100.0), false),
            3 => (format_ms(10.0 + v * 500.0), false),
            4 => (format!("{:+.1} dB", (v - 0.2) * 18.0), false),
            _ => (format!("{pct}%"), false),
        },
        FxDescriptorId::STOCK_FILTER
        | FxDescriptorId::STOCK_FORMANT_FILTER
        | FxDescriptorId::STUDIO_FORMANT_FILTER => match idx {
            0 => (format_freq_hz(30.0 * (600.0_f32).powf(v)), false),
            _ => (format!("{pct}%"), false),
        },
        FxDescriptorId::STOCK_DELAY
        | FxDescriptorId::STUDIO_MULTI_DELAY
        | FxDescriptorId::STOCK_TAPE_ECHO
        | FxDescriptorId::STUDIO_TAPE_ECHO => match idx {
            0 => (format_ms(20.0 + v * 1_980.0), false),
            _ => (format!("{pct}%"), false),
        },
        FxDescriptorId::STOCK_REVERB
        | FxDescriptorId::STUDIO_REVERB
        | FxDescriptorId::STOCK_SHIMMER_REVERB
        | FxDescriptorId::STUDIO_SHIMMER_REVERB => match idx {
            0 => (format!("{:.2} s", 0.2 + v * 7.8), false),
            1 => (format_ms(v * 120.0), false),
            _ => (format!("{pct}%"), false),
        },
        _ => (format!("{pct}%"), false),
    }
}

/// Renders the iconic `sixteen-ui` `64 px` `K1..K6` parameter strip:
/// - Top `14 px` context rail (`#0B0D10`, `1 px` hairlines, left context badge)
/// - Bottom `50 px` strip (`#13161B`) with 6 centered columns:
///   coral `#FE6270` dot + uppercase `Caption` label (NO `"K1 "` prefix),
///   big centered `Inter-Medium 18 px` `Value`, and sleek `2 px` `FooterSlider`!
fn render_encoder_footer(b: &mut PlanBuilder, snap: &AppSnapshot, ui: &UiState) {
    // Owner bar y=420..432 (#090B0E bg, top border #424C5E)
    b.fill(RectI16::new(0, FOOTER_Y, SCREEN_W, 12), BG_CANVAS);
    b.fill(RectI16::new(0, FOOTER_Y, SCREEN_W, 1), BORDER_STRONG);

    // left owner box (0,420,155,12) #1A1E25 + 3px #2E8BFF left accent bar
    b.fill(RectI16::new(0, FOOTER_Y, 155, 12), SURFACE_2);
    b.fill(RectI16::new(0, FOOTER_Y, 3, 12), ACCENT_BLUE);
    b.styled_text(
        RectI16::new(7, FOOTER_Y + 1, 145, 10),
        ui.footer_breadcrumb(),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );

    // right hint
    if snap.shift_held {
        b.styled_text(
            RectI16::new(155, FOOTER_Y + 1, 637, 10),
            "TAP COLUMN TO RESET",
            UiTextStyle::Caption,
            UiTextAlign::Right,
            ACCENT_AMBER,
        );
    }

    // hline y=432 #2A313D
    b.fill(RectI16::new(0, FOOTER_Y + 12, SCREEN_W, 1), BORDER_HAIRLINE);

    // 6 columns (10+130*i, 432, 130, 48) #13161B
    let strip_y: i16 = FOOTER_Y + 12;
    let strip_h: u16 = 48;
    b.fill(RectI16::new(0, strip_y, SCREEN_W, strip_h), BG_HEADER);

    let knobs = dynamic_footer_knobs(snap, ui);
    let col_w: u16 = 130;
    let start_x: i16 = 10;

    for (idx, kd) in knobs.iter().enumerate() {
        if kd.label.is_empty() || kd.label == "---" {
            continue;
        }
        let x = start_x + (idx as i16) * 130;

        let title = if snap.shift_held {
            format!("RST {}", kd.label)
        } else {
            kd.label.clone()
        };

        let approx_w = ((title.len() as i16) * 6).min(col_w as i16 - 24);
        let dot_x = x + (col_w as i16 - approx_w) / 2 - 8;
        if kd.lockable || snap.shift_held {
            b.fill(
                RectI16::new(dot_x.max(x + 4), 439, 3, 3),
                if snap.shift_held {
                    ACCENT_AMBER
                } else {
                    ACCENT_MOD
                },
            );
        }
        b.styled_text(
            RectI16::new(x + 8, 435, col_w - 16, 12),
            title,
            UiTextStyle::Caption,
            UiTextAlign::Center,
            if snap.shift_held {
                ACCENT_AMBER
            } else {
                TEXT_SECONDARY
            },
        );

        b.styled_text(
            RectI16::new(x + 4, 446, col_w - 8, 22),
            kd.value_text.clone(),
            UiTextStyle::Display,
            UiTextAlign::Center,
            if snap.shift_held {
                ACCENT_AMBER
            } else {
                TEXT_PRIMARY
            },
        );

        let track_x = x + 25;
        let track_y: i16 = FOOTER_Y + 50;
        let track_w: u16 = 80;
        let track_h: u16 = 2;
        let norm = if kd.norm_01.is_finite() {
            kd.norm_01.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let active_color = if snap.shift_held {
            ACCENT_AMBER
        } else {
            TEXT_SECONDARY
        };
        b.footer_slider(
            RectI16::new(track_x, track_y, track_w, track_h),
            norm,
            kd.bipolar,
            kd.stepped_enum,
            active_color,
            BORDER_STRONG,
        );

        b.add_target(
            RectI16::new(x, strip_y, col_w, strip_h),
            UiMsg::TapKnobCol(idx as u8),
        );
    }
}
fn build_lamp_frame(snap: &AppSnapshot) -> LampFrame {
    let mut frame = LampFrame::new();
    frame.dimmer = snap.config.led_dimmer.clamp(1, 4);

    if let Some(exit) = snap.pending_exit {
        frame.hard_mute = true;
        frame.standby_req = exit == ExitRequest::SafePowerOff;
        return frame;
    }

    let focused_rack = snap.focus.focused_rack.index();
    let selected_track = snap.focus.selected_track.index();
    let rack_model = &snap.racks[focused_rack];
    let armed = snap.arm_mute_latch.armed;

    for i in 0..TRACK_COUNT {
        let rgb = if snap.rack_layer_view
            || (snap.active_screen == ScreenId::Mixer && snap.mixer_level == MixerLevel::Racks1To16)
        {
            let r = &snap.racks[i];
            let r_id = RackId::clamped(i as u8);
            if armed && snap.arm_mute_latch.is_rack_staged(r_id) {
                swatch_to_led(ACCENT_AMBER, 0)
            } else if r.mute {
                swatch_to_led(ACCENT_RED, 2)
            } else if i == focused_rack {
                swatch_to_led(rack_color(i), 0)
            } else {
                swatch_to_led(rack_color(i), 2)
            }
        } else {
            let t = &rack_model.tracks[i];
            let t_id = TrackId::clamped(i as u8);
            if armed
                && snap
                    .arm_mute_latch
                    .is_track_staged(snap.focus.focused_rack, t_id)
            {
                swatch_to_led(ACCENT_AMBER, 0)
            } else if t.mute {
                swatch_to_led(ACCENT_RED, 2)
            } else if i == selected_track {
                swatch_to_led(rack_color(focused_rack), 0)
            } else if t.sample_id.is_some() {
                swatch_to_led(rack_color(focused_rack), 1)
            } else {
                swatch_to_led(rack_color(focused_rack), 2)
            }
        };
        frame.pads_rgb[i] = [
            rgb[0].min(SPI_LED_RGB_MAX),
            rgb[1].min(SPI_LED_RGB_MAX),
            rgb[2].min(SPI_LED_RGB_MAX),
        ];
    }

    // Real TrackPatternData step LEDs (ZERO hardcoded `step % 4 == 0`!)
    let pat_len = rack_model.tracks[selected_track].pattern_length;
    let active_pat = rack_model.active_pattern;
    let pat_data = rack_model.tracks[selected_track].pattern_or_default(active_pat);
    let page = usize::from(snap.focus.rack_layer.as_u8() & 0x03);
    for (step, slot_rgb) in frame.step_rgb.iter_mut().enumerate() {
        let abs_step = (page * 16 + step).min(63);
        let step_data = &pat_data.steps[abs_step];
        let rgb = if snap.focus.pad_mode == PadMode::StepSelect {
            if (abs_step as u8) < pat_len {
                swatch_to_led(ACCENT_AMBER, 0)
            } else {
                [0, 0, 0]
            }
        } else if snap.focus.pad_mode == PadMode::Pattern {
            if (step as u8) == active_pat {
                swatch_to_led(ACCENT_BLUE, 0)
            } else if rack_model.queued_pattern == Some(step as u8) {
                swatch_to_led(ACCENT_GREEN, 0)
            } else {
                swatch_to_led(TEXT_SECONDARY, 2)
            }
        } else if step_data.active {
            if step_data.kind == sp16_model::StepKind::Accent {
                swatch_to_led(ACCENT_AMBER, 0)
            } else {
                swatch_to_led(rack_color(focused_rack), 0)
            }
        } else {
            [0, 0, 0]
        };
        *slot_rgb = [
            rgb[0].min(SPI_LED_RGB_MAX),
            rgb[1].min(SPI_LED_RGB_MAX),
            rgb[2].min(SPI_LED_RGB_MAX),
        ];
    }

    frame
}

#[cfg(test)]
mod c20_view_regressions {
    use super::{active_modal_dismiss, view_ui};
    use crate::msg::UiState;
    use crate::{TelemetrySnapshot, UiMsg};
    use sp16_model::AppModel;

    #[test]
    fn c05_active_modal_dismiss_detects_each_extra_popup() {
        let model = AppModel::new();
        let snap = model.snapshot();
        let openers: [fn(&mut UiState); 6] = [
            UiState::open_pitch_range_popup,
            UiState::open_input_sources_popup,
            UiState::open_midi_channels_popup,
            UiState::open_adsr_setting_popup,
            UiState::open_lfo_setting_popup,
            UiState::open_lfo_shape_popup,
        ];
        for (idx, opener) in openers.iter().enumerate() {
            let mut ui = UiState::new();
            opener(&mut ui);
            assert_eq!(
                active_modal_dismiss(&snap, &ui),
                Some(UiMsg::CloseExtraPopups),
                "extra popup index {idx}"
            );
            let tel = TelemetrySnapshot::from_snapshot(&snap);
            let plan = view_ui(&snap, &tel, &ui);
            assert!(plan
                .hit_targets
                .iter()
                .any(|target| target.action == UiMsg::CloseExtraPopups));
        }
        let clean_ui = UiState::new();
        assert_eq!(active_modal_dismiss(&snap, &clean_ui), None);
    }

    #[test]
    fn c20_w1_01_incremental_dirty_rects_include_header_body_and_footer_bands() {
        let model = AppModel::new();
        let snap = model.snapshot();
        let ui = UiState::new();
        let tel = TelemetrySnapshot::from_snapshot(&snap);
        let plan = view_ui(&snap, &tel, &ui);
        assert!(!plan.full_redraw);
        assert_eq!(plan.dirty_rects.len(), 3);
        let header = crate::RectI16::new(0, 0, crate::SCREEN_W, crate::HEADER_H);
        let body = crate::RectI16::new(0, super::BODY_Y, crate::SCREEN_W, crate::BODY_H);
        let footer = crate::RectI16::new(0, super::FOOTER_Y, crate::SCREEN_W, crate::FOOTER_H);
        assert!(plan.dirty_rects.contains(&header));
        assert!(plan.dirty_rects.contains(&body));
        assert!(plan.dirty_rects.contains(&footer));
        assert_eq!(plan.dirty_rects[0], header);
        assert_eq!(plan.dirty_rects[2], footer);
        assert_eq!(footer.y, 420);
        assert_eq!(footer.h, 60);
        assert_eq!(footer.y as i32 + footer.h as i32, 480);
        assert_ne!(plan.dirty_rects[0], body);
    }

    #[test]
    fn c32_modal_snapshots_force_full_redraw_across_all_bands() {
        for cmd in [
            sp16_model::Command::OpenPowerSheet,
            sp16_model::Command::OpenContextSheet,
            sp16_model::Command::GlobalPanic,
        ] {
            let mut model = AppModel::new();
            model.dispatch(cmd);
            let snap = model.snapshot();
            assert!(snap.active_modal().is_some());
            let ui = UiState::new();
            let tel = TelemetrySnapshot::from_snapshot(&snap);
            let plan = view_ui(&snap, &tel, &ui);
            assert!(plan.full_redraw);
            assert_eq!(plan.dirty_rects, vec![crate::RectI16::FULL_SCREEN]);
        }
    }
}
