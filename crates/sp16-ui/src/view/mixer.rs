//! Pixel-perfect `sixteen-ui` 19-Channel Simultaneous Split-Screen Studio Console Mixer (`view/mixer.rs`).
//!
//! ZERO 8-channel (1-8 / 9-16) paging! ALL 19 strips render simultaneously across 800 px:
//! - 16 simultaneous channel strips (`x = 4..674`, `40 px` wide, `42 px` pitch)
//! - 3 full-height Global Bus strips on the right (`S-A`, `S-B`, `MST`, `x = 680..796`)
//! - Powered by `DrawCmd::ConsoleFader`, `DrawCmd::LedMeter` (dual stereo emerald/amber/red
//!   with crisp white peak-hold ticks), and `DrawCmd::MiniRingKnob` (`S` / `P` circular dials).

use sp16_core::{RackId, ScreenId, TrackId, RACK_COUNT, TRACK_COUNT};
use sp16_model::{AppSnapshot, MixerLevel, Prophet6Owner};

use crate::msg::{DragKind, GlobalBusId, MixerViewMode, UiState};
use crate::theme::{
    rack_color, rack_color_dim, with_alpha, ACCENT_AMBER, ACCENT_BLUE, ACCENT_GREEN, ACCENT_RED,
    BG_CANVAS, BG_GRAPH, BG_PANEL, BORDER_HAIRLINE, BORDER_STRONG, DSP_COPPER, DSP_COPPER_FILL,
    GRID_LINE, SURFACE_1, SURFACE_2, SURFACE_3, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
};
use crate::view::{format_freq_hz, format_output_route, PlanBuilder, TelemetrySnapshot, BODY_Y};
use crate::{RectI16, UiMsg, UiTextAlign, UiTextStyle, SCREEN_W};

const STRIP_W: u16 = 40;
const STRIP_PITCH: i16 = 42;
const STRIPS_START_X: i16 = 4;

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
    let rack_model = &snap.racks[focused_r];
    let sel_trk = &rack_model.tracks[sel_t];

    // -----------------------------------------------------------------------
    // Calm Matte Console Sub-Bar (y = 52..96, h = 44 px) — ZERO rainbow borders!
    // -----------------------------------------------------------------------
    b.fill(RectI16::new(0, BODY_Y, SCREEN_W, 44), BG_PANEL);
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
        // 1-tap mode toggle: SPLIT | RACKS | R01 TRK (#569DFF ONLY on active)
        b.matte_button(
            RectI16::new(4, BODY_Y + 2, 68, 40),
            "SPLIT",
            ui.mixer_mode == MixerViewMode::Split,
            UiMsg::SetMixerViewMode(MixerViewMode::Split),
        );
        b.matte_button(
            RectI16::new(76, BODY_Y + 2, 72, 40),
            "RACKS",
            ui.mixer_mode == MixerViewMode::Racks,
            UiMsg::SetMixerViewMode(MixerViewMode::Racks),
        );
        b.matte_button(
            RectI16::new(152, BODY_Y + 2, 86, 40),
            format!("R{:02} TRK", focused_r + 1),
            ui.mixer_mode == MixerViewMode::Tracks,
            UiMsg::SetMixerViewMode(MixerViewMode::Tracks),
        );

        // ARM MUTE latch trigger (calm matte at rest)
        b.matte_button(
            RectI16::new(242, BODY_Y + 2, 98, 40),
            "ARM MUTE",
            false,
            UiMsg::ToggleArmMuteLatch,
        );

        // Focused Track OUT Route pill (calm matte at rest)
        let route_str = format_output_route(sel_trk.output_route);
        b.matte_button(
            RectI16::new(344, BODY_Y + 2, 98, 40),
            format!("OUT:{route_str}"),
            false,
            UiMsg::CycleTrackOutputRoute(sel_t_id),
        );

        // Focused Track M / S quick console toggles (lit ONLY when active!)
        b.semantic_button(
            RectI16::new(446, BODY_Y + 2, 60, 40),
            format!("T{:02} M", sel_t + 1),
            sel_trk.mute,
            ACCENT_RED,
            UiMsg::ToggleTrackMute(sel_t_id),
        );
        b.semantic_button(
            RectI16::new(510, BODY_Y + 2, 56, 40),
            "SOLO",
            sel_trk.solo,
            ACCENT_AMBER,
            UiMsg::ToggleTrackSolo(sel_t_id),
        );

        // Focused Rack M + FX BUS + STRIP (calm matte at rest)
        b.semantic_button(
            RectI16::new(570, BODY_Y + 2, 64, 40),
            format!("R{:02} M", focused_r + 1),
            rack_model.mute,
            ACCENT_RED,
            UiMsg::ToggleRackMute(focused_r_id),
        );
        b.matte_button(
            RectI16::new(638, BODY_Y + 2, 78, 40),
            "FX BUS",
            false,
            UiMsg::NavScreen(ScreenId::FxBuses),
        );
        b.matte_button(
            RectI16::new(720, BODY_Y + 2, 76, 40),
            "STRIP",
            false,
            UiMsg::OpenTouchStripScreen,
        );
    }

    // -----------------------------------------------------------------------
    // 16 Simultaneous Channel Strips (x = 4..674) + Full-Height Global Buses (x = 680..796)
    // -----------------------------------------------------------------------
    let strips_top_y = BODY_Y + 46; // 98
    let total_h: u16 = 316; // 98..414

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
        "S-A",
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
        "S-B",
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

