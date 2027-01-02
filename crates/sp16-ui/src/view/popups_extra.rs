//! Compact floating popups: pitch range, input sources, MIDI channels.

use crate::msg::UiState;
use crate::theme::{
    ACCENT_BLUE, BG_MODAL, BORDER_HAIRLINE, BORDER_STRONG, SHADOW_MODAL, SURFACE_2, SURFACE_3,
    TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
};
use crate::view::{PlanBuilder, BODY_Y};
use crate::{RectI16, UiMsg, UiTextAlign, UiTextStyle, BODY_H, SCREEN_W};

const SCRIM: crate::ColorRgba8 = crate::ColorRgba8::rgba(0, 0, 0, 120);

fn clear_modal_surfaces(b: &mut PlanBuilder) {
    b.fill(RectI16::new(0, BODY_Y, SCREEN_W, BODY_H), SCRIM);
}

fn render_modal_chrome(b: &mut PlanBuilder, modal: RectI16, title: &str, subtitle: &str) {
    b.shadow(modal, 5, 10, SHADOW_MODAL);
    b.fill_rounded(modal, 5, BG_MODAL);
    b.fill(
        RectI16::new(modal.x + 1, modal.y + 2, modal.w.saturating_sub(2), 40),
        SURFACE_2,
    );
    b.fill(
        RectI16::new(modal.x + 1, modal.y, modal.w.saturating_sub(2), 2),
        ACCENT_BLUE,
    );
    b.fill(
        RectI16::new(modal.x, modal.y + 42, modal.w, 1),
        BORDER_HAIRLINE,
    );
    b.stroke_rounded(modal, 5, 1, BORDER_STRONG);
    b.styled_text(
        RectI16::new(modal.x + 16, modal.y + 12, modal.w.saturating_sub(80), 18),
        title,
        UiTextStyle::BodyStrong,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );
    b.styled_text(
        RectI16::new(
            modal.x + 16,
            modal.y + modal.h as i16 - 24,
            modal.w.saturating_sub(32),
            14,
        ),
        subtitle,
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_MUTED,
    );
    let close_rect = RectI16::new(modal.x + modal.w as i16 - 56, modal.y + 6, 44, 40);
    b.styled_text(
        close_rect,
        "X",
        UiTextStyle::BodyStrong,
        UiTextAlign::Center,
        TEXT_SECONDARY,
    );
    b.add_target(close_rect, UiMsg::CloseExtraPopups);
}

fn render_option_row(
    b: &mut PlanBuilder,
    rect: RectI16,
    label: &str,
    selected: bool,
    action: Option<UiMsg>,
) {
    let bg = if selected { SURFACE_3 } else { SURFACE_2 };
    let fg = if selected {
        TEXT_PRIMARY
    } else {
        TEXT_SECONDARY
    };
    let border = if selected {
        ACCENT_BLUE
    } else {
        BORDER_HAIRLINE
    };
    b.fill_rounded(rect, 4, bg);
    b.stroke_rounded(rect, 4, 1, border);
    b.styled_text(
        RectI16::new(rect.x + 10, rect.y + 12, rect.w.saturating_sub(20), 18),
        label,
        UiTextStyle::BodyStrong,
        UiTextAlign::Center,
        fg,
    );
    if let Some(action) = action {
        b.add_target(rect, action);
    }
}

pub(crate) fn render_extra_popups(b: &mut PlanBuilder, ui: &UiState) {
    if ui.pitch_range_popup.open {
        render_pitch_range_popup(b, ui);
    } else if ui.input_sources_popup.open {
        render_input_sources_popup(b, ui);
    } else if ui.midi_channels_popup.open {
        render_midi_channels_popup(b, ui);
    } else if ui.adsr_setting_popup.open {
        render_adsr_setting_popup(b, ui);
    } else if ui.lfo_setting_popup.open {
        render_lfo_setting_popup(b, ui);
    } else if ui.lfo_shape_popup.open {
        render_lfo_shape_popup(b, ui);
    }
}

