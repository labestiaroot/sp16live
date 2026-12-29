//! XY FX screen (`crates/sp16-ui/src/view/xyfx.rs`).

use sp16_core::xy_fx::XyTrackGroup;
use sp16_core::{XyFxMode, XyFxTarget};
use sp16_model::AppSnapshot;

use crate::msg::{DragKind, UiState};
use crate::theme::{
    with_alpha, ACCENT_AMBER, ACCENT_BLUE, ACCENT_GREEN, BG_CANVAS, BG_PANEL, BORDER_HAIRLINE,
    GRID_LINE, SURFACE_2, SURFACE_3, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
};
use crate::view::{PlanBuilder, TelemetrySnapshot, BODY_Y};
use crate::{ColorRgba8, RectI16, UiMsg, UiTextAlign, UiTextStyle};

fn xy_axis_names(mode: XyFxMode) -> (&'static str, &'static str) {
    match mode {
        XyFxMode::Filter => ("CUTOFF", "RESONANCE"),
        XyFxMode::Delay => ("TIME", "FEEDBACK"),
        XyFxMode::Reverb => ("SIZE", "DECAY"),
        XyFxMode::Flanger => ("RATE", "DEPTH"),
        XyFxMode::Phaser => ("RATE", "DEPTH"),
        XyFxMode::LoFi => ("CRUSH", "TONE"),
        XyFxMode::Distortion => ("DRIVE", "TONE"),
        XyFxMode::Chorus => ("RATE", "DEPTH"),
        XyFxMode::VintagePitch => ("PITCH", "FORMANT"),
        XyFxMode::Looper => ("SPEED", "MODE"),
        XyFxMode::FilterReverb => ("CUTOFF", "REVERB"),
        XyFxMode::FilterDelay => ("CUTOFF", "DELAY"),
        XyFxMode::NoiseSweep => ("CUTOFF", "NOISE"),
        XyFxMode::SynthSweep => ("PITCH", "FILTER"),
        XyFxMode::BeatRepeat => ("LENGTH", "GATE"),
        XyFxMode::Gate => ("THRESH", "RELEASE"),
        XyFxMode::TapeStop => ("STOP", "SPEED"),
        XyFxMode::EchoOut => ("TIME", "FEEDBACK"),
        XyFxMode::Spiral => ("SPEED", "TONE"),
        XyFxMode::PingPong => ("TIME", "WIDTH"),
        XyFxMode::FreqShifter => ("FREQ", "MIX"),
        XyFxMode::Resonator => ("PITCH", "RESONANCE"),
    }
}

fn xy_target_label(target: XyFxTarget) -> String {
    match target {
        XyFxTarget::Master => "MASTER".to_owned(),
        XyFxTarget::SendA => "SEND A".to_owned(),
        XyFxTarget::SendB => "SEND B".to_owned(),
        XyFxTarget::Rack(r) => format!("RACK {}", r + 1),
        XyFxTarget::Track { rack, track } => format!("TRACK R{} T{}", rack + 1, track + 1),
    }
}

fn prev_target(target: XyFxTarget) -> XyFxTarget {
    match target {
        XyFxTarget::Master => XyFxTarget::SendB,
        XyFxTarget::SendA => XyFxTarget::Master,
        XyFxTarget::SendB => XyFxTarget::SendA,
        XyFxTarget::Rack(r) if r > 0 => XyFxTarget::Rack(r - 1),
        XyFxTarget::Rack(_) => XyFxTarget::Track {
            rack: 15,
            track: 15,
        },
        XyFxTarget::Track { rack, track } if track > 0 => XyFxTarget::Track {
            rack: rack.min(15),
            track: track.saturating_sub(1),
        },
        XyFxTarget::Track { rack, .. } if rack > 0 => XyFxTarget::Track {
            rack: rack.saturating_sub(1),
            track: 15,
        },
        XyFxTarget::Track { .. } => XyFxTarget::Rack(15),
    }
}

fn next_target(target: XyFxTarget) -> XyFxTarget {
    match target {
        XyFxTarget::Master => XyFxTarget::SendA,
        XyFxTarget::SendA => XyFxTarget::SendB,
        XyFxTarget::SendB => XyFxTarget::Rack(0),
        XyFxTarget::Rack(r) if r < 15 => XyFxTarget::Rack(r + 1),
        XyFxTarget::Rack(_) => XyFxTarget::Track { rack: 0, track: 0 },
        XyFxTarget::Track { rack, track } if track < 15 => XyFxTarget::Track {
            rack: rack.min(15),
            track: track.saturating_add(1),
        },
        XyFxTarget::Track { rack, .. } if rack < 15 => XyFxTarget::Track {
            rack: rack.saturating_add(1),
            track: 0,
        },
        XyFxTarget::Track { .. } => XyFxTarget::Master,
    }
}