fn render_strip_frame(b: &mut PlanBuilder, rect: RectI16, selected: bool, staged: bool) {
    b.fill_rounded(rect, 2, if selected { sel_strip_bg() } else { SURFACE_1 });
    let border = if staged {
        ACCENT_AMBER
    } else if selected {
        ACCENT_BLUE
    } else {
        SURFACE_3
    };
    b.stroke_rounded(rect, 2, 1, border);
}

#[inline]
const fn sel_strip_bg() -> crate::ColorRgba8 {
    // Subtle matte charcoal + slight blue focus wash inside selected mixer channel
    crate::ColorRgba8::rgb(22, 29, 40)
}

fn db_text_color(vol: f32, active: bool) -> crate::ColorRgba8 {
    if !active || vol <= 0.001 {
        TEXT_MUTED
    } else if vol > 1.02 {
        ACCENT_AMBER
    } else {
        TEXT_SECONDARY
    }
}

/// Renders one half-height Rack strip inside the Top Half of Split Mixer (`40 x 155 px`).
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

    // Top dB or ZC readout
    let top_txt = if is_zc {
        "ZC".to_owned()
    } else {
        short_db_str(rack.volume)
    };
    b.styled_text(
        RectI16::new(x + 1, y + 3, STRIP_W - 2, 12),
        top_txt,
        UiTextStyle::Caption,
        UiTextAlign::Center,
        if is_zc {
            ACCENT_AMBER
        } else {
            db_text_color(rack.volume, !rack.mute)
        },
    );

    // Muted matte M | S pills
    let m_rect = RectI16::new(x + 2, y + 16, 17, 13);
    let s_rect = RectI16::new(x + 21, y + 16, 17, 13);
    draw_ms_pills(b, m_rect, s_rect, rack.mute, rack.solo, staged);
    b.add_compact_target(m_rect, UiMsg::ToggleRackMute(r_id));
    b.add_compact_target(s_rect, UiMsg::ToggleRackSolo(r_id));

    // Studio Console Fader + Dual Stereo LED Meters
    let fader_rect = RectI16::new(x + 2, y + 32, STRIP_W - 4, h - 54);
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

    // Bottom flat matte channel tag (R1..R16)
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
    b.add_compact_target(pill_rect, UiMsg::SelectMiniRack(r_id));
}

