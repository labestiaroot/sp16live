//! INV-23 integration coverage for extra popups and BUSES TRACKS/RACKS rendering.
//!
//! Uses only the public `sp16_ui` API:
//! - `AdsrSettingPopup` render + `UiMsg::AdjustTrackAdsr` fields 6, 7, 8.
//! - `LfoShapePopup` render + `UiMsg::AdjustLfoRate` values `0.0..=7.0` while open.
//! - `LfoSettingPopup` render + `UiMsg::AdjustLfoRate` `0.0..=2.0` and
//!   `UiMsg::AdjustLfoDepth` `0.0..=3.0` while open.
//! - BUSES screen `TRACKS` and `RACKS` tabs render all body `DrawCmd` rects above
//!   `FOOTER_Y` (`HEADER_H + BODY_H == 420`, `y + h <= 420`).

use sp16_core::{RackId, ScreenId, TouchPoint, TrackId};
use sp16_model::{AppModel, LfoMode, LfoShape};
use sp16_ui::{
    update_ui, view_ui, BusesTab, DrawCmd, RectI16, RenderPlan, TelemetrySnapshot, UiMsg, UiState,
    BODY_H, FOOTER_H, HEADER_H, SCREEN_H, SCREEN_W,
};

const FOOTER_Y: i16 = (HEADER_H + BODY_H) as i16;

fn render_plan(model: &AppModel, ui: &UiState) -> RenderPlan {
    let snap = model.snapshot();
    let tel = TelemetrySnapshot::from_snapshot(&snap);
    view_ui(&snap, &tel, ui)
}

fn plan_has_exact_text(plan: &RenderPlan, needle: &str) -> bool {
    plan.commands.iter().any(|cmd| match cmd {
        DrawCmd::TextLabel { text, .. } | DrawCmd::StyledText { text, .. } => text == needle,
        _ => false,
    })
}

fn draw_cmd_rect(cmd: &DrawCmd) -> Option<RectI16> {
    match cmd {
        DrawCmd::Clear { .. }
        | DrawCmd::Crosshair { .. }
        | DrawCmd::KnobArc { .. }
        | DrawCmd::MiniRingKnob { .. } => None,
        DrawCmd::FillRect { rect, .. }
        | DrawCmd::StrokeRect { rect, .. }
        | DrawCmd::TextLabel { rect, .. }
        | DrawCmd::FillRoundedRect { rect, .. }
        | DrawCmd::StrokeRoundedRect { rect, .. }
        | DrawCmd::FillGradientRect { rect, .. }
        | DrawCmd::DropShadow { rect, .. }
        | DrawCmd::Waveform { rect, .. }
        | DrawCmd::Icon { rect, .. }
        | DrawCmd::StyledText { rect, .. }
        | DrawCmd::BlitRgba { rect, .. }
        | DrawCmd::ConsoleFader { rect, .. }
        | DrawCmd::LedMeter { rect, .. }
        | DrawCmd::FooterSlider { rect, .. } => Some(*rect),
        DrawCmd::Polyline { bounds, .. } => Some(*bounds),
    }
}

fn find_target_rect(plan: &RenderPlan, expected: &UiMsg) -> Option<RectI16> {
    plan.hit_targets
        .iter()
        .rev()
        .find(|target| &target.action == expected && target.rect != RectI16::FULL_SCREEN)
        .map(|target| target.rect)
}

fn touch_center(rect: RectI16) -> TouchPoint {
    let cx = (rect.x + (rect.w as i16) / 2) as u16;
    let cy = (rect.y + (rect.h as i16) / 2) as u16;
    TouchPoint::new_clamped(cx, cy)
}

fn assert_target_hittable(plan: &RenderPlan, expected: &UiMsg, label: &str) {
    let found = find_target_rect(plan, expected);
    assert!(
        found.is_some(),
        "missing rendered hit target for {label}: {expected:?}"
    );
    if let Some(rect) = found {
        assert_eq!(
            plan.hit_test(touch_center(rect)),
            Some(expected.clone()),
            "hit_test mismatch for {label} at {rect:?}"
        );
    }
}

