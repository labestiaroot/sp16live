//! Pixel-perfect `sixteen-ui` 19-Channel Simultaneous Split-Screen Studio Console Mixer (`view/mixer.rs`).
//!
//! ZERO 8-channel (1-8 / 9-16) paging! ALL 19 strips render simultaneously across 800 px:
//! - 16 simultaneous channel strips (`x = 4..674`, `40 px` wide, `42 px` pitch)
//! - 3 full-height Global Bus strips on the right (`S-A`, `S-B`, `MST`, `x = 680..796`)
//! - Powered by `DrawCmd::ConsoleFader`, `DrawCmd::LedMeter` (dual stereo emerald/amber/red
//!   with crisp white peak-hold ticks), and `DrawCmd::MiniRingKnob` (`S` / `P` circular dials).

use sp16_core::{RackId, ScreenId, TrackId, RACK_COUNT, TRACK_COUNT};
use sp16_model::{AppSnapshot, MixerLevel, OutputRoute, Prophet6Owner};

use crate::msg::{DragKind, GlobalBusId, MixerViewMode, UiState};
use crate::theme::{
    rack_color, rack_color_dim, with_alpha, ACCENT_AMBER, ACCENT_BLUE, ACCENT_GREEN, ACCENT_RED,
    BG_CANVAS, BG_GRAPH, BORDER_HAIRLINE, BORDER_STRONG, DSP_COPPER, GRID_LINE, SURFACE_1,
    SURFACE_2, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
};
use crate::view::{PlanBuilder, TelemetrySnapshot, BODY_Y};
use crate::{RectI16, UiMsg, UiTextAlign, UiTextStyle, SCREEN_W};

const STRIP_W: u16 = 40;
const STRIP_PITCH: i16 = 42;
const STRIPS_START_X: i16 = 4;
const TOOLBAR_X: i16 = 6;
const TOOLBAR_GAP: i16 = 4;
const TOOLBAR_PILL_W: u16 = 95;

fn short_db_str(linear: f32) -> String {
    if !linear.is_finite() || linear <= 0.001 {
        return "-INF".to_owned();
    }
    let db = 20.0 * linear.log10();
    if db.abs() < 0.05 {
        "0.0".to_owned()
    } else if db > 0.0 {
        format!("+{db:.1}")
    } else if db <= -10.0 {
        format!("{db:.0}")
    } else {
        format!("{db:.1}")
    }
}