/// Renders one half-height Track strip inside the Bottom Half of Split Mixer (`40 x 155 px`).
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

    // Top dB readout
    b.styled_text(
        RectI16::new(x + 1, y + 2, STRIP_W - 2, 12),
        short_db_str(trk.volume),
        UiTextStyle::Caption,
        UiTextAlign::Center,
        db_text_color(trk.volume, !trk.mute),
    );

    // Side-by-side S & P MiniRingKnobs (matching core-mixer-tracks.png!)
    b.mini_ring_knob(
        x + 11,
        y + 22,
        7,
        trk.send_a,
        false,
        'S',
        ACCENT_GREEN,
        SURFACE_2,
    );
    b.mini_ring_knob(
        x + 29,
        y + 22,
        7,
        (trk.pan + 1.0) * 0.5,
        true,
        'P',
        ACCENT_BLUE,
        SURFACE_2,
    );

    // Interactive S (Solo) and P (Pan/Prophet-6) mini ring knobs
    b.add_compact_target(
        RectI16::new(x + 4, y + 15, 14, 14),
        UiMsg::ToggleTrackSolo(t_id),
    );
    b.add_compact_target(
        RectI16::new(x + 22, y + 15, 14, 14),
        UiMsg::CycleTrackOutputRoute(t_id),
    );

    // Muted matte M | S pills
    let m_rect = RectI16::new(x + 2, y + 32, 17, 13);
    let s_rect = RectI16::new(x + 21, y + 32, 17, 13);
    draw_ms_pills(b, m_rect, s_rect, trk.mute, trk.solo, staged);
    b.add_compact_target(m_rect, UiMsg::ToggleTrackMute(t_id));
    b.add_compact_target(s_rect, UiMsg::ToggleTrackSolo(t_id));

    // Studio Console Fader + Dual Stereo LED Meters
    let fader_rect = RectI16::new(x + 2, y + 47, STRIP_W - 4, h - 68);
    draw_console_fader_and_meters(
        b,
        fader_rect,
        (trk.volume / 2.0).clamp(0.0, 1.0),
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

    // Bottom flat matte Track tag (1..16)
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
    b.add_compact_target(pill_rect, UiMsg::SelectTrack(t_id));
}

/// Renders one FULL-HEIGHT Rack strip (`40 x 316 px`, exact `core-mixer-racks.png` craft).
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

    b.styled_text(
        RectI16::new(x + 1, y + 4, STRIP_W - 2, 13),
        if is_zc {
            "ZC".to_owned()
        } else {
            short_db_str(rack.volume)
        },
        UiTextStyle::Caption,
        UiTextAlign::Center,
        if is_zc {
            ACCENT_AMBER
        } else {
            db_text_color(rack.volume, !rack.mute)
        },
    );

    // Side-by-side S & P MiniRingKnobs matching `core-mixer-racks.png`
    b.mini_ring_knob(
        x + 11,
        y + 27,
        8,
        rack.tracks[0].send_a,
        false,
        'S',
        rc,
        SURFACE_2,
    );
    b.mini_ring_knob(x + 29, y + 27, 8, 0.5, true, 'P', ACCENT_BLUE, SURFACE_2);

    b.add_compact_target(
        RectI16::new(x + 3, y + 19, 16, 16),
        UiMsg::ToggleRackSolo(r_id),
    );
    b.add_compact_target(
        RectI16::new(x + 21, y + 19, 16, 16),
        UiMsg::Prophet6Claim(Prophet6Owner::Rack(r_id)),
    );

    let m_rect = RectI16::new(x + 2, y + 40, 17, 15);
    let s_rect = RectI16::new(x + 21, y + 40, 17, 15);
    draw_ms_pills(b, m_rect, s_rect, rack.mute, rack.solo, staged);
    b.add_compact_target(m_rect, UiMsg::ToggleRackMute(r_id));
    b.add_compact_target(s_rect, UiMsg::ToggleRackSolo(r_id));

    let fader_rect = RectI16::new(x + 2, y + 60, STRIP_W - 4, h - 88);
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

    let pill_rect = RectI16::new(x + 2, y + h as i16 - 24, STRIP_W - 4, 21);
    let lit = !rack.mute && (has_content || is_foc || telemetry.rack_vu[r_idx] > 0);
    b.fill_rounded(pill_rect, 2, if lit { rc } else { rc_dim });
    b.styled_text(
        pill_rect,
        format!("{}", r_idx + 1),
        UiTextStyle::BodyStrong,
        UiTextAlign::Center,
        if lit { BG_CANVAS } else { TEXT_PRIMARY },
    );
    b.add_compact_target(pill_rect, UiMsg::SelectMiniRack(r_id));
}