#[test]
fn adsr_setting_popup_renders_and_dispatches_params_6_7_8() {
    let r0 = RackId::from_const(0);
    let t0 = TrackId::from_const(0);
    let mut model = AppModel::new();
    let mut ui = UiState::new();

    ui.open_adsr_setting_popup();
    assert!(ui.adsr_setting_popup.open);

    let plan = render_plan(&model, &ui);
    for label in [
        "ADSR SETTING",
        "ATTACK CURVE",
        "RELEASE CURVE",
        "RETRIGGER",
        "LIN",
        "LOG",
        "EXP",
        "ON",
        "OFF",
    ] {
        assert!(
            plan_has_exact_text(&plan, label),
            "ADSR popup missing rendered label {label:?}"
        );
    }

    for field in [6u8, 7u8, 8u8] {
        let any_field = plan.hit_targets.iter().any(
            |target| matches!(target.action, UiMsg::AdjustTrackAdsr { field: f, .. } if f == field),
        );
        assert!(
            any_field,
            "ADSR popup missing AdjustTrackAdsr target for field {field}"
        );
    }
    for val in [0u8, 1, 2] {
        let delta = f32::from(val);
        assert_target_hittable(
            &plan,
            &UiMsg::AdjustTrackAdsr { field: 6, delta },
            "ADSR attack curve option",
        );
        assert_target_hittable(
            &plan,
            &UiMsg::AdjustTrackAdsr { field: 7, delta },
            "ADSR release curve option",
        );
    }
    assert_target_hittable(
        &plan,
        &UiMsg::AdjustTrackAdsr {
            field: 8,
            delta: 1.0,
        },
        "ADSR retrigger ON option",
    );
    assert_target_hittable(
        &plan,
        &UiMsg::AdjustTrackAdsr {
            field: 8,
            delta: 0.0,
        },
        "ADSR retrigger OFF option",
    );

    for (delta, expected_curve) in [(0.0f32, 0u8), (1.0, 1), (2.0, 2), (-5.0, 0), (9.0, 2)] {
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::AdjustTrackAdsr { field: 6, delta },
        );
        assert_eq!(ui.adsr_setting_popup.attack_curve, expected_curve);
        assert!(ui.adsr_setting_popup.open);
        let adsr = model.track(r0, t0).adsr;
        assert!(
            (adsr.attack_curve - f32::from(expected_curve) * 0.5).abs() < 1e-6,
            "attack_curve mismatch for delta {delta}"
        );
    }

    for (delta, expected_curve) in [(0.0f32, 0u8), (2.0, 2), (1.0, 1), (-3.0, 0), (8.0, 2)] {
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::AdjustTrackAdsr { field: 7, delta },
        );
        assert_eq!(ui.adsr_setting_popup.release_curve, expected_curve);
        assert!(ui.adsr_setting_popup.open);
        let adsr = model.track(r0, t0).adsr;
        assert!(
            (adsr.release_curve - f32::from(expected_curve) * 0.5).abs() < 1e-6,
            "release_curve mismatch for delta {delta}"
        );
    }

    for (delta, expected_retrigger) in [
        (1.0f32, true),
        (0.0, false),
        (0.49, false),
        (0.5, true),
        (2.0, true),
        (-1.0, false),
    ] {
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::AdjustTrackAdsr { field: 8, delta },
        );
        assert_eq!(ui.adsr_setting_popup.retrigger, expected_retrigger);
        assert!(ui.adsr_setting_popup.open);
        assert_eq!(
            model.track(r0, t0).adsr.retrigger,
            expected_retrigger,
            "retrigger mismatch for delta {delta}"
        );
    }
}

