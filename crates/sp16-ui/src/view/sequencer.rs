//! Pixel-perfect `sixteen-ui` 64-Step Sequencer + P-Locks + Motion Curve Lane + Euclidean Generator.
//!
//! Calm matte `#1A1E25` surfaces, `1 px` `#2A303B` hairlines, `#569DFF` active focus,
//! `#4ADD8C` playhead, `#FE6270` P-Lock/Motion accents, and real `TrackPatternData`.

use sp16_core::PadMode;
use sp16_model::{AppSnapshot, PatternLaunchScope, StepKind, TrigCondition, MOTION_LANE_COUNT};

use crate::msg::{DragKind, SeqSubmode, UiState};
use crate::theme::{
    rack_color, with_alpha, ACCENT_AMBER, ACCENT_BLUE, ACCENT_GREEN, ACCENT_MOD, BG_CARD_SEL,
    BG_GRAPH, BG_PANEL, BORDER_HAIRLINE, DSP_COPPER, DSP_COPPER_FILL, GRID_LINE, SURFACE_2,
    SURFACE_3, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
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
    // Calm Matte Sequencer Toolbar / Polymeter / Pattern Scope Banner (y = 52..96)
    // -----------------------------------------------------------------------
    b.fill(RectI16::new(0, BODY_Y, SCREEN_W, 44), BG_PANEL);
    b.fill(RectI16::new(0, BODY_Y + 43, SCREEN_W, 1), BORDER_HAIRLINE);

    if poly_mode {
        let banner = RectI16::new(4, BODY_Y + 2, 540, 40);
        b.fill_rounded(banner, 4, SURFACE_2);
        b.stroke_rounded(banner, 4, 1, ACCENT_AMBER);
        b.label(
            RectI16::new(12, BODY_Y + 12, 524, 20),
            format!(
                "POLYMETER · R{:02}·T{:02} LEN: {} · TAP STEP TO SET LENGTH",
                r_idx + 1,
                t_idx + 1,
                trk.pattern_length
            ),
            ACCENT_AMBER,
            crate::FontSize::Body,
        );
        b.matte_button(
            RectI16::new(548, BODY_Y + 2, 74, 40),
            "LEN -1",
            false,
            UiMsg::AdjustTrackPatternLength(-1),
        );
        b.matte_button(
            RectI16::new(626, BODY_Y + 2, 74, 40),
            "LEN +1",
            false,
            UiMsg::AdjustTrackPatternLength(1),
        );
        b.semantic_button(
            RectI16::new(704, BODY_Y + 2, 92, 40),
            "DONE",
            true,
            ACCENT_GREEN,
            UiMsg::TogglePolymeterBanner,
        );
    } else if pat_mode {
        let banner = RectI16::new(4, BODY_Y + 2, 276, 40);
        b.fill_rounded(banner, 4, BG_CARD_SEL);
        b.stroke_rounded(banner, 4, 1, ACCENT_BLUE);
        b.styled_text(
            RectI16::new(10, BODY_Y + 12, 264, 20),
            format!(
                "PATTERN SCOPE: {}",
                snap.pattern_launch_scope.as_str().to_ascii_uppercase()
            ),
            UiTextStyle::Badge,
            UiTextAlign::Left,
            TEXT_PRIMARY,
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
                RectI16::new(284 + (i as i16) * 84, BODY_Y + 2, 80, 40),
                *lbl,
                snap.pattern_launch_scope == *scope,
                UiMsg::SetPatternLaunchScope(*scope),
            );
        }
        b.semantic_button(
            RectI16::new(540, BODY_Y + 2, 126, 40),
            "COMMIT PAT",
            true,
            ACCENT_GREEN,
            UiMsg::CommitQueuedPatterns,
        );
        b.matte_button(
            RectI16::new(670, BODY_Y + 2, 126, 40),
            "EXIT PAT",
            false,
            UiMsg::SetPatternHold(false),
        );
    } else {
        // 4-Bar Page Buttons (B1..B4)
        for p in 0..4u8 {
            b.matte_button(
                RectI16::new(4 + (p as i16) * 64, BODY_Y + 2, 60, 40),
                format!("B{}", p + 1),
                page == p,
                UiMsg::SetSequencerPage(p),
            );
        }

        // Polymeter LEN & Pattern Scope (calm matte at rest!)
        b.matte_button(
            RectI16::new(264, BODY_Y + 2, 102, 40),
            format!("LEN: {}", trk.pattern_length),
            false,
            UiMsg::TogglePolymeterBanner,
        );
        b.matte_button(
            RectI16::new(370, BODY_Y + 2, 88, 40),
            format!("P{:02} PAT", rack.active_pattern + 1),
            false,
            UiMsg::SetPatternHold(true),
        );

        // Submode Switcher: STEPS | P-LOCK | MOTION | EUCLID (#569DFF ONLY on active)
        let submodes: [(SeqSubmode, &str, i16, u16); 4] = [
            (SeqSubmode::Steps, "STEPS", 464, 78),
            (SeqSubmode::PLocks, "P-LOCK", 546, 80),
            (SeqSubmode::Motion, "MOTION", 630, 82),
            (SeqSubmode::Euclid, "EUCLID", 716, 80),
        ];
        for (sm, lbl, x, w) in submodes {
            b.matte_button(
                RectI16::new(x, BODY_Y + 2, w, 40),
                lbl,
                ui.seq_submode == sm,
                UiMsg::SetSeqSubmode(sm),
            );
        }
    }

    // -----------------------------------------------------------------------
    // 16-Step Real Pattern Grid (2 rows x 8 cols = 95 x 70 px tiles)
    // -----------------------------------------------------------------------
    let grid_y0 = BODY_Y + 48;
    let tile_w: u16 = 95;
    let tile_h: u16 = 70;
    let gap: i16 = 4;

    for i in 0..16usize {
        let row = i / 8;
        let col = i % 8;
        let x = 4 + (col as i16) * (tile_w as i16 + gap);
        let y = grid_y0 + (row as i16) * (tile_h as i16 + gap);
        let rect = RectI16::new(x, y, tile_w, tile_h);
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
                RectI16::new(x + 8, y + 10, tile_w - 16, 20),
                format!("P{:02}", p_idx + 1),
                UiTextStyle::BodyStrong,
                UiTextAlign::Left,
                TEXT_PRIMARY,
            );
            b.styled_text(
                RectI16::new(x + 8, y + 38, tile_w - 16, 16),
                if is_queued {
                    "QUEUED"
                } else if is_cur {
                    "ACTIVE"
                } else {
                    "TAP QUEUE"
                },
                UiTextStyle::Caption,
                UiTextAlign::Left,
                if is_queued {
                    ACCENT_GREEN
                } else if is_cur {
                    ACCENT_BLUE
                } else {
                    TEXT_MUTED
                },
            );
            b.add_target(rect, UiMsg::QueuePattern(p_idx));
            continue;
        }

        if poly_mode {
            let len_target = (usize::from(page) * 16 + i + 1).min(64) as u8;
            let active_in_len = len_target <= trk.pattern_length;
            b.fill_rounded(rect, 4, if active_in_len { SURFACE_3 } else { SURFACE_2 });
            b.stroke_rounded(
                rect,
                4,
                1,
                if len_target == trk.pattern_length {
                    ACCENT_AMBER
                } else {
                    BORDER_HAIRLINE
                },
            );
            b.styled_text(
                RectI16::new(x + 8, y + 10, tile_w - 16, 18),
                format!("STEP {len_target:02}"),
                UiTextStyle::Badge,
                UiTextAlign::Left,
                if active_in_len {
                    TEXT_PRIMARY
                } else {
                    TEXT_MUTED
                },
            );
            b.styled_text(
                RectI16::new(x + 8, y + 38, tile_w - 16, 16),
                if len_target == trk.pattern_length {
                    "END"
                } else if active_in_len {
                    "IN LOOP"
                } else {
                    "OUT"
                },
                UiTextStyle::Caption,
                UiTextAlign::Left,
                if len_target == trk.pattern_length {
                    ACCENT_AMBER
                } else {
                    TEXT_SECONDARY
                },
            );
            b.add_target(rect, UiMsg::SetTrackPatternLength(len_target));
            continue;
        }

        // Standard REAL TrackPatternData step tile (calm matte `#1A1E25`, `#569DFF` focus, `#4ADD8C` playhead)
        let step_led = if !in_length {
            SURFACE_3
        } else if step_data.active {
            match step_data.kind {
                StepKind::Accent => ACCENT_AMBER,
                StepKind::Tie => ACCENT_BLUE,
                _ => rc,
            }
        } else {
            SURFACE_3
        };

        b.fill_rounded(
            rect,
            4,
            if step_data.active {
                SURFACE_3
            } else {
                SURFACE_2
            },
        );
        b.stroke_rounded(
            rect,
            4,
            1,
            if is_playhead {
                ACCENT_GREEN
            } else if is_selected {
                ACCENT_BLUE
            } else {
                BORDER_HAIRLINE
            },
        );

        // Top step LED bar
        b.fill_rounded(RectI16::new(x + 5, y + 5, tile_w - 10, 4), 2, step_led);

        // Step number + kind tag
        b.styled_text(
            RectI16::new(x + 6, y + 14, 40, 16),
            format!("{:02}", abs_step + 1),
            UiTextStyle::BodyStrong,
            UiTextAlign::Left,
            if in_length { TEXT_PRIMARY } else { TEXT_MUTED },
        );
        let kind_tag = match step_data.kind {
            StepKind::Off => {
                if in_length {
                    "OFF"
                } else {
                    "OUT"
                }
            }
            StepKind::Trigger => "TRG",
            StepKind::Accent => "ACC",
            StepKind::Tie => "TIE",
            StepKind::Skip => "SKP",
        };
        b.styled_text(
            RectI16::new(x + 48, y + 14, 42, 16),
            kind_tag,
            UiTextStyle::Caption,
            UiTextAlign::Right,
            if step_data.active {
                TEXT_SECONDARY
            } else {
                TEXT_MUTED
            },
        );

        // P-Lock / Ratchet / Probability micro-badges
        let badge_txt = if has_plock {
            "P-LOCK".to_owned()
        } else if step_data.ratchet > 1 {
            format!("{}x RAT", step_data.ratchet)
        } else if step_data.probability < 100 {
            format!("{}%", step_data.probability)
        } else if step_data.active {
            format!("V{}", step_data.velocity)
        } else {
            String::new()
        };
        if !badge_txt.is_empty() {
            b.styled_text(
                RectI16::new(x + 6, y + 34, tile_w - 12, 14),
                badge_txt,
                UiTextStyle::Caption,
                UiTextAlign::Left,
                if has_plock {
                    ACCENT_MOD
                } else {
                    TEXT_SECONDARY
                },
            );
        }

        // Velocity bar along bottom
        let vel_pct = if step_data.active {
            ((u16::from(step_data.velocity) * 100) / 127) as u8
        } else {
            0
        };
        b.meter_bar_h(
            RectI16::new(x + 6, y + tile_h as i16 - 9, tile_w - 12, 4),
            vel_pct,
            Some(step_led),
        );

        let action = if ui.seq_submode == SeqSubmode::PLocks {
            UiMsg::SelectSeqStep(abs_step)
        } else {
            UiMsg::ToggleSeqStep(abs_step)
        };
        b.add_target(rect, action);
    }

    // -----------------------------------------------------------------------
    // Bottom Contextual Sequencer Inspector (y = 250..412, h = 162 px)
    // -----------------------------------------------------------------------
    let panel = RectI16::new(4, BODY_Y + 198, 792, 162);
    b.fill_rounded(panel, 4, BG_PANEL);
    b.stroke_rounded(panel, 4, 1, BORDER_HAIRLINE);

    match ui.seq_submode {
        SeqSubmode::Steps => {
            render_step_inspector(b, snap, trk, pat_data, ui.seq_selected_step, panel)
        }
        SeqSubmode::PLocks => render_plock_inspector(b, pat_data, ui.seq_selected_step, panel),
        SeqSubmode::Motion => {
            render_motion_lane_editor(b, pat_data, page, ui.seq_motion_lane, panel)
        }
        SeqSubmode::Euclid => render_euclidean_panel(b, ui, panel),
    }
}

