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
    // Close is handled by the modal dismiss wiring in view/mod (NoOp keeps modal active only when needed).
    // We still expose a visible close affordance; dismiss path is wired in view/mod.
    b.add_target(close_rect, UiMsg::DismissToast);
}

fn render_option_row(b: &mut PlanBuilder, rect: RectI16, label: &str, selected: bool) {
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
}

pub(crate) fn render_extra_popups(b: &mut PlanBuilder, ui: &UiState) {
    if ui.pitch_range_popup.open {
        render_pitch_range_popup(b, ui);
    } else if ui.input_sources_popup.open {
        render_input_sources_popup(b, ui);
    } else if ui.midi_channels_popup.open {
        render_midi_channels_popup(b, ui);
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
        render_option_row(b, rect, label, ui.pitch_range_popup.semitones == *val);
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
        render_option_row(b, rect, label, ui.input_sources_popup.selected == *val);
    }
}

fn render_midi_channels_popup(b: &mut PlanBuilder, ui: &UiState) {
    clear_modal_surfaces(b);
    let modal = RectI16::new(170, 108, 460, 264);
    render_modal_chrome(
        b,
        modal,
        "MIDI CHANNELS",
        "IN / OUT channel mapping · BACK closes",
    );

    b.styled_text(
        RectI16::new(modal.x + 16, modal.y + 52, 100, 16),
        "MIDI IN",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_MUTED,
    );
    b.styled_text(
        RectI16::new(modal.x + 16, modal.y + 140, 100, 16),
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
        let rect = RectI16::new(modal.x + 16 + col * 84, modal.y + 70 + row * 46, 76, 40);
        render_option_row(b, rect, label, ui.midi_channels_popup.in_channel == *val);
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
        let rect = RectI16::new(modal.x + 16 + col * 84, modal.y + 158 + row * 46, 76, 40);
        render_option_row(b, rect, label, ui.midi_channels_popup.out_channel == *val);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::PlanBuilder;
    use crate::UiState;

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
}
