//! Pure Elm/TEA `800 x 480` native chrome view projection (`PRD §6 & §7`).
//!
//! Enforces:
//! - Exact `52 + 364 + 64 = 480 px` 3-region persistent chrome on all screens
//!   except fullscreen `ScreenId::TouchCal` (`INV-V3-05`).
//! - Every interactive `TouchTarget` satisfies `w >= 44 && h >= 40` (`INV-V3-06`)
//!   and stays strictly inside `[0..800) x [0..480)`.
//! - Every `TextLabel` uses `FontSize::Badge (13)`, `Body (15)`, or `Value (18)`.
//! - `LampFrame` LED channels strictly clamped `<= 74` and dimmer `1..=4`.

use sp16_core::{
    LampFrame, PadMode, RackId, ScreenId, StepIdx, SurfaceAction, TrackId, RACK_COUNT,
    SPI_LED_RGB_MAX, TRACK_COUNT,
};
use sp16_model::{
    AlsaBufferFrames, AppSnapshot, ClapPluginDescriptor, ClapPluginKind, ClapSlotRecord,
    ContextAction, ExitRequest, FxCategoryChip, FxDescriptorId, FxPickerTab, FxSlotState,
    FxSlotTarget, HeaderTelemetryMode, KnobParam, MixerLevel, ModalSnapshot, OutputRoute,
    PatternLaunchScope, Prophet6Owner, StorageLeasePhase, UtilityTab, BACKLIGHT_PWM_STEPS,
    BUILTIN_FX_CATALOG, DEFAULT_PROPHET6_LAG_SAMPLES, KNOB_COUNT, MAX_BACKLIGHT_LEVEL,
    MAX_LED_DIMMER, MIN_BACKLIGHT_LEVEL, MIN_LED_DIMMER, TRACK_FX_SLOT_COUNT,
};

use crate::msg::TrackChainNode;
use crate::theme::{
    self, rack_color, swatch_to_led, ACCENT_AMBER, ACCENT_BLUE, ACCENT_CYAN, ACCENT_GREEN,
    ACCENT_RED, BG_BODY, BG_CANVAS, BG_CARD, BG_CARD_ACTIVE, BG_FOOTER, BG_HEADER, BG_METER_TRACK,
    BG_MODAL, BG_MODAL_SCRIM, BG_PANEL, BORDER_STRONG, BORDER_SUBTLE, TEXT_MUTED, TEXT_PRIMARY,
    TEXT_SECONDARY,
};
use crate::{
    ColorRgba8, DrawCmd, FontSize, RectI16, RenderPlan, TouchTarget, UiMsg, BODY_H, FOOTER_H,
    HEADER_H, SCREEN_W,
};

const HEADER_Y: i16 = 0;
const BODY_Y: i16 = HEADER_H as i16;
const FOOTER_Y: i16 = (HEADER_H + BODY_H) as i16;

/// Optional live RT audio telemetry snapshot injected into [`view_with_telemetry`].
///
/// Pure data container (zero hardware I/O). Calling [`view`] automatically derives
/// deterministic active/muted VU levels and `muted_zero_cost_mask` from [`AppSnapshot`].
#[derive(Copy, Clone, PartialEq, Debug, Default)]
pub struct TelemetrySnapshot {
    /// Per-rack peak meter level (`0..=100` percent).
    pub rack_vu: [u8; RACK_COUNT],
    /// Per-track peak meter level (`0..=100` percent) for the active rack.
    pub track_vu: [u8; TRACK_COUNT],
    /// Global Send A return peak (`0..=100`).
    pub send_a_vu: u8,
    /// Global Send B return peak (`0..=100`).
    pub send_b_vu: u8,
    /// Master bus peak (`0..=100`).
    pub master_vu: u8,
    /// Bitmask of racks in `MutedZeroCost` (`bit r == 1` -> `0%` DSP CPU, `INV-V3-02`).
    pub muted_zero_cost_mask: u16,
    /// Rolling DSP load percentage (`0..=100`).
    pub dsp_load_pct: u8,
    /// Live 32-bin FFT magnitude spectrum (`0.0..=1.0`) rendered in Track View for `StudioEq`.
    pub eq_spectrum: [f32; 32],
}

impl TelemetrySnapshot {
    /// Deterministically derives live VU meter levels and muted zero-cost flags
    /// strictly from `AppSnapshot` state.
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
            } else {
                active_racks = active_racks.saturating_add(1);
                if snap.playing && audible_tracks > 0 && rack.volume > 0.0 {
                    let vol_pct = ((rack.volume.clamp(0.0, 2.0) * 50.0) as u8).min(100);
                    let vu = if has_content {
                        vol_pct.clamp(24, 96)
                    } else {
                        (vol_pct / 2).clamp(12, 60)
                    };
                    out.rack_vu[r_idx] = vu;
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
            } else {
                let scaled = (trk.volume.clamp(0.0, 2.0) * rack.volume.clamp(0.0, 2.0) * 45.0)
                    .clamp(0.0, 100.0) as u8;
                out.track_vu[t_idx] = if trk.sample_id.is_some() {
                    scaled.clamp(28, 96)
                } else {
                    (scaled / 2).clamp(10, 64)
                };
            }
        }

        if snap.playing {
            let mst_scale = snap.global_buses.master_volume.clamp(0.0, 2.0);
            out.master_vu = ((max_rack_vu as f32) * mst_scale).clamp(0.0, 100.0) as u8;
            out.send_a_vu = ((max_send_a as f32) * snap.global_buses.send_a_return.clamp(0.0, 2.0))
                .clamp(0.0, 100.0) as u8;
            out.send_b_vu = ((max_send_b as f32) * snap.global_buses.send_b_return.clamp(0.0, 2.0))
                .clamp(0.0, 100.0) as u8;
            out.dsp_load_pct = (active_racks.saturating_mul(4)).min(95);
        }

        out
    }

    #[inline]
    pub const fn is_rack_zero_cost(&self, rack_idx: usize) -> bool {
        rack_idx < RACK_COUNT && (self.muted_zero_cost_mask & (1u16 << rack_idx)) != 0
    }
}

struct PlanBuilder {
    commands: Vec<DrawCmd>,
    touch_targets: Vec<RectI16>,
    hit_targets: Vec<TouchTarget>,
}

impl PlanBuilder {
    fn new() -> Self {
        Self {
            commands: Vec::with_capacity(320),
            touch_targets: Vec::with_capacity(80),
            hit_targets: Vec::with_capacity(80),
        }
    }

    fn clear(&mut self, color: ColorRgba8) {
        self.commands.push(DrawCmd::Clear { color });
    }

    fn fill(&mut self, rect: RectI16, color: ColorRgba8) {
        let clamped = rect.clamp_to_screen();
        if !clamped.is_empty() {
            self.commands.push(DrawCmd::FillRect {
                rect: clamped,
                color,
            });
        }
    }

    fn stroke(&mut self, rect: RectI16, color: ColorRgba8, thickness: u8) {
        let clamped = rect.clamp_to_screen();
        if !clamped.is_empty() {
            self.commands.push(DrawCmd::StrokeRect {
                rect: clamped,
                color,
                thickness: thickness.max(1),
            });
        }
    }

    fn label(&mut self, rect: RectI16, text: impl Into<String>, color: ColorRgba8, size: FontSize) {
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

    fn crosshair(&mut self, cx: i16, cy: i16, radius: u16, color: ColorRgba8) {
        self.commands.push(DrawCmd::Crosshair {
            cx,
            cy,
            radius,
            color,
        });
    }

    fn add_target(&mut self, rect: RectI16, action: UiMsg) {
        let clamped = rect.clamp_to_screen();
        if clamped.meets_touch_target() {
            self.touch_targets.push(clamped);
            self.hit_targets.push(TouchTarget {
                rect: clamped,
                action,
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn button(
        &mut self,
        rect: RectI16,
        text: impl Into<String>,
        fill: ColorRgba8,
        border: ColorRgba8,
        border_w: u8,
        text_color: ColorRgba8,
        size: FontSize,
        action: UiMsg,
    ) {
        self.fill(rect, fill);
        self.stroke(rect, border, border_w);
        let text_rect = RectI16::new(
            rect.x + 4,
            rect.y + 2,
            rect.w.saturating_sub(8),
            rect.h.saturating_sub(4),
        );
        self.label(text_rect, text, text_color, size);
        self.add_target(rect, action);
    }
}

fn fx_descriptor_name(id: FxDescriptorId) -> &'static str {
    for entry in BUILTIN_FX_CATALOG {
        if entry.id == id {
            return entry.name;
        }
    }
    if id.is_plugin() {
        "CLAP FX"
    } else {
        "FX"
    }
}

fn find_clap_descriptor(snap: &AppSnapshot, id: FxDescriptorId) -> Option<&ClapPluginDescriptor> {
    if !id.is_plugin() {
        return None;
    }
    snap.clap_catalog
        .iter()
        .find(|desc| desc.descriptor_id() == id)
}

fn find_clap_descriptor_for_slot<'a>(
    snap: &'a AppSnapshot,
    target: FxSlotTarget,
    slot: &FxSlotState,
) -> Option<&'a ClapPluginDescriptor> {
    if let Some(id) = slot.descriptor {
        if let Some(desc) = find_clap_descriptor(snap, id) {
            return Some(desc);
        }
    }
    let rec = snap.clap_slots.get(&target)?;
    snap.clap_catalog.iter().find(|d| d.id == rec.plugin_id)
}

fn find_clap_slot_for_plugin<'a>(
    snap: &'a AppSnapshot,
    target: FxSlotTarget,
    plugin_id: &str,
) -> Option<&'a ClapSlotRecord> {
    if let Some(rec) = snap.clap_slots.get(&target) {
        if rec.plugin_id == plugin_id {
            return Some(rec);
        }
    }
    snap.clap_slots
        .values()
        .find(|rec| rec.plugin_id == plugin_id)
}

fn clap_kind_badge(kind: Option<ClapPluginKind>) -> &'static str {
    match kind {
        Some(ClapPluginKind::Instrument) => "INST",
        Some(ClapPluginKind::Effect) | None => "FX",
    }
}

fn clap_status_badge(rec: &ClapSlotRecord) -> Option<&'static str> {
    if rec.quarantined {
        Some("QUARANTINED")
    } else if rec.missing {
        Some("MISSING")
    } else {
        None
    }
}

fn fx_descriptor_source_tag(id: FxDescriptorId) -> &'static str {
    for entry in BUILTIN_FX_CATALOG {
        if entry.id == id {
            return match entry.source {
                FxPickerTab::Stock => "STK",
                FxPickerTab::Studio => "STD",
                FxPickerTab::Plugin => "CLAP",
                FxPickerTab::All => "FX",
            };
        }
    }
    if id.is_plugin() {
        "CLAP"
    } else {
        "FX"
    }
}

fn fx_slot_display_label(snap: &AppSnapshot, target: FxSlotTarget, slot: &FxSlotState) -> String {
    match slot.descriptor {
        None => "EMPTY".to_owned(),
        Some(id) => {
            let base = if let Some(desc) = find_clap_descriptor(snap, id) {
                desc.name.clone()
            } else if id.is_plugin() {
                if let Some(rec) = snap.clap_slots.get(&target) {
                    rec.plugin_id.clone()
                } else {
                    fx_descriptor_name(id).to_owned()
                }
            } else {
                fx_descriptor_name(id).to_owned()
            };
            if let Some(rec) = snap.clap_slots.get(&target) {
                if rec.quarantined {
                    return format!("QUARANTINED {base}");
                }
                if rec.missing {
                    return format!("MISSING {base}");
                }
            }
            if slot.bypassed {
                format!("BYP {base}")
            } else {
                base
            }
        }
    }
}

fn lookup_fx_slot(snap: &AppSnapshot, target: FxSlotTarget) -> FxSlotState {
    match target {
        FxSlotTarget::Track { rack, track, slot } => snap.racks[rack.index()].tracks[track.index()]
            .fx_slots
            .get(slot as usize)
            .copied()
            .unwrap_or_default(),
        FxSlotTarget::Rack { rack, slot } => snap.racks[rack.index()]
            .fx_slots
            .get(slot as usize)
            .copied()
            .unwrap_or_default(),
        FxSlotTarget::SendA { slot } => snap
            .global_buses
            .send_a_fx
            .get(slot as usize)
            .copied()
            .unwrap_or_default(),
        FxSlotTarget::SendB { slot } => snap
            .global_buses
            .send_b_fx
            .get(slot as usize)
            .copied()
            .unwrap_or_default(),
        FxSlotTarget::Master { slot } => snap
            .global_buses
            .master_fx
            .get(slot as usize)
            .copied()
            .unwrap_or_default(),
    }
}

fn short_sample_label(sample_id: Option<&str>, fallback: &str, max_chars: usize) -> String {
    let raw = match sample_id {
        Some(path) if !path.is_empty() => path.rsplit('/').next().unwrap_or(path),
        _ => fallback,
    };
    let clean = raw
        .strip_suffix(".wav")
        .or_else(|| raw.strip_suffix(".WAV"))
        .unwrap_or(raw);
    let mut out = String::with_capacity(clean.len().min(max_chars));
    for ch in clean.chars().take(max_chars) {
        out.push(ch.to_ascii_uppercase());
    }
    out
}

fn output_route_badge(route: OutputRoute) -> &'static str {
    match route {
        OutputRoute::Main => "MAIN",
        OutputRoute::Out12 => "1-2",
        OutputRoute::Out34 => "3-4",
        OutputRoute::Out56 => "5-6",
        OutputRoute::Out78 => "7-8",
        OutputRoute::Cue => "CUE",
    }
}

fn format_pan_badge(pan: f32) -> String {
    let pct = (pan.clamp(-1.0, 1.0) * 64.0).round() as i32;
    if pct == 0 {
        "C".to_owned()
    } else if pct < 0 {
        format!("L{}", -pct)
    } else {
        format!("R{pct}")
    }
}

fn pattern_scope_label(scope: PatternLaunchScope) -> &'static str {
    match scope {
        PatternLaunchScope::All => "ALL",
        PatternLaunchScope::Rack => "RACK",
        PatternLaunchScope::Track => "TRACK",
    }
}

fn storage_lease_phase_tag(phase: StorageLeasePhase) -> &'static str {
    match phase {
        StorageLeasePhase::LiveMounted => "LIVE MOUNTED",
        StorageLeasePhase::Quiescing => "QUIESCING",
        StorageLeasePhase::Synced => "SYNCED",
        StorageLeasePhase::Unmounted => "UNMOUNTED",
        StorageLeasePhase::UsbExported => "USB EXPORTED",
        StorageLeasePhase::Reclaiming => "RECLAIMING",
        StorageLeasePhase::Faulted => "FAULTED",
    }
}

fn vu_color(vu_pct: u8) -> ColorRgba8 {
    if vu_pct >= 88 {
        ACCENT_RED
    } else if vu_pct >= 70 {
        ACCENT_AMBER
    } else {
        ACCENT_GREEN
    }
}

/// Pure Elm/TEA view projection from immutable `AppSnapshot` to `800 x 480` `RenderPlan`.
pub fn view(snap: &AppSnapshot) -> RenderPlan {
    let telemetry = TelemetrySnapshot::from_snapshot(snap);
    view_with_telemetry(snap, &telemetry)
}

/// Pure Elm/TEA view projection accepting an explicit RT [`TelemetrySnapshot`].
pub fn view_with_telemetry(snap: &AppSnapshot, telemetry: &TelemetrySnapshot) -> RenderPlan {
    let mut b = PlanBuilder::new();
    b.clear(BG_CANVAS);

    if snap.active_screen == ScreenId::TouchCal {
        render_touch_cal_fullscreen(&mut b, snap);
    } else {
        // Region 1: Persistent Global Header (y = 0..51, h = 52 px)
        render_global_header(&mut b, snap, telemetry);

        // Region 2: Main Workspace Body (y = 52..415, h = 364 px)
        b.fill(RectI16::new(0, BODY_Y, SCREEN_W, BODY_H), BG_BODY);
        match snap.active_screen {
            ScreenId::Home => render_home_body(&mut b, snap, telemetry),
            ScreenId::TrackView => render_track_view_body(&mut b, snap, telemetry),
            ScreenId::Mixer => render_mixer_body(&mut b, snap, telemetry),
            ScreenId::FxBuses => render_fx_buses_body(&mut b, snap),
            ScreenId::Sequencer => render_sequencer_body(&mut b, snap),
            ScreenId::Arranger => render_arranger_body(&mut b, snap),
            ScreenId::Sampling => render_sampling_body(&mut b, snap),
            ScreenId::SampleBrowser => render_sample_browser_body(&mut b, snap),
            ScreenId::Utility => render_utility_body(&mut b, snap),
            ScreenId::TouchCal => {}
        }

        // Region 3: K1-K6 Encoder Footer (y = 416..479, h = 64 px)
        render_encoder_footer(&mut b, snap);

        // Modal / Sheet / Toast Overlays anchored strictly inside Body (y = 52..415)
        match snap.active_modal() {
            Some(ModalSnapshot::PowerSheet) => render_power_sheet_modal(&mut b),
            Some(ModalSnapshot::FxPicker) => render_fx_picker_sheet(&mut b, snap),
            Some(ModalSnapshot::ContextSheet) => render_context_sheet_modal(&mut b, snap),
            Some(ModalSnapshot::Toast(ref toast)) => render_toast_banner(&mut b, toast),
            None => {}
        }
    }

    let lamp_frame = build_lamp_frame(snap);

    RenderPlan {
        frame_revision: snap.revision,
        active_screen: snap.active_screen,
        full_redraw: true,
        dirty_rects: vec![RectI16::FULL_SCREEN],
        commands: b.commands,
        touch_targets: b.touch_targets,
        hit_targets: b.hit_targets,
        lamp_frame,
    }
}

/// Region 1 — Persistent Global Header (`y = 0..51`, `h = 52 px`, `w = 800 px`).
/// Exact PRD §6.2 slot geometry:
/// `4 + 176 + 4 + 120 + 4 + 48 + 4 + 132 + 6 + (6*48 + 5*2) + 4 = 800 px`.
fn render_global_header(b: &mut PlanBuilder, snap: &AppSnapshot, telemetry: &TelemetrySnapshot) {
    b.fill(RectI16::new(0, HEADER_Y, SCREEN_W, HEADER_H), BG_HEADER);
    b.fill(RectI16::new(0, HEADER_Y + 51, SCREEN_W, 1), BORDER_SUBTLE);

    let r_idx = snap.focus.focused_rack.index();
    let t_idx = snap.focus.selected_track.index();
    let rack = &snap.racks[r_idx];
    let track = &rack.tracks[t_idx];
    let p_num = rack.active_pattern + 1;
    let r_col = rack_color(r_idx);
    let t_col = rack_color(t_idx);

    // 1. Rack Pill (x = 4, y = 4, w = 176, h = 44)
    let rack_rect = RectI16::new(4, 4, 176, 44);
    b.fill(rack_rect, BG_CARD);
    b.stroke(
        rack_rect,
        if snap.rack_layer_view {
            ACCENT_AMBER
        } else if rack.mute {
            ACCENT_RED
        } else if rack.solo {
            ACCENT_AMBER
        } else {
            BORDER_STRONG
        },
        if snap.rack_layer_view || rack.mute || rack.solo {
            2
        } else {
            1
        },
    );
    b.fill(RectI16::new(6, 6, 6, 40), r_col);
    let rack_label = if let Some(q) = rack.queued_pattern {
        format!(
            "R{:02} {} P{:02}>P{:02}",
            r_idx + 1,
            rack.name,
            p_num,
            q + 1
        )
    } else if rack.mute {
        format!("R{:02} {} P{:02} M", r_idx + 1, rack.name, p_num)
    } else {
        format!("R{:02} {} · P{:02}", r_idx + 1, rack.name, p_num)
    };
    b.label(
        RectI16::new(16, 15, 160, 22),
        rack_label,
        TEXT_PRIMARY,
        FontSize::Badge,
    );
    let rack_action = if snap.active_screen == ScreenId::Home {
        UiMsg::ToggleRackLayerView
    } else {
        UiMsg::NavScreen(ScreenId::Home)
    };
    b.add_target(rack_rect, rack_action);

    // 2. Track Pill (x = 184, y = 4, w = 120, h = 44)
    let track_rect = RectI16::new(184, 4, 120, 44);
    b.fill(track_rect, BG_CARD);
    b.stroke(
        track_rect,
        if track.mute {
            ACCENT_RED
        } else if track.solo {
            ACCENT_AMBER
        } else {
            BORDER_STRONG
        },
        if track.mute || track.solo { 2 } else { 1 },
    );
    b.fill(RectI16::new(186, 6, 6, 40), t_col);
    let trk_short = short_sample_label(track.sample_id.as_deref(), &track.name, 7);
    b.label(
        RectI16::new(196, 15, 104, 22),
        format!("T{:02} {trk_short}", t_idx + 1),
        TEXT_PRIMARY,
        FontSize::Badge,
    );
    b.add_target(track_rect, UiMsg::NavScreen(ScreenId::TrackView));

    // 3. Playing / Telemetry Badge (x = 308, y = 4, w = 48, h = 44)
    let play_rect = RectI16::new(308, 4, 48, 44);
    let active_racks = snap.racks.iter().filter(|r| !r.mute).count();
    let (play_text, play_bg, play_border, play_fg) = if snap.playing {
        let tag = match snap.config.header_telemetry {
            HeaderTelemetryMode::Dsp => format!("{}%", telemetry.dsp_load_pct),
            HeaderTelemetryMode::Cpu => format!("{}R", active_racks),
            HeaderTelemetryMode::Off => "PLAY".to_owned(),
        };
        (tag, BG_CARD_ACTIVE, ACCENT_GREEN, ACCENT_GREEN)
    } else {
        let tag = match snap.config.header_telemetry {
            HeaderTelemetryMode::Off => "STOP".to_owned(),
            HeaderTelemetryMode::Dsp => "DSP%".to_owned(),
            HeaderTelemetryMode::Cpu => "CPU%".to_owned(),
        };
        (tag, BG_CARD, BORDER_SUBTLE, TEXT_SECONDARY)
    };
    b.button(
        play_rect,
        play_text,
        play_bg,
        play_border,
        if snap.playing { 2 } else { 1 },
        play_fg,
        FontSize::Badge,
        UiMsg::TogglePlay,
    );

    // 4. BPM / Position Block (x = 360, y = 4, w = 132, h = 44)
    let bpm_rect = RectI16::new(360, 4, 132, 44);
    b.fill(bpm_rect, BG_CARD);
    b.stroke(bpm_rect, BORDER_SUBTLE, 1);
    let bpm_whole = snap.bpm_x100 / 100;
    let bpm_tenth = (snap.bpm_x100 % 100) / 10;
    b.label(
        RectI16::new(364, 5, 124, 20),
        format!("{bpm_whole}.{bpm_tenth} BPM"),
        TEXT_PRIMARY,
        FontSize::Value,
    );
    b.label(
        RectI16::new(364, 28, 124, 16),
        if snap.playing {
            "001:1:01 RUN"
        } else {
            "001:1:01"
        },
        if snap.playing {
            ACCENT_GREEN
        } else {
            TEXT_SECONDARY
        },
        FontSize::Badge,
    );
    b.add_target(bpm_rect, UiMsg::NavScreen(ScreenId::Sequencer));

    // 5. Six Primary Nav Pills (x = 498..796, 6 x 48x44, 2 px gaps)
    let nav_items: [(&str, ScreenId); 6] = [
        ("PERF", ScreenId::Home),
        ("TRK", ScreenId::TrackView),
        ("MIX", ScreenId::Mixer),
        ("FX", ScreenId::FxBuses),
        ("SONG", ScreenId::Arranger),
        ("UTL", ScreenId::Utility),
    ];

    for (idx, &(label, screen)) in nav_items.iter().enumerate() {
        let x = 498 + (idx as i16) * 50;
        let rect = RectI16::new(x, 4, 48, 44);
        let active = snap.active_screen == screen
            || (screen == ScreenId::TrackView
                && matches!(
                    snap.active_screen,
                    ScreenId::Sampling | ScreenId::SampleBrowser
                ));
        let (fill, border, bw, fg) = if active {
            (BG_CARD_ACTIVE, ACCENT_BLUE, 2, TEXT_PRIMARY)
        } else {
            (BG_CARD, BORDER_SUBTLE, 1, TEXT_SECONDARY)
        };
        b.button(
            rect,
            label,
            fill,
            border,
            bw,
            fg,
            FontSize::Badge,
            UiMsg::NavScreen(screen),
        );
    }
}