#[test]
fn lfo_shape_popup_renders_and_dispatches_rate_0_to_7_while_open() {
    let r0 = RackId::from_const(0);
    let t0 = TrackId::from_const(0);
    let mut model = AppModel::new();
    let mut ui = UiState::new();

    ui.open_lfo_shape_popup();
    assert!(ui.lfo_shape_popup.open);
    let rate_before = model.track(r0, t0).lfo.rate_hz;

    let plan = render_plan(&model, &ui);
    for label in [
        "LFO SHAPE",
        "SINE",
        "TRI",
        "SAW UP",
        "SAW DN",
        "SQUARE",
        "S&H",
        "EXP",
        "STEP",
    ] {
        assert!(
            plan_has_exact_text(&plan, label),
            "LFO shape popup missing rendered label {label:?}"
        );
    }

    for shape in 0u8..=7 {
        assert_target_hittable(
            &plan,
            &UiMsg::AdjustLfoRate(f32::from(shape)),
            "LFO shape option",
        );
    }

    for shape in 0u8..=7 {
        let _ = update_ui(&mut model, &mut ui, UiMsg::AdjustLfoRate(f32::from(shape)));
        assert_eq!(ui.lfo_shape_popup.selected_shape, shape);
        assert!(ui.lfo_shape_popup.open);
        assert_eq!(
            model.track(r0, t0).lfo.shape,
            LfoShape::from_u8(shape),
            "LFO shape model mismatch for shape {shape}"
        );
        assert!(
            (model.track(r0, t0).lfo.rate_hz - rate_before).abs() < 1e-6,
            "LFO shape popup must not modify rate_hz while open"
        );
    }

    for (delta, expected_shape) in [(-1.0f32, 0u8), (8.0, 7), (100.0, 7), (6.6, 7)] {
        let _ = update_ui(&mut model, &mut ui, UiMsg::AdjustLfoRate(delta));
        assert_eq!(ui.lfo_shape_popup.selected_shape, expected_shape);
        assert_eq!(
            model.track(r0, t0).lfo.shape,
            LfoShape::from_u8(expected_shape)
        );
        assert!(ui.lfo_shape_popup.open);
        assert!((model.track(r0, t0).lfo.rate_hz - rate_before).abs() < 1e-6);
    }
}

#[test]
fn lfo_setting_popup_renders_and_dispatches_rate_and_depth_while_open() {
    let r0 = RackId::from_const(0);
    let t0 = TrackId::from_const(0);
    let mut model = AppModel::new();
    let mut ui = UiState::new();

    ui.open_lfo_setting_popup();
    assert!(ui.lfo_setting_popup.open);
    let rate_before = model.track(r0, t0).lfo.rate_hz;

    let plan = render_plan(&model, &ui);
    for label in [
        "LFO SETTING",
        "TRIGGER MODE",
        "TRIGGER ON",
        "RANDOM START",
        "FREE",
        "SYNC",
        "1-SHOT",
        "ON",
        "OFF",
    ] {
        assert!(
            plan_has_exact_text(&plan, label),
            "LFO setting popup missing rendered label {label:?}"
        );
    }

    for mode in 0u8..=2 {
        assert_target_hittable(
            &plan,
            &UiMsg::AdjustLfoRate(f32::from(mode)),
            "LFO trigger mode option",
        );
    }
    for depth in [0.0f32, 1.0, 2.0, 3.0] {
        assert_target_hittable(
            &plan,
            &UiMsg::AdjustLfoDepth(depth),
            "LFO setting depth option",
        );
    }

    for (delta, mode, expected_model_mode) in [
        (0.0f32, 0u8, LfoMode::Free),
        (1.0, 1, LfoMode::Sync),
        (2.0, 2, LfoMode::OneShot),
        (-1.0, 0, LfoMode::Free),
        (5.0, 2, LfoMode::OneShot),
    ] {
        let _ = update_ui(&mut model, &mut ui, UiMsg::AdjustLfoRate(delta));
        assert_eq!(ui.lfo_setting_popup.trigger_mode, mode);
        assert!(ui.lfo_setting_popup.open);
        assert_eq!(model.track(r0, t0).lfo.mode, expected_model_mode);
        assert!(
            (model.track(r0, t0).lfo.rate_hz - rate_before).abs() < 1e-6,
            "LFO setting popup must not modify rate_hz while open"
        );
    }

    let _ = update_ui(&mut model, &mut ui, UiMsg::AdjustLfoDepth(0.0));
    assert!(!ui.lfo_setting_popup.trigger_on);
    assert!(!model.track(r0, t0).lfo.trigger_on);
    assert!(ui.lfo_setting_popup.open);

    let _ = update_ui(&mut model, &mut ui, UiMsg::AdjustLfoDepth(1.0));
    assert!(ui.lfo_setting_popup.trigger_on);
    assert!(model.track(r0, t0).lfo.trigger_on);
    assert!(ui.lfo_setting_popup.open);

    let _ = update_ui(&mut model, &mut ui, UiMsg::AdjustLfoDepth(2.0));
    assert!(!ui.lfo_setting_popup.random_start);
    assert!(ui.lfo_setting_popup.trigger_on);
    assert!(ui.lfo_setting_popup.open);

    let _ = update_ui(&mut model, &mut ui, UiMsg::AdjustLfoDepth(3.0));
    assert!(ui.lfo_setting_popup.random_start);
    assert!(ui.lfo_setting_popup.trigger_on);
    assert!(ui.lfo_setting_popup.open);

    let _ = update_ui(&mut model, &mut ui, UiMsg::AdjustLfoDepth(2.0));
    assert!(!ui.lfo_setting_popup.random_start);
    assert!(ui.lfo_setting_popup.trigger_on);

    let _ = update_ui(&mut model, &mut ui, UiMsg::AdjustLfoDepth(0.0));
    assert!(!ui.lfo_setting_popup.trigger_on);
    assert!(!model.track(r0, t0).lfo.trigger_on);
    assert!(ui.lfo_setting_popup.open);
}