pub(crate) fn render_mixer_body(
    b: &mut PlanBuilder,
    snap: &AppSnapshot,
    telemetry: &TelemetrySnapshot,
    ui: &UiState,
) {
    let focused_r_id = match snap.mixer_level {
        MixerLevel::RackTracks(r) => r,
        MixerLevel::Racks1To16 => snap.focus.focused_rack,
    };
    let focused_r = focused_r_id.index();
    let sel_t_id = snap.focus.selected_track;
    let sel_t = sel_t_id.index();

    if !snap.arm_mute_latch.armed
        && matches!(ui.mixer_mode, MixerViewMode::Afs | MixerViewMode::AFS)
    {
        render_mixer_afs_panel(b, snap, focused_r_id, sel_t_id, BODY_Y + 4, 340);
        b.add_compact_target(
            RectI16::new(8, BODY_Y + 334, 80, 14),
            UiMsg::SetMixerViewMode(MixerViewMode::Racks),
        );
        b.add_compact_target(
            RectI16::new(94, BODY_Y + 334, 80, 14),
            UiMsg::SetMixerViewMode(MixerViewMode::Tracks),
        );
        b.add_compact_target(
            RectI16::new(180, BODY_Y + 334, 80, 14),
            UiMsg::SetMixerViewMode(MixerViewMode::Split),
        );
        return;
    }

    // -----------------------------------------------------------------------
    // Calm Matte Console Sub-Bar (y = 52..96, h = 44 px) — ZERO rainbow borders!
    // -----------------------------------------------------------------------
    b.fill(RectI16::new(0, BODY_Y, SCREEN_W, 44), BG_CANVAS);
    b.fill(RectI16::new(0, BODY_Y + 43, SCREEN_W, 1), BORDER_HAIRLINE);

    if snap.arm_mute_latch.armed {
        let staged_r = snap.arm_mute_latch.staged_rack_toggle_mask.count_ones();
        let staged_t: u32 = snap
            .arm_mute_latch
            .staged_track_toggle_masks
            .iter()
            .map(|m| m.count_ones())
            .sum();
        let banner = RectI16::new(4, BODY_Y + 2, 342, 40);
        b.fill_rounded(banner, 4, SURFACE_2);
        b.stroke_rounded(banner, 4, 1, ACCENT_AMBER);
        b.styled_text(
            RectI16::new(12, BODY_Y + 12, 326, 20),
            format!("ARM MUTE · R:{staged_r} T:{staged_t} · TAP [M]"),
            UiTextStyle::BodyStrong,
            UiTextAlign::Left,
            ACCENT_AMBER,
        );
        b.semantic_button(
            RectI16::new(350, BODY_Y + 2, 88, 40),
            format!("T{:02} [M]", sel_t + 1),
            true,
            ACCENT_AMBER,
            UiMsg::ToggleTrackMute(sel_t_id),
        );
        let next_mode = match ui.mixer_mode {
            MixerViewMode::Split => MixerViewMode::Racks,
            MixerViewMode::Racks => MixerViewMode::Tracks,
            MixerViewMode::Tracks | MixerViewMode::Afs | MixerViewMode::AFS => MixerViewMode::Split,
        };
        b.matte_button(
            RectI16::new(442, BODY_Y + 2, 108, 40),
            match ui.mixer_mode {
                MixerViewMode::Split => "SPLIT",
                MixerViewMode::Racks => "RACKS",
                MixerViewMode::Tracks => "TRACKS",
                MixerViewMode::Afs | MixerViewMode::AFS => "AFS",
            },
            true,
            UiMsg::SetMixerViewMode(next_mode),
        );
        b.semantic_button(
            RectI16::new(554, BODY_Y + 2, 118, 40),
            "COMMIT",
            true,
            ACCENT_GREEN,
            UiMsg::ArmMuteCommit,
        );
        b.matte_button(
            RectI16::new(676, BODY_Y + 2, 120, 40),
            "CANCEL",
            false,
            UiMsg::ArmMuteCancel,
        );
    } else {
        let mut x = TOOLBAR_X;
        let mut pill = |b: &mut PlanBuilder, label: String, active: bool, action: UiMsg| {
            mixer_toolbar_pill(b, x, label, active, action);
            x += TOOLBAR_PILL_W as i16 + TOOLBAR_GAP;
        };
        pill(
            b,
            "RACKS".to_owned(),
            ui.mixer_mode == MixerViewMode::Racks,
            UiMsg::SetMixerViewMode(MixerViewMode::Racks),
        );
        pill(
            b,
            "TRACKS".to_owned(),
            ui.mixer_mode == MixerViewMode::Tracks,
            UiMsg::SetMixerViewMode(MixerViewMode::Tracks),
        );
        pill(
            b,
            "SPLIT".to_owned(),
            ui.mixer_mode == MixerViewMode::Split,
            UiMsg::SetMixerViewMode(MixerViewMode::Split),
        );
        pill(
            b,
            "ARM MUTE".to_owned(),
            snap.arm_mute_latch.armed,
            UiMsg::ToggleArmMuteLatch,
        );
        pill(
            b,
            format!("SND A: {}", if snap.send_a_post { "POST" } else { "PRE" }),
            snap.send_a_post,
            UiMsg::ToggleSendAPost,
        );
        pill(
            b,
            format!("SND B: {}", if snap.send_b_post { "POST" } else { "PRE" }),
            snap.send_b_post,
            UiMsg::ToggleSendBPost,
        );
        pill(
            b,
            "AFS".to_owned(),
            matches!(ui.mixer_mode, MixerViewMode::Afs | MixerViewMode::AFS),
            UiMsg::SetMixerViewMode(MixerViewMode::Afs),
        );
        pill(b, "CLR".to_owned(), false, UiMsg::ClearMixerSoloMute);
    }

    // -----------------------------------------------------------------------
    // 16 Simultaneous Channel Strips (x = 4..674) + Full-Height Global Buses (x = 680..796)
    // -----------------------------------------------------------------------
    let strips_top_y = BODY_Y + 38; // 108
    let total_h: u16 = 306; // 108..414

    match ui.mixer_mode {
        MixerViewMode::Split => {
            // Top Half: ALL 16 Tracks (T01..T16) of focused Rack simultaneously (Tracks on TOP)
            let half_h: u16 = 155;
            for t in 0..TRACK_COUNT {
                render_track_strip_compact(
                    b,
                    snap,
                    telemetry,
                    focused_r_id,
                    t,
                    sel_t,
                    strips_top_y,
                    half_h,
                );
            }
            // Crisp matte divider between Tracks top half and Racks bottom half
            let div_y = strips_top_y + half_h as i16 + 2;
            b.fill(RectI16::new(4, div_y, 670, 1), BORDER_STRONG);
            // Bottom Half: ALL 16 Racks (R01..R16) simultaneously (Racks on BOTTOM)
            let bot_y = div_y + 3;
            for r in 0..RACK_COUNT {
                render_rack_strip_compact(b, snap, telemetry, r, focused_r, bot_y, half_h);
            }
        }
        MixerViewMode::Racks => {
            // Full-height 16 Racks simultaneously (`core-mixer-racks.png`)
            for r in 0..RACK_COUNT {
                render_rack_strip_full(b, snap, telemetry, r, focused_r, strips_top_y, total_h);
            }
        }
        MixerViewMode::Tracks => {
            // Full-height 16 Tracks simultaneously (`core-mixer-tracks.png`)
            for t in 0..TRACK_COUNT {
                render_track_strip_full(
                    b,
                    snap,
                    telemetry,
                    focused_r_id,
                    t,
                    sel_t,
                    strips_top_y,
                    total_h,
                );
            }
        }
        MixerViewMode::Afs | MixerViewMode::AFS => {
            render_mixer_afs_panel(b, snap, focused_r_id, sel_t_id, strips_top_y, total_h);
        }
    }

    // Crisp vertical separator between 16 strips and 3 Global Bus strips
    b.fill(RectI16::new(676, strips_top_y, 1, total_h), BORDER_STRONG);

    // Full-Height Send A, Send B, Master Strips (x = 680..796, y = 98..414)
    let sa_peak = if telemetry.send_a_vu > 0 {
        telemetry.send_a_vu.saturating_add(3).min(100)
    } else {
        0
    };
    let sb_peak = if telemetry.send_b_vu > 0 {
        telemetry.send_b_vu.saturating_add(3).min(100)
    } else {
        0
    };
    render_global_bus_strip(
        b,
        680,
        strips_top_y,
        36,
        total_h,
        "SND A",
        snap.send_a_vol,
        telemetry.send_a_vu,
        telemetry.send_a_vu_r,
        sa_peak,
        GlobalBusId::SendA,
    );
    render_global_bus_strip(
        b,
        719,
        strips_top_y,
        36,
        total_h,
        "SND B",
        snap.send_b_vol,
        telemetry.send_b_vu,
        telemetry.send_b_vu_r,
        sb_peak,
        GlobalBusId::SendB,
    );
    render_global_bus_strip(
        b,
        758,
        strips_top_y,
        38,
        total_h,
        "MST",
        snap.master_vol,
        telemetry.master_vu,
        telemetry.master_vu_r,
        telemetry.master_peak_hold,
        GlobalBusId::Master,
    );
}