/// Region 3 — `K1–K6` Encoder Footer (`y = 416..479`, `h = 64 px`, `w = 800 px`).
fn render_encoder_footer(b: &mut PlanBuilder, snap: &AppSnapshot) {
    b.fill(RectI16::new(0, FOOTER_Y, SCREEN_W, FOOTER_H), BG_FOOTER);
    b.fill(RectI16::new(0, FOOTER_Y, SCREEN_W, 1), BORDER_SUBTLE);

    let rack_id = snap.focus.focused_rack;
    let track_id = snap.focus.selected_track;
    let r_num = rack_id.get() + 1;
    let t_num = track_id.get() + 1;
    let track = &snap.racks[rack_id.index()].tracks[track_id.index()];
    let sel_slot = (track.selected_fx_slot as usize).min(TRACK_FX_SLOT_COUNT - 1) as u8;
    let sel_target = FxSlotTarget::Track {
        rack: rack_id,
        track: track_id,
        slot: sel_slot,
    };
    let sel_fx = track.fx_slots[sel_slot as usize];
    let active_clap_desc = if snap.active_screen == ScreenId::TrackView
        && !snap.fx_picker.open
        && !snap.power_sheet_open
        && !snap.context_sheet.open
    {
        find_clap_descriptor_for_slot(snap, sel_target, &sel_fx)
    } else {
        None
    };
    let active_prophet6_footer = snap.active_screen == ScreenId::FxBuses
        && !snap.fx_picker.open
        && !snap.power_sheet_open
        && !snap.context_sheet.open;

    // Owner / Page Bar (y = 416..435, h = 20 px)
    let owner_label = if snap.fx_picker.open {
        format!("FX PICKER · {}", snap.fx_picker.target.breadcrumb())
    } else if snap.context_sheet.open {
        format!("CONTEXT SHEET · R{r_num:02}·T{t_num:02}")
    } else if let Some(desc) = active_clap_desc {
        format!("R{r_num:02}·T{t_num:02}·FX{} · {}", sel_slot + 1, desc.name)
    } else if active_prophet6_footer {
        format!(
            "PROPHET-6 AFS: {} · PIN 133: 0",
            snap.prophet6.owner.label()
        )
    } else {
        let screen_owner = match snap.active_screen {
            ScreenId::Home => "PERFORM",
            ScreenId::TrackView => "TRACK",
            ScreenId::Mixer => match snap.mixer_level {
                MixerLevel::Racks1To16 => "MIXER · RACKS",
                MixerLevel::RackTracks(_) => "MIXER · TRACKS",
            },
            ScreenId::FxBuses => "FX BUSES",
            ScreenId::Sequencer => "SEQ",
            ScreenId::Arranger => "ARRANGER",
            ScreenId::Sampling => "SAMPLING",
            ScreenId::SampleBrowser => "BROWSE",
            ScreenId::Utility => "UTILITY",
            ScreenId::TouchCal => "TOUCH CAL",
        };
        format!("R{r_num:02}·T{t_num:02} · {screen_owner}")
    };
    b.label(
        RectI16::new(4, FOOTER_Y + 3, 330, 16),
        owner_label,
        TEXT_PRIMARY,
        FontSize::Badge,
    );

    if snap.shift_held {
        b.fill(RectI16::new(340, FOOTER_Y + 2, 310, 17), ACCENT_AMBER);
        b.label(
            RectI16::new(346, FOOTER_Y + 3, 298, 15),
            "SHIFT: FINE / TAP COL=RESET",
            BG_CANVAS,
            FontSize::Badge,
        );
    } else if snap.arm_mute_latch.armed {
        b.fill(RectI16::new(340, FOOTER_Y + 2, 310, 17), ACCENT_AMBER);
        b.label(
            RectI16::new(346, FOOTER_Y + 3, 298, 15),
            "ARM MUTE LATCH ARMED",
            BG_CANVAS,
            FontSize::Badge,
        );
    } else if snap.focus.pad_mode == PadMode::StepSelect {
        b.fill(RectI16::new(340, FOOTER_Y + 2, 310, 17), ACCENT_AMBER);
        b.label(
            RectI16::new(346, FOOTER_Y + 3, 298, 15),
            "POLYMETER LENGTH EDIT",
            BG_CANVAS,
            FontSize::Badge,
        );
    } else if snap.focus.pad_mode == PadMode::Pattern {
        b.fill(RectI16::new(340, FOOTER_Y + 2, 310, 17), ACCENT_CYAN);
        b.label(
            RectI16::new(346, FOOTER_Y + 3, 298, 15),
            format!(
                "PATTERN SCOPE: {}",
                pattern_scope_label(snap.pattern_launch_scope)
            ),
            BG_CANVAS,
            FontSize::Badge,
        );
    } else {
        let mode_badge = if snap.focus.pads_silent {
            "MODE: SILENT TRACK"
        } else {
            match snap.focus.pad_mode {
                PadMode::TrackTrigger => "MODE: PLAY TRIG",
                PadMode::Mute => "MODE: MUTE",
                PadMode::Chromatic => "MODE: SCALE",
                PadMode::Slice => "MODE: SLICE",
                PadMode::StepSelect => "MODE: POLYMETER",
                PadMode::Scene => "MODE: SCENE",
                PadMode::Pattern => "MODE: PATTERN",
                PadMode::RackSelect => "MODE: RACK SEL",
            }
        };
        b.label(
            RectI16::new(360, FOOTER_Y + 3, 240, 16),
            mode_badge,
            TEXT_SECONDARY,
            FontSize::Badge,
        );
    }

    b.label(
        RectI16::new(696, FOOTER_Y + 3, 100, 16),
        "PAGE 1/1",
        TEXT_SECONDARY,
        FontSize::Badge,
    );

    // 6 Encoder Columns (y = 436..479, h = 44 px; 2 + 6*131 + 5*2 + 2 = 800 px)
    let col_y = FOOTER_Y + 20;
    let p6_labels = ["CUTOFF", "RESO", "DRIVE", "HPF"];
    let p6_vals = [
        snap.prophet6.cutoff,
        snap.prophet6.resonance,
        snap.prophet6.drive,
        snap.prophet6.hpf,
    ];
    for col in 0..KNOB_COUNT {
        let knob = snap.knobs[col];
        let x = 2 + (col as i16) * 133;
        let rect = RectI16::new(x, col_y, 131, 44);
        let border = if snap.shift_held {
            ACCENT_AMBER
        } else if active_clap_desc.is_some() || (active_prophet6_footer && col < 4) {
            ACCENT_CYAN
        } else {
            BORDER_SUBTLE
        };
        b.fill(rect, BG_CARD);
        b.stroke(rect, border, 1);

        let (label_text, val_text, fill_w) = if let Some(desc) = active_clap_desc {
            let lbl = if desc.remote_controls[col].is_empty() {
                format!("K{}", col + 1)
            } else {
                desc.remote_controls[col].clone()
            };
            let raw = snap
                .clap_slots
                .get(&sel_target)
                .map(|r| r.remote_values[col])
                .unwrap_or(sel_fx.params[col]);
            let norm = if raw.is_finite() {
                raw.clamp(0.0, 1.0)
            } else {
                0.5
            };
            let pct = (norm * 100.0).round() as u16;
            let fw = ((u32::from(pct) * 123) / 100).min(123) as u16;
            (lbl, format!("{pct}%"), fw)
        } else if active_prophet6_footer && col < 4 {
            let raw = p6_vals[col];
            let norm = if raw.is_finite() {
                raw.clamp(0.0, 1.0)
            } else {
                0.0
            };
            let pct = (norm * 100.0).round() as u16;
            let fw = ((u32::from(pct) * 123) / 100).min(123) as u16;
            (p6_labels[col].to_owned(), format!("{pct}%"), fw)
        } else {
            let span = (knob.max - knob.min).max(1) as u32;
            let pos = (knob.value - knob.min).clamp(0, knob.max - knob.min) as u32;
            let fw = ((pos * 123) / span).min(123) as u16;
            (knob.name.to_owned(), format_knob_value(&knob), fw)
        };

        b.label(
            RectI16::new(x + 4, col_y + 2, 123, 14),
            label_text,
            TEXT_SECONDARY,
            FontSize::Badge,
        );

        b.label(
            RectI16::new(x + 4, col_y + 17, 123, 20),
            val_text,
            TEXT_PRIMARY,
            FontSize::Value,
        );

        let bar_x = x + 4;
        let bar_y = col_y + 39;
        let bar_w: u16 = 123;
        b.fill(RectI16::new(bar_x, bar_y, bar_w, 3), BG_METER_TRACK);
        if fill_w > 0 {
            b.fill(
                RectI16::new(bar_x, bar_y, fill_w, 3),
                if snap.shift_held {
                    ACCENT_AMBER
                } else if active_prophet6_footer && col < 4 {
                    ACCENT_CYAN
                } else {
                    ACCENT_BLUE
                },
            );
        }

        b.add_target(rect, UiMsg::TapKnobCol(col as u8));
    }
}

fn format_knob_value(knob: &KnobParam) -> String {
    if knob.unit.is_empty() {
        format!("{}", knob.value)
    } else {
        format!("{}{}", knob.value, knob.unit)
    }
}

/// Screen 1: Home / Perform (`PRD §7.1`, `WF-04`, `WF-05`, `WF-10`).
fn render_home_body(b: &mut PlanBuilder, snap: &AppSnapshot, telemetry: &TelemetrySnapshot) {
    // 1. 16 Mini-Racks Bar (y = 52..103, h = 52 px; 16 x 48x44 tiles, x = 1..799, 2 px gaps)
    b.fill(RectI16::new(0, BODY_Y, SCREEN_W, 52), BG_PANEL);
    let focused_r = snap.focus.focused_rack.index();
    for r in 0..RACK_COUNT {
        let rack = &snap.racks[r];
        let rack_id = RackId::clamped(r as u8);
        let x = 1 + (r as i16) * 50;
        let rect = RectI16::new(x, BODY_Y + 4, 48, 44);
        let is_active = r == focused_r;
        let is_staged = snap.arm_mute_latch.is_rack_staged(rack_id);
        let is_zc = telemetry.is_rack_zero_cost(r);

        b.fill(rect, if is_active { BG_CARD_ACTIVE } else { BG_CARD });
        b.fill(
            RectI16::new(x + 1, BODY_Y + 5, 46, 3),
            if rack.mute { TEXT_MUTED } else { rack_color(r) },
        );
        let border = if is_staged {
            ACCENT_AMBER
        } else if rack.mute {
            ACCENT_RED
        } else if rack.solo {
            ACCENT_AMBER
        } else if is_active {
            ACCENT_BLUE
        } else {
            BORDER_SUBTLE
        };
        let bw = if is_active || is_staged || rack.mute || rack.solo {
            2
        } else {
            1
        };
        b.stroke(rect, border, bw);

        let badge = if is_staged {
            format!("R{:02}*", r + 1)
        } else if rack.solo {
            format!("R{:02}S", r + 1)
        } else if is_zc {
            format!("R{:02}Z", r + 1)
        } else {
            format!("R{:02}", r + 1)
        };
        b.label(
            RectI16::new(x + 3, BODY_Y + 11, 42, 16),
            badge,
            if rack.mute {
                ACCENT_RED
            } else if rack.solo || is_staged {
                ACCENT_AMBER
            } else if is_active {
                TEXT_PRIMARY
            } else {
                TEXT_SECONDARY
            },
            FontSize::Badge,
        );

        // Live mini VU meter bar from TelemetrySnapshot (0 px when muted / MutedZeroCost)
        b.fill(RectI16::new(x + 6, BODY_Y + 38, 36, 4), BG_METER_TRACK);
        let vu_pct = telemetry.rack_vu[r];
        let vu_w = ((u16::from(vu_pct) * 36) / 100).min(36);
        if vu_w > 0 {
            b.fill(RectI16::new(x + 6, BODY_Y + 38, vu_w, 4), vu_color(vu_pct));
        }

        b.add_target(rect, UiMsg::SelectMiniRack(rack_id));
    }

    // 2. Matrix Control Sub-Header (y = 104..143, h = 40 px)
    let sub_y = BODY_Y + 52;
    if snap.arm_mute_latch.armed {
        b.fill(RectI16::new(0, sub_y, SCREEN_W, 40), BG_CARD_ACTIVE);
        b.stroke(RectI16::new(2, sub_y, SCREEN_W - 4, 40), ACCENT_AMBER, 2);
        let staged_racks = snap.arm_mute_latch.staged_rack_toggle_mask.count_ones();
        let staged_tracks: u32 = snap
            .arm_mute_latch
            .staged_track_toggle_masks
            .iter()
            .map(|m| m.count_ones())
            .sum();
        b.label(
            RectI16::new(10, sub_y + 10, 540, 20),
            format!("ARM MUTE LATCH · STAGED R:{staged_racks} T:{staged_tracks} · TAP PADS"),
            ACCENT_AMBER,
            FontSize::Body,
        );
        b.button(
            RectI16::new(568, sub_y, 112, 40),
            "COMMIT",
            BG_CARD_ACTIVE,
            ACCENT_GREEN,
            2,
            ACCENT_GREEN,
            FontSize::Badge,
            UiMsg::ArmMuteCommit,
        );
        b.button(
            RectI16::new(684, sub_y, 112, 40),
            "CANCEL",
            BG_CARD,
            ACCENT_RED,
            2,
            ACCENT_RED,
            FontSize::Badge,
            UiMsg::ArmMuteCancel,
        );
    } else {
        let focused_rack_model = &snap.racks[focused_r];
        let zc_count = telemetry.muted_zero_cost_mask.count_ones();
        let active_count = (RACK_COUNT as u32).saturating_sub(zc_count);
        let ctx_text = if snap.rack_layer_view {
            format!(
                "16 RACKS · {active_count} ACT · {zc_count} ZC · R{:02}",
                focused_r + 1
            )
        } else {
            let pat = focused_rack_model.active_pattern + 1;
            let state_tag = if focused_rack_model.mute {
                "ZC 0%"
            } else if focused_rack_model.solo {
                "SOLO"
            } else {
                "ACT"
            };
            format!(
                "R{:02} {} · P{pat:02} · {state_tag}",
                focused_r + 1,
                focused_rack_model.name
            )
        };
        b.label(
            RectI16::new(4, sub_y + 10, 432, 22),
            ctx_text,
            TEXT_PRIMARY,
            FontSize::Body,
        );

        let tracks_active = !snap.rack_layer_view;
        b.button(
            RectI16::new(444, sub_y, 120, 40),
            "TRACKS 4x4",
            if tracks_active {
                BG_CARD_ACTIVE
            } else {
                BG_CARD
            },
            if tracks_active {
                ACCENT_BLUE
            } else {
                BORDER_SUBTLE
            },
            if tracks_active { 2 } else { 1 },
            if tracks_active {
                TEXT_PRIMARY
            } else {
                TEXT_SECONDARY
            },
            FontSize::Badge,
            UiMsg::SetRackLayerView(false),
        );
        b.button(
            RectI16::new(568, sub_y, 120, 40),
            "RACKS 4x4",
            if snap.rack_layer_view {
                BG_CARD_ACTIVE
            } else {
                BG_CARD
            },
            if snap.rack_layer_view {
                ACCENT_BLUE
            } else {
                BORDER_SUBTLE
            },
            if snap.rack_layer_view { 2 } else { 1 },
            if snap.rack_layer_view {
                TEXT_PRIMARY
            } else {
                TEXT_SECONDARY
            },
            FontSize::Badge,
            UiMsg::SetRackLayerView(true),
        );
        b.button(
            RectI16::new(692, sub_y, 104, 40),
            "LATCH",
            BG_CARD,
            BORDER_SUBTLE,
            1,
            TEXT_SECONDARY,
            FontSize::Badge,
            UiMsg::ToggleArmMuteLatch,
        );
    }

    // 3. Large 4x4 Matrix (y = 146..414, 16 x 195x64 tiles, hardware pad order: bottom-left 1 -> top-right 16)
    let grid_y = BODY_Y + 94; // 146
    let sel_t = snap.focus.selected_track.index();
    let focused_rack_model = &snap.racks[focused_r];
    for idx in 0..16usize {
        let col = (idx % 4) as i16;
        let hw_row = (idx / 4) as i16;
        let screen_row = 3 - hw_row;
        let x = 4 + col * 199;
        let y = grid_y + screen_row * 68;
        let rect = RectI16::new(x, y, 195, 64);
        let swatch = rack_color(idx);

        if snap.rack_layer_view {
            let rack = &snap.racks[idx];
            let rack_id = RackId::clamped(idx as u8);
            let is_selected = idx == focused_r;
            let is_staged = snap.arm_mute_latch.is_rack_staged(rack_id);
            let is_zc = telemetry.is_rack_zero_cost(idx);
            let populated = rack.tracks.iter().filter(|t| t.sample_id.is_some()).count();
            let pat_num = rack.active_pattern + 1;

            b.fill(rect, if is_selected { BG_CARD_ACTIVE } else { BG_CARD });
            b.fill(
                RectI16::new(x + 2, y + 2, 6, 60),
                if rack.mute { TEXT_MUTED } else { swatch },
            );
            let border = if is_staged {
                ACCENT_AMBER
            } else if rack.mute {
                ACCENT_RED
            } else if rack.solo {
                ACCENT_AMBER
            } else if is_selected {
                ACCENT_BLUE
            } else {
                BORDER_SUBTLE
            };
            b.stroke(
                rect,
                border,
                if is_selected || is_staged || rack.mute || rack.solo {
                    2
                } else {
                    1
                },
            );

            let badge = if is_staged {
                " [ARM]"
            } else if rack.solo {
                " [S]"
            } else if is_zc {
                " [ZC 0%]"
            } else if rack.mute {
                " [M]"
            } else {
                ""
            };
            b.label(
                RectI16::new(x + 14, y + 8, 174, 20),
                format!("R{:02} {}{badge}", idx + 1, rack.name),
                if rack.mute { ACCENT_RED } else { TEXT_PRIMARY },
                FontSize::Body,
            );
            let sub = if let Some(q) = rack.queued_pattern {
                format!("{populated}/16 · P{pat_num:02}>P{:02}", q + 1)
            } else if is_zc {
                format!("MUTED 0% CPU · P{pat_num:02}")
            } else {
                format!("{populated}/16 SMP · P{pat_num:02}")
            };
            b.label(
                RectI16::new(x + 14, y + 32, 174, 16),
                sub,
                if is_zc { ACCENT_AMBER } else { TEXT_SECONDARY },
                FontSize::Badge,
            );

            // Live VU bar from TelemetrySnapshot
            b.fill(RectI16::new(x + 14, y + 54, 172, 4), BG_METER_TRACK);
            let vu_pct = telemetry.rack_vu[idx];
            let vu_w = ((u16::from(vu_pct) * 172) / 100).min(172);
            if vu_w > 0 {
                b.fill(RectI16::new(x + 14, y + 54, vu_w, 4), vu_color(vu_pct));
            }
        } else {
            let track = &focused_rack_model.tracks[idx];
            let track_id = TrackId::clamped(idx as u8);
            let is_selected = idx == sel_t;
            let is_staged = snap
                .arm_mute_latch
                .is_track_staged(snap.focus.focused_rack, track_id);
            let fx_count = track.fx_slots.iter().filter(|s| !s.is_empty()).count();
            let pat_num = focused_rack_model.active_pattern + 1;

            b.fill(rect, if is_selected { BG_CARD_ACTIVE } else { BG_CARD });
            b.fill(
                RectI16::new(x + 2, y + 2, 6, 60),
                if track.mute { TEXT_MUTED } else { swatch },
            );
            let border = if is_staged {
                ACCENT_AMBER
            } else if track.mute {
                ACCENT_RED
            } else if track.solo {
                ACCENT_AMBER
            } else if is_selected {
                ACCENT_BLUE
            } else {
                BORDER_SUBTLE
            };
            b.stroke(
                rect,
                border,
                if is_selected || is_staged || track.mute || track.solo {
                    2
                } else {
                    1
                },
            );

            let title = short_sample_label(track.sample_id.as_deref(), &track.name, 11);
            b.label(
                RectI16::new(x + 14, y + 8, 174, 20),
                format!("T{:02} {title}", idx + 1),
                if track.mute { ACCENT_RED } else { TEXT_PRIMARY },
                FontSize::Body,
            );
            let state_str = if is_staged {
                "ARM"
            } else if track.solo {
                "SOLO"
            } else if track.mute {
                "MUTED"
            } else {
                output_route_badge(track.output_route)
            };
            b.label(
                RectI16::new(x + 14, y + 32, 174, 16),
                format!("P{pat_num:02} · FX:{fx_count} · {state_str}"),
                if is_staged || track.solo {
                    ACCENT_AMBER
                } else if track.mute {
                    ACCENT_RED
                } else {
                    TEXT_SECONDARY
                },
                FontSize::Badge,
            );

            // Live stereo mini-VU strip from TelemetrySnapshot
            b.fill(RectI16::new(x + 14, y + 54, 172, 4), BG_METER_TRACK);
            let vu_pct = telemetry.track_vu[idx];
            let vu_w = ((u16::from(vu_pct) * 172) / 100).min(172);
            if vu_w > 0 {
                b.fill(RectI16::new(x + 14, y + 54, vu_w, 4), vu_color(vu_pct));
            }
        }

        b.add_target(rect, UiMsg::TapMatrixCell(idx as u8));
    }
}

