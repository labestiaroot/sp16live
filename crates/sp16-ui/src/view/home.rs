//! Pixel-perfect `sixteen-ui` Dual-Pane Home / Perform view (`core-home-global.png` craft).
//!
//! Default `DualSplit` shows ALL 16 Racks (4x4 left pane inside clean `#569DFF` frame,
//! subtle dark-emerald active rack tint, `[R01]` badge + `PLAY`, slim emerald level bar)
//! and focused Rack's 16 Tracks (4x4 right pane, subtle warm tint on loaded tracks, `[01]` +
//! `SMPL`, clean sample name with generous margin before right-edge slim `LedMeter`,
//! `P01` + `[1FX]` blue pill).

use sp16_core::{PadMode, RackId, TrackId, RACK_COUNT};
use sp16_model::AppSnapshot;

use crate::msg::{HomeViewMode, UiState};
use crate::theme::{
    rack_color, rack_color_dim, ACCENT_AMBER, ACCENT_BLUE, ACCENT_GREEN, ACCENT_MOD, ACCENT_RED,
    BG_CANVAS, BG_CARD_SEL, BG_GRAPH, BG_PANEL, BORDER_HAIRLINE, RACK_ACTIVE_TINT, SURFACE_2,
    SURFACE_3, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, TILE_EMPTY_BG, TRACK_LOADED_TINT,
};
use crate::view::{compact_sample_name, PlanBuilder, TelemetrySnapshot, BODY_Y};
use crate::{RectI16, UiIcon, UiMsg, UiTextAlign, UiTextStyle, SCREEN_W};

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
    // Calm Matte Performance Control Strip (y = 52..96, h = 44 px)
    // -----------------------------------------------------------------------
    b.fill(RectI16::new(0, BODY_Y, SCREEN_W, 44), BG_PANEL);
    b.fill(RectI16::new(0, BODY_Y + 43, SCREEN_W, 1), BORDER_HAIRLINE);

    if armed {
        let staged_r = snap.arm_mute_latch.staged_rack_toggle_mask.count_ones();
        let staged_t: u32 = snap
            .arm_mute_latch
            .staged_track_toggle_masks
            .iter()
            .map(|m| m.count_ones())
            .sum();
        let banner = RectI16::new(4, BODY_Y + 2, 540, 40);
        b.fill_rounded(banner, 4, SURFACE_2);
        b.stroke_rounded(banner, 4, 1, ACCENT_AMBER);
        b.styled_text(
            RectI16::new(12, BODY_Y + 12, 524, 20),
            format!("ARM MUTE LATCH · STAGED R:{staged_r} T:{staged_t} · TAP PADS TO STAGE"),
            UiTextStyle::BodyStrong,
            UiTextAlign::Left,
            ACCENT_AMBER,
        );
        b.semantic_button(
            RectI16::new(550, BODY_Y + 2, 120, 40),
            "COMMIT",
            true,
            ACCENT_GREEN,
            UiMsg::ArmMuteCommit,
        );
        b.matte_button(
            RectI16::new(674, BODY_Y + 2, 122, 40),
            "CANCEL",
            false,
            UiMsg::ArmMuteCancel,
        );
    } else if ui.home_mode == HomeViewMode::DualSplit {
        // Mode switcher pills: [DUAL] [TRACKS] [RACKS] [STRIP] (#569DFF ONLY on active)
        let modes: [(HomeViewMode, &str, i16, u16); 4] = [
            (HomeViewMode::DualSplit, "DUAL", 4, 68),
            (HomeViewMode::Tracks4x4, "TRACKS", 76, 80),
            (HomeViewMode::Racks4x4, "RACKS", 160, 74),
            (HomeViewMode::PerfStrip, "STRIP", 238, 72),
        ];
        for (mode, lbl, x, w) in modes {
            b.matte_button(
                RectI16::new(x, BODY_Y + 2, w, 40),
                lbl,
                ui.home_mode == mode,
                UiMsg::SetHomeViewMode(mode),
            );
        }

        // Pad Mode Indicator Badge (calm matte at rest, red ONLY when PadMode::Mute)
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
            RectI16::new(316, BODY_Y + 2, 108, 40),
            pad_mode_lbl,
            snap.focus.pad_mode == PadMode::Mute,
            ACCENT_RED,
            UiMsg::Surface(sp16_core::SurfaceAction::ToggleMuteMode),
        );

        // Scale/Chord pill (calm matte at rest, #569DFF when enabled)
        let root_str = NOTE_NAMES[usize::from(snap.scale_chord.root_note % 12)];
        let sc_label = if snap.scale_chord.enabled {
            format!("{root_str} {}", snap.scale_chord.scale.label())
        } else {
            "SCALE: OFF".to_owned()
        };
        b.matte_button(
            RectI16::new(428, BODY_Y + 2, 128, 40),
            sc_label,
            snap.scale_chord.enabled,
            UiMsg::ToggleScaleChordEnabled,
        );

        // ARM MUTE LATCH pill (calm matte at rest!)
        b.matte_button(
            RectI16::new(560, BODY_Y + 2, 114, 40),
            "LATCH MUTE",
            false,
            UiMsg::ToggleArmMuteLatch,
        );

        // Quick Browse / Kit-Build button
        b.icon_button(
            RectI16::new(678, BODY_Y + 2, 118, 40),
            UiIcon::Folder,
            "SAMPLES",
            false,
            ACCENT_BLUE,
            UiMsg::OpenSampleBrowser,
        );
    } else {
        // Zoomed Tracks4x4 or Racks4x4 mode: 16 Mini-Racks Bar at y = 52..96
        render_16_mini_racks_bar(b, snap, telemetry);
    }

    // -----------------------------------------------------------------------
    // Main Body Region (y = 96..414, h = 318 px)
    // -----------------------------------------------------------------------
    match ui.home_mode {
        HomeViewMode::DualSplit => {
            render_dual_split_panes(b, snap, telemetry, focused_r, sel_t);
        }
        HomeViewMode::Tracks4x4 | HomeViewMode::Racks4x4 => {
            render_zoomed_home_grid(b, snap, telemetry, ui, focused_r, sel_t, rack_model);
        }
        HomeViewMode::PerfStrip => {}
    }
}