fn render_step_inspector(
    b: &mut PlanBuilder,
    snap: &AppSnapshot,
    trk: &sp16_model::TrackModel,
    pat: &sp16_model::TrackPatternData,
    sel_step: u8,
    panel: RectI16,
) {
    let s = sel_step.min(63);
    let data = &pat.steps[usize::from(s)];
    let swg = pat.swing_pct.unwrap_or(snap.swing_pct);

    b.styled_text(
        RectI16::new(panel.x + 12, panel.y + 8, 760, 16),
        format!(
            "STEP {:02} INSPECTOR · {} · VEL {} · PROB {}% · MICRO {:+} · RAT {}x · COND {}",
            s + 1,
            if data.active { "ACTIVE" } else { "OFF" },
            data.velocity,
            data.probability,
            data.micro_offset,
            data.ratchet,
            cond_label(data.condition)
        ),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );

    let y1 = panel.y + 34;
    let y2 = panel.y + 92;

    // Row 1: Calm matte controls
    b.matte_button(
        RectI16::new(12, y1, 114, 48),
        format!(
            "KIND: {}",
            match data.kind {
                StepKind::Off => "OFF",
                StepKind::Trigger => "TRIG",
                StepKind::Accent => "ACC",
                StepKind::Tie => "TIE",
                StepKind::Skip => "SKIP",
            }
        ),
        data.active,
        UiMsg::CycleSeqStepKind(s),
    );
    b.matte_button(
        RectI16::new(130, y1, 72, 48),
        "VEL -",
        false,
        UiMsg::AdjustStepVelocity {
            step: s,
            delta: -10,
        },
    );
    b.matte_button(
        RectI16::new(206, y1, 72, 48),
        "VEL +",
        false,
        UiMsg::AdjustStepVelocity { step: s, delta: 10 },
    );
    b.matte_button(
        RectI16::new(284, y1, 80, 48),
        "PROB -",
        false,
        UiMsg::AdjustStepProbability {
            step: s,
            delta: -10,
        },
    );
    b.matte_button(
        RectI16::new(368, y1, 80, 48),
        "PROB +",
        false,
        UiMsg::AdjustStepProbability { step: s, delta: 10 },
    );
    b.matte_button(
        RectI16::new(454, y1, 148, 48),
        format!("COND: {}", cond_label(data.condition)),
        data.condition != TrigCondition::Always,
        UiMsg::CycleStepCondition(s),
    );
    b.matte_button(
        RectI16::new(608, y1, 178, 48),
        format!("CLEAR PAT ({} ST)", pat.active_step_count()),
        false,
        UiMsg::ClearTrackPattern,
    );

    // Row 2: Calm matte controls
    b.matte_button(
        RectI16::new(12, y2, 92, 48),
        "MICRO -",
        false,
        UiMsg::AdjustStepMicroOffset { step: s, delta: -2 },
    );
    b.matte_button(
        RectI16::new(108, y2, 92, 48),
        "MICRO +",
        false,
        UiMsg::AdjustStepMicroOffset { step: s, delta: 2 },
    );
    b.matte_button(
        RectI16::new(206, y2, 92, 48),
        "RAT -1",
        false,
        UiMsg::AdjustStepRatchet { step: s, delta: -1 },
    );
    b.matte_button(
        RectI16::new(302, y2, 92, 48),
        "RAT +1",
        false,
        UiMsg::AdjustStepRatchet { step: s, delta: 1 },
    );
    b.matte_button(
        RectI16::new(400, y2, 94, 48),
        format!("SWG {swg}% -"),
        false,
        UiMsg::AdjustPatternSwing(-2),
    );
    b.matte_button(
        RectI16::new(498, y2, 94, 48),
        "SWG +2%",
        false,
        UiMsg::AdjustPatternSwing(2),
    );
    b.matte_button(
        RectI16::new(598, y2, 92, 48),
        format!("LEN {} -", trk.pattern_length),
        false,
        UiMsg::AdjustTrackPatternLength(-1),
    );
    b.matte_button(
        RectI16::new(694, y2, 92, 48),
        "LEN +1",
        false,
        UiMsg::AdjustTrackPatternLength(1),
    );
}