/// Renders one FULL-HEIGHT Track strip (`40 x 316 px`, exact `core-mixer-tracks.png` craft).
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

    b.styled_text(
        RectI16::new(x + 1, y + 4, STRIP_W - 2, 13),
        short_db_str(trk.volume),
        UiTextStyle::Caption,
        UiTextAlign::Center,
        db_text_color(trk.volume, !trk.mute),
    );

    // Side-by-side S & P MiniRingKnobs
    b.mini_ring_knob(
        x + 11,
        y + 27,
        8,
        trk.send_a,
        false,
        'S',
        ACCENT_GREEN,
        SURFACE_2,
    );
    b.mini_ring_knob(
        x + 29,
        y + 27,
        8,
        (trk.pan + 1.0) * 0.5,
        true,
        'P',
        ACCENT_BLUE,
        SURFACE_2,
    );

    let m_rect = RectI16::new(x + 2, y + 40, 17, 15);
    let s_rect = RectI16::new(x + 21, y + 40, 17, 15);
    draw_ms_pills(b, m_rect, s_rect, trk.mute, trk.solo, staged);
    b.add_compact_target(m_rect, UiMsg::ToggleTrackMute(t_id));
    b.add_compact_target(s_rect, UiMsg::ToggleTrackSolo(t_id));

    let fader_rect = RectI16::new(x + 2, y + 60, STRIP_W - 4, h - 100);
    draw_console_fader_and_meters(
        b,
        fader_rect,
        (trk.volume / 2.0).clamp(0.0, 1.0),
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

    // Subtle OUT route badge above channel tag
    let out_rect = RectI16::new(x + 2, y + h as i16 - 38, STRIP_W - 4, 12);
    b.styled_text(
        out_rect,
        format_output_route(trk.output_route),
        UiTextStyle::Caption,
        UiTextAlign::Center,
        TEXT_MUTED,
    );
    b.add_compact_target(out_rect, UiMsg::CycleTrackOutputRoute(t_id));

    let pill_rect = RectI16::new(x + 2, y + h as i16 - 24, STRIP_W - 4, 21);
    let lit = !trk.mute && (trk.sample_id.is_some() || is_sel || telemetry.track_vu[t_idx] > 0);
    b.fill_rounded(pill_rect, 2, if lit { tc } else { tc_dim });
    b.styled_text(
        pill_rect,
        format!("{}", t_idx + 1),
        UiTextStyle::BodyStrong,
        UiTextAlign::Center,
        if lit { BG_CANVAS } else { TEXT_PRIMARY },
    );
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
    b.fill_rounded(rect, 2, SURFACE_1);
    b.stroke_rounded(rect, 2, 1, SURFACE_3);

    let clamped = vol_u8.min(sp16_model::MAX_BUS_VOL);
    let linear = sp16_model::bus_vol_u8_to_linear(clamped);
    let norm = (f32::from(clamped) / f32::from(sp16_model::MAX_BUS_VOL)).clamp(0.0, 1.0);

    b.styled_text(
        RectI16::new(x + 1, y + 4, w - 2, 13),
        short_db_str(linear),
        UiTextStyle::Caption,
        UiTextAlign::Center,
        if bus_id == GlobalBusId::Master {
            ACCENT_AMBER
        } else {
            TEXT_SECONDARY
        },
    );

    let fader_rect = RectI16::new(x + 2, y + 22, w - 4, h - 50);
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

    // Matte bottom channel tag (`S-A`, `S-B`, `MST`)
    let pill_rect = RectI16::new(x + 2, y + h as i16 - 24, w - 4, 21);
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

fn draw_ms_pills(
    b: &mut PlanBuilder,
    m_rect: RectI16,
    s_rect: RectI16,
    muted: bool,
    soloed: bool,
    staged: bool,
) {
    b.fill_rounded(
        m_rect,
        2,
        if staged {
            ACCENT_AMBER
        } else if muted {
            ACCENT_RED
        } else {
            SURFACE_2
        },
    );
    b.styled_text(
        m_rect,
        "M",
        UiTextStyle::Caption,
        UiTextAlign::Center,
        if muted || staged {
            BG_CANVAS
        } else {
            TEXT_MUTED
        },
    );
    b.fill_rounded(s_rect, 2, if soloed { ACCENT_AMBER } else { SURFACE_2 });
    b.styled_text(
        s_rect,
        "S",
        UiTextStyle::Caption,
        UiTextAlign::Center,
        if soloed { BG_CANVAS } else { TEXT_MUTED },
    );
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
    let panel = RectI16::new(4, y, 668, h);
    b.fill_rounded(panel, 4, BG_PANEL);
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
        RectI16::new(panel.x + 10, panel.y + 8, 320, 18),
        "PROPHET-6 ANALOG FILTER SYSTEM",
        UiTextStyle::BodyStrong,
        UiTextAlign::Left,
        DSP_COPPER,
    );
    b.styled_text(
        RectI16::new(panel.x + 360, panel.y + 9, 296, 16),
        "PIN 133: 0 (DIGITAL SEND/RET) · 180 DEG PHASE INV",
        UiTextStyle::Caption,
        UiTextAlign::Right,
        TEXT_SECONDARY,
    );

    // Row 1: PROCESSOR / EXTERNAL / OWNER / ACTIVE
    let row1_y = panel.y + 30;
    b.styled_text(
        RectI16::new(panel.x + 10, row1_y + 8, 90, 16),
        "PROCESSOR",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    let ext = RectI16::new(panel.x + 104, row1_y, 96, 32);
    b.fill_rounded(ext, 4, with_alpha(ACCENT_BLUE, 45));
    b.stroke_rounded(ext, 4, 1, ACCENT_BLUE);
    b.styled_text(
        ext,
        "EXTERNAL",
        UiTextStyle::Caption,
        UiTextAlign::Center,
        TEXT_PRIMARY,
    );
    let owner_txt = match p6.owner {
        Prophet6Owner::None => "OWNER: NONE".to_owned(),
        Prophet6Owner::Master => "OWNER: MASTER".to_owned(),
        Prophet6Owner::Rack(r) => format!("OWNER: R{:02}", r.get() + 1),
        Prophet6Owner::Track(r, t) => format!("OWNER: R{:02}·T{:02}", r.get() + 1, t.get() + 1),
    };
    b.styled_text(
        RectI16::new(panel.x + 210, row1_y + 8, 180, 16),
        owner_txt,
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );
    let mode_label = if p6.bypassed { "BYPASSED" } else { "ACTIVE" };
    b.semantic_button(
        RectI16::new(panel.x + 402, row1_y - 2, 120, 36),
        mode_label,
        !p6.bypassed,
        ACCENT_GREEN,
        UiMsg::Prophet6ToggleBypass,
    );
    b.matte_button(
        RectI16::new(panel.x + 528, row1_y - 2, 128, 36),
        "RELEASE",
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
        RectI16::new(panel.x + 104, row2_y - 2, 104, 36),
        "MASTER",
        p6.owner == Prophet6Owner::Master,
        UiMsg::Prophet6Claim(Prophet6Owner::Master),
    );
    b.matte_button(
        RectI16::new(panel.x + 214, row2_y - 2, 104, 36),
        "RACK",
        matches!(p6.owner, Prophet6Owner::Rack(_)),
        UiMsg::Prophet6Claim(Prophet6Owner::Rack(r_id)),
    );
    b.matte_button(
        RectI16::new(panel.x + 324, row2_y - 2, 140, 36),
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
        b.add_target(rr, UiMsg::Prophet6Claim(Prophet6Owner::Rack(rid)));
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
        b.add_target(tr, UiMsg::Prophet6Claim(Prophet6Owner::Track(r_id, tid)));
    }

    // Row 5: SEND/RETURN
    let row5_y = panel.y + 186;
    b.styled_text(
        RectI16::new(panel.x + 10, row5_y + 8, 90, 16),
        "SEND/RETURN",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    b.styled_text(
        RectI16::new(panel.x + 104, row5_y + 8, 330, 16),
        format!(
            "LOOP: {} SMP · PIN 133: 0 · 180° INV · {}",
            p6.calibration.measured_lag_samples,
            if p6.calibration.calibrated {
                "CAL OK"
            } else {
                "NOT CAL"
            }
        ),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );
    b.matte_button(
        RectI16::new(panel.x + 452, row5_y - 2, 110, 36),
        "MEASURE",
        false,
        UiMsg::RunProphet6PingCal,
    );

    // Row 6: compact response curve
    let plot = RectI16::new(panel.x + 10, panel.y + 224, 646, h.saturating_sub(236));
    b.fill_rounded(plot, 3, BG_GRAPH);
    b.stroke_rounded(plot, 3, 1, GRID_LINE);
    let lp_u = p6.cutoff.clamp(0.12, 0.96);
    let hp_u = (p6.hpf * 0.45).clamp(0.0, 0.45);
    let reso = p6.resonance.clamp(0.0, 1.0);
    let base_y = plot.bottom() as i16 - 6;
    let pass_y = plot.y + 24;
    let mut pts: Vec<(i16, i16)> = Vec::with_capacity(64);
    for i in 0..64 {
        let u = (i as f32) / 63.0;
        let hp_att = if u < hp_u {
            ((hp_u - u) * 6.0).min(1.0)
        } else {
            0.0
        };
        let lp_att = if u > lp_u {
            ((u - lp_u) * 5.0).min(1.0)
        } else {
            0.0
        };
        let d = (u - lp_u) / 0.05;
        let bump = reso * 22.0 * (-0.5 * d * d).exp();
        let px = plot.x + 8 + (u * f32::from(plot.w - 16)).round() as i16;
        let py = (f32::from(pass_y) + (hp_att + lp_att).min(1.0) * f32::from(base_y - pass_y)
            - bump)
            .clamp(f32::from(plot.y + 6), f32::from(base_y))
            .round() as i16;
        pts.push((px, py));
    }
    b.polyline(plot, pts, 2, DSP_COPPER, Some(DSP_COPPER_FILL));
    let lp_hz = 20.0 * (1000.0_f32).powf(p6.cutoff.clamp(0.0, 1.0));
    let hp_hz = 20.0 * (250.0_f32).powf(p6.hpf.clamp(0.0, 1.0));
    b.styled_text(
        RectI16::new(plot.x + 10, plot.y + 6, 620, 16),
        format!(
            "LPF {} · RESO {}% · DRIVE {}% · HPF {}",
            format_freq_hz(lp_hz),
            (p6.resonance * 100.0).round() as u16,
            (p6.drive * 100.0).round() as u16,
            format_freq_hz(hp_hz),
        ),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
}