fn mixer_toolbar_pill(
    b: &mut PlanBuilder,
    x: i16,
    label: impl Into<String>,
    active: bool,
    action: UiMsg,
) {
    let rect = RectI16::new(x, BODY_Y + 4, TOOLBAR_PILL_W, 30);
    b.fill(rect, SURFACE_1);
    b.stroke_rounded(rect, 0, 1, BORDER_HAIRLINE);
    if active {
        b.fill(RectI16::new(rect.x, rect.y, rect.w, 2), ACCENT_BLUE);
    }
    let text_rect = RectI16::new(
        rect.x + 6,
        rect.y + 6,
        rect.w.saturating_sub(12),
        rect.h.saturating_sub(12),
    );
    b.styled_text(
        text_rect,
        label,
        UiTextStyle::Caption,
        UiTextAlign::Center,
        if active { TEXT_PRIMARY } else { TEXT_SECONDARY },
    );
    b.add_compact_target(rect, action.clone());
    b.add_target(RectI16::new(x, BODY_Y + 2, TOOLBAR_PILL_W, 40), action);
}

fn render_strip_frame(b: &mut PlanBuilder, rect: RectI16, selected: bool, staged: bool) {
    b.fill_rounded(rect, 2, if selected { sel_strip_bg() } else { BG_GRAPH });
    let border = if staged {
        ACCENT_AMBER
    } else if selected {
        ACCENT_BLUE
    } else {
        GRID_LINE
    };
    let stroke = if staged { 2 } else { 1 };
    b.stroke_rounded(rect, 2, stroke, border);
}

#[inline]
const fn sel_strip_bg() -> crate::ColorRgba8 {
    // Stronger matte charcoal + cobalt focus wash for unmistakable selected strip contrast
    crate::ColorRgba8::rgb(27, 43, 66)
}

fn db_text_color(vol: f32, active: bool, selected: bool) -> crate::ColorRgba8 {
    if !active || vol <= 0.001 {
        TEXT_MUTED
    } else if vol > 1.02 {
        ACCENT_AMBER
    } else if selected {
        TEXT_PRIMARY
    } else {
        TEXT_SECONDARY
    }
}

fn draw_strip_status_accent(
    b: &mut PlanBuilder,
    x: i16,
    y: i16,
    w: u16,
    muted: bool,
    soloed: bool,
    staged: bool,
) {
    if staged {
        b.fill(RectI16::new(x + 3, y, w - 6, 2), ACCENT_AMBER);
    } else if muted {
        b.fill(RectI16::new(x + 3, y, w - 6, 2), ACCENT_RED);
    } else if soloed {
        b.fill(RectI16::new(x + 3, y, w - 6, 2), ACCENT_AMBER);
    }
}

/// Renders one half-height Rack strip inside the Bottom Half of Split Mixer (`40 x 155 px`).
fn render_rack_strip_compact(
    b: &mut PlanBuilder,
    snap: &AppSnapshot,
    telemetry: &TelemetrySnapshot,
    r_idx: usize,
    focused_r: usize,
    y: i16,
    h: u16,
) {
    let r_id = RackId::clamped(r_idx as u8);
    let rack = &snap.racks[r_idx];
    let rc = rack_color(r_idx);
    let rc_dim = rack_color_dim(r_idx);
    let x = STRIPS_START_X + (r_idx as i16) * STRIP_PITCH;
    let rect = RectI16::new(x, y, STRIP_W, h);
    let is_foc = r_idx == focused_r;
    let is_zc = telemetry.is_rack_zero_cost(r_idx);
    let staged = snap.arm_mute_latch.armed && snap.arm_mute_latch.is_rack_staged(r_id);
    let has_content = rack.tracks.iter().any(|t| t.sample_id.is_some());

    render_strip_frame(b, rect, is_foc, staged);
    draw_strip_status_accent(b, x, y + 2, STRIP_W, rack.mute, rack.solo, staged);

    let fader_top = if is_zc {
        b.styled_text(
            RectI16::new(x + 1, y + 3, STRIP_W - 2, 13),
            "ZC",
            UiTextStyle::Badge,
            UiTextAlign::Center,
            ACCENT_AMBER,
        );
        y + 16
    } else {
        b.styled_text(
            RectI16::new(x + 1, y + 5, STRIP_W - 2, 13),
            short_db_str(rack.volume),
            UiTextStyle::Badge,
            UiTextAlign::Center,
            db_text_color(rack.volume, !rack.mute, is_foc),
        );
        y + 19
    };

    // Clean tall Studio Console Fader + Dual Stereo LED Meters
    let fader_h = (y + h as i16 - 23 - fader_top).max(24) as u16;
    let fader_rect = RectI16::new(x + 2, fader_top, STRIP_W - 4, fader_h);
    draw_console_fader_and_meters(
        b,
        fader_rect,
        (rack.volume / 2.0).clamp(0.0, 1.0),
        telemetry.rack_vu[r_idx],
        telemetry.rack_vu_r[r_idx],
        telemetry.rack_peak_hold[r_idx],
        rack.mute,
        is_foc,
    );
    b.add_drag_target(fader_rect, DragKind::RackFader(r_id));
    b.add_compact_target(fader_rect, UiMsg::SelectMiniRack(r_id));

    // Bottom solid colored channel badge (R1..R16)
    let pill_rect = RectI16::new(x + 2, y + h as i16 - 19, STRIP_W - 4, 17);
    let lit = !rack.mute && (has_content || is_foc || telemetry.rack_vu[r_idx] > 0);
    b.fill_rounded(pill_rect, 2, if lit { rc } else { rc_dim });
    b.styled_text(
        pill_rect,
        format!("R{}", r_idx + 1),
        UiTextStyle::Badge,
        UiTextAlign::Center,
        if lit { BG_CANVAS } else { TEXT_PRIMARY },
    );
    if is_foc {
        b.stroke_rounded(pill_rect, 2, 1, ACCENT_BLUE);
    }
    b.add_compact_target(pill_rect, UiMsg::SelectMiniRack(r_id));
}