fn render_plock_inspector(
    b: &mut PlanBuilder,
    pat: &sp16_model::TrackPatternData,
    sel_step: u8,
    panel: RectI16,
) {
    let s = sel_step.min(63);
    let data = &pat.steps[usize::from(s)];
    b.styled_text(
        RectI16::new(panel.x + 12, panel.y + 12, 500, 18),
        format!("STEP {:02} P-LOCKS · 6 AUTOMATION SLOTS", s + 1),
        UiTextStyle::BodyStrong,
        UiTextAlign::Left,
        ACCENT_MOD,
    );
    b.matte_button(
        RectI16::new(panel.right() as i16 - 178, panel.y + 8, 168, 40),
        "CLEAR STEP LOCKS",
        false,
        UiMsg::ClearStepPLocks(s),
    );

    const LABELS: [&str; 6] = ["CUTOFF", "RESO", "PITCH", "DECAY", "SEND A", "FX1 P1"];
    for i in 0..6usize {
        let x = panel.x + 12 + (i as i16) * 128;
        let card = RectI16::new(x, panel.y + 56, 122, 94);
        let locked = data.p_locks[i];
        b.fill_rounded(
            card,
            4,
            if locked.is_some() {
                SURFACE_3
            } else {
                SURFACE_2
            },
        );
        b.stroke_rounded(
            card,
            4,
            1,
            if locked.is_some() {
                ACCENT_MOD
            } else {
                BORDER_HAIRLINE
            },
        );
        b.styled_text(
            RectI16::new(x + 4, card.y + 8, 114, 15),
            LABELS[i],
            UiTextStyle::Caption,
            UiTextAlign::Center,
            TEXT_SECONDARY,
        );
        b.styled_text(
            RectI16::new(x + 4, card.y + 36, 114, 24),
            match locked {
                Some(v) => format!("{}%", (v * 100.0).round() as u16),
                None => "----".to_owned(),
            },
            UiTextStyle::Value,
            UiTextAlign::Center,
            if locked.is_some() {
                ACCENT_MOD
            } else {
                TEXT_MUTED
            },
        );
        b.add_target(
            card,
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
    b.styled_text(
        RectI16::new(panel.x + 658, panel.y + 14, 128, 24),
        "DRAG TO DRAW",
        UiTextStyle::Caption,
        UiTextAlign::Center,
        TEXT_SECONDARY,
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

fn render_euclidean_panel(b: &mut PlanBuilder, ui: &UiState, panel: RectI16) {
    b.styled_text(
        RectI16::new(panel.x + 12, panel.y + 10, 560, 20),
        format!(
            "EUCLIDEAN RHYTHM GENERATOR · E({}, {}) ROT +{}",
            ui.euclid_pulses, ui.euclid_steps, ui.euclid_rotation
        ),
        UiTextStyle::BodyStrong,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );
    let y = panel.y + 44;
    b.matte_button(
        RectI16::new(12, y, 86, 52),
        "PULSES -",
        false,
        UiMsg::AdjustEuclidPulses(-1),
    );
    b.matte_button(
        RectI16::new(102, y, 86, 52),
        "PULSES +",
        false,
        UiMsg::AdjustEuclidPulses(1),
    );
    b.matte_button(
        RectI16::new(196, y, 86, 52),
        "STEPS -",
        false,
        UiMsg::AdjustEuclidSteps(-1),
    );
    b.matte_button(
        RectI16::new(286, y, 86, 52),
        "STEPS +",
        false,
        UiMsg::AdjustEuclidSteps(1),
    );
    b.matte_button(
        RectI16::new(380, y, 84, 52),
        "ROT -",
        false,
        UiMsg::AdjustEuclidRotation(-1),
    );
    b.matte_button(
        RectI16::new(468, y, 84, 52),
        "ROT +",
        false,
        UiMsg::AdjustEuclidRotation(1),
    );
    b.semantic_button(
        RectI16::new(564, y, 220, 52),
        "APPLY EUCLIDEAN",
        true,
        ACCENT_GREEN,
        UiMsg::ApplyEuclidean,
    );
    b.styled_text(
        RectI16::new(14, panel.y + 116, 770, 20),
        "DISTRIBUTES PULSES EVENLY ACROSS TRACK PATTERN STEPS USING BJORKLUND ALGORITHM",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
}