/// Computes a deterministic next trim range for 1-tap `[TRIM]` controls.
fn next_wave_trim_bounds(snap: &AppSnapshot) -> (usize, usize) {
    let we = &snap.wave_edit;
    if we.total_frames == 0 {
        return (0, 44_100);
    }
    let span = we.active_frames();
    if span <= 16 {
        return (0, we.total_frames);
    }
    let step = (span / 10).max(1);
    let next_start = (we.trim_start + step).min(we.trim_end.saturating_sub(1));
    let next_end = we
        .trim_end
        .saturating_sub(step)
        .max(next_start.saturating_add(1))
        .min(we.total_frames);
    if next_start == we.trim_start && next_end == we.trim_end {
        (0, we.total_frames)
    } else {
        (next_start, next_end)
    }
}

/// Screen 2: Track View (`PRD §7.2`, `WF-06`, `WF-07`, `WF-08`, `WF-13`, `INV-V3-08`).
fn render_track_view_body(b: &mut PlanBuilder, snap: &AppSnapshot, telemetry: &TelemetrySnapshot) {
    let rack_id = snap.focus.focused_rack;
    let track_id = snap.focus.selected_track;
    let r_idx = rack_id.index();
    let t_idx = track_id.index();
    let track = &snap.racks[r_idx].tracks[t_idx];
    let sel_slot = (track.selected_fx_slot as usize).min(TRACK_FX_SLOT_COUNT - 1) as u8;
    let focused_node = TrackChainNode::from_focus(snap.focus.rack_layer, sel_slot);

    // Top Identity & Source Action Bar (y = 52..103, h = 52 px)
    b.fill(RectI16::new(0, BODY_Y, SCREEN_W, 52), BG_PANEL);
    let id_rect = RectI16::new(4, BODY_Y + 4, 172, 44);
    b.fill(id_rect, BG_CARD);
    b.fill(RectI16::new(6, BODY_Y + 6, 6, 40), rack_color(t_idx));
    b.stroke(id_rect, BORDER_STRONG, 1);
    let title = short_sample_label(track.sample_id.as_deref(), &track.name, 9);
    b.label(
        RectI16::new(16, BODY_Y + 14, 156, 20),
        format!("T{:02} {title}", t_idx + 1),
        TEXT_PRIMARY,
        FontSize::Body,
    );

    b.button(
        RectI16::new(180, BODY_Y + 4, 112, 44),
        "SRC: SMP",
        BG_CARD,
        BORDER_SUBTLE,
        1,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::SelectTrackChainNode(TrackChainNode::Src),
    );
    b.button(
        RectI16::new(296, BODY_Y + 4, 116, 44),
        if track.mute { "MUTE: ON" } else { "MUTE: OFF" },
        if track.mute { BG_CARD_ACTIVE } else { BG_CARD },
        if track.mute {
            ACCENT_RED
        } else {
            BORDER_SUBTLE
        },
        if track.mute { 2 } else { 1 },
        if track.mute {
            ACCENT_RED
        } else {
            TEXT_SECONDARY
        },
        FontSize::Badge,
        UiMsg::ToggleTrackMute(track_id),
    );
    b.button(
        RectI16::new(416, BODY_Y + 4, 116, 44),
        if track.solo { "SOLO: ON" } else { "SOLO: OFF" },
        if track.solo { BG_CARD_ACTIVE } else { BG_CARD },
        if track.solo {
            ACCENT_AMBER
        } else {
            BORDER_SUBTLE
        },
        if track.solo { 2 } else { 1 },
        if track.solo {
            ACCENT_AMBER
        } else {
            TEXT_SECONDARY
        },
        FontSize::Badge,
        UiMsg::ToggleTrackSolo(track_id),
    );
    b.button(
        RectI16::new(592, BODY_Y + 4, 100, 44),
        "BROWSE",
        BG_CARD,
        ACCENT_BLUE,
        1,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::OpenSampleBrowser,
    );
    b.button(
        RectI16::new(696, BODY_Y + 4, 100, 44),
        "SAMPLE",
        BG_CARD,
        ACCENT_CYAN,
        1,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::NavScreen(ScreenId::Sampling),
    );

    // 6-Node Horizontal Signal Chain (y = 104..183, h = 80 px): 6 x 118x68 cards + 16 px arrow gutters
    let chain_y = BODY_Y + 58; // 110
    let src_sub = short_sample_label(track.sample_id.as_deref(), "EMPTY", 10);
    let fx0_target = FxSlotTarget::Track {
        rack: rack_id,
        track: track_id,
        slot: 0,
    };
    let fx1_target = FxSlotTarget::Track {
        rack: rack_id,
        track: track_id,
        slot: 1,
    };
    let fx2_target = FxSlotTarget::Track {
        rack: rack_id,
        track: track_id,
        slot: 2,
    };
    let fx0_sub = fx_slot_display_label(snap, fx0_target, &track.fx_slots[0]);
    let fx1_sub = fx_slot_display_label(snap, fx1_target, &track.fx_slots[1]);
    let fx2_sub = fx_slot_display_label(snap, fx2_target, &track.fx_slots[2]);

    let nodes: [(&str, String, UiMsg, TrackChainNode, Option<&FxSlotState>); 6] = [
        (
            "SRC",
            src_sub,
            UiMsg::SelectTrackChainNode(TrackChainNode::Src),
            TrackChainNode::Src,
            None,
        ),
        (
            "ADSR",
            "1-SHOT".to_owned(),
            UiMsg::SelectTrackChainNode(TrackChainNode::Adsr),
            TrackChainNode::Adsr,
            None,
        ),
        (
            "LFO",
            "FREE".to_owned(),
            UiMsg::SelectTrackChainNode(TrackChainNode::Lfo),
            TrackChainNode::Lfo,
            None,
        ),
        (
            "FX1",
            fx0_sub,
            UiMsg::OpenFxPicker(fx0_target),
            TrackChainNode::Fx1,
            Some(&track.fx_slots[0]),
        ),
        (
            "FX2",
            fx1_sub,
            UiMsg::OpenFxPicker(fx1_target),
            TrackChainNode::Fx2,
            Some(&track.fx_slots[1]),
        ),
        (
            "FX3",
            fx2_sub,
            UiMsg::OpenFxPicker(fx2_target),
            TrackChainNode::Fx3,
            Some(&track.fx_slots[2]),
        ),
    ];

    for (idx, (title, sub, action, node_kind, fx_slot_opt)) in nodes.iter().enumerate() {
        let x = 6 + (idx as i16) * 134;
        let card = RectI16::new(x, chain_y, 118, 68);
        let is_focused = focused_node == *node_kind;
        let is_selected_fx = node_kind.fx_slot() == Some(sel_slot);

        let top_bar_color = match fx_slot_opt {
            Some(slot) if slot.descriptor.is_some() && !slot.bypassed => ACCENT_GREEN,
            Some(slot) if slot.descriptor.is_some() && slot.bypassed => ACCENT_AMBER,
            Some(_) => BORDER_STRONG,
            None if is_focused => ACCENT_CYAN,
            None => BORDER_STRONG,
        };
        let border_color = if is_focused {
            ACCENT_BLUE
        } else if is_selected_fx {
            ACCENT_AMBER
        } else {
            BORDER_SUBTLE
        };

        b.fill(
            card,
            if is_focused || is_selected_fx {
                BG_CARD_ACTIVE
            } else {
                BG_CARD
            },
        );
        b.stroke(
            card,
            border_color,
            if is_focused || is_selected_fx { 2 } else { 1 },
        );
        b.fill(RectI16::new(x + 2, chain_y + 2, 114, 4), top_bar_color);
        b.label(
            RectI16::new(x + 8, chain_y + 12, 102, 20),
            *title,
            TEXT_PRIMARY,
            FontSize::Body,
        );
        b.label(
            RectI16::new(x + 8, chain_y + 38, 102, 18),
            sub.clone(),
            if fx_slot_opt.is_some_and(|s| s.bypassed) {
                ACCENT_AMBER
            } else if fx_slot_opt.is_some_and(|s| s.descriptor.is_some()) {
                ACCENT_GREEN
            } else {
                TEXT_SECONDARY
            },
            FontSize::Badge,
        );
        b.add_target(card, *action);

        if idx < 5 {
            let arrow_x = x + 118;
            b.fill(RectI16::new(arrow_x + 2, chain_y + 33, 10, 2), TEXT_MUTED);
            b.fill(RectI16::new(arrow_x + 10, chain_y + 30, 3, 8), TEXT_MUTED);
        }
    }

    // Focused Module Inspector & Dedicated FX Slot Action Bar (y = 186..412)
    let insp_rect = RectI16::new(4, BODY_Y + 134, 792, 224);
    b.fill(insp_rect, BG_PANEL);
    b.stroke(insp_rect, BORDER_SUBTLE, 1);

    // Row 1 inside Inspector: Dedicated FX Slot Controls (y = 194..236, h = 42 px)
    let sel_target = FxSlotTarget::Track {
        rack: rack_id,
        track: track_id,
        slot: sel_slot,
    };
    let sel_fx = track.fx_slots[sel_slot as usize];
    let sel_fx_label = fx_slot_display_label(snap, sel_target, &sel_fx);
    let sel_clap_desc = find_clap_descriptor_for_slot(snap, sel_target, &sel_fx);
    let sel_clap_rec = snap.clap_slots.get(&sel_target);
    let bar_y = BODY_Y + 142; // 194

    b.button(
        RectI16::new(14, bar_y, 104, 42),
        if sel_fx.bypassed { "FX: BYP" } else { "FX: ON" },
        if sel_fx.bypassed {
            BG_CARD
        } else {
            BG_CARD_ACTIVE
        },
        if sel_fx.bypassed {
            ACCENT_AMBER
        } else {
            ACCENT_GREEN
        },
        2,
        if sel_fx.bypassed {
            ACCENT_AMBER
        } else {
            ACCENT_GREEN
        },
        FontSize::Badge,
        UiMsg::BypassFxSlot(sel_target),
    );
    b.button(
        RectI16::new(124, bar_y, 132, 42),
        format!("PICK FX{}", sel_slot + 1),
        BG_CARD_ACTIVE,
        ACCENT_BLUE,
        2,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::OpenFxPicker(sel_target),
    );
    b.button(
        RectI16::new(262, bar_y, 108, 42),
        "< SWAP",
        BG_CARD,
        if sel_slot > 0 {
            ACCENT_CYAN
        } else {
            BORDER_SUBTLE
        },
        1,
        if sel_slot > 0 {
            TEXT_PRIMARY
        } else {
            TEXT_MUTED
        },
        FontSize::Badge,
        if sel_slot > 0 {
            UiMsg::SwapTrackFxSlots {
                slot_a: sel_slot - 1,
                slot_b: sel_slot,
            }
        } else {
            UiMsg::NoOp
        },
    );
    b.button(
        RectI16::new(376, bar_y, 108, 42),
        "SWAP >",
        BG_CARD,
        if (sel_slot as usize) + 1 < TRACK_FX_SLOT_COUNT {
            ACCENT_CYAN
        } else {
            BORDER_SUBTLE
        },
        1,
        if (sel_slot as usize) + 1 < TRACK_FX_SLOT_COUNT {
            TEXT_PRIMARY
        } else {
            TEXT_MUTED
        },
        FontSize::Badge,
        if (sel_slot as usize) + 1 < TRACK_FX_SLOT_COUNT {
            UiMsg::SwapTrackFxSlots {
                slot_a: sel_slot,
                slot_b: sel_slot + 1,
            }
        } else {
            UiMsg::NoOp
        },
    );
    b.button(
        RectI16::new(490, bar_y, 104, 42),
        "REMOVE",
        BG_CARD,
        ACCENT_RED,
        1,
        ACCENT_RED,
        FontSize::Badge,
        UiMsg::RemoveFxSlot(sel_target),
    );
    b.button(
        RectI16::new(600, bar_y, 186, 42),
        format!("FX{}: {sel_fx_label}", sel_slot + 1),
        BG_CARD_ACTIVE,
        ACCENT_AMBER,
        1,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::SelectTrackFxSlot((sel_slot + 1) % (TRACK_FX_SLOT_COUNT as u8)),
    );

    // Visual pane inside Inspector (y = 244..352, h = 108 px)
    let wave_rect = RectI16::new(14, BODY_Y + 192, 772, 108);
    b.fill(wave_rect, BG_METER_TRACK);
    b.stroke(wave_rect, BORDER_SUBTLE, 1);

    let show_studio_eq = sel_fx.descriptor == Some(FxDescriptorId::STUDIO_EQ);
    let show_fx_inspector = focused_node.fx_slot().is_some()
        || show_studio_eq
        || sel_clap_desc.is_some()
        || sel_clap_rec.is_some();

    if show_studio_eq {
        b.label(
            RectI16::new(24, wave_rect.y + 6, 748, 20),
            format!(
                "R{:02}·T{:02}·FX{} · STUDIO EQ · 32-BIN FFT · {}",
                r_idx + 1,
                t_idx + 1,
                sel_slot + 1,
                if sel_fx.bypassed {
                    "BYPASSED"
                } else {
                    "ACTIVE"
                }
            ),
            TEXT_PRIMARY,
            FontSize::Body,
        );
        // Real 32-bin FFT spectrum bar graph driven by TelemetrySnapshot::eq_spectrum.
        let bar_top = wave_rect.y + 32;
        let bar_max_h: u16 = 68;
        for (bin, &raw) in telemetry.eq_spectrum.iter().enumerate() {
            let bx = wave_rect.x + 16 + (bin as i16) * 23;
            b.fill(RectI16::new(bx, bar_top, 19, bar_max_h), BG_PANEL);
            let level = if raw.is_finite() {
                raw.clamp(0.0, 1.0)
            } else {
                0.0
            };
            let bar_h = ((level * (bar_max_h as f32)).round() as u16).min(bar_max_h);
            if bar_h > 0 {
                let by = bar_top + (bar_max_h - bar_h) as i16;
                let color = if sel_fx.bypassed || level >= 0.85 {
                    ACCENT_AMBER
                } else {
                    ACCENT_CYAN
                };
                b.fill(RectI16::new(bx, by, 19, bar_h), color);
            }
        }
    } else if show_fx_inspector {
        let extra_badge = if let Some(rec) = sel_clap_rec {
            if let Some(status) = clap_status_badge(rec) {
                format!(" · {status}")
            } else if let Some(desc) = sel_clap_desc {
                format!(" · CLAP {}", clap_kind_badge(Some(desc.kind)))
            } else {
                " · CLAP".to_owned()
            }
        } else if let Some(desc) = sel_clap_desc {
            format!(" · CLAP {}", clap_kind_badge(Some(desc.kind)))
        } else {
            String::new()
        };
        b.label(
            RectI16::new(24, wave_rect.y + 8, 748, 20),
            format!(
                "R{:02}·T{:02}·FX{} · {sel_fx_label}{extra_badge} · {}",
                r_idx + 1,
                t_idx + 1,
                sel_slot + 1,
                if sel_fx.bypassed {
                    "BYPASSED"
                } else {
                    "ACTIVE"
                }
            ),
            if sel_clap_rec.is_some_and(|r| r.quarantined) {
                ACCENT_RED
            } else if sel_clap_rec.is_some_and(|r| r.missing) {
                ACCENT_AMBER
            } else {
                TEXT_PRIMARY
            },
            FontSize::Body,
        );
        for (p_idx, &slot_val) in sel_fx.params.iter().enumerate() {
            let px = wave_rect.x + 14 + (p_idx as i16) * 124;
            let py = wave_rect.y + 38;
            b.fill(RectI16::new(px, py, 112, 56), BG_CARD);
            b.stroke(RectI16::new(px, py, 112, 56), BORDER_SUBTLE, 1);
            let raw_val = sel_clap_rec
                .map(|r| r.remote_values[p_idx])
                .unwrap_or(slot_val);
            let norm = if raw_val.is_finite() {
                raw_val.clamp(0.0, 1.0)
            } else {
                0.5
            };
            let pct = (norm * 100.0).round() as u16;
            let param_lbl = if let Some(desc) = sel_clap_desc {
                if desc.remote_controls[p_idx].is_empty() {
                    format!("P{} {pct}%", p_idx + 1)
                } else {
                    format!("{} {pct}%", desc.remote_controls[p_idx])
                }
            } else {
                format!("P{}  {pct}%", p_idx + 1)
            };
            b.label(
                RectI16::new(px + 8, py + 6, 96, 16),
                param_lbl,
                TEXT_SECONDARY,
                FontSize::Badge,
            );
            b.fill(RectI16::new(px + 8, py + 34, 96, 10), BG_METER_TRACK);
            let fill_w = ((pct * 96) / 100).min(96);
            if fill_w > 0 {
                b.fill(
                    RectI16::new(px + 8, py + 34, fill_w, 10),
                    if sel_fx.bypassed {
                        ACCENT_AMBER
                    } else {
                        ACCENT_BLUE
                    },
                );
            }
        }
    } else {
        b.label(
            RectI16::new(24, wave_rect.y + 6, 748, 18),
            format!(
                "R{:02}·T{:02} · GAIN {}% · ROUTE {} · LEN {} · SMP: {}",
                r_idx + 1,
                t_idx + 1,
                track.gain_milli() / 10,
                output_route_badge(track.output_route),
                track.pattern_length,
                track.sample_id.as_deref().unwrap_or("NONE")
            ),
            TEXT_SECONDARY,
            FontSize::Badge,
        );
        let mid_y = wave_rect.y + 64;
        b.fill(
            RectI16::new(wave_rect.x + 2, mid_y, wave_rect.w - 4, 1),
            BORDER_STRONG,
        );
        for bar in 0..48i16 {
            let bx = wave_rect.x + 10 + bar * 16;
            let amp = (((bar * 19 + 11) % 28) + 6) as u16;
            b.fill(
                RectI16::new(bx, mid_y - amp as i16, 10, amp * 2),
                if track.sample_id.is_some() {
                    ACCENT_CYAN
                } else {
                    BORDER_STRONG
                },
            );
        }
    }

    // Bottom Inspector Action Buttons (y = 360..404, h = 44 px)
    let act_y = BODY_Y + 308;
    let (trim_s, trim_e) = next_wave_trim_bounds(snap);
    let actions: [(&str, i16, u16, UiMsg); 5] = [
        (
            "TRIM",
            14,
            112,
            UiMsg::WaveEditTrim {
                start: trim_s,
                end: trim_e,
            },
        ),
        ("NORM", 132, 112, UiMsg::WaveEditNormalize),
        ("REV", 250, 112, UiMsg::WaveEditReverse),
        (
            "SLICE",
            368,
            120,
            UiMsg::Surface(SurfaceAction::ToggleSliceMode),
        ),
        (
            "SCALE",
            494,
            120,
            UiMsg::Surface(SurfaceAction::ToggleScaleMode),
        ),
    ];
    for (lbl, x, w, msg) in actions {
        b.button(
            RectI16::new(x, act_y, w, 44),
            lbl,
            BG_CARD,
            BORDER_STRONG,
            1,
            TEXT_PRIMARY,
            FontSize::Badge,
            msg,
        );
    }
    b.button(
        RectI16::new(650, act_y, 136, 44),
        "FX BUSES",
        BG_CARD_ACTIVE,
        ACCENT_BLUE,
        1,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::NavScreen(ScreenId::FxBuses),
    );
}

