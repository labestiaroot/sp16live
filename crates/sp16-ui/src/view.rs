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
    LampFrame, PadMode, RackId, ScreenId, SurfaceAction, TrackId, RACK_COUNT, SPI_LED_RGB_MAX,
};
use sp16_model::{
    AlsaBufferFrames, AppSnapshot, ExitRequest, HeaderTelemetryMode, KnobParam, UtilityTab,
    BACKLIGHT_PWM_STEPS, KNOB_COUNT, MAX_BACKLIGHT_LEVEL, MAX_LED_DIMMER, MIN_BACKLIGHT_LEVEL,
    MIN_LED_DIMMER,
};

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

struct PlanBuilder {
    commands: Vec<DrawCmd>,
    touch_targets: Vec<RectI16>,
    hit_targets: Vec<TouchTarget>,
}

impl PlanBuilder {
    fn new() -> Self {
        Self {
            commands: Vec::with_capacity(256),
            touch_targets: Vec::with_capacity(64),
            hit_targets: Vec::with_capacity(64),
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

/// Pure Elm/TEA view projection from immutable `AppSnapshot` to `800 x 480` `RenderPlan`.
pub fn view(snap: &AppSnapshot) -> RenderPlan {
    let mut b = PlanBuilder::new();
    b.clear(BG_CANVAS);

    if snap.active_screen == ScreenId::TouchCal {
        render_touch_cal_fullscreen(&mut b, snap);
    } else {
        // Region 1: Persistent Global Header (y = 0..51, h = 52 px)
        render_global_header(&mut b, snap);

        // Region 2: Main Workspace Body (y = 52..415, h = 364 px)
        b.fill(RectI16::new(0, BODY_Y, SCREEN_W, BODY_H), BG_BODY);
        match snap.active_screen {
            ScreenId::Home => render_home_body(&mut b, snap),
            ScreenId::TrackView => render_track_view_body(&mut b, snap),
            ScreenId::Mixer => render_mixer_body(&mut b, snap),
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

        // Modal / Toast Overlays anchored strictly inside Body (y = 52..415)
        if snap.power_sheet_open {
            render_power_sheet_modal(&mut b);
        } else if let Some(toast) = snap.toast.as_deref() {
            render_toast_banner(&mut b, toast);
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
fn render_global_header(b: &mut PlanBuilder, snap: &AppSnapshot) {
    b.fill(RectI16::new(0, HEADER_Y, SCREEN_W, HEADER_H), BG_HEADER);
    b.fill(RectI16::new(0, HEADER_Y + 51, SCREEN_W, 1), BORDER_SUBTLE);

    let r_idx = snap.focus.focused_rack.index();
    let t_idx = snap.focus.selected_track.index();
    let p_num = snap.focus.selected_pattern.get() + 1;
    let r_col = rack_color(r_idx);
    let t_col = rack_color(t_idx);

    // 1. Rack Pill (x = 4, y = 4, w = 176, h = 44)
    let rack_rect = RectI16::new(4, 4, 176, 44);
    b.fill(rack_rect, BG_CARD);
    b.stroke(
        rack_rect,
        if snap.rack_layer_view {
            ACCENT_AMBER
        } else {
            BORDER_STRONG
        },
        if snap.rack_layer_view { 2 } else { 1 },
    );
    b.fill(RectI16::new(6, 6, 6, 40), r_col);
    b.label(
        RectI16::new(16, 15, 160, 22),
        format!("R{:02} RACK {:02} · P{:02}", r_idx + 1, r_idx + 1, p_num),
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
        if snap.selected_track_muted {
            ACCENT_RED
        } else {
            BORDER_STRONG
        },
        1,
    );
    b.fill(RectI16::new(186, 6, 6, 40), t_col);
    b.label(
        RectI16::new(196, 15, 104, 22),
        format!("T{:02} TRACK {:02}", t_idx + 1, t_idx + 1),
        TEXT_PRIMARY,
        FontSize::Badge,
    );
    b.add_target(track_rect, UiMsg::NavScreen(ScreenId::TrackView));

    // 3. Playing / Telemetry Badge (x = 308, y = 4, w = 48, h = 44)
    let play_rect = RectI16::new(308, 4, 48, 44);
    let (play_text, play_bg, play_border, play_fg) = if snap.playing {
        ("PLAY", BG_CARD_ACTIVE, ACCENT_GREEN, ACCENT_GREEN)
    } else {
        let tag = match snap.config.header_telemetry {
            HeaderTelemetryMode::Off => "STOP",
            HeaderTelemetryMode::Dsp => "DSP%",
            HeaderTelemetryMode::Cpu => "CPU%",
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

    // Owner / Page Bar (y = 416..435, h = 20 px)
    let r_num = snap.focus.focused_rack.get() + 1;
    let t_num = snap.focus.selected_track.get() + 1;
    let screen_owner = match snap.active_screen {
        ScreenId::Home => "PERFORM",
        ScreenId::TrackView => "TRACK",
        ScreenId::Mixer => "MIXER",
        ScreenId::FxBuses => "FX BUSES",
        ScreenId::Sequencer => "SEQ",
        ScreenId::Arranger => "ARRANGER",
        ScreenId::Sampling => "SAMPLING",
        ScreenId::SampleBrowser => "BROWSE",
        ScreenId::Utility => "UTILITY",
        ScreenId::TouchCal => "TOUCH CAL",
    };
    b.label(
        RectI16::new(4, FOOTER_Y + 3, 320, 16),
        format!("R{r_num:02}·T{t_num:02} · {screen_owner}"),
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
    } else {
        let mode_badge = if snap.focus.pads_silent {
            "MODE: SILENT TRACK"
        } else {
            match snap.focus.pad_mode {
                PadMode::TrackTrigger => "MODE: PLAY TRIG",
                PadMode::Mute => "MODE: MUTE",
                PadMode::Chromatic => "MODE: SCALE",
                PadMode::Slice => "MODE: SLICE",
                PadMode::StepSelect => "MODE: STEP",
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
    for col in 0..KNOB_COUNT {
        let knob = snap.knobs[col];
        let x = 2 + (col as i16) * 133;
        let rect = RectI16::new(x, col_y, 131, 44);
        let border = if snap.shift_held {
            ACCENT_AMBER
        } else {
            BORDER_SUBTLE
        };
        b.fill(rect, BG_CARD);
        b.stroke(rect, border, 1);

        // Parameter name (Badge = 13 px)
        b.label(
            RectI16::new(x + 4, col_y + 2, 123, 14),
            knob.name,
            TEXT_SECONDARY,
            FontSize::Badge,
        );

        // Parameter value (Value = 18 px)
        let val_text = format_knob_value(&knob);
        b.label(
            RectI16::new(x + 4, col_y + 17, 123, 20),
            val_text,
            TEXT_PRIMARY,
            FontSize::Value,
        );

        // Proportional 3 px bar at bottom of column (y = 475..478)
        let bar_x = x + 4;
        let bar_y = col_y + 39;
        let bar_w: u16 = 123;
        b.fill(RectI16::new(bar_x, bar_y, bar_w, 3), BG_METER_TRACK);
        let span = (knob.max - knob.min).max(1) as u32;
        let pos = (knob.value - knob.min).clamp(0, knob.max - knob.min) as u32;
        let fill_w = ((pos * u32::from(bar_w)) / span) as u16;
        if fill_w > 0 {
            b.fill(
                RectI16::new(bar_x, bar_y, fill_w, 3),
                if snap.shift_held {
                    ACCENT_AMBER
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

/// Screen 1: Home / Perform (`PRD §7.1`).
fn render_home_body(b: &mut PlanBuilder, snap: &AppSnapshot) {
    // 1. 16 Mini-Racks Bar (y = 52..103, h = 52 px; 16 x 48x44 tiles, x = 1..799, 2 px gaps)
    b.fill(RectI16::new(0, BODY_Y, SCREEN_W, 52), BG_PANEL);
    let focused_r = snap.focus.focused_rack.index();
    for r in 0..RACK_COUNT {
        let x = 1 + (r as i16) * 50;
        let rect = RectI16::new(x, BODY_Y + 4, 48, 44);
        let is_active = r == focused_r;
        b.fill(rect, if is_active { BG_CARD_ACTIVE } else { BG_CARD });
        b.fill(RectI16::new(x + 1, BODY_Y + 5, 46, 3), rack_color(r));
        b.stroke(
            rect,
            if is_active {
                ACCENT_BLUE
            } else {
                BORDER_SUBTLE
            },
            if is_active { 2 } else { 1 },
        );
        b.label(
            RectI16::new(x + 4, BODY_Y + 14, 40, 16),
            format!("R{:02}", r + 1),
            if is_active {
                TEXT_PRIMARY
            } else {
                TEXT_SECONDARY
            },
            FontSize::Badge,
        );
        // Mini stereo VU indicator stub
        let vu_w = if is_active && snap.playing { 34 } else { 14 };
        b.fill(RectI16::new(x + 6, BODY_Y + 38, 36, 4), BG_METER_TRACK);
        b.fill(
            RectI16::new(x + 6, BODY_Y + 38, vu_w, 4),
            if snap.playing {
                ACCENT_GREEN
            } else {
                BORDER_STRONG
            },
        );
        b.add_target(rect, UiMsg::SelectMiniRack(RackId::clamped(r as u8)));
    }

    // 2. Matrix Control Sub-Header (y = 104..143, h = 40 px)
    let sub_y = BODY_Y + 52;
    let ctx_text = if snap.rack_layer_view {
        format!("16 RACKS OVERVIEW · FOCUSED R{:02}", focused_r + 1)
    } else {
        format!(
            "R{:02} RACK {:02} · 16 TRACKS",
            focused_r + 1,
            focused_r + 1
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
        UiMsg::Surface(SurfaceAction::ToggleArmMuteLatch),
    );

    // 3. Large 4x4 Matrix (y = 144..415, 16 x 195x64 tiles, hardware pad order: bottom-left 1 -> top-right 16)
    let grid_y = BODY_Y + 94; // 146
    let sel_t = snap.focus.selected_track.index();
    let pat_num = snap.focus.selected_pattern.get() + 1;
    for idx in 0..16usize {
        let col = (idx % 4) as i16;
        let hw_row = (idx / 4) as i16;
        let screen_row = 3 - hw_row;
        let x = 4 + col * 199;
        let y = grid_y + screen_row * 68;
        let rect = RectI16::new(x, y, 195, 64);

        let is_selected = if snap.rack_layer_view {
            idx == focused_r
        } else {
            idx == sel_t
        };
        let swatch = rack_color(idx);
        b.fill(rect, if is_selected { BG_CARD_ACTIVE } else { BG_CARD });
        b.fill(RectI16::new(x + 2, y + 2, 6, 60), swatch);
        b.stroke(
            rect,
            if is_selected {
                ACCENT_BLUE
            } else {
                BORDER_SUBTLE
            },
            if is_selected { 2 } else { 1 },
        );

        if snap.rack_layer_view {
            b.label(
                RectI16::new(x + 14, y + 8, 174, 20),
                format!("R{:02} RACK {:02}", idx + 1, idx + 1),
                TEXT_PRIMARY,
                FontSize::Body,
            );
            b.label(
                RectI16::new(x + 14, y + 34, 174, 16),
                format!("16 TRK · LAY · P{pat_num:02}"),
                TEXT_SECONDARY,
                FontSize::Badge,
            );
        } else {
            let is_muted = is_selected && snap.selected_track_muted;
            b.label(
                RectI16::new(x + 14, y + 8, 174, 20),
                format!("T{:02} TRACK {:02}", idx + 1, idx + 1),
                TEXT_PRIMARY,
                FontSize::Body,
            );
            let sub = if is_muted {
                format!("SMP · P{pat_num:02} · MUTED")
            } else {
                format!("SMP · P{pat_num:02} · FX:0")
            };
            b.label(
                RectI16::new(x + 14, y + 34, 174, 16),
                sub,
                if is_muted { ACCENT_RED } else { TEXT_SECONDARY },
                FontSize::Badge,
            );
        }

        // Stereo mini-VU strip at bottom of tile
        b.fill(RectI16::new(x + 14, y + 54, 172, 4), BG_METER_TRACK);
        if is_selected {
            let level = if snap.playing { 128 } else { 42 };
            b.fill(
                RectI16::new(x + 14, y + 54, level, 4),
                if snap.playing {
                    ACCENT_GREEN
                } else {
                    ACCENT_BLUE
                },
            );
        }

        b.add_target(rect, UiMsg::TapMatrixCell(idx as u8));
    }
}

/// Screen 2: Track View (`PRD §7.2`).
fn render_track_view_body(b: &mut PlanBuilder, snap: &AppSnapshot) {
    let t_idx = snap.focus.selected_track.index();
    let r_idx = snap.focus.focused_rack.index();

    // Top Identity & Source Action Bar (y = 52..103, h = 52 px)
    b.fill(RectI16::new(0, BODY_Y, SCREEN_W, 52), BG_PANEL);
    let id_rect = RectI16::new(4, BODY_Y + 4, 172, 44);
    b.fill(id_rect, BG_CARD);
    b.fill(RectI16::new(6, BODY_Y + 6, 6, 40), rack_color(t_idx));
    b.stroke(id_rect, BORDER_STRONG, 1);
    b.label(
        RectI16::new(16, BODY_Y + 14, 156, 20),
        format!("T{:02} TRACK {:02}", t_idx + 1, t_idx + 1),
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
        UiMsg::NoOp,
    );
    b.button(
        RectI16::new(296, BODY_Y + 4, 116, 44),
        if snap.selected_track_muted {
            "MUTE: ON"
        } else {
            "MUTE: OFF"
        },
        if snap.selected_track_muted {
            BG_CARD_ACTIVE
        } else {
            BG_CARD
        },
        if snap.selected_track_muted {
            ACCENT_RED
        } else {
            BORDER_SUBTLE
        },
        if snap.selected_track_muted { 2 } else { 1 },
        if snap.selected_track_muted {
            ACCENT_RED
        } else {
            TEXT_SECONDARY
        },
        FontSize::Badge,
        UiMsg::ToggleTrackMute(snap.focus.selected_track),
    );
    b.button(
        RectI16::new(592, BODY_Y + 4, 100, 44),
        "BROWSE",
        BG_CARD,
        ACCENT_BLUE,
        1,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::NavScreen(ScreenId::SampleBrowser),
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
    let nodes: [(&str, &str, UiMsg, bool); 6] = [
        ("SRC", "SAMPLE", UiMsg::NoOp, true),
        ("ADSR", "1-SHOT", UiMsg::NoOp, false),
        ("LFO", "FREE", UiMsg::NoOp, false),
        (
            "FX1",
            "+ ADD FX",
            UiMsg::NavScreen(ScreenId::FxBuses),
            false,
        ),
        (
            "FX2",
            "+ ADD FX",
            UiMsg::NavScreen(ScreenId::FxBuses),
            false,
        ),
        (
            "FX3",
            "+ ADD FX",
            UiMsg::NavScreen(ScreenId::FxBuses),
            false,
        ),
    ];

    for (idx, &(title, sub, action, focused)) in nodes.iter().enumerate() {
        let x = 6 + (idx as i16) * 134;
        let card = RectI16::new(x, chain_y, 118, 68);
        b.fill(card, if focused { BG_CARD_ACTIVE } else { BG_CARD });
        b.stroke(
            card,
            if focused { ACCENT_BLUE } else { BORDER_SUBTLE },
            if focused { 2 } else { 1 },
        );
        b.fill(
            RectI16::new(x + 2, chain_y + 2, 114, 4),
            if focused { ACCENT_GREEN } else { BORDER_STRONG },
        );
        b.label(
            RectI16::new(x + 8, chain_y + 14, 102, 20),
            title,
            TEXT_PRIMARY,
            FontSize::Body,
        );
        b.label(
            RectI16::new(x + 8, chain_y + 40, 102, 16),
            sub,
            TEXT_SECONDARY,
            FontSize::Badge,
        );
        b.add_target(card, action);

        if idx < 5 {
            let arrow_x = x + 118;
            b.fill(RectI16::new(arrow_x + 2, chain_y + 33, 10, 2), TEXT_MUTED);
            b.fill(RectI16::new(arrow_x + 10, chain_y + 30, 3, 8), TEXT_MUTED);
        }
    }

    // Focused Module Inspector (y = 184..415, h = 232 px)
    let insp_rect = RectI16::new(4, BODY_Y + 134, 792, 224);
    b.fill(insp_rect, BG_PANEL);
    b.stroke(insp_rect, BORDER_SUBTLE, 1);
    b.label(
        RectI16::new(14, BODY_Y + 142, 460, 20),
        format!(
            "INSPECTOR · R{:02}·T{:02} · GAIN {}%",
            r_idx + 1,
            t_idx + 1,
            snap.selected_track_gain_milli / 10
        ),
        TEXT_PRIMARY,
        FontSize::Body,
    );

    // Stylized waveform preview pane
    let wave_rect = RectI16::new(14, BODY_Y + 168, 772, 134);
    b.fill(wave_rect, BG_METER_TRACK);
    b.stroke(wave_rect, BORDER_SUBTLE, 1);
    let mid_y = wave_rect.y + (wave_rect.h as i16) / 2;
    b.fill(
        RectI16::new(wave_rect.x + 2, mid_y, wave_rect.w - 4, 1),
        BORDER_STRONG,
    );
    for bar in 0..48i16 {
        let bx = wave_rect.x + 10 + bar * 16;
        let amp = (((bar * 19 + 11) % 44) + 8) as u16;
        b.fill(
            RectI16::new(bx, mid_y - amp as i16, 10, amp * 2),
            ACCENT_CYAN,
        );
    }

    // Bottom Inspector Action Buttons (y = 360..404, h = 44 px)
    let act_y = BODY_Y + 308;
    let actions: [(&str, i16, u16, UiMsg); 5] = [
        ("TRIM", 14, 112, UiMsg::NoOp),
        ("NORM", 132, 112, UiMsg::NoOp),
        ("REV", 250, 112, UiMsg::NoOp),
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

/// Screen 3: Mixer (`PRD §7.5`).
fn render_mixer_body(b: &mut PlanBuilder, snap: &AppSnapshot) {
    let focused_r = snap.focus.focused_rack.index();
    let sel_t = snap.focus.selected_track.index();

    // Top Layer / Bank Bar (y = 52..99, h = 48 px)
    b.fill(RectI16::new(0, BODY_Y, SCREEN_W, 48), BG_PANEL);
    b.button(
        RectI16::new(4, BODY_Y + 2, 136, 44),
        "RACKS 1-16",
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
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::SetRackLayerView(true),
    );
    b.button(
        RectI16::new(144, BODY_Y + 2, 144, 44),
        format!("R{:02} TRACKS", focused_r + 1),
        if !snap.rack_layer_view {
            BG_CARD_ACTIVE
        } else {
            BG_CARD
        },
        if !snap.rack_layer_view {
            ACCENT_BLUE
        } else {
            BORDER_SUBTLE
        },
        if !snap.rack_layer_view { 2 } else { 1 },
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::SetRackLayerView(false),
    );
    b.button(
        RectI16::new(296, BODY_Y + 2, 96, 44),
        "1-8+BUS",
        BG_CARD_ACTIVE,
        ACCENT_BLUE,
        1,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::NoOp,
    );
    b.button(
        RectI16::new(396, BODY_Y + 2, 96, 44),
        "9-16+BUS",
        BG_CARD,
        BORDER_SUBTLE,
        1,
        TEXT_SECONDARY,
        FontSize::Badge,
        UiMsg::NoOp,
    );
    b.button(
        RectI16::new(496, BODY_Y + 2, 76, 44),
        "ALL 16",
        BG_CARD,
        BORDER_SUBTLE,
        1,
        TEXT_SECONDARY,
        FontSize::Badge,
        UiMsg::NoOp,
    );
    b.button(
        RectI16::new(632, BODY_Y + 2, 92, 44),
        "OUTPUTS",
        BG_CARD,
        BORDER_SUBTLE,
        1,
        TEXT_SECONDARY,
        FontSize::Badge,
        UiMsg::NoOp,
    );
    b.button(
        RectI16::new(728, BODY_Y + 2, 68, 44),
        "FX",
        BG_CARD,
        ACCENT_BLUE,
        1,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::NavScreen(ScreenId::FxBuses),
    );

    // 8 Precision Channel Strips (68 x 308 px) + Divider + 3 Global Bus Strips (76 x 308 px)
    let strip_y = BODY_Y + 52; // 104
    for i in 0..8usize {
        let x = 4 + (i as i16) * 68;
        let rect = RectI16::new(x, strip_y, 68, 308);
        let is_selected = if snap.rack_layer_view {
            i == focused_r
        } else {
            i == sel_t
        };

        // Frame-only selection (PRD §7.5)
        b.fill(rect, BG_CARD);
        b.stroke(
            rect,
            if is_selected {
                ACCENT_BLUE
            } else {
                BORDER_SUBTLE
            },
            if is_selected { 2 } else { 1 },
        );

        // Top Peak dB label
        b.label(
            RectI16::new(x + 4, strip_y + 4, 60, 20),
            if is_selected { "-3.0" } else { "-6.0" },
            if is_selected {
                TEXT_PRIMARY
            } else {
                TEXT_SECONDARY
            },
            if is_selected {
                FontSize::Value
            } else {
                FontSize::Badge
            },
        );

        // Stereo VU Bars (L/R) + Superimposed Fader Cap
        let vu_y = strip_y + 30;
        let vu_h: u16 = 214;
        b.fill(RectI16::new(x + 14, vu_y, 16, vu_h), BG_METER_TRACK);
        b.fill(RectI16::new(x + 36, vu_y, 16, vu_h), BG_METER_TRACK);
        let fill_h: u16 = if snap.playing {
            132 - ((i as u16) * 8)
        } else {
            36
        };
        let fill_top = vu_y + (vu_h - fill_h) as i16;
        b.fill(RectI16::new(x + 14, fill_top, 16, fill_h), ACCENT_GREEN);
        b.fill(RectI16::new(x + 36, fill_top, 16, fill_h), ACCENT_GREEN);
        // Fader cap
        let cap_y = vu_y + 72 + ((i as i16) % 3) * 14;
        b.fill(RectI16::new(x + 8, cap_y, 52, 12), TEXT_PRIMARY);
        b.fill(RectI16::new(x + 12, cap_y + 5, 44, 2), BG_CANVAS);

        // Bottom Channel Label
        let tag = if snap.rack_layer_view {
            format!("R{:02}", i + 1)
        } else {
            format!("T{:02}", i + 1)
        };
        b.fill(RectI16::new(x + 6, strip_y + 258, 56, 4), rack_color(i));
        b.label(
            RectI16::new(x + 14, strip_y + 272, 44, 20),
            tag,
            TEXT_PRIMARY,
            FontSize::Body,
        );

        let action = if snap.rack_layer_view {
            UiMsg::SelectMiniRack(RackId::clamped(i as u8))
        } else {
            UiMsg::SelectTrack(TrackId::clamped(i as u8))
        };
        b.add_target(rect, action);
    }

    // Divider (x = 552..560)
    b.fill(RectI16::new(555, strip_y, 2, 308), BORDER_STRONG);

    // 3 Global Bus Strips: SND A, SND B, MST (76 x 308 px each)
    let buses: [(&str, ColorRgba8); 3] = [
        ("SND A", ACCENT_CYAN),
        ("SND B", ACCENT_AMBER),
        ("MST", ACCENT_GREEN),
    ];
    for (j, &(name, accent)) in buses.iter().enumerate() {
        let x = 564 + (j as i16) * 78;
        let rect = RectI16::new(x, strip_y, 76, 308);
        b.fill(rect, BG_PANEL);
        b.stroke(rect, BORDER_STRONG, 1);
        b.label(
            RectI16::new(x + 8, strip_y + 6, 60, 18),
            "-1.2",
            TEXT_SECONDARY,
            FontSize::Badge,
        );
        let vu_y = strip_y + 30;
        let vu_h: u16 = 214;
        b.fill(RectI16::new(x + 16, vu_y, 18, vu_h), BG_METER_TRACK);
        b.fill(RectI16::new(x + 42, vu_y, 18, vu_h), BG_METER_TRACK);
        let fill_h: u16 = if snap.playing { 150 } else { 44 };
        let fill_top = vu_y + (vu_h - fill_h) as i16;
        b.fill(RectI16::new(x + 16, fill_top, 18, fill_h), accent);
        b.fill(RectI16::new(x + 42, fill_top, 18, fill_h), accent);
        b.fill(RectI16::new(x + 10, vu_y + 56, 56, 12), TEXT_PRIMARY);
        b.fill(RectI16::new(x + 14, vu_y + 61, 48, 2), BG_CANVAS);
        b.fill(RectI16::new(x + 6, strip_y + 258, 64, 4), accent);
        b.label(
            RectI16::new(x + 10, strip_y + 272, 58, 20),
            name,
            TEXT_PRIMARY,
            FontSize::Body,
        );
        b.add_target(rect, UiMsg::NavScreen(ScreenId::FxBuses));
    }
}

/// Screen 4: FX & Global Buses (`PRD §7.6`).
fn render_fx_buses_body(b: &mut PlanBuilder, snap: &AppSnapshot) {
    let r_num = snap.focus.focused_rack.get() + 1;
    b.fill(RectI16::new(0, BODY_Y, SCREEN_W, 48), BG_PANEL);

    b.button(
        RectI16::new(4, BODY_Y + 2, 152, 44),
        format!("R{r_num:02} TRACKS"),
        BG_CARD,
        BORDER_SUBTLE,
        1,
        TEXT_SECONDARY,
        FontSize::Badge,
        UiMsg::NoOp,
    );
    b.button(
        RectI16::new(160, BODY_Y + 2, 152, 44),
        "RACKS 1-16",
        BG_CARD,
        BORDER_SUBTLE,
        1,
        TEXT_SECONDARY,
        FontSize::Badge,
        UiMsg::NoOp,
    );
    b.button(
        RectI16::new(316, BODY_Y + 2, 196, 44),
        "SEND A/B & MST",
        BG_CARD_ACTIVE,
        ACCENT_BLUE,
        2,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::NoOp,
    );
    b.button(
        RectI16::new(516, BODY_Y + 2, 184, 44),
        "PROPHET-6 AFS",
        BG_CARD,
        ACCENT_CYAN,
        1,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::NoOp,
    );

    // 3 Global Bus Rows (SEND A, SEND B, MASTER)
    let rows: [(&str, i16, ColorRgba8, usize); 3] = [
        ("SEND A", BODY_Y + 56, ACCENT_CYAN, 3),
        ("SEND B", BODY_Y + 156, ACCENT_AMBER, 3),
        ("MASTER", BODY_Y + 256, ACCENT_GREEN, 4),
    ];

    for (bus_name, ry, accent, slots) in rows {
        b.fill(RectI16::new(4, ry, 792, 92), BG_PANEL);
        b.stroke(RectI16::new(4, ry, 792, 92), BORDER_SUBTLE, 1);
        b.fill(RectI16::new(6, ry + 2, 6, 88), accent);
        b.label(
            RectI16::new(20, ry + 34, 116, 22),
            bus_name,
            TEXT_PRIMARY,
            FontSize::Body,
        );

        let slot_w: u16 = if slots == 4 { 128 } else { 156 };
        for s in 0..slots {
            let sx = 144 + (s as i16) * (slot_w as i16 + 8);
            b.button(
                RectI16::new(sx, ry + 12, slot_w, 68),
                format!("FX{} + ADD", s + 1),
                BG_CARD,
                BORDER_STRONG,
                1,
                TEXT_PRIMARY,
                FontSize::Badge,
                UiMsg::NoOp,
            );
        }

        if slots == 4 {
            let lim_on = snap.config.analog_limiter;
            b.button(
                RectI16::new(688, ry + 12, 100, 68),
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
}

/// Screen 5: Sequencer (`PRD §7.7`).
fn render_sequencer_body(b: &mut PlanBuilder, snap: &AppSnapshot) {
    let pat_num = snap.focus.selected_pattern.get() + 1;
    b.fill(RectI16::new(0, BODY_Y, SCREEN_W, 48), BG_PANEL);

    b.button(
        RectI16::new(4, BODY_Y + 2, 68, 44),
        format!("P{pat_num:02}"),
        BG_CARD_ACTIVE,
        ACCENT_BLUE,
        2,
        TEXT_PRIMARY,
        FontSize::Body,
        UiMsg::NoOp,
    );
    for bar in 0..4i16 {
        b.button(
            RectI16::new(76 + bar * 52, BODY_Y + 2, 48, 44),
            format!("B{}", bar + 1),
            if bar == 0 { BG_CARD_ACTIVE } else { BG_CARD },
            if bar == 0 { ACCENT_BLUE } else { BORDER_SUBTLE },
            1,
            TEXT_PRIMARY,
            FontSize::Badge,
            UiMsg::NoOp,
        );
    }
    b.button(
        RectI16::new(288, BODY_Y + 2, 100, 44),
        "LEN: 16",
        BG_CARD,
        BORDER_STRONG,
        1,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::NoOp,
    );
    b.button(
        RectI16::new(392, BODY_Y + 2, 112, 44),
        "DIV: 1/16",
        BG_CARD,
        BORDER_STRONG,
        1,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::NoOp,
    );
    b.button(
        RectI16::new(508, BODY_Y + 2, 132, 44),
        format!("SWING: {}%", snap.swing_pct),
        BG_CARD,
        BORDER_STRONG,
        1,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::NoOp,
    );
    b.button(
        RectI16::new(644, BODY_Y + 2, 152, 44),
        "MOTION",
        BG_CARD,
        BORDER_SUBTLE,
        1,
        TEXT_SECONDARY,
        FontSize::Badge,
        UiMsg::NoOp,
    );

    // 2 x 8 Step Grid (Steps 1..16, grouped 4+4 with 8 px center gap, 94 x 96 px tiles)
    for step in 0..16usize {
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
        b.fill(rect, if beat_head { BG_CARD_ACTIVE } else { BG_CARD });
        b.stroke(
            rect,
            if beat_head {
                ACCENT_AMBER
            } else {
                BORDER_SUBTLE
            },
            1,
        );
        b.label(
            RectI16::new(x + 8, y + 8, 78, 20),
            format!("{:02}", step + 1),
            TEXT_PRIMARY,
            FontSize::Body,
        );
        b.fill(RectI16::new(x + 8, y + 66, 78, 8), BG_METER_TRACK);
        if beat_head {
            b.fill(RectI16::new(x + 8, y + 66, 62, 8), ACCENT_AMBER);
        }
        b.label(
            RectI16::new(x + 8, y + 76, 78, 16),
            "100%",
            TEXT_SECONDARY,
            FontSize::Badge,
        );
        b.add_target(rect, UiMsg::NoOp);
    }

    // Bottom Parameter / Motion Lane (y = 312..411)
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
    for s in 0..16i16 {
        let bx = hist.x + 8 + s * 42;
        let bh: u16 = if s % 4 == 0 { 68 } else { 28 };
        b.fill(
            RectI16::new(bx, hist.y + 84 - bh as i16, 30, bh),
            if s % 4 == 0 {
                ACCENT_AMBER
            } else {
                BORDER_STRONG
            },
        );
    }
}

/// Screen 6: Arranger / Song Mode (`PRD §7.8`) — Visual `4 x 4` Rack Mask (`85 x 58 px` tiles),
/// ZERO raw `uint16` hex/decimal strings anywhere (`INV-V3-11`).
fn render_arranger_body(b: &mut PlanBuilder, snap: &AppSnapshot) {
    let focused_r = snap.focus.focused_rack.index();

    // Top Control Bar (y = 52..99, h = 48 px)
    b.fill(RectI16::new(0, BODY_Y, SCREEN_W, 48), BG_PANEL);
    b.button(
        RectI16::new(4, BODY_Y + 2, 132, 44),
        "SONG: OFF",
        BG_CARD,
        BORDER_STRONG,
        1,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::NoOp,
    );
    b.button(
        RectI16::new(140, BODY_Y + 2, 88, 44),
        "+ ROW",
        BG_CARD,
        ACCENT_GREEN,
        1,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::NoOp,
    );
    b.button(
        RectI16::new(232, BODY_Y + 2, 72, 44),
        "DUP",
        BG_CARD,
        BORDER_SUBTLE,
        1,
        TEXT_SECONDARY,
        FontSize::Badge,
        UiMsg::NoOp,
    );
    b.button(
        RectI16::new(308, BODY_Y + 2, 72, 44),
        "DEL",
        BG_CARD,
        BORDER_SUBTLE,
        1,
        TEXT_SECONDARY,
        FontSize::Badge,
        UiMsg::NoOp,
    );
    b.button(
        RectI16::new(384, BODY_Y + 2, 96, 44),
        "FOLLOW",
        BG_CARD_ACTIVE,
        ACCENT_BLUE,
        1,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::NoOp,
    );
    b.label(
        RectI16::new(492, BODY_Y + 14, 300, 22),
        "ROW 01/06 · REP 1/4",
        TEXT_PRIMARY,
        FontSize::Body,
    );

    // Left Song Row List (x = 4..436, 6 visible rows x 432x48 px)
    let section_names = ["INTRO", "GROOVE A", "BREAK", "DROP", "BRIDGE", "OUTRO"];
    for (row_idx, &sec_name) in section_names.iter().enumerate() {
        let ry = BODY_Y + 54 + (row_idx as i16) * 51;
        let row_rect = RectI16::new(4, ry, 432, 48);
        let active_row = row_idx == 0;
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
            RectI16::new(12, ry + 14, 180, 20),
            format!("{:02} {}", row_idx + 1, sec_name),
            TEXT_PRIMARY,
            FontSize::Body,
        );
        // Visual 4x4 micro-pip preview (pure geometry, zero raw mask strings)
        for pip in 0..16usize {
            let pc = (pip % 4) as i16;
            let pr = 3 - (pip / 4) as i16;
            let px = 220 + pc * 9;
            let py = ry + 8 + pr * 8;
            let lit = pip <= row_idx || pip == focused_r;
            b.fill(
                RectI16::new(px, py, 7, 6),
                if lit { rack_color(pip) } else { BG_METER_TRACK },
            );
        }
        b.label(
            RectI16::new(340, ry + 14, 88, 20),
            "x4 REP",
            TEXT_SECONDARY,
            FontSize::Badge,
        );
        b.add_target(row_rect, UiMsg::NoOp);
    }

    // Right Visual 4x4 Rack Mask Pad Picker (85 x 58 px tiles, hardware pad order)
    let pat_num = snap.focus.selected_pattern.get() + 1;
    for r in 0..RACK_COUNT {
        let col = (r % 4) as i16;
        let hw_row = (r / 4) as i16;
        let screen_row = 3 - hw_row;
        let x = 442 + col * 89;
        let y = BODY_Y + 52 + screen_row * 62;
        let tile = RectI16::new(x, y, 85, 58);
        let enabled = r == focused_r || r == 0;
        b.fill(tile, if enabled { BG_CARD_ACTIVE } else { BG_CARD });
        if enabled {
            b.fill(RectI16::new(x + 2, y + 2, 81, 6), rack_color(r));
        }
        b.stroke(
            tile,
            if r == focused_r {
                ACCENT_BLUE
            } else {
                BORDER_SUBTLE
            },
            if r == focused_r { 2 } else { 1 },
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
        b.add_target(tile, UiMsg::SelectMiniRack(RackId::clamped(r as u8)));
    }

    // Bottom Row Parameter Strip (y = 360..408)
    let strip_y = BODY_Y + 308;
    b.button(
        RectI16::new(442, strip_y, 112, 48),
        format!("PAT: P{pat_num:02}"),
        BG_CARD,
        BORDER_STRONG,
        1,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::NoOp,
    );
    b.button(
        RectI16::new(560, strip_y, 108, 48),
        "REP: x4",
        BG_CARD,
        BORDER_STRONG,
        1,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::NoOp,
    );
    b.button(
        RectI16::new(674, strip_y, 120, 48),
        "BPM: PROJ",
        BG_CARD,
        BORDER_STRONG,
        1,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::NoOp,
    );
}

/// Screen 7: Sampling (`PRD §7.9`).
fn render_sampling_body(b: &mut PlanBuilder, snap: &AppSnapshot) {
    let r_num = snap.focus.focused_rack.get() + 1;
    let t_num = snap.focus.selected_track.get() + 1;
    b.fill(RectI16::new(0, BODY_Y, SCREEN_W, 48), BG_PANEL);

    b.button(
        RectI16::new(4, BODY_Y + 2, 140, 44),
        "LIVE RECORD",
        BG_CARD_ACTIVE,
        ACCENT_RED,
        2,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::NoOp,
    );
    b.button(
        RectI16::new(148, BODY_Y + 2, 132, 44),
        "WAVE EDIT",
        BG_CARD,
        BORDER_SUBTLE,
        1,
        TEXT_SECONDARY,
        FontSize::Badge,
        UiMsg::NoOp,
    );
    b.button(
        RectI16::new(284, BODY_Y + 2, 124, 44),
        "RESAMPLE",
        BG_CARD,
        BORDER_SUBTLE,
        1,
        TEXT_SECONDARY,
        FontSize::Badge,
        UiMsg::NoOp,
    );
    b.button(
        RectI16::new(416, BODY_Y + 2, 148, 44),
        "IN: LINE IN",
        BG_CARD,
        BORDER_STRONG,
        1,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::NoOp,
    );
    b.label(
        RectI16::new(580, BODY_Y + 14, 212, 22),
        format!("TARGET R{r_num:02}·T{t_num:02}"),
        ACCENT_CYAN,
        FontSize::Body,
    );

    // Live stereo meter + waveform deck (y = 106..302)
    let wave = RectI16::new(8, BODY_Y + 54, 784, 196);
    b.fill(wave, BG_METER_TRACK);
    b.stroke(wave, BORDER_SUBTLE, 1);
    b.fill(RectI16::new(10, wave.y + 98, 780, 1), BORDER_STRONG);
    b.label(
        RectI16::new(20, wave.y + 12, 340, 20),
        "44.1 KHZ · 24-BIT STEREO CAPTURE",
        TEXT_SECONDARY,
        FontSize::Badge,
    );

    // Bottom Control Deck (y = 310..408)
    let r1_y = BODY_Y + 258;
    b.button(
        RectI16::new(8, r1_y, 152, 48),
        "ARM / REC",
        BG_CARD,
        ACCENT_RED,
        2,
        ACCENT_RED,
        FontSize::Body,
        UiMsg::NoOp,
    );
    b.button(
        RectI16::new(168, r1_y, 112, 48),
        "STOP",
        BG_CARD,
        BORDER_STRONG,
        1,
        TEXT_PRIMARY,
        FontSize::Body,
        UiMsg::Surface(SurfaceAction::TransportStop),
    );
    b.button(
        RectI16::new(288, r1_y, 128, 48),
        "MON: ON",
        BG_CARD_ACTIVE,
        ACCENT_GREEN,
        1,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::NoOp,
    );
    b.button(
        RectI16::new(424, r1_y, 168, 48),
        "THRESH: -24DB",
        BG_CARD,
        BORDER_STRONG,
        1,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::NoOp,
    );
    b.button(
        RectI16::new(600, r1_y, 192, 48),
        "LEN: 2 BAR",
        BG_CARD,
        BORDER_STRONG,
        1,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::NoOp,
    );

    let r2_y = BODY_Y + 312;
    b.button(
        RectI16::new(8, r2_y, 124, 44),
        "TRIM",
        BG_CARD,
        BORDER_SUBTLE,
        1,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::NoOp,
    );
    b.button(
        RectI16::new(140, r2_y, 124, 44),
        "NORM",
        BG_CARD,
        BORDER_SUBTLE,
        1,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::NoOp,
    );
    b.button(
        RectI16::new(272, r2_y, 124, 44),
        "REV",
        BG_CARD,
        BORDER_SUBTLE,
        1,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::NoOp,
    );
    b.button(
        RectI16::new(620, r2_y, 172, 44),
        "BACK TO TRK",
        BG_CARD_ACTIVE,
        ACCENT_BLUE,
        1,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::NavScreen(ScreenId::TrackView),
    );
}

/// Screen 8: Unified `SampleBrowser` (`PRD §7.4`).
fn render_sample_browser_body(b: &mut PlanBuilder, snap: &AppSnapshot) {
    let r_num = snap.focus.focused_rack.get() + 1;
    let t_num = snap.focus.selected_track.get() + 1;
    b.fill(RectI16::new(0, BODY_Y, SCREEN_W, 48), BG_PANEL);

    let target_rect = RectI16::new(4, BODY_Y + 2, 240, 44);
    b.fill(target_rect, BG_CARD_ACTIVE);
    b.stroke(
        target_rect,
        rack_color(snap.focus.selected_track.index()),
        2,
    );
    b.label(
        RectI16::new(12, BODY_Y + 14, 224, 20),
        format!("TARGET: R{r_num:02} · T{t_num:02}"),
        TEXT_PRIMARY,
        FontSize::Body,
    );

    b.button(
        RectI16::new(250, BODY_Y + 2, 76, 44),
        "EMMC",
        BG_CARD_ACTIVE,
        ACCENT_BLUE,
        1,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::NoOp,
    );
    b.button(
        RectI16::new(330, BODY_Y + 2, 72, 44),
        "USB",
        BG_CARD,
        BORDER_SUBTLE,
        1,
        TEXT_SECONDARY,
        FontSize::Badge,
        UiMsg::NoOp,
    );
    b.button(
        RectI16::new(406, BODY_Y + 2, 100, 44),
        "RECENTS",
        BG_CARD,
        BORDER_SUBTLE,
        1,
        TEXT_SECONDARY,
        FontSize::Badge,
        UiMsg::NoOp,
    );
    b.button(
        RectI16::new(510, BODY_Y + 2, 96, 44),
        "AUTO: ON",
        BG_CARD,
        ACCENT_GREEN,
        1,
        ACCENT_GREEN,
        FontSize::Badge,
        UiMsg::NoOp,
    );
    b.button(
        RectI16::new(612, BODY_Y + 2, 90, 44),
        "LOAD",
        BG_CARD_ACTIVE,
        ACCENT_BLUE,
        2,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::NoOp,
    );
    b.button(
        RectI16::new(706, BODY_Y + 2, 90, 44),
        "DONE",
        BG_CARD,
        BORDER_STRONG,
        1,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::NavigateBack,
    );

    // Left Folder Pane (x = 4..236)
    b.button(
        RectI16::new(4, BODY_Y + 54, 232, 44),
        "UP FOLDER",
        BG_CARD,
        BORDER_STRONG,
        1,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::NoOp,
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

    // Right File List (x = 244..740)
    let files = [
        "BD_909_PUNCH.WAV     0.42S",
        "SD_ANALOG_CRISP.WAV  0.35S",
        "CH_CLOSED_TIGHT.WAV  0.12S",
        "OH_BRIGHT_TAIL.WAV   0.78S",
        "CP_VINTAGE_SNAP.WAV  0.29S",
    ];
    for (idx, &file) in files.iter().enumerate() {
        let fy = BODY_Y + 54 + (idx as i16) * 51;
        b.button(
            RectI16::new(244, fy, 496, 48),
            file,
            if idx == 0 { BG_CARD_ACTIVE } else { BG_CARD },
            if idx == 0 { ACCENT_BLUE } else { BORDER_SUBTLE },
            if idx == 0 { 2 } else { 1 },
            TEXT_PRIMARY,
            FontSize::Body,
            UiMsg::NoOp,
        );
    }

    // Right Scroll Rail (x = 746..794)
    b.button(
        RectI16::new(746, BODY_Y + 54, 48, 64),
        "UP",
        BG_CARD,
        BORDER_STRONG,
        1,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::NoOp,
    );
    b.fill(RectI16::new(766, BODY_Y + 124, 8, 114), BG_METER_TRACK);
    b.fill(RectI16::new(766, BODY_Y + 124, 8, 42), ACCENT_BLUE);
    b.button(
        RectI16::new(746, BODY_Y + 244, 48, 64),
        "DN",
        BG_CARD,
        BORDER_STRONG,
        1,
        TEXT_PRIMARY,
        FontSize::Badge,
        UiMsg::NoOp,
    );

    // Bottom Preview Strip (y = 368..412)
    let prev_y = BODY_Y + 314;
    b.fill(RectI16::new(4, prev_y, 692, 44), BG_METER_TRACK);
    b.stroke(RectI16::new(4, prev_y, 692, 44), BORDER_SUBTLE, 1);
    b.label(
        RectI16::new(14, prev_y + 14, 420, 18),
        "PREVIEW · 44.1KHZ 24B ST · LIVE KIT-BUILD READY",
        TEXT_SECONDARY,
        FontSize::Badge,
    );
    b.button(
        RectI16::new(702, prev_y, 92, 44),
        "PLAY",
        BG_CARD_ACTIVE,
        ACCENT_GREEN,
        1,
        ACCENT_GREEN,
        FontSize::Badge,
        UiMsg::TogglePlay,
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
            b.label(
                RectI16::new(224, BODY_Y + 60, 480, 18),
                "DIN MIDI THRU (GPIO1_IO05 MIDI_PASS)",
                TEXT_SECONDARY,
                FontSize::Badge,
            );
            let pass = snap.config.midi_pass;
            b.button(
                RectI16::new(224, BODY_Y + 86, 220, 48),
                if pass {
                    "MIDI PASS: ON"
                } else {
                    "MIDI PASS: OFF"
                },
                if pass { BG_CARD_ACTIVE } else { BG_CARD },
                if pass { ACCENT_GREEN } else { BORDER_STRONG },
                if pass { 2 } else { 1 },
                TEXT_PRIMARY,
                FontSize::Body,
                UiMsg::SetMidiPass(!pass),
            );
            b.label(
                RectI16::new(224, BODY_Y + 154, 480, 18),
                "CLOCK SOURCE: INTERNAL · USB-B S1R72V27 READY",
                TEXT_SECONDARY,
                FontSize::Badge,
            );
        }
        UtilityTab::StorageUsb => {
            b.label(
                RectI16::new(224, BODY_Y + 62, 540, 20),
                "FAT32 6-PHASE B.COMMIT WAL · FLOOR >= 256 MIB",
                TEXT_PRIMARY,
                FontSize::Body,
            );
            b.label(
                RectI16::new(224, BODY_Y + 90, 540, 18),
                "ZERO-FLASH ACTIVE (MTD / UBI / MMCBLK0 RAW BLOCKED)",
                ACCENT_GREEN,
                FontSize::Badge,
            );
            b.button(
                RectI16::new(224, BODY_Y + 128, 240, 48),
                "SAFE EJECT USB",
                BG_CARD,
                ACCENT_AMBER,
                1,
                TEXT_PRIMARY,
                FontSize::Body,
                UiMsg::Surface(SurfaceAction::UsbSafeEject),
            );
        }
        UtilityTab::PluginsClap => {
            b.label(
                RectI16::new(224, BODY_Y + 62, 540, 20),
                "ARMHF CLAP 1.2 HOST · SEALED MEMFD PREFLIGHT",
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
                RectI16::new(224, BODY_Y + 128, 240, 48),
                "RESCAN PLUGINS",
                BG_CARD,
                ACCENT_BLUE,
                1,
                TEXT_PRIMARY,
                FontSize::Body,
                UiMsg::NoOp,
            );
        }
        UtilityTab::SystemPower => {
            b.label(
                RectI16::new(224, BODY_Y + 62, 540, 20),
                "SP16:LIVE V3 · MAINLINE LINUX 6.12 LTS",
                TEXT_PRIMARY,
                FontSize::Body,
            );
            b.label(
                RectI16::new(224, BODY_Y + 90, 540, 18),
                "BOOT-CONTRACT V0.2 · ZERO-FLASH · H-05 SAFE",
                ACCENT_GREEN,
                FontSize::Badge,
            );
            b.button(
                RectI16::new(224, BODY_Y + 132, 240, 48),
                "RETURN TO SP16BOOT",
                BG_CARD_ACTIVE,
                ACCENT_BLUE,
                2,
                TEXT_PRIMARY,
                FontSize::Body,
                UiMsg::PowerReturnToBootmenu,
            );
            b.button(
                RectI16::new(224, BODY_Y + 196, 240, 48),
                "SAFE POWER OFF",
                BG_CARD,
                ACCENT_RED,
                2,
                ACCENT_RED,
                FontSize::Body,
                UiMsg::PowerSafeOff,
            );
            b.button(
                RectI16::new(480, BODY_Y + 132, 200, 48),
                "POWER SHEET",
                BG_CARD,
                BORDER_STRONG,
                1,
                TEXT_PRIMARY,
                FontSize::Body,
                UiMsg::OpenPowerSheet,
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

            // Cancel button centered bottom, clear of all 5 targets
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

        // Step 5: Solved candidate ready for live accuracy test + Save/Reset/Cancel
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

        // Reference center reticle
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
    // Absorb underlying body taps cleanly without stealing header visibility.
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

/// Non-blocking toast banner anchored at `y = 56` (`480 x 40 px`, tap-to-dismiss).
fn render_toast_banner(b: &mut PlanBuilder, message: &str) {
    b.button(
        RectI16::new(160, BODY_Y + 4, 480, 40),
        message,
        BG_MODAL,
        ACCENT_AMBER,
        2,
        TEXT_PRIMARY,
        FontSize::Body,
        UiMsg::ClearToast,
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

    for (idx, pad_rgb) in frame.pads_rgb.iter_mut().enumerate() {
        let is_active = if snap.rack_layer_view {
            idx == focused_r
        } else {
            idx == sel_t
        };
        if !snap.rack_layer_view && is_active && snap.selected_track_muted {
            *pad_rgb = [SPI_LED_RGB_MAX, 0, 0];
        } else {
            let dim_shift = if is_active { 0 } else { 2 };
            *pad_rgb = swatch_to_led(theme::rack_color(idx), dim_shift);
        }
    }

    // Step LEDs reflect pattern & transport status
    let pat = snap.focus.selected_pattern.index();
    for (step, step_rgb) in frame.step_rgb.iter_mut().enumerate() {
        if step == pat {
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
    if snap.shift_held {
        frame.button_leds |= 1 << 3;
    }

    frame.clamp_in_place();
    frame
}