/// Renders the pixel-perfect `core-home-global.png` dual-pane overview:
/// Left 4x4 Racks (R01..R16) + Right 4x4 Tracks (T01..T16 of focused Rack).
fn render_dual_split_panes(
    b: &mut PlanBuilder,
    snap: &AppSnapshot,
    telemetry: &TelemetrySnapshot,
    focused_r: usize,
    sel_t: usize,
) {
    let active_rack_count = snap.racks.iter().filter(|r| !r.mute).count();
    let rack_model = &snap.racks[focused_r];

    // Left Pane Frame: RACKS (x = 4..396, y = 98..414, w = 392, h = 316)
    let left_frame = RectI16::new(4, BODY_Y + 46, 392, 316);
    b.fill_rounded(left_frame, 4, BG_GRAPH);
    b.stroke_rounded(left_frame, 4, 1, ACCENT_BLUE);
    b.styled_text(
        RectI16::new(12, BODY_Y + 50, 250, 16),
        format!("RACKS ({active_rack_count} ACTIVE)"),
        UiTextStyle::Badge,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );
    b.styled_text(
        RectI16::new(268, BODY_Y + 50, 120, 16),
        format!("FOCUSED R{:02}", focused_r + 1),
        UiTextStyle::Caption,
        UiTextAlign::Right,
        TEXT_SECONDARY,
    );

    // Left 4x4 Racks Grid (hardware bottom-to-top: row 0 = R13..R16, row 3 = R01..R04)
    let tile_w: u16 = 92;
    let tile_h: u16 = 69;
    let gap: i16 = 4;
    let grid_y0 = BODY_Y + 70;

    for row in 0..4usize {
        let hw_row = 3 - row;
        for col in 0..4usize {
            let idx = hw_row * 4 + col;
            let r_id = RackId::clamped(idx as u8);
            let rack = &snap.racks[idx];
            let rc = rack_color(idx);
            let is_focused = idx == focused_r;
            let is_zc = telemetry.is_rack_zero_cost(idx);
            let staged = snap.arm_mute_latch.armed && snap.arm_mute_latch.is_rack_staged(r_id);
            let loaded_tracks = rack.tracks.iter().filter(|t| t.sample_id.is_some()).count();
            let fx_count = rack.fx_slots.iter().filter(|s| !s.is_empty()).count()
                + rack
                    .tracks
                    .iter()
                    .flat_map(|t| t.fx_slots.iter())
                    .filter(|s| !s.is_empty())
                    .count();

            let x = 10 + (col as i16) * (tile_w as i16 + gap);
            let y = grid_y0 + (row as i16) * (tile_h as i16 + gap);
            let rect = RectI16::new(x, y, tile_w, tile_h);

            // Calm matte dark-emerald tint on active unmuted racks (`core-home-global.png`)
            let fill = if rack.mute {
                TILE_EMPTY_BG
            } else {
                RACK_ACTIVE_TINT
            };
            b.fill_rounded(rect, 3, fill);
            let border = if staged {
                ACCENT_AMBER
            } else if is_focused {
                ACCENT_BLUE
            } else {
                BORDER_HAIRLINE
            };
            b.stroke_rounded(rect, 3, 1, border);

            // Top rack badge [R01] + status pill (PLAY / ZC / STG / SOLO)
            let badge_rect = RectI16::new(x + 4, y + 4, 34, 15);
            b.fill_rounded(badge_rect, 2, if rack.mute { SURFACE_3 } else { rc });
            let tag = if is_zc {
                format!("R{:02}Z", idx + 1)
            } else {
                format!("R{:02}", idx + 1)
            };
            b.styled_text(
                badge_rect,
                tag,
                UiTextStyle::Badge,
                UiTextAlign::Center,
                if rack.mute { TEXT_MUTED } else { BG_CANVAS },
            );
            let status_txt = if staged {
                "STG"
            } else if is_zc {
                "ZC"
            } else if rack.solo {
                "SOLO"
            } else if snap.playing || !rack.mute {
                "PLAY"
            } else {
                "OFF"
            };
            b.styled_text(
                RectI16::new(x + 42, y + 4, 46, 15),
                status_txt,
                UiTextStyle::Caption,
                UiTextAlign::Right,
                if staged {
                    ACCENT_AMBER
                } else if is_zc {
                    ACCENT_RED
                } else if rack.solo {
                    ACCENT_AMBER
                } else if !rack.mute {
                    ACCENT_GREEN
                } else {
                    TEXT_MUTED
                },
            );

            // Rack title
            b.styled_text(
                RectI16::new(x + 5, y + 23, tile_w - 10, 16),
                rack.name.clone(),
                UiTextStyle::BodyStrong,
                UiTextAlign::Left,
                if rack.mute { TEXT_MUTED } else { TEXT_PRIMARY },
            );

            // Track/FX count or muted zero-cost caption
            let sub_info = if is_zc {
                "MUTED 0% CPU".to_owned()
            } else if loaded_tracks > 0 || fx_count > 0 {
                format!("{loaded_tracks}T · {fx_count}FX")
            } else {
                format!("-- · P{:02}", rack.active_pattern + 1)
            };
            b.styled_text(
                RectI16::new(x + 5, y + 40, tile_w - 10, 14),
                sub_info,
                UiTextStyle::Caption,
                UiTextAlign::Left,
                if is_zc { ACCENT_AMBER } else { TEXT_SECONDARY },
            );

            // Slim horizontal emerald level bar along bottom edge
            b.meter_bar_h(
                RectI16::new(x + 5, y + tile_h as i16 - 8, tile_w - 10, 4),
                if rack.mute { 0 } else { telemetry.rack_vu[idx] },
                Some(ACCENT_GREEN),
            );

            let action = if snap.arm_mute_latch.armed || snap.focus.pad_mode == PadMode::Mute {
                UiMsg::ToggleRackMute(r_id)
            } else {
                UiMsg::SelectMiniRack(r_id)
            };
            b.add_target(rect, action);
        }
    }

    // Right Pane Frame: TRACKS · R01 (x = 402..796, y = 98..414, w = 394, h = 316)
    let right_frame = RectI16::new(402, BODY_Y + 46, 394, 316);
    b.fill_rounded(right_frame, 4, BG_GRAPH);
    b.stroke_rounded(right_frame, 4, 1, BORDER_HAIRLINE);
    let rack_tag = format!("R{:02}", focused_r + 1);
    let right_title = if rack_model.name == rack_tag {
        format!(
            "TRACKS · {rack_tag} · P{:02}",
            rack_model.active_pattern + 1
        )
    } else {
        format!(
            "TRACKS · {rack_tag} {} · P{:02}",
            rack_model.name,
            rack_model.active_pattern + 1
        )
    };
    b.styled_text(
        RectI16::new(410, BODY_Y + 50, 260, 16),
        right_title,
        UiTextStyle::Badge,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    b.styled_text(
        RectI16::new(676, BODY_Y + 50, 112, 16),
        format!("T{:02} · BAR {}/4", sel_t + 1, telemetry.beat.clamp(1, 4)),
        UiTextStyle::Caption,
        UiTextAlign::Right,
        TEXT_MUTED,
    );

    // Right 4x4 Tracks Grid (hardware bottom-to-top: row 0 = T13..T16, row 3 = T01..T04)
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
            let has_clap = trk
                .fx_slots
                .iter()
                .any(|s| s.descriptor.is_some_and(|d| d.is_plugin()));

            let x = 408 + (col as i16) * (t_tile_w as i16 + gap);
            let y = grid_y0 + (row as i16) * (tile_h as i16 + gap);
            let rect = RectI16::new(x, y, t_tile_w, tile_h);

            // Subtle warm charcoal tint on loaded tracks, calm matte dark on empty (`core-home-global.png`)
            let fill = if loaded && !trk.mute {
                TRACK_LOADED_TINT
            } else {
                TILE_EMPTY_BG
            };
            b.fill_rounded(rect, 3, fill);
            let border = if staged {
                ACCENT_AMBER
            } else if is_sel {
                ACCENT_BLUE
            } else {
                SURFACE_3
            };
            b.stroke_rounded(rect, 3, 1, border);

            // Track number chip + source kind (`[01] SMPL`)
            let chip_col = if trk.mute {
                SURFACE_3
            } else if loaded || is_sel {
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
                if (loaded || is_sel) && !trk.mute {
                    BG_CANVAS
                } else {
                    TEXT_SECONDARY
                },
            );
            let src_tag = if staged {
                "STG"
            } else if trk.mute {
                "MUTE"
            } else if has_clap {
                "CLAP"
            } else {
                "SMPL"
            };
            b.styled_text(
                RectI16::new(x + 30, y + 4, 48, 14),
                src_tag,
                UiTextStyle::Caption,
                UiTextAlign::Left,
                if staged {
                    ACCENT_AMBER
                } else if trk.mute {
                    ACCENT_RED
                } else if has_clap {
                    ACCENT_MOD
                } else {
                    TEXT_MUTED
                },
            );

            // Sample / Track title (rect.w == 64 -> 15 px clear margin before right-edge LedMeter!)
            let sample_name = if loaded {
                compact_sample_name(&trk.sample_id, 10)
            } else {
                "----".to_owned()
            };
            b.styled_text(
                RectI16::new(x + 4, y + 23, t_tile_w - 28, 18),
                sample_name,
                UiTextStyle::Body,
                UiTextAlign::Left,
                if trk.mute || !loaded {
                    TEXT_MUTED
                } else {
                    TEXT_PRIMARY
                },
            );

            // Bottom badges: P01 + [1FX] blue pill (`core-home-global.png`)
            b.styled_text(
                RectI16::new(x + 5, y + 48, 30, 15),
                format!("P{:02}", rack_model.active_pattern + 1),
                UiTextStyle::Caption,
                UiTextAlign::Left,
                TEXT_MUTED,
            );
            if fx_cnt > 0 {
                let fx_rect = RectI16::new(x + 36, y + 47, 34, 15);
                b.fill_rounded(fx_rect, 2, BG_CARD_SEL);
                b.styled_text(
                    fx_rect,
                    format!("{fx_cnt}FX"),
                    UiTextStyle::Caption,
                    UiTextAlign::Center,
                    ACCENT_BLUE,
                );
            }

            // Right-edge slim vertical LedMeter (x = tile_x + 84, w = 4, h = 57)
            let lvl = if trk.mute {
                0.0
            } else {
                f32::from(
                    telemetry.track_vu[idx]
                        .max(telemetry.track_vu_r[idx])
                        .min(100),
                ) / 100.0
            };
            let pk = if trk.mute {
                0.0
            } else {
                f32::from(telemetry.track_peak_hold[idx].min(100)) / 100.0
            };
            b.led_meter(
                RectI16::new(x + t_tile_w as i16 - 8, y + 6, 4, tile_h - 12),
                lvl,
                pk,
                ACCENT_GREEN,
                ACCENT_AMBER,
                ACCENT_RED,
            );

            b.add_target(rect, UiMsg::TapMatrixCell(idx as u8));
        }
    }
}

