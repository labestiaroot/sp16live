//! XY FX screen (`crates/sp16-ui/src/view/xyfx.rs`).

use sp16_core::{XyFxMode, XyFxTarget};
use sp16_model::AppSnapshot;

use crate::msg::{DragKind, UiState};
use crate::theme::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_GREEN, ACCENT_RED, BG_CANVAS, BG_PANEL, BORDER_HAIRLINE,
    SURFACE_1, SURFACE_2, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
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
        RectI16::new(pad_rect.x + 8, pad_rect.y + 8, 120, 14),
        format!("XY: {:.2}, {:.2}", xy.x, xy.y),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    b.add_drag_target(pad_rect, DragKind::XyFxPad);

    // Side control rail
    let rail_x: i16 = 464;
    let rail_y = BODY_Y + 52;
    b.fill_rounded(RectI16::new(rail_x, rail_y, 324, 300), 4, BG_PANEL);
    b.stroke_rounded(RectI16::new(rail_x, rail_y, 324, 300), 4, 1, BORDER_HAIRLINE);

    // Effect selector
    b.matte_button(
        RectI16::new(rail_x + 8, rail_y + 8, 308, 40),
        format!("EFFECT: {}", xy.mode.label()),
        true,
        UiMsg::CycleXyFxMode,
    );

    // Toggles
    let toggles: [(&str, bool, UiMsg); 6] = [
        ("HOLD", xy.hold, UiMsg::SetXyFxToggle { hold: Some(!xy.hold), latch: None, strip_enabled: None, bypass: None, reverse: None, limiter: None }),
        ("LATCH", xy.latch, UiMsg::SetXyFxToggle { hold: None, latch: Some(!xy.latch), strip_enabled: None, bypass: None, reverse: None, limiter: None }),
        ("STRIP", xy.strip_enabled, UiMsg::SetXyFxToggle { hold: None, latch: None, strip_enabled: Some(!xy.strip_enabled), bypass: None, reverse: None, limiter: None }),
        ("BYPASS", xy.bypass, UiMsg::SetXyFxToggle { hold: None, latch: None, strip_enabled: None, bypass: Some(!xy.bypass), reverse: None, limiter: None }),
        ("REVERSE", xy.reverse, UiMsg::SetXyFxToggle { hold: None, latch: None, strip_enabled: None, bypass: None, reverse: Some(!xy.reverse), limiter: None }),
        ("LIMITER", xy.limiter, UiMsg::SetXyFxToggle { hold: None, latch: None, strip_enabled: None, bypass: None, reverse: None, limiter: Some(!xy.limiter) }),
    ];
    for (idx, (label, active, msg)) in toggles.iter().enumerate() {
        let col = idx % 3;
        let row = idx / 3;
        let x = rail_x + 8 + (col as i16) * 104;
        let y = rail_y + 56 + (row as i16) * 48;
        b.semantic_button(
            RectI16::new(x, y, 100, 40),
            *label,
            *active,
            if *active { ACCENT_GREEN } else { ACCENT_BLUE },
            *msg,
        );
    }

    // WET/MIX
    b.styled_text(
        RectI16::new(rail_x + 8, rail_y + 160, 308, 14),
        format!("WET/MIX: {}%", (xy.mix * 100.0).round() as u16),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );

    // OUTPUT target
    let target_txt = match xy.target {
        XyFxTarget::Master => "Master".to_owned(),
        XyFxTarget::SendA => "Send A".to_owned(),
        XyFxTarget::SendB => "Send B".to_owned(),
        XyFxTarget::Rack(r) => format!("Rack {}", r + 1),
        XyFxTarget::Track { rack, track } => format!("Track R{}T{}", rack + 1, track + 1),
    };
    b.matte_button(
        RectI16::new(rail_x + 8, rail_y + 180, 308, 40),
        format!("OUTPUT: {}", target_txt),
        true,
        UiMsg::CycleXyFxTarget,
    );

    // 22-mode list (text only), split into two columns
    for (i, mode) in XyFxMode::ALL.iter().enumerate() {
        let col = i / 11;
        let row = i % 11;
        let x = rail_x + 8 + (col as i16) * 154;
        let y = rail_y + 228 + (row as i16) * 12;
        b.styled_text(
            RectI16::new(x, y, 150, 12),
            mode.label(),
            UiTextStyle::Caption,
            UiTextAlign::Left,
            if xy.mode == *mode { ACCENT_BLUE } else { TEXT_MUTED },
        );
    }

    // Bottom info
    b.styled_text(
        RectI16::new(12, BODY_Y + 360, 440, 20),
        "TOUCH PAD: X/Y  |  K1 Effect  K2 X  K3 Y  K4 Mix  K5 Hold  K6 Target",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_MUTED,
    );
    let _ = ui;
    let _ = snap;
    let _ = ACCENT_AMBER;
    let _ = ACCENT_RED;
    let _ = SURFACE_1;
    let _ = SURFACE_2;
    let _ = BG_CANVAS;
    let _ = TEXT_PRIMARY;
}