fn draw_route_badge(b: &mut PlanBuilder, x: i16, y: i16, h: u16, route: OutputRoute) {
    let (label, color) = match route {
        OutputRoute::Out34 => ("3-4", ACCENT_BLUE),
        OutputRoute::Out56 => ("5-6", ACCENT_BLUE),
        OutputRoute::Out78 => ("7-8", ACCENT_BLUE),
        OutputRoute::Cue => ("CUE", ACCENT_AMBER),
        OutputRoute::Main | OutputRoute::Out12 => return,
    };
    let pill = RectI16::new(x + 4, y + h as i16 - 35, STRIP_W - 8, 12);
    b.fill_rounded(pill, 2, SURFACE_2);
    b.styled_text(
        pill,
        label,
        UiTextStyle::Caption,
        UiTextAlign::Center,
        color,
    );
}

/// Renders one half-height Track strip inside the Top Half of Split Mixer (`40 x 155 px`).
#[allow(clippy::too_many_arguments)]
fn render_track_strip_compact(
    b: &mut PlanBuilder,
    snap: &AppSnapshot,
    telemetry: &TelemetrySnapshot,
    rack_id: RackId,
    t_idx: usize,
    sel_t: usize,
    y: i16,
    h: u16,
) {
    let t_id = TrackId::clamped(t_idx as u8);
    let trk = &snap.racks[rack_id.index()].tracks[t_idx];
    let tc = rack_color(t_idx);
    let tc_dim = rack_color_dim(t_idx);
    let x = STRIPS_START_X + (t_idx as i16) * STRIP_PITCH;
    let rect = RectI16::new(x, y, STRIP_W, h);
    let is_sel = t_idx == sel_t;
    let staged = snap.arm_mute_latch.armed && snap.arm_mute_latch.is_track_staged(rack_id, t_id);

    render_strip_frame(b, rect, is_sel, staged);
    draw_strip_status_accent(b, x, y + 2, STRIP_W, trk.mute, trk.solo, staged);

    // Compact M / S micro-buttons at top of strip (matching core-mixer-tracks.png)
    let m_rect = RectI16::new(x + 3, y + 6, 16, 16);
    let s_rect = RectI16::new(x + 21, y + 6, 16, 16);
    b.fill_rounded(m_rect, 2, if trk.mute { ACCENT_RED } else { SURFACE_2 });
    b.stroke_rounded(m_rect, 2, 1, BORDER_HAIRLINE);
    b.styled_text(
        m_rect,
        "M",
        UiTextStyle::Caption,
        UiTextAlign::Center,
        if trk.mute { BG_CANVAS } else { TEXT_SECONDARY },
    );
    b.add_compact_target(
        RectI16::new(x + 1, y + 5, 19, 18),
        UiMsg::ToggleTrackMute(t_id),
    );
    b.fill_rounded(s_rect, 2, if trk.solo { ACCENT_AMBER } else { SURFACE_2 });
    b.stroke_rounded(s_rect, 2, 1, BORDER_HAIRLINE);
    b.styled_text(
        s_rect,
        "S",
        UiTextStyle::Caption,
        UiTextAlign::Center,
        if trk.solo { BG_CANVAS } else { TEXT_SECONDARY },
    );
    b.add_compact_target(
        RectI16::new(x + 20, y + 5, 19, 18),
        UiMsg::ToggleTrackSolo(t_id),
    );

    // Clean tall Studio Console Fader + Dual Stereo LED Meters (unity 1.0 -> ~79% height)
    let fader_rect = RectI16::new(x + 2, y + 26, STRIP_W - 4, h.saturating_sub(48));
    draw_console_fader_and_meters(
        b,
        fader_rect,
        (trk.volume / 1.27).clamp(0.0, 1.0),
        telemetry.track_vu[t_idx],
        telemetry.track_vu_r[t_idx],
        telemetry.track_peak_hold[t_idx],
        trk.mute,
        is_sel,
    );
    b.add_drag_target(
        fader_rect,
        DragKind::TrackFader {
            rack: rack_id,
            track: t_id,
        },
    );
    b.add_compact_target(fader_rect, UiMsg::SelectTrack(t_id));
    b.add_compact_target(
        RectI16::new(x + 2, y + h as i16 - 38, STRIP_W - 4, 18),
        UiMsg::CycleTrackOutputRoute(t_id),
    );
    draw_route_badge(b, x, y, h, trk.output_route);
    // Bottom solid colored Track badge (1..16)
    let pill_rect = RectI16::new(x + 2, y + h as i16 - 19, STRIP_W - 4, 17);
    let lit = !trk.mute && (trk.sample_id.is_some() || is_sel || telemetry.track_vu[t_idx] > 0);
    b.fill_rounded(pill_rect, 2, if lit { tc } else { tc_dim });
    b.styled_text(
        pill_rect,
        format!("{}", t_idx + 1),
        UiTextStyle::Badge,
        UiTextAlign::Center,
        if lit { BG_CANVAS } else { TEXT_PRIMARY },
    );
    if is_sel {
        b.stroke_rounded(pill_rect, 2, 1, ACCENT_BLUE);
    }
    b.add_compact_target(pill_rect, UiMsg::SelectTrack(t_id));
}

