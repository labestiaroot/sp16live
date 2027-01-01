//! Pixel-perfect `sixteen-ui` 64-Step Sequencer + P-Locks + Motion Curve Lane + Euclidean Generator.
//!
//! Calm matte `#1A1E25` surfaces, `1 px` `#2A303B` hairlines, `#569DFF` active focus,
//! `#4ADD8C` playhead, `#FE6270` P-Lock/Motion accents, and real `TrackPatternData`.

use sp16_core::PadMode;
use sp16_model::{AppSnapshot, PatternLaunchScope, StepKind, TrigCondition, MOTION_LANE_COUNT};

use crate::msg::{DragKind, SeqSubmode, UiState};
use crate::theme::{
    rack_color, with_alpha, ACCENT_AMBER, ACCENT_BLUE, ACCENT_GREEN, ACCENT_MOD, BG_GRAPH,
    BG_PANEL, BORDER_HAIRLINE, DSP_COPPER, DSP_COPPER_FILL, GRID_LINE, SURFACE_2, SURFACE_3,
    TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
};
use crate::view::{PlanBuilder, TelemetrySnapshot, BODY_Y};
use crate::{RectI16, UiMsg, UiTextAlign, UiTextStyle, SCREEN_W};

fn cond_label(cond: TrigCondition) -> String {
    match cond {
        TrigCondition::Always => "ALWAYS".to_owned(),
        TrigCondition::Fill => "FILL".to_owned(),
        TrigCondition::NotFill => "!FILL".to_owned(),
        TrigCondition::Pre => "PRE".to_owned(),
        TrigCondition::NotPre => "!PRE".to_owned(),
        TrigCondition::Nei => "NEI".to_owned(),
        TrigCondition::NotNei => "!NEI".to_owned(),
        TrigCondition::First => "1ST".to_owned(),
        TrigCondition::Ratio { num, den } => format!("{num}:{den}"),
    }
}

fn step_col_x(i: usize) -> i16 {
    let group = (i / 4) as i16;
    10 + (i as i16) * 47 + group * 5
}