fn render_pitch_range_popup(b: &mut PlanBuilder, ui: &UiState) {
    clear_modal_surfaces(b);
    let modal = RectI16::new(220, 132, 360, 216);
    render_modal_chrome(
        b,
        modal,
        "PITCH RANGE",
        "Select semitone range · BACK closes",
    );
    let options: [(u8, &str); 5] = [
        (2, "2 ST"),
        (5, "5 ST"),
        (7, "7 ST"),
        (12, "12 ST"),
        (24, "24 ST"),
    ];
    for (i, (val, label)) in options.iter().enumerate() {
        let col = (i % 3) as i16;
        let row = (i / 3) as i16;
        let rect = RectI16::new(modal.x + 16 + col * 112, modal.y + 60 + row * 56, 100, 44);
        render_option_row(b, rect, label, ui.pitch_range_popup.semitones == *val, None);
    }
}

fn render_input_sources_popup(b: &mut PlanBuilder, ui: &UiState) {
    clear_modal_surfaces(b);
    let modal = RectI16::new(200, 140, 400, 200);
    render_modal_chrome(
        b,
        modal,
        "INPUT SOURCE",
        "Choose recording source · BACK closes",
    );
    let options: [(u8, &str); 4] = [
        (0, "EXT L/R"),
        (1, "MAIN RESAMPLE"),
        (2, "TRACK"),
        (3, "RACK"),
    ];
    for (i, (val, label)) in options.iter().enumerate() {
        let col = (i % 2) as i16;
        let row = (i / 2) as i16;
        let rect = RectI16::new(modal.x + 16 + col * 184, modal.y + 60 + row * 56, 168, 44);
        render_option_row(
            b,
            rect,
            label,
            ui.input_sources_popup.selected == *val,
            None,
        );
    }
}

fn render_midi_channels_popup(b: &mut PlanBuilder, ui: &UiState) {
    clear_modal_surfaces(b);
    let modal = RectI16::new(170, 108, 460, 280);
    render_modal_chrome(
        b,
        modal,
        "MIDI CHANNELS",
        "IN / OUT channel mapping · BACK closes",
    );

    b.styled_text(
        RectI16::new(modal.x + 16, modal.y + 50, 100, 14),
        "MIDI IN",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_MUTED,
    );
    b.styled_text(
        RectI16::new(modal.x + 16, modal.y + 152, 100, 14),
        "MIDI OUT",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_MUTED,
    );

    // IN row: OMNI + 1..8 shown compactly (covers common case, keeps >=44x40 targets)
    let in_labels: [(u8, &str); 9] = [
        (0, "OMNI"),
        (1, "1"),
        (2, "2"),
        (3, "3"),
        (4, "4"),
        (5, "5"),
        (6, "6"),
        (7, "7"),
        (8, "8"),
    ];
    for (i, (val, label)) in in_labels.iter().enumerate() {
        let col = (i % 5) as i16;
        let row = (i / 5) as i16;
        let rect = RectI16::new(modal.x + 16 + col * 84, modal.y + 66 + row * 42, 76, 40);
        render_option_row(
            b,
            rect,
            label,
            ui.midi_channels_popup.in_channel == *val,
            None,
        );
    }

    // OUT row: 1..8
    let out_labels: [(u8, &str); 8] = [
        (1, "1"),
        (2, "2"),
        (3, "3"),
        (4, "4"),
        (5, "5"),
        (6, "6"),
        (7, "7"),
        (8, "8"),
    ];
    for (i, (val, label)) in out_labels.iter().enumerate() {
        let col = (i % 5) as i16;
        let row = (i / 5) as i16;
        let rect = RectI16::new(modal.x + 16 + col * 84, modal.y + 170 + row * 42, 76, 40);
        render_option_row(
            b,
            rect,
            label,
            ui.midi_channels_popup.out_channel == *val,
            None,
        );
    }
}

