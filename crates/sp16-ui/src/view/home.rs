//! Pixel-perfect `sixteen-ui` Dual-Pane Home / Perform view (`core-home-global.png` craft).
//!
//! Default `DualSplit` shows ALL 16 Racks (4x4 left pane inside clean `#569DFF` frame,
//! subtle dark-emerald active rack tint, `[R01]` badge + `PLAY`, slim emerald level bar)
//! and focused Rack's 16 Tracks (4x4 right pane, subtle warm tint on loaded tracks, `[01]` +
//! `SMPL`, clean sample name with generous margin before right-edge slim `LedMeter`,
//! `P01` + `[1FX]` blue pill).

use sp16_core::{PadMode, RackId, TrackId};
use sp16_model::AppSnapshot;

use crate::msg::{HomeViewMode, UiState};
use crate::theme::{
    blend_over, rack_color, rack_color_dim, with_alpha, ACCENT_AMBER, ACCENT_BLUE, ACCENT_GREEN,
    ACCENT_RED, BG_CANVAS, BG_GRAPH, BG_PANEL, BORDER_HAIRLINE, RACK_ACTIVE_TINT, SURFACE_2,
    SURFACE_3, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, TILE_EMPTY_BG, TRACK_LOADED_TINT,
};
use crate::view::{compact_sample_name, PlanBuilder, TelemetrySnapshot, BODY_Y};
use crate::{ColorRgba8, RectI16, UiIcon, UiMsg, UiTextAlign, UiTextStyle, SCREEN_W};

const NOTE_NAMES: [&str; 12] = [
    "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
];

pub(crate) fn render_home_body(
    b: &mut PlanBuilder,
    snap: &AppSnapshot,
    telemetry: &TelemetrySnapshot,
    ui: &UiState,
) {
    let focused_r = snap.focus.focused_rack.index();
    let sel_t = snap.focus.selected_track.index();
    let rack_model = &snap.racks[focused_r];
    let armed = snap.arm_mute_latch.armed;

    // -----------------------------------------------------------------------
    // DualSplit reclaims the full 364 px canvas height (y = 52..416) when not
    // armed, mirroring `core-home-global.png`. Zoomed views & armed latch retain
    // the 40 px control bar at y = 52..92.
    // -----------------------------------------------------------------------
    if armed {
        b.fill(RectI16::new(0, BODY_Y, SCREEN_W, 40), BG_PANEL);
        b.fill(RectI16::new(0, BODY_Y + 39, SCREEN_W, 1), BORDER_HAIRLINE);

        let staged_r = snap.arm_mute_latch.staged_rack_toggle_mask.count_ones();
        let staged_t: u32 = snap
            .arm_mute_latch
            .staged_track_toggle_masks
            .iter()
            .map(|m| m.count_ones())
            .sum();
        let banner = RectI16::new(4, BODY_Y, 540, 40);
        b.fill_rounded(banner, 4, SURFACE_2);
        b.stroke_rounded(banner, 4, 1, ACCENT_AMBER);
        b.styled_text(
            RectI16::new(12, BODY_Y + 10, 524, 20),
            format!("ARM MUTE LATCH · STAGED R:{staged_r} T:{staged_t} · TAP PADS TO STAGE"),
            UiTextStyle::BodyStrong,
            UiTextAlign::Left,
            ACCENT_AMBER,
        );
        b.semantic_button(
            RectI16::new(550, BODY_Y, 120, 40),
            "COMMIT",
            true,
            ACCENT_GREEN,
            UiMsg::ArmMuteCommit,
        );
        b.matte_button(
            RectI16::new(674, BODY_Y, 122, 40),
            "CANCEL",
            false,
            UiMsg::ArmMuteCancel,
        );
    } else if matches!(
        ui.home_mode,
        HomeViewMode::Tracks4x4 | HomeViewMode::Racks4x4
    ) {
        b.fill(RectI16::new(0, BODY_Y, SCREEN_W, 40), BG_PANEL);
        b.fill(RectI16::new(0, BODY_Y + 39, SCREEN_W, 1), BORDER_HAIRLINE);

        let modes: [(HomeViewMode, &str, i16, u16); 4] = [
            (HomeViewMode::DualSplit, "DUAL", 4, 62),
            (HomeViewMode::Tracks4x4, "TRACKS", 70, 74),
            (HomeViewMode::Racks4x4, "RACKS", 148, 68),
            (HomeViewMode::PerfStrip, "STRIP", 220, 62),
        ];
        for (mode, lbl, x, w) in modes {
            b.matte_button(
                RectI16::new(x, BODY_Y, w, 40),
                lbl,
                ui.home_mode == mode,
                UiMsg::SetHomeViewMode(mode),
            );
        }

        let pad_mode_lbl = match snap.focus.pad_mode {
            PadMode::TrackTrigger => "PAD: TRIG",
            PadMode::Mute => "PAD: MUTE",
            PadMode::Slice => "PAD: SLICE",
            PadMode::Chromatic => "PAD: SCALE",
            PadMode::StepSelect => "PAD: POLY",
            PadMode::Pattern => "PAD: PAT",
            PadMode::Scene => "PAD: SCENE",
            PadMode::RackSelect => "PAD: RACK",
        };
        b.semantic_button(
            RectI16::new(286, BODY_Y, 104, 40),
            pad_mode_lbl,
            snap.focus.pad_mode == PadMode::Mute,
            ACCENT_RED,
            UiMsg::Surface(sp16_core::SurfaceAction::ToggleMuteMode),
        );

        let root_str = NOTE_NAMES[usize::from(snap.scale_chord.root_note % 12)];
        let sc_label = if snap.scale_chord.enabled {
            format!("{root_str} {}", snap.scale_chord.scale.label())
        } else {
            "SCALE: OFF".to_owned()
        };
        b.matte_button(
            RectI16::new(394, BODY_Y, 126, 40),
            sc_label,
            snap.scale_chord.enabled,
            UiMsg::OpenScalePopup,
        );

        b.matte_button(
            RectI16::new(524, BODY_Y, 108, 40),
            "LATCH",
            false,
            UiMsg::ToggleArmMuteLatch,
        );

        b.icon_button(
            RectI16::new(636, BODY_Y, 110, 40),
            UiIcon::Folder,
            "SAMPLES",
            false,
            ACCENT_BLUE,
            UiMsg::OpenSampleBrowser,
        );

        let focus = format!("R{:02}·T{:02}", focused_r + 1, sel_t + 1);
        b.styled_text(
            RectI16::new(750, BODY_Y + 11, 46, 18),
            focus,
            UiTextStyle::Badge,
            UiTextAlign::Right,
            TEXT_SECONDARY,
        );
    }

    // -----------------------------------------------------------------------
    // Main Body Region
    // -----------------------------------------------------------------------
    match ui.home_mode {
        HomeViewMode::DualSplit => {
            render_dual_split_panes(b, snap, telemetry, focused_r, sel_t, armed);
        }
        HomeViewMode::Tracks4x4 | HomeViewMode::Racks4x4 => {
            render_zoomed_home_grid(b, snap, telemetry, ui, focused_r, sel_t, rack_model);
        }
        HomeViewMode::PerfStrip => {}
    }
}