pub(crate) fn render_sequencer_body(
    b: &mut PlanBuilder,
    snap: &AppSnapshot,
    telemetry: &TelemetrySnapshot,
    ui: &UiState,
) {
    let r_idx = snap.focus.focused_rack.index();
    let t_idx = snap.focus.selected_track.index();
    let rack = &snap.racks[r_idx];
    let trk = &rack.tracks[t_idx];
    let rc = rack_color(r_idx);
    let page = snap.focus.rack_layer.as_u8() & 0x03;
    let pat_data = trk.pattern_or_default(rack.active_pattern);
    let poly_mode = snap.focus.pad_mode == PadMode::StepSelect;
    let pat_mode = snap.focus.pad_mode == PadMode::Pattern;

    // -----------------------------------------------------------------------
    // Compact top toolbar (y=54..88, h=34)
    // -----------------------------------------------------------------------
    b.fill(RectI16::new(0, BODY_Y, SCREEN_W, 40), BG_PANEL);
    b.fill(RectI16::new(0, BODY_Y + 39, SCREEN_W, 1), BORDER_HAIRLINE);

    let track_chip = RectI16::new(6, BODY_Y, 92, 40);
    b.fill_rounded(track_chip, 4, SURFACE_2);
    b.stroke_rounded(track_chip, 4, 1, with_alpha(rc, 170));
    b.styled_text(
        track_chip,
        format!("{:02} T{:02}", r_idx + 1, t_idx + 1),
        UiTextStyle::Caption,
        UiTextAlign::Center,
        TEXT_PRIMARY,
    );

    if poly_mode {
        b.label(
            RectI16::new(104, BODY_Y + 10, 300, 16),
            format!(
                "POLYMETER · LEN {} · TAP STEP TO SET END",
                trk.pattern_length
            ),
            ACCENT_AMBER,
            crate::FontSize::Badge,
        );
        b.matte_button(
            RectI16::new(430, BODY_Y, 70, 40),
            "LEN -1",
            false,
            UiMsg::AdjustTrackPatternLength(-1),
        );
        b.matte_button(
            RectI16::new(504, BODY_Y, 70, 40),
            "LEN +1",
            false,
            UiMsg::AdjustTrackPatternLength(1),
        );
        b.semantic_button(
            RectI16::new(700, BODY_Y, 94, 40),
            "DONE",
            true,
            ACCENT_GREEN,
            UiMsg::TogglePolymeterBanner,
        );
    } else if pat_mode {
        b.styled_text(
            RectI16::new(104, BODY_Y + 10, 170, 16),
            format!(
                "PATTERN SCOPE: {}",
                snap.pattern_launch_scope.as_str().to_ascii_uppercase()
            ),
            UiTextStyle::Caption,
            UiTextAlign::Left,
            ACCENT_BLUE,
        );
        for (i, (scope, lbl)) in [
            (PatternLaunchScope::All, "ALL"),
            (PatternLaunchScope::Rack, "RACK"),
            (PatternLaunchScope::Track, "TRACK"),
        ]
        .iter()
        .enumerate()
        {
            b.matte_button(
                RectI16::new(280 + (i as i16) * 72, BODY_Y, 68, 40),
                *lbl,
                snap.pattern_launch_scope == *scope,
                UiMsg::SetPatternLaunchScope(*scope),
            );
        }
        b.semantic_button(
            RectI16::new(500, BODY_Y, 110, 40),
            "COMMIT",
            true,
            ACCENT_GREEN,
            UiMsg::CommitQueuedPatterns,
        );
        b.matte_button(
            RectI16::new(614, BODY_Y, 84, 40),
            "EXIT",
            false,
            UiMsg::SetPatternHold(false),
        );
    } else {
        for p in 0..4u8 {
            b.matte_button_compact(
                RectI16::new(104 + (p as i16) * 42, BODY_Y, 38, 40),
                format!("B{}", p + 1),
                page == p,
                UiMsg::SetSequencerPage(p),
            );
        }
        b.matte_button(
            RectI16::new(274, BODY_Y, 76, 40),
            format!("LEN {}", trk.pattern_length),
            trk.pattern_length != 16,
            UiMsg::TogglePolymeterBanner,
        );
        b.matte_button(
            RectI16::new(354, BODY_Y, 48, 40),
            format!("P{:02}", rack.active_pattern + 1),
            false,
            UiMsg::SetPatternHold(true),
        );
        let submodes: [(SeqSubmode, &str, i16, u16); 4] = [
            (SeqSubmode::Steps, "STEPS", 404, 74),
            (SeqSubmode::PLocks, "P-LOCK", 482, 78),
            (SeqSubmode::Motion, "MOTION", 564, 82),
            (SeqSubmode::Euclid, "EUCLID", 650, 76),
        ];
        for (sm, lbl, x, w) in submodes {
            b.matte_button(
                RectI16::new(x, BODY_Y, w, 40),
                lbl,
                ui.seq_submode == sm,
                UiMsg::SetSeqSubmode(sm),
            );
        }
        b.semantic_button(
            RectI16::new(734, BODY_Y, 60, 40),
            "REC",
            snap.motion_rec_armed,
            ACCENT_AMBER,
            UiMsg::ToggleMotionRecord,
        );
    }

    // -----------------------------------------------------------------------
    // 16-Step Primary Grid (y=94..234, h=140)
    // -----------------------------------------------------------------------
    let grid_y0 = BODY_Y + 42;
    let col_w: u16 = 44;
    let col_h: u16 = 140;

    for i in 0..16usize {
        let x = step_col_x(i);
        let rect = RectI16::new(x, grid_y0, col_w, col_h);
        let abs_step = (usize::from(page) * 16 + i).min(63) as u8;
        let step_data = &pat_data.steps[usize::from(abs_step)];
        let in_length = (abs_step + 1) <= trk.pattern_length;
        let is_selected = abs_step == ui.seq_selected_step;
        let is_playhead = snap.playing && telemetry.playhead_step == abs_step;
        let has_plock = step_data.p_locks.iter().any(Option::is_some);

        if pat_mode {
            let p_idx = i as u8;
            let is_cur = rack.active_pattern == p_idx;
            let is_queued = rack.queued_pattern == Some(p_idx);
            let border = if is_queued {
                ACCENT_GREEN
            } else if is_cur {
                ACCENT_BLUE
            } else {
                BORDER_HAIRLINE
            };
            b.studio_card(rect, is_cur || is_queued, border);
            b.styled_text(
                RectI16::new(x + 2, grid_y0 + 10, col_w - 4, 18),
                format!("P{:02}", p_idx + 1),
                UiTextStyle::BodyStrong,
                UiTextAlign::Center,
                TEXT_PRIMARY,
            );
            b.styled_text(
                RectI16::new(x + 2, grid_y0 + 56, col_w - 4, 14),
                if is_queued {
                    "Q"
                } else if is_cur {
                    "ON"
                } else {
                    ""
                },
                UiTextStyle::Caption,
                UiTextAlign::Center,
                if is_queued { ACCENT_GREEN } else { ACCENT_BLUE },
            );
            b.add_target(rect, UiMsg::QueuePattern(p_idx));
            continue;
        }

        if poly_mode {
            let len_target = (usize::from(page) * 16 + i + 1).min(64) as u8;
            let active_in_len = len_target <= trk.pattern_length;
            let is_end = len_target == trk.pattern_length;
            b.fill_rounded(rect, 4, if active_in_len { SURFACE_3 } else { SURFACE_2 });
            b.stroke_rounded(
                rect,
                4,
                1,
                if is_end {
                    ACCENT_AMBER
                } else {
                    BORDER_HAIRLINE
                },
            );
            b.styled_text(
                RectI16::new(x + 2, grid_y0 + 8, col_w - 4, 14),
                format!("{:02}", abs_step + 1),
                UiTextStyle::Caption,
                UiTextAlign::Center,
                if active_in_len {
                    TEXT_PRIMARY
                } else {
                    TEXT_MUTED
                },
            );
            b.styled_text(
                RectI16::new(x + 2, grid_y0 + 60, col_w - 4, 14),
                if is_end {
                    "END"
                } else if active_in_len {
                    "IN"
                } else {
                    ""
                },
                UiTextStyle::Caption,
                UiTextAlign::Center,
                if is_end { ACCENT_AMBER } else { TEXT_MUTED },
            );
            b.add_target(rect, UiMsg::SetTrackPatternLength(len_target));
            continue;
        }

        let step_led = if step_data.active {
            match step_data.kind {
                StepKind::Accent => ACCENT_AMBER,
                StepKind::Tie => ACCENT_BLUE,
                StepKind::Skip => TEXT_MUTED,
                _ => rc,
            }
        } else {
            SURFACE_3
        };
        let bg = if !in_length {
            with_alpha(SURFACE_2, 180)
        } else if step_data.active {
            SURFACE_3
        } else {
            SURFACE_2
        };
        let border = if is_playhead {
            ACCENT_GREEN
        } else if is_selected {
            ACCENT_BLUE
        } else if !in_length {
            with_alpha(BORDER_HAIRLINE, 120)
        } else {
            BORDER_HAIRLINE
        };

        b.fill_rounded(rect, 4, bg);
        b.stroke_rounded(
            rect,
            4,
            if is_playhead || is_selected { 2 } else { 1 },
            border,
        );

        // Step number
        b.styled_text(
            RectI16::new(x + 2, grid_y0 + 4, col_w - 4, 14),
            format!("{:02}", abs_step + 1),
            UiTextStyle::Caption,
            UiTextAlign::Center,
            if in_length {
                TEXT_SECONDARY
            } else {
                TEXT_MUTED
            },
        );

        // Active trigger pad block
        let pad_rect = RectI16::new(x + 5, grid_y0 + 24, col_w - 10, 62);
        let pad_fill = if step_data.active {
            with_alpha(step_led, if in_length { 210 } else { 90 })
        } else {
            with_alpha(SURFACE_3, if in_length { 255 } else { 120 })
        };
        b.fill_rounded(pad_rect, 4, pad_fill);
        b.stroke_rounded(
            pad_rect,
            4,
            1,
            if step_data.active {
                with_alpha(step_led, 220)
            } else {
                BORDER_HAIRLINE
            },
        );
        if step_data.active {
            let kind = match step_data.kind {
                StepKind::Trigger => "TRG",
                StepKind::Accent => "ACC",
                StepKind::Tie => "TIE",
                StepKind::Skip => "SKP",
                StepKind::Off => "OFF",
            };
            b.styled_text(
                RectI16::new(x + 6, grid_y0 + 46, col_w - 12, 16),
                kind,
                UiTextStyle::Caption,
                UiTextAlign::Center,
                TEXT_PRIMARY,
            );
        } else if !in_length {
            b.fill(
                RectI16::new(x + 10, grid_y0 + 54, col_w - 20, 1),
                with_alpha(TEXT_MUTED, 90),
            );
        }

        // Micro-timing / ratchet indicator dot
        let dot_color = if has_plock {
            ACCENT_MOD
        } else if step_data.ratchet > 1 || step_data.micro_offset != 0 {
            ACCENT_AMBER
        } else {
            with_alpha(TEXT_MUTED, 80)
        };
        let dot_x = x + (col_w as i16 / 2) - 2;
        b.fill_rounded(RectI16::new(dot_x, grid_y0 + 94, 4, 4), 2, dot_color);
        if step_data.ratchet > 1 {
            b.styled_text(
                RectI16::new(x + 2, grid_y0 + 100, col_w - 4, 12),
                format!("{}x", step_data.ratchet),
                UiTextStyle::Caption,
                UiTextAlign::Center,
                ACCENT_AMBER,
            );
        } else if has_plock {
            b.styled_text(
                RectI16::new(x + 2, grid_y0 + 100, col_w - 4, 12),
                "PL",
                UiTextStyle::Caption,
                UiTextAlign::Center,
                ACCENT_MOD,
            );
        }

        // Velocity bar fill proportional to step velocity
        let vel_pct = if step_data.active {
            ((u16::from(step_data.velocity) * 100) / 127) as u8
        } else {
            0
        };
        b.meter_bar_h(
            RectI16::new(x + 5, grid_y0 + col_h as i16 - 10, col_w - 10, 5),
            vel_pct,
            Some(if step_data.active {
                step_led
            } else {
                with_alpha(TEXT_MUTED, 90)
            }),
        );

        let action = if ui.seq_submode == SeqSubmode::PLocks {
            UiMsg::SelectSeqStep(abs_step)
        } else {
            UiMsg::ToggleSeqStep(abs_step)
        };
        b.add_target(rect, action);
    }

    // -----------------------------------------------------------------------
    // Lower Lane (y=240..410, h=170)
    // -----------------------------------------------------------------------
    let lane = RectI16::new(8, BODY_Y + 188, 784, 160);
    b.fill_rounded(lane, 4, BG_PANEL);
    b.stroke_rounded(lane, 4, 1, BORDER_HAIRLINE);

    match ui.seq_submode {
        SeqSubmode::Steps | SeqSubmode::PLocks => {
            render_step_lane(b, pat_data, page, ui.seq_selected_step, lane);
            let insp_y = lane.y + 90;
            b.fill(
                RectI16::new(lane.x + 6, insp_y - 4, lane.w - 12, 1),
                BORDER_HAIRLINE,
            );
            render_step_inspector_strip(b, trk, pat_data, ui.seq_selected_step, lane.x + 6, insp_y);
            if ui.seq_submode == SeqSubmode::PLocks {
                render_plock_mini(b, pat_data, ui.seq_selected_step, lane.x + 430, insp_y);
            }
        }
        SeqSubmode::Motion => {
            render_motion_lane_editor(b, pat_data, page, ui.seq_motion_lane, lane);
        }
        SeqSubmode::Euclid => {
            render_euclidean_panel(b, pat_data, page, ui, lane);
        }
    }
}