/// Renders one FULL-HEIGHT Rack strip (`40 x 316 px`, clean `core-mixer-racks.png` craft).
fn render_rack_strip_full(
    b: &mut PlanBuilder,
    snap: &AppSnapshot,
    telemetry: &TelemetrySnapshot,
    r_idx: usize,
    focused_r: usize,
    y: i16,
    h: u16,
) {
    let r_id = RackId::clamped(r_idx as u8);
    let rack = &snap.racks[r_idx];
    let rc = rack_color(r_idx);
    let rc_dim = rack_color_dim(r_idx);
    let x = STRIPS_START_X + (r_idx as i16) * STRIP_PITCH;
    let rect = RectI16::new(x, y, STRIP_W, h);
    let is_foc = r_idx == focused_r;
    let is_zc = telemetry.is_rack_zero_cost(r_idx);
    let staged = snap.arm_mute_latch.armed && snap.arm_mute_latch.is_rack_staged(r_id);
    let has_content = rack.tracks.iter().any(|t| t.sample_id.is_some());

    render_strip_frame(b, rect, is_foc, staged);
    draw_strip_status_accent(b, x, y + 2, STRIP_W, rack.mute, rack.solo, staged);

    // Top dB readout (aligned to livesp16 core-mixer vertical rhythm).
    let vu = telemetry.rack_vu[r_idx];
    let db = if vu > 0 {
        format!("{:.1}", -48.0 + f32::from(vu) * 0.48)
    } else {
        "-INF".to_owned()
    };
    b.styled_text(
        RectI16::new(x + 1, y + 3, STRIP_W - 2, 12),
        db,
        UiTextStyle::Caption,
        UiTextAlign::Center,
        if vu > 0 { ACCENT_AMBER } else { TEXT_MUTED },
    );

    // Subtle S / P status badges.
    for (label, bx) in [("S", x + 5), ("P", x + 23)] {
        let br = RectI16::new(bx, y + 17, 12, 12);
        b.fill_rounded(br, 6, SURFACE_2);
        b.styled_text(
            br,
            label,
            UiTextStyle::Caption,
            UiTextAlign::Center,
            TEXT_MUTED,
        );
    }

    // Compact M / S micro-buttons (moved down; hitboxes kept stable for s10_17).
    let m_rect = RectI16::new(x + 3, y + 33, 16, 16);
    let s_rect = RectI16::new(x + 21, y + 33, 16, 16);
    b.fill_rounded(m_rect, 2, if rack.mute { ACCENT_RED } else { SURFACE_2 });
    b.stroke_rounded(m_rect, 2, 1, BORDER_HAIRLINE);
    b.styled_text(
        m_rect,
        "M",
        UiTextStyle::Caption,
        UiTextAlign::Center,
        if rack.mute { BG_CANVAS } else { TEXT_SECONDARY },
    );
    b.add_compact_target(
        RectI16::new(x + 1, y + 32, 19, 18),
        UiMsg::ToggleRackMute(r_id),
    );
    b.fill_rounded(s_rect, 2, if rack.solo { ACCENT_AMBER } else { SURFACE_2 });
    b.stroke_rounded(s_rect, 2, 1, BORDER_HAIRLINE);
    b.styled_text(
        s_rect,
        "S",
        UiTextStyle::Caption,
        UiTextAlign::Center,
        if rack.solo { BG_CANVAS } else { TEXT_SECONDARY },
    );
    b.add_compact_target(
        RectI16::new(x + 20, y + 32, 19, 18),
        UiMsg::ToggleRackSolo(r_id),
    );

    if is_zc {
        b.styled_text(
            RectI16::new(x + 1, y + 50, STRIP_W - 2, 12),
            "ZC",
            UiTextStyle::Caption,
            UiTextAlign::Center,
            ACCENT_AMBER,
        );
    }

    // Tall vertical stereo LED meter bars + fader thumb cap (unity 1.0 -> ~79% height)
    let fader_rect = RectI16::new(x + 2, y + 52, STRIP_W - 4, h.saturating_sub(74));
    draw_console_fader_and_meters(
        b,
        fader_rect,
        (rack.volume / 1.27).clamp(0.0, 1.0),
        telemetry.rack_vu[r_idx],
        telemetry.rack_vu_r[r_idx],
        telemetry.rack_peak_hold[r_idx],
        rack.mute,
        is_foc,
    );
    b.add_drag_target(fader_rect, DragKind::RackFader(r_id));
    b.add_compact_target(fader_rect, UiMsg::SelectMiniRack(r_id));

    // Bottom solid colored number badge (h=20)
    let pill_rect = RectI16::new(x + 2, y + h as i16 - 20, STRIP_W - 4, 20);
    let lit = !rack.mute && (has_content || is_foc || telemetry.rack_vu[r_idx] > 0);
    b.fill_rounded(pill_rect, 2, if lit { rc } else { rc_dim });
    b.styled_text(
        pill_rect,
        format!("{}", r_idx + 1),
        UiTextStyle::BodyStrong,
        UiTextAlign::Center,
        if lit { BG_CANVAS } else { TEXT_PRIMARY },
    );
    if is_foc {
        b.stroke_rounded(pill_rect, 2, 1, ACCENT_BLUE);
    }
    b.add_compact_target(pill_rect, UiMsg::SelectMiniRack(r_id));
}