fn draw_compact_header_pill(
    b: &mut PlanBuilder,
    rect: RectI16,
    label: &str,
    active: bool,
    action: UiMsg,
) {
    b.fill_rounded(rect, 3, if active { SURFACE_3 } else { BG_PANEL });
    b.stroke_rounded(
        rect,
        3,
        1,
        if active { ACCENT_BLUE } else { BORDER_HAIRLINE },
    );
    b.styled_text(
        rect,
        label,
        UiTextStyle::Caption,
        UiTextAlign::Center,
        if active { TEXT_PRIMARY } else { TEXT_MUTED },
    );
    b.add_compact_target(rect, action);
}

fn render_dual_split_panes(
    b: &mut PlanBuilder,
    snap: &AppSnapshot,
    telemetry: &TelemetrySnapshot,
    focused_r: usize,
    sel_t: usize,
    armed: bool,
) {
    let active_rack_count = snap.racks.iter().filter(|r| !r.mute).count();
    let rack_model = &snap.racks[focused_r];
    let left_focused = snap.rack_layer_view || snap.focus.pad_mode == PadMode::RackSelect;

    let (frame_y, frame_h, header_y, grid_y0, tile_h): (i16, u16, i16, i16, u16) = if armed {
        (BODY_Y + 42, 296, BODY_Y + 46, BODY_Y + 62, 68)
    } else {
        (BODY_Y + 4, 338, BODY_Y + 9, BODY_Y + 30, 72)
    };
    let gap: i16 = 4;

    // -----------------------------------------------------------------------
    // Left Pane: ALL 16 Racks 4x4 (x = 6..396)
    // -----------------------------------------------------------------------
    let left_frame = RectI16::new(6, frame_y, 390, frame_h);
    b.fill_rounded(left_frame, 4, BG_GRAPH);
    b.stroke_rounded(
        left_frame,
        4,
        if left_focused { 2 } else { 1 },
        if left_focused {
            ACCENT_BLUE
        } else {
            BORDER_HAIRLINE
        },
    );
    b.styled_text(
        RectI16::new(14, header_y, 230, 16),
        format!("RACKS ({active_rack_count} ACTIVE)"),
        UiTextStyle::Badge,
        UiTextAlign::Left,
        if left_focused {
            ACCENT_BLUE
        } else {
            TEXT_SECONDARY
        },
    );
    if !armed {
        draw_compact_header_pill(
            b,
            RectI16::new(288, frame_y + 4, 50, 18),
            "RACKS",
            false,
            UiMsg::SetHomeViewMode(HomeViewMode::Racks4x4),
        );
        draw_compact_header_pill(
            b,
            RectI16::new(342, frame_y + 4, 48, 18),
            "LATCH",
            false,
            UiMsg::ToggleArmMuteLatch,
        );
    }

    let tile_w: u16 = 92;
    for row in 0..4usize {
        let hw_row = 3 - row;
        for col in 0..4usize {
            let idx = hw_row * 4 + col;
            let r_id = RackId::clamped(idx as u8);
            let rack = &snap.racks[idx];
            let rc = rack_color(idx);
            let rc_dim = rack_color_dim(idx);
            let is_focused = idx == focused_r;
            let staged = snap.arm_mute_latch.armed && snap.arm_mute_latch.is_rack_staged(r_id);
            let loaded_tracks = rack.tracks.iter().filter(|t| t.sample_id.is_some()).count();
            let fx_count = rack.fx_slots.iter().filter(|s| !s.is_empty()).count()
                + rack
                    .tracks
                    .iter()
                    .flat_map(|t| t.fx_slots.iter())
                    .filter(|s| !s.is_empty())
                    .count();

            let x = 11 + (col as i16) * (tile_w as i16 + gap);
            let y = grid_y0 + (row as i16) * (tile_h as i16 + gap);
            let rect = RectI16::new(x, y, tile_w, tile_h);

            let has_content = loaded_tracks > 0 || fx_count > 0;
            let fill = if !rack.mute {
                if left_focused {
                    RACK_ACTIVE_TINT
                } else {
                    ColorRgba8::rgb(23, 40, 38)
                }
            } else {
                TILE_EMPTY_BG
            };
            b.fill_rounded(rect, 3, fill);
            let border = if staged {
                ACCENT_AMBER
            } else if is_focused {
                ACCENT_BLUE
            } else {
                BORDER_HAIRLINE
            };
            b.stroke_rounded(
                rect,
                3,
                if is_focused && left_focused { 2 } else { 1 },
                border,
            );

            let badge_rect = RectI16::new(x + 4, y + 4, 34, 16);
            let badge_active = !rack.mute;
            b.fill_rounded(badge_rect, 2, if badge_active { rc } else { rc_dim });
            let rack_tag = if snap.arm_mute_latch.armed && snap.arm_mute_latch.is_rack_staged(r_id)
            {
                format!("R{:02}", idx + 1)
            } else if telemetry.is_rack_zero_cost(idx) {
                format!("R{:02}Z", idx + 1)
            } else {
                format!("R{:02}", idx + 1)
            };
            b.styled_text(
                badge_rect,
                rack_tag,
                UiTextStyle::Badge,
                UiTextAlign::Center,
                if badge_active { BG_CANVAS } else { TEXT_MUTED },
            );

            let show_play = !staged && !rack.mute && snap.playing;
            if staged {
                let stg = RectI16::new(x + 50, y + 4, 36, 15);
                b.fill_rounded(stg, 2, SURFACE_3);
                b.styled_text(
                    stg,
                    "STG",
                    UiTextStyle::Caption,
                    UiTextAlign::Center,
                    ACCENT_AMBER,
                );
            } else if show_play {
                let play = RectI16::new(x + 48, y + 4, 38, 15);
                b.styled_text(
                    play,
                    "PLAY",
                    UiTextStyle::Caption,
                    UiTextAlign::Center,
                    ACCENT_GREEN,
                );
            } else if rack.mute {
                b.styled_text(
                    RectI16::new(x + 42, y + 4, 44, 15),
                    "OFF",
                    UiTextStyle::Caption,
                    UiTextAlign::Right,
                    TEXT_MUTED,
                );
            }

            b.styled_text(
                RectI16::new(x + 5, y + 24, tile_w - 10, 16),
                rack.name.clone(),
                UiTextStyle::BodyStrong,
                UiTextAlign::Left,
                if !rack.mute { TEXT_PRIMARY } else { TEXT_MUTED },
            );

            if has_content {
                b.styled_text(
                    RectI16::new(x + 5, y + 44, tile_w - 10, 14),
                    format!("{loaded_tracks}T · {fx_count}FX"),
                    UiTextStyle::Caption,
                    UiTextAlign::Left,
                    if rack.mute {
                        TEXT_MUTED
                    } else {
                        TEXT_SECONDARY
                    },
                );
            }

            let vu_bar = RectI16::new(x + 6, y + tile_h as i16 - 11, tile_w - 12, 6);
            b.fill_rounded(vu_bar, 1, SURFACE_3);
            let vu = if rack.mute {
                0
            } else {
                telemetry.rack_vu[idx].min(100)
            };
            if vu > 0 {
                let fill_w = ((u32::from(vu_bar.w) * u32::from(vu)) / 100) as u16;
                if fill_w > 0 {
                    b.fill_rounded(
                        RectI16::new(vu_bar.x, vu_bar.y, fill_w.max(1), vu_bar.h),
                        1,
                        ACCENT_GREEN,
                    );
                }
            }

            let action = if snap.arm_mute_latch.armed || snap.focus.pad_mode == PadMode::Mute {
                UiMsg::ToggleRackMute(r_id)
            } else {
                UiMsg::SelectMiniRack(r_id)
            };
            b.add_target(rect, action);
        }
    }

    // -----------------------------------------------------------------------
    // Right Pane: Focused Rack's 16 Tracks 4x4 (x = 404..794)
    // -----------------------------------------------------------------------
    let right_frame = RectI16::new(404, frame_y, 390, frame_h);
    b.fill_rounded(right_frame, 4, BG_GRAPH);
    b.stroke_rounded(
        right_frame,
        4,
        if left_focused { 1 } else { 2 },
        if left_focused {
            BORDER_HAIRLINE
        } else {
            ACCENT_BLUE
        },
    );
    let rack_tag = format!("R{:02}", focused_r + 1);
    let right_title = if rack_model.name == rack_tag {
        format!("TRACKS · {rack_tag}")
    } else {
        format!("TRACKS · {rack_tag} {}", rack_model.name)
    };
    b.styled_text(
        RectI16::new(412, header_y, 212, 16),
        right_title,
        UiTextStyle::Badge,
        UiTextAlign::Left,
        if left_focused {
            TEXT_SECONDARY
        } else {
            ACCENT_BLUE
        },
    );
    if !armed {
        draw_compact_header_pill(
            b,
            RectI16::new(628, frame_y + 4, 54, 18),
            "TRACKS",
            false,
            UiMsg::SetHomeViewMode(HomeViewMode::Tracks4x4),
        );
        draw_compact_header_pill(
            b,
            RectI16::new(686, frame_y + 4, 48, 18),
            "SMPL",
            false,
            UiMsg::OpenSampleBrowser,
        );
        b.styled_text(
            RectI16::new(738, header_y, 50, 16),
            format!("BAR {}/4", telemetry.beat.clamp(1, 4)),
            UiTextStyle::Caption,
            UiTextAlign::Right,
            TEXT_MUTED,
        );
    } else {
        b.styled_text(
            RectI16::new(676, header_y, 112, 16),
            format!("T{:02} · BAR {}/4", sel_t + 1, telemetry.beat.clamp(1, 4)),
            UiTextStyle::Caption,
            UiTextAlign::Right,
            TEXT_MUTED,
        );
    }

    let t_tile_w: u16 = 92;
    for row in 0..4usize {
        let hw_row = 3 - row;
        for col in 0..4usize {
            let idx = hw_row * 4 + col;
            let t_id = TrackId::clamped(idx as u8);
            let trk = &rack_model.tracks[idx];
            let is_sel = idx == sel_t;
            let loaded = trk.sample_id.is_some();
            let staged = snap.arm_mute_latch.armed
                && snap
                    .arm_mute_latch
                    .is_track_staged(snap.focus.focused_rack, t_id);
            let fx_cnt = trk.fx_slots.iter().filter(|s| !s.is_empty()).count();

            let x = 409 + (col as i16) * (t_tile_w as i16 + gap);
            let y = grid_y0 + (row as i16) * (tile_h as i16 + gap);
            let rect = RectI16::new(x, y, t_tile_w, tile_h);

            let tc = rack_color(idx);
            let empty_trk_bg = if left_focused {
                TILE_EMPTY_BG
            } else {
                SURFACE_2
            };
            let fill = if staged {
                SURFACE_3
            } else if loaded && !trk.mute {
                blend_over(
                    empty_trk_bg,
                    with_alpha(tc, if left_focused { 18 } else { 42 }),
                )
            } else {
                empty_trk_bg
            };
            b.fill_rounded(rect, 3, fill);
            let border = if staged {
                ACCENT_AMBER
            } else if is_sel {
                ACCENT_BLUE
            } else {
                BORDER_HAIRLINE
            };
            b.stroke_rounded(
                rect,
                3,
                if is_sel && !left_focused { 2 } else { 1 },
                border,
            );

            let chip_col = if loaded && !trk.mute {
                rack_color(idx)
            } else {
                rack_color_dim(idx)
            };
            let chip_rect = RectI16::new(x + 4, y + 4, 22, 15);
            b.fill_rounded(chip_rect, 2, chip_col);
            b.styled_text(
                chip_rect,
                format!("{:02}", idx + 1),
                UiTextStyle::Caption,
                UiTextAlign::Center,
                if loaded && !trk.mute {
                    BG_CANVAS
                } else {
                    TEXT_SECONDARY
                },
            );
            if staged || loaded {
                let src_tag = if staged { "STG" } else { "SMPL" };
                let src_color = if staged {
                    ACCENT_AMBER
                } else if !trk.mute {
                    TEXT_SECONDARY
                } else {
                    TEXT_MUTED
                };
                b.styled_text(
                    RectI16::new(x + 30, y + 4, 48, 14),
                    src_tag,
                    UiTextStyle::Caption,
                    UiTextAlign::Left,
                    src_color,
                );
            }

            if loaded {
                b.styled_text(
                    RectI16::new(x + 4, y + 25, t_tile_w - 28, 18),
                    compact_sample_name(&trk.sample_id, 10),
                    UiTextStyle::Body,
                    UiTextAlign::Left,
                    if !trk.mute { TEXT_PRIMARY } else { TEXT_MUTED },
                );

                let meta_y = y + tile_h as i16 - 25;
                b.styled_text(
                    RectI16::new(x + 5, meta_y, 30, 15),
                    format!("P{:02}", rack_model.active_pattern + 1),
                    UiTextStyle::Caption,
                    UiTextAlign::Left,
                    if !trk.mute {
                        TEXT_SECONDARY
                    } else {
                        TEXT_MUTED
                    },
                );
            }
            let meta_y = y + tile_h as i16 - 25;
            if fx_cnt > 0 && loaded {
                let pill = RectI16::new(x + 36, meta_y - 1, 28, 16);
                b.fill_rounded(pill, 3, ACCENT_BLUE);
                b.styled_text(
                    pill,
                    format!("{fx_cnt}FX"),
                    UiTextStyle::Caption,
                    UiTextAlign::Center,
                    BG_CANVAS,
                );
            }

            let meter_rect = RectI16::new(
                x + t_tile_w as i16 - 9,
                y + 22,
                5,
                tile_h.saturating_sub(33),
            );
            if loaded && !trk.mute {
                b.led_meter(
                    meter_rect,
                    f32::from(telemetry.track_vu[idx].min(100)) / 100.0,
                    f32::from(telemetry.track_peak_hold[idx].min(100)) / 100.0,
                    ACCENT_GREEN,
                    ACCENT_AMBER,
                    ACCENT_RED,
                );
            } else {
                b.led_meter(meter_rect, 0.0, 0.0, SURFACE_3, SURFACE_3, SURFACE_3);
            }

            let action = if snap.arm_mute_latch.armed || snap.focus.pad_mode == PadMode::Mute {
                UiMsg::ToggleTrackMute(t_id)
            } else {
                UiMsg::TapMatrixCell(idx as u8)
            };
            b.add_target(rect, action);
        }
    }
}