pub(crate) fn render_xy_fx_body(
    b: &mut PlanBuilder,
    snap: &AppSnapshot,
    _telemetry: &TelemetrySnapshot,
    ui: &UiState,
) {
    let xy = ui.xy_fx;
    let advanced = ui.xy_fx_advanced;
    let mode_idx = XyFxMode::ALL
        .iter()
        .position(|m| *m == xy.mode)
        .unwrap_or(0);
    let mode_no = mode_idx + 1;
    let prev_mode = XyFxMode::ALL[(mode_idx + XyFxMode::ALL.len() - 1) % XyFxMode::ALL.len()];
    let next_mode = XyFxMode::ALL[(mode_idx + 1) % XyFxMode::ALL.len()];

    // Left XY Pad (x=8, y=58, w=388, h=350)
    let pad_rect = RectI16::new(8, BODY_Y + 6, 388, 350);
    b.fill_rounded(pad_rect, 6, SURFACE_2);
    b.stroke_rounded(pad_rect, 6, 1, BORDER_HAIRLINE);

    // 4x4 interior grid
    for i in 1..4 {
        let gx = pad_rect.x + ((pad_rect.w as i32 * i) / 4) as i16;
        let gy = pad_rect.y + ((pad_rect.h as i32 * i) / 4) as i16;
        b.fill(
            RectI16::new(gx, pad_rect.y + 10, 1, pad_rect.h.saturating_sub(20)),
            GRID_LINE,
        );
        b.fill(
            RectI16::new(pad_rect.x + 10, gy, pad_rect.w.saturating_sub(20), 1),
            GRID_LINE,
        );
    }

    let cx = pad_rect.x
        + (xy.x.clamp(0.0, 1.0) * f32::from(pad_rect.w.saturating_sub(1))).round() as i16;
    let cy = pad_rect.y
        + ((1.0 - xy.y.clamp(0.0, 1.0)) * f32::from(pad_rect.h.saturating_sub(1))).round() as i16;
    let axis_color = with_alpha(ACCENT_BLUE, 140);
    b.fill(
        RectI16::new(cx, pad_rect.y + 6, 1, pad_rect.h.saturating_sub(12)),
        axis_color,
    );
    b.fill(
        RectI16::new(pad_rect.x + 6, cy, pad_rect.w.saturating_sub(12), 1),
        axis_color,
    );

    // Glowing XY cursor dot
    let glow = RectI16::new(cx - 8, cy - 8, 16, 16);
    b.fill_rounded(glow, 8, with_alpha(ACCENT_BLUE, 70));
    b.stroke_rounded(glow, 8, 1, with_alpha(ACCENT_BLUE, 170));
    b.fill_rounded(RectI16::new(cx - 4, cy - 4, 8, 8), 4, ACCENT_BLUE);
    b.fill_rounded(RectI16::new(cx - 2, cy - 2, 4, 4), 2, TEXT_PRIMARY);

    b.styled_text(
        RectI16::new(pad_rect.x + 10, pad_rect.y + 8, 80, 14),
        "X/Y PAD",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    let status = if xy.bypass {
        ("BYPASS", ACCENT_AMBER)
    } else if xy.hold || xy.latch {
        ("HOLD", ACCENT_BLUE)
    } else if xy.touch {
        ("ACTIVE", ACCENT_GREEN)
    } else {
        ("IDLE", TEXT_MUTED)
    };
    let status_rect = RectI16::new(pad_rect.right() as i16 - 72, pad_rect.y + 8, 62, 20);
    b.fill_rounded(status_rect, 4, SURFACE_2);
    b.stroke_rounded(status_rect, 4, 1, with_alpha(status.1, 160));
    b.styled_text(
        status_rect,
        status.0,
        UiTextStyle::Caption,
        UiTextAlign::Center,
        status.1,
    );
    b.styled_text(
        RectI16::new(pad_rect.x + 10, pad_rect.bottom() as i16 - 22, 180, 14),
        format!(
            "X {:>3}%  Y {:>3}%",
            (xy.x * 100.0).round() as u16,
            (xy.y * 100.0).round() as u16
        ),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    b.add_drag_target(pad_rect, DragKind::XyFxPad);

    // Right Control Column (x=404, y=58, w=388, h=350)
    let col_x: i16 = 404;
    let col_y: i16 = BODY_Y + 6;
    let col_w: u16 = 388;
    let col_rect = RectI16::new(col_x, col_y, col_w, 350);
    b.fill_rounded(col_rect, 6, BG_CANVAS);

    let target_pill = RectI16::new(col_x + col_w as i16 - 150, col_y, 150, 28);
    b.fill_rounded(target_pill, 4, SURFACE_2);
    b.stroke_rounded(target_pill, 4, 1, BORDER_HAIRLINE);
    b.styled_text(
        target_pill,
        format!("TARGET: {}", xy_target_label(xy.target)),
        UiTextStyle::Caption,
        UiTextAlign::Center,
        TEXT_PRIMARY,
    );

    // Mode stepper row (y=92, h=42)
    let mode_y = col_y + 34;
    b.matte_button(
        RectI16::new(col_x, mode_y, 44, 42),
        "<",
        false,
        UiMsg::SetXyFxMode(prev_mode),
    );
    let mode_mid = RectI16::new(col_x + 48, mode_y, 292, 42);
    b.fill_rounded(mode_mid, 4, SURFACE_3);
    b.stroke_rounded(mode_mid, 4, 1, with_alpha(ACCENT_BLUE, 180));
    b.styled_text(
        mode_mid,
        format!("{mode_no:02}/22  {}", xy.mode.label()),
        UiTextStyle::BodyStrong,
        UiTextAlign::Center,
        TEXT_PRIMARY,
    );
    b.matte_button(
        RectI16::new(col_x + 344, mode_y, 44, 42),
        ">",
        false,
        UiMsg::SetXyFxMode(next_mode),
    );

    // 4-toggle row (y=142, h=42)
    let tog_y = col_y + 84;
    let tog_w: u16 = 92;
    let tog_gap: i16 = 6;
    let toggles: [(&str, bool, UiMsg); 4] = [
        (
            "HOLD",
            xy.hold,
            UiMsg::SetXyFxToggle {
                hold: Some(!xy.hold),
                latch: None,
                strip_enabled: None,
                bypass: None,
                reverse: None,
                limiter: None,
            },
        ),
        (
            "LATCH",
            xy.latch,
            UiMsg::SetXyFxToggle {
                hold: None,
                latch: Some(!xy.latch),
                strip_enabled: None,
                bypass: None,
                reverse: None,
                limiter: None,
            },
        ),
        (
            "STRIP",
            xy.strip_enabled,
            UiMsg::SetXyFxToggle {
                hold: None,
                latch: None,
                strip_enabled: Some(!xy.strip_enabled),
                bypass: None,
                reverse: None,
                limiter: None,
            },
        ),
        (
            "BYPASS",
            xy.bypass,
            UiMsg::SetXyFxToggle {
                hold: None,
                latch: None,
                strip_enabled: None,
                bypass: Some(!xy.bypass),
                reverse: None,
                limiter: None,
            },
        ),
    ];
    for (i, (label, active, msg)) in toggles.into_iter().enumerate() {
        let x = col_x + (i as i16) * (tog_w as i16 + tog_gap);
        let accent = if label == "BYPASS" {
            ACCENT_AMBER
        } else {
            ACCENT_BLUE
        };
        b.semantic_button(
            RectI16::new(x, tog_y, tog_w, 42),
            label,
            active,
            accent,
            msg,
        );
    }

    // Wet/Mix stepper (y=192, h=42)
    let mix_y = col_y + 134;
    let mix_pct = (xy.mix.clamp(0.0, 1.0) * 100.0).round() as u16;
    b.matte_button(
        RectI16::new(col_x, mix_y, 44, 42),
        "-",
        false,
        UiMsg::SetXyFxMix((xy.mix - 0.05).clamp(0.0, 1.0)),
    );
    let mix_mid = RectI16::new(col_x + 48, mix_y, 292, 42);
    b.fill_rounded(mix_mid, 4, SURFACE_2);
    b.stroke_rounded(mix_mid, 4, 1, BORDER_HAIRLINE);
    b.styled_text(
        mix_mid,
        format!("WET / MIX  {mix_pct}%"),
        UiTextStyle::BodyStrong,
        UiTextAlign::Center,
        TEXT_PRIMARY,
    );
    b.matte_button(
        RectI16::new(col_x + 344, mix_y, 44, 42),
        "+",
        false,
        UiMsg::SetXyFxMix((xy.mix + 0.05).clamp(0.0, 1.0)),
    );

    // Output/Routing stepper (y=242, h=42)
    let out_y = col_y + 184;
    b.matte_button(
        RectI16::new(col_x, out_y, 44, 42),
        "-",
        false,
        UiMsg::SetXyFxTarget(prev_target(xy.target)),
    );
    let out_mid = RectI16::new(col_x + 48, out_y, 292, 42);
    b.fill_rounded(out_mid, 4, SURFACE_2);
    b.stroke_rounded(out_mid, 4, 1, BORDER_HAIRLINE);
    b.styled_text(
        out_mid,
        format!("OUTPUT / ROUTING  {}", xy_target_label(xy.target)),
        UiTextStyle::BodyStrong,
        UiTextAlign::Center,
        TEXT_PRIMARY,
    );
    b.matte_button(
        RectI16::new(col_x + 344, out_y, 44, 42),
        "+",
        false,
        UiMsg::SetXyFxTarget(next_target(xy.target)),
    );

    let (x_name, y_name) = xy_axis_names(xy.mode);
    let read_y = col_y + 234;
    let read_w: u16 = 190;
    let read_h: u16 = 46;
    let readouts: [(&str, &str, i16, crate::ColorRgba8); 2] = [
        ("X AXIS", x_name, col_x, with_alpha(ACCENT_BLUE, 170)),
        (
            "Y AXIS",
            y_name,
            col_x + col_w as i16 - read_w as i16,
            ACCENT_GREEN,
        ),
    ];
    for (idx, (axis_lbl, param_name, rx, accent)) in readouts.iter().enumerate() {
        let card = RectI16::new(*rx, read_y, read_w, read_h);
        b.fill_rounded(card, 4, BG_PANEL);
        b.stroke_rounded(card, 4, 1, with_alpha(*accent, 120));
        b.fill(RectI16::new(card.x + 1, card.y + 1, 3, card.h - 2), *accent);
        b.styled_text(
            RectI16::new(card.x + 10, card.y + 5, card.w - 16, 13),
            format!("{axis_lbl} · {param_name}"),
            UiTextStyle::Caption,
            UiTextAlign::Left,
            TEXT_SECONDARY,
        );
        let value_pct = if idx == 0 { xy.x } else { xy.y };
        b.styled_text(
            RectI16::new(card.x + 10, card.y + 22, card.w - 16, 18),
            format!("{:>3}%", (value_pct.clamp(0.0, 1.0) * 100.0).round() as u16),
            UiTextStyle::BodyStrong,
            UiTextAlign::Left,
            TEXT_PRIMARY,
        );
        let bar_x = card.x + 72;
        let bar_w = card.w.saturating_sub(82);
        let bar = RectI16::new(bar_x, card.y + 28, bar_w, 6);
        b.fill_rounded(bar, 3, BG_PANEL);
        let fill_w = ((u32::from(bar_w) * ((value_pct.clamp(0.0, 1.0) * 100.0).round() as u32))
            / 100) as u16;
        if fill_w > 0 {
            b.fill_rounded(RectI16::new(bar_x, bar.y, fill_w.max(2), bar.h), 3, *accent);
        }
    }
    let panel_y = col_y + 282;
    let chip_h: u16 = 22;
    let chip_gap: i16 = 4;
    let chip_w: u16 = (col_w - (4 * chip_gap as u16)) / 5;
    if !advanced {
        let cards: [(String, ColorRgba8); 5] = [
            (
                format!(
                    "X AXIS  {:>3}%",
                    (xy.x.clamp(0.0, 1.0) * 100.0).round() as u16
                ),
                with_alpha(ACCENT_BLUE, 170),
            ),
            (
                format!(
                    "Y AXIS  {:>3}%",
                    (xy.y.clamp(0.0, 1.0) * 100.0).round() as u16
                ),
                ACCENT_GREEN,
            ),
            (
                format!(
                    "MIX  {:>3}%",
                    (xy.mix.clamp(0.0, 1.0) * 100.0).round() as u16
                ),
                TEXT_PRIMARY,
            ),
            (format!("MODE  {mode_no:02}/22"), TEXT_PRIMARY),
            (
                format!("ACTIVE GROUP/TARGET  {}", xy_target_label(xy.target)),
                ACCENT_AMBER,
            ),
        ];
        for (i, (text, accent)) in cards.iter().enumerate() {
            let cx = col_x + (i as i16) * (chip_w as i16 + chip_gap);
            let rect = RectI16::new(cx, panel_y, chip_w, chip_h);
            b.fill_rounded(rect, 4, SURFACE_2);
            b.stroke_rounded(rect, 4, 1, with_alpha(*accent, 120));
            b.styled_text(
                rect,
                text.clone(),
                UiTextStyle::Caption,
                UiTextAlign::Center,
                TEXT_PRIMARY,
            );
        }
    } else {
        let group_txt = match xy.track_group {
            XyTrackGroup::All => "ALL",
            XyTrackGroup::Output => "OUT",
            XyTrackGroup::GroupA => "GRP A",
            XyTrackGroup::GroupB => "GRP B",
        };
        let cards: [String; 5] = [
            format!("GROUP  {}", group_txt),
            format!("REV  {}", if xy.reverse { "ON" } else { "OFF" }),
            format!("LIM  {}", if xy.limiter { "ON" } else { "OFF" }),
            format!(
                "LOOP  {}  {:.1}x",
                if xy.looper_active { "ON" } else { "OFF" },
                xy.looper_speed
            ),
            format!("REL  {}ms", xy.release_ms.round() as u16),
        ];
        for (i, text) in cards.iter().enumerate() {
            let cx = col_x + (i as i16) * (chip_w as i16 + chip_gap);
            let rect = RectI16::new(cx, panel_y, chip_w, chip_h);
            b.fill_rounded(rect, 4, SURFACE_2);
            b.stroke_rounded(rect, 4, 1, BORDER_HAIRLINE);
            b.styled_text(
                rect,
                text.clone(),
                UiTextStyle::Caption,
                UiTextAlign::Center,
                TEXT_PRIMARY,
            );
        }
    }

    // Bottom mode switch (y=366, h=42)
    let sw_y = col_y + 290;
    b.matte_button(
        RectI16::new(col_x, sw_y, 192, 42),
        "PERFORM",
        !advanced,
        UiMsg::SetXyFxAdvanced(false),
    );
    b.matte_button(
        RectI16::new(col_x + 196, sw_y, 192, 42),
        "ADVANCED",
        advanced,
        UiMsg::SetXyFxAdvanced(true),
    );

    let _ = snap;
}

#[cfg(test)]
mod tests {
    use crate::msg::{update_ui, UiMsg, UiState};
    use crate::view::view_ui;
    use crate::{DrawCmd, ScreenId, TelemetrySnapshot};
    use sp16_model::AppModel;

    fn collect_text(plan: &crate::RenderPlan) -> Vec<String> {
        plan.commands
            .iter()
            .filter_map(|c| match c {
                DrawCmd::StyledText { text, .. } | DrawCmd::TextLabel { text, .. } => {
                    Some(text.clone())
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn xyfx_perform_and_advanced_render_distinct_panels() {
        let mut model = AppModel::new();
        let mut ui = UiState::new();
        let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::FxBuses));
        let _ = update_ui(&mut model, &mut ui, UiMsg::OpenXyFx);
        let _ = update_ui(&mut model, &mut ui, UiMsg::SetXyFxAdvanced(false));
        let snap = model.snapshot();
        let tel = TelemetrySnapshot::from_snapshot(&snap);
        let plan_perf = view_ui(&snap, &tel, &ui);
        let perf_texts = collect_text(&plan_perf);
        let perf_joined = perf_texts.join(" ");
        let _ = update_ui(&mut model, &mut ui, UiMsg::SetXyFxAdvanced(true));
        let snap2 = model.snapshot();
        let tel2 = TelemetrySnapshot::from_snapshot(&snap2);
        let plan_adv = view_ui(&snap2, &tel2, &ui);
        let adv_texts = collect_text(&plan_adv);
        let adv_joined = adv_texts.join(" ");

        assert_ne!(perf_texts, adv_texts);
        assert!(perf_joined.contains("X AXIS"));
        assert!(perf_joined.contains("Y AXIS"));
        assert!(perf_joined.contains("MIX"));
        assert!(perf_joined.contains("MODE"));
        assert!(adv_joined.contains("GROUP"));
        assert!(adv_joined.contains("REV"));
        assert!(adv_joined.contains("LIM"));
        assert!(adv_joined.contains("LOOP"));
        assert!(adv_joined.contains("REL"));

        for cmd in plan_perf.commands.iter().chain(plan_adv.commands.iter()) {
            if let DrawCmd::StyledText { rect, .. } = cmd {
                assert_eq!(rect.clamp_to_screen(), *rect);
            }
        }
    }
}