/// Renders one FULL-HEIGHT Track strip (`40 x 316 px`, clean `core-mixer-tracks.png` craft).
#[allow(clippy::too_many_arguments)]
fn render_track_strip_full(
    b: &mut PlanBuilder,
    snap: &AppSnapshot,
    telemetry: &TelemetrySnapshot,
    rack_id: RackId,
    t_idx: usize,
    sel_t: usize,
    y: i16,
    h: u16,
) {
    let t_id = TrackId::clamped(t_idx as u8);
    let trk = &snap.racks[rack_id.index()].tracks[t_idx];
    let tc = rack_color(t_idx);
    let tc_dim = rack_color_dim(t_idx);
    let x = STRIPS_START_X + (t_idx as i16) * STRIP_PITCH;
    let rect = RectI16::new(x, y, STRIP_W, h);
    let is_sel = t_idx == sel_t;
    let staged = snap.arm_mute_latch.armed && snap.arm_mute_latch.is_track_staged(rack_id, t_id);

    render_strip_frame(b, rect, is_sel, staged);
    draw_strip_status_accent(b, x, y + 2, STRIP_W, trk.mute, trk.solo, staged);

    // Top dB readout (aligned to livesp16 core-mixer vertical rhythm).
    let vu = telemetry.track_vu[t_idx];
    let db = if vu > 0 {
        format!("{:.1}", -48.0 + f32::from(vu) * 0.48)
    } else {
        "-INF".to_owned()
    };
    b.styled_text(
        RectI16::new(x + 1, y + 3, STRIP_W - 2, 12),
        db,
        UiTextStyle::Caption,
        UiTextAlign::Center,
        if vu > 0 { ACCENT_AMBER } else { TEXT_MUTED },
    );

    // Subtle S / P status badges.
    for (label, bx) in [("S", x + 5), ("P", x + 23)] {
        let br = RectI16::new(bx, y + 17, 12, 12);
        b.fill_rounded(br, 6, SURFACE_2);
        b.styled_text(
            br,
            label,
            UiTextStyle::Caption,
            UiTextAlign::Center,
            TEXT_MUTED,
        );
    }

    // Compact M / S micro-buttons (moved down; hitboxes kept stable for s10_17).
    let m_rect = RectI16::new(x + 3, y + 33, 16, 16);
    let s_rect = RectI16::new(x + 21, y + 33, 16, 16);
    b.fill_rounded(m_rect, 2, if trk.mute { ACCENT_RED } else { SURFACE_2 });
    b.stroke_rounded(m_rect, 2, 1, BORDER_HAIRLINE);
    b.styled_text(
        m_rect,
        "M",
        UiTextStyle::Caption,
        UiTextAlign::Center,
        if trk.mute { BG_CANVAS } else { TEXT_SECONDARY },
    );
    b.add_compact_target(
        RectI16::new(x + 1, y + 32, 19, 18),
        UiMsg::ToggleTrackMute(t_id),
    );
    b.fill_rounded(s_rect, 2, if trk.solo { ACCENT_AMBER } else { SURFACE_2 });
    b.stroke_rounded(s_rect, 2, 1, BORDER_HAIRLINE);
    b.styled_text(
        s_rect,
        "S",
        UiTextStyle::Caption,
        UiTextAlign::Center,
        if trk.solo { BG_CANVAS } else { TEXT_SECONDARY },
    );
    b.add_compact_target(
        RectI16::new(x + 20, y + 32, 19, 18),
        UiMsg::ToggleTrackSolo(t_id),
    );

    // Clean tall Studio Console Fader + Dual Stereo LED Meters (unity 1.0 -> ~79% height)
    let fader_rect = RectI16::new(x + 2, y + 52, STRIP_W - 4, h.saturating_sub(74));
    draw_console_fader_and_meters(
        b,
        fader_rect,
        (trk.volume / 1.27).clamp(0.0, 1.0),
        telemetry.track_vu[t_idx],
        telemetry.track_vu_r[t_idx],
        telemetry.track_peak_hold[t_idx],
        trk.mute,
        is_sel,
    );
    b.add_drag_target(
        fader_rect,
        DragKind::TrackFader {
            rack: rack_id,
            track: t_id,
        },
    );
    b.add_compact_target(fader_rect, UiMsg::SelectTrack(t_id));

    b.add_compact_target(
        RectI16::new(x + 2, y + h as i16 - 38, STRIP_W - 4, 18),
        UiMsg::CycleTrackOutputRoute(t_id),
    );
    draw_route_badge(b, x, y, h, trk.output_route);
    // Bottom solid colored number badge (h=20)
    let pill_rect = RectI16::new(x + 2, y + h as i16 - 20, STRIP_W - 4, 20);
    let lit = !trk.mute && (trk.sample_id.is_some() || is_sel || telemetry.track_vu[t_idx] > 0);
    b.fill_rounded(pill_rect, 2, if lit { tc } else { tc_dim });
    b.styled_text(
        pill_rect,
        format!("{}", t_idx + 1),
        UiTextStyle::BodyStrong,
        UiTextAlign::Center,
        if lit { BG_CANVAS } else { TEXT_PRIMARY },
    );
    if is_sel {
        b.stroke_rounded(pill_rect, 2, 1, ACCENT_BLUE);
    }
    b.add_compact_target(pill_rect, UiMsg::SelectTrack(t_id));
}