fn render_zoomed_home_grid(
    b: &mut PlanBuilder,
    snap: &AppSnapshot,
    telemetry: &TelemetrySnapshot,
    ui: &UiState,
    focused_r: usize,
    sel_t: usize,
    rack_model: &sp16_model::RackModel,
) {
    let tile_w: u16 = 195;
    let tile_h: u16 = 72;
    let gap: i16 = 4;
    let start_y = BODY_Y + 44; // 96

    for row in 0..4usize {
        let hw_row = 3 - row;
        for col in 0..4usize {
            let idx = hw_row * 4 + col;
            let x = 4 + (col as i16) * (tile_w as i16 + gap);
            let y = start_y + (row as i16) * (tile_h as i16 + gap);
            let rect = RectI16::new(x, y, tile_w, tile_h);

            if ui.home_mode == HomeViewMode::Racks4x4 || snap.rack_layer_view {
                let rack = &snap.racks[idx];
                let rc = rack_color(idx);
                let is_foc = idx == focused_r;
                let is_zc = telemetry.is_rack_zero_cost(idx);
                b.fill_rounded(
                    rect,
                    4,
                    if rack.mute {
                        TILE_EMPTY_BG
                    } else {
                        RACK_ACTIVE_TINT
                    },
                );
                b.stroke_rounded(
                    rect,
                    4,
                    1,
                    if is_foc { ACCENT_BLUE } else { BORDER_HAIRLINE },
                );
                b.fill_rounded(
                    RectI16::new(x + 2, y + 4, 4, tile_h - 8),
                    2,
                    if rack.mute { rack_color_dim(idx) } else { rc },
                );
                b.styled_text(
                    RectI16::new(x + 12, y + 8, 150, 20),
                    format!("R{:02} · {}", idx + 1, rack.name),
                    UiTextStyle::BodyStrong,
                    UiTextAlign::Left,
                    if rack.mute { TEXT_MUTED } else { TEXT_PRIMARY },
                );
                b.styled_text(
                    RectI16::new(x + 12, y + 32, 160, 16),
                    if is_zc {
                        "MUTED 0% CPU".to_owned()
                    } else {
                        format!("P{:02} · ACTIVE", rack.active_pattern + 1)
                    },
                    UiTextStyle::Caption,
                    UiTextAlign::Left,
                    if is_zc { ACCENT_AMBER } else { TEXT_SECONDARY },
                );
                b.meter_bar_h(
                    RectI16::new(x + 12, y + 58, tile_w - 24, 6),
                    if rack.mute { 0 } else { telemetry.rack_vu[idx] },
                    Some(ACCENT_GREEN),
                );
            } else {
                let trk = &rack_model.tracks[idx];
                let tc = rack_color(idx);
                let is_sel = idx == sel_t;
                let loaded = trk.sample_id.is_some();
                let fx_cnt = trk.fx_slots.iter().filter(|s| !s.is_empty()).count();
                b.fill_rounded(
                    rect,
                    4,
                    if loaded && !trk.mute {
                        TRACK_LOADED_TINT
                    } else {
                        TILE_EMPTY_BG
                    },
                );
                b.stroke_rounded(
                    rect,
                    4,
                    1,
                    if is_sel { ACCENT_BLUE } else { BORDER_HAIRLINE },
                );
                b.fill_rounded(
                    RectI16::new(x + 2, y + 4, 4, tile_h - 8),
                    2,
                    if loaded && !trk.mute {
                        tc
                    } else {
                        rack_color_dim(idx)
                    },
                );
                let title = if loaded {
                    compact_sample_name(&trk.sample_id, 14)
                } else {
                    trk.name.clone()
                };
                b.styled_text(
                    RectI16::new(x + 12, y + 8, 150, 20),
                    format!("T{:02} · {title}", idx + 1),
                    UiTextStyle::BodyStrong,
                    UiTextAlign::Left,
                    if trk.mute { TEXT_MUTED } else { TEXT_PRIMARY },
                );
                b.styled_text(
                    RectI16::new(x + 12, y + 34, 150, 16),
                    format!("P{:02} · {}FX", rack_model.active_pattern + 1, fx_cnt),
                    UiTextStyle::Caption,
                    UiTextAlign::Left,
                    TEXT_SECONDARY,
                );
                b.stereo_meter_v(
                    RectI16::new(x + tile_w as i16 - 14, y + 8, 8, tile_h - 16),
                    telemetry.track_vu[idx],
                    telemetry.track_vu_r[idx],
                    telemetry.track_peak_hold[idx],
                    trk.mute,
                );
            }

            b.add_target(rect, UiMsg::TapMatrixCell(idx as u8));
        }
    }
}