fn render_adsr_setting_popup(b: &mut PlanBuilder, ui: &UiState) {
    clear_modal_surfaces(b);
    let modal = RectI16::new(180, 100, 440, 280);
    render_modal_chrome(
        b,
        modal,
        "ADSR SETTING",
        "Attack / release curves · retrigger · BACK closes",
    );

    b.styled_text(
        RectI16::new(modal.x + 16, modal.y + 52, 140, 16),
        "ATTACK CURVE",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_MUTED,
    );
    let attack_labels: [(u8, &str); 3] = [(0, "LIN"), (1, "LOG"), (2, "EXP")];
    for (i, (val, label)) in attack_labels.iter().enumerate() {
        let rect = RectI16::new(modal.x + 16 + (i as i16) * 104, modal.y + 70, 96, 40);
        render_option_row(
            b,
            rect,
            label,
            ui.adsr_setting_popup.attack_curve == *val,
            Some(UiMsg::AdjustTrackAdsr {
                field: 6,
                delta: f32::from(*val),
            }),
        );
    }

    b.styled_text(
        RectI16::new(modal.x + 16, modal.y + 124, 140, 16),
        "RELEASE CURVE",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_MUTED,
    );
    let release_labels: [(u8, &str); 3] = [(0, "LIN"), (1, "LOG"), (2, "EXP")];
    for (i, (val, label)) in release_labels.iter().enumerate() {
        let rect = RectI16::new(modal.x + 16 + (i as i16) * 104, modal.y + 142, 96, 40);
        render_option_row(
            b,
            rect,
            label,
            ui.adsr_setting_popup.release_curve == *val,
            Some(UiMsg::AdjustTrackAdsr {
                field: 7,
                delta: f32::from(*val),
            }),
        );
    }

    b.styled_text(
        RectI16::new(modal.x + 16, modal.y + 196, 140, 16),
        "RETRIGGER",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_MUTED,
    );
    let retrigger_labels: [(bool, &str); 2] = [(true, "ON"), (false, "OFF")];
    for (i, (val, label)) in retrigger_labels.iter().enumerate() {
        let rect = RectI16::new(modal.x + 16 + (i as i16) * 104, modal.y + 214, 96, 40);
        render_option_row(
            b,
            rect,
            label,
            ui.adsr_setting_popup.retrigger == *val,
            Some(UiMsg::AdjustTrackAdsr {
                field: 8,
                delta: if *val { 1.0 } else { 0.0 },
            }),
        );
    }
}

fn render_lfo_setting_popup(b: &mut PlanBuilder, ui: &UiState) {
    clear_modal_surfaces(b);
    let modal = RectI16::new(180, 100, 440, 300);
    render_modal_chrome(
        b,
        modal,
        "LFO SETTING",
        "Trigger mode · trigger on · random start · BACK closes",
    );

    b.styled_text(
        RectI16::new(modal.x + 16, modal.y + 52, 140, 16),
        "TRIGGER MODE",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_MUTED,
    );
    let mode_labels: [(u8, &str); 3] = [(0, "FREE"), (1, "SYNC"), (2, "1-SHOT")];
    for (i, (val, label)) in mode_labels.iter().enumerate() {
        let rect = RectI16::new(modal.x + 16 + (i as i16) * 104, modal.y + 70, 96, 40);
        render_option_row(
            b,
            rect,
            label,
            ui.lfo_setting_popup.trigger_mode == *val,
            Some(UiMsg::AdjustLfoRate(f32::from(*val))),
        );
    }

    b.styled_text(
        RectI16::new(modal.x + 16, modal.y + 124, 140, 16),
        "TRIGGER ON",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_MUTED,
    );
    let on_labels: [(bool, &str); 2] = [(true, "ON"), (false, "OFF")];
    for (i, (val, label)) in on_labels.iter().enumerate() {
        let rect = RectI16::new(modal.x + 16 + (i as i16) * 104, modal.y + 142, 96, 40);
        render_option_row(
            b,
            rect,
            label,
            ui.lfo_setting_popup.trigger_on == *val,
            Some(UiMsg::AdjustLfoDepth(if *val { 1.0 } else { 0.0 })),
        );
    }

    b.styled_text(
        RectI16::new(modal.x + 16, modal.y + 196, 140, 16),
        "RANDOM START",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_MUTED,
    );
    let rs_labels: [(bool, &str); 2] = [(true, "ON"), (false, "OFF")];
    for (i, (val, label)) in rs_labels.iter().enumerate() {
        let rect = RectI16::new(modal.x + 16 + (i as i16) * 104, modal.y + 214, 96, 40);
        render_option_row(
            b,
            rect,
            label,
            ui.lfo_setting_popup.random_start == *val,
            Some(UiMsg::AdjustLfoDepth(if *val { 3.0 } else { 2.0 })),
        );
    }
}