#[test]
fn buses_tracks_and_racks_tabs_render_all_body_draw_rects_above_footer_y() {
    assert_eq!(FOOTER_Y, 420);
    assert_eq!(HEADER_H + BODY_H + FOOTER_H, SCREEN_H);
    assert_eq!(SCREEN_W, 800);

    let mut model = AppModel::new();
    let mut ui = UiState::new();
    let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::FxBuses));
    assert_eq!(model.active_screen(), ScreenId::FxBuses);

    for (tab, active_label, row_prefix) in [
        (BusesTab::Tracks, "TRACKS", "T01"),
        (BusesTab::Racks, "RACKS 1-16", "R01"),
    ] {
        let _ = update_ui(&mut model, &mut ui, UiMsg::SetBusesTab(tab));
        assert_eq!(ui.buses_tab, tab);

        let plan = render_plan(&model, &ui);
        assert_eq!(plan.active_screen, ScreenId::FxBuses);
        assert!(
            plan_has_exact_text(&plan, active_label),
            "BUSES {tab:?} tab missing rendered label {active_label:?}"
        );
        assert!(
            plan_has_exact_text(&plan, row_prefix),
            "BUSES {tab:?} tab missing matrix row {row_prefix:?}"
        );
        assert_target_hittable(
            &plan,
            &UiMsg::SetBusesTab(BusesTab::Tracks),
            "BUSES TRACKS tab",
        );
        assert_target_hittable(
            &plan,
            &UiMsg::SetBusesTab(BusesTab::Racks),
            "BUSES RACKS tab",
        );

        let footer_signature = RectI16::new(0, FOOTER_Y, SCREEN_W, 12);
        let footer_start = plan.commands.iter().position(|cmd| {
            matches!(
                cmd,
                DrawCmd::FillRect { rect, .. } if *rect == footer_signature
            )
        });
        assert!(
            footer_start.is_some(),
            "BUSES {tab:?} render missing footer band start at y={FOOTER_Y}"
        );
        if let Some(footer_start) = footer_start {
            let mut checked = 0usize;
            for (idx, cmd) in plan.commands[..footer_start].iter().enumerate() {
                if let Some(rect) = draw_cmd_rect(cmd) {
                    assert!(
                        rect.bottom() <= FOOTER_Y as i32,
                        "BUSES {tab:?} command #{idx} rect {rect:?} has bottom {} > FOOTER_Y {FOOTER_Y}",
                        rect.bottom()
                    );
                    checked += 1;
                }
            }
            assert!(
                checked > 0,
                "BUSES {tab:?} render emitted no measurable DrawCmd rects before footer"
            );
        }
    }
}