/// Renders the 16 Mini-Racks Bar at `y = 52..96` for zoomed single-layer Home views.
fn render_16_mini_racks_bar(
    b: &mut PlanBuilder,
    snap: &AppSnapshot,
    telemetry: &TelemetrySnapshot,
) {
    let focused_r = snap.focus.focused_rack.index();
    let pill_w: u16 = 48;
    for r in 0..RACK_COUNT {
        let r_id = RackId::clamped(r as u8);
        let rack = &snap.racks[r];
        let x = 4 + (r as i16) * 50;
        let rect = RectI16::new(x, BODY_Y + 2, pill_w, 40);
        let rc = rack_color(r);
        let is_foc = r == focused_r;
        let is_zc = telemetry.is_rack_zero_cost(r);

        b.fill_rounded(rect, 3, if is_foc { BG_CARD_SEL } else { SURFACE_2 });
        b.stroke_rounded(
            rect,
            3,
            1,
            if is_foc { ACCENT_BLUE } else { BORDER_HAIRLINE },
        );
        b.fill(
            RectI16::new(x + 2, BODY_Y + 3, pill_w - 4, 2),
            if rack.mute { rack_color_dim(r) } else { rc },
        );
        let tag = if is_zc {
            format!("R{:02}Z", r + 1)
        } else {
            format!("R{:02}", r + 1)
        };
        b.styled_text(
            RectI16::new(x + 2, BODY_Y + 8, pill_w - 4, 18),
            tag,
            UiTextStyle::Badge,
            UiTextAlign::Center,
            if rack.mute { TEXT_MUTED } else { TEXT_PRIMARY },
        );
        b.meter_bar_h(
            RectI16::new(x + 4, BODY_Y + 33, pill_w - 8, 3),
            if rack.mute { 0 } else { telemetry.rack_vu[r] },
            Some(ACCENT_GREEN),
        );
        b.add_target(rect, UiMsg::SelectMiniRack(r_id));
    }
}