fn render_lfo_shape_popup(b: &mut PlanBuilder, ui: &UiState) {
    clear_modal_surfaces(b);
    let modal = RectI16::new(160, 90, 480, 300);
    render_modal_chrome(
        b,
        modal,
        "LFO SHAPE",
        "Select one of 8 LFO shapes · BACK closes",
    );

    let shapes: [(u8, &str); 8] = [
        (0, "SINE"),
        (1, "TRI"),
        (2, "SAW UP"),
        (3, "SAW DN"),
        (4, "SQUARE"),
        (5, "S&H"),
        (6, "EXP"),
        (7, "STEP"),
    ];
    for (i, (val, label)) in shapes.iter().enumerate() {
        let col = (i % 4) as i16;
        let row = (i / 4) as i16;
        let rect = RectI16::new(modal.x + 16 + col * 112, modal.y + 60 + row * 60, 100, 48);
        render_option_row(
            b,
            rect,
            label,
            ui.lfo_shape_popup.selected_shape == *val,
            Some(UiMsg::AdjustLfoRate(f32::from(*val))),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::PlanBuilder;
    use crate::{DrawCmd, UiState};

    fn bounds_ok(b: &PlanBuilder) {
        for t in &b.touch_targets {
            assert!(t.x >= 0);
            assert!(t.y >= 0);
            assert!(t.x + t.w as i16 <= SCREEN_W as i16);
            assert!(t.y + t.h as i16 <= (BODY_Y + BODY_H as i16));
            assert!(t.w >= 44);
            assert!(t.h >= 40);
        }
        assert!(!b.commands.is_empty());
    }

    #[test]
    fn c36_extra_popup_close_x_dispatches_close_extra_popups() {
        let openers: [fn(&mut UiState); 6] = [
            UiState::open_pitch_range_popup,
            UiState::open_input_sources_popup,
            UiState::open_midi_channels_popup,
            UiState::open_adsr_setting_popup,
            UiState::open_lfo_setting_popup,
            UiState::open_lfo_shape_popup,
        ];
        for opener in openers {
            let mut ui = UiState::new();
            opener(&mut ui);
            let mut b = PlanBuilder::new();
            render_extra_popups(&mut b, &ui);
            assert!(b
                .hit_targets
                .iter()
                .any(|t| t.action == crate::UiMsg::CloseExtraPopups));
            assert!(!b
                .hit_targets
                .iter()
                .any(|t| t.action == crate::UiMsg::DismissToast));
        }
    }

    #[test]
    fn pitch_range_popup_renders_cleanly() {
        let mut ui = UiState::new();
        ui.open_pitch_range_popup();
        let mut b = PlanBuilder::new();
        render_extra_popups(&mut b, &ui);
        assert!(!b.commands.is_empty());
        assert!(!b.touch_targets.is_empty());
        bounds_ok(&b);
        ui.close_pitch_range_popup();
        let mut b2 = PlanBuilder::new();
        render_extra_popups(&mut b2, &ui);
        assert!(b2.touch_targets.is_empty());
    }

    #[test]
    fn input_sources_popup_renders_cleanly() {
        let mut ui = UiState::new();
        ui.open_input_sources_popup();
        ui.select_input_source(1);
        ui.open_input_sources_popup();
        let mut b = PlanBuilder::new();
        render_extra_popups(&mut b, &ui);
        assert!(!b.commands.is_empty());
        assert!(!b.touch_targets.is_empty());
        bounds_ok(&b);
        ui.close_input_sources_popup();
        let mut b2 = PlanBuilder::new();
        render_extra_popups(&mut b2, &ui);
        assert!(b2.touch_targets.is_empty());
    }

    #[test]
    fn midi_channels_popup_renders_cleanly() {
        let mut ui = UiState::new();
        ui.open_midi_channels_popup();
        ui.set_midi_in_channel(0);
        ui.set_midi_out_channel(16);
        let mut b = PlanBuilder::new();
        render_extra_popups(&mut b, &ui);
        assert!(!b.commands.is_empty());
        assert!(!b.touch_targets.is_empty());
        bounds_ok(&b);
        ui.close_midi_channels_popup();
        let mut b2 = PlanBuilder::new();
        render_extra_popups(&mut b2, &ui);
        assert!(b2.touch_targets.is_empty());
    }

    #[test]
    fn c37_midi_channels_popup_has_no_vertical_overlap() {
        let mut ui = UiState::new();
        ui.open_midi_channels_popup();
        let mut b = PlanBuilder::new();
        render_extra_popups(&mut b, &ui);

        let mut in_header = None;
        let mut out_header = None;
        let mut subtitle = None;
        let mut row_rects = Vec::new();
        for cmd in &b.commands {
            if let DrawCmd::StyledText { rect, text, .. } = cmd {
                if text == "MIDI IN" {
                    in_header = Some(*rect);
                } else if text == "MIDI OUT" {
                    out_header = Some(*rect);
                } else if text.contains("IN / OUT channel mapping") {
                    subtitle = Some(*rect);
                }
            } else if let DrawCmd::FillRoundedRect { rect, .. } = cmd {
                if rect.h == 40 {
                    row_rects.push(*rect);
                }
            }
        }

        assert!(in_header.is_some());
        assert!(out_header.is_some());
        assert!(subtitle.is_some());
        let Some(in_header) = in_header else {
            return;
        };
        let Some(out_header) = out_header else {
            return;
        };
        let Some(subtitle) = subtitle else {
            return;
        };

        let in_rows: Vec<RectI16> = row_rects
            .iter()
            .copied()
            .filter(|r| r.bottom() <= out_header.y as i32)
            .collect();
        let out_rows: Vec<RectI16> = row_rects
            .iter()
            .copied()
            .filter(|r| r.y >= out_header.y)
            .collect();
        assert_eq!(in_rows.len(), 9);
        assert_eq!(out_rows.len(), 8);

        let mut bands: Vec<(i32, i32)> = vec![
            (in_header.y as i32, in_header.bottom()),
            (out_header.y as i32, out_header.bottom()),
            (subtitle.y as i32, subtitle.bottom()),
        ];
        for r in in_rows.iter().chain(out_rows.iter()) {
            bands.push((r.y as i32, r.bottom()));
        }
        bands.sort();
        bands.dedup();
        let modal_top = 108;
        let modal_bottom = modal_top + 280;
        for (top, bottom) in &bands {
            assert!(*top >= modal_top);
            assert!(*bottom <= modal_bottom);
        }
        for pair in bands.windows(2) {
            assert!(pair[0].1 <= pair[1].0);
        }
    }

    #[test]
    fn adsr_setting_popup_renders_cleanly() {
        let mut ui = UiState::new();
        ui.open_adsr_setting_popup();
        ui.adsr_setting_popup.attack_curve = 1;
        ui.adsr_setting_popup.release_curve = 2;
        ui.adsr_setting_popup.retrigger = true;
        let mut b = PlanBuilder::new();
        render_extra_popups(&mut b, &ui);
        assert!(!b.commands.is_empty());
        assert!(!b.touch_targets.is_empty());
        bounds_ok(&b);
        ui.close_adsr_setting_popup();
        let mut b2 = PlanBuilder::new();
        render_extra_popups(&mut b2, &ui);
        assert!(b2.touch_targets.is_empty());
    }

    #[test]
    fn lfo_setting_popup_renders_cleanly() {
        let mut ui = UiState::new();
        ui.open_lfo_setting_popup();
        ui.lfo_setting_popup.trigger_mode = 2;
        ui.lfo_setting_popup.trigger_on = true;
        ui.lfo_setting_popup.random_start = true;
        let mut b = PlanBuilder::new();
        render_extra_popups(&mut b, &ui);
        assert!(!b.commands.is_empty());
        assert!(!b.touch_targets.is_empty());
        bounds_ok(&b);
        ui.close_lfo_setting_popup();
        let mut b2 = PlanBuilder::new();
        render_extra_popups(&mut b2, &ui);
        assert!(b2.touch_targets.is_empty());
    }

    #[test]
    fn lfo_shape_popup_renders_cleanly() {
        let mut ui = UiState::new();
        ui.open_lfo_shape_popup();
        ui.lfo_shape_popup.selected_shape = 5;
        let mut b = PlanBuilder::new();
        render_extra_popups(&mut b, &ui);
        assert!(!b.commands.is_empty());
        assert!(!b.touch_targets.is_empty());
        bounds_ok(&b);
        ui.close_lfo_shape_popup();
        let mut b2 = PlanBuilder::new();
        render_extra_popups(&mut b2, &ui);
        assert!(b2.touch_targets.is_empty());
    }

    #[test]
    fn adsr_and_lfo_popup_option_rows_apply_selection_and_stay_open() {
        let mut model = sp16_model::AppModel::new();
        let mut ui = UiState::new();

        ui.open_adsr_setting_popup();
        let mut adsr_b = PlanBuilder::new();
        render_extra_popups(&mut adsr_b, &ui);
        assert!(adsr_b
            .hit_targets
            .iter()
            .any(|t| matches!(t.action, UiMsg::AdjustTrackAdsr { field: 6, .. })));
        assert!(adsr_b
            .hit_targets
            .iter()
            .any(|t| matches!(t.action, UiMsg::AdjustTrackAdsr { field: 7, .. })));
        assert!(adsr_b
            .hit_targets
            .iter()
            .any(|t| matches!(t.action, UiMsg::AdjustTrackAdsr { field: 8, .. })));
        let _ = crate::msg::update_ui(
            &mut model,
            &mut ui,
            UiMsg::AdjustTrackAdsr {
                field: 7,
                delta: 2.0,
            },
        );
        let _ = crate::msg::update_ui(
            &mut model,
            &mut ui,
            UiMsg::AdjustTrackAdsr {
                field: 8,
                delta: 1.0,
            },
        );
        assert_eq!(ui.adsr_setting_popup.release_curve, 2);
        assert!(ui.adsr_setting_popup.retrigger);
        assert!(ui.adsr_setting_popup.open);

        ui.close_adsr_setting_popup();
        ui.open_lfo_setting_popup();
        let mut lfo_b = PlanBuilder::new();
        render_extra_popups(&mut lfo_b, &ui);
        assert!(lfo_b
            .hit_targets
            .iter()
            .any(|t| matches!(t.action, UiMsg::AdjustLfoRate(_))));
        assert!(lfo_b
            .hit_targets
            .iter()
            .any(|t| matches!(t.action, UiMsg::AdjustLfoDepth(_))));
        let _ = crate::msg::update_ui(&mut model, &mut ui, UiMsg::AdjustLfoRate(1.0));
        let _ = crate::msg::update_ui(&mut model, &mut ui, UiMsg::AdjustLfoDepth(3.0));
        let _ = crate::msg::update_ui(&mut model, &mut ui, UiMsg::AdjustLfoDepth(0.0));
        assert_eq!(ui.lfo_setting_popup.trigger_mode, 1);
        assert!(ui.lfo_setting_popup.random_start);
        assert!(!ui.lfo_setting_popup.trigger_on);
        assert!(ui.lfo_setting_popup.open);

        ui.close_lfo_setting_popup();
        ui.open_lfo_shape_popup();
        let mut shape_b = PlanBuilder::new();
        render_extra_popups(&mut shape_b, &ui);
        assert!(shape_b
            .hit_targets
            .iter()
            .any(|t| matches!(t.action, UiMsg::AdjustLfoRate(_))));
        let _ = crate::msg::update_ui(&mut model, &mut ui, UiMsg::AdjustLfoRate(5.0));
        assert_eq!(ui.lfo_shape_popup.selected_shape, 5);
        assert!(ui.lfo_shape_popup.open);
    }
}