/// Unified `FxPickerSheet` Modal anchored strictly inside Body (`y = 52..415`, `INV-V3-08`, `INV-V3-09`, `WF-06`/`WF-09`/`WF-13`).
fn render_fx_picker_sheet(b: &mut PlanBuilder, snap: &AppSnapshot) {
    let body_rect = RectI16::new(0, BODY_Y, SCREEN_W, BODY_H);
    b.fill(body_rect, BG_MODAL_SCRIM);
    // Absorb clicks to underlying workspace while preserving 52 px header & 64 px footer.
    b.add_target(body_rect, UiMsg::NoOp);

    let sheet = RectI16::new(4, BODY_Y + 2, 792, BODY_H - 4);
    b.fill(sheet, BG_MODAL);
    b.stroke(sheet, ACCENT_BLUE, 2);

    let picker = snap.fx_picker;
    let target = picker.target;
    let current_slot = lookup_fx_slot(snap, target);

    // Row 1: Target Breadcrumb + [BYPASS] + [REMOVE] + [CLOSE] (y = 58..98, h = 40 px)
    let r1_y = BODY_Y + 6;
    b.label(
        RectI16::new(12, r1_y + 10, 430, 22),
        format!("FX PICKER · {}", target.breadcrumb()),
        TEXT_PRIMARY,
        FontSize::Body,
    );
    b.button(
        RectI16::new(450, r1_y, 104, 40),
        if current_slot.bypassed {
            "BYP: ON"
        } else {
            "BYPASS"
        },
        if current_slot.bypassed {
            BG_CARD_ACTIVE
        } else {
            BG_CARD
        },
        if current_slot.bypassed {
            ACCENT_AMBER
        } else {
            BORDER_STRONG
        },
        if current_slot.bypassed { 2 } else { 1 },
        if current_slot.bypassed {
            ACCENT_AMBER
        } else {
            TEXT_PRIMARY
        },
        FontSize::Badge,
        UiMsg::BypassFxSlot(target),
    );
    b.button(
        RectI16::new(560, r1_y, 104, 40),
        "REMOVE",
        BG_CARD,
        ACCENT_RED,
        1,
        ACCENT_RED,
        FontSize::Badge,
        UiMsg::RemoveFxSlot(target),
    );
    b.button(
        RectI16::new(670, r1_y, 118, 40),
        "CLOSE",
        BG_CARD,
        BORDER_STRONG,
        1,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::CloseFxPicker,
    );

    // Row 2: 4 Source Tabs ([ALL], [STOCK], [STUDIO], [PLUGIN]) + Current Badge + [ASSIGN] (y = 102..142, h = 40 px)
    let r2_y = BODY_Y + 50;
    for (i, &tab) in FxPickerTab::ALL.iter().enumerate() {
        let active = picker.tab == tab;
        let x = 10 + (i as i16) * 96;
        b.button(
            RectI16::new(x, r2_y, 92, 40),
            tab.label(),
            if active { BG_CARD_ACTIVE } else { BG_CARD },
            if active { ACCENT_BLUE } else { BORDER_SUBTLE },
            if active { 2 } else { 1 },
            if active { TEXT_PRIMARY } else { TEXT_SECONDARY },
            FontSize::Badge,
            UiMsg::SetFxPickerTab(tab),
        );
    }
    b.label(
        RectI16::new(398, r2_y + 11, 266, 20),
        format!(
            "CUR: {}",
            fx_slot_display_label(snap, target, &current_slot)
        ),
        TEXT_SECONDARY,
        FontSize::Badge,
    );
    b.button(
        RectI16::new(670, r2_y, 118, 40),
        "ASSIGN",
        BG_CARD_ACTIVE,
        ACCENT_GREEN,
        2,
        ACCENT_GREEN,
        FontSize::Badge,
        UiMsg::AssignSelectedFxFromPicker,
    );

    // Row 3: 8 Category Chips (y = 146..186, h = 40 px; 8 x 94x40, 3 px gaps)
    let r3_y = BODY_Y + 94;
    for (i, &chip) in FxCategoryChip::ALL.iter().enumerate() {
        let active = picker.category == chip;
        let x = 12 + (i as i16) * 97;
        b.button(
            RectI16::new(x, r3_y, 94, 40),
            chip.label(),
            if active { BG_CARD_ACTIVE } else { BG_CARD },
            if active { ACCENT_CYAN } else { BORDER_SUBTLE },
            if active { 2 } else { 1 },
            if active { TEXT_PRIMARY } else { TEXT_SECONDARY },
            FontSize::Badge,
            UiMsg::SetFxPickerCategory(chip),
        );
    }

    // Row 4: 2-Column Scrollable Catalog Grid (y = 192..402) + Scroll Rail (x = 740..788)
    let grid_y = BODY_Y + 140; // 192
    let entries = snap.fx_picker_catalog(picker.tab, picker.category);
    let selected_idx = if entries.is_empty() {
        0
    } else {
        picker.selected_index.min(entries.len() - 1)
    };
    let page = selected_idx / 8;
    let start = page * 8;

    if entries.is_empty() {
        let empty_box = RectI16::new(12, grid_y, 722, 108);
        b.fill(empty_box, BG_CARD);
        b.stroke(empty_box, BORDER_SUBTLE, 1);
        b.label(
            RectI16::new(28, grid_y + 42, 690, 22),
            "NO MATCHING FX — CHANGE TAB OR RESCAN PLUGINS IN UTILITY",
            TEXT_SECONDARY,
            FontSize::Body,
        );
    } else {
        let visible_end = (start + 8).min(entries.len());
        for (slot_pos, entry) in entries[start..visible_end].iter().enumerate() {
            let abs_idx = start + slot_pos;
            let col = (slot_pos % 2) as i16;
            let row = (slot_pos / 2) as i16;
            let x = if col == 0 { 12 } else { 376 };
            let y = grid_y + row * 54;
            let card = RectI16::new(x, y, 358, 48);
            let is_highlighted = abs_idx == selected_idx;
            let is_loaded = current_slot.descriptor == Some(entry.id);

            let clap_status = entry
                .plugin_id
                .as_deref()
                .and_then(|pid| find_clap_slot_for_plugin(snap, target, pid))
                .and_then(clap_status_badge);
            let is_quarantined = clap_status == Some("QUARANTINED");
            let is_missing = clap_status == Some("MISSING");

            b.fill(
                card,
                if is_highlighted {
                    BG_CARD_ACTIVE
                } else {
                    BG_CARD
                },
            );
            b.stroke(
                card,
                if is_quarantined {
                    ACCENT_RED
                } else if is_missing {
                    ACCENT_AMBER
                } else if is_loaded {
                    ACCENT_GREEN
                } else if is_highlighted {
                    ACCENT_BLUE
                } else {
                    BORDER_SUBTLE
                },
                if is_highlighted || is_loaded || is_quarantined || is_missing {
                    2
                } else {
                    1
                },
            );

            let loaded_mark = if is_loaded { " [ON]" } else { "" };
            b.label(
                RectI16::new(x + 10, y + 6, 338, 18),
                format!("{}{loaded_mark}", entry.name),
                TEXT_PRIMARY,
                FontSize::Body,
            );
            let subtitle = if entry.source == FxPickerTab::Plugin {
                let kind_tag = clap_kind_badge(entry.plugin_kind);
                if let Some(status) = clap_status {
                    format!("CLAP · {kind_tag} · {status}")
                } else if !entry.abi_verified {
                    format!("CLAP · {kind_tag} · UNVERIFIED")
                } else {
                    format!("CLAP · {kind_tag}")
                }
            } else {
                let src_tag = fx_descriptor_source_tag(entry.id);
                format!("{src_tag} · {}", entry.category.label())
            };
            b.label(
                RectI16::new(x + 10, y + 28, 338, 16),
                subtitle,
                if is_quarantined {
                    ACCENT_RED
                } else if is_missing {
                    ACCENT_AMBER
                } else if is_loaded {
                    ACCENT_GREEN
                } else {
                    TEXT_SECONDARY
                },
                FontSize::Badge,
            );

            // 1st tap highlights item; 2nd tap on already-highlighted item assigns immediately.
            let action = if is_highlighted {
                UiMsg::AssignFxFromPicker(entry.id)
            } else {
                UiMsg::SelectFxPickerIndex(abs_idx)
            };
            b.add_target(card, action);
        }
    }

    // Scroll Rail (x = 740..788)
    b.button(
        RectI16::new(740, grid_y, 48, 64),
        "UP",
        BG_CARD,
        BORDER_STRONG,
        1,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::ScrollFxPicker(-1),
    );
    b.fill(RectI16::new(760, grid_y + 70, 8, 70), BG_METER_TRACK);
    let total_pages = entries.len().div_ceil(8).max(1);
    let thumb_h = (70 / total_pages).clamp(16, 70) as u16;
    let thumb_y = grid_y + 70 + (((70 - thumb_h as usize) * page) / total_pages.max(1)) as i16;
    b.fill(RectI16::new(760, thumb_y, 8, thumb_h), ACCENT_BLUE);
    b.button(
        RectI16::new(740, grid_y + 146, 48, 64),
        "DN",
        BG_CARD,
        BORDER_STRONG,
        1,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::ScrollFxPicker(1),
    );
}

/// Screen 3: 2-Level Mixer (`PRD §7.5`, `WF-05`, `WF-10`, `WF-11`, `WF-12`, `INV-V3-14`).
fn render_mixer_body(b: &mut PlanBuilder, snap: &AppSnapshot, telemetry: &TelemetrySnapshot) {
    let focused_r = snap.focus.focused_rack.index();
    let sel_t = snap.focus.selected_track.index();
    let is_racks_level = snap.mixer_level == MixerLevel::Racks1To16;
    let tracks_rack_id = match snap.mixer_level {
        MixerLevel::RackTracks(r) => r,
        MixerLevel::Racks1To16 => snap.focus.focused_rack,
    };

    // Bank 0 (1..8) vs Bank 1 (9..16) derived deterministically from active selection.
    let active_idx = if is_racks_level { focused_r } else { sel_t };
    let bank_offset = if active_idx >= 8 { 8 } else { 0 };

    // Top Layer / Arm Mute Latch Banner (y = 52..99, h = 48 px)
    b.fill(RectI16::new(0, BODY_Y, SCREEN_W, 48), BG_PANEL);
    if snap.arm_mute_latch.armed {
        b.fill(
            RectI16::new(2, BODY_Y + 1, SCREEN_W - 4, 46),
            BG_CARD_ACTIVE,
        );
        b.stroke(
            RectI16::new(2, BODY_Y + 1, SCREEN_W - 4, 46),
            ACCENT_AMBER,
            2,
        );
        let staged_racks = snap.arm_mute_latch.staged_rack_toggle_mask.count_ones();
        let staged_tracks: u32 = snap
            .arm_mute_latch
            .staged_track_toggle_masks
            .iter()
            .map(|m| m.count_ones())
            .sum();
        b.label(
            RectI16::new(10, BODY_Y + 14, 432, 22),
            format!("ARM MUTE · STAGED R:{staged_racks} T:{staged_tracks} · TAP [M]"),
            ACCENT_AMBER,
            FontSize::Body,
        );
        let toggle_target = if is_racks_level {
            MixerLevel::RackTracks(snap.focus.focused_rack)
        } else {
            MixerLevel::Racks1To16
        };
        b.button(
            RectI16::new(448, BODY_Y + 2, 116, 44),
            if is_racks_level {
                format!("R{:02} TRK", focused_r + 1)
            } else {
                "RACKS".to_owned()
            },
            BG_CARD,
            ACCENT_BLUE,
            1,
            TEXT_PRIMARY,
            FontSize::Badge,
            UiMsg::SetMixerLevel(toggle_target),
        );
        b.button(
            RectI16::new(568, BODY_Y + 2, 112, 44),
            "COMMIT",
            BG_CARD_ACTIVE,
            ACCENT_GREEN,
            2,
            ACCENT_GREEN,
            FontSize::Badge,
            UiMsg::ArmMuteCommit,
        );
        b.button(
            RectI16::new(684, BODY_Y + 2, 112, 44),
            "CANCEL",
            BG_CARD,
            ACCENT_RED,
            2,
            ACCENT_RED,
            FontSize::Badge,
            UiMsg::ArmMuteCancel,
        );
    } else {
        b.button(
            RectI16::new(4, BODY_Y + 2, 136, 44),
            "RACKS 1-16",
            if is_racks_level {
                BG_CARD_ACTIVE
            } else {
                BG_CARD
            },
            if is_racks_level {
                ACCENT_BLUE
            } else {
                BORDER_SUBTLE
            },
            if is_racks_level { 2 } else { 1 },
            TEXT_PRIMARY,
            FontSize::Badge,
            UiMsg::SetMixerLevel(MixerLevel::Racks1To16),
        );
        b.button(
            RectI16::new(144, BODY_Y + 2, 144, 44),
            format!("R{:02} TRACKS", tracks_rack_id.get() + 1),
            if !is_racks_level {
                BG_CARD_ACTIVE
            } else {
                BG_CARD
            },
            if !is_racks_level {
                ACCENT_BLUE
            } else {
                BORDER_SUBTLE
            },
            if !is_racks_level { 2 } else { 1 },
            TEXT_PRIMARY,
            FontSize::Badge,
            UiMsg::SetMixerLevel(MixerLevel::RackTracks(tracks_rack_id)),
        );
        let bank_1_8_action = if is_racks_level {
            UiMsg::SelectMiniRack(RackId::from_const(0))
        } else {
            UiMsg::SelectTrack(TrackId::from_const(0))
        };
        let bank_9_16_action = if is_racks_level {
            UiMsg::SelectMiniRack(RackId::from_const(8))
        } else {
            UiMsg::SelectTrack(TrackId::from_const(8))
        };
        b.button(
            RectI16::new(294, BODY_Y + 2, 80, 44),
            "1-8",
            if bank_offset == 0 {
                BG_CARD_ACTIVE
            } else {
                BG_CARD
            },
            if bank_offset == 0 {
                ACCENT_BLUE
            } else {
                BORDER_SUBTLE
            },
            1,
            TEXT_PRIMARY,
            FontSize::Badge,
            bank_1_8_action,
        );
        b.button(
            RectI16::new(378, BODY_Y + 2, 80, 44),
            "9-16",
            if bank_offset == 8 {
                BG_CARD_ACTIVE
            } else {
                BG_CARD
            },
            if bank_offset == 8 {
                ACCENT_BLUE
            } else {
                BORDER_SUBTLE
            },
            1,
            TEXT_PRIMARY,
            FontSize::Badge,
            bank_9_16_action,
        );
        b.button(
            RectI16::new(464, BODY_Y + 2, 120, 44),
            "ARM MUTE",
            BG_CARD,
            ACCENT_AMBER,
            1,
            ACCENT_AMBER,
            FontSize::Badge,
            UiMsg::ToggleArmMuteLatch,
        );
        b.button(
            RectI16::new(588, BODY_Y + 2, 116, 44),
            "FX BUSES",
            BG_CARD,
            ACCENT_BLUE,
            1,
            TEXT_PRIMARY,
            FontSize::Badge,
            UiMsg::NavScreen(ScreenId::FxBuses),
        );
        b.button(
            RectI16::new(708, BODY_Y + 2, 88, 44),
            "PERF",
            BG_CARD,
            BORDER_STRONG,
            1,
            TEXT_SECONDARY,
            FontSize::Badge,
            UiMsg::NavScreen(ScreenId::Home),
        );
    }

    // 8 Precision Channel Strips (66 x 308 px) + Divider + 3 Global Bus Strips (76 x 308 px)
    let strip_y = BODY_Y + 52; // 104
    let rack_model = &snap.racks[tracks_rack_id.index()];

    for slot in 0..8usize {
        let ch_idx = bank_offset + slot;
        let x = 4 + (slot as i16) * 68;
        let strip_rect = RectI16::new(x, strip_y, 66, 308);
        let is_selected = ch_idx == active_idx;

        let (
            vol,
            muted,
            solo,
            staged,
            vu_pct,
            pill_text,
            pill_action,
            mute_action,
            solo_action,
            sel_action,
            tag,
            sub_tag,
        ) = if is_racks_level {
            let r_id = RackId::clamped(ch_idx as u8);
            let r = &snap.racks[ch_idx];
            let stg = snap.arm_mute_latch.is_rack_staged(r_id);
            let zc = telemetry.is_rack_zero_cost(ch_idx);
            (
                r.volume,
                r.mute,
                r.solo,
                stg,
                telemetry.rack_vu[ch_idx],
                format!("P{:02}", r.active_pattern + 1),
                UiMsg::SetMixerLevel(MixerLevel::RackTracks(r_id)),
                UiMsg::ToggleRackMute(r_id),
                UiMsg::ToggleRackSolo(r_id),
                UiMsg::SelectMiniRack(r_id),
                format!("R{:02}", ch_idx + 1),
                if zc {
                    "ZC".to_owned()
                } else {
                    "MAIN".to_owned()
                },
            )
        } else {
            let t_id = TrackId::clamped(ch_idx as u8);
            let t = &rack_model.tracks[ch_idx];
            let stg = snap.arm_mute_latch.is_track_staged(tracks_rack_id, t_id);
            (
                t.volume,
                t.mute,
                t.solo,
                stg,
                telemetry.track_vu[ch_idx],
                output_route_badge(t.output_route).to_owned(),
                UiMsg::CycleTrackOutputRoute(t_id),
                UiMsg::ToggleTrackMute(t_id),
                UiMsg::ToggleTrackSolo(t_id),
                UiMsg::SelectTrack(t_id),
                format!("T{:02}", ch_idx + 1),
                format_pan_badge(t.pan),
            )
        };

        // Frame-only strip outline
        b.fill(strip_rect, BG_CARD);
        b.stroke(
            strip_rect,
            if staged {
                ACCENT_AMBER
            } else if is_selected {
                ACCENT_BLUE
            } else {
                BORDER_SUBTLE
            },
            if is_selected || staged { 2 } else { 1 },
        );

        // Top Volume % readout (y = 106..122)
        let vol_pct = (vol.clamp(0.0, 2.0) * 100.0).round() as u16;
        b.label(
            RectI16::new(x + 4, strip_y + 2, 58, 18),
            format!("{vol_pct}%"),
            if is_selected {
                TEXT_PRIMARY
            } else {
                TEXT_SECONDARY
            },
            FontSize::Badge,
        );

        // Interactive Fader + Stereo VU Area (y = 124..228, 64x104 >= 44x40)
        let fader_rect = RectI16::new(x + 1, strip_y + 20, 64, 104);
        let vu_y = fader_rect.y + 4;
        let vu_h: u16 = 96;
        b.fill(RectI16::new(x + 12, vu_y, 16, vu_h), BG_METER_TRACK);
        b.fill(RectI16::new(x + 38, vu_y, 16, vu_h), BG_METER_TRACK);
        let fill_h = ((u16::from(vu_pct) * vu_h) / 100).min(vu_h);
        if fill_h > 0 {
            let fill_top = vu_y + (vu_h - fill_h) as i16;
            let color = vu_color(vu_pct);
            b.fill(RectI16::new(x + 12, fill_top, 16, fill_h), color);
            b.fill(RectI16::new(x + 38, fill_top, 16, fill_h), color);
        }
        // Fader cap strictly positioned by real volume (0.0..=2.0)
        let norm = (vol.clamp(0.0, 2.0) / 2.0).clamp(0.0, 1.0);
        let cap_y = vu_y + ((1.0 - norm) * ((vu_h - 10) as f32)).round() as i16;
        b.fill(RectI16::new(x + 6, cap_y, 54, 10), TEXT_PRIMARY);
        b.fill(RectI16::new(x + 10, cap_y + 4, 46, 2), BG_CANVAS);
        b.add_target(fader_rect, sel_action);

        // Pan / Output Route Pill (y = 232..272, 64x40 >= 44x40)
        b.button(
            RectI16::new(x + 1, strip_y + 128, 64, 40),
            pill_text,
            BG_PANEL,
            BORDER_STRONG,
            1,
            ACCENT_CYAN,
            FontSize::Badge,
            pill_action,
        );

        // [M] Mute Button (y = 276..316, 64x40 >= 44x40)
        b.button(
            RectI16::new(x + 1, strip_y + 172, 64, 40),
            if staged { "M*" } else { "M" },
            if staged || muted {
                BG_CARD_ACTIVE
            } else {
                BG_PANEL
            },
            if staged {
                ACCENT_AMBER
            } else if muted {
                ACCENT_RED
            } else {
                BORDER_SUBTLE
            },
            if staged || muted { 2 } else { 1 },
            if staged {
                ACCENT_AMBER
            } else if muted {
                ACCENT_RED
            } else {
                TEXT_SECONDARY
            },
            FontSize::Body,
            mute_action,
        );

        // [S] Solo Button (y = 320..360, 64x40 >= 44x40)
        b.button(
            RectI16::new(x + 1, strip_y + 216, 64, 40),
            "S",
            if solo { BG_CARD_ACTIVE } else { BG_PANEL },
            if solo { ACCENT_AMBER } else { BORDER_SUBTLE },
            if solo { 2 } else { 1 },
            if solo { ACCENT_AMBER } else { TEXT_SECONDARY },
            FontSize::Body,
            solo_action,
        );

        // Bottom Identity / Pan Footer (y = 364..410, 64x46 >= 44x40)
        let foot_rect = RectI16::new(x + 1, strip_y + 260, 64, 46);
        b.fill(foot_rect, BG_PANEL);
        b.fill(
            RectI16::new(x + 4, strip_y + 262, 58, 4),
            rack_color(ch_idx),
        );
        b.label(
            RectI16::new(x + 6, strip_y + 268, 54, 18),
            tag,
            TEXT_PRIMARY,
            FontSize::Body,
        );
        b.label(
            RectI16::new(x + 6, strip_y + 288, 54, 16),
            sub_tag,
            TEXT_SECONDARY,
            FontSize::Badge,
        );
        b.add_target(foot_rect, sel_action);
    }

    // Divider (x = 552)
    b.fill(RectI16::new(552, strip_y, 2, 308), BORDER_STRONG);

    // 3 Global Bus Strips: SND A, SND B, MST (76 x 308 px each)
    let buses: [(&str, ColorRgba8, f32, u8, usize); 3] = [
        (
            "SND A",
            ACCENT_CYAN,
            snap.global_buses.send_a_return,
            telemetry.send_a_vu,
            snap.global_buses
                .send_a_fx
                .iter()
                .filter(|s| !s.is_empty())
                .count(),
        ),
        (
            "SND B",
            ACCENT_AMBER,
            snap.global_buses.send_b_return,
            telemetry.send_b_vu,
            snap.global_buses
                .send_b_fx
                .iter()
                .filter(|s| !s.is_empty())
                .count(),
        ),
        (
            "MST",
            ACCENT_GREEN,
            snap.global_buses.master_volume,
            telemetry.master_vu,
            snap.global_buses
                .master_fx
                .iter()
                .filter(|s| !s.is_empty())
                .count(),
        ),
    ];
    for (j, &(name, accent, level, vu_pct, fx_cnt)) in buses.iter().enumerate() {
        let x = 560 + (j as i16) * 79;
        let rect = RectI16::new(x, strip_y, 76, 308);
        b.fill(rect, BG_PANEL);
        b.stroke(rect, BORDER_STRONG, 1);
        let pct = (level.clamp(0.0, 2.0) * 100.0).round() as u16;
        b.label(
            RectI16::new(x + 6, strip_y + 6, 64, 18),
            format!("{pct}%"),
            TEXT_SECONDARY,
            FontSize::Badge,
        );
        let vu_y = strip_y + 30;
        let vu_h: u16 = 204;
        b.fill(RectI16::new(x + 16, vu_y, 18, vu_h), BG_METER_TRACK);
        b.fill(RectI16::new(x + 42, vu_y, 18, vu_h), BG_METER_TRACK);
        let fill_h = ((u16::from(vu_pct) * vu_h) / 100).min(vu_h);
        if fill_h > 0 {
            let fill_top = vu_y + (vu_h - fill_h) as i16;
            b.fill(RectI16::new(x + 16, fill_top, 18, fill_h), accent);
            b.fill(RectI16::new(x + 42, fill_top, 18, fill_h), accent);
        }
        let norm = (level.clamp(0.0, 2.0) / 2.0).clamp(0.0, 1.0);
        let cap_y = vu_y + ((1.0 - norm) * ((vu_h - 12) as f32)).round() as i16;
        b.fill(RectI16::new(x + 10, cap_y, 56, 12), TEXT_PRIMARY);
        b.fill(RectI16::new(x + 14, cap_y + 5, 48, 2), BG_CANVAS);

        b.fill(RectI16::new(x + 6, strip_y + 246, 64, 4), accent);
        b.label(
            RectI16::new(x + 8, strip_y + 256, 60, 20),
            name,
            TEXT_PRIMARY,
            FontSize::Body,
        );
        b.label(
            RectI16::new(x + 8, strip_y + 280, 60, 16),
            format!("FX:{fx_cnt}"),
            TEXT_SECONDARY,
            FontSize::Badge,
        );
        b.add_target(rect, UiMsg::NavScreen(ScreenId::FxBuses));
    }
}