/// Renders zoomed full-width 4x4 Tracks or 4x4 Racks view with instant mode switcher.
fn render_zoomed_home_grid(
    b: &mut PlanBuilder,
    snap: &AppSnapshot,
    telemetry: &TelemetrySnapshot,
    ui: &UiState,
    focused_r: usize,
    sel_t: usize,
    rack_model: &sp16_model::RackModel,
) {
    // Sub-toolbar (y = 98..142, h = 44 px)
    b.fill(RectI16::new(0, BODY_Y + 46, SCREEN_W, 44), BG_PANEL);
    let modes: [(HomeViewMode, &str, i16, u16); 4] = [
        (HomeViewMode::DualSplit, "DUAL", 4, 72),
        (HomeViewMode::Tracks4x4, "TRACKS 4x4", 80, 112),
        (HomeViewMode::Racks4x4, "RACKS 4x4", 196, 108),
        (HomeViewMode::PerfStrip, "PERF STRIP", 308, 108),
    ];
    for (mode, lbl, x, w) in modes {
        b.matte_button(
            RectI16::new(x, BODY_Y + 48, w, 40),
            lbl,
            ui.home_mode == mode,
            UiMsg::SetHomeViewMode(mode),
        );
    }
    b.matte_button(
        RectI16::new(422, BODY_Y + 48, 118, 40),
        "LATCH MUTE",
        false,
        UiMsg::ToggleArmMuteLatch,
    );
    b.matte_button(
        RectI16::new(544, BODY_Y + 48, 122, 40),
        if snap.scale_chord.enabled {
            format!("SCALE: {}", snap.scale_chord.scale.label())
        } else {
            "SCALE: OFF".to_owned()
        },
        snap.scale_chord.enabled,
        UiMsg::ToggleScaleChordEnabled,
    );
    b.icon_button(
        RectI16::new(670, BODY_Y + 48, 126, 40),
        UiIcon::Folder,
        "SAMPLES",
        false,
        ACCENT_BLUE,
        UiMsg::OpenSampleBrowser,
    );

    // Full-width 4x4 Hardware-Ordered Pads (y = 146..414, each 195 x 64 px)
    let tile_w: u16 = 195;
    let tile_h: u16 = 64;
    let gap: i16 = 4;
    let start_y = BODY_Y + 94;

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
                    RectI16::new(x + 12, y + 6, 150, 20),
                    format!("R{:02} · {}", idx + 1, rack.name),
                    UiTextStyle::BodyStrong,
                    UiTextAlign::Left,
                    if rack.mute { TEXT_MUTED } else { TEXT_PRIMARY },
                );
                b.styled_text(
                    RectI16::new(x + 12, y + 28, 160, 16),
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
                    RectI16::new(x + 12, y + 51, tile_w - 24, 5),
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
                    RectI16::new(x + 12, y + 6, 150, 20),
                    format!("T{:02} · {title}", idx + 1),
                    UiTextStyle::BodyStrong,
                    UiTextAlign::Left,
                    if trk.mute { TEXT_MUTED } else { TEXT_PRIMARY },
                );
                b.styled_text(
                    RectI16::new(x + 12, y + 30, 150, 16),
                    format!("P{:02} · {}FX", rack_model.active_pattern + 1, fx_cnt),
                    UiTextStyle::Caption,
                    UiTextAlign::Left,
                    TEXT_SECONDARY,
                );
                b.stereo_meter_v(
                    RectI16::new(x + tile_w as i16 - 14, y + 6, 8, tile_h - 12),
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
