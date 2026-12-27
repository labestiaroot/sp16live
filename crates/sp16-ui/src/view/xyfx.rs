//! XY FX screen (`crates/sp16-ui/src/view/xyfx.rs`).

use sp16_core::{XyFxMode, XyFxTarget};
use sp16_model::AppSnapshot;

use crate::msg::{DragKind, UiState};
use crate::theme::{
    ACCENT_BLUE, ACCENT_GREEN, BG_PANEL, BORDER_HAIRLINE, TEXT_MUTED, TEXT_PRIMARY,
    TEXT_SECONDARY,
};
use crate::view::{PlanBuilder, TelemetrySnapshot, BODY_Y};
use crate::{RectI16, UiMsg, UiTextAlign, UiTextStyle};

pub(crate) fn render_xy_fx_body(
    b: &mut PlanBuilder,
    snap: &AppSnapshot,
    _telemetry: &TelemetrySnapshot,
    ui: &UiState,
) {
    let xy = ui.xy_fx;
    let advanced = ui.xy_fx_advanced;

    // Sub-tabs
    b.matte_button(
        RectI16::new(4, BODY_Y + 4, 392, 40),
        "PERFORM",
        !advanced,
        UiMsg::SetXyFxAdvanced(false),
    );
    b.matte_button(
        RectI16::new(400, BODY_Y + 4, 396, 40),
        "ADVANCED",
        advanced,
        UiMsg::SetXyFxAdvanced(true),
    );

    // Large tactile XY pad
    let pad_rect = RectI16::new(12, BODY_Y + 52, 440, 300);
    b.fill_rounded(pad_rect, 6, BG_PANEL);
    b.stroke_rounded(pad_rect, 6, 1, BORDER_HAIRLINE);
    b.styled_text(
        RectI16::new(pad_rect.x + 8, pad_rect.y + 8, 180, 14),
        format!("XY PAD · X {:.2}  Y {:.2}", xy.x, xy.y),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    b.styled_text(
        RectI16::new(pad_rect.x + 8, pad_rect.bottom() as i16 - 20, 260, 14),
        "K1 MODE  K2 X  K3 Y  K4 MIX  K5 HOLD  K6 TARGET",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_MUTED,
    );
    b.add_drag_target(pad_rect, DragKind::XyFxPad);

    // Side control rail
    let rail_x: i16 = 464;
    let rail_y = BODY_Y + 52;
    b.fill_rounded(RectI16::new(rail_x, rail_y, 324, 300), 4, BG_PANEL);
    b.stroke_rounded(RectI16::new(rail_x, rail_y, 324, 300), 4, 1, BORDER_HAIRLINE);

    let mode_idx = XyFxMode::ALL
        .iter()
        .position(|m| *m == xy.mode)
        .unwrap_or(0)
        + 1;
    b.matte_button(
        RectI16::new(rail_x + 8, rail_y + 8, 308, 40),
        format!("< {:02}/22  {}  >", mode_idx, xy.mode.label()),
        true,
        UiMsg::CycleXyFxMode,
    );

    // Toggles
    let toggles: [(&str, bool, UiMsg); 6] = [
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
        (
            "WET/MIX",
            xy.mix > 0.001,
            UiMsg::SetXyFxToggle {
                hold: None,
                latch: None,
                strip_enabled: None,
                bypass: None,
                reverse: None,
                limiter: None,
            },
        ),
        (
            "OUTPUT/ROUTING",
            true,
            UiMsg::CycleXyFxTarget,
        ),
    ];
    for (idx, (label, active, msg)) in toggles.iter().enumerate() {
        let col = idx % 3;
        let row = idx / 3;
        let x = rail_x + 8 + (col as i16) * 104;
        let y = rail_y + 56 + (row as i16) * 48;
        let is_output = *label == "OUTPUT/ROUTING";
        let text = if is_output {
            "ROUTING".to_owned()
        } else {
            (*label).to_owned()
        };
        b.semantic_button(
            RectI16::new(x, y, 100, 40),
            text,
            *active,
            if *active { ACCENT_GREEN } else { ACCENT_BLUE },
            *msg,
        );
    }

    b.styled_text(
        RectI16::new(rail_x + 8, rail_y + 160, 308, 16),
        format!("WET/MIX: {}%", (xy.mix * 100.0).round() as u16),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );

    let target_txt = match xy.target {
        XyFxTarget::Master => "MASTER".to_owned(),
        XyFxTarget::SendA => "SEND A".to_owned(),
        XyFxTarget::SendB => "SEND B".to_owned(),
        XyFxTarget::Rack(r) => format!("RACK {}", r + 1),
        XyFxTarget::Track { rack, track } => format!("TRACK R{}T{}", rack + 1, track + 1),
    };
    b.matte_button(
        RectI16::new(rail_x + 8, rail_y + 182, 308, 40),
        format!("OUTPUT/ROUTING: {target_txt}"),
        true,
        UiMsg::CycleXyFxTarget,
    );

    b.matte_button(
        RectI16::new(rail_x + 8, rail_y + 232, 150, 40),
        "MODE PREV/NEXT",
        false,
        UiMsg::CycleXyFxMode,
    );
    b.styled_text(
        RectI16::new(rail_x + 166, rail_y + 244, 150, 16),
        format!("{:02} / 22 · {}", mode_idx, xy.mode.label()),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );

    let _ = snap;
}