fn render_step_lane(
    b: &mut PlanBuilder,
    pat: &sp16_model::TrackPatternData,
    page: u8,
    sel_step: u8,
    panel: RectI16,
) {
    b.styled_text(
        RectI16::new(panel.x + 8, panel.y + 6, 220, 14),
        "VELOCITY / PARAMETER",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    b.styled_text(
        RectI16::new(panel.right() as i16 - 220, panel.y + 6, 212, 14),
        format!("STEP {:02} SELECTED", sel_step.min(63) + 1),
        UiTextStyle::Caption,
        UiTextAlign::Right,
        TEXT_MUTED,
    );

    let bars_y = panel.y + 24;
    let bars_h: u16 = 74;
    for i in 0..16usize {
        let x = step_col_x(i);
        let rect = RectI16::new(x, bars_y, 44, bars_h);
        let abs_step = (usize::from(page) * 16 + i).min(63) as u8;
        let step_data = &pat.steps[usize::from(abs_step)];
        let selected = abs_step == sel_step;
        let active = step_data.active;
        let vel_pct = if active {
            ((u16::from(step_data.velocity) * 100) / 127).max(4) as u8
        } else {
            0
        };
        let fill_h = ((u32::from(bars_h.saturating_sub(8)) * u32::from(vel_pct)) / 100) as u16;

        b.fill_rounded(
            rect,
            3,
            if selected {
                with_alpha(ACCENT_BLUE, 28)
            } else {
                SURFACE_2
            },
        );
        b.stroke_rounded(
            rect,
            3,
            1,
            if selected {
                ACCENT_BLUE
            } else {
                BORDER_HAIRLINE
            },
        );
        if fill_h > 0 {
            let fy = rect.bottom() as i16 - 4 - fill_h as i16;
            let color = if active {
                with_alpha(ACCENT_BLUE, 190)
            } else {
                with_alpha(TEXT_MUTED, 90)
            };
            b.fill_rounded(RectI16::new(x + 6, fy, 32, fill_h), 2, color);
        } else {
            b.fill(
                RectI16::new(x + 10, rect.bottom() as i16 - 8, 24, 1),
                with_alpha(TEXT_MUTED, 70),
            );
        }
        b.add_target(rect, UiMsg::SelectSeqStep(abs_step));
    }
}

fn render_step_inspector_strip(
    b: &mut PlanBuilder,
    trk: &sp16_model::TrackModel,
    pat: &sp16_model::TrackPatternData,
    sel_step: u8,
    x: i16,
    y: i16,
) {
    let s = sel_step.min(63);
    let data = &pat.steps[usize::from(s)];
    let swg = pat.swing_pct.unwrap_or(50);
    b.styled_text(
        RectI16::new(x, y, 420, 16),
        format!(
            "STEP {:02}  VEL {}  PROB {}%  MICRO {:+}  RAT {}x  {}  SWG {}%  LEN {}",
            s + 1,
            data.velocity,
            data.probability,
            data.micro_offset,
            data.ratchet,
            cond_label(data.condition),
            swg,
            trk.pattern_length
        ),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );

    let by = y + 20;
    let btns: [(&str, u16, UiMsg); 7] = [
        (
            "VEL -",
            52,
            UiMsg::AdjustStepVelocity {
                step: s,
                delta: -10,
            },
        ),
        (
            "VEL +",
            52,
            UiMsg::AdjustStepVelocity { step: s, delta: 10 },
        ),
        (
            "PROB -",
            56,
            UiMsg::AdjustStepProbability {
                step: s,
                delta: -10,
            },
        ),
        (
            "PROB +",
            56,
            UiMsg::AdjustStepProbability { step: s, delta: 10 },
        ),
        (
            "MICRO",
            54,
            UiMsg::AdjustStepMicroOffset { step: s, delta: 2 },
        ),
        ("RATCH", 54, UiMsg::AdjustStepRatchet { step: s, delta: 1 }),
        ("COND", 64, UiMsg::CycleStepCondition(s)),
    ];
    let mut bx = x;
    for (label, w, msg) in btns {
        b.matte_button(RectI16::new(bx, by, w, 40), label, false, msg);
        bx += w as i16 + 4;
    }
}

fn render_plock_mini(
    b: &mut PlanBuilder,
    pat: &sp16_model::TrackPatternData,
    sel_step: u8,
    x: i16,
    y: i16,
) {
    let s = sel_step.min(63);
    let data = &pat.steps[usize::from(s)];
    const LABELS: [&str; 6] = ["CUT", "RES", "PIT", "DEC", "SND", "FX1"];
    b.styled_text(
        RectI16::new(x, y, 120, 14),
        "P-LOCKS",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        ACCENT_MOD,
    );
    for i in 0..6usize {
        let bx = x + (i as i16) * 58;
        let rect = RectI16::new(bx, y + 18, 54, 42);
        let locked = data.p_locks[i];
        b.fill_rounded(
            rect,
            3,
            if locked.is_some() {
                SURFACE_3
            } else {
                SURFACE_2
            },
        );
        b.stroke_rounded(
            rect,
            3,
            1,
            if locked.is_some() {
                ACCENT_MOD
            } else {
                BORDER_HAIRLINE
            },
        );
        b.styled_text(
            RectI16::new(bx, y + 22, 54, 12),
            LABELS[i],
            UiTextStyle::Caption,
            UiTextAlign::Center,
            TEXT_MUTED,
        );
        b.styled_text(
            RectI16::new(bx, y + 36, 54, 14),
            match locked {
                Some(v) => format!("{}%", (v * 100.0).round() as u16),
                None => "-".to_owned(),
            },
            UiTextStyle::Caption,
            UiTextAlign::Center,
            if locked.is_some() {
                ACCENT_MOD
            } else {
                TEXT_SECONDARY
            },
        );
        b.add_target(
            rect,
            UiMsg::ToggleStepPLock {
                step: s,
                param_idx: i as u8,
            },
        );
    }
}

/// Touch-Drawable Motion Automation Curve Lane (`DSP_COPPER` curve inside deep `#0E1116` cavity).
pub(crate) fn render_motion_lane_editor_pub(
    b: &mut PlanBuilder,
    pat: &sp16_model::TrackPatternData,
    page: u8,
    active_lane: u8,
    panel: RectI16,
) {
    render_motion_lane_editor(b, pat, page, active_lane, panel);
}

fn render_motion_lane_editor(
    b: &mut PlanBuilder,
    pat: &sp16_model::TrackPatternData,
    page: u8,
    active_lane: u8,
    panel: RectI16,
) {
    let lane_idx = usize::from(active_lane).min(MOTION_LANE_COUNT - 1);
    let enabled = pat.motion_enabled[lane_idx];

    for (l, &l_en) in pat
        .motion_enabled
        .iter()
        .enumerate()
        .take(MOTION_LANE_COUNT)
    {
        let active = l == lane_idx;
        b.matte_button(
            RectI16::new(panel.x + 8 + (l as i16) * 86, panel.y + 6, 82, 40),
            format!("L{}{}", l + 1, if l_en { "*" } else { "" }),
            active,
            UiMsg::SelectMotionLane(l as u8),
        );
    }
    b.semantic_button(
        RectI16::new(panel.x + 530, panel.y + 6, 124, 40),
        if enabled { "LANE: ON" } else { "LANE: OFF" },
        enabled,
        ACCENT_GREEN,
        UiMsg::ToggleMotionLane(lane_idx as u8),
    );
    b.matte_button(
        RectI16::new(panel.x + 658, panel.y + 6, 124, 40),
        "+ PARAM",
        false,
        UiMsg::OpenMotionParamPopup,
    );

    let curve_rect = RectI16::new(panel.x + 10, panel.y + 52, panel.w - 20, panel.h - 60);
    b.fill_rounded(curve_rect, 4, BG_GRAPH);
    b.stroke_rounded(curve_rect, 4, 1, BORDER_HAIRLINE);
    let mid_y = curve_rect.y + (curve_rect.h as i16 / 2);
    b.fill(
        RectI16::new(curve_rect.x + 2, mid_y, curve_rect.w - 4, 1),
        GRID_LINE,
    );

    let lane_data = &pat.motion_lanes[lane_idx];
    let step_w = f32::from(curve_rect.w - 8) / 16.0;
    let mut pts: Vec<(i16, i16)> = Vec::with_capacity(16);
    for s in 0..16usize {
        let abs = (usize::from(page) * 16 + s).min(63);
        let val = lane_data[abs];
        let norm = f32::from(val) / 255.0;
        let bx = curve_rect.x + 4 + ((s as f32) * step_w).round() as i16;
        let bw = (step_w - 2.0).max(4.0) as u16;
        let bh = ((norm * f32::from(curve_rect.h - 8)).round() as u16).max(2);
        let by = curve_rect.bottom() as i16 - 4 - bh as i16;
        b.fill_rounded(
            RectI16::new(bx, by, bw, bh),
            1,
            with_alpha(if enabled { DSP_COPPER } else { TEXT_MUTED }, 64),
        );
        pts.push((bx + (bw as i16 / 2), by));
    }
    b.polyline(
        curve_rect,
        pts,
        2,
        if enabled { DSP_COPPER } else { TEXT_MUTED },
        if enabled { Some(DSP_COPPER_FILL) } else { None },
    );
    b.add_drag_target(
        curve_rect,
        DragKind::MotionCurveLane {
            lane: lane_idx as u8,
            page,
        },
    );
}

fn render_euclidean_panel(
    b: &mut PlanBuilder,
    _pat: &sp16_model::TrackPatternData,
    page: u8,
    ui: &UiState,
    panel: RectI16,
) {
    b.styled_text(
        RectI16::new(panel.x + 8, panel.y + 8, 360, 16),
        format!(
            "EUCLIDEAN GENERATOR  E({}, {})  ROT {}",
            ui.euclid_pulses, ui.euclid_steps, ui.euclid_rotation
        ),
        UiTextStyle::BodyStrong,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );
    b.styled_text(
        RectI16::new(panel.x + 380, panel.y + 10, 390, 14),
        "PULSES / STEPS / ROTATE / APPLY  ->  PREVIEW 1..16",
        UiTextStyle::Caption,
        UiTextAlign::Right,
        TEXT_MUTED,
    );

    // 16-step Euclidean preview aligned to step columns
    let preview_y = panel.y + 30;
    let steps = ui.euclid_steps.max(1) as usize;
    let pulses = (ui.euclid_pulses as usize).min(steps);
    let rot = (ui.euclid_rotation as usize) % steps;
    for i in 0..16usize {
        let x = step_col_x(i);
        let rect = RectI16::new(x, preview_y, 44, 44);
        let abs = (usize::from(page) * 16 + i).min(63);
        let in_range = i < steps;
        let hit = in_range && pulses > 0 && ((i * pulses + rot) % steps) < pulses;
        let fill = if hit {
            with_alpha(ACCENT_GREEN, 180)
        } else if in_range {
            SURFACE_2
        } else {
            with_alpha(SURFACE_2, 120)
        };
        let border = if hit { ACCENT_GREEN } else { BORDER_HAIRLINE };
        b.fill_rounded(rect, 4, fill);
        b.stroke_rounded(rect, 4, 1, border);
        b.styled_text(
            RectI16::new(x, preview_y + 14, 44, 14),
            format!("{:02}", abs + 1),
            UiTextStyle::Caption,
            UiTextAlign::Center,
            if hit {
                TEXT_PRIMARY
            } else if in_range {
                TEXT_SECONDARY
            } else {
                TEXT_MUTED
            },
        );
    }

    let y = panel.y + 84;
    b.matte_button(
        RectI16::new(panel.x + 8, y, 92, 44),
        "PULSES -",
        false,
        UiMsg::AdjustEuclidPulses(-1),
    );
    b.matte_button(
        RectI16::new(panel.x + 104, y, 92, 44),
        "PULSES +",
        false,
        UiMsg::AdjustEuclidPulses(1),
    );
    b.matte_button(
        RectI16::new(panel.x + 204, y, 92, 44),
        "STEPS -",
        false,
        UiMsg::AdjustEuclidSteps(-1),
    );
    b.matte_button(
        RectI16::new(panel.x + 300, y, 92, 44),
        "STEPS +",
        false,
        UiMsg::AdjustEuclidSteps(1),
    );
    b.matte_button(
        RectI16::new(panel.x + 400, y, 92, 44),
        "ROTATE -",
        false,
        UiMsg::AdjustEuclidRotation(-1),
    );
    b.matte_button(
        RectI16::new(panel.x + 496, y, 92, 44),
        "ROTATE +",
        false,
        UiMsg::AdjustEuclidRotation(1),
    );
    b.semantic_button(
        RectI16::new(panel.x + 600, y, 184, 44),
        "APPLY EUCLID",
        true,
        ACCENT_GREEN,
        UiMsg::ApplyEuclidean,
    );

    b.styled_text(
        RectI16::new(panel.x + 8, panel.y + 136, 768, 16),
        "Applies the previewed pulse distribution to the current track pattern (1..16 view).",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
}

#[cfg(test)]
mod c36_sequencer_page_tabs_tests {
    use super::*;
    use crate::view::{view_ui, BODY_Y};
    use crate::{TelemetrySnapshot, TouchPoint};
    use sp16_core::ScreenId;
    use sp16_model::{AppModel, Command};

    #[test]
    fn c36_sequencer_page_tabs_b1_b4_are_hittable() {
        let mut model = AppModel::new();
        model.dispatch(Command::SetScreen(ScreenId::Sequencer));
        let snap = model.snapshot();
        let ui = UiState::new();
        let tel = TelemetrySnapshot::from_snapshot(&snap);
        let plan = view_ui(&snap, &tel, &ui);
        for p in 0..4u8 {
            let cx = 104 + i16::from(p) * 42 + 19;
            let pt = TouchPoint::new_clamped(cx as u16, (BODY_Y + 20) as u16);
            assert_eq!(plan.hit_test(pt), Some(UiMsg::SetSequencerPage(p)));
        }
    }
}