/// Screen 4: FX & Global Buses + Prophet-6 Analog Filter Panel (`PRD §7.6`, `WF-09`, `WF-16`, `ERR-11`).
fn render_fx_buses_body(b: &mut PlanBuilder, snap: &AppSnapshot) {
    let rack_id = snap.focus.focused_rack;
    let track_id = snap.focus.selected_track;
    let r_num = rack_id.get() + 1;
    let show_rack_fx = snap.rack_layer_view;
    let p6 = snap.prophet6;
    b.fill(RectI16::new(0, BODY_Y, SCREEN_W, 46), BG_PANEL);

    b.button(
        RectI16::new(4, BODY_Y + 2, 136, 42),
        format!("R{r_num:02} TRACKS"),
        BG_CARD,
        BORDER_SUBTLE,
        1,
        TEXT_SECONDARY,
        FontSize::Badge,
        UiMsg::NavScreen(ScreenId::TrackView),
    );
    b.button(
        RectI16::new(144, BODY_Y + 2, 136, 42),
        format!("R{r_num:02} RACK FX"),
        if show_rack_fx {
            BG_CARD_ACTIVE
        } else {
            BG_CARD
        },
        if show_rack_fx {
            ACCENT_BLUE
        } else {
            BORDER_SUBTLE
        },
        if show_rack_fx { 2 } else { 1 },
        if show_rack_fx {
            TEXT_PRIMARY
        } else {
            TEXT_SECONDARY
        },
        FontSize::Badge,
        UiMsg::SetRackLayerView(true),
    );
    b.button(
        RectI16::new(284, BODY_Y + 2, 168, 42),
        "SEND A/B & MST",
        if !show_rack_fx {
            BG_CARD_ACTIVE
        } else {
            BG_CARD
        },
        if !show_rack_fx {
            ACCENT_BLUE
        } else {
            BORDER_SUBTLE
        },
        if !show_rack_fx { 2 } else { 1 },
        if !show_rack_fx {
            TEXT_PRIMARY
        } else {
            TEXT_SECONDARY
        },
        FontSize::Badge,
        UiMsg::SetRackLayerView(false),
    );
    let afs_toggle_msg = if p6.owner.is_claimed() {
        UiMsg::Prophet6Release
    } else {
        UiMsg::Prophet6Claim(Prophet6Owner::Master)
    };
    b.button(
        RectI16::new(456, BODY_Y + 2, 184, 42),
        if p6.owner.is_claimed() {
            "PROPHET-6: CLAIMED"
        } else {
            "PROPHET-6 AFS"
        },
        if p6.owner.is_claimed() {
            BG_CARD_ACTIVE
        } else {
            BG_CARD
        },
        ACCENT_CYAN,
        if p6.owner.is_claimed() { 2 } else { 1 },
        TEXT_PRIMARY,
        FontSize::Badge,
        afs_toggle_msg,
    );
    b.button(
        RectI16::new(644, BODY_Y + 2, 152, 42),
        "CONTEXT",
        BG_CARD,
        BORDER_STRONG,
        1,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::OpenContextSheet,
    );

    // 3 Horizontal Bus Rows (y = 100..294): either [Rxx RACK, SEND A, MASTER] or [SEND A, SEND B, MASTER]
    let rack_fx_title = format!("R{r_num:02} RACK");
    let rows: [(&str, i16, ColorRgba8, usize, u8); 3] = if show_rack_fx {
        [
            (
                &rack_fx_title,
                BODY_Y + 48,
                rack_color(rack_id.index()),
                3,
                0,
            ),
            ("SEND A", BODY_Y + 114, ACCENT_CYAN, 3, 1),
            ("MASTER", BODY_Y + 180, ACCENT_GREEN, 4, 3),
        ]
    } else {
        [
            ("SEND A", BODY_Y + 48, ACCENT_CYAN, 3, 1),
            ("SEND B", BODY_Y + 114, ACCENT_AMBER, 3, 2),
            ("MASTER", BODY_Y + 180, ACCENT_GREEN, 4, 3),
        ]
    };

    for (bus_name, ry, accent, slots, kind) in rows {
        b.fill(RectI16::new(4, ry, 792, 62), BG_PANEL);
        b.stroke(RectI16::new(4, ry, 792, 62), BORDER_SUBTLE, 1);
        b.fill(RectI16::new(6, ry + 2, 6, 58), accent);
        b.label(
            RectI16::new(20, ry + 20, 116, 22),
            bus_name,
            TEXT_PRIMARY,
            FontSize::Body,
        );

        let slot_w: u16 = if slots == 4 { 128 } else { 156 };
        for s in 0..slots {
            let sx = 144 + (s as i16) * (slot_w as i16 + 8);
            let target = match kind {
                0 => FxSlotTarget::Rack {
                    rack: rack_id,
                    slot: s as u8,
                },
                1 => FxSlotTarget::SendA { slot: s as u8 },
                2 => FxSlotTarget::SendB { slot: s as u8 },
                _ => FxSlotTarget::Master { slot: s as u8 },
            };
            let slot_state = lookup_fx_slot(snap, target);
            let loaded = slot_state.descriptor.is_some();
            let text = if loaded {
                format!(
                    "FX{} {}",
                    s + 1,
                    fx_slot_display_label(snap, target, &slot_state)
                )
            } else {
                format!("FX{} + ADD", s + 1)
            };
            b.button(
                RectI16::new(sx, ry + 7, slot_w, 48),
                text,
                if loaded { BG_CARD_ACTIVE } else { BG_CARD },
                if slot_state.bypassed {
                    ACCENT_AMBER
                } else if loaded {
                    ACCENT_GREEN
                } else {
                    BORDER_STRONG
                },
                if loaded { 2 } else { 1 },
                TEXT_PRIMARY,
                FontSize::Badge,
                UiMsg::OpenFxPicker(target),
            );
        }

        if slots == 4 {
            let lim_on = snap.config.analog_limiter;
            b.button(
                RectI16::new(688, ry + 7, 100, 48),
                if lim_on { "LIM: ON" } else { "LIM: OFF" },
                if lim_on { BG_CARD_ACTIVE } else { BG_CARD },
                if lim_on { ACCENT_AMBER } else { BORDER_STRONG },
                if lim_on { 2 } else { 1 },
                TEXT_PRIMARY,
                FontSize::Badge,
                UiMsg::SetAnalogLimiter(!lim_on),
            );
        }
    }

    // Prophet-6 Analog Filter Panel (y = 298..412, h = 114 px, ERR-11 pin 133 = 0, maxActive = 1)
    let p6_y = BODY_Y + 246; // 298
    b.fill(RectI16::new(4, p6_y, 792, 114), BG_PANEL);
    b.stroke(
        RectI16::new(4, p6_y, 792, 114),
        if p6.is_engaged() {
            ACCENT_CYAN
        } else {
            BORDER_STRONG
        },
        if p6.is_engaged() { 2 } else { 1 },
    );
    b.fill(RectI16::new(6, p6_y + 2, 6, 110), ACCENT_CYAN);

    // Sub-row 1: Exclusive Owner Badge + ERR-11 Pin 133 Badge + [CLAIM] / [RELEASE] toggles (y = 304..346)
    let owner_badge = format!("AFS: {} · MAX 1", p6.owner.label());
    b.label(
        RectI16::new(16, p6_y + 12, 174, 20),
        owner_badge,
        if p6.owner.is_claimed() {
            ACCENT_CYAN
        } else {
            TEXT_PRIMARY
        },
        FontSize::Badge,
    );
    let pin133_badge = if p6.pin133_locked_zero {
        "PIN 133: 0 (DIGITAL SEND/RET)"
    } else {
        "PIN 133: FAULT"
    };
    b.label(
        RectI16::new(192, p6_y + 12, 248, 20),
        pin133_badge,
        if p6.pin133_locked_zero {
            ACCENT_GREEN
        } else {
            ACCENT_RED
        },
        FontSize::Badge,
    );

    let is_mst = p6.owner == Prophet6Owner::Master;
    let is_rk = p6.owner == Prophet6Owner::Rack(rack_id);
    let is_trk = p6.owner == Prophet6Owner::Track(rack_id, track_id);
    b.button(
        RectI16::new(446, p6_y + 6, 82, 42),
        "CLAIM MST",
        if is_mst { BG_CARD_ACTIVE } else { BG_CARD },
        if is_mst { ACCENT_CYAN } else { BORDER_STRONG },
        if is_mst { 2 } else { 1 },
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::Prophet6Claim(Prophet6Owner::Master),
    );
    b.button(
        RectI16::new(532, p6_y + 6, 82, 42),
        format!("CLAIM R{r_num:02}"),
        if is_rk { BG_CARD_ACTIVE } else { BG_CARD },
        if is_rk { ACCENT_CYAN } else { BORDER_STRONG },
        if is_rk { 2 } else { 1 },
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::Prophet6Claim(Prophet6Owner::Rack(rack_id)),
    );
    b.button(
        RectI16::new(618, p6_y + 6, 82, 42),
        "CLAIM TRK",
        if is_trk { BG_CARD_ACTIVE } else { BG_CARD },
        if is_trk { ACCENT_CYAN } else { BORDER_STRONG },
        if is_trk { 2 } else { 1 },
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::Prophet6Claim(Prophet6Owner::Track(rack_id, track_id)),
    );
    b.button(
        RectI16::new(704, p6_y + 6, 86, 42),
        "RELEASE",
        BG_CARD,
        if p6.owner.is_claimed() {
            ACCENT_AMBER
        } else {
            BORDER_SUBTLE
        },
        1,
        if p6.owner.is_claimed() {
            ACCENT_AMBER
        } else {
            TEXT_SECONDARY
        },
        FontSize::Badge,
        UiMsg::Prophet6Release,
    );

    // Sub-row 2: K1..K4 Live Parameter Meters (CUTOFF, RESO, DRIVE, HPF) + [BYP] (y = 354..406)
    let p6_meters: [(&str, f32); 4] = [
        ("K1 CUTOFF", p6.cutoff),
        ("K2 RESO", p6.resonance),
        ("K3 DRIVE", p6.drive),
        ("K4 HPF", p6.hpf),
    ];
    let meter_y = p6_y + 56; // 354
    for (idx, &(lbl, raw)) in p6_meters.iter().enumerate() {
        let mx = 16 + (idx as i16) * 172;
        let card = RectI16::new(mx, meter_y, 166, 50);
        b.fill(card, BG_CARD);
        b.stroke(card, BORDER_SUBTLE, 1);
        let norm = if raw.is_finite() {
            raw.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let pct = (norm * 100.0).round() as u16;
        b.label(
            RectI16::new(mx + 8, meter_y + 6, 150, 18),
            format!("{lbl}  {pct}%"),
            TEXT_PRIMARY,
            FontSize::Badge,
        );
        b.fill(RectI16::new(mx + 8, meter_y + 32, 150, 10), BG_METER_TRACK);
        let fill_w = ((u32::from(pct) * 150) / 100).min(150) as u16;
        if fill_w > 0 {
            b.fill(
                RectI16::new(mx + 8, meter_y + 32, fill_w, 10),
                if p6.bypassed {
                    ACCENT_AMBER
                } else {
                    ACCENT_CYAN
                },
            );
        }
    }
    b.button(
        RectI16::new(704, meter_y, 86, 50),
        if p6.bypassed { "BYP: ON" } else { "BYP: OFF" },
        if p6.bypassed { BG_CARD_ACTIVE } else { BG_CARD },
        if p6.bypassed {
            ACCENT_AMBER
        } else {
            ACCENT_GREEN
        },
        1,
        if p6.bypassed {
            ACCENT_AMBER
        } else {
            ACCENT_GREEN
        },
        FontSize::Badge,
        UiMsg::Prophet6ToggleBypass,
    );
}

/// Screen 5: Sequencer (`PRD §7.7`, `WF-08`, `WF-10`, `WF-11`).
fn render_sequencer_body(b: &mut PlanBuilder, snap: &AppSnapshot) {
    let rack_idx = snap.focus.focused_rack.index();
    let track_idx = snap.focus.selected_track.index();
    let rack = &snap.racks[rack_idx];
    let track = &rack.tracks[track_idx];
    let pat_num = rack.active_pattern + 1;
    let track_len = track.pattern_length;
    let page = snap.focus.rack_layer.as_u8() & 0x03;
    let page_base = (page as usize) * 16;
    let polymeter_active = snap.focus.pad_mode == PadMode::StepSelect;
    let pattern_hold_active = snap.focus.pad_mode == PadMode::Pattern;

    // Top Strip (y = 52..99, h = 48 px)
    if polymeter_active {
        // High-contrast Amber POLYMETER Banner (SHIFT + PATTERN)
        b.fill(RectI16::new(0, BODY_Y, SCREEN_W, 48), ACCENT_AMBER);
        b.label(
            RectI16::new(8, BODY_Y + 14, 360, 22),
            format!(
                "POLYMETER · R{:02}·T{:02} · LEN: {:02}/64",
                rack_idx + 1,
                track_idx + 1,
                track_len
            ),
            BG_CANVAS,
            FontSize::Body,
        );
        b.button(
            RectI16::new(374, BODY_Y + 4, 52, 40),
            "-1",
            BG_CARD,
            BG_CANVAS,
            1,
            TEXT_PRIMARY,
            FontSize::Badge,
            UiMsg::AdjustTrackPatternLength(-1),
        );
        b.button(
            RectI16::new(430, BODY_Y + 4, 52, 40),
            "+1",
            BG_CARD,
            BG_CANVAS,
            1,
            TEXT_PRIMARY,
            FontSize::Badge,
            UiMsg::AdjustTrackPatternLength(1),
        );
        b.button(
            RectI16::new(486, BODY_Y + 4, 52, 40),
            "16",
            if track_len == 16 {
                BG_CARD_ACTIVE
            } else {
                BG_CARD
            },
            BG_CANVAS,
            1,
            TEXT_PRIMARY,
            FontSize::Badge,
            UiMsg::SetTrackPatternLength(16),
        );
        b.button(
            RectI16::new(542, BODY_Y + 4, 52, 40),
            "32",
            if track_len == 32 {
                BG_CARD_ACTIVE
            } else {
                BG_CARD
            },
            BG_CANVAS,
            1,
            TEXT_PRIMARY,
            FontSize::Badge,
            UiMsg::SetTrackPatternLength(32),
        );
        b.button(
            RectI16::new(598, BODY_Y + 4, 52, 40),
            "64",
            if track_len == 64 {
                BG_CARD_ACTIVE
            } else {
                BG_CARD
            },
            BG_CANVAS,
            1,
            TEXT_PRIMARY,
            FontSize::Badge,
            UiMsg::SetTrackPatternLength(64),
        );
        b.button(
            RectI16::new(656, BODY_Y + 4, 138, 40),
            "DONE",
            BG_CARD_ACTIVE,
            BG_CANVAS,
            2,
            TEXT_PRIMARY,
            FontSize::Body,
            UiMsg::TogglePolymeterBanner,
        );
    } else if pattern_hold_active {
        // High-contrast PATTERN SCOPE Banner (HOLD PATTERN)
        b.fill(RectI16::new(0, BODY_Y, SCREEN_W, 48), BG_CARD_ACTIVE);
        b.stroke(
            RectI16::new(2, BODY_Y + 1, SCREEN_W - 4, 46),
            ACCENT_CYAN,
            2,
        );
        b.label(
            RectI16::new(10, BODY_Y + 14, 158, 22),
            "PATTERN SCOPE:",
            ACCENT_CYAN,
            FontSize::Body,
        );
        let scopes: [(PatternLaunchScope, &str, i16, u16); 3] = [
            (PatternLaunchScope::All, "ALL", 172, 88),
            (PatternLaunchScope::Rack, "RACK", 266, 88),
            (PatternLaunchScope::Track, "TRACK", 360, 96),
        ];
        for (scope, lbl, sx, sw) in scopes {
            let active = snap.pattern_launch_scope == scope;
            b.button(
                RectI16::new(sx, BODY_Y + 4, sw, 40),
                lbl,
                if active { BG_MODAL } else { BG_CARD },
                if active { ACCENT_AMBER } else { BORDER_SUBTLE },
                if active { 2 } else { 1 },
                if active { ACCENT_AMBER } else { TEXT_PRIMARY },
                FontSize::Badge,
                UiMsg::SetPatternLaunchScope(scope),
            );
        }
        let q_text = if let Some(q) = rack.queued_pattern {
            format!("QUEUED: P{:02}", q + 1)
        } else {
            format!("ACTIVE: P{pat_num:02}")
        };
        b.label(
            RectI16::new(464, BODY_Y + 14, 170, 20),
            q_text,
            TEXT_PRIMARY,
            FontSize::Badge,
        );
        b.button(
            RectI16::new(640, BODY_Y + 4, 80, 40),
            "GO",
            BG_CARD_ACTIVE,
            ACCENT_GREEN,
            2,
            ACCENT_GREEN,
            FontSize::Badge,
            UiMsg::CommitQueuedPatterns,
        );
        b.button(
            RectI16::new(724, BODY_Y + 4, 72, 40),
            "DONE",
            BG_CARD,
            BORDER_STRONG,
            1,
            TEXT_PRIMARY,
            FontSize::Badge,
            UiMsg::SetPatternHold(false),
        );
    } else {
        b.fill(RectI16::new(0, BODY_Y, SCREEN_W, 48), BG_PANEL);
        b.button(
            RectI16::new(4, BODY_Y + 2, 68, 44),
            if let Some(q) = rack.queued_pattern {
                format!("P{:02}*", q + 1)
            } else {
                format!("P{pat_num:02}")
            },
            BG_CARD_ACTIVE,
            ACCENT_BLUE,
            2,
            TEXT_PRIMARY,
            FontSize::Body,
            UiMsg::SetPatternHold(true),
        );
        for bar in 0..4u8 {
            let active = bar == page;
            let bar_start = bar * 16 + 1;
            let in_len = bar_start <= track_len;
            b.button(
                RectI16::new(76 + (bar as i16) * 52, BODY_Y + 2, 50, 44),
                format!("B{}", bar + 1),
                if active { BG_CARD_ACTIVE } else { BG_CARD },
                if active {
                    ACCENT_BLUE
                } else if in_len {
                    BORDER_STRONG
                } else {
                    BORDER_SUBTLE
                },
                if active { 2 } else { 1 },
                if active || in_len {
                    TEXT_PRIMARY
                } else {
                    TEXT_MUTED
                },
                FontSize::Badge,
                UiMsg::SetSequencerPage(bar),
            );
        }
        b.button(
            RectI16::new(288, BODY_Y + 2, 104, 44),
            format!("LEN: {:02}", track_len),
            BG_CARD,
            ACCENT_AMBER,
            1,
            TEXT_PRIMARY,
            FontSize::Badge,
            UiMsg::TogglePolymeterBanner,
        );
        b.button(
            RectI16::new(396, BODY_Y + 2, 128, 44),
            format!("SCP: {}", pattern_scope_label(snap.pattern_launch_scope)),
            BG_CARD,
            ACCENT_CYAN,
            1,
            TEXT_PRIMARY,
            FontSize::Badge,
            UiMsg::CyclePatternLaunchScope,
        );
        b.button(
            RectI16::new(528, BODY_Y + 2, 132, 44),
            format!("SWING: {}%", snap.swing_pct),
            BG_CARD,
            BORDER_STRONG,
            1,
            TEXT_PRIMARY,
            FontSize::Badge,
            UiMsg::NoOp,
        );
        b.button(
            RectI16::new(664, BODY_Y + 2, 132, 44),
            "POLYMETER",
            BG_CARD,
            BORDER_STRONG,
            1,
            TEXT_SECONDARY,
            FontSize::Badge,
            UiMsg::TogglePolymeterBanner,
        );
    }

    // 2 x 8 Step Grid (Steps 1..16 of active page 1..64, grouped 4+4 with 8 px center gap, 94 x 96 px tiles)
    for step in 0..16usize {
        let global_step = page_base + step + 1; // 1..=64
        let within_len = global_step <= (track_len as usize);
        let is_end_step = global_step == (track_len as usize);
        let row = (step / 8) as i16;
        let col = (step % 8) as i16;
        let x = if col < 4 {
            8 + col * 96
        } else {
            406 + (col - 4) * 96
        };
        let y = BODY_Y + 54 + row * 100;
        let rect = RectI16::new(x, y, 94, 96);
        let beat_head = step % 4 == 0;

        b.fill(
            rect,
            if !within_len {
                BG_PANEL
            } else if beat_head {
                BG_CARD_ACTIVE
            } else {
                BG_CARD
            },
        );
        b.stroke(
            rect,
            if is_end_step {
                ACCENT_AMBER
            } else if pattern_hold_active && step == (rack.active_pattern as usize) {
                ACCENT_CYAN
            } else if beat_head && within_len {
                ACCENT_AMBER
            } else {
                BORDER_SUBTLE
            },
            if is_end_step { 2 } else { 1 },
        );
        b.label(
            RectI16::new(x + 8, y + 8, 78, 20),
            if pattern_hold_active {
                format!("P{:02}", step + 1)
            } else {
                format!("{global_step:02}")
            },
            if within_len || pattern_hold_active {
                TEXT_PRIMARY
            } else {
                TEXT_MUTED
            },
            FontSize::Body,
        );
        b.fill(RectI16::new(x + 8, y + 66, 78, 8), BG_METER_TRACK);
        if within_len && beat_head {
            b.fill(RectI16::new(x + 8, y + 66, 62, 8), ACCENT_AMBER);
        }
        b.label(
            RectI16::new(x + 8, y + 76, 78, 16),
            if is_end_step {
                "END"
            } else if within_len {
                "100%"
            } else {
                "OFF"
            },
            if is_end_step {
                ACCENT_AMBER
            } else if within_len {
                TEXT_SECONDARY
            } else {
                TEXT_MUTED
            },
            FontSize::Badge,
        );

        let action = if polymeter_active {
            UiMsg::SetTrackPatternLength(global_step as u8)
        } else if pattern_hold_active {
            UiMsg::QueuePattern(step as u8)
        } else {
            UiMsg::Surface(SurfaceAction::ToggleStep {
                step: StepIdx::clamped((global_step - 1) as u8),
            })
        };
        b.add_target(rect, action);
    }

    // Bottom Parameter / Page Range Lane (y = 312..411)
    let lane_y = BODY_Y + 260;
    b.button(
        RectI16::new(4, lane_y + 4, 104, 44),
        "VEL",
        BG_CARD_ACTIVE,
        ACCENT_BLUE,
        1,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::NoOp,
    );
    b.button(
        RectI16::new(4, lane_y + 52, 104, 44),
        "PROB",
        BG_CARD,
        BORDER_SUBTLE,
        1,
        TEXT_SECONDARY,
        FontSize::Badge,
        UiMsg::NoOp,
    );
    let hist = RectI16::new(116, lane_y + 4, 680, 92);
    b.fill(hist, BG_METER_TRACK);
    b.stroke(hist, BORDER_SUBTLE, 1);
    b.label(
        RectI16::new(hist.x + 8, hist.y + 4, 660, 16),
        format!(
            "PAGE {}/4 · STEPS {:02}-{:02}/64 · LEN {:02}",
            page + 1,
            page_base + 1,
            page_base + 16,
            track_len
        ),
        TEXT_SECONDARY,
        FontSize::Badge,
    );
    for s in 0..16i16 {
        let global_step = page_base + (s as usize) + 1;
        let active_step = global_step <= (track_len as usize);
        let bx = hist.x + 8 + s * 42;
        let bh: u16 = if !active_step {
            8
        } else if s % 4 == 0 {
            58
        } else {
            28
        };
        b.fill(
            RectI16::new(bx, hist.y + 84 - bh as i16, 30, bh),
            if !active_step {
                BG_PANEL
            } else if s % 4 == 0 {
                ACCENT_AMBER
            } else {
                BORDER_STRONG
            },
        );
    }
}

/// Screen 6: Arranger / Song Mode (`PRD §7.8`, `WF-14`) — Visual `4 x 4` Rack Mask (`85 x 58 px` tiles),
/// ZERO raw `uint16` hex/decimal strings anywhere (`INV-V3-11`).
fn render_arranger_body(b: &mut PlanBuilder, snap: &AppSnapshot) {
    let focused_r = snap.focus.focused_rack.index();
    let arr = &snap.arranger;
    let total_sections = arr.sections.len();
    let active_idx = if total_sections == 0 {
        0
    } else {
        arr.active_section.min(total_sections - 1)
    };
    let active_sec = arr.sections.get(active_idx);

    // Top Control Bar (y = 52..99, h = 48 px)
    b.fill(RectI16::new(0, BODY_Y, SCREEN_W, 48), BG_PANEL);
    b.button(
        RectI16::new(4, BODY_Y + 2, 124, 44),
        if arr.playing_song {
            "SONG: ON"
        } else {
            "SONG: OFF"
        },
        if arr.playing_song {
            BG_CARD_ACTIVE
        } else {
            BG_CARD
        },
        if arr.playing_song {
            ACCENT_GREEN
        } else {
            BORDER_STRONG
        },
        if arr.playing_song { 2 } else { 1 },
        if arr.playing_song {
            ACCENT_GREEN
        } else {
            TEXT_PRIMARY
        },
        FontSize::Badge,
        UiMsg::ArrangerTogglePlayingSong,
    );
    b.button(
        RectI16::new(132, BODY_Y + 2, 92, 44),
        "+ SECT",
        BG_CARD,
        ACCENT_GREEN,
        1,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::ArrangerAddSection,
    );
    b.button(
        RectI16::new(228, BODY_Y + 2, 72, 44),
        "DEL",
        BG_CARD,
        if active_sec.is_some() {
            ACCENT_RED
        } else {
            BORDER_SUBTLE
        },
        1,
        if active_sec.is_some() {
            ACCENT_RED
        } else {
            TEXT_MUTED
        },
        FontSize::Badge,
        if active_sec.is_some() {
            UiMsg::ArrangerRemoveSection(active_idx)
        } else {
            UiMsg::NoOp
        },
    );
    b.button(
        RectI16::new(304, BODY_Y + 2, 82, 44),
        "- BAR",
        BG_CARD,
        BORDER_STRONG,
        1,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::ArrangerAdjustSectionBars {
            section: active_idx,
            delta: -1,
        },
    );
    b.button(
        RectI16::new(390, BODY_Y + 2, 82, 44),
        "+ BAR",
        BG_CARD,
        BORDER_STRONG,
        1,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::ArrangerAdjustSectionBars {
            section: active_idx,
            delta: 1,
        },
    );
    let status_text = if let Some(sec) = active_sec {
        format!(
            "SECT {:02}/{:02} · {} BAR · {} RACKS",
            active_idx + 1,
            total_sections,
            sec.bars,
            sec.enabled_rack_count()
        )
    } else {
        "NO SECTIONS · TAP + SECT".to_owned()
    };
    b.label(
        RectI16::new(478, BODY_Y + 14, 318, 22),
        status_text,
        TEXT_PRIMARY,
        FontSize::Badge,
    );

    // Left Song Section List (x = 4..436, up to 6 visible rows x 432x48 px)
    if arr.sections.is_empty() {
        let empty = RectI16::new(4, BODY_Y + 54, 432, 120);
        b.fill(empty, BG_CARD);
        b.stroke(empty, BORDER_SUBTLE, 1);
        b.label(
            RectI16::new(16, BODY_Y + 86, 408, 22),
            "SONG ARRANGER EMPTY — TAP + SECT",
            TEXT_SECONDARY,
            FontSize::Body,
        );
        b.label(
            RectI16::new(16, BODY_Y + 116, 408, 18),
            "TAP ANY R01..R16 TILE TO TOGGLE ACTIVE RACKS",
            TEXT_MUTED,
            FontSize::Badge,
        );
    } else {
        let page = active_idx / 6;
        let start = page * 6;
        let end = (start + 6).min(total_sections);
        for (row_pos, sec) in arr.sections[start..end].iter().enumerate() {
            let abs_idx = start + row_pos;
            let ry = BODY_Y + 54 + (row_pos as i16) * 51;
            let row_rect = RectI16::new(4, ry, 432, 48);
            let active_row = abs_idx == active_idx;
            b.fill(row_rect, if active_row { BG_CARD_ACTIVE } else { BG_CARD });
            b.stroke(
                row_rect,
                if active_row {
                    ACCENT_BLUE
                } else {
                    BORDER_SUBTLE
                },
                if active_row { 2 } else { 1 },
            );
            b.label(
                RectI16::new(12, ry + 14, 196, 20),
                format!("{:02} {}", abs_idx + 1, sec.name),
                TEXT_PRIMARY,
                FontSize::Body,
            );
            // Visual 4x4 micro-pip preview of enabled racks (ZERO hex mask strings)
            for pip in 0..RACK_COUNT {
                let pc = (pip % 4) as i16;
                let pr = 3 - (pip / 4) as i16;
                let px = 220 + pc * 9;
                let py = ry + 8 + pr * 8;
                let lit = sec.is_rack_enabled(RackId::clamped(pip as u8));
                b.fill(
                    RectI16::new(px, py, 7, 6),
                    if lit { rack_color(pip) } else { BG_METER_TRACK },
                );
            }
            b.label(
                RectI16::new(336, ry + 14, 92, 20),
                format!("{} BARS", sec.bars),
                TEXT_SECONDARY,
                FontSize::Badge,
            );
            b.add_target(row_rect, UiMsg::ArrangerSelectSection(abs_idx));
        }
    }

    // Right Visual 4x4 Rack Mask Pad Picker (85 x 58 px tiles, hardware pad order, R01..R16)
    for r in 0..RACK_COUNT {
        let col = (r % 4) as i16;
        let hw_row = (r / 4) as i16;
        let screen_row = 3 - hw_row;
        let x = 442 + col * 89;
        let y = BODY_Y + 52 + screen_row * 62;
        let tile = RectI16::new(x, y, 85, 58);
        let rack_id = RackId::clamped(r as u8);
        let enabled = active_sec.is_some_and(|sec| sec.is_rack_enabled(rack_id));
        let pat_num = active_sec
            .map(|sec| sec.rack_pattern(rack_id) + 1)
            .unwrap_or(1);

        b.fill(tile, if enabled { BG_CARD_ACTIVE } else { BG_CARD });
        if enabled {
            b.fill(RectI16::new(x + 2, y + 2, 81, 8), rack_color(r));
        }
        b.stroke(
            tile,
            if enabled {
                rack_color(r)
            } else if r == focused_r {
                ACCENT_BLUE
            } else {
                BORDER_SUBTLE
            },
            if enabled || r == focused_r { 2 } else { 1 },
        );
        b.label(
            RectI16::new(x + 8, y + 14, 68, 20),
            format!("R{:02}", r + 1),
            if enabled {
                TEXT_PRIMARY
            } else {
                TEXT_SECONDARY
            },
            FontSize::Body,
        );
        b.label(
            RectI16::new(x + 8, y + 36, 68, 16),
            if enabled {
                format!("P{pat_num:02}")
            } else {
                "OFF".to_owned()
            },
            if enabled { ACCENT_GREEN } else { TEXT_MUTED },
            FontSize::Badge,
        );
        b.add_target(
            tile,
            UiMsg::ArrangerToggleRackMask {
                section: active_idx,
                rack: rack_id,
            },
        );
    }

    // Bottom Row Parameter Strip (y = 360..408)
    let strip_y = BODY_Y + 308;
    let focused_pat = active_sec
        .map(|sec| sec.rack_pattern(snap.focus.focused_rack) + 1)
        .unwrap_or(1);
    let active_bars = active_sec.map(|sec| sec.bars).unwrap_or(0);
    let bpm_label = match active_sec.and_then(|sec| sec.tempo_override_x100) {
        Some(bpm) => format!("BPM: {}.{}", bpm / 100, (bpm % 100) / 10),
        None => "BPM: PROJ".to_owned(),
    };
    b.button(
        RectI16::new(442, strip_y, 112, 48),
        format!("PAT: P{focused_pat:02}"),
        BG_CARD,
        BORDER_STRONG,
        1,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::ArrangerCycleRackPattern {
            section: active_idx,
            rack: snap.focus.focused_rack,
        },
    );
    b.button(
        RectI16::new(560, strip_y, 108, 48),
        format!("BARS: {active_bars}"),
        BG_CARD,
        BORDER_STRONG,
        1,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::ArrangerAdjustSectionBars {
            section: active_idx,
            delta: 1,
        },
    );
    b.button(
        RectI16::new(674, strip_y, 120, 48),
        bpm_label,
        BG_CARD,
        BORDER_STRONG,
        1,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::NoOp,
    );
}

/// Screen 7: Live Sampling & Wave Editor (`PRD §7.9`, `WF-15`).
fn render_sampling_body(b: &mut PlanBuilder, snap: &AppSnapshot) {
    let we = &snap.wave_edit;
    let r_num = if we.total_frames > 0 || we.recording {
        we.source_rack.get() + 1
    } else {
        snap.focus.focused_rack.get() + 1
    };
    let t_num = if we.total_frames > 0 || we.recording {
        we.source_track.get() + 1
    } else {
        snap.focus.selected_track.get() + 1
    };

    // Top Status & Transport Strip (y = 52..99, h = 48 px)
    b.fill(RectI16::new(0, BODY_Y, SCREEN_W, 48), BG_PANEL);
    b.button(
        RectI16::new(4, BODY_Y + 2, 136, 44),
        if we.recording { "REC: ON" } else { "REC" },
        if we.recording {
            BG_CARD_ACTIVE
        } else {
            BG_CARD
        },
        ACCENT_RED,
        if we.recording { 2 } else { 1 },
        if we.recording {
            ACCENT_RED
        } else {
            TEXT_PRIMARY
        },
        FontSize::Badge,
        UiMsg::WaveEditToggleRecord,
    );
    b.button(
        RectI16::new(144, BODY_Y + 2, 148, 44),
        if we.resample_armed {
            "RESAMPLE: ON"
        } else {
            "RESAMPLE"
        },
        if we.resample_armed {
            BG_CARD_ACTIVE
        } else {
            BG_CARD
        },
        if we.resample_armed {
            ACCENT_AMBER
        } else {
            BORDER_STRONG
        },
        if we.resample_armed { 2 } else { 1 },
        if we.resample_armed {
            ACCENT_AMBER
        } else {
            TEXT_PRIMARY
        },
        FontSize::Badge,
        UiMsg::WaveEditToggleResample,
    );
    b.button(
        RectI16::new(296, BODY_Y + 2, 92, 44),
        "STOP",
        BG_CARD,
        BORDER_STRONG,
        1,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::WaveEditStopRecord,
    );
    b.label(
        RectI16::new(396, BODY_Y + 14, 196, 20),
        format!("{} FRM · {}%", we.active_frames(), we.scale_pct),
        TEXT_SECONDARY,
        FontSize::Badge,
    );
    b.label(
        RectI16::new(598, BODY_Y + 14, 198, 22),
        format!("TARGET R{r_num:02}·T{t_num:02}"),
        ACCENT_CYAN,
        FontSize::Body,
    );

    // Waveform Preview Bar with Start/End Trim Markers & Slice Vertical Bars (y = 104..294)
    let wave = RectI16::new(8, BODY_Y + 52, 784, 190);
    b.fill(wave, BG_METER_TRACK);
    b.stroke(
        wave,
        if we.recording {
            ACCENT_RED
        } else {
            BORDER_SUBTLE
        },
        if we.recording { 2 } else { 1 },
    );
    let flags = format!(
        "TRIM {}-{} / {} · SLICES: {} · FADE {}/{}{}{}",
        we.trim_start,
        we.trim_end,
        we.total_frames,
        we.slice_markers.len(),
        we.fade_in_frames,
        we.fade_out_frames,
        if we.normalized { " · NORM" } else { "" },
        if we.reversed { " · REV" } else { "" },
    );
    b.label(
        RectI16::new(18, wave.y + 6, 764, 18),
        flags,
        TEXT_SECONDARY,
        FontSize::Badge,
    );

    let inner_x: i16 = 18;
    let inner_w: i16 = 764;
    let mid_y = wave.y + 112;
    b.fill(
        RectI16::new(inner_x, mid_y, inner_w as u16, 1),
        BORDER_STRONG,
    );

    // Compute proportional trim markers in pixel space
    let (start_x, end_x) = if we.total_frames > 0 {
        let sx = inner_x
            + (((we.trim_start.min(we.total_frames) as u64) * (inner_w as u64))
                / (we.total_frames as u64)) as i16;
        let ex = inner_x
            + (((we.trim_end.min(we.total_frames) as u64) * (inner_w as u64))
                / (we.total_frames as u64)) as i16;
        (sx, ex.max(sx + 4).min(inner_x + inner_w))
    } else {
        (inner_x, inner_x + inner_w)
    };

    // 64 waveform envelope bars reflecting trim bounds, normalize, and reverse
    for bar in 0..64i16 {
        let bx = inner_x + 2 + bar * 12;
        let sample_idx = if we.reversed { 63 - bar } else { bar };
        let base_amp = (((sample_idx * 17 + 9) % 44) + 10) as u16;
        let amp = if we.normalized {
            ((base_amp * 5) / 4).min(62)
        } else {
            base_amp
        };
        let inside_trim = bx >= start_x && bx <= end_x;
        let color = if we.recording {
            ACCENT_RED
        } else if inside_trim {
            ACCENT_CYAN
        } else {
            BORDER_SUBTLE
        };
        b.fill(RectI16::new(bx, mid_y - amp as i16, 8, amp * 2), color);
    }

    // Slice vertical bars (ACCENT_AMBER / ACCENT_CYAN)
    if we.total_frames > 0 {
        for &marker in &we.slice_markers {
            let mx = inner_x
                + (((marker.min(we.total_frames) as u64) * (inner_w as u64))
                    / (we.total_frames as u64)) as i16;
            b.fill(RectI16::new(mx, wave.y + 32, 2, 150), ACCENT_AMBER);
        }
    }

    // Start & End Trim Markers (S = green, E = amber)
    b.fill(RectI16::new(start_x, wave.y + 28, 3, 156), ACCENT_GREEN);
    b.label(
        RectI16::new(
            (start_x + 4).min(inner_x + inner_w - 20),
            wave.y + 28,
            18,
            16,
        ),
        "S",
        ACCENT_GREEN,
        FontSize::Badge,
    );
    let end_bar_x = end_x.saturating_sub(3).max(inner_x);
    b.fill(RectI16::new(end_bar_x, wave.y + 28, 3, 156), ACCENT_AMBER);
    b.label(
        RectI16::new(
            end_bar_x.saturating_sub(18).max(inner_x),
            wave.y + 28,
            18,
            16,
        ),
        "E",
        ACCENT_AMBER,
        FontSize::Badge,
    );

    // Row 1 Action Bar (y = 302..350, h = 48 px): [TRIM], [NORM], [FADE], [REV], [SLICE], [SCALE]
    let r1_y = BODY_Y + 250; // 302
    let (trim_s, trim_e) = next_wave_trim_bounds(snap);
    let fade_len = if we.fade_in_frames == 0 && we.fade_out_frames == 0 {
        if we.active_frames() > 0 {
            (we.active_frames() / 16).max(1)
        } else {
            256
        }
    } else {
        0
    };
    let fade_active = we.fade_in_frames > 0 || we.fade_out_frames > 0;
    let slice_active = !we.slice_markers.is_empty();

    b.button(
        RectI16::new(8, r1_y, 124, 48),
        "TRIM",
        BG_CARD,
        ACCENT_GREEN,
        1,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::WaveEditTrim {
            start: trim_s,
            end: trim_e,
        },
    );
    b.button(
        RectI16::new(138, r1_y, 124, 48),
        if we.normalized { "NORM: ON" } else { "NORM" },
        if we.normalized {
            BG_CARD_ACTIVE
        } else {
            BG_CARD
        },
        if we.normalized {
            ACCENT_GREEN
        } else {
            BORDER_STRONG
        },
        if we.normalized { 2 } else { 1 },
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::WaveEditNormalize,
    );
    b.button(
        RectI16::new(268, r1_y, 124, 48),
        if fade_active { "FADE: ON" } else { "FADE" },
        if fade_active { BG_CARD_ACTIVE } else { BG_CARD },
        if fade_active {
            ACCENT_CYAN
        } else {
            BORDER_STRONG
        },
        if fade_active { 2 } else { 1 },
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::WaveEditFade {
            fade_in_frames: fade_len,
            fade_out_frames: fade_len,
        },
    );
    b.button(
        RectI16::new(398, r1_y, 124, 48),
        if we.reversed { "REV: ON" } else { "REV" },
        if we.reversed { BG_CARD_ACTIVE } else { BG_CARD },
        if we.reversed {
            ACCENT_AMBER
        } else {
            BORDER_STRONG
        },
        if we.reversed { 2 } else { 1 },
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::WaveEditReverse,
    );
    b.button(
        RectI16::new(528, r1_y, 124, 48),
        if slice_active {
            format!("SLICE ({})", we.slice_markers.len())
        } else {
            "SLICE".to_owned()
        },
        if slice_active {
            BG_CARD_ACTIVE
        } else {
            BG_CARD
        },
        if slice_active {
            ACCENT_CYAN
        } else {
            BORDER_STRONG
        },
        if slice_active { 2 } else { 1 },
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::WaveEditAutoSlice,
    );
    b.button(
        RectI16::new(658, r1_y, 134, 48),
        format!("SCALE {}%", we.scale_pct),
        BG_CARD,
        ACCENT_BLUE,
        1,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::WaveEditScaleStep(25),
    );

    // Row 2 Secondary Bar (y = 358..406, h = 48 px)
    let r2_y = BODY_Y + 306; // 358
    let state_banner = if we.recording {
        "44.1 KHZ · 24-BIT STEREO · RECORDING LIVE"
    } else if we.resample_armed {
        "44.1 KHZ · 24-BIT STEREO · RESAMPLE ARMED"
    } else {
        "44.1 KHZ · 24-BIT STEREO · UNDOABLE WAVE EDIT"
    };
    b.label(
        RectI16::new(12, r2_y + 14, 592, 20),
        state_banner,
        if we.recording {
            ACCENT_RED
        } else if we.resample_armed {
            ACCENT_AMBER
        } else {
            TEXT_SECONDARY
        },
        FontSize::Badge,
    );
    b.button(
        RectI16::new(620, r2_y, 172, 48),
        "BACK TO TRK",
        BG_CARD_ACTIVE,
        ACCENT_BLUE,
        1,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::NavScreen(ScreenId::TrackView),
    );
}

/// Screen 8: Unified Live Kit-Build `SampleBrowser` (`PRD §7.4`, `WF-04`, `WF-06`, `INV-V3-09/10`).
fn render_sample_browser_body(b: &mut PlanBuilder, snap: &AppSnapshot) {
    let browser = &snap.sample_browser;
    let target = browser.target;
    let r_num = target.rack.get() + 1;
    let t_num = target.track.get() + 1;
    let target_track = &snap.racks[target.rack.index()].tracks[target.track.index()];

    // Top Immutable SoundTarget & Action Bar (y = 52..99, h = 48 px)
    b.fill(RectI16::new(0, BODY_Y, SCREEN_W, 48), BG_PANEL);

    let target_rect = RectI16::new(4, BODY_Y + 2, 248, 44);
    b.fill(target_rect, BG_CARD_ACTIVE);
    b.stroke(target_rect, rack_color(target.track.index()), 2);
    b.label(
        RectI16::new(12, BODY_Y + 14, 232, 20),
        format!("TARGET: R{r_num:02} · T{t_num:02}"),
        TEXT_PRIMARY,
        FontSize::Body,
    );

    b.button(
        RectI16::new(256, BODY_Y + 2, 72, 44),
        "EMMC",
        BG_CARD_ACTIVE,
        ACCENT_BLUE,
        1,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::NoOp,
    );
    b.button(
        RectI16::new(332, BODY_Y + 2, 64, 44),
        "USB",
        BG_CARD,
        BORDER_SUBTLE,
        1,
        TEXT_SECONDARY,
        FontSize::Badge,
        UiMsg::NoOp,
    );
    b.button(
        RectI16::new(400, BODY_Y + 2, 112, 44),
        if browser.preview_active {
            "PREVIEW ON"
        } else {
            "PREVIEW"
        },
        if browser.preview_active {
            BG_CARD_ACTIVE
        } else {
            BG_CARD
        },
        if browser.preview_active {
            ACCENT_GREEN
        } else {
            BORDER_STRONG
        },
        if browser.preview_active { 2 } else { 1 },
        if browser.preview_active {
            ACCENT_GREEN
        } else {
            TEXT_PRIMARY
        },
        FontSize::Badge,
        UiMsg::ToggleBrowserPreview,
    );
    b.button(
        RectI16::new(516, BODY_Y + 2, 136, 44),
        "LOAD",
        BG_CARD_ACTIVE,
        ACCENT_BLUE,
        2,
        TEXT_PRIMARY,
        FontSize::Body,
        UiMsg::BrowserLoadSelected,
    );
    b.button(
        RectI16::new(656, BODY_Y + 2, 140, 44),
        "DONE",
        BG_CARD,
        BORDER_STRONG,
        1,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::NavigateBack,
    );

    // Left Target Info & Folder Pane (x = 4..236, y = 104..358)
    let cur_card = RectI16::new(4, BODY_Y + 52, 232, 46);
    b.fill(cur_card, BG_PANEL);
    b.stroke(cur_card, BORDER_STRONG, 1);
    b.label(
        RectI16::new(12, BODY_Y + 58, 216, 16),
        format!("LOADED ON R{r_num:02}·T{t_num:02}"),
        TEXT_SECONDARY,
        FontSize::Badge,
    );
    b.label(
        RectI16::new(12, BODY_Y + 76, 216, 18),
        short_sample_label(target_track.sample_id.as_deref(), "EMPTY", 16),
        if target_track.sample_id.is_some() {
            ACCENT_GREEN
        } else {
            TEXT_MUTED
        },
        FontSize::Badge,
    );

    let folders = ["DRUMS", "BASS", "SYNTHS", "LOOPS"];
    for (idx, &folder) in folders.iter().enumerate() {
        let fy = BODY_Y + 102 + (idx as i16) * 52;
        b.button(
            RectI16::new(4, fy, 232, 48),
            folder,
            if idx == 0 { BG_CARD_ACTIVE } else { BG_CARD },
            if idx == 0 { ACCENT_BLUE } else { BORDER_SUBTLE },
            1,
            TEXT_PRIMARY,
            FontSize::Body,
            UiMsg::NoOp,
        );
    }

    // Right File List from AppSnapshot::sample_browser (x = 244..740, 5 visible rows x 496x48)
    let entries = &browser.entries;
    let cursor = if entries.is_empty() {
        0
    } else {
        browser.cursor.min(entries.len() - 1)
    };
    let page = cursor / 5;
    let start = page * 5;

    if entries.is_empty() {
        let empty = RectI16::new(244, BODY_Y + 52, 496, 100);
        b.fill(empty, BG_CARD);
        b.stroke(empty, BORDER_SUBTLE, 1);
        b.label(
            RectI16::new(260, BODY_Y + 90, 464, 22),
            "NO SAMPLES LOADED — PRESS PAD 1..16 TO CHANGE TARGET",
            TEXT_SECONDARY,
            FontSize::Badge,
        );
    } else {
        let visible_end = (start + 5).min(entries.len());
        for (row_idx, entry) in entries[start..visible_end].iter().enumerate() {
            let abs_idx = start + row_idx;
            let fy = BODY_Y + 52 + (row_idx as i16) * 51;
            let selected = abs_idx == cursor;
            let row_text = if entry.is_dir {
                format!("[DIR] {}", entry.name)
            } else {
                let secs = entry.duration_ms / 1000;
                let centis = (entry.duration_ms % 1000) / 10;
                let ch = if entry.channels <= 1 { "MO" } else { "ST" };
                format!("{}  {secs}.{centis:02}S  {ch}", entry.name)
            };
            b.button(
                RectI16::new(244, fy, 496, 48),
                row_text,
                if selected { BG_CARD_ACTIVE } else { BG_CARD },
                if selected { ACCENT_BLUE } else { BORDER_SUBTLE },
                if selected { 2 } else { 1 },
                TEXT_PRIMARY,
                FontSize::Body,
                UiMsg::SelectBrowserCursor(abs_idx),
            );
        }
    }

    // Right Scroll Rail (x = 746..794)
    b.button(
        RectI16::new(746, BODY_Y + 52, 48, 64),
        "UP",
        BG_CARD,
        BORDER_STRONG,
        1,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::ScrollBrowser(-1),
    );
    b.fill(RectI16::new(766, BODY_Y + 122, 8, 114), BG_METER_TRACK);
    let total_pages = entries.len().div_ceil(5).max(1);
    let thumb_h = (114 / total_pages).clamp(20, 114) as u16;
    let thumb_y = BODY_Y + 122 + (((114 - thumb_h as usize) * page) / total_pages.max(1)) as i16;
    b.fill(RectI16::new(766, thumb_y, 8, thumb_h), ACCENT_BLUE);
    b.button(
        RectI16::new(746, BODY_Y + 242, 48, 64),
        "DN",
        BG_CARD,
        BORDER_STRONG,
        1,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::ScrollBrowser(1),
    );

    // Bottom Preview Strip (y = 366..410, h = 44 px)
    let prev_y = BODY_Y + 314;
    b.fill(RectI16::new(4, prev_y, 684, 44), BG_METER_TRACK);
    b.stroke(RectI16::new(4, prev_y, 684, 44), BORDER_SUBTLE, 1);
    let preview_info = match browser.selected_entry() {
        Some(entry) if !entry.is_dir => format!(
            "{} · {}HZ · {} · LIVE KIT-BUILD",
            entry.name,
            entry.sample_rate_hz,
            if browser.preview_active {
                "AUDITIONING"
            } else {
                "READY"
            }
        ),
        _ => "PAD 1..16 = SWITCH TARGET · HOLD SCENE+PAD = SWITCH RACK".to_owned(),
    };
    b.label(
        RectI16::new(14, prev_y + 14, 664, 18),
        preview_info,
        if browser.preview_active {
            ACCENT_GREEN
        } else {
            TEXT_SECONDARY
        },
        FontSize::Badge,
    );
    b.button(
        RectI16::new(694, prev_y, 102, 44),
        if browser.preview_active {
            "STOP"
        } else {
            "PREVIEW"
        },
        if browser.preview_active {
            BG_CARD_ACTIVE
        } else {
            BG_CARD
        },
        ACCENT_GREEN,
        1,
        ACCENT_GREEN,
        FontSize::Badge,
        UiMsg::ToggleBrowserPreview,
    );
}

/// Screen 9: Utility (`PRD §7.10`) — 7 Left Rail Tabs (`196 x 48 px`) + Right Detail Pane.
fn render_utility_body(b: &mut PlanBuilder, snap: &AppSnapshot) {
    // Left Category Rail: 7 tabs x 196x48 px (y = 56..410, 3 px gap)
    for (idx, &tab) in UtilityTab::ALL.iter().enumerate() {
        let y = BODY_Y + 4 + (idx as i16) * 51;
        let active = snap.utility_tab == tab;
        b.button(
            RectI16::new(4, y, 196, 48),
            tab.label(),
            if active { BG_CARD_ACTIVE } else { BG_CARD },
            if active { ACCENT_BLUE } else { BORDER_SUBTLE },
            if active { 2 } else { 1 },
            if active { TEXT_PRIMARY } else { TEXT_SECONDARY },
            FontSize::Body,
            UiMsg::SelectUtilityTab(tab),
        );
    }

    // Right Detail Pane (x = 208..796, w = 588, y = 56..410, h = 354)
    let pane = RectI16::new(208, BODY_Y + 4, 588, 354);
    b.fill(pane, BG_PANEL);
    b.stroke(pane, BORDER_SUBTLE, 1);
    b.label(
        RectI16::new(224, BODY_Y + 18, 540, 22),
        format!("UTILITY · {}", snap.utility_tab.label()),
        TEXT_PRIMARY,
        FontSize::Value,
    );
    b.fill(RectI16::new(224, BODY_Y + 46, 556, 1), BORDER_SUBTLE);

    match snap.utility_tab {
        UtilityTab::Audio => {
            b.label(
                RectI16::new(224, BODY_Y + 58, 400, 18),
                "ALSA BUFFER FRAMES (44.1 KHZ TRIPLE-SSI)",
                TEXT_SECONDARY,
                FontSize::Badge,
            );
            let opts: [(AlsaBufferFrames, &str); 3] = [
                (AlsaBufferFrames::F64, "64 FRM"),
                (AlsaBufferFrames::F128, "128 FRM"),
                (AlsaBufferFrames::F256, "256 FRM"),
            ];
            for (idx, &(frames, lbl)) in opts.iter().enumerate() {
                let active = snap.config.buffer_frames == frames;
                b.button(
                    RectI16::new(224 + (idx as i16) * 124, BODY_Y + 84, 116, 48),
                    lbl,
                    if active { BG_CARD_ACTIVE } else { BG_CARD },
                    if active { ACCENT_BLUE } else { BORDER_SUBTLE },
                    if active { 2 } else { 1 },
                    TEXT_PRIMARY,
                    FontSize::Body,
                    UiMsg::SetBufferFrames(frames),
                );
            }

            b.label(
                RectI16::new(224, BODY_Y + 150, 400, 18),
                "PROPHET-6 ANALOG LIMITER (ERR-11 PIN 133 = 0)",
                TEXT_SECONDARY,
                FontSize::Badge,
            );
            let lim = snap.config.analog_limiter;
            b.button(
                RectI16::new(224, BODY_Y + 176, 220, 48),
                if lim { "LIMITER: ON" } else { "LIMITER: OFF" },
                if lim { BG_CARD_ACTIVE } else { BG_CARD },
                if lim { ACCENT_AMBER } else { BORDER_STRONG },
                if lim { 2 } else { 1 },
                TEXT_PRIMARY,
                FontSize::Body,
                UiMsg::SetAnalogLimiter(!lim),
            );
        }
        UtilityTab::Display => {
            let bl = snap.config.backlight_level;
            let pwm = BACKLIGHT_PWM_STEPS
                [(bl.clamp(MIN_BACKLIGHT_LEVEL, MAX_BACKLIGHT_LEVEL) - 1) as usize];
            b.label(
                RectI16::new(224, BODY_Y + 58, 520, 18),
                format!("BACKLIGHT 1..5 (PWM-BACKLIGHT.1: 0X{pwm:02X})"),
                TEXT_SECONDARY,
                FontSize::Badge,
            );
            for level in MIN_BACKLIGHT_LEVEL..=MAX_BACKLIGHT_LEVEL {
                let active = bl == level;
                let x = 224 + ((level - 1) as i16) * 76;
                b.button(
                    RectI16::new(x, BODY_Y + 84, 68, 48),
                    format!("{level}"),
                    if active { BG_CARD_ACTIVE } else { BG_CARD },
                    if active { ACCENT_BLUE } else { BORDER_SUBTLE },
                    if active { 2 } else { 1 },
                    TEXT_PRIMARY,
                    FontSize::Value,
                    UiMsg::SetBacklight(level),
                );
            }

            let dim = snap.config.led_dimmer;
            b.label(
                RectI16::new(224, BODY_Y + 150, 480, 18),
                format!("LED DIMMER 1..4 (CLAMPED <= 74 RGB, LEVEL {dim})"),
                TEXT_SECONDARY,
                FontSize::Badge,
            );
            for level in MIN_LED_DIMMER..=MAX_LED_DIMMER {
                let active = dim == level;
                let x = 224 + ((level - 1) as i16) * 76;
                b.button(
                    RectI16::new(x, BODY_Y + 176, 68, 48),
                    format!("{level}"),
                    if active { BG_CARD_ACTIVE } else { BG_CARD },
                    if active { ACCENT_BLUE } else { BORDER_SUBTLE },
                    if active { 2 } else { 1 },
                    TEXT_PRIMARY,
                    FontSize::Value,
                    UiMsg::SetDimmer(level),
                );
            }

            b.label(
                RectI16::new(224, BODY_Y + 242, 420, 18),
                "HEADER TELEMETRY BADGE",
                TEXT_SECONDARY,
                FontSize::Badge,
            );
            let modes: [(HeaderTelemetryMode, &str); 3] = [
                (HeaderTelemetryMode::Off, "OFF"),
                (HeaderTelemetryMode::Dsp, "DSP%"),
                (HeaderTelemetryMode::Cpu, "CPU%"),
            ];
            for (idx, &(mode, lbl)) in modes.iter().enumerate() {
                let active = snap.config.header_telemetry == mode;
                b.button(
                    RectI16::new(224 + (idx as i16) * 116, BODY_Y + 268, 108, 48),
                    lbl,
                    if active { BG_CARD_ACTIVE } else { BG_CARD },
                    if active { ACCENT_BLUE } else { BORDER_SUBTLE },
                    if active { 2 } else { 1 },
                    TEXT_PRIMARY,
                    FontSize::Body,
                    UiMsg::SetHeaderTelemetry(mode),
                );
            }
        }
        UtilityTab::TouchCal => {
            b.label(
                RectI16::new(224, BODY_Y + 62, 540, 22),
                "DSX1128 4-WIRE RESISTIVE 5-POINT AFFINE CALIBRATION",
                TEXT_PRIMARY,
                FontSize::Body,
            );
            b.label(
                RectI16::new(224, BODY_Y + 90, 540, 18),
                "REJECTS SINGULAR MATRICES (|DET| < 1E-6) · SAVES TO CBOR",
                TEXT_SECONDARY,
                FontSize::Badge,
            );
            b.button(
                RectI16::new(224, BODY_Y + 124, 280, 52),
                "START 5-POINT CALIBRATION",
                BG_CARD_ACTIVE,
                ACCENT_CYAN,
                2,
                TEXT_PRIMARY,
                FontSize::Body,
                UiMsg::StartTouchCal,
            );
            b.button(
                RectI16::new(224, BODY_Y + 196, 240, 48),
                "RESET DEFAULT",
                BG_CARD,
                ACCENT_AMBER,
                1,
                TEXT_PRIMARY,
                FontSize::Body,
                UiMsg::ResetTouchCalDefault,
            );
        }
        UtilityTab::MidiSync => {
            let p = snap.pro_dj_link;
            let m = snap.midi;
            let mbpm_whole = p.master_bpm_x100 / 100;
            let mbpm_tenth = (p.master_bpm_x100 % 100) / 10;

            b.label(
                RectI16::new(224, BODY_Y + 54, 556, 18),
                format!(
                    "PRO DJ LINK · PEERS: {} · MASTER BPM: {mbpm_whole}.{mbpm_tenth} · BEAT {}",
                    p.peer_count,
                    p.beat_phase + 1
                ),
                if p.enabled {
                    ACCENT_CYAN
                } else {
                    TEXT_SECONDARY
                },
                FontSize::Badge,
            );
            b.button(
                RectI16::new(224, BODY_Y + 76, 156, 44),
                if p.enabled { "LINK: ON" } else { "LINK: OFF" },
                if p.enabled { BG_CARD_ACTIVE } else { BG_CARD },
                if p.enabled {
                    ACCENT_GREEN
                } else {
                    BORDER_STRONG
                },
                if p.enabled { 2 } else { 1 },
                TEXT_PRIMARY,
                FontSize::Badge,
                UiMsg::SetProDjLinkEnabled(!p.enabled),
            );
            b.button(
                RectI16::new(388, BODY_Y + 76, 192, 44),
                if p.sync_guard {
                    "SYNC GUARD: ON"
                } else {
                    "SYNC GUARD: OFF"
                },
                if p.sync_guard {
                    BG_CARD_ACTIVE
                } else {
                    BG_CARD
                },
                if p.sync_guard {
                    ACCENT_GREEN
                } else {
                    BORDER_STRONG
                },
                if p.sync_guard { 2 } else { 1 },
                TEXT_PRIMARY,
                FontSize::Badge,
                UiMsg::SetSyncGuard(!p.sync_guard),
            );
            b.button(
                RectI16::new(588, BODY_Y + 76, 192, 44),
                if p.stage_lock {
                    "STAGE LOCK: ON"
                } else {
                    "STAGE LOCK: OFF"
                },
                if p.stage_lock {
                    BG_CARD_ACTIVE
                } else {
                    BG_CARD
                },
                if p.stage_lock {
                    ACCENT_AMBER
                } else {
                    BORDER_STRONG
                },
                if p.stage_lock { 2 } else { 1 },
                if p.stage_lock {
                    ACCENT_AMBER
                } else {
                    TEXT_PRIMARY
                },
                FontSize::Badge,
                UiMsg::SetStageLock(!p.stage_lock),
            );

            b.label(
                RectI16::new(224, BODY_Y + 132, 556, 18),
                "MIDI ROUTING · DIN & USB-B (S1R72V27) & CLOCK",
                TEXT_SECONDARY,
                FontSize::Badge,
            );
            b.button(
                RectI16::new(224, BODY_Y + 154, 180, 44),
                if m.din_in {
                    "DIN IN: ON"
                } else {
                    "DIN IN: OFF"
                },
                if m.din_in { BG_CARD_ACTIVE } else { BG_CARD },
                if m.din_in { ACCENT_BLUE } else { BORDER_SUBTLE },
                if m.din_in { 2 } else { 1 },
                TEXT_PRIMARY,
                FontSize::Badge,
                UiMsg::SetMidiDinIn(!m.din_in),
            );
            b.button(
                RectI16::new(412, BODY_Y + 154, 180, 44),
                if m.din_out {
                    "DIN OUT: ON"
                } else {
                    "DIN OUT: OFF"
                },
                if m.din_out { BG_CARD_ACTIVE } else { BG_CARD },
                if m.din_out {
                    ACCENT_BLUE
                } else {
                    BORDER_SUBTLE
                },
                if m.din_out { 2 } else { 1 },
                TEXT_PRIMARY,
                FontSize::Badge,
                UiMsg::SetMidiDinOut(!m.din_out),
            );
            let pass = snap.config.midi_pass;
            b.button(
                RectI16::new(600, BODY_Y + 154, 180, 44),
                if pass {
                    "MIDI PASS: ON"
                } else {
                    "MIDI PASS: OFF"
                },
                if pass { BG_CARD_ACTIVE } else { BG_CARD },
                if pass { ACCENT_GREEN } else { BORDER_STRONG },
                if pass { 2 } else { 1 },
                TEXT_PRIMARY,
                FontSize::Badge,
                UiMsg::SetMidiPass(!pass),
            );

            b.button(
                RectI16::new(224, BODY_Y + 206, 180, 44),
                if m.usb_b_in {
                    "USB-B IN: ON"
                } else {
                    "USB-B IN: OFF"
                },
                if m.usb_b_in { BG_CARD_ACTIVE } else { BG_CARD },
                if m.usb_b_in {
                    ACCENT_BLUE
                } else {
                    BORDER_SUBTLE
                },
                if m.usb_b_in { 2 } else { 1 },
                TEXT_PRIMARY,
                FontSize::Badge,
                UiMsg::SetMidiUsbBIn(!m.usb_b_in),
            );
            b.button(
                RectI16::new(412, BODY_Y + 206, 180, 44),
                if m.usb_b_out {
                    "USB-B OUT: ON"
                } else {
                    "USB-B OUT: OFF"
                },
                if m.usb_b_out { BG_CARD_ACTIVE } else { BG_CARD },
                if m.usb_b_out {
                    ACCENT_BLUE
                } else {
                    BORDER_SUBTLE
                },
                if m.usb_b_out { 2 } else { 1 },
                TEXT_PRIMARY,
                FontSize::Badge,
                UiMsg::SetMidiUsbBOut(!m.usb_b_out),
            );

            b.button(
                RectI16::new(224, BODY_Y + 258, 180, 44),
                if m.clock_tx {
                    "CLOCK TX: ON"
                } else {
                    "CLOCK TX: OFF"
                },
                if m.clock_tx { BG_CARD_ACTIVE } else { BG_CARD },
                if m.clock_tx {
                    ACCENT_CYAN
                } else {
                    BORDER_SUBTLE
                },
                if m.clock_tx { 2 } else { 1 },
                TEXT_PRIMARY,
                FontSize::Badge,
                UiMsg::SetMidiClockTx(!m.clock_tx),
            );
            b.button(
                RectI16::new(412, BODY_Y + 258, 180, 44),
                if m.clock_rx {
                    "CLOCK RX: ON"
                } else {
                    "CLOCK RX: OFF"
                },
                if m.clock_rx { BG_CARD_ACTIVE } else { BG_CARD },
                if m.clock_rx {
                    ACCENT_CYAN
                } else {
                    BORDER_SUBTLE
                },
                if m.clock_rx { 2 } else { 1 },
                TEXT_PRIMARY,
                FontSize::Badge,
                UiMsg::SetMidiClockRx(!m.clock_rx),
            );

            b.label(
                RectI16::new(224, BODY_Y + 314, 556, 20),
                if p.stage_lock {
                    "STAGE LOCK ARMED: DESTRUCTIVE PROJECT LOADS BLOCKED"
                } else {
                    "PRO DJ LINK + DIN/USB-B MIDI READY"
                },
                if p.stage_lock {
                    ACCENT_AMBER
                } else {
                    TEXT_SECONDARY
                },
                FontSize::Badge,
            );
        }
        UtilityTab::StorageUsb => {
            let phase = snap.storage_lease.phase();
            let phase_accent = match phase {
                StorageLeasePhase::LiveMounted => ACCENT_GREEN,
                StorageLeasePhase::Quiescing
                | StorageLeasePhase::Synced
                | StorageLeasePhase::Unmounted
                | StorageLeasePhase::Reclaiming => ACCENT_AMBER,
                StorageLeasePhase::UsbExported => ACCENT_CYAN,
                StorageLeasePhase::Faulted => ACCENT_RED,
            };

            // Row 1: USB STOP LEASE status pill + explicit safety guard badge (y = BODY_Y + 54..114)
            let status_card = RectI16::new(224, BODY_Y + 54, 556, 60);
            b.fill(status_card, BG_CARD);
            b.stroke(status_card, phase_accent, 2);
            b.fill(RectI16::new(226, BODY_Y + 56, 6, 56), phase_accent);
            b.label(
                RectI16::new(240, BODY_Y + 60, 532, 22),
                format!("USB STOP LEASE: {}", storage_lease_phase_tag(phase)),
                TEXT_PRIMARY,
                FontSize::Body,
            );
            b.label(
                RectI16::new(240, BODY_Y + 88, 532, 18),
                "NO RAW MMCBLK0 · NO MNT_DETACH · WAL >= 256 MIB",
                if phase.is_faulted() {
                    ACCENT_RED
                } else {
                    ACCENT_GREEN
                },
                FontSize::Badge,
            );

            // Row 2: StorageLease FSM controls [ENTER USB] [ADVANCE] [RETURN LIVE] (y = BODY_Y + 124..172)
            let enter_active = !phase.is_live();
            b.button(
                RectI16::new(224, BODY_Y + 124, 178, 48),
                "ENTER USB",
                if enter_active {
                    BG_CARD_ACTIVE
                } else {
                    BG_CARD
                },
                ACCENT_AMBER,
                if enter_active { 2 } else { 1 },
                TEXT_PRIMARY,
                FontSize::Body,
                UiMsg::StorageLeaseBegin,
            );
            b.button(
                RectI16::new(412, BODY_Y + 124, 178, 48),
                "ADVANCE",
                BG_CARD,
                ACCENT_CYAN,
                1,
                TEXT_PRIMARY,
                FontSize::Body,
                UiMsg::StorageLeaseAdvance,
            );
            b.button(
                RectI16::new(600, BODY_Y + 124, 180, 48),
                "RETURN LIVE",
                if phase.is_live() {
                    BG_CARD_ACTIVE
                } else {
                    BG_CARD
                },
                ACCENT_GREEN,
                if phase.is_live() { 2 } else { 1 },
                TEXT_PRIMARY,
                FontSize::Body,
                UiMsg::StorageLeaseReturnLive,
            );

            // Row 3: LaunchMode toggle pill (y = BODY_Y + 184..232)
            let is_excl = snap.launch_mode.is_exclusive();
            b.button(
                RectI16::new(224, BODY_Y + 184, 320, 48),
                format!("LAUNCH: {}", snap.launch_mode.label()),
                BG_CARD_ACTIVE,
                if is_excl { ACCENT_AMBER } else { ACCENT_BLUE },
                2,
                TEXT_PRIMARY,
                FontSize::Body,
                UiMsg::ToggleLaunchMode,
            );
            b.label(
                RectI16::new(554, BODY_Y + 198, 226, 20),
                if is_excl {
                    "STOCK .PRJ 1-SCENE MODE"
                } else {
                    "16 RACKS SIMULTANEOUS"
                },
                TEXT_SECONDARY,
                FontSize::Badge,
            );

            // Row 4: Pioneer stock .prj import / export buttons (y = BODY_Y + 244..292)
            b.button(
                RectI16::new(224, BODY_Y + 244, 272, 48),
                "IMPORT .PRJ",
                BG_CARD,
                ACCENT_BLUE,
                1,
                TEXT_PRIMARY,
                FontSize::Body,
                UiMsg::RequestPrjImport,
            );
            b.button(
                RectI16::new(508, BODY_Y + 244, 272, 48),
                "EXPORT .PRJ",
                BG_CARD,
                ACCENT_CYAN,
                1,
                TEXT_PRIMARY,
                FontSize::Body,
                UiMsg::RequestPrjExport,
            );

            // Row 5: last_prj_report summary strip (y = BODY_Y + 304..348)
            let report_card = RectI16::new(224, BODY_Y + 304, 556, 44);
            b.fill(report_card, BG_CARD);
            b.stroke(report_card, BORDER_SUBTLE, 1);
            let (report_text, report_color) = match snap.last_prj_report {
                Some(ref rep) => {
                    let color = if rep.is_lossless() {
                        ACCENT_GREEN
                    } else {
                        ACCENT_AMBER
                    };
                    (
                        format!(
                            "PRJ REPORT: {} SCENES · {} TRK · {} WARN",
                            rep.exported_scenes,
                            rep.exported_tracks,
                            rep.warnings.len()
                        ),
                        color,
                    )
                }
                None => (
                    "PRJ REPORT: NONE · READY FOR .PRJ IMPORT/EXPORT".to_owned(),
                    TEXT_SECONDARY,
                ),
            };
            b.label(
                RectI16::new(234, BODY_Y + 316, 536, 20),
                report_text,
                report_color,
                FontSize::Badge,
            );
        }
        UtilityTab::PluginsClap => {
            b.label(
                RectI16::new(224, BODY_Y + 62, 540, 20),
                format!(
                    "ARMHF CLAP 1.2 HOST · {} REGISTERED PLUGINS",
                    snap.clap_catalog.len()
                ),
                TEXT_PRIMARY,
                FontSize::Body,
            );
            b.label(
                RectI16::new(224, BODY_Y + 90, 540, 18),
                "SHARED PLUGINS/ FOLDER · 128 MIB QUARANTINE BUDGET",
                TEXT_SECONDARY,
                FontSize::Badge,
            );
            b.button(
                RectI16::new(224, BODY_Y + 122, 240, 44),
                "RESCAN PLUGINS",
                BG_CARD,
                ACCENT_BLUE,
                1,
                TEXT_PRIMARY,
                FontSize::Body,
                UiMsg::NoOp,
            );
            for (idx, desc) in snap.clap_catalog.iter().take(4).enumerate() {
                let y = BODY_Y + 178 + (idx as i16) * 42;
                let row = RectI16::new(224, y, 556, 36);
                b.fill(row, BG_CARD);
                b.stroke(
                    row,
                    if desc.abi_verified {
                        BORDER_SUBTLE
                    } else {
                        ACCENT_AMBER
                    },
                    1,
                );
                let kind = clap_kind_badge(Some(desc.kind));
                let status = if desc.abi_verified {
                    "ABI OK"
                } else {
                    "UNVERIFIED"
                };
                b.label(
                    RectI16::new(234, y + 8, 536, 20),
                    format!("{} · {} · {kind} · {status}", desc.name, desc.vendor),
                    TEXT_PRIMARY,
                    FontSize::Badge,
                );
            }
        }
        UtilityTab::SystemPower => {
            b.label(
                RectI16::new(224, BODY_Y + 54, 556, 20),
                "SP16:LIVE V3 · MAINLINE LINUX 6.12 LTS",
                TEXT_PRIMARY,
                FontSize::Body,
            );
            b.label(
                RectI16::new(224, BODY_Y + 78, 556, 18),
                "BOOT-CONTRACT V0.2 · ZERO-FLASH · H-05 SAFE",
                ACCENT_GREEN,
                FontSize::Badge,
            );

            // Power action row (y = BODY_Y + 104..152, h = 48)
            b.button(
                RectI16::new(224, BODY_Y + 104, 216, 48),
                "RETURN TO SP16BOOT",
                BG_CARD_ACTIVE,
                ACCENT_BLUE,
                2,
                TEXT_PRIMARY,
                FontSize::Badge,
                UiMsg::PowerReturnToBootmenu,
            );
            b.button(
                RectI16::new(448, BODY_Y + 104, 176, 48),
                "SAFE POWER OFF",
                BG_CARD,
                ACCENT_RED,
                2,
                ACCENT_RED,
                FontSize::Badge,
                UiMsg::PowerSafeOff,
            );
            b.button(
                RectI16::new(632, BODY_Y + 104, 148, 48),
                "POWER SHEET",
                BG_CARD,
                BORDER_STRONG,
                1,
                TEXT_PRIMARY,
                FontSize::Badge,
                UiMsg::OpenPowerSheet,
            );

            // Prophet-6 Calibration Wizard Card (WF-18, RED-01, ERR-11; y = BODY_Y + 166..350)
            let p6 = snap.prophet6;
            let cal = p6.calibration;
            let (cal_status, cal_accent) = if cal.calibrated && cal.inverted_polarity_ok {
                ("P6 CAL: PASS", ACCENT_GREEN)
            } else if cal.last_run_epoch == 0 {
                ("P6 CAL: READY", ACCENT_CYAN)
            } else {
                ("P6 CAL: UNCAL", ACCENT_RED)
            };

            let cal_card = RectI16::new(224, BODY_Y + 166, 556, 184);
            b.fill(cal_card, BG_CARD);
            b.stroke(cal_card, cal_accent, 2);
            b.fill(RectI16::new(226, BODY_Y + 168, 6, 180), cal_accent);

            b.label(
                RectI16::new(240, BODY_Y + 174, 310, 22),
                "PROPHET-6 CAL WIZARD",
                TEXT_PRIMARY,
                FontSize::Body,
            );
            let status_pill = RectI16::new(558, BODY_Y + 172, 210, 26);
            b.fill(
                status_pill,
                if cal.calibrated {
                    BG_CARD_ACTIVE
                } else {
                    BG_PANEL
                },
            );
            b.stroke(status_pill, cal_accent, 1);
            b.label(
                RectI16::new(566, BODY_Y + 177, 194, 18),
                cal_status,
                cal_accent,
                FontSize::Badge,
            );

            let corr = if cal.signed_correlation.is_finite() {
                cal.signed_correlation
            } else {
                0.0
            };

            // Telemetry row 1: LAG + CORR (y = BODY_Y + 206..242)
            let lag_box = RectI16::new(240, BODY_Y + 206, 258, 36);
            b.fill(lag_box, BG_PANEL);
            b.stroke(lag_box, BORDER_SUBTLE, 1);
            b.label(
                RectI16::new(250, BODY_Y + 214, 238, 20),
                format!("LAG: {} SMP", cal.measured_lag_samples),
                TEXT_PRIMARY,
                FontSize::Body,
            );

            let corr_box = RectI16::new(508, BODY_Y + 206, 260, 36);
            b.fill(corr_box, BG_PANEL);
            b.stroke(corr_box, BORDER_SUBTLE, 1);
            b.label(
                RectI16::new(518, BODY_Y + 214, 240, 20),
                format!("CORR: {corr:.2}"),
                if cal.calibrated {
                    ACCENT_GREEN
                } else if cal.last_run_epoch > 0 {
                    ACCENT_RED
                } else {
                    TEXT_SECONDARY
                },
                FontSize::Body,
            );

            // Telemetry row 2: 180 DEG INV + PIN 133: 0 (LOCKED) (y = BODY_Y + 250..286)
            let (inv_text, inv_color) = if cal.inverted_polarity_ok {
                ("180 DEG INV: OK", ACCENT_GREEN)
            } else if cal.last_run_epoch == 0 {
                ("180 DEG INV: PENDING", TEXT_SECONDARY)
            } else {
                ("180 DEG INV: FAULT", ACCENT_RED)
            };
            let inv_box = RectI16::new(240, BODY_Y + 250, 258, 36);
            b.fill(inv_box, BG_PANEL);
            b.stroke(inv_box, BORDER_SUBTLE, 1);
            b.label(
                RectI16::new(250, BODY_Y + 259, 238, 18),
                inv_text,
                inv_color,
                FontSize::Badge,
            );

            let (pin_text, pin_color) = if p6.pin133_locked_zero {
                ("PIN 133: 0 (LOCKED)", ACCENT_GREEN)
            } else {
                ("PIN 133: FAULT", ACCENT_RED)
            };
            let pin_box = RectI16::new(508, BODY_Y + 250, 260, 36);
            b.fill(pin_box, BG_PANEL);
            b.stroke(pin_box, BORDER_SUBTLE, 1);
            b.label(
                RectI16::new(518, BODY_Y + 259, 240, 18),
                pin_text,
                pin_color,
                FontSize::Badge,
            );

            // Action row: [RUN PING CAL] button (y = BODY_Y + 294..342, h = 48)
            b.button(
                RectI16::new(240, BODY_Y + 294, 258, 48),
                "RUN PING CAL",
                BG_CARD_ACTIVE,
                ACCENT_CYAN,
                2,
                TEXT_PRIMARY,
                FontSize::Body,
                UiMsg::RunProphet6Calibration {
                    lag_samples: DEFAULT_PROPHET6_LAG_SAMPLES,
                    signed_corr: -0.98,
                    polarity_ok: true,
                },
            );
            b.label(
                RectI16::new(508, BODY_Y + 308, 260, 20),
                "SIGNED CORR · NO ABS() · RED-01",
                TEXT_SECONDARY,
                FontSize::Badge,
            );
        }
    }
}

/// Screen 10: Fullscreen 5-Point `DSX1128` Touch Calibration (`0..800 x 0..480`, header suppressed per `INV-V3-05`).
fn render_touch_cal_fullscreen(b: &mut PlanBuilder, snap: &AppSnapshot) {
    b.fill(RectI16::FULL_SCREEN, BG_CANVAS);

    if let Some(cal) = snap.touch_cal {
        if cal.is_capturing() {
            b.label(
                RectI16::new(140, 24, 520, 26),
                "5-POINT TOUCH CALIBRATION",
                TEXT_PRIMARY,
                FontSize::Value,
            );
            b.label(
                RectI16::new(140, 196, 520, 24),
                format!("TOUCH CROSSHAIR {} OF 5", cal.step + 1),
                TEXT_SECONDARY,
                FontSize::Body,
            );
            if cal.last_error.is_some() {
                b.fill(RectI16::new(160, 232, 480, 32), BG_CARD);
                b.stroke(RectI16::new(160, 232, 480, 32), ACCENT_RED, 2);
                b.label(
                    RectI16::new(172, 238, 456, 20),
                    "INVALID / SINGULAR MATRIX — RETRY POINT 1",
                    ACCENT_RED,
                    FontSize::Badge,
                );
            }
            let (tx, ty) = cal.current_target().unwrap_or((400, 240));
            b.crosshair(tx as i16, ty as i16, 18, ACCENT_CYAN);
            b.stroke(
                RectI16::new((tx as i16) - 22, (ty as i16) - 22, 44, 44),
                ACCENT_AMBER,
                2,
            );

            b.button(
                RectI16::new(320, 412, 160, 48),
                "CANCEL",
                BG_CARD,
                BORDER_STRONG,
                1,
                TEXT_PRIMARY,
                FontSize::Body,
                UiMsg::AbortTouchCal,
            );
            return;
        }

        b.label(
            RectI16::new(120, 24, 560, 26),
            "TOUCH CALIBRATION SOLVED — TEST & SAVE",
            ACCENT_GREEN,
            FontSize::Value,
        );
        b.label(
            RectI16::new(120, 58, 560, 22),
            "TAP SCREEN TO VERIFY CROSSHAIR ACCURACY",
            TEXT_SECONDARY,
            FontSize::Body,
        );

        b.crosshair(400, 220, 16, BORDER_STRONG);
        if let Some(pt) = cal.test_point {
            b.crosshair(pt.x as i16, pt.y as i16, 18, ACCENT_GREEN);
            b.label(
                RectI16::new(300, 340, 200, 22),
                format!("TEST: ({}, {})", pt.x, pt.y),
                ACCENT_GREEN,
                FontSize::Body,
            );
        }

        b.button(
            RectI16::new(110, 396, 160, 52),
            "SAVE",
            BG_CARD_ACTIVE,
            ACCENT_GREEN,
            2,
            ACCENT_GREEN,
            FontSize::Body,
            UiMsg::SaveTouchCal,
        );
        b.button(
            RectI16::new(294, 396, 212, 52),
            "RESET DEFAULT",
            BG_CARD,
            ACCENT_AMBER,
            2,
            TEXT_PRIMARY,
            FontSize::Body,
            UiMsg::ResetTouchCalDefault,
        );
        b.button(
            RectI16::new(530, 396, 160, 52),
            "CANCEL",
            BG_CARD,
            BORDER_STRONG,
            1,
            TEXT_PRIMARY,
            FontSize::Body,
            UiMsg::AbortTouchCal,
        );
    } else {
        b.label(
            RectI16::new(200, 200, 400, 24),
            "TOUCH CALIBRATION INACTIVE",
            TEXT_PRIMARY,
            FontSize::Body,
        );
        b.button(
            RectI16::new(320, 400, 160, 48),
            "CANCEL",
            BG_CARD,
            BORDER_STRONG,
            1,
            TEXT_PRIMARY,
            FontSize::Body,
            UiMsg::AbortTouchCal,
        );
    }
}

/// Power / Exit Sheet Modal Overlay anchored strictly inside Body (`y = 52..415`)
/// so the Persistent `52 px` Global Header remains 100% visible (`WF-01`, `INV-V3-05`).
fn render_power_sheet_modal(b: &mut PlanBuilder) {
    let body_rect = RectI16::new(0, BODY_Y, SCREEN_W, BODY_H);
    b.fill(body_rect, BG_MODAL_SCRIM);
    b.add_target(body_rect, UiMsg::NoOp);

    let dialog = RectI16::new(190, BODY_Y + 32, 420, 300);
    b.fill(dialog, BG_MODAL);
    b.stroke(dialog, ACCENT_AMBER, 2);

    b.label(
        RectI16::new(210, BODY_Y + 48, 380, 26),
        "POWER & SP16BOOT EXIT",
        TEXT_PRIMARY,
        FontSize::Value,
    );
    b.label(
        RectI16::new(210, BODY_Y + 76, 380, 18),
        "HARD MUTE -> RED-09 ALSA -> SYNC -> EXIT",
        TEXT_SECONDARY,
        FontSize::Badge,
    );

    b.button(
        RectI16::new(220, BODY_Y + 106, 360, 56),
        "SAVE & POWER OFF",
        BG_CARD,
        ACCENT_RED,
        2,
        ACCENT_RED,
        FontSize::Body,
        UiMsg::PowerSafeOff,
    );
    b.button(
        RectI16::new(220, BODY_Y + 174, 360, 56),
        "RETURN TO SP16BOOT",
        BG_CARD_ACTIVE,
        ACCENT_BLUE,
        2,
        TEXT_PRIMARY,
        FontSize::Body,
        UiMsg::PowerReturnToBootmenu,
    );
    b.button(
        RectI16::new(220, BODY_Y + 242, 360, 56),
        "CANCEL",
        BG_CARD,
        BORDER_STRONG,
        1,
        TEXT_PRIMARY,
        FontSize::Body,
        UiMsg::PowerCancel,
    );
}

/// 1-Hand Context Action Sheet Modal (`SHIFT + SelectorPush`, `WF-17`),
/// anchored strictly inside Body (`y = 52..415`) with `>= 44 x 40 px` non-overlapping buttons.
fn render_context_sheet_modal(b: &mut PlanBuilder, snap: &AppSnapshot) {
    let body_rect = RectI16::new(0, BODY_Y, SCREEN_W, BODY_H);
    b.fill(body_rect, BG_MODAL_SCRIM);
    b.add_target(body_rect, UiMsg::NoOp);

    let dialog = RectI16::new(110, BODY_Y + 18, 580, 328);
    b.fill(dialog, BG_MODAL);
    b.stroke(dialog, ACCENT_CYAN, 2);

    let r_num = snap.focus.focused_rack.get() + 1;
    let t_num = snap.focus.selected_track.get() + 1;
    b.label(
        RectI16::new(128, BODY_Y + 30, 420, 24),
        format!("CONTEXT ACTIONS · R{r_num:02}·T{t_num:02}"),
        TEXT_PRIMARY,
        FontSize::Value,
    );
    b.label(
        RectI16::new(128, BODY_Y + 58, 420, 18),
        if snap.context_sheet.clipboard_track.is_some() {
            "CLIPBOARD READY · 1-HAND UNDOABLE"
        } else {
            "CLIPBOARD EMPTY · 1-HAND UNDOABLE"
        },
        TEXT_SECONDARY,
        FontSize::Badge,
    );
    b.button(
        RectI16::new(564, BODY_Y + 30, 110, 44),
        "CLOSE",
        BG_CARD,
        BORDER_STRONG,
        1,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::CloseContextSheet,
    );

    let items: [(ContextAction, &str, ColorRgba8); 6] = [
        (ContextAction::CopyTrack, "COPY TRACK", ACCENT_BLUE),
        (ContextAction::PasteTrack, "PASTE TRACK", ACCENT_GREEN),
        (ContextAction::ClearTrack, "CLEAR TRACK", ACCENT_RED),
        (ContextAction::DuplicateRack, "DUP RACK", ACCENT_AMBER),
        (ContextAction::ClearPattern, "CLEAR PAT", ACCENT_RED),
        (ContextAction::AssignProphet6, "ASSIGN P6 AFS", ACCENT_CYAN),
    ];

    for (idx, &(action, label, accent)) in items.iter().enumerate() {
        let col = (idx % 2) as i16;
        let row = (idx / 2) as i16;
        let x = 128 + col * 280;
        let y = BODY_Y + 90 + row * 78;
        let selected = idx == snap.context_sheet.selected;
        let dimmed =
            action == ContextAction::PasteTrack && snap.context_sheet.clipboard_track.is_none();
        b.button(
            RectI16::new(x, y, 264, 64),
            label,
            if selected { BG_CARD_ACTIVE } else { BG_CARD },
            if selected {
                accent
            } else if dimmed {
                BORDER_SUBTLE
            } else {
                BORDER_STRONG
            },
            if selected { 2 } else { 1 },
            if dimmed { TEXT_MUTED } else { TEXT_PRIMARY },
            FontSize::Body,
            UiMsg::ExecuteContextAction(action),
        );
    }
}

/// Non-blocking visual toast banner anchored at `y = 56` (`480 x 40 px`, dismissed via
/// `UiMsg::ClearToast` timer or subsequent navigation without blocking underlying body hitboxes).
fn render_toast_banner(b: &mut PlanBuilder, message: &str) {
    let rect = RectI16::new(160, BODY_Y + 4, 480, 40);
    b.fill(rect, BG_MODAL);
    b.stroke(rect, ACCENT_AMBER, 2);
    b.label(
        RectI16::new(rect.x + 8, rect.y + 8, rect.w.saturating_sub(16), 24),
        message,
        TEXT_PRIMARY,
        FontSize::Body,
    );
}

/// Generates hardware-safe `LampFrame` strictly clamped to `<= 74` RGB and dimmer `1..=4`.
fn build_lamp_frame(snap: &AppSnapshot) -> LampFrame {
    let mut frame = LampFrame::new();
    frame.dimmer = snap.config.led_dimmer;
    frame.hard_mute = matches!(
        snap.pending_exit,
        Some(ExitRequest::ReturnToBootmenu | ExitRequest::SafePowerOff)
    );
    frame.standby_req = matches!(snap.pending_exit, Some(ExitRequest::SafePowerOff));

    let focused_r = snap.focus.focused_rack.index();
    let sel_t = snap.focus.selected_track.index();
    let rack = &snap.racks[focused_r];

    for (idx, pad_rgb) in frame.pads_rgb.iter_mut().enumerate() {
        if snap.active_screen == ScreenId::SampleBrowser {
            let is_target = idx == snap.sample_browser.target.track.index();
            let dim_shift = if is_target { 0 } else { 2 };
            *pad_rgb = swatch_to_led(theme::rack_color(idx), dim_shift);
        } else if snap.rack_layer_view {
            let r_id = RackId::clamped(idx as u8);
            let r = &snap.racks[idx];
            if snap.arm_mute_latch.is_rack_staged(r_id) {
                *pad_rgb = [SPI_LED_RGB_MAX, 48, 0];
            } else if r.mute {
                *pad_rgb = [48, 0, 0];
            } else if r.solo {
                *pad_rgb = [SPI_LED_RGB_MAX, 52, 0];
            } else {
                let dim_shift = if idx == focused_r { 0 } else { 2 };
                *pad_rgb = swatch_to_led(theme::rack_color(idx), dim_shift);
            }
        } else {
            let t_id = TrackId::clamped(idx as u8);
            let t = &rack.tracks[idx];
            if snap
                .arm_mute_latch
                .is_track_staged(snap.focus.focused_rack, t_id)
            {
                *pad_rgb = [SPI_LED_RGB_MAX, 48, 0];
            } else if t.mute {
                *pad_rgb = if idx == sel_t {
                    [SPI_LED_RGB_MAX, 0, 0]
                } else {
                    [36, 0, 0]
                };
            } else if t.solo {
                *pad_rgb = [SPI_LED_RGB_MAX, 52, 0];
            } else {
                let dim_shift = if idx == sel_t { 0 } else { 2 };
                *pad_rgb = swatch_to_led(theme::rack_color(idx), dim_shift);
            }
        }
    }

    // Step LEDs reflect active pattern, queued pattern, & transport status
    let pat = rack.active_pattern as usize;
    let queued = rack.queued_pattern.map(|p| p as usize);
    for (step, step_rgb) in frame.step_rgb.iter_mut().enumerate() {
        if queued == Some(step) {
            *step_rgb = [SPI_LED_RGB_MAX, 48, 0];
        } else if step == pat {
            *step_rgb = if snap.playing {
                [0, SPI_LED_RGB_MAX, 18]
            } else {
                [18, 42, SPI_LED_RGB_MAX]
            };
        } else if step % 4 == 0 {
            *step_rgb = [12, 12, 16];
        }
    }

    if snap.playing {
        frame.button_leds |= 1 << 0;
    }
    if snap.rack_layer_view {
        frame.button_leds |= 1 << 1;
    }
    if snap.focus.pads_silent {
        frame.button_leds |= 1 << 2;
    }
    if snap.arm_mute_latch.armed {
        frame.button_leds |= 1 << 3;
    }
    if snap.fx_picker.open {
        frame.button_leds |= 1 << 4;
    }
    if snap.power_sheet_open {
        frame.button_leds |= 1 << 5;
    }

    frame
}