#[allow(clippy::too_many_arguments)]
fn render_global_bus_strip(
    b: &mut PlanBuilder,
    x: i16,
    y: i16,
    w: u16,
    h: u16,
    title: &str,
    vol_u8: u8,
    vu_l: u8,
    vu_r: u8,
    peak_hold: u8,
    bus_id: GlobalBusId,
) {
    let rect = RectI16::new(x, y, w, h);
    b.fill_rounded(rect, 2, BG_GRAPH);
    b.stroke_rounded(rect, 2, 1, GRID_LINE);

    let clamped = vol_u8.min(sp16_model::MAX_BUS_VOL);
    let linear = sp16_model::bus_vol_u8_to_linear(clamped);
    let norm = (f32::from(clamped) / f32::from(sp16_model::MAX_BUS_VOL)).clamp(0.0, 1.0);

    b.styled_text(
        RectI16::new(x + 1, y + 4, w - 2, 14),
        short_db_str(linear),
        UiTextStyle::Caption,
        UiTextAlign::Center,
        if bus_id == GlobalBusId::Master {
            ACCENT_AMBER
        } else {
            TEXT_SECONDARY
        },
    );

    let fader_rect = RectI16::new(x + 2, y + 24, w - 4, h - 48);
    draw_console_fader_and_meters(
        b,
        fader_rect,
        norm,
        vu_l,
        vu_r,
        peak_hold,
        false,
        bus_id == GlobalBusId::Master,
    );
    b.add_drag_target(fader_rect, DragKind::GlobalBusFader(bus_id));

    // Matte bottom channel tag (`SND A`, `SND B`, `MST`)
    let pill_rect = RectI16::new(x + 2, y + h as i16 - 20, w - 4, 20);
    b.fill_rounded(pill_rect, 2, SURFACE_2);
    b.stroke_rounded(pill_rect, 2, 1, BORDER_HAIRLINE);
    b.styled_text(
        pill_rect,
        title,
        UiTextStyle::Caption,
        UiTextAlign::Center,
        if bus_id == GlobalBusId::Master {
            TEXT_PRIMARY
        } else {
            TEXT_SECONDARY
        },
    );
    b.add_compact_target(pill_rect, UiMsg::NavScreen(ScreenId::FxBuses));
}

/// Draws dual stereo vertical `DrawCmd::LedMeter` bars cleanly flanking the `ConsoleFader`
/// center rail (`[3px L][4px rail][3px R]`) with the sleek studio white/silver fader cap
/// floating seamlessly across both channels (`core-mixer-tracks.png`).
#[allow(clippy::too_many_arguments)]
fn draw_console_fader_and_meters(
    b: &mut PlanBuilder,
    rect: RectI16,
    norm: f32,
    vu_l: u8,
    vu_r: u8,
    peak_hold: u8,
    muted: bool,
    active: bool,
) {
    if rect.w < 14 || rect.h < 20 {
        return;
    }
    let fader_w = rect.w.clamp(16, 24);
    let fader_x = rect.x + (rect.w as i16 - fader_w as i16) / 2;
    let rail_x = fader_x + (fader_w as i16 - 2) / 2;

    // L & R 3 px vertical LED meters cleanly flanking the 4 px rail rim (`rail_x - 1 .. rail_x + 3`)
    let meter_y = rect.y + 3;
    let meter_h = rect.h.saturating_sub(6);
    let lvl_l = if muted {
        0.0
    } else {
        f32::from(vu_l.min(100)) / 100.0
    };
    let lvl_r = if muted {
        0.0
    } else {
        f32::from(vu_r.min(100)) / 100.0
    };
    let pk_raw = if muted {
        0.0
    } else {
        f32::from(peak_hold.min(100)) / 100.0
    };
    let pk = pk_raw.max(lvl_l).max(lvl_r);
    b.led_meter(
        RectI16::new(rail_x - 4, meter_y, 3, meter_h),
        lvl_l,
        pk,
        ACCENT_GREEN,
        ACCENT_AMBER,
        ACCENT_RED,
    );
    b.led_meter(
        RectI16::new(rail_x + 3, meter_y, 3, meter_h),
        lvl_r,
        pk,
        ACCENT_GREEN,
        ACCENT_AMBER,
        ACCENT_RED,
    );

    // Studio console fader centered cleanly in the 4 px gap with white/silver cap floating on top
    let fader_track = RectI16::new(fader_x, rect.y, fader_w, rect.h);
    b.console_fader(fader_track, norm, active);
}

fn render_mixer_afs_panel(
    b: &mut PlanBuilder,
    snap: &AppSnapshot,
    r_id: RackId,
    t_id: TrackId,
    y: i16,
    h: u16,
) {
    let p6 = &snap.prophet6;
    let panel = RectI16::new(8, y, 784, h);
    b.fill_rounded(panel, 4, BG_CANVAS);
    b.stroke_rounded(
        panel,
        4,
        1,
        if p6.owner.is_claimed() && !p6.bypassed {
            DSP_COPPER
        } else {
            BORDER_HAIRLINE
        },
    );

    b.styled_text(
        RectI16::new(panel.x + 10, panel.y + 8, 300, 20),
        "PROPHET-6 ANALOG FILTER",
        UiTextStyle::BodyStrong,
        UiTextAlign::Left,
        DSP_COPPER,
    );
    let owner_txt = match p6.owner {
        Prophet6Owner::None => "OWNER: NONE".to_owned(),
        Prophet6Owner::Master => "OWNER: MASTER".to_owned(),
        Prophet6Owner::Rack(r) => format!("OWNER: R{:02}", r.get() + 1),
        Prophet6Owner::Track(r, t) => format!("OWNER: R{:02}·T{:02}", r.get() + 1, t.get() + 1),
    };
    b.styled_text(
        RectI16::new(panel.x + 300, panel.y + 10, 150, 16),
        owner_txt,
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );
    let mode_label = if p6.bypassed { "BYPASS ON" } else { "BYPASS" };
    b.semantic_button(
        RectI16::new(panel.x + 562, panel.y + 4, 62, 40),
        mode_label,
        p6.bypassed,
        ACCENT_AMBER,
        UiMsg::Prophet6ToggleBypass,
    );
    b.matte_button(
        RectI16::new(panel.x + 628, panel.y + 4, 44, 40),
        "REL",
        false,
        UiMsg::Prophet6Release,
    );

    // Row 2: TARGET
    let row2_y = panel.y + 72;
    b.styled_text(
        RectI16::new(panel.x + 10, row2_y + 8, 90, 16),
        "TARGET",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    b.matte_button(
        RectI16::new(panel.x + 104, row2_y - 2, 104, 40),
        "MASTER",
        p6.owner == Prophet6Owner::Master,
        UiMsg::Prophet6Claim(Prophet6Owner::Master),
    );
    b.matte_button(
        RectI16::new(panel.x + 214, row2_y - 2, 104, 40),
        "RACK",
        matches!(p6.owner, Prophet6Owner::Rack(_)),
        UiMsg::Prophet6Claim(Prophet6Owner::Rack(r_id)),
    );
    b.matte_button(
        RectI16::new(panel.x + 324, row2_y - 2, 140, 40),
        "RACK > TRACK",
        matches!(p6.owner, Prophet6Owner::Track(_, _)),
        UiMsg::Prophet6Claim(Prophet6Owner::Track(r_id, t_id)),
    );
    let pre = RectI16::new(panel.x + 470, row2_y - 2, 90, 36);
    b.fill_rounded(pre, 4, SURFACE_2);
    b.stroke_rounded(pre, 4, 1, BORDER_HAIRLINE);
    b.styled_text(
        pre,
        "PRE FX",
        UiTextStyle::Caption,
        UiTextAlign::Center,
        TEXT_SECONDARY,
    );

    // Row 3: RACK 01-16
    let row3_y = panel.y + 114;
    b.styled_text(
        RectI16::new(panel.x + 10, row3_y + 6, 90, 16),
        "RACK 01-16",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    for i in 0..16u8 {
        let rid = RackId::clamped(i);
        let rx = panel.x + 104 + (i as i16) * 34;
        let rr = RectI16::new(rx, row3_y - 2, 32, 28);
        let active = p6.owner == Prophet6Owner::Rack(rid)
            || matches!(p6.owner, Prophet6Owner::Track(r, _) if r == rid);
        b.fill_rounded(
            rr,
            3,
            if active {
                with_alpha(rack_color(i as usize), 70)
            } else {
                SURFACE_2
            },
        );
        b.stroke_rounded(rr, 3, 1, if active { ACCENT_BLUE } else { BORDER_HAIRLINE });
        b.styled_text(
            rr,
            format!("R{:02}", i + 1),
            UiTextStyle::Caption,
            UiTextAlign::Center,
            if active { TEXT_PRIMARY } else { TEXT_MUTED },
        );
        b.add_compact_target(rr, UiMsg::Prophet6Claim(Prophet6Owner::Rack(rid)));
    }

    // Row 4: TRACK 01-16
    let row4_y = panel.y + 150;
    b.styled_text(
        RectI16::new(panel.x + 10, row4_y + 6, 90, 16),
        "TRACK 01-16",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    for i in 0..16u8 {
        let tid = TrackId::clamped(i);
        let tx = panel.x + 104 + (i as i16) * 34;
        let tr = RectI16::new(tx, row4_y - 2, 32, 28);
        let active = matches!(p6.owner, Prophet6Owner::Track(_, t) if t == tid);
        b.fill_rounded(
            tr,
            3,
            if active {
                with_alpha(ACCENT_BLUE, 60)
            } else {
                SURFACE_2
            },
        );
        b.stroke_rounded(tr, 3, 1, if active { ACCENT_BLUE } else { BORDER_HAIRLINE });
        b.styled_text(
            tr,
            format!("T{:02}", i + 1),
            UiTextStyle::Caption,
            UiTextAlign::Center,
            if active { TEXT_PRIMARY } else { TEXT_MUTED },
        );
        b.add_compact_target(tr, UiMsg::Prophet6Claim(Prophet6Owner::Track(r_id, tid)));
    }

    // Row 5: clean SEND/RETURN status row (livesp16 AFS panel craft).
    let row5_y = panel.y + 190;
    b.styled_text(
        RectI16::new(panel.x + 10, row5_y + 7, 90, 16),
        "SEND/RETURN",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    let (status, status_color) = match p6.owner {
        Prophet6Owner::None => ("NOT CONNECTED · LOOP ---".to_owned(), ACCENT_AMBER),
        _ => {
            let owner_label = match p6.owner {
                Prophet6Owner::Master => "MASTER".to_owned(),
                Prophet6Owner::Track(_, t) => format!("TRACK {:02}", t.index() + 1),
                Prophet6Owner::Rack(r) => format!("RACK {:02}", r.index() + 1),
                Prophet6Owner::None => "MASTER".to_owned(),
            };
            (format!("CONNECTED · {}", owner_label), ACCENT_GREEN)
        }
    };
    b.styled_text(
        RectI16::new(panel.x + 104, row5_y + 7, 320, 16),
        status,
        UiTextStyle::Caption,
        UiTextAlign::Left,
        status_color,
    );
    let release = RectI16::new(panel.x + 440, row5_y, 96, 28);
    b.fill_rounded(release, 4, SURFACE_2);
    b.stroke_rounded(release, 4, 1, BORDER_HAIRLINE);
    b.styled_text(
        release,
        "RELEASE",
        UiTextStyle::Caption,
        UiTextAlign::Center,
        TEXT_PRIMARY,
    );
    b.add_compact_target(release, UiMsg::Prophet6Release);

    b.styled_text(
        RectI16::new(panel.x + 10, row5_y + 38, 520, 16),
        "No loop set: configure AFS SEND and AFS RETURN in UTILITY.",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_MUTED,
    );
}
