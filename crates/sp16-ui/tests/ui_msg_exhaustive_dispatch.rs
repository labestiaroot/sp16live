//! PR #13 Coverage Surge Wave 2 — Exhaustive behavioral dispatch suite for
//! `sp16-ui::msg` (`K1..K6` knob bindings, floating popup lifecycles, touch drags)
//! and `view/sampling.rs` (Live Sampling / Wave Edit / Render Plan geometry).

use sp16_core::{
    RackId, RackLayer, ScreenId, SurfaceAction, TouchPoint, TrackId, XyFxMode, XyFxTarget,
};
use sp16_model::{
    AdsrConfig, AppModel, BrowserEntry, BrowserSortOrder, BrowserStorageRoot, ChordMode, Command,
    ContextAction, FxCategoryChip, FxDescriptorId, FxPickerTab, FxPreset, FxSlotTarget, LfoConfig,
    MixerLevel, OutputRoute, PresetEntry, ProjectBrowserAction, ProjectBrowserEntry, ProjectFormat,
    Prophet6Owner, Prophet6State, RenderBitDepth, RenderMode, RenderTailMode, ScaleType,
    StretchMode, TouchStripMode, UtilityTab, WaveEditState, DEFAULT_BUS_VOL,
    DEFAULT_PATTERN_LENGTH, DEFAULT_SWING_PCT, MAX_VOLUME, MIN_VOLUME, PROPHET6_PARAM_COUNT,
};
use sp16_ui::msg::{ModSubTab, WaveSliceMode};
use sp16_ui::{
    update_ui, view_ui, ConfirmDialogKind, CopyTargetKind, DragKind, DrawCmd, GlobalBusId,
    HomeViewMode, KeyboardTarget, MixerViewMode, RectI16, RenderPlan, SeqSubmode,
    TelemetrySnapshot, TrackChainNode, UiEffects, UiMsg, UiState, UtilityPage,
    UtilityStorageSubView, BODY_H, FOOTER_H, HEADER_H, MIN_FONT_PX, MIN_TOUCH_H, MIN_TOUCH_W,
    SCREEN_H, SCREEN_W,
};

const R0: RackId = RackId::from_const(0);
const T0: TrackId = TrackId::from_const(0);

fn render_plan(model: &AppModel, ui: &UiState) -> RenderPlan {
    let snap = model.snapshot();
    let tel = TelemetrySnapshot::from_snapshot(&snap);
    view_ui(&snap, &tel, ui)
}

fn send(model: &mut AppModel, ui: &mut UiState, msg: UiMsg) -> UiEffects {
    update_ui(model, ui, msg)
}

fn plan_has_text(plan: &RenderPlan, needle: &str) -> bool {
    plan.commands.iter().any(|cmd| match cmd {
        DrawCmd::TextLabel { text, .. } | DrawCmd::StyledText { text, .. } => text.contains(needle),
        _ => false,
    })
}

fn assert_rect_inside(rect: RectI16, label: &str) {
    assert!(
        !rect.is_empty(),
        "{label}: empty rect {rect:?} escaped geometry"
    );
    assert_eq!(
        rect.clamp_to_screen(),
        rect,
        "{label}: rect {rect:?} escaped 800x480"
    );
}

fn assert_plan_geometry(plan: &RenderPlan, label: &str) {
    assert_eq!(HEADER_H + BODY_H + FOOTER_H, SCREEN_H);
    assert!(!plan.commands.is_empty(), "{label}: zero draw commands");
    assert!(!plan.dirty_rects.is_empty(), "{label}: zero dirty rects");
    for dirty in &plan.dirty_rects {
        assert_rect_inside(*dirty, &format!("{label} dirty"));
    }
    assert_eq!(
        plan.touch_targets.len(),
        plan.hit_targets.len(),
        "{label}: touch/hit target count mismatch"
    );
    assert!(
        !plan.hit_targets.is_empty() || !plan.compact_hit_targets.is_empty(),
        "{label}: render plan has zero interactive targets"
    );
    for (rect, target) in plan.touch_targets.iter().zip(plan.hit_targets.iter()) {
        assert_eq!(*rect, target.rect, "{label}: touch target mismatch");
        assert_rect_inside(*rect, &format!("{label} target"));
        assert!(
            rect.w >= MIN_TOUCH_W && rect.h >= MIN_TOUCH_H,
            "{label}: primary target {rect:?} below 44x40"
        );
    }
    for target in &plan.compact_hit_targets {
        assert_rect_inside(target.rect, &format!("{label} compact target"));
    }
    for drag in &plan.drag_targets {
        assert_rect_inside(drag.rect, &format!("{label} drag target"));
    }
    for cmd in &plan.commands {
        match cmd {
            DrawCmd::Clear { .. } => {}
            DrawCmd::FillRect { rect, .. }
            | DrawCmd::StrokeRect { rect, .. }
            | DrawCmd::FillRoundedRect { rect, .. }
            | DrawCmd::StrokeRoundedRect { rect, .. }
            | DrawCmd::FillGradientRect { rect, .. }
            | DrawCmd::DropShadow { rect, .. }
            | DrawCmd::Waveform { rect, .. }
            | DrawCmd::Icon { rect, .. }
            | DrawCmd::BlitRgba { rect, .. }
            | DrawCmd::ConsoleFader { rect, .. }
            | DrawCmd::LedMeter { rect, .. }
            | DrawCmd::FooterSlider { rect, .. } => {
                assert_rect_inside(*rect, &format!("{label} primitive"));
            }
            DrawCmd::Polyline { bounds, points, .. } => {
                assert_rect_inside(*bounds, &format!("{label} polyline"));
                assert!(points.len() >= 2, "{label}: polyline needs >=2 points");
            }
            DrawCmd::Crosshair { cx, cy, radius, .. } => {
                assert!(
                    *cx >= 0
                        && i32::from(*cx) + i32::from(*radius) < i32::from(SCREEN_W)
                        && *cy >= 0
                        && i32::from(*cy) + i32::from(*radius) < i32::from(SCREEN_H),
                    "{label}: crosshair escaped screen"
                );
            }
            DrawCmd::KnobArc { cx, cy, .. } | DrawCmd::MiniRingKnob { cx, cy, .. } => {
                assert!(
                    *cx >= 0 && *cx < SCREEN_W as i16 && *cy >= 0 && *cy < SCREEN_H as i16,
                    "{label}: knob center escaped screen"
                );
            }
            DrawCmd::TextLabel {
                rect, text, size, ..
            } => {
                assert_rect_inside(*rect, &format!("{label} TextLabel {text:?}"));
                assert!(
                    size.px() >= MIN_FONT_PX,
                    "{label}: TextLabel size {} below {MIN_FONT_PX}",
                    size.px()
                );
            }
            DrawCmd::StyledText { rect, text, .. } => {
                assert_rect_inside(*rect, &format!("{label} StyledText {text:?}"));
            }
        }
    }
}

fn target_center(rect: RectI16) -> TouchPoint {
    let cx = (rect.x + (rect.w as i16) / 2) as u16;
    let cy = (rect.y + (rect.h as i16) / 2) as u16;
    TouchPoint::new_clamped(cx, cy)
}

fn find_target_rect(plan: &RenderPlan, expected: &UiMsg) -> Option<RectI16> {
    plan.hit_targets
        .iter()
        .rev()
        .find(|t| t.rect != RectI16::FULL_SCREEN && &t.action == expected)
        .map(|t| t.rect)
        .or_else(|| {
            plan.compact_hit_targets
                .iter()
                .rev()
                .find(|t| &t.action == expected)
                .map(|t| t.rect)
        })
}

fn tap_via_plan(
    model: &mut AppModel,
    ui: &mut UiState,
    expected: &UiMsg,
    label: &str,
) -> Result<(), String> {
    let plan = render_plan(model, ui);
    assert_plan_geometry(&plan, label);
    let rect = find_target_rect(&plan, expected)
        .ok_or_else(|| format!("{label}: missing target {expected:?}"))?;
    let pt = target_center(rect);
    assert_eq!(
        plan.hit_test(pt),
        Some(expected.clone()),
        "{label}: hit_test at {pt:?} did not return {expected:?}"
    );
    let _ = send(model, ui, UiMsg::TouchDown(pt));
    Ok(())
}

fn assert_f32_close(actual: f32, expected: f32, label: &str) {
    assert!(
        (actual - expected).abs() < 1e-4,
        "{label}: expected {expected}, got {actual}"
    );
}

fn assert_knobs_in_bounds(model: &AppModel, label: &str) {
    for (idx, knob) in model.knobs().iter().enumerate() {
        assert!(
            knob.value >= knob.min && knob.value <= knob.max,
            "{label}: knob {idx} out of bounds {}..={} -> {}",
            knob.min,
            knob.max,
            knob.value
        );
    }
}

fn reset_knob(model: &mut AppModel, ui: &mut UiState, col: u8) {
    let _ = send(model, ui, UiMsg::SetShift(true));
    let _ = send(model, ui, UiMsg::TapKnobCol(col));
    let _ = send(model, ui, UiMsg::SetShift(false));
}

fn drag_target_plan(
    model: &mut AppModel,
    ui: &mut UiState,
    kind: DragKind,
    down: (f32, f32),
    up: (f32, f32),
    label: &str,
) -> Result<(), String> {
    let plan = render_plan(model, ui);
    assert_plan_geometry(&plan, label);
    let dt = plan
        .drag_targets
        .iter()
        .find(|d| d.kind == kind)
        .copied()
        .ok_or_else(|| format!("{label}: missing drag target {kind:?}"))?;
    let x = dt.rect.x + ((f32::from(dt.rect.w) * down.0).round() as i16);
    let y0 = dt.rect.y + ((f32::from(dt.rect.h) * down.1).round() as i16);
    let y1 = dt.rect.y + ((f32::from(dt.rect.h) * up.1).round() as i16);
    let x1 = dt.rect.x + ((f32::from(dt.rect.w) * up.0).round() as i16);
    let p0 = TouchPoint::new_clamped(x.clamp(0, 799) as u16, y0.clamp(0, 479) as u16);
    let p1 = TouchPoint::new_clamped(x1.clamp(0, 799) as u16, y1.clamp(0, 479) as u16);
    let _ = send(model, ui, UiMsg::TouchDown(p0));
    let _ = send(model, ui, UiMsg::TouchMove(p1));
    let _ = send(model, ui, UiMsg::TouchUp(p1));
    Ok(())
}

// ===========================================================================
// 1. K1..K6 apply_turn_knob (+1/+8/-1/-8 + boundaries) & SHIFT+Tap resets
// ===========================================================================

#[test]
fn knob_home_exhaustive_positive_negative_clamp_and_shift_tap_reset() {
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    let _ = send(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Home));

    for mode in [
        HomeViewMode::DualSplit,
        HomeViewMode::Tracks4x4,
        HomeViewMode::Racks4x4,
        HomeViewMode::PerfStrip,
    ] {
        let _ = send(&mut model, &mut ui, UiMsg::SetHomeViewMode(mode));
        let plan = render_plan(&model, &ui);
        assert_plan_geometry(&plan, &format!("home_knob_{mode:?}"));
    }
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::SetHomeViewMode(HomeViewMode::DualSplit),
    );

    for col in 0..6u8 {
        reset_knob(&mut model, &mut ui, col);
        let knob = model.knobs()[usize::from(col)];
        let def = knob.default_value;
        let min = knob.min;
        let max = knob.max;
        assert_eq!(knob.value, def);
        assert_knobs_in_bounds(&model, "home_reset");

        for delta in [1i16, -1, 8, -8] {
            reset_knob(&mut model, &mut ui, col);
            assert_eq!(model.knobs()[usize::from(col)].value, def);
            let _ = send(&mut model, &mut ui, UiMsg::TurnKnob { col, delta });
            let expected = (def + i32::from(delta)).clamp(min, max);
            assert_eq!(
                model.knobs()[usize::from(col)].value,
                expected,
                "home col {col} delta {delta}"
            );
            assert_knobs_in_bounds(&model, "home_delta");
        }

        let _ = send(&mut model, &mut ui, UiMsg::TurnKnob { col, delta: 10_000 });
        assert_eq!(model.knobs()[usize::from(col)].value, max);
        let _ = send(
            &mut model,
            &mut ui,
            UiMsg::TurnKnob {
                col,
                delta: -10_000,
            },
        );
        assert_eq!(model.knobs()[usize::from(col)].value, min);

        // SHIFT+TAP resets exactly to default.
        reset_knob(&mut model, &mut ui, col);
        assert_eq!(model.knobs()[usize::from(col)].value, def);
    }

    // SHIFT+TAP without SHIFT is a no-op; SHIFT+Turn fine step is 1/10.
    let before = model.knobs()[0].value;
    let _ = send(&mut model, &mut ui, UiMsg::TapKnobCol(0));
    assert_eq!(model.knobs()[0].value, before);
    reset_knob(&mut model, &mut ui, 0);
    let _ = send(&mut model, &mut ui, UiMsg::SetShift(true));
    let _ = send(&mut model, &mut ui, UiMsg::TurnKnob { col: 0, delta: 20 });
    let _ = send(&mut model, &mut ui, UiMsg::SetShift(false));
    assert_eq!(model.knobs()[0].value, model.knobs()[0].default_value + 2);
    reset_knob(&mut model, &mut ui, 0);
}

#[test]
fn knob_mixer_all_modes_and_shift_tap_reset() {
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    let _ = send(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Mixer));

    for mode in [
        MixerViewMode::Tracks,
        MixerViewMode::Racks,
        MixerViewMode::Split,
        MixerViewMode::Afs,
        MixerViewMode::AFS,
    ] {
        let _ = send(&mut model, &mut ui, UiMsg::SetMixerViewMode(mode));
        let plan = render_plan(&model, &ui);
        assert_plan_geometry(&plan, &format!("mixer_knob_{mode:?}"));
        // Every mixer mode routes K1 to the focused track volume.
        reset_knob(&mut model, &mut ui, 0);
        let before = model.track(R0, T0).volume;
        let _ = send(&mut model, &mut ui, UiMsg::TurnKnob { col: 0, delta: 8 });
        assert!(
            model.track(R0, T0).volume > before,
            "mixer {mode:?}: K1 +8 did not raise tracked volume"
        );
        let _ = send(&mut model, &mut ui, UiMsg::TurnKnob { col: 0, delta: -8 });
        assert_f32_close(model.track(R0, T0).volume, before, "mixer K1 -8");
    }

    // K1 TRACK VOLUME
    reset_knob(&mut model, &mut ui, 0);
    for delta in [1i16, 8, -1, -8] {
        let before = model.track(R0, T0).volume;
        let _ = send(&mut model, &mut ui, UiMsg::TurnKnob { col: 0, delta });
        let expected = (before + f32::from(delta) * 0.025).clamp(MIN_VOLUME, MAX_VOLUME);
        assert_f32_close(model.track(R0, T0).volume, expected, "mixer K1");
    }
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::TurnKnob {
            col: 0,
            delta: 10_000,
        },
    );
    assert_f32_close(model.track(R0, T0).volume, MAX_VOLUME, "mixer K1 max");
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::TurnKnob {
            col: 0,
            delta: -10_000,
        },
    );
    assert_f32_close(model.track(R0, T0).volume, MIN_VOLUME, "mixer K1 min");
    reset_knob(&mut model, &mut ui, 0);
    assert_f32_close(model.track(R0, T0).volume, 1.0, "mixer K1 reset");

    // K2 PAN
    reset_knob(&mut model, &mut ui, 1);
    for delta in [1i16, 8, -1, -8] {
        let before = model.track(R0, T0).pan;
        let _ = send(&mut model, &mut ui, UiMsg::TurnKnob { col: 1, delta });
        let expected = (before + f32::from(delta) * 0.025).clamp(-1.0, 1.0);
        assert_f32_close(model.track(R0, T0).pan, expected, "mixer K2");
    }
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::TurnKnob {
            col: 1,
            delta: 10_000,
        },
    );
    assert_f32_close(model.track(R0, T0).pan, 1.0, "mixer K2 max");
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::TurnKnob {
            col: 1,
            delta: -10_000,
        },
    );
    assert_f32_close(model.track(R0, T0).pan, -1.0, "mixer K2 min");
    reset_knob(&mut model, &mut ui, 1);
    assert_f32_close(model.track(R0, T0).pan, 0.0, "mixer K2 reset");

    // K3 SEND A / K4 SEND B
    for (col, label) in [(2u8, "send_a"), (3u8, "send_b")] {
        reset_knob(&mut model, &mut ui, col);
        for delta in [1i16, 8, -1, -8] {
            let before = if col == 2 {
                model.track(R0, T0).send_a
            } else {
                model.track(R0, T0).send_b
            };
            let _ = send(&mut model, &mut ui, UiMsg::TurnKnob { col, delta });
            let after = if col == 2 {
                model.track(R0, T0).send_a
            } else {
                model.track(R0, T0).send_b
            };
            let expected = (before + f32::from(delta) * 0.025).clamp(0.0, 1.0);
            assert_f32_close(after, expected, label);
        }
        let _ = send(&mut model, &mut ui, UiMsg::TurnKnob { col, delta: 10_000 });
        let maxed = if col == 2 {
            model.track(R0, T0).send_a
        } else {
            model.track(R0, T0).send_b
        };
        assert_f32_close(maxed, 1.0, label);
        let _ = send(
            &mut model,
            &mut ui,
            UiMsg::TurnKnob {
                col,
                delta: -10_000,
            },
        );
        let mined = if col == 2 {
            model.track(R0, T0).send_a
        } else {
            model.track(R0, T0).send_b
        };
        assert_f32_close(mined, 0.0, label);
        reset_knob(&mut model, &mut ui, col);
    }

    // K5 RACK VOLUME
    reset_knob(&mut model, &mut ui, 4);
    for delta in [1i16, 8, -1, -8] {
        let before = model.rack(R0).volume;
        let _ = send(&mut model, &mut ui, UiMsg::TurnKnob { col: 4, delta });
        let expected = (before + f32::from(delta) * 0.025).clamp(MIN_VOLUME, MAX_VOLUME);
        assert_f32_close(model.rack(R0).volume, expected, "mixer K5");
    }
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::TurnKnob {
            col: 4,
            delta: 10_000,
        },
    );
    assert_f32_close(model.rack(R0).volume, MAX_VOLUME, "mixer K5 max");
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::TurnKnob {
            col: 4,
            delta: -10_000,
        },
    );
    assert_f32_close(model.rack(R0).volume, MIN_VOLUME, "mixer K5 min");
    reset_knob(&mut model, &mut ui, 4);
    assert_f32_close(model.rack(R0).volume, 1.0, "mixer K5 reset");

    // K6 MASTER VOLUME
    reset_knob(&mut model, &mut ui, 5);
    for delta in [1i16, 8, -1, -8] {
        let before = model.master_vol();
        let _ = send(&mut model, &mut ui, UiMsg::TurnKnob { col: 5, delta });
        let expected = (i32::from(before) + i32::from(delta) * 3).clamp(0, 127) as u8;
        assert_eq!(model.master_vol(), expected, "mixer K6 delta {delta}");
    }
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::TurnKnob {
            col: 5,
            delta: 10_000,
        },
    );
    assert_eq!(model.master_vol(), 127);
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::TurnKnob {
            col: 5,
            delta: -10_000,
        },
    );
    assert_eq!(model.master_vol(), 0);
    reset_knob(&mut model, &mut ui, 5);
    assert_eq!(model.master_vol(), DEFAULT_BUS_VOL);
}

#[test]
fn knob_fxbuses_prophet6_and_send_master_and_shift_tap_reset() {
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    let _ = send(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::FxBuses));

    for col in 0..PROPHET6_PARAM_COUNT as u8 {
        reset_knob(&mut model, &mut ui, col);
        let default = Prophet6State::default_param(col).unwrap_or(0.0);
        assert_f32_close(
            model.prophet6().param(col).unwrap_or(-1.0),
            default,
            "fxbuses p6 reset",
        );
        for delta in [1i16, -1, 8, -8] {
            reset_knob(&mut model, &mut ui, col);
            let before = model.prophet6().param(col).unwrap_or(0.0);
            let _ = send(&mut model, &mut ui, UiMsg::TurnKnob { col, delta });
            let expected = (before + f32::from(delta) * 0.02).clamp(0.0, 1.0);
            assert_f32_close(
                model.prophet6().param(col).unwrap_or(-1.0),
                expected,
                "fxbuses p6 delta",
            );
        }
        let _ = send(&mut model, &mut ui, UiMsg::TurnKnob { col, delta: 10_000 });
        assert_f32_close(
            model.prophet6().param(col).unwrap_or(-1.0),
            1.0,
            "fxbuses p6 max",
        );
        let _ = send(
            &mut model,
            &mut ui,
            UiMsg::TurnKnob {
                col,
                delta: -10_000,
            },
        );
        assert_f32_close(
            model.prophet6().param(col).unwrap_or(-1.0),
            0.0,
            "fxbuses p6 min",
        );
        reset_knob(&mut model, &mut ui, col);
        assert_f32_close(
            model.prophet6().param(col).unwrap_or(-1.0),
            default,
            "fxbuses p6 reset2",
        );
    }

    // K5 SEND A
    reset_knob(&mut model, &mut ui, 4);
    for delta in [1i16, 8, -1, -8] {
        let before = model.send_a_vol();
        let _ = send(&mut model, &mut ui, UiMsg::TurnKnob { col: 4, delta });
        let expected = (i32::from(before) + i32::from(delta) * 3).clamp(0, 127) as u8;
        assert_eq!(model.send_a_vol(), expected, "fxbuses K5 delta {delta}");
    }
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::TurnKnob {
            col: 4,
            delta: 10_000,
        },
    );
    assert_eq!(model.send_a_vol(), 127);
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::TurnKnob {
            col: 4,
            delta: -10_000,
        },
    );
    assert_eq!(model.send_a_vol(), 0);
    reset_knob(&mut model, &mut ui, 4);
    assert_eq!(model.send_a_vol(), DEFAULT_BUS_VOL);

    // K6 MASTER
    reset_knob(&mut model, &mut ui, 5);
    for delta in [1i16, 8, -1, -8] {
        let before = model.master_vol();
        let _ = send(&mut model, &mut ui, UiMsg::TurnKnob { col: 5, delta });
        let expected = (i32::from(before) + i32::from(delta) * 3).clamp(0, 127) as u8;
        assert_eq!(model.master_vol(), expected, "fxbuses K6 delta {delta}");
    }
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::TurnKnob {
            col: 5,
            delta: 10_000,
        },
    );
    assert_eq!(model.master_vol(), 127);
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::TurnKnob {
            col: 5,
            delta: -10_000,
        },
    );
    assert_eq!(model.master_vol(), 0);
    reset_knob(&mut model, &mut ui, 5);
    assert_eq!(model.master_vol(), DEFAULT_BUS_VOL);

    // Fine SHIFT step on Prophet-6 and bus K5.
    let _ = send(&mut model, &mut ui, UiMsg::SetShift(true));
    let before_p6 = model.prophet6().resonance;
    let _ = send(&mut model, &mut ui, UiMsg::TurnKnob { col: 1, delta: 8 });
    assert_f32_close(
        model.prophet6().resonance,
        (before_p6 + 8.0 * 0.005).clamp(0.0, 1.0),
        "fxbuses p6 fine",
    );
    let before_sa = model.send_a_vol();
    let _ = send(&mut model, &mut ui, UiMsg::TurnKnob { col: 4, delta: 8 });
    let expected_sa = (i32::from(before_sa) + 8).clamp(0, 127) as u8;
    assert_eq!(model.send_a_vol(), expected_sa);
    let _ = send(&mut model, &mut ui, UiMsg::TapKnobCol(1));
    let _ = send(&mut model, &mut ui, UiMsg::TapKnobCol(4));
    let _ = send(&mut model, &mut ui, UiMsg::SetShift(false));
    let def_res = Prophet6State::default_param(1).unwrap_or(0.0);
    assert_f32_close(model.prophet6().resonance, def_res, "fxbuses fine reset");
    assert_eq!(model.send_a_vol(), DEFAULT_BUS_VOL);
}

#[test]
fn knob_sequencer_all_six_columns_boundaries_and_shift_tap_reset() {
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    let _ = send(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Sequencer));
    let _ = send(&mut model, &mut ui, UiMsg::SelectSeqStep(5));

    for sub in [
        SeqSubmode::Steps,
        SeqSubmode::PLocks,
        SeqSubmode::Motion,
        SeqSubmode::Euclid,
    ] {
        let _ = send(&mut model, &mut ui, UiMsg::SetSeqSubmode(sub));
        let plan = render_plan(&model, &ui);
        assert_plan_geometry(&plan, &format!("seq_knobs_{sub:?}"));
    }

    // K1 VELOCITY
    reset_knob(&mut model, &mut ui, 0);
    for delta in [1i16, 8, -1, -8] {
        let before = model.track(R0, T0).pattern_or_default(0).steps[5].velocity;
        let _ = send(&mut model, &mut ui, UiMsg::TurnKnob { col: 0, delta });
        let got = model.track(R0, T0).pattern_or_default(0).steps[5].velocity;
        let expected = (i16::from(before) + delta).clamp(1, 127) as u8;
        assert_eq!(got, expected, "seq K1 delta {delta}");
    }
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::TurnKnob {
            col: 0,
            delta: 10_000,
        },
    );
    assert_eq!(
        model.track(R0, T0).pattern_or_default(0).steps[5].velocity,
        127
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::TurnKnob {
            col: 0,
            delta: -10_000,
        },
    );
    assert_eq!(
        model.track(R0, T0).pattern_or_default(0).steps[5].velocity,
        1
    );
    reset_knob(&mut model, &mut ui, 0);
    assert_eq!(
        model.track(R0, T0).pattern_or_default(0).steps[5].velocity,
        100
    );

    // K2 PROBABILITY
    reset_knob(&mut model, &mut ui, 1);
    for delta in [1i16, -1, 8, -8] {
        let before = model.track(R0, T0).pattern_or_default(0).steps[5].probability;
        let _ = send(&mut model, &mut ui, UiMsg::TurnKnob { col: 1, delta });
        let got = model.track(R0, T0).pattern_or_default(0).steps[5].probability;
        let expected = (i16::from(before) + delta).clamp(0, 100) as u8;
        assert_eq!(got, expected, "seq K2 delta {delta}");
    }
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::TurnKnob {
            col: 1,
            delta: 10_000,
        },
    );
    assert_eq!(
        model.track(R0, T0).pattern_or_default(0).steps[5].probability,
        100
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::TurnKnob {
            col: 1,
            delta: -10_000,
        },
    );
    assert_eq!(
        model.track(R0, T0).pattern_or_default(0).steps[5].probability,
        0
    );
    reset_knob(&mut model, &mut ui, 1);
    assert_eq!(
        model.track(R0, T0).pattern_or_default(0).steps[5].probability,
        100
    );

    // K3 MICRO OFFSET
    reset_knob(&mut model, &mut ui, 2);
    for delta in [1i16, 8, -1, -8] {
        let before = model.track(R0, T0).pattern_or_default(0).steps[5].micro_offset;
        let _ = send(&mut model, &mut ui, UiMsg::TurnKnob { col: 2, delta });
        let got = model.track(R0, T0).pattern_or_default(0).steps[5].micro_offset;
        let expected = (i16::from(before) + delta).clamp(-24, 24) as i8;
        assert_eq!(got, expected, "seq K3 delta {delta}");
    }
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::TurnKnob {
            col: 2,
            delta: 10_000,
        },
    );
    assert_eq!(
        model.track(R0, T0).pattern_or_default(0).steps[5].micro_offset,
        24
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::TurnKnob {
            col: 2,
            delta: -10_000,
        },
    );
    assert_eq!(
        model.track(R0, T0).pattern_or_default(0).steps[5].micro_offset,
        -24
    );
    reset_knob(&mut model, &mut ui, 2);
    assert_eq!(
        model.track(R0, T0).pattern_or_default(0).steps[5].micro_offset,
        0
    );

    // K4 RATCHET (signum step)
    reset_knob(&mut model, &mut ui, 3);
    for delta in [1i16, 8, -1, -8] {
        let before = model.track(R0, T0).pattern_or_default(0).steps[5].ratchet;
        let _ = send(&mut model, &mut ui, UiMsg::TurnKnob { col: 3, delta });
        let got = model.track(R0, T0).pattern_or_default(0).steps[5].ratchet;
        let expected = (i16::from(before) + delta.signum()).clamp(1, 8) as u8;
        assert_eq!(got, expected, "seq K4 delta {delta}");
    }
    for _ in 0..12 {
        let _ = send(
            &mut model,
            &mut ui,
            UiMsg::TurnKnob {
                col: 3,
                delta: 10_000,
            },
        );
    }
    assert_eq!(
        model.track(R0, T0).pattern_or_default(0).steps[5].ratchet,
        8
    );
    for _ in 0..12 {
        let _ = send(
            &mut model,
            &mut ui,
            UiMsg::TurnKnob {
                col: 3,
                delta: -10_000,
            },
        );
    }
    assert_eq!(
        model.track(R0, T0).pattern_or_default(0).steps[5].ratchet,
        1
    );
    reset_knob(&mut model, &mut ui, 3);
    assert_eq!(
        model.track(R0, T0).pattern_or_default(0).steps[5].ratchet,
        1
    );

    // K5 PATTERN LENGTH (signum step)
    reset_knob(&mut model, &mut ui, 4);
    for delta in [1i16, 8, -1, -8] {
        let before = i16::from(model.track(R0, T0).pattern_length);
        let _ = send(&mut model, &mut ui, UiMsg::TurnKnob { col: 4, delta });
        let expected = (before + delta.signum()).clamp(1, 64) as u8;
        assert_eq!(
            model.track(R0, T0).pattern_length,
            expected,
            "seq K5 delta {delta}"
        );
    }
    for _ in 0..80 {
        let _ = send(
            &mut model,
            &mut ui,
            UiMsg::TurnKnob {
                col: 4,
                delta: 10_000,
            },
        );
    }
    assert_eq!(model.track(R0, T0).pattern_length, 64);
    for _ in 0..80 {
        let _ = send(
            &mut model,
            &mut ui,
            UiMsg::TurnKnob {
                col: 4,
                delta: -10_000,
            },
        );
    }
    assert_eq!(model.track(R0, T0).pattern_length, 1);
    reset_knob(&mut model, &mut ui, 4);
    assert_eq!(model.track(R0, T0).pattern_length, DEFAULT_PATTERN_LENGTH);

    // K6 SWING (signum step)
    reset_knob(&mut model, &mut ui, 5);
    for delta in [1i16, 8, -1, -8] {
        let before = model
            .track(R0, T0)
            .pattern_or_default(0)
            .swing_pct
            .unwrap_or(model.swing_pct());
        let _ = send(&mut model, &mut ui, UiMsg::TurnKnob { col: 5, delta });
        let got = model
            .track(R0, T0)
            .pattern_or_default(0)
            .swing_pct
            .unwrap_or(model.swing_pct());
        let expected = (i16::from(before) + delta.signum()).clamp(50, 75) as u8;
        assert_eq!(got, expected, "seq K6 delta {delta}");
    }
    for _ in 0..30 {
        let _ = send(
            &mut model,
            &mut ui,
            UiMsg::TurnKnob {
                col: 5,
                delta: 10_000,
            },
        );
    }
    assert_eq!(
        model.track(R0, T0).pattern_or_default(0).swing_pct,
        Some(75)
    );
    for _ in 0..30 {
        let _ = send(
            &mut model,
            &mut ui,
            UiMsg::TurnKnob {
                col: 5,
                delta: -10_000,
            },
        );
    }
    assert_eq!(
        model.track(R0, T0).pattern_or_default(0).swing_pct,
        Some(50)
    );
    reset_knob(&mut model, &mut ui, 5);
    assert_eq!(
        model.track(R0, T0).pattern_or_default(0).swing_pct,
        Some(DEFAULT_SWING_PCT)
    );
}

#[test]
fn knob_trackview_playback_ampenv_lfo_motion_sampling_devicefx_and_resets() {
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    let _ = send(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::TrackView));

    // Playback (SRC) uses K1..K6 knob fallback and resets via ResetKnobToDefault.
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::SelectTrackChainNode(TrackChainNode::Src),
    );
    let plan = render_plan(&model, &ui);
    assert_plan_geometry(&plan, "trackview_playback");
    assert!(plan_has_text(&plan, "PLAYBACK"));
    for col in 0..6u8 {
        reset_knob(&mut model, &mut ui, col);
        let def = model.knobs()[usize::from(col)].default_value;
        let _ = send(&mut model, &mut ui, UiMsg::TurnKnob { col, delta: 8 });
        let _ = send(&mut model, &mut ui, UiMsg::TurnKnob { col, delta: -8 });
        let _ = send(&mut model, &mut ui, UiMsg::TurnKnob { col, delta: -1 });
        let _ = send(&mut model, &mut ui, UiMsg::TurnKnob { col, delta: 1 });
        assert_knobs_in_bounds(&model, "trackview_src");
        reset_knob(&mut model, &mut ui, col);
        assert_eq!(model.knobs()[usize::from(col)].value, def);
    }

    // Amp Envelope (ADSR)
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::SelectTrackChainNode(TrackChainNode::Adsr),
    );
    let plan = render_plan(&model, &ui);
    assert_plan_geometry(&plan, "trackview_adsr");
    assert!(plan_has_text(&plan, "AMP ENVELOPE"));
    for col in 0..6u8 {
        reset_knob(&mut model, &mut ui, col);
        for delta in [1i16, -1, 8, -8] {
            let before = model.track(R0, T0).adsr;
            let _ = send(&mut model, &mut ui, UiMsg::TurnKnob { col, delta });
            let a = model.track(R0, T0).adsr;
            match col {
                0 => assert_f32_close(
                    a.attack_ms,
                    (before.attack_ms + f32::from(delta) * 25.0).clamp(0.0, 10_000.0),
                    "adsr attack",
                ),
                1 => assert_f32_close(
                    a.hold_ms,
                    (before.hold_ms + f32::from(delta) * 25.0).clamp(0.0, 10_000.0),
                    "adsr hold",
                ),
                2 => assert_f32_close(
                    a.decay_ms,
                    (before.decay_ms + f32::from(delta) * 25.0).clamp(0.0, 10_000.0),
                    "adsr decay",
                ),
                3 => assert_f32_close(
                    a.sustain,
                    (before.sustain + f32::from(delta) * 0.025).clamp(0.0, 1.0),
                    "adsr sustain",
                ),
                4 => assert_f32_close(
                    a.release_ms,
                    (before.release_ms + f32::from(delta) * 25.0).clamp(0.0, 10_000.0),
                    "adsr release",
                ),
                _ => assert_f32_close(
                    a.curve,
                    (before.curve + f32::from(delta) * 0.025).clamp(-1.0, 1.0),
                    "adsr curve",
                ),
            }
        }
        let _ = send(&mut model, &mut ui, UiMsg::TurnKnob { col, delta: 10_000 });
        let _ = send(
            &mut model,
            &mut ui,
            UiMsg::TurnKnob {
                col,
                delta: -10_000,
            },
        );
        reset_knob(&mut model, &mut ui, col);
    }
    let def_adsr = AdsrConfig::new();
    assert_f32_close(
        model.track(R0, T0).adsr.attack_ms,
        def_adsr.attack_ms,
        "adsr reset",
    );
    assert_f32_close(
        model.track(R0, T0).adsr.sustain,
        def_adsr.sustain,
        "adsr reset sustain",
    );

    // LFO / Mod (also render Motion & Sequence subtabs)
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::SelectTrackChainNode(TrackChainNode::Lfo),
    );
    for tab in [
        ModSubTab::Lfo,
        ModSubTab::Motion,
        ModSubTab::Sequence,
        ModSubTab::Browse,
        ModSubTab::MidiAs1,
        ModSubTab::AmpEnvelope,
    ] {
        let _ = send(&mut model, &mut ui, UiMsg::SetModSubTab(tab));
        let plan = render_plan(&model, &ui);
        assert_plan_geometry(&plan, &format!("trackview_mod_{tab:?}"));
        let _ = send(&mut model, &mut ui, UiMsg::SetModSubTab(ModSubTab::Lfo));
    }
    for col in 0..6u8 {
        reset_knob(&mut model, &mut ui, col);
        for delta in [1i16, -1, 8, -8] {
            let before = model.track(R0, T0).lfo;
            let _ = send(&mut model, &mut ui, UiMsg::TurnKnob { col, delta });
            let lfo = model.track(R0, T0).lfo;
            match col {
                0 => assert_f32_close(
                    lfo.rate_hz,
                    (before.rate_hz + f32::from(delta) * 0.25).clamp(0.05, 40.0),
                    "lfo rate",
                ),
                1 => assert_f32_close(
                    lfo.depth,
                    (before.depth + f32::from(delta) * 0.025).clamp(-1.0, 1.0),
                    "lfo depth",
                ),
                2 => assert_eq!(
                    lfo.phase_deg,
                    ((i32::from(before.phase_deg) + i32::from(delta) * 10).rem_euclid(360)) as u16,
                    "lfo phase"
                ),
                3 => assert_eq!(
                    lfo.shape.as_u8(),
                    ((i16::from(before.shape.as_u8()) + delta.signum()).rem_euclid(8)) as u8,
                    "lfo shape"
                ),
                4 => assert_eq!(
                    lfo.dest.as_u8(),
                    ((i16::from(before.dest.as_u8()) + delta.signum()).rem_euclid(10)) as u8,
                    "lfo dest"
                ),
                _ => assert_eq!(
                    lfo.mode.as_u8(),
                    ((i16::from(before.mode.as_u8()) + delta.signum()).rem_euclid(4)) as u8,
                    "lfo mode"
                ),
            }
        }
        let _ = send(&mut model, &mut ui, UiMsg::TurnKnob { col, delta: 10_000 });
        let _ = send(
            &mut model,
            &mut ui,
            UiMsg::TurnKnob {
                col,
                delta: -10_000,
            },
        );
        reset_knob(&mut model, &mut ui, col);
    }
    let def_lfo = LfoConfig::new();
    assert_f32_close(
        model.track(R0, T0).lfo.rate_hz,
        def_lfo.rate_hz,
        "lfo reset rate",
    );
    assert_eq!(model.track(R0, T0).lfo.shape, def_lfo.shape);
    assert_eq!(model.track(R0, T0).lfo.dest, def_lfo.dest);
    assert_eq!(model.track(R0, T0).lfo.mode, def_lfo.mode);

    // Device FX slots FX1/FX2/FX3 each bind K1..K6 to slot params.
    let descriptors = [
        FxDescriptorId::STOCK_FILTER,
        FxDescriptorId::STOCK_DELAY,
        FxDescriptorId::STUDIO_REVERB,
    ];
    for (slot, descriptor) in descriptors.iter().enumerate() {
        model.dispatch(Command::AssignFxSlot {
            target: FxSlotTarget::Track {
                rack: R0,
                track: T0,
                slot: slot as u8,
            },
            descriptor: *descriptor,
        });
    }
    for node in [
        TrackChainNode::Fx1,
        TrackChainNode::Fx2,
        TrackChainNode::Fx3,
    ] {
        let _ = send(&mut model, &mut ui, UiMsg::SelectTrackChainNode(node));
        let slot = node.fx_slot().unwrap_or(0);
        let target = FxSlotTarget::Track {
            rack: R0,
            track: T0,
            slot,
        };
        let plan = render_plan(&model, &ui);
        assert_plan_geometry(&plan, &format!("trackview_{node:?}"));
        for col in 0..6u8 {
            reset_knob(&mut model, &mut ui, col);
            for delta in [1i16, -1, 8, -8] {
                let before = model
                    .fx_slot(target)
                    .map_or(0.5, |s| s.params[usize::from(col)]);
                let _ = send(&mut model, &mut ui, UiMsg::TurnKnob { col, delta });
                let got = model
                    .fx_slot(target)
                    .map_or(0.5, |s| s.params[usize::from(col)]);
                let expected = (before + f32::from(delta) * 0.025).clamp(0.0, 1.0);
                assert_f32_close(got, expected, "trackview fx param");
            }
            let _ = send(&mut model, &mut ui, UiMsg::TurnKnob { col, delta: 10_000 });
            let maxed = model
                .fx_slot(target)
                .map_or(0.5, |s| s.params[usize::from(col)]);
            assert_f32_close(maxed, 1.0, "trackview fx max");
            let _ = send(
                &mut model,
                &mut ui,
                UiMsg::TurnKnob {
                    col,
                    delta: -10_000,
                },
            );
            let mined = model
                .fx_slot(target)
                .map_or(0.5, |s| s.params[usize::from(col)]);
            assert_f32_close(mined, 0.0, "trackview fx min");
            reset_knob(&mut model, &mut ui, col);
            let reset_val = model
                .fx_slot(target)
                .map_or(0.5, |s| s.params[usize::from(col)]);
            assert_f32_close(reset_val, 0.5, "trackview fx reset");
        }
    }

    // Track View sampling surface (SRC waveform handles + knob dispatch).
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::SelectTrackChainNode(TrackChainNode::Src),
    );
    model.dispatch(Command::WaveEditLoadBuffer {
        rack: R0,
        track: T0,
        total_frames: 44_100,
    });
    model.dispatch(Command::SetTrackLoop {
        rack: R0,
        track: T0,
        loop_start: 4_410,
        loop_end: 22_050,
    });
    model.dispatch(Command::SetTrackSlices {
        rack: R0,
        track: T0,
        markers: vec![2_205, 11_025, 33_075],
    });
    model.dispatch(Command::SetTrackWaveformPeaks {
        rack: R0,
        track: T0,
        peaks: WaveEditState::compute_waveform_peaks(&[0.0, 0.5, -0.5, 1.0, -1.0], 64),
    });
    let plan = render_plan(&model, &ui);
    assert_plan_geometry(&plan, "trackview_sampling_surface");
    assert!(plan
        .drag_targets
        .iter()
        .any(|d| d.kind == DragKind::WaveStartHandle));
    assert!(plan
        .drag_targets
        .iter()
        .any(|d| d.kind == DragKind::WaveEndHandle));
    assert!(plan
        .drag_targets
        .iter()
        .any(|d| d.kind == DragKind::WaveLoopHandle));
}

#[test]
fn knob_xyfx_arranger_utility_samplebrowser_bindings_and_resets() {
    // XyFx (FxBuses with XY overlay) still dispatches K1..K6 and resets cleanly.
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    let _ = send(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::FxBuses));
    let _ = send(&mut model, &mut ui, UiMsg::OpenXyFx);
    let plan = render_plan(&model, &ui);
    assert_plan_geometry(&plan, "xyfx_knobs");
    assert!(plan_has_text(&plan, "XY FX"));
    for col in 0..6u8 {
        reset_knob(&mut model, &mut ui, col);
        let before = *model.xy_fx();
        let _ = send(&mut model, &mut ui, UiMsg::TurnKnob { col, delta: -1 });
        let after = *model.xy_fx();
        match col {
            0 => assert_ne!(after.mode, before.mode, "xyfx K1 must change mode"),
            1 => assert!(after.x < before.x, "xyfx K2 must lower X"),
            2 => assert!(after.y < before.y, "xyfx K3 must lower Y"),
            3 => assert!(after.mix < before.mix, "xyfx K4 must lower mix"),
            4 => assert_ne!(after.hold, before.hold, "xyfx K5 must toggle hold"),
            5 => assert_ne!(after.target, before.target, "xyfx K6 must step target"),
            _ => unreachable!(),
        }
        reset_knob(&mut model, &mut ui, col);
        assert_eq!(*model.xy_fx(), before, "xyfx K{} reset", col + 1);
    }

    // Arranger K1..K6 fallback knobs + reset.
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    let _ = send(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Arranger));
    for col in 0..6u8 {
        reset_knob(&mut model, &mut ui, col);
        let def = model.knobs()[usize::from(col)].default_value;
        let min = model.knobs()[usize::from(col)].min;
        let max = model.knobs()[usize::from(col)].max;
        for delta in [1i16, 8, -1, -8] {
            reset_knob(&mut model, &mut ui, col);
            let _ = send(&mut model, &mut ui, UiMsg::TurnKnob { col, delta });
            assert_eq!(
                model.knobs()[usize::from(col)].value,
                (def + i32::from(delta)).clamp(min, max),
                "arranger knob delta"
            );
        }
        let _ = send(&mut model, &mut ui, UiMsg::TurnKnob { col, delta: 10_000 });
        let _ = send(
            &mut model,
            &mut ui,
            UiMsg::TurnKnob {
                col,
                delta: -10_000,
            },
        );
        reset_knob(&mut model, &mut ui, col);
        assert_eq!(model.knobs()[usize::from(col)].value, def);
    }
    let plan = render_plan(&model, &ui);
    assert_plan_geometry(&plan, "arranger_knobs");

    // Utility K1..K6 fallback knobs + reset, plus all utility pages/tabs render.
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    let _ = send(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Utility));
    for col in 0..6u8 {
        reset_knob(&mut model, &mut ui, col);
        let def = model.knobs()[usize::from(col)].default_value;
        let _ = send(&mut model, &mut ui, UiMsg::TurnKnob { col, delta: 8 });
        let _ = send(&mut model, &mut ui, UiMsg::TurnKnob { col, delta: -8 });
        let _ = send(&mut model, &mut ui, UiMsg::TurnKnob { col, delta: 1 });
        let _ = send(&mut model, &mut ui, UiMsg::TurnKnob { col, delta: -1 });
        reset_knob(&mut model, &mut ui, col);
        assert_eq!(model.knobs()[usize::from(col)].value, def);
    }
    for tab in UtilityTab::ALL {
        let _ = send(&mut model, &mut ui, UiMsg::SelectUtilityTab(tab));
        let plan = render_plan(&model, &ui);
        assert_plan_geometry(&plan, &format!("utility_knob_{tab:?}"));
    }
    for page in UtilityPage::ALL_SUBPAGES {
        let _ = send(&mut model, &mut ui, UiMsg::OpenUtilityPage(page));
        let plan = render_plan(&model, &ui);
        assert_plan_geometry(&plan, &format!("utility_page_{page:?}"));
    }
    let _ = send(&mut model, &mut ui, UiMsg::UtilityBackToHub);
    assert_eq!(ui.utility_page, UtilityPage::Hub);

    // SampleBrowser K1..K6 + K5 preview volume + SHIFT+Tap resets.
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    model.dispatch(Command::SetBrowserEntries(vec![
        BrowserEntry::dir("drums", "drums"),
        BrowserEntry::sample("kick", "kick.wav", 420, 44_100, 2),
        BrowserEntry::sample("snare", "snare.wav", 350, 44_100, 2),
    ]));
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::NavScreen(ScreenId::SampleBrowser),
    );
    let plan = render_plan(&model, &ui);
    assert_plan_geometry(&plan, "samplebrowser_knobs");
    for col in 0..6u8 {
        reset_knob(&mut model, &mut ui, col);
        let def = model.knobs()[usize::from(col)].default_value;
        if col == 4 {
            let before = model.sample_browser().preview_volume;
            let _ = send(&mut model, &mut ui, UiMsg::TurnKnob { col, delta: 8 });
            let expected = (before + 8.0 * 0.025).clamp(0.0, 1.0);
            assert_f32_close(
                model.sample_browser().preview_volume,
                expected,
                "browser preview +8",
            );
            let _ = send(&mut model, &mut ui, UiMsg::TurnKnob { col, delta: -8 });
            assert_f32_close(
                model.sample_browser().preview_volume,
                before,
                "browser preview -8",
            );
            let _ = send(
                &mut model,
                &mut ui,
                UiMsg::TurnKnob {
                    col,
                    delta: -10_000,
                },
            );
            assert_f32_close(
                model.sample_browser().preview_volume,
                0.0,
                "browser prev min",
            );
            let _ = send(&mut model, &mut ui, UiMsg::TurnKnob { col, delta: 10_000 });
            assert_f32_close(
                model.sample_browser().preview_volume,
                1.0,
                "browser prev max",
            );
            reset_knob(&mut model, &mut ui, col);
            assert_f32_close(
                model.sample_browser().preview_volume,
                0.8,
                "browser prev reset",
            );
        } else {
            let _ = send(&mut model, &mut ui, UiMsg::TurnKnob { col, delta: 1 });
            let _ = send(&mut model, &mut ui, UiMsg::TurnKnob { col, delta: -1 });
            let _ = send(&mut model, &mut ui, UiMsg::TurnKnob { col, delta: 8 });
            let _ = send(&mut model, &mut ui, UiMsg::TurnKnob { col, delta: -8 });
            reset_knob(&mut model, &mut ui, col);
            assert_eq!(model.knobs()[usize::from(col)].value, def);
        }
    }
}

// ===========================================================================
// 2. Floating popup lifecycles (open -> interact/confirm/cancel)
// ===========================================================================

#[test]
fn popup_fx_picker_tabs_categories_assign_swap_bypass_clear_lifecycle() -> Result<(), String> {
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    let plugin = sp16_model::ClapPluginDescriptor {
        id: "org.sp16.test.synth".to_owned(),
        name: "TEST SYNTH".to_owned(),
        vendor: "SP16LAB".to_owned(),
        kind: sp16_model::ClapPluginKind::Instrument,
        abi_verified: true,
        remote_controls: ["A", "B", "C", "D", "E", "F"].map(str::to_owned),
    };
    model.dispatch(Command::RegisterClapPlugin(plugin));
    let _ = send(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::TrackView));

    for slot in 0..3u8 {
        let target = FxSlotTarget::Track {
            rack: R0,
            track: T0,
            slot,
        };
        let _ = send(&mut model, &mut ui, UiMsg::OpenFxPicker(target));
        assert!(model.fx_picker().open);
        assert_eq!(model.fx_picker().target, target);
        assert_eq!(model.focus().rack_layer, RackLayer::Fx);
        assert_eq!(model.track(R0, T0).selected_fx_slot, slot);

        let plan = render_plan(&model, &ui);
        assert_plan_geometry(&plan, &format!("fx_picker_slot_{slot}"));
        assert!(plan_has_text(&plan, "SELECT FX"));

        for tab in FxPickerTab::ALL {
            let _ = send(&mut model, &mut ui, UiMsg::SetFxPickerTab(tab));
            assert_eq!(model.fx_picker().tab, tab);
            for chip in FxCategoryChip::ALL {
                let _ = send(&mut model, &mut ui, UiMsg::SetFxPickerCategory(chip));
                assert_eq!(model.fx_picker().category, chip);
                let p = render_plan(&model, &ui);
                assert_plan_geometry(&p, &format!("fx_picker_{tab:?}_{chip:?}"));
            }
        }
        let _ = send(&mut model, &mut ui, UiMsg::SetFxPickerTab(FxPickerTab::All));
        let _ = send(
            &mut model,
            &mut ui,
            UiMsg::SetFxPickerCategory(FxCategoryChip::All),
        );
        let _ = send(&mut model, &mut ui, UiMsg::SelectFxPickerIndex(3));
        assert_eq!(model.fx_picker().selected_index, 3);
        let _ = send(&mut model, &mut ui, UiMsg::ScrollFxPicker(1));
        let _ = send(&mut model, &mut ui, UiMsg::ScrollFxPicker(-1));
        let _ = send(&mut model, &mut ui, UiMsg::SelectFxPickerIndex(9_999));

        let descriptor = match slot {
            0 => FxDescriptorId::STOCK_FILTER,
            1 => FxDescriptorId::STOCK_DELAY,
            _ => FxDescriptorId::STUDIO_REVERB,
        };
        let _ = send(&mut model, &mut ui, UiMsg::AssignFxFromPicker(descriptor));
        assert!(!model.fx_picker().open);
        assert_eq!(
            model.track(R0, T0).fx_slots[usize::from(slot)].descriptor,
            Some(descriptor)
        );

        // Reopen and assign the currently selected entry via the confirm button action.
        let _ = send(&mut model, &mut ui, UiMsg::OpenFxPicker(target));
        let _ = send(
            &mut model,
            &mut ui,
            UiMsg::SetFxPickerTab(FxPickerTab::Stock),
        );
        let _ = send(&mut model, &mut ui, UiMsg::SelectFxPickerIndex(1));
        let _ = send(&mut model, &mut ui, UiMsg::AssignSelectedFxFromPicker);
        assert!(!model.fx_picker().open);
        assert!(model.track(R0, T0).fx_slots[usize::from(slot)]
            .descriptor
            .is_some());

        // Open -> cancel via explicit Close and via BACK.
        let _ = send(&mut model, &mut ui, UiMsg::OpenFxPicker(target));
        let _ = send(&mut model, &mut ui, UiMsg::CloseFxPicker);
        assert!(!model.fx_picker().open);
        let _ = send(&mut model, &mut ui, UiMsg::OpenFxPicker(target));
        let _ = send(&mut model, &mut ui, UiMsg::NavigateBack);
        assert!(!model.fx_picker().open);
    }

    // Swap, bypass, and clear all 3 slots, plus confirm via rendered hit targets.
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::OpenFxPicker(FxSlotTarget::Track {
            rack: R0,
            track: T0,
            slot: 0,
        }),
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::AssignFxFromPicker(FxDescriptorId::STOCK_FILTER),
    );
    let plan = render_plan(&model, &ui);
    assert_plan_geometry(&plan, "fx_picker_reopen_after_assign");
    let open_target = FxSlotTarget::Track {
        rack: R0,
        track: T0,
        slot: 1,
    };
    let _ = send(&mut model, &mut ui, UiMsg::OpenFxPicker(open_target));
    tap_via_plan(
        &mut model,
        &mut ui,
        &UiMsg::SetFxPickerTab(FxPickerTab::Studio),
        "fx_picker_tab_touch",
    )?;
    assert_eq!(model.fx_picker().tab, FxPickerTab::Studio);
    tap_via_plan(
        &mut model,
        &mut ui,
        &UiMsg::CloseFxPicker,
        "fx_picker_close_touch",
    )?;
    assert!(!model.fx_picker().open);

    let before_slot0 = model.track(R0, T0).fx_slots[0].descriptor;
    let before_slot1 = model.track(R0, T0).fx_slots[1].descriptor;
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::SwapTrackFxSlots {
            slot_a: 0,
            slot_b: 1,
        },
    );
    assert_eq!(model.track(R0, T0).fx_slots[0].descriptor, before_slot1);
    assert_eq!(model.track(R0, T0).fx_slots[1].descriptor, before_slot0);
    // Invalid swap (same slot / out of range) is ignored safely.
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::SwapTrackFxSlots {
            slot_a: 0,
            slot_b: 0,
        },
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::SwapTrackFxSlots {
            slot_a: 0,
            slot_b: 9,
        },
    );

    let target0 = FxSlotTarget::Track {
        rack: R0,
        track: T0,
        slot: 0,
    };
    let was_bypassed = model.track(R0, T0).fx_slots[0].bypassed;
    let _ = send(&mut model, &mut ui, UiMsg::BypassFxSlot(target0));
    assert_eq!(model.track(R0, T0).fx_slots[0].bypassed, !was_bypassed);
    let _ = send(&mut model, &mut ui, UiMsg::RemoveFxSlot(target0));
    assert!(model.track(R0, T0).fx_slots[0].is_empty());
    let _ = send(&mut model, &mut ui, UiMsg::RemoveFxSlot(target0));
    Ok(())
}

#[test]
fn popup_sample_browser_navigation_preview_load_and_kit_build() -> Result<(), String> {
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    model.dispatch(Command::SetBrowserEntries(vec![
        BrowserEntry::dir("drums", "drums"),
        BrowserEntry::sample("kick_909.wav", "kick_909.wav", 420, 44_100, 2),
        BrowserEntry::sample("snare_808.wav", "snare_808.wav", 350, 44_100, 2),
    ]));
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::NavScreen(ScreenId::SampleBrowser),
    );
    assert_eq!(model.active_screen(), ScreenId::SampleBrowser);
    let plan = render_plan(&model, &ui);
    assert_plan_geometry(&plan, "sample_browser_initial");
    assert!(plan_has_text(&plan, "SAMPLE BROWSER"));
    assert!(plan_has_text(&plan, "TARGET: R01 · T01"));

    // Navigate cursor + scroll + preview + volume + sort order.
    let _ = send(&mut model, &mut ui, UiMsg::SelectBrowserCursor(1));
    assert_eq!(model.sample_browser().cursor, 1);
    let _ = send(&mut model, &mut ui, UiMsg::ScrollBrowser(1));
    assert_eq!(model.sample_browser().cursor, 2);
    let _ = send(&mut model, &mut ui, UiMsg::ScrollBrowser(-1));
    assert_eq!(model.sample_browser().cursor, 1);
    let fx = send(&mut model, &mut ui, UiMsg::ToggleBrowserPreview);
    assert_eq!(fx, UiEffects::default());
    assert!(model.sample_browser().preview_active);
    let _ = send(&mut model, &mut ui, UiMsg::AdjustBrowserPreviewVolume(0.1));
    assert_f32_close(model.sample_browser().preview_volume, 0.9, "preview +0.1");
    let _ = send(&mut model, &mut ui, UiMsg::AdjustBrowserPreviewVolume(-0.2));
    assert_f32_close(model.sample_browser().preview_volume, 0.7, "preview -0.2");
    let _ = send(&mut model, &mut ui, UiMsg::AdjustBrowserPreviewVolume(5.0));
    assert_f32_close(model.sample_browser().preview_volume, 1.0, "preview max");
    let _ = send(&mut model, &mut ui, UiMsg::AdjustBrowserPreviewVolume(-5.0));
    assert_f32_close(model.sample_browser().preview_volume, 0.0, "preview min");

    let mut sorts = std::collections::HashSet::new();
    for _ in 0..5 {
        let _ = send(&mut model, &mut ui, UiMsg::CycleBrowserSortOrder);
        sorts.insert(format!("{:?}", model.sample_browser().sort_order));
    }
    assert_eq!(sorts.len(), 5, "expected all 5 BrowserSortOrders");
    assert_eq!(
        model.sample_browser().sort_order,
        BrowserSortOrder::DirsFirst
    );

    let fx_usb = send(
        &mut model,
        &mut ui,
        UiMsg::SetBrowserStorageRoot(BrowserStorageRoot::Usb),
    );
    assert!(fx_usb.request_browser_refresh);
    assert_eq!(model.sample_browser().root, BrowserStorageRoot::Usb);
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::SetBrowserStorageRoot(BrowserStorageRoot::Emmc),
    );

    // Directory navigation: enter directory, load on dir, navigate up.
    let _ = send(&mut model, &mut ui, UiMsg::SelectBrowserCursor(0));
    let fx_enter = send(&mut model, &mut ui, UiMsg::BrowserEnterSelectedDir);
    assert!(fx_enter.request_browser_refresh);
    assert_eq!(model.sample_browser().current_path, "drums");
    let plan = render_plan(&model, &ui);
    assert_plan_geometry(&plan, "sample_browser_in_drums");
    assert!(plan_has_text(&plan, "INTERNAL:/drums"));
    let fx_up = send(&mut model, &mut ui, UiMsg::BrowserNavigateUp);
    assert!(fx_up.request_browser_refresh);
    assert!(model.sample_browser().current_path.is_empty());
    let fx_load_dir = send(&mut model, &mut ui, UiMsg::BrowserLoadSelected);
    assert!(fx_load_dir.request_browser_refresh);
    assert_eq!(model.sample_browser().current_path, "drums");
    model.dispatch(Command::BrowserNavigateUp);

    // Load sample to pad and kit-build across all 16 Tracks while staying in browser.
    model.dispatch(Command::SetBrowserCursor(1));
    let fx_load = send(&mut model, &mut ui, UiMsg::BrowserLoadSelected);
    assert_eq!(fx_load, UiEffects::default());
    assert_eq!(
        model.track(R0, T0).sample_id.as_deref(),
        Some("kick_909.wav")
    );
    assert_eq!(model.active_screen(), ScreenId::SampleBrowser);
    for t in 1..16u8 {
        let tid = TrackId::clamped(t);
        let _ = send(
            &mut model,
            &mut ui,
            UiMsg::SelectBrowserTarget {
                rack: R0,
                track: tid,
            },
        );
        assert_eq!(model.sample_browser().target.track, tid);
        let _ = send(&mut model, &mut ui, UiMsg::SelectBrowserCursor(2));
        let _ = send(&mut model, &mut ui, UiMsg::BrowserLoadSelected);
        assert_eq!(
            model.track(R0, tid).sample_id.as_deref(),
            Some("snare_808.wav")
        );
        assert_eq!(model.active_screen(), ScreenId::SampleBrowser);
    }
    // Switch rack via rack layer + sample target while staying in browser.
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::SelectBrowserTarget {
            rack: RackId::from_const(2),
            track: TrackId::from_const(4),
        },
    );
    let _ = send(&mut model, &mut ui, UiMsg::SelectBrowserCursor(1));
    let _ = send(&mut model, &mut ui, UiMsg::BrowserLoadSelected);
    assert_eq!(
        model
            .track(RackId::from_const(2), TrackId::from_const(4))
            .sample_id
            .as_deref(),
        Some("kick_909.wav")
    );

    // Filter/search through SoftwareKeyboard target.
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::OpenKeyboard(KeyboardTarget::BrowserSearch),
    );
    for ch in "kick".chars() {
        let _ = send(&mut model, &mut ui, UiMsg::KeyboardChar(ch));
    }
    tap_via_plan(
        &mut model,
        &mut ui,
        &UiMsg::KeyboardSubmit,
        "browser_search_submit_touch",
    )?;
    assert_eq!(model.sample_browser().search_query, "kick");
    let plan = render_plan(&model, &ui);
    assert_plan_geometry(&plan, "sample_browser_filtered");
    assert!(plan_has_text(&plan, "FILTER: kick"));

    // Close browser via BACK.
    let _ = send(&mut model, &mut ui, UiMsg::NavigateBack);
    assert_ne!(model.active_screen(), ScreenId::SampleBrowser);
    Ok(())
}

#[test]
fn popup_software_keyboard_all_targets_shift_symbols_quicktags_confirm_cancel() -> Result<(), String>
{
    let mut model = AppModel::new();
    let mut ui = UiState::new();

    // Touch compact key on BrowserSearch keyboard.
    model.dispatch(Command::SetScreen(ScreenId::SampleBrowser));
    let _ = send(&mut model, &mut ui, UiMsg::OpenSampleBrowser);
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::OpenKeyboard(KeyboardTarget::BrowserSearch),
    );
    let plan = render_plan(&model, &ui);
    assert_plan_geometry(&plan, "keyboard_browser_search");
    assert!(plan_has_text(&plan, "SEARCH SAMPLES"));
    tap_via_plan(
        &mut model,
        &mut ui,
        &UiMsg::KeyboardChar('q'),
        "keyboard_compact_q_touch",
    )?;
    assert_eq!(ui.keyboard.buffer, "q");
    let _ = send(&mut model, &mut ui, UiMsg::KeyboardChar('w'));
    let _ = send(&mut model, &mut ui, UiMsg::KeyboardBackspace);
    assert_eq!(ui.keyboard.buffer, "q");
    let _ = send(&mut model, &mut ui, UiMsg::KeyboardToggleShift);
    assert!(ui.keyboard.uppercase);
    let _ = send(&mut model, &mut ui, UiMsg::KeyboardChar('a'));
    assert_eq!(ui.keyboard.buffer, "qA");
    let _ = send(&mut model, &mut ui, UiMsg::KeyboardToggleSymbols);
    assert!(ui.keyboard.symbols);
    let plan = render_plan(&model, &ui);
    assert_plan_geometry(&plan, "keyboard_symbols");
    let _ = send(&mut model, &mut ui, UiMsg::KeyboardToggleSymbols);
    assert!(!ui.keyboard.symbols);
    let _ = send(&mut model, &mut ui, UiMsg::KeyboardToggleShift);
    assert!(!ui.keyboard.uppercase);
    let _ = send(&mut model, &mut ui, UiMsg::KeyboardQuickTag(0));
    assert_eq!(ui.keyboard.buffer, "KICK");
    let _ = send(&mut model, &mut ui, UiMsg::KeyboardQuickTag(7));
    assert_eq!(ui.keyboard.buffer, "FX");
    let _ = send(&mut model, &mut ui, UiMsg::KeyboardClear);
    assert!(ui.keyboard.buffer.is_empty());
    // Max 24 chars guard.
    for _ in 0..30 {
        let _ = send(&mut model, &mut ui, UiMsg::KeyboardChar('x'));
    }
    assert_eq!(ui.keyboard.buffer.len(), 24);
    // Empty submit clears nothing / applies empty search.
    let _ = send(&mut model, &mut ui, UiMsg::KeyboardClear);
    let _ = send(&mut model, &mut ui, UiMsg::KeyboardSubmit);
    assert!(!ui.keyboard.open);
    assert_eq!(model.sample_browser().search_query, "");

    // Rename Track / Rack + ProjectNew / ProjectSaveAs targets.
    for target in [
        KeyboardTarget::RenameTrack,
        KeyboardTarget::RenameRack,
        KeyboardTarget::ProjectNew,
        KeyboardTarget::ProjectSaveAs,
    ] {
        let _ = send(&mut model, &mut ui, UiMsg::OpenKeyboard(target));
        let plan = render_plan(&model, &ui);
        assert_plan_geometry(&plan, &format!("keyboard_{target:?}"));
        assert!(plan_has_text(&plan, target.title()));
        assert!(!ui.keyboard.buffer.is_empty());
        let _ = send(&mut model, &mut ui, UiMsg::KeyboardClear);
        let _ = send(&mut model, &mut ui, UiMsg::KeyboardSubmit);
        assert!(!ui.keyboard.open, "{target:?}: empty submit must close");
    }
    assert_eq!(model.track(R0, T0).name, "T01");
    assert_eq!(model.rack(R0).name, "R01");

    // RenameTrack submit
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::OpenKeyboard(KeyboardTarget::RenameTrack),
    );
    assert_eq!(ui.keyboard.buffer, "T01");
    let _ = send(&mut model, &mut ui, UiMsg::KeyboardClear);
    for ch in "BASS".chars() {
        let _ = send(&mut model, &mut ui, UiMsg::KeyboardChar(ch));
    }
    let _ = send(&mut model, &mut ui, UiMsg::KeyboardSubmit);
    assert_eq!(model.track(R0, T0).name, "BASS");

    // RenameRack submit
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::OpenKeyboard(KeyboardTarget::RenameRack),
    );
    assert_eq!(ui.keyboard.buffer, "R01");
    let _ = send(&mut model, &mut ui, UiMsg::KeyboardClear);
    for ch in "DRUMS".chars() {
        let _ = send(&mut model, &mut ui, UiMsg::KeyboardChar(ch));
    }
    let _ = send(&mut model, &mut ui, UiMsg::KeyboardSubmit);
    assert_eq!(model.rack(R0).name, "DRUMS");

    // ProjectNew
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::OpenKeyboard(KeyboardTarget::ProjectNew),
    );
    assert_eq!(ui.keyboard.buffer, "NewProject");
    let _ = send(&mut model, &mut ui, UiMsg::KeyboardClear);
    for ch in "LIVE SET 1".chars() {
        let _ = send(&mut model, &mut ui, UiMsg::KeyboardChar(ch));
    }
    let _ = send(&mut model, &mut ui, UiMsg::KeyboardSubmit);
    assert_eq!(
        model.project_browser().pending_action,
        Some(ProjectBrowserAction::New("LIVE SET 1".to_owned()))
    );

    // ProjectSaveAs
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::OpenKeyboard(KeyboardTarget::ProjectSaveAs),
    );
    assert_eq!(ui.keyboard.buffer, model.project_name());
    let _ = send(&mut model, &mut ui, UiMsg::KeyboardClear);
    for ch in "STAGE_MAIN".chars() {
        let _ = send(&mut model, &mut ui, UiMsg::KeyboardChar(ch));
    }
    let fx = send(&mut model, &mut ui, UiMsg::KeyboardSubmit);
    assert!(fx.request_project_save);
    assert_eq!(model.project_name(), "STAGE_MAIN");
    assert_eq!(
        model.project_browser().pending_action,
        Some(ProjectBrowserAction::SaveAs("STAGE_MAIN".to_owned()))
    );

    // Cancel closes without applying.
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::OpenKeyboard(KeyboardTarget::RenameTrack),
    );
    let _ = send(&mut model, &mut ui, UiMsg::KeyboardChar('Z'));
    let _ = send(&mut model, &mut ui, UiMsg::KeyboardCancel);
    assert!(!ui.keyboard.open);
    assert_eq!(model.track(R0, T0).name, "BASS");
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::OpenKeyboard(KeyboardTarget::RenameTrack),
    );
    let _ = send(&mut model, &mut ui, UiMsg::NavigateBack);
    assert!(!ui.keyboard.open);
    Ok(())
}

#[test]
fn popup_bpm_quantize_and_scale_picker_lifecycle() -> Result<(), String> {
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    tap_via_plan(&mut model, &mut ui, &UiMsg::OpenBpmPopup, "open_bpm_touch")?;
    assert!(ui.bpm_popup_open);
    let plan = render_plan(&model, &ui);
    assert_plan_geometry(&plan, "bpm_popup");
    assert!(plan_has_text(&plan, "BPM / QUANTIZE"));

    let initial_bpm = model.bpm_x100();
    let _ = send(&mut model, &mut ui, UiMsg::AdjustBpm(100));
    assert_eq!(model.bpm_x100(), initial_bpm + 100);
    let _ = send(&mut model, &mut ui, UiMsg::AdjustBpm(-100));
    assert_eq!(model.bpm_x100(), initial_bpm);
    let _ = send(&mut model, &mut ui, UiMsg::AdjustBpm(30_000));
    assert_eq!(model.bpm_x100(), 30_000);
    let _ = send(&mut model, &mut ui, UiMsg::AdjustBpm(-30_000));
    assert_eq!(model.bpm_x100(), 2_000);
    let _ = send(&mut model, &mut ui, UiMsg::SetBpmX100(initial_bpm));
    let _ = send(&mut model, &mut ui, UiMsg::SetShift(true));
    let _ = send(&mut model, &mut ui, UiMsg::AdjustBpm(100));
    assert_eq!(model.bpm_x100(), initial_bpm + 10);
    let _ = send(&mut model, &mut ui, UiMsg::SetShift(false));
    let _ = send(&mut model, &mut ui, UiMsg::TapTempo);
    assert_eq!(model.bpm_x100(), initial_bpm + 10);
    let _ = send(&mut model, &mut ui, UiMsg::SetBpmX100(initial_bpm));

    for idx in 0..8u8 {
        let _ = send(&mut model, &mut ui, UiMsg::SetRecordQuantize(idx));
        assert_eq!(ui.bpm_quantize_idx, idx.min(5));
        let _ = send(&mut model, &mut ui, UiMsg::SetRackLaunchQuantize(idx));
        assert_eq!(ui.bpm_rack_launch_idx, idx.min(4));
    }
    let plan = render_plan(&model, &ui);
    assert_plan_geometry(&plan, "bpm_popup_quantize_max");
    let _ = send(&mut model, &mut ui, UiMsg::AdjustPatternSwing(5));
    let _ = send(&mut model, &mut ui, UiMsg::AdjustPatternSwing(-100));
    assert_eq!(
        model.track(R0, T0).pattern_or_default(0).swing_pct,
        Some(50)
    );
    let _ = send(&mut model, &mut ui, UiMsg::AdjustPatternSwing(100));
    assert_eq!(
        model.track(R0, T0).pattern_or_default(0).swing_pct,
        Some(75)
    );
    tap_via_plan(
        &mut model,
        &mut ui,
        &UiMsg::CloseBpmPopup,
        "close_bpm_touch",
    )?;
    assert!(!ui.bpm_popup_open);
    let _ = send(&mut model, &mut ui, UiMsg::OpenBpmPopup);
    let _ = send(&mut model, &mut ui, UiMsg::NavigateBack);
    assert!(!ui.bpm_popup_open);

    // Scale picker: open, select every scale, adjust root/chord, close.
    let _ = send(&mut model, &mut ui, UiMsg::OpenScalePopup);
    assert!(ui.scale_popup_open);
    let plan = render_plan(&model, &ui);
    assert_plan_geometry(&plan, "scale_popup");
    assert!(plan_has_text(&plan, "SCALE"));
    for scale in ScaleType::ALL {
        let _ = send(&mut model, &mut ui, UiMsg::OpenScalePopup);
        let plan = render_plan(&model, &ui);
        assert_plan_geometry(&plan, &format!("scale_popup_{scale:?}"));
        let _ = send(&mut model, &mut ui, UiMsg::SelectScaleType(scale));
        assert!(!ui.scale_popup_open);
        assert_eq!(model.scale_chord().scale, scale);
        assert!(model.scale_chord().enabled);
    }
    let plan = render_plan(&model, &ui);
    assert_plan_geometry(&plan, "scale_after_pick");
    for delta in [1i8, -1, 7, -20] {
        let before = i16::from(model.scale_chord().root_note);
        let _ = send(&mut model, &mut ui, UiMsg::AdjustScaleRoot(delta));
        let expected = ((before + i16::from(delta)).rem_euclid(12)) as u8;
        assert_eq!(model.scale_chord().root_note, expected);
    }
    let _ = send(&mut model, &mut ui, UiMsg::CycleScaleType);
    let _ = send(&mut model, &mut ui, UiMsg::CycleScaleType);
    for _ in 0..9 {
        let _ = send(&mut model, &mut ui, UiMsg::CycleChordMode);
    }
    assert_eq!(model.scale_chord().chord_mode, ChordMode::Triad);
    let _ = send(&mut model, &mut ui, UiMsg::ToggleScaleChordEnabled);
    assert!(!model.scale_chord().enabled);
    let _ = send(&mut model, &mut ui, UiMsg::OpenScalePopup);
    tap_via_plan(
        &mut model,
        &mut ui,
        &UiMsg::CloseScalePopup,
        "close_scale_touch",
    )?;
    assert!(!ui.scale_popup_open);
    let _ = send(&mut model, &mut ui, UiMsg::OpenScalePopup);
    let _ = send(&mut model, &mut ui, UiMsg::NavigateBack);
    assert!(!ui.scale_popup_open);
    Ok(())
}

#[test]
fn popup_preset_browser_select_load_save_close_lifecycle() -> Result<(), String> {
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    let _ = send(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::TrackView));
    model.dispatch(Command::AssignFxSlot {
        target: FxSlotTarget::Track {
            rack: R0,
            track: T0,
            slot: 0,
        },
        descriptor: FxDescriptorId::STOCK_FILTER,
    });
    model.dispatch(Command::SetFxPresetsList(vec![
        PresetEntry {
            filename: "warm_bass.preset".to_owned(),
            name: "WARM BASS".to_owned(),
            category: "BASS".to_owned(),
            descriptor: FxDescriptorId::STOCK_FILTER,
            plugin_id: None,
        },
        PresetEntry {
            filename: "wide_delay.preset".to_owned(),
            name: "WIDE DELAY".to_owned(),
            category: "DELAY".to_owned(),
            descriptor: FxDescriptorId::STOCK_DELAY,
            plugin_id: None,
        },
    ]));
    let _ = send(&mut model, &mut ui, UiMsg::OpenPresetPopup);
    assert!(ui.preset_popup_open);
    let plan = render_plan(&model, &ui);
    assert_plan_geometry(&plan, "preset_popup");
    assert!(plan_has_text(&plan, "PRESETS"));
    assert!(plan_has_text(&plan, "WARM BASS"));

    for idx in [0usize, 1, 2, 9_999] {
        let _ = send(&mut model, &mut ui, UiMsg::SelectPresetIndex(idx));
        assert_eq!(ui.preset_selected_idx, idx.min(2));
    }

    // Load INIT (index 0).
    let _ = send(&mut model, &mut ui, UiMsg::SelectPresetIndex(0));
    let _ = send(&mut model, &mut ui, UiMsg::LoadSelectedPreset);
    assert!(!ui.preset_popup_open);
    assert_eq!(ui.toast_message.as_deref(), Some("PRESET LOADED: INIT"));
    assert_eq!(ui.toast_kind, 1);

    // Load user preset (index 1 -> first preset entry).
    let _ = send(&mut model, &mut ui, UiMsg::OpenPresetPopup);
    let _ = send(&mut model, &mut ui, UiMsg::SelectPresetIndex(1));
    let plan = render_plan(&model, &ui);
    assert_plan_geometry(&plan, "preset_popup_selected_1");
    let _ = send(&mut model, &mut ui, UiMsg::LoadSelectedPreset);
    assert!(!ui.preset_popup_open);
    assert_eq!(
        ui.toast_message.as_deref(),
        Some("PRESET LOADED: WARM BASS")
    );
    assert_eq!(
        model.track(R0, T0).fx_slots[0].descriptor,
        Some(FxDescriptorId::STOCK_FILTER)
    );

    // Last preset entry (clamped selection index 2 -> 2nd stored entry).
    let _ = send(&mut model, &mut ui, UiMsg::OpenPresetPopup);
    let _ = send(&mut model, &mut ui, UiMsg::SelectPresetIndex(2));
    let _ = send(&mut model, &mut ui, UiMsg::LoadSelectedPreset);
    assert_eq!(
        ui.toast_message.as_deref(),
        Some("PRESET LOADED: WIDE DELAY")
    );
    assert_eq!(ui.toast_kind, 1);

    // Save with descriptor present (0, 1, clamped out-of-range).
    for (idx, expected_name) in [
        (0usize, "INIT"),
        (1usize, "WARM BASS"),
        (9usize, "WIDE DELAY"),
    ] {
        let _ = send(&mut model, &mut ui, UiMsg::OpenPresetPopup);
        let _ = send(&mut model, &mut ui, UiMsg::SelectPresetIndex(idx));
        let _ = send(&mut model, &mut ui, UiMsg::SaveSelectedPreset);
        assert!(!ui.preset_popup_open);
        assert_eq!(
            ui.toast_message.as_deref(),
            Some(format!("PRESET SAVED: {expected_name}").as_str())
        );
        assert_eq!(ui.toast_kind, 1);
    }
    model.dispatch(Command::RemoveFxSlot(FxSlotTarget::Track {
        rack: R0,
        track: T0,
        slot: 0,
    }));
    let _ = send(&mut model, &mut ui, UiMsg::OpenPresetPopup);
    let _ = send(&mut model, &mut ui, UiMsg::SelectPresetIndex(0));
    let _ = send(&mut model, &mut ui, UiMsg::LoadSelectedPreset);
    assert_eq!(ui.toast_message.as_deref(), Some("NO PRESET SELECTED"));
    assert_eq!(ui.toast_kind, 2);
    let _ = send(&mut model, &mut ui, UiMsg::OpenPresetPopup);
    let _ = send(&mut model, &mut ui, UiMsg::SaveSelectedPreset);
    assert_eq!(ui.toast_message.as_deref(), Some("NO FX IN SLOT"));
    assert_eq!(ui.toast_kind, 2);

    // Drawer + ApplyFxPresetIndex + close paths.
    let _ = send(&mut model, &mut ui, UiMsg::ToggleFxPresetsDrawer);
    assert!(ui.fx_presets_open);
    let _ = send(&mut model, &mut ui, UiMsg::ApplyFxPresetIndex(0));
    assert!(!ui.fx_presets_open);
    model.dispatch(Command::AssignFxSlot {
        target: FxSlotTarget::Track {
            rack: R0,
            track: T0,
            slot: 0,
        },
        descriptor: FxDescriptorId::STOCK_FILTER,
    });
    let _ = send(&mut model, &mut ui, UiMsg::ToggleFxPresetsDrawer);
    let _ = send(&mut model, &mut ui, UiMsg::ApplyFxPresetIndex(99));
    let _ = send(&mut model, &mut ui, UiMsg::OpenPresetPopup);
    tap_via_plan(
        &mut model,
        &mut ui,
        &UiMsg::ClosePresetPopup,
        "preset_close_touch",
    )?;
    assert!(!ui.preset_popup_open);
    let _ = send(&mut model, &mut ui, UiMsg::OpenPresetPopup);
    let _ = send(&mut model, &mut ui, UiMsg::NavigateBack);
    assert!(!ui.preset_popup_open);
    Ok(())
}

#[test]
fn popup_project_modal_create_open_save_saveas_delete_import_export_close() -> Result<(), String> {
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    let entries = vec![
        ProjectBrowserEntry {
            name: "set_a.sixteen".to_owned(),
            path: "/projects/set_a.sixteen".to_owned(),
            format: ProjectFormat::SixteenV2,
            modified_unix_ms: 10,
            size_bytes: 4096,
        },
        ProjectBrowserEntry {
            name: "pioneer.prj".to_owned(),
            path: "/projects/pioneer.prj".to_owned(),
            format: ProjectFormat::PioneerPrj,
            modified_unix_ms: 20,
            size_bytes: 8192,
        },
    ];
    model.dispatch(Command::SetProjectBrowserEntries {
        root_dir: "/projects".to_owned(),
        entries,
    });

    tap_via_plan(
        &mut model,
        &mut ui,
        &UiMsg::OpenProjectPopup,
        "open_project_touch",
    )?;
    assert!(ui.project_popup_open);
    let plan = render_plan(&model, &ui);
    assert_plan_geometry(&plan, "project_modal");
    assert!(plan_has_text(&plan, "PROJECT"));
    assert!(plan_has_text(&plan, "CREATE NEW"));

    // SELECT cursor and OPEN / DELETE / SAVE triggers.
    let _ = send(&mut model, &mut ui, UiMsg::ProjectSelectCursor(1));
    assert_eq!(model.project_browser().cursor, 1);
    let _ = send(&mut model, &mut ui, UiMsg::ProjectSelectCursor(99));
    assert_eq!(model.project_browser().cursor, 1);
    let _ = send(&mut model, &mut ui, UiMsg::ProjectOpenSelected);
    assert_eq!(
        model.project_browser().pending_action,
        Some(ProjectBrowserAction::Open(
            "/projects/pioneer.prj".to_owned()
        ))
    );
    let _ = send(&mut model, &mut ui, UiMsg::ProjectDeleteSelected);
    assert_eq!(
        model.project_browser().pending_action,
        Some(ProjectBrowserAction::Delete(
            "/projects/pioneer.prj".to_owned()
        ))
    );
    let fx_save = send(&mut model, &mut ui, UiMsg::ProjectSaveCurrent);
    assert!(fx_save.request_project_save);
    assert_eq!(
        model.project_browser().pending_action,
        Some(ProjectBrowserAction::SaveAs(
            model.project_name().to_owned()
        ))
    );

    // CREATE NEW + SAVE AS open the SoftwareKeyboard modal with the right targets.
    tap_via_plan(
        &mut model,
        &mut ui,
        &UiMsg::OpenKeyboard(KeyboardTarget::ProjectNew),
        "project_create_new_touch",
    )?;
    assert!(ui.keyboard.open);
    assert_eq!(ui.keyboard.target, Some(KeyboardTarget::ProjectNew));
    assert!(!ui.project_popup_open);
    let _ = send(&mut model, &mut ui, UiMsg::KeyboardCancel);

    let _ = send(&mut model, &mut ui, UiMsg::OpenProjectPopup);
    tap_via_plan(
        &mut model,
        &mut ui,
        &UiMsg::OpenKeyboard(KeyboardTarget::ProjectSaveAs),
        "project_save_as_touch",
    )?;
    assert!(ui.keyboard.open);
    assert_eq!(ui.keyboard.target, Some(KeyboardTarget::ProjectSaveAs));
    let _ = send(&mut model, &mut ui, UiMsg::KeyboardCancel);

    // Reopen for IMPORT / EXPORT triggers (real evidence flags + PrjCompatReport).
    let _ = send(&mut model, &mut ui, UiMsg::OpenProjectPopup);
    let plan = render_plan(&model, &ui);
    let export_rect = find_target_rect(&plan, &UiMsg::RequestPrjExport)
        .ok_or_else(|| "missing EXPORT RACK target in project modal".to_owned())?;
    let fx_export_touch = update_ui(
        &mut model,
        &mut ui,
        UiMsg::TouchDown(target_center(export_rect)),
    );
    assert!(fx_export_touch.request_prj_export);
    assert!(ui.project_popup_open);
    let plan = render_plan(&model, &ui);
    let import_rect = find_target_rect(&plan, &UiMsg::RequestPrjImport)
        .ok_or_else(|| "missing IMPORT RACK target in project modal".to_owned())?;
    let fx_import = update_ui(
        &mut model,
        &mut ui,
        UiMsg::TouchDown(target_center(import_rect)),
    );
    assert!(fx_import.request_prj_import);
    assert!(model.last_prj_report().is_some());

    // Also trigger via direct messages to cover both effects even if modal state changed.
    let fx_exp = send(&mut model, &mut ui, UiMsg::RequestPrjExport);
    assert!(fx_exp.request_prj_export);
    let fx_imp = send(&mut model, &mut ui, UiMsg::RequestPrjImport);
    assert!(fx_imp.request_prj_import);
    let plan = render_plan(&model, &ui);
    assert_plan_geometry(&plan, "project_modal_after_import_export");

    // Empty project list safe no-ops.
    model.dispatch(Command::SetProjectBrowserEntries {
        root_dir: "/empty".to_owned(),
        entries: Vec::new(),
    });
    let _ = send(&mut model, &mut ui, UiMsg::ProjectOpenSelected);
    let _ = send(&mut model, &mut ui, UiMsg::ProjectDeleteSelected);
    let _ = send(&mut model, &mut ui, UiMsg::ProjectSelectCursor(3));

    // Right-side render subview card action + close paths.
    let _ = send(&mut model, &mut ui, UiMsg::OpenProjectPopup);
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::SetUtilityStorageSubView(UtilityStorageSubView::OfflineRender),
    );
    tap_via_plan(
        &mut model,
        &mut ui,
        &UiMsg::CloseProjectPopup,
        "project_close_touch",
    )?;
    assert!(!ui.project_popup_open);
    let _ = send(&mut model, &mut ui, UiMsg::OpenProjectPopup);
    let _ = send(&mut model, &mut ui, UiMsg::NavigateBack);
    assert!(!ui.project_popup_open);
    Ok(())
}

#[test]
fn popup_sidechain_strip_param_confirm_copy_lifecycle() -> Result<(), String> {
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    let _ = send(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::TrackView));

    // Sidechain source popup: open -> select off + tracks -> close/back.
    let _ = send(&mut model, &mut ui, UiMsg::OpenSidechainPopup);
    assert!(ui.sidechain_popup_open);
    let plan = render_plan(&model, &ui);
    assert_plan_geometry(&plan, "sidechain_popup");
    assert!(plan_has_text(&plan, "SIDECHAIN SOURCE"));
    for idx in [0u8, 4, 16, 255] {
        let _ = send(&mut model, &mut ui, UiMsg::OpenSidechainPopup);
        let _ = send(&mut model, &mut ui, UiMsg::SelectSidechainSource(idx));
        assert!(!ui.sidechain_popup_open);
        let expected = if idx == 0 {
            None
        } else {
            Some((0u8, (idx - 1).min(15)))
        };
        assert_eq!(model.track(R0, T0).sidechain_source, expected);
    }
    let _ = send(&mut model, &mut ui, UiMsg::OpenSidechainPopup);
    tap_via_plan(
        &mut model,
        &mut ui,
        &UiMsg::CloseSidechainPopup,
        "sidechain_close_touch",
    )?;
    assert!(!ui.sidechain_popup_open);
    let _ = send(&mut model, &mut ui, UiMsg::OpenSidechainPopup);
    let _ = send(&mut model, &mut ui, UiMsg::NavigateBack);
    assert!(!ui.sidechain_popup_open);

    // Touch strip parameter popup: open -> select all 8 + clamp -> close/back.
    let _ = send(&mut model, &mut ui, UiMsg::OpenStripParamPopup);
    assert!(ui.strip_param_popup_open);
    let plan = render_plan(&model, &ui);
    assert_plan_geometry(&plan, "strip_param_popup");
    for idx in 0..9u8 {
        let _ = send(&mut model, &mut ui, UiMsg::OpenStripParamPopup);
        let _ = send(&mut model, &mut ui, UiMsg::SelectStripParam(idx));
        assert_eq!(ui.strip_param_idx, idx.min(7));
        assert!(!ui.strip_param_popup_open);
    }
    let _ = send(&mut model, &mut ui, UiMsg::OpenStripParamPopup);
    tap_via_plan(
        &mut model,
        &mut ui,
        &UiMsg::CloseStripParamPopup,
        "strip_close_touch",
    )?;
    assert!(!ui.strip_param_popup_open);
    let _ = send(&mut model, &mut ui, UiMsg::OpenStripParamPopup);
    let _ = send(&mut model, &mut ui, UiMsg::NavigateBack);
    assert!(!ui.strip_param_popup_open);

    // Confirm dialog: every kind confirm + cancel + back dismiss.
    for kind in ConfirmDialogKind::ALL {
        let _ = send(&mut model, &mut ui, UiMsg::OpenConfirmDialog(kind));
        assert_eq!(ui.confirm_dialog, Some(kind));
        let plan = render_plan(&model, &ui);
        assert_plan_geometry(&plan, &format!("confirm_{kind:?}"));
        assert!(plan_has_text(&plan, kind.title()));
        let _ = send(&mut model, &mut ui, UiMsg::CancelConfirmDialog);
        assert!(ui.confirm_dialog.is_none());
        assert!(ui.toast_message.is_none());

        let _ = send(&mut model, &mut ui, UiMsg::OpenConfirmDialog(kind));
        let _ = send(&mut model, &mut ui, UiMsg::AcceptConfirmDialog);
        assert!(ui.confirm_dialog.is_none());
        let expected_toast = match kind {
            ConfirmDialogKind::DeleteTrack => "TRACK DELETED",
            ConfirmDialogKind::DeleteRack => "RACK DELETED",
            ConfirmDialogKind::DeleteProject => "PROJECT DELETED",
            ConfirmDialogKind::DiscardSample => "SAMPLE DISCARDED",
        };
        assert_eq!(ui.toast_message.as_deref(), Some(expected_toast));
        assert_eq!(ui.toast_kind, 2);
        let _ = send(&mut model, &mut ui, UiMsg::DismissToast);
        assert!(ui.toast_message.is_none());
        assert_eq!(ui.toast_kind, 0);
    }
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::OpenConfirmDialog(ConfirmDialogKind::DeleteTrack),
    );
    tap_via_plan(
        &mut model,
        &mut ui,
        &UiMsg::AcceptConfirmDialog,
        "confirm_accept_touch",
    )?;
    assert!(ui.confirm_dialog.is_none());
    assert_eq!(ui.toast_message.as_deref(), Some("TRACK DELETED"));
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::OpenConfirmDialog(ConfirmDialogKind::DiscardSample),
    );
    let _ = send(&mut model, &mut ui, UiMsg::NavigateBack);
    assert!(ui.confirm_dialog.is_none());

    // Toast API covers all kind clamps and both clear paths.
    for (kind, msg) in [(0u8, "T0"), (1, "T1"), (2, "T2"), (3, "T3"), (9, "T9")] {
        let _ = send(&mut model, &mut ui, UiMsg::ShowToast(msg.to_owned(), kind));
        assert_eq!(ui.toast_message.as_deref(), Some(msg));
        assert_eq!(ui.toast_kind, kind.min(3));
    }
    let _ = send(&mut model, &mut ui, UiMsg::ClearToast);
    assert!(ui.toast_message.is_none());
    let _ = send(&mut model, &mut ui, UiMsg::ShowToast("TMP".to_owned(), 1));
    let _ = send(&mut model, &mut ui, UiMsg::DismissToast);
    assert!(ui.toast_message.is_none());

    // Copy Track / Copy Rack popup.
    model.dispatch(Command::SetTrackSample {
        rack: R0,
        track: T0,
        sample_id: Some("src_kick.wav".to_owned()),
    });
    model.dispatch(Command::TrackVolume {
        rack: R0,
        track: T0,
        volume: 0.75,
    });
    model.dispatch(Command::SetPatternSwing {
        rack: R0,
        track: T0,
        pattern: 0,
        swing_pct: Some(62),
    });
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::OpenCopyPopup(CopyTargetKind::Track),
    );
    assert_eq!(ui.copy_popup, Some(CopyTargetKind::Track));
    let plan = render_plan(&model, &ui);
    assert_plan_geometry(&plan, "copy_track_popup");
    assert!(plan_has_text(&plan, "COPY TO TRACK"));
    let _ = send(&mut model, &mut ui, UiMsg::SelectCopyDestination(3));
    assert!(ui.copy_popup.is_none());
    assert_eq!(ui.toast_message.as_deref(), Some("COPIED TO T04"));
    assert_eq!(
        model.track(R0, TrackId::from_const(3)).sample_id.as_deref(),
        Some("src_kick.wav")
    );
    assert_f32_close(
        model.track(R0, TrackId::from_const(3)).volume,
        0.75,
        "copy track volume",
    );
    assert_eq!(
        model
            .track(R0, TrackId::from_const(3))
            .pattern_or_default(0)
            .swing_pct,
        Some(62)
    );
    // Out-of-range destination clamps to T16.
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::OpenCopyPopup(CopyTargetKind::Track),
    );
    let _ = send(&mut model, &mut ui, UiMsg::SelectCopyDestination(255));
    assert_eq!(ui.toast_message.as_deref(), Some("COPIED TO T16"));
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::OpenCopyPopup(CopyTargetKind::Track),
    );
    tap_via_plan(
        &mut model,
        &mut ui,
        &UiMsg::CloseCopyPopup,
        "copy_track_close_touch",
    )?;
    assert!(ui.copy_popup.is_none());

    model.dispatch(Command::SetRackName {
        rack: R0,
        name: "SRC RACK".to_owned(),
    });
    model.dispatch(Command::RackVolume {
        rack: R0,
        volume: 0.6,
    });
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::OpenCopyPopup(CopyTargetKind::Rack),
    );
    let plan = render_plan(&model, &ui);
    assert_plan_geometry(&plan, "copy_rack_popup");
    assert!(plan_has_text(&plan, "COPY TO RACK"));
    let _ = send(&mut model, &mut ui, UiMsg::SelectCopyDestination(5));
    assert_eq!(ui.toast_message.as_deref(), Some("COPIED TO R06"));
    assert_eq!(model.rack(RackId::from_const(5)).name, "SRC RACK");
    assert_f32_close(
        model.rack(RackId::from_const(5)).volume,
        0.6,
        "copy rack vol",
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::OpenCopyPopup(CopyTargetKind::Rack),
    );
    let _ = send(&mut model, &mut ui, UiMsg::SelectCopyDestination(255));
    assert_eq!(ui.toast_message.as_deref(), Some("COPIED TO R16"));
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::OpenCopyPopup(CopyTargetKind::Rack),
    );
    let _ = send(&mut model, &mut ui, UiMsg::NavigateBack);
    assert!(ui.copy_popup.is_none());
    Ok(())
}

#[test]
fn popup_track_type_all_five_kinds_and_plugin_slot_bookkeeping() -> Result<(), String> {
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    let _ = send(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::TrackView));

    // Pre-assign a plugin in slot 1 to prove non-CLAP kinds remove it while CLAP kind keeps/adds.
    model.dispatch(Command::AssignFxSlot {
        target: FxSlotTarget::Track {
            rack: R0,
            track: T0,
            slot: 1,
        },
        descriptor: FxDescriptorId::new(FxDescriptorId::PLUGIN_ID_BASE),
    });

    let labels = ["SAMPLE", "THRU", "MIDI", "AS-1", "CLAP INSTRUMENT"];
    for (kind, label) in labels.iter().enumerate() {
        let _ = send(&mut model, &mut ui, UiMsg::OpenTrackTypePopup);
        assert!(ui.track_type_popup_open);
        let plan = render_plan(&model, &ui);
        assert_plan_geometry(&plan, &format!("track_type_popup_{kind}"));
        assert!(plan_has_text(&plan, "TRACK TYPE"));
        let _ = send(&mut model, &mut ui, UiMsg::SelectTrackType(kind as u8));
        assert!(!ui.track_type_popup_open);
        let midi = model.track(R0, T0).midi_track;
        match kind {
            0 => {
                assert!(!midi.is_midi_track);
                assert!(!midi.as1_mode);
                assert_eq!(model.track(R0, T0).output_route, OutputRoute::Main);
                assert!(model
                    .track(R0, T0)
                    .fx_slots
                    .iter()
                    .all(|s| !s.descriptor.is_some_and(|d| d.is_plugin())));
            }
            1 => {
                assert!(!midi.is_midi_track);
                assert!(!midi.as1_mode);
                assert_eq!(model.track(R0, T0).output_route, OutputRoute::Cue);
            }
            2 => {
                assert!(midi.is_midi_track);
                assert!(!midi.as1_mode);
                assert_eq!(model.track(R0, T0).output_route, OutputRoute::Main);
            }
            3 => {
                assert!(midi.is_midi_track);
                assert!(midi.as1_mode);
            }
            _ => {
                assert!(!midi.is_midi_track);
                assert!(!midi.as1_mode);
                assert!(model.track(R0, T0).fx_slots[0]
                    .descriptor
                    .is_some_and(|d| d.is_plugin()));
            }
        }
        assert_eq!(
            ui.toast_message.as_deref(),
            Some(format!("TRACK TYPE: {label}").as_str())
        );
        assert_eq!(ui.toast_kind, 1);
    }
    // Clamp out-of-range index to CLAP INSTRUMENT.
    let _ = send(&mut model, &mut ui, UiMsg::OpenTrackTypePopup);
    let _ = send(&mut model, &mut ui, UiMsg::SelectTrackType(255));
    assert!(model.track(R0, T0).fx_slots[0]
        .descriptor
        .is_some_and(|d| d.is_plugin()));
    let _ = send(&mut model, &mut ui, UiMsg::OpenTrackTypePopup);
    tap_via_plan(
        &mut model,
        &mut ui,
        &UiMsg::CloseTrackTypePopup,
        "track_type_close_touch",
    )?;
    assert!(!ui.track_type_popup_open);
    let _ = send(&mut model, &mut ui, UiMsg::OpenTrackTypePopup);
    let _ = send(&mut model, &mut ui, UiMsg::NavigateBack);
    assert!(!ui.track_type_popup_open);
    Ok(())
}

#[test]
fn popup_slice_grid_all_counts_transient_and_motion_param_lifecycle() -> Result<(), String> {
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    model.dispatch(Command::WaveEditLoadBuffer {
        rack: R0,
        track: T0,
        total_frames: 88_200,
    });
    let _ = send(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Sampling));

    let counts = [4u8, 8, 16, 32, 64];
    for (idx, expected_count) in counts.iter().enumerate() {
        let _ = send(&mut model, &mut ui, UiMsg::OpenSliceGridPopup);
        assert!(ui.slice_grid_popup_open);
        let plan = render_plan(&model, &ui);
        assert_plan_geometry(&plan, &format!("slice_grid_popup_{idx}"));
        assert!(plan_has_text(&plan, "SLICE GRID"));
        let _ = send(&mut model, &mut ui, UiMsg::SelectSliceGridCount(idx as u8));
        assert!(!ui.slice_grid_popup_open);
        assert_eq!(ui.wave_slice_count, *expected_count);
        assert_eq!(ui.wave_slice_mode, WaveSliceMode::Grid);
        assert_eq!(
            model.wave_edit().slice_markers.len(),
            usize::from(*expected_count)
        );
        assert_eq!(
            ui.toast_message.as_deref(),
            Some(format!("SLICES: {expected_count}").as_str())
        );
    }
    // Transient mode.
    let _ = send(&mut model, &mut ui, UiMsg::OpenSliceGridPopup);
    let _ = send(&mut model, &mut ui, UiMsg::SelectSliceGridCount(5));
    assert_eq!(ui.wave_slice_mode, WaveSliceMode::Transient);
    assert_eq!(ui.toast_message.as_deref(), Some("SLICES: TRANSIENT"));
    let _ = send(&mut model, &mut ui, UiMsg::OpenSliceGridPopup);
    let _ = send(&mut model, &mut ui, UiMsg::SelectSliceGridCount(255));
    assert_eq!(ui.wave_slice_mode, WaveSliceMode::Transient);
    let _ = send(&mut model, &mut ui, UiMsg::OpenSliceGridPopup);
    tap_via_plan(
        &mut model,
        &mut ui,
        &UiMsg::CloseSliceGridPopup,
        "slice_grid_close_touch",
    )?;
    assert!(!ui.slice_grid_popup_open);
    let _ = send(&mut model, &mut ui, UiMsg::OpenSliceGridPopup);
    let _ = send(&mut model, &mut ui, UiMsg::NavigateBack);
    assert!(!ui.slice_grid_popup_open);

    // Motion Add Param popup: all 8 lanes.
    let _ = send(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Sequencer));
    let labels = [
        "LEVEL",
        "PAN",
        "PITCH",
        "CUTOFF",
        "RESONANCE",
        "AMP DECAY",
        "SEND A",
        "SEND B",
    ];
    for (idx, label) in labels.iter().enumerate() {
        let _ = send(&mut model, &mut ui, UiMsg::OpenMotionParamPopup);
        assert!(ui.motion_param_popup_open);
        let plan = render_plan(&model, &ui);
        assert_plan_geometry(&plan, &format!("motion_param_popup_{idx}"));
        assert!(plan_has_text(&plan, "ADD MOTION PARAMETER"));
        let _ = send(&mut model, &mut ui, UiMsg::AddMotionParam(idx as u8));
        assert!(!ui.motion_param_popup_open);
        let lane = (idx as u8).min(5);
        assert_eq!(ui.seq_motion_lane, lane);
        assert!(
            model.track(R0, T0).pattern_or_default(0).motion_enabled[usize::from(lane)],
            "motion lane {lane} not enabled"
        );
        assert_eq!(
            ui.toast_message.as_deref(),
            Some(format!("MOTION PARAM: {label}").as_str())
        );
    }
    let _ = send(&mut model, &mut ui, UiMsg::OpenMotionParamPopup);
    let _ = send(&mut model, &mut ui, UiMsg::AddMotionParam(255));
    assert_eq!(ui.seq_motion_lane, 5);
    let _ = send(&mut model, &mut ui, UiMsg::OpenMotionParamPopup);
    tap_via_plan(
        &mut model,
        &mut ui,
        &UiMsg::CloseMotionParamPopup,
        "motion_param_close_touch",
    )?;
    assert!(!ui.motion_param_popup_open);
    let _ = send(&mut model, &mut ui, UiMsg::OpenMotionParamPopup);
    let _ = send(&mut model, &mut ui, UiMsg::NavigateBack);
    assert!(!ui.motion_param_popup_open);
    Ok(())
}

#[test]
fn popup_progress_context_sheet_and_power_sheet_lifecycle() -> Result<(), String> {
    let mut model = AppModel::new();
    let mut ui = UiState::new();

    // Progress modal: show clamp -> scrim blocks -> hide -> back dismiss.
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::ShowProgressModal("RENDERING STEMS".to_owned(), 250),
    );
    assert_eq!(ui.progress_modal.as_ref().map(|(_, pct)| *pct), Some(100));
    let plan = render_plan(&model, &ui);
    assert_plan_geometry(&plan, "progress_modal");
    assert!(plan_has_text(&plan, "RENDERING STEMS"));
    assert_eq!(
        plan.hit_test(TouchPoint::new_clamped(400, 240)),
        Some(UiMsg::NoOp)
    );
    let _ = send(&mut model, &mut ui, UiMsg::HideProgressModal);
    assert!(ui.progress_modal.is_none());
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::ShowProgressModal("EXPORTING".to_owned(), 42),
    );
    let _ = send(&mut model, &mut ui, UiMsg::NavigateBack);
    assert!(ui.progress_modal.is_none());
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::ShowProgressModal("PART 1".to_owned(), 10),
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::ShowProgressModal("PART 2".to_owned(), 20),
    );
    assert_eq!(
        ui.progress_modal.as_ref().map(|(t, _)| t.as_str()),
        Some("PART 2")
    );
    let _ = send(&mut model, &mut ui, UiMsg::HideProgressModal);

    // Context sheet: open -> select/step/push/execute every action -> close/back.
    let _ = send(&mut model, &mut ui, UiMsg::OpenContextSheet);
    assert!(model.context_sheet().open);
    let plan = render_plan(&model, &ui);
    assert_plan_geometry(&plan, "context_sheet");
    assert!(plan_has_text(&plan, "CONTEXT ACTIONS"));
    let _ = send(&mut model, &mut ui, UiMsg::SelectContextAction(4));
    assert_eq!(model.context_sheet().selected, 4);
    let _ = send(&mut model, &mut ui, UiMsg::SelectorStep(-2));
    assert_eq!(model.context_sheet().selected, 2);
    let _ = send(&mut model, &mut ui, UiMsg::SelectorStep(100));
    assert_eq!(model.context_sheet().selected, 5);
    let _ = send(&mut model, &mut ui, UiMsg::SelectorStep(-100));
    assert_eq!(model.context_sheet().selected, 0);
    let _ = send(&mut model, &mut ui, UiMsg::SelectorStep(0));
    assert_eq!(model.context_sheet().selected, 0);

    // SelectorPush executes current context action (CopyTrack).
    model.set_track_sample_id(R0, T0, Some("ctx_src.wav".to_owned()));
    let _ = send(&mut model, &mut ui, UiMsg::OpenContextSheet);
    assert!(model.context_sheet().open);
    let _ = send(&mut model, &mut ui, UiMsg::SelectorPush);
    assert!(model.context_sheet().clipboard_track.is_some());
    let _ = send(&mut model, &mut ui, UiMsg::CloseContextSheet);
    assert!(!model.context_sheet().open);

    // Execute all ContextActions explicitly.
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::ExecuteContextAction(ContextAction::CopyTrack),
    );
    assert!(model.context_sheet().clipboard_track.is_some());
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::SelectTrack(TrackId::from_const(2)),
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::ExecuteContextAction(ContextAction::PasteTrack),
    );
    assert_eq!(
        model.track(R0, TrackId::from_const(2)).sample_id.as_deref(),
        Some("ctx_src.wav")
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::ExecuteContextAction(ContextAction::ClearTrack),
    );
    assert!(model.track(R0, TrackId::from_const(2)).sample_id.is_none());
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::ExecuteContextAction(ContextAction::DuplicateRack),
    );
    assert_eq!(model.rack(RackId::from_const(1)).name, model.rack(R0).name);
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::ExecuteContextAction(ContextAction::ClearPattern),
    );
    assert_eq!(
        model.track(R0, TrackId::from_const(2)).pattern_length,
        DEFAULT_PATTERN_LENGTH
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::ExecuteContextAction(ContextAction::AssignProphet6),
    );
    assert_eq!(
        model.prophet6().owner,
        Prophet6Owner::Track(R0, TrackId::from_const(2))
    );

    // Undo / Redo / GlobalPanic via UiMsg and context sheet actions.
    let _ = send(&mut model, &mut ui, UiMsg::GlobalUndo);
    let _ = send(&mut model, &mut ui, UiMsg::GlobalRedo);
    let fx_panic = send(&mut model, &mut ui, UiMsg::GlobalPanic);
    assert!(fx_panic.request_panic);
    assert_eq!(model.panic_epoch(), 1);

    let _ = send(&mut model, &mut ui, UiMsg::OpenContextSheet);
    tap_via_plan(
        &mut model,
        &mut ui,
        &UiMsg::CloseContextSheet,
        "context_close_touch",
    )?;
    assert!(!model.context_sheet().open);
    let _ = send(&mut model, &mut ui, UiMsg::OpenContextSheet);
    let _ = send(&mut model, &mut ui, UiMsg::NavigateBack);
    assert!(!model.context_sheet().open);

    // Power sheet: open -> cancel / return menu / safe off -> back dismiss.
    let _ = send(&mut model, &mut ui, UiMsg::OpenPowerSheet);
    assert!(model.power_sheet().visible);
    let plan = render_plan(&model, &ui);
    assert_plan_geometry(&plan, "power_sheet");
    assert!(plan_has_text(&plan, "SP16:LIVE POWER & EXIT"));
    let _ = send(&mut model, &mut ui, UiMsg::PowerCancel);
    assert!(!model.power_sheet().visible);

    let _ = send(&mut model, &mut ui, UiMsg::OpenPowerSheet);
    let fx_menu = send(&mut model, &mut ui, UiMsg::PowerReturnToBootmenu);
    assert_eq!(fx_menu.write_next_target, Some("menu"));
    assert!(fx_menu.save_config);
    assert!(!model.power_sheet().visible);
    assert_eq!(
        model.snapshot().pending_exit,
        Some(sp16_model::ExitRequest::ReturnToBootmenu)
    );

    let _ = send(&mut model, &mut ui, UiMsg::OpenPowerSheet);
    let fx_off = send(&mut model, &mut ui, UiMsg::PowerSafeOff);
    assert_eq!(fx_off.write_next_target, Some("poweroff"));
    assert!(fx_off.save_config);
    assert_eq!(
        model.snapshot().pending_exit,
        Some(sp16_model::ExitRequest::SafePowerOff)
    );

    let _ = send(&mut model, &mut ui, UiMsg::OpenPowerSheet);
    tap_via_plan(
        &mut model,
        &mut ui,
        &UiMsg::PowerCancel,
        "power_cancel_touch",
    )?;
    assert!(!model.power_sheet().visible);
    let _ = send(&mut model, &mut ui, UiMsg::OpenPowerSheet);
    let _ = send(&mut model, &mut ui, UiMsg::NavigateBack);
    assert!(!model.power_sheet().visible);
    Ok(())
}

// ===========================================================================
// 3. Sampling screen & Wave Editor live/edit states -> RenderPlan geometry
// ===========================================================================

fn assert_sampling_state(model: &AppModel, ui: &UiState, label: &str) -> RenderPlan {
    let snap = model.snapshot();
    let tel = TelemetrySnapshot::from_snapshot(&snap);
    let plan = view_ui(&snap, &tel, ui);
    assert_plan_geometry(&plan, label);
    assert_eq!(plan.active_screen, ScreenId::Sampling, "{label}: screen");
    assert!(
        plan_has_text(&plan, "SAMPLING"),
        "{label}: missing rail title"
    );
    plan
}

#[test]
fn sampling_live_recording_and_wave_edit_all_substates_render_valid_geometry() -> Result<(), String>
{
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    let r2 = RackId::from_const(2);
    let t4 = TrackId::from_const(4);
    let pcm: Vec<f32> = (0..512).map(|i| ((i as f32) * 0.09).sin() * 0.8).collect();
    let peaks = WaveEditState::compute_waveform_peaks(&pcm, 128);
    assert!(!peaks.is_empty());
    model.dispatch(Command::WaveEditLoadBuffer {
        rack: r2,
        track: t4,
        total_frames: 44_100,
    });
    model.dispatch(Command::WaveEditSetWaveformPeaks(peaks.clone()));
    model.dispatch(Command::WaveEditSetLoop {
        start: 4_410,
        end: 22_050,
    });
    let _ = send(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Sampling));
    assert_eq!(model.active_screen(), ScreenId::Sampling);

    // --- Live recording view: source, thresholds, limiter, armed, recording, monitor ---
    let plan = assert_sampling_state(&model, &ui, "sampling_idle_source");
    assert!(plan_has_text(&plan, "R03·T05"));
    assert!(plan_has_text(&plan, "LINE IN · L/R STEREO"));
    assert!(plan_has_text(&plan, "REC: OFF"));

    // Source select transitions via focus + record arm.
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::SelectMiniRack(RackId::from_const(5)),
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::SelectTrack(TrackId::from_const(7)),
    );
    model.dispatch(Command::WaveEditLoadBuffer {
        rack: RackId::from_const(5),
        track: TrackId::from_const(7),
        total_frames: 33_000,
    });
    let plan = assert_sampling_state(&model, &ui, "sampling_source_reselected");
    assert!(plan_has_text(&plan, "R06·T08"));

    // Cycle every threshold gain (-24 -> -12 -> -6 -> -48 -> -36 -> -24) and quantize bars.
    let mut thresholds = Vec::new();
    for _ in 0..6 {
        let _ = send(&mut model, &mut ui, UiMsg::WaveEditCycleThreshold);
        thresholds.push(ui.wave_threshold_db);
        let p = assert_sampling_state(&model, &ui, "sampling_threshold");
        assert!(plan_has_text(
            &p,
            &format!("THR {}dB", ui.wave_threshold_db)
        ));
        assert!(plan_has_text(&p, "SOFT LIMITER"));
    }
    assert_eq!(thresholds, vec![-12, -6, -48, -36, -24, -12]);

    let mut qbars = Vec::new();
    for _ in 0..5 {
        let _ = send(&mut model, &mut ui, UiMsg::WaveEditCycleQuantize);
        qbars.push(ui.wave_quantize_bars);
        let p = assert_sampling_state(&model, &ui, "sampling_quantize");
        if ui.wave_quantize_bars == 0 {
            assert!(plan_has_text(&p, "LEN FREE"));
        } else {
            assert!(plan_has_text(
                &p,
                &format!("LEN {}B", ui.wave_quantize_bars)
            ));
        }
    }
    assert_eq!(qbars, vec![2, 4, 8, 0, 1]);

    let _ = send(&mut model, &mut ui, UiMsg::WaveEditToggleOverdub);
    assert!(ui.wave_overdub);
    let _ = send(&mut model, &mut ui, UiMsg::WaveEditToggleOverdub);
    assert!(!ui.wave_overdub);

    // Resample armed via real touch + record on/off + stop record clears both flags.
    tap_via_plan(
        &mut model,
        &mut ui,
        &UiMsg::WaveEditToggleResample,
        "sampling_arm_resample_touch",
    )?;
    assert!(model.wave_edit().resample_armed);
    let plan = assert_sampling_state(&model, &ui, "sampling_resample_armed");
    assert!(plan_has_text(&plan, "RESAMPLE: ON"));

    tap_via_plan(
        &mut model,
        &mut ui,
        &UiMsg::WaveEditToggleRecord,
        "sampling_record_start_touch",
    )?;
    assert!(model.wave_edit().recording);
    // Live monitor telemetry drives full meter segments.
    let snap = model.snapshot();
    let mut tel = TelemetrySnapshot::from_snapshot(&snap);
    tel.fx_visual.input_level = 0.95;
    tel.master_vu = 90;
    tel.master_vu_r = 85;
    let live_plan = view_ui(&snap, &tel, &ui);
    assert_plan_geometry(&live_plan, "sampling_recording_live_meter");
    assert!(plan_has_text(&live_plan, "REC: ON"));
    assert!(plan_has_text(&live_plan, "IN"));
    assert!(plan_has_text(&live_plan, "LIVE"));
    assert!(plan_has_text(&live_plan, "RESAMPLE: ON"));
    // Low-level monitor telemetry also renders cleanly.
    tel.fx_visual.input_level = 0.0;
    tel.master_vu = 0;
    let idle_meter_plan = view_ui(&snap, &tel, &ui);
    assert_plan_geometry(&idle_meter_plan, "sampling_recording_low_meter");

    let _ = send(&mut model, &mut ui, UiMsg::WaveEditStopRecord);
    assert!(!model.wave_edit().recording);
    assert!(!model.wave_edit().resample_armed);
    let plan = assert_sampling_state(&model, &ui, "sampling_stopped");
    assert!(plan_has_text(&plan, "REC: OFF"));
    let _ = send(&mut model, &mut ui, UiMsg::WaveEditToggleRecord);
    assert!(model.wave_edit().recording);
    let _ = send(&mut model, &mut ui, UiMsg::WaveEditToggleRecord);
    assert!(!model.wave_edit().recording);
    let _ = send(&mut model, &mut ui, UiMsg::WaveEditToggleResample);
    assert!(model.wave_edit().resample_armed);
    let _ = send(&mut model, &mut ui, UiMsg::WaveEditToggleResample);
    assert!(!model.wave_edit().resample_armed);

    // --- Wave Edit view: markers, trim, normalize, fade, reverse, zero-cross, slice, scale ---
    // Start/end/loop markers + zoom in/out through all 4 levels and clamped boundaries.
    let mut zooms = Vec::new();
    for delta in [-1i8, -1, 1, 1, 1, 1, 1] {
        let _ = send(&mut model, &mut ui, UiMsg::WaveEditZoomStep(delta));
        zooms.push(ui.wave_zoom);
        let p = assert_sampling_state(&model, &ui, "sampling_zoom");
        assert!(plan_has_text(&p, &format!("ZOOM {}X", ui.wave_zoom)));
    }
    assert_eq!(zooms, vec![1, 1, 2, 4, 8, 8, 8]);
    let _ = send(&mut model, &mut ui, UiMsg::WaveEditZoomStep(-100));
    assert_eq!(ui.wave_zoom, 1);

    // Auto trim / normalize / fade / reverse / zero-cross / slice mode / stretch / scale.
    let trim_target = ui.wave_slice_count; // keep variable in scope usage if needed
    let _ = trim_target;
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::WaveEditTrim {
            start: 2_000,
            end: 33_000,
        },
    );
    assert_eq!(model.wave_edit().trim_start, 2_000);
    assert_eq!(model.wave_edit().trim_end, 33_000);
    let plan = assert_sampling_state(&model, &ui, "sampling_trimmed");
    assert!(plan_has_text(&plan, "TRIM 2000..33000"));

    let _ = send(&mut model, &mut ui, UiMsg::WaveEditNormalize);
    assert!(model.wave_edit().normalized);
    let plan = assert_sampling_state(&model, &ui, "sampling_normalized");
    assert!(plan_has_text(&plan, "[NORM]"));

    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::WaveEditFade {
            fade_in_frames: 500,
            fade_out_frames: 750,
        },
    );
    assert_eq!(model.wave_edit().fade_in_frames, 500);
    assert_eq!(model.wave_edit().fade_out_frames, 750);
    let _ = assert_sampling_state(&model, &ui, "sampling_faded");

    let _ = send(&mut model, &mut ui, UiMsg::WaveEditReverse);
    assert!(model.wave_edit().reversed);
    let plan = assert_sampling_state(&model, &ui, "sampling_reversed");
    assert!(plan_has_text(&plan, "[REV]"));

    let was_zc = ui.wave_zero_cross;
    let _ = send(&mut model, &mut ui, UiMsg::WaveEditToggleZeroCross);
    assert_eq!(ui.wave_zero_cross, !was_zc);
    let _ = assert_sampling_state(&model, &ui, "sampling_zero_cross");

    // Slice count stepping in both directions and slice modes cycling.
    let mut slice_counts = Vec::new();
    for _ in 0..7 {
        let _ = send(&mut model, &mut ui, UiMsg::WaveEditSliceCountStep(1));
        slice_counts.push(ui.wave_slice_count);
    }
    assert_eq!(slice_counts, vec![16, 32, 48, 64, 4, 8, 16]);
    let _ = send(&mut model, &mut ui, UiMsg::WaveEditSliceCountStep(-1));
    assert_eq!(ui.wave_slice_count, 8);
    let _ = send(&mut model, &mut ui, UiMsg::WaveEditSliceCountStep(-1));
    assert_eq!(ui.wave_slice_count, 4);

    let mut slice_modes = Vec::new();
    let _ = send(&mut model, &mut ui, UiMsg::WaveEditCycleSliceMode);
    slice_modes.push(ui.wave_slice_mode);
    let _ = send(&mut model, &mut ui, UiMsg::WaveEditCycleSliceMode);
    slice_modes.push(ui.wave_slice_mode);
    let _ = send(&mut model, &mut ui, UiMsg::WaveEditCycleSliceMode);
    slice_modes.push(ui.wave_slice_mode);
    assert_eq!(
        slice_modes,
        vec![
            WaveSliceMode::Transient,
            WaveSliceMode::Manual,
            WaveSliceMode::Grid
        ]
    );
    let plan = assert_sampling_state(&model, &ui, "sampling_slice_mode_grid");
    assert!(plan_has_text(&plan, "EDIT · GRID"));

    for expected in [
        StretchMode::Wsola,
        StretchMode::Pvoc,
        StretchMode::MasterTempo,
        StretchMode::Off,
    ] {
        let _ = send(&mut model, &mut ui, UiMsg::WaveEditCycleStretchMode);
        assert_eq!(model.wave_edit().stretch_mode, expected);
        assert_eq!(
            model
                .track(RackId::from_const(5), TrackId::from_const(7))
                .stretch_mode,
            expected
        );
        let p = assert_sampling_state(&model, &ui, "sampling_stretch");
        assert!(plan_has_text(&p, &format!("STR: {}", expected.label())));
    }

    // Slice generation + save changes commits markers, loop & stretch mode to track.
    let _ = send(&mut model, &mut ui, UiMsg::WaveEditAutoSlice);
    assert!(!model.wave_edit().slice_markers.is_empty());
    let plan = assert_sampling_state(&model, &ui, "sampling_sliced");
    assert!(plan_has_text(&plan, "SLICES:"));

    let _ = send(&mut model, &mut ui, UiMsg::WaveEditCycleStretchMode);
    let expected_stretch = model.wave_edit().stretch_mode;
    tap_via_plan(
        &mut model,
        &mut ui,
        &UiMsg::WaveEditCommit,
        "sampling_save_changes_touch",
    )?;
    assert_eq!(
        model
            .track(RackId::from_const(5), TrackId::from_const(7))
            .slice_markers,
        model.wave_edit().slice_markers
    );
    assert_eq!(
        model
            .track(RackId::from_const(5), TrackId::from_const(7))
            .stretch_mode,
        expected_stretch
    );
    let _ = assert_sampling_state(&model, &ui, "sampling_committed");

    // Scale stepping includes wrap-around at MIN/MAX and explicit WaveEditScale.
    let _ = send(&mut model, &mut ui, UiMsg::WaveEditScale(150));
    assert_eq!(model.wave_edit().scale_pct, 150);
    let _ = send(&mut model, &mut ui, UiMsg::WaveEditScaleStep(25));
    assert_eq!(model.wave_edit().scale_pct, 175);
    let _ = send(&mut model, &mut ui, UiMsg::WaveEditScaleStep(25));
    assert_eq!(model.wave_edit().scale_pct, 200);
    let _ = send(&mut model, &mut ui, UiMsg::WaveEditScaleStep(25));
    assert_eq!(model.wave_edit().scale_pct, 50);
    let _ = send(&mut model, &mut ui, UiMsg::WaveEditScaleStep(-25));
    assert_eq!(model.wave_edit().scale_pct, 25);
    let _ = send(&mut model, &mut ui, UiMsg::WaveEditScaleStep(-25));
    assert_eq!(model.wave_edit().scale_pct, 200);
    let _ = send(&mut model, &mut ui, UiMsg::WaveEditScale(999));
    assert_eq!(model.wave_edit().scale_pct, 400);
    let _ = send(&mut model, &mut ui, UiMsg::WaveEditScale(1));
    assert_eq!(model.wave_edit().scale_pct, 25);
    let _ = assert_sampling_state(&model, &ui, "sampling_scaled");

    // Empty waveform buffer still renders placeholder geometry cleanly.
    let mut empty_model = AppModel::new();
    let mut empty_ui = UiState::new();
    let _ = send(
        &mut empty_model,
        &mut empty_ui,
        UiMsg::NavScreen(ScreenId::Sampling),
    );
    let empty_plan = assert_sampling_state(&empty_model, &empty_ui, "sampling_empty_buffer");
    assert!(plan_has_text(
        &empty_plan,
        "TAP [REC] TO CAPTURE OR LOAD SAMPLE"
    ));
    assert!(empty_plan
        .drag_targets
        .iter()
        .any(|d| d.kind == DragKind::WaveStartHandle));
    assert!(empty_plan
        .drag_targets
        .iter()
        .any(|d| d.kind == DragKind::WaveEndHandle));
    Ok(())
}

// ===========================================================================
// 4. Touch gestures: faders, XY pad, EQ nodes, wave markers, encoder, nav stack
// ===========================================================================

#[test]
fn gestures_faders_xy_pad_eq_nodes_wave_markers_encoder_and_nav_stack() -> Result<(), String> {
    // --- Faders: Track / Rack / all 3 GlobalBuses ---
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    let _ = send(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Mixer));
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::SetMixerViewMode(MixerViewMode::Split),
    );
    let track_before = model.track(R0, T0).volume;
    drag_target_plan(
        &mut model,
        &mut ui,
        DragKind::TrackFader {
            rack: R0,
            track: T0,
        },
        (0.5, 0.15),
        (0.5, 0.85),
        "gesture_track_fader",
    )?;
    assert!(
        (model.track(R0, T0).volume - track_before).abs() > 0.05,
        "TrackFader drag did not change track volume"
    );

    let rack_before = model.rack(R0).volume;
    drag_target_plan(
        &mut model,
        &mut ui,
        DragKind::RackFader(R0),
        (0.5, 0.15),
        (0.5, 0.85),
        "gesture_rack_fader",
    )?;
    assert!(
        (model.rack(R0).volume - rack_before).abs() > 0.05,
        "RackFader drag did not change rack volume"
    );

    let bus_cases = [
        (GlobalBusId::SendA, model.send_a_vol()),
        (GlobalBusId::SendB, model.send_b_vol()),
        (GlobalBusId::Master, model.master_vol()),
    ];
    for (bus, before) in bus_cases {
        drag_target_plan(
            &mut model,
            &mut ui,
            DragKind::GlobalBusFader(bus),
            (0.5, 0.15),
            (0.5, 0.75),
            &format!("gesture_bus_{bus:?}"),
        )?;
        let after = match bus {
            GlobalBusId::SendA => model.send_a_vol(),
            GlobalBusId::SendB => model.send_b_vol(),
            GlobalBusId::Master => model.master_vol(),
        };
        assert_ne!(
            after, before,
            "{bus:?} fader drag did not change bus volume"
        );
    }

    // Short fader tap (<4 px deadzone) selects without jumping volume.
    let before_tap = model.track(R0, T0).volume;
    let dead_plan = render_plan(&model, &ui);
    let dead_dt = dead_plan
        .drag_targets
        .iter()
        .find(|d| {
            d.kind
                == DragKind::TrackFader {
                    rack: R0,
                    track: T0,
                }
        })
        .copied()
        .ok_or_else(|| "missing TrackFader for deadzone test".to_owned())?;
    let dead_pt = target_center(dead_dt.rect);
    let _ = send(&mut model, &mut ui, UiMsg::TouchDown(dead_pt));
    let _ = send(&mut model, &mut ui, UiMsg::TouchUp(dead_pt));
    assert_f32_close(
        model.track(R0, T0).volume,
        before_tap,
        "track fader deadzone",
    );

    // --- XY FX pad drag + mode/target/toggle state coverage ---
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    let _ = send(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::FxBuses));
    let _ = send(&mut model, &mut ui, UiMsg::OpenXyFx);
    let plan = render_plan(&model, &ui);
    assert_plan_geometry(&plan, "gesture_xyfx_plan");
    let pad = plan
        .drag_targets
        .iter()
        .find(|d| d.kind == DragKind::XyFxPad)
        .copied()
        .ok_or_else(|| "missing XyFxPad drag target".to_owned())?;
    let x0 = pad.rect.x + (pad.rect.w as i16 / 5);
    let y0 = pad.rect.y + (pad.rect.h as i16 / 5);
    let x1 = pad.rect.x + ((pad.rect.w as i16 * 4) / 5);
    let y1 = pad.rect.y + ((pad.rect.h as i16 * 3) / 4);
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::TouchDown(TouchPoint::new_clamped(x0 as u16, y0 as u16)),
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::TouchMove(TouchPoint::new_clamped(x1 as u16, y1 as u16)),
    );
    assert!(model.xy_fx().touch);
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::TouchUp(TouchPoint::new_clamped(x1 as u16, y1 as u16)),
    );
    assert!(!model.xy_fx().touch);
    assert!((model.xy_fx().x - 0.8).abs() < 0.01, "xy pad drag x");
    assert!((model.xy_fx().y - 0.75).abs() < 0.01, "xy pad drag y");

    let before_mode = model.xy_fx().mode;
    let _ = send(&mut model, &mut ui, UiMsg::CycleXyFxMode);
    assert_ne!(model.xy_fx().mode, before_mode);
    let _ = send(&mut model, &mut ui, UiMsg::CycleXyFxTarget);
    assert_eq!(model.xy_fx().target, XyFxTarget::SendA);
    let _ = send(&mut model, &mut ui, UiMsg::SetXyFxMode(XyFxMode::Delay));
    assert_eq!(model.xy_fx().mode, XyFxMode::Delay);
    let _ = send(&mut model, &mut ui, UiMsg::SetXyFxMix(0.5));
    assert_f32_close(model.xy_fx().mix, 0.5, "xy mix");
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::SetXyFxToggle {
            hold: Some(true),
            latch: Some(false),
            strip_enabled: Some(true),
            bypass: Some(false),
            reverse: Some(true),
            limiter: Some(false),
        },
    );
    assert!(model.xy_fx().hold && model.xy_fx().strip_enabled && model.xy_fx().reverse);
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::SetXyFxTarget(XyFxTarget::Master),
    );
    let _ = send(&mut model, &mut ui, UiMsg::SetXyFxAdvanced(true));
    assert!(ui.xy_fx_advanced);
    assert_plan_geometry(&render_plan(&model, &ui), "xyfx_advanced");
    let _ = send(&mut model, &mut ui, UiMsg::SetXyFxAdvanced(false));
    let _ = send(&mut model, &mut ui, UiMsg::SetXyFxActive(false));
    assert!(!ui.xy_fx_open);
    let _ = send(&mut model, &mut ui, UiMsg::SetXyFxOpen(true));
    assert!(ui.xy_fx_open);
    let _ = send(&mut model, &mut ui, UiMsg::SetXyFxView(false));
    assert!(!ui.xy_fx_open);
    let _ = send(&mut model, &mut ui, UiMsg::SetXyFxScreen(true));
    assert!(ui.xy_fx_screen);
    let _ = send(&mut model, &mut ui, UiMsg::ToggleXyFx);
    assert!(!ui.xy_fx_open);
    let _ = send(&mut model, &mut ui, UiMsg::ShowXyFx);
    assert!(ui.xy_fx_open);
    let _ = send(&mut model, &mut ui, UiMsg::OpenXyFxScreen);
    assert!(ui.xy_fx_screen);
    let _ = send(&mut model, &mut ui, UiMsg::NavXyFx);
    assert!(ui.xy_fx_open);
    let _ = send(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::FxBuses));
    assert!(
        !ui.xy_fx_open,
        "NavScreen(FxBuses) must clear XY FX overlay"
    );

    // --- EQ Bode node drag on StudioEq ---
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    let eq_target = FxSlotTarget::Track {
        rack: R0,
        track: T0,
        slot: 0,
    };
    model.dispatch(Command::AssignFxSlot {
        target: eq_target,
        descriptor: FxDescriptorId::STUDIO_EQ,
    });
    let _ = send(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::TrackView));
    let _ = send(&mut model, &mut ui, UiMsg::SelectTrackFxSlot(0));
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::SelectTrackChainNode(TrackChainNode::Fx1),
    );
    let plan = render_plan(&model, &ui);
    assert_plan_geometry(&plan, "gesture_eq_plan");
    let eq = plan
        .drag_targets
        .iter()
        .find(|d| d.kind == DragKind::EqBodeGraph)
        .copied()
        .ok_or_else(|| "missing EqBodeGraph drag target".to_owned())?;
    let before_params = model.fx_slot(eq_target).map_or([0.5; 6], |s| s.params);
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::TouchDown(TouchPoint::new_clamped(
            (eq.rect.x + (eq.rect.w as i16 / 4)) as u16,
            (eq.rect.y + (eq.rect.h as i16 / 4)) as u16,
        )),
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::TouchMove(TouchPoint::new_clamped(
            (eq.rect.x + ((eq.rect.w as i16 * 3) / 4)) as u16,
            (eq.rect.y + ((eq.rect.h as i16 * 3) / 4)) as u16,
        )),
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::TouchUp(TouchPoint::new_clamped(
            (eq.rect.x + ((eq.rect.w as i16 * 3) / 4)) as u16,
            (eq.rect.y + ((eq.rect.h as i16 * 3) / 4)) as u16,
        )),
    );
    let after_params = model.fx_slot(eq_target).map_or([0.5; 6], |s| s.params);
    assert_ne!(
        before_params, after_params,
        "EQ Bode drag must update StudioEq band parameters"
    );

    // --- Wave Start / Loop / End marker drags on Sampling ---
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    model.dispatch(Command::WaveEditLoadBuffer {
        rack: R0,
        track: T0,
        total_frames: 44_100,
    });
    model.dispatch(Command::WaveEditSetLoop {
        start: 4_410,
        end: 33_075,
    });
    let _ = send(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Sampling));
    let plan = render_plan(&model, &ui);
    assert_plan_geometry(&plan, "gesture_wave_plan");

    let end_dt = plan
        .drag_targets
        .iter()
        .find(|d| d.kind == DragKind::WaveEndHandle)
        .copied()
        .ok_or_else(|| "missing WaveEndHandle".to_owned())?;
    let end_before = model.wave_edit().trim_end;
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::TouchDown(target_center(end_dt.rect)),
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::TouchMove(TouchPoint::new_clamped(
            (end_dt.rect.x.saturating_sub(120)).max(0) as u16,
            (end_dt.rect.y + 40) as u16,
        )),
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::TouchUp(TouchPoint::new_clamped(
            (end_dt.rect.x.saturating_sub(120)).max(0) as u16,
            (end_dt.rect.y + 40) as u16,
        )),
    );
    assert!(
        model.wave_edit().trim_end < end_before,
        "WaveEndHandle drag must pull trim_end back"
    );

    // Reset trim buffer to keep the S and E handle hitboxes well separated.
    model.dispatch(Command::WaveEditLoadBuffer {
        rack: R0,
        track: T0,
        total_frames: 44_100,
    });
    model.dispatch(Command::WaveEditSetLoop {
        start: 4_410,
        end: 33_075,
    });
    let plan = render_plan(&model, &ui);
    let start_dt = plan
        .drag_targets
        .iter()
        .find(|d| d.kind == DragKind::WaveStartHandle)
        .copied()
        .ok_or_else(|| "missing WaveStartHandle".to_owned())?;
    let start_rebefore = model.wave_edit().trim_start;
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::TouchDown(target_center(start_dt.rect)),
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::TouchMove(TouchPoint::new_clamped(
            (start_dt.rect.x + 220).clamp(0, 799) as u16,
            (start_dt.rect.y + 40) as u16,
        )),
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::TouchUp(TouchPoint::new_clamped(
            (start_dt.rect.x + 220).clamp(0, 799) as u16,
            (start_dt.rect.y + 40) as u16,
        )),
    );
    assert!(
        model.wave_edit().trim_start > start_rebefore,
        "WaveStartHandle drag must advance trim_start"
    );

    let loop_dt = plan
        .drag_targets
        .iter()
        .find(|d| d.kind == DragKind::WaveLoopHandle)
        .copied()
        .ok_or_else(|| "missing WaveLoopHandle".to_owned())?;
    let loop_before = model.wave_edit().loop_start;
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::TouchDown(target_center(loop_dt.rect)),
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::TouchMove(TouchPoint::new_clamped(
            (loop_dt.rect.x + 260).clamp(0, 799) as u16,
            (loop_dt.rect.y + 40) as u16,
        )),
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::TouchUp(TouchPoint::new_clamped(
            (loop_dt.rect.x + 260).clamp(0, 799) as u16,
            (loop_dt.rect.y + 40) as u16,
        )),
    );
    assert_ne!(
        model.wave_edit().loop_start,
        loop_before,
        "WaveLoopHandle drag must move loop start"
    );
    assert_eq!(
        model.rack(R0).tracks[0].loop_start,
        model.wave_edit().loop_start
    );

    // --- Encoder footer touch (K1..K6 hit targets + SHIFT+TAP reset + SurfaceAction) ---
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    let _ = send(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Home));
    for col in 0..6u8 {
        let plan = render_plan(&model, &ui);
        let rect = find_target_rect(&plan, &UiMsg::TapKnobCol(col))
            .ok_or_else(|| format!("missing footer TapKnobCol({col})"))?;
        let pt = target_center(rect);
        assert_eq!(plan.hit_test(pt), Some(UiMsg::TapKnobCol(col)));
        let before = model.knobs()[usize::from(col)].value;
        let _ = send(&mut model, &mut ui, UiMsg::TurnKnob { col, delta: 1 });
        let _ = send(&mut model, &mut ui, UiMsg::SetShift(true));
        let _ = send(&mut model, &mut ui, UiMsg::TouchDown(pt));
        let _ = send(&mut model, &mut ui, UiMsg::SetShift(false));
        let def = model.knobs()[usize::from(col)].default_value;
        assert_eq!(
            model.knobs()[usize::from(col)].value,
            def,
            "encoder touch K{} reset",
            col + 1
        );
        let _ = before;
    }
    let knob1_before = model.knobs()[1].value;
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::Surface(SurfaceAction::AdjustParam {
            target: sp16_core::SoundTarget::Master,
            param_id: 1,
            delta: 8,
        }),
    );
    assert_eq!(model.knobs()[1].value, knob1_before + 8);
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::Surface(SurfaceAction::ResetBoundParam(1)),
    );
    assert_eq!(model.knobs()[1].value, model.knobs()[1].default_value);
    assert!(!model.shift_held());

    // --- Back / Home navigation stack + header touch nav ---
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    let _ = send(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Home));
    assert_eq!(model.active_screen(), ScreenId::Home);
    let plan = render_plan(&model, &ui);
    assert_plan_geometry(&plan, "nav_home_plan");
    let mixer_target = find_target_rect(&plan, &UiMsg::NavScreen(ScreenId::Mixer))
        .ok_or_else(|| "missing header MIXER nav target".to_owned())?;
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::TouchDown(target_center(mixer_target)),
    );
    assert_eq!(model.active_screen(), ScreenId::Mixer);
    assert_eq!(model.previous_screen(), ScreenId::Home);

    let _ = send(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::FxBuses));
    assert_eq!(model.active_screen(), ScreenId::FxBuses);
    assert_eq!(model.previous_screen(), ScreenId::Mixer);
    let _ = send(&mut model, &mut ui, UiMsg::NavigateBack);
    assert_eq!(model.active_screen(), ScreenId::Mixer);
    let _ = send(&mut model, &mut ui, UiMsg::NavigateBack);
    assert_eq!(model.active_screen(), ScreenId::Home);
    let _ = send(&mut model, &mut ui, UiMsg::NavigateBack);
    assert_eq!(model.active_screen(), ScreenId::Home);

    // PerfStrip home mode BACK returns to Tracks4x4 before leaving Home.
    let _ = send(&mut model, &mut ui, UiMsg::OpenTouchStripScreen);
    assert_eq!(ui.home_mode, HomeViewMode::PerfStrip);
    let _ = send(&mut model, &mut ui, UiMsg::NavigateBack);
    assert_eq!(ui.home_mode, HomeViewMode::Tracks4x4);
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::SetHomeViewMode(HomeViewMode::Racks4x4),
    );
    let _ = send(&mut model, &mut ui, UiMsg::NavigateBack);
    assert_eq!(ui.home_mode, HomeViewMode::Tracks4x4);
    // Toggle/Set rack layer view helpers.
    let _ = send(&mut model, &mut ui, UiMsg::ToggleRackLayerView);
    assert!(model.rack_layer_view());
    assert_eq!(ui.home_mode, HomeViewMode::Racks4x4);
    let _ = send(&mut model, &mut ui, UiMsg::SetRackLayerView(false));
    assert!(!model.rack_layer_view());
    assert_eq!(ui.home_mode, HomeViewMode::Tracks4x4);

    Ok(())
}

// ===========================================================================
// 5. Additional behavioral coverage: platform settings, TouchStrip, render,
//    preset application, sequencer, arranger and SurfaceAction dispatch
// ===========================================================================

#[test]
fn platform_settings_touchstrip_xyfx_render_and_preset_coverage() -> Result<(), String> {
    let mut model = AppModel::new();
    let mut ui = UiState::new();

    // Persistent config messages all emit save_config and mutate PlatformConfig.
    for fx in [
        send(&mut model, &mut ui, UiMsg::SetBacklight(200)),
        send(&mut model, &mut ui, UiMsg::SetDimmer(3)),
        send(
            &mut model,
            &mut ui,
            UiMsg::SetHeaderTelemetry(sp16_model::HeaderTelemetryMode::Cpu),
        ),
        send(
            &mut model,
            &mut ui,
            UiMsg::SetBufferFrames(sp16_model::AlsaBufferFrames::F256),
        ),
        send(&mut model, &mut ui, UiMsg::SetAnalogLimiter(false)),
        send(&mut model, &mut ui, UiMsg::SetMidiPass(false)),
    ] {
        assert!(fx.save_config);
    }
    assert_eq!(model.config().backlight_level, 5);
    assert_eq!(model.config().led_dimmer, 3);
    assert_eq!(
        model.config().header_telemetry,
        sp16_model::HeaderTelemetryMode::Cpu
    );
    assert_eq!(
        model.config().buffer_frames,
        sp16_model::AlsaBufferFrames::F256
    );
    assert!(!model.config().analog_limiter);
    assert!(!model.config().midi_pass);
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::SetHeaderTelemetry(sp16_model::HeaderTelemetryMode::Dsp),
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::SetHeaderTelemetry(sp16_model::HeaderTelemetryMode::Off),
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::SetBufferFrames(sp16_model::AlsaBufferFrames::F128),
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::SetBufferFrames(sp16_model::AlsaBufferFrames::F64),
    );
    let _ = send(&mut model, &mut ui, UiMsg::SetAnalogLimiter(true));
    let _ = send(&mut model, &mut ui, UiMsg::SetMidiPass(true));

    // Mixer level and solo/mute / volume / pan / send / route dispatch.
    let _ = send(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Mixer));
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::SetMixerViewMode(MixerViewMode::Racks),
    );
    assert_eq!(model.mixer_level(), MixerLevel::Racks1To16);
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::SetMixerViewMode(MixerViewMode::Tracks),
    );
    assert_eq!(
        model.mixer_level(),
        MixerLevel::RackTracks(model.focus().focused_rack)
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::SetMixerLevel(MixerLevel::Racks1To16),
    );
    assert_eq!(model.mixer_level(), MixerLevel::Racks1To16);
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::SetMixerLevel(MixerLevel::RackTracks(R0)),
    );
    let _ = send(&mut model, &mut ui, UiMsg::ToggleSendAPost);
    let _ = send(&mut model, &mut ui, UiMsg::ToggleSendBPost);
    assert!(!ui.send_a_post && !ui.send_b_post);
    let _ = send(&mut model, &mut ui, UiMsg::ToggleRackMute(R0));
    let _ = send(&mut model, &mut ui, UiMsg::ToggleRackMute(R0));
    assert!(!model.rack(R0).mute);
    let _ = send(&mut model, &mut ui, UiMsg::ToggleRackSolo(R0));
    let _ = send(&mut model, &mut ui, UiMsg::ToggleRackSolo(R0));
    assert!(!model.rack(R0).solo);
    let _ = send(&mut model, &mut ui, UiMsg::ToggleTrackMute(T0));
    let _ = send(&mut model, &mut ui, UiMsg::ToggleTrackMute(T0));
    assert!(!model.track(R0, T0).mute);
    let _ = send(&mut model, &mut ui, UiMsg::ToggleTrackSolo(T0));
    let _ = send(&mut model, &mut ui, UiMsg::ClearMixerSoloMute);
    assert!(!model.track(R0, T0).solo);
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::AdjustRackVolume {
            rack: R0,
            delta_pct: 25,
        },
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::SetRackVolume {
            rack: R0,
            volume: 9.0,
        },
    );
    assert_f32_close(model.rack(R0).volume, MAX_VOLUME, "rack vol max");
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::SetRackVolume {
            rack: R0,
            volume: -9.0,
        },
    );
    assert_f32_close(model.rack(R0).volume, MIN_VOLUME, "rack vol min");
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::SetRackVolume {
            rack: R0,
            volume: 1.0,
        },
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::AdjustTrackVolume {
            track: T0,
            delta_pct: 50,
        },
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::SetTrackVolume {
            rack: R0,
            track: T0,
            volume: 2.0,
        },
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::SetTrackVolume {
            rack: R0,
            track: T0,
            volume: 1.0,
        },
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::AdjustTrackPan {
            track: T0,
            delta: 0.5,
        },
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::AdjustTrackPan {
            track: T0,
            delta: -0.5,
        },
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::AdjustTrackSendA {
            track: T0,
            delta: 0.25,
        },
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::AdjustTrackSendA {
            track: T0,
            delta: -0.25,
        },
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::AdjustTrackSendB {
            track: T0,
            delta: 0.25,
        },
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::AdjustTrackSendB {
            track: T0,
            delta: -0.25,
        },
    );
    let route_before = model.track(R0, T0).output_route;
    let _ = send(&mut model, &mut ui, UiMsg::CycleTrackOutputRoute(T0));
    assert_ne!(model.track(R0, T0).output_route, route_before);
    let _ = send(&mut model, &mut ui, UiMsg::ToggleArmMuteLatch);
    assert!(model.arm_mute_latch().armed);
    let _ = send(&mut model, &mut ui, UiMsg::ToggleArmMuteLatch);
    assert!(!model.arm_mute_latch().armed);
    let _ = send(&mut model, &mut ui, UiMsg::ToggleArmMuteLatch);
    let _ = send(&mut model, &mut ui, UiMsg::ArmMuteCancel);
    assert!(!model.arm_mute_latch().armed);
    let _ = send(&mut model, &mut ui, UiMsg::ToggleArmMuteLatch);
    let _ = send(&mut model, &mut ui, UiMsg::ArmMuteCommit);
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::SelectMiniRack(RackId::from_const(3)),
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::SelectTrack(TrackId::from_const(3)),
    );
    let _ = send(&mut model, &mut ui, UiMsg::SetRackLayerView(true));
    let _ = send(&mut model, &mut ui, UiMsg::TapMatrixCell(2));
    let _ = send(&mut model, &mut ui, UiMsg::SetRackLayerView(false));
    let _ = send(&mut model, &mut ui, UiMsg::TapMatrixCell(2));
    assert_eq!(model.focus().selected_track, TrackId::from_const(2));

    // Touch Strip performance screen: all modes, hold, position clamp, 8 targets, drag.
    let _ = send(&mut model, &mut ui, UiMsg::OpenTouchStripScreen);
    assert_eq!(ui.home_mode, HomeViewMode::PerfStrip);
    for mode in TouchStripMode::ALL {
        let _ = send(&mut model, &mut ui, UiMsg::SetTouchStripMode(mode));
        assert_eq!(model.touch_strip().mode, mode);
        let plan = render_plan(&model, &ui);
        assert_plan_geometry(&plan, &format!("touch_strip_{mode:?}"));
        assert!(plan_has_text(&plan, mode.label()));
    }
    let _ = send(&mut model, &mut ui, UiMsg::ToggleTouchStripHold);
    assert!(model.touch_strip().hold);
    let _ = send(&mut model, &mut ui, UiMsg::SetTouchStripPosition(0.85));
    assert_f32_close(model.touch_strip().position, 0.85, "touchstrip pos");
    let _ = send(&mut model, &mut ui, UiMsg::SetTouchStripPosition(9.0));
    assert_f32_close(model.touch_strip().position, 1.0, "touchstrip clamp");
    for slot in 0..9u8 {
        let _ = send(
            &mut model,
            &mut ui,
            UiMsg::ToggleTouchStripTargetEnabled(slot),
        );
        let _ = send(&mut model, &mut ui, UiMsg::CycleTouchStripTargetDest(slot));
    }
    let plan = render_plan(&model, &ui);
    assert_plan_geometry(&plan, "touch_strip_targets");
    let strip = plan
        .drag_targets
        .iter()
        .find(|d| d.kind == DragKind::TouchStripBar)
        .copied()
        .ok_or_else(|| "missing TouchStripBar drag target".to_owned())?;
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::TouchDown(TouchPoint::new_clamped(
            strip.rect.x as u16 + 20,
            strip.rect.y as u16 + 20,
        )),
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::TouchMove(TouchPoint::new_clamped(
            strip.rect.x as u16 + (strip.rect.w / 2),
            strip.rect.y as u16 + 20,
        )),
    );
    // Non-held release recenters Pitch; held release stays at dragged position.
    let _ = send(&mut model, &mut ui, UiMsg::ToggleTouchStripHold);
    assert!(!model.touch_strip().hold);
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::TouchUp(TouchPoint::new_clamped(
            strip.rect.x as u16 + (strip.rect.w / 2),
            strip.rect.y as u16 + 20,
        )),
    );
    assert_f32_close(
        model.touch_strip().position,
        0.5,
        "touchstrip pitch release",
    );

    // Offline render config cycling/clamping + effects.
    let _ = send(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Utility));
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::SelectUtilityTab(UtilityTab::StorageUsb),
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::SetUtilityStorageSubView(UtilityStorageSubView::OfflineRender),
    );
    let depth0 = model.offline_render().bit_depth;
    let _ = send(&mut model, &mut ui, UiMsg::RenderCycleBitDepth);
    assert_ne!(model.offline_render().bit_depth, depth0);
    let _ = send(&mut model, &mut ui, UiMsg::RenderCycleBitDepth);
    let _ = send(&mut model, &mut ui, UiMsg::RenderCycleBitDepth);
    assert_eq!(model.offline_render().bit_depth, depth0);
    assert!(matches!(
        depth0,
        RenderBitDepth::Pcm16 | RenderBitDepth::Pcm24 | RenderBitDepth::Float32
    ));
    let mode0 = model.offline_render().mode;
    let _ = send(&mut model, &mut ui, UiMsg::RenderCycleMode);
    let _ = send(&mut model, &mut ui, UiMsg::RenderCycleMode);
    let _ = send(&mut model, &mut ui, UiMsg::RenderCycleMode);
    assert_eq!(model.offline_render().mode, mode0);
    assert!(matches!(
        mode0,
        RenderMode::MasterMix | RenderMode::RackStems | RenderMode::TrackStems
    ));
    let tail0 = model.offline_render().tail_mode;
    let _ = send(&mut model, &mut ui, UiMsg::RenderCycleTailMode);
    let _ = send(&mut model, &mut ui, UiMsg::RenderCycleTailMode);
    let _ = send(&mut model, &mut ui, UiMsg::RenderCycleTailMode);
    assert_eq!(model.offline_render().tail_mode, tail0);
    assert!(matches!(
        tail0,
        RenderTailMode::CutAtEnd | RenderTailMode::LeaveTail { .. } | RenderTailMode::WrapAround
    ));
    let norm0 = model.offline_render().normalize;
    let _ = send(&mut model, &mut ui, UiMsg::RenderToggleNormalize);
    assert_eq!(model.offline_render().normalize, !norm0);
    let _ = send(&mut model, &mut ui, UiMsg::RenderAdjustEndBar(10));
    assert!(model.offline_render().end_bar >= model.offline_render().start_bar);
    let _ = send(&mut model, &mut ui, UiMsg::RenderAdjustEndBar(-10_000));
    assert_eq!(
        model.offline_render().end_bar,
        model.offline_render().start_bar
    );
    let fx_render = send(&mut model, &mut ui, UiMsg::StartOfflineRender);
    assert!(fx_render.request_offline_render);
    assert!(model.offline_render().active);
    let fx_clap = send(&mut model, &mut ui, UiMsg::RescanClapPlugins);
    assert!(fx_clap.request_clap_rescan);
    let fx_ping = send(&mut model, &mut ui, UiMsg::RunProphet6PingCal);
    assert!(fx_ping.request_prophet6_ping_cal);
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::RunProphet6Calibration {
            lag_samples: 36,
            signed_corr: -0.97,
            polarity_ok: true,
        },
    );
    assert!(model.prophet6().calibration.calibrated);
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::Prophet6Claim(Prophet6Owner::Master),
    );
    let _ = send(&mut model, &mut ui, UiMsg::Prophet6ToggleBypass);
    assert!(model.prophet6().bypassed);
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::Prophet6AdjustParam { index: 0, delta: 4 },
    );
    let _ = send(&mut model, &mut ui, UiMsg::Prophet6Release);
    assert_eq!(model.prophet6().owner, Prophet6Owner::None);

    // Apply a real FxPreset directly (including params sanitization).
    let target = FxSlotTarget::Track {
        rack: R0,
        track: T0,
        slot: 0,
    };
    model.dispatch(Command::ApplyFxPreset {
        target,
        preset: FxPreset::new(
            "CUSTOM",
            "USER",
            FxDescriptorId::STUDIO_COMP,
            [0.1, 0.2, 0.3, 0.4, 0.5, 0.6],
        ),
    });
    assert_eq!(
        model.track(R0, T0).fx_slots[0].descriptor,
        Some(FxDescriptorId::STUDIO_COMP)
    );
    assert_plan_geometry(&render_plan(&model, &ui), "utility_storage_offline_render");
    Ok(())
}

#[test]
fn track_source_modulation_and_fx_param_messages_coverage() {
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    let _ = send(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::TrackView));

    // SRC playback messages.
    let stretch0 = model.track(R0, T0).stretch_mode;
    let _ = send(&mut model, &mut ui, UiMsg::CycleTrackStretchMode);
    assert_ne!(model.track(R0, T0).stretch_mode, stretch0);
    let _ = send(&mut model, &mut ui, UiMsg::CycleTrackStretchMode);
    let _ = send(&mut model, &mut ui, UiMsg::CycleTrackStretchMode);
    let _ = send(&mut model, &mut ui, UiMsg::CycleTrackStretchMode);
    assert_eq!(model.track(R0, T0).stretch_mode, stretch0);
    let rev0 = model.track(R0, T0).reverse;
    let _ = send(&mut model, &mut ui, UiMsg::ToggleTrackReverse);
    assert_ne!(model.track(R0, T0).reverse, rev0);
    let _ = send(&mut model, &mut ui, UiMsg::ToggleTrackReverse);
    assert_eq!(model.track(R0, T0).reverse, rev0);
    let _ = send(&mut model, &mut ui, UiMsg::ToggleTrackLoop);
    assert!(model.track(R0, T0).loop_end > model.track(R0, T0).loop_start);
    let _ = send(&mut model, &mut ui, UiMsg::ToggleTrackLoop);
    assert_eq!(model.track(R0, T0).loop_end, model.track(R0, T0).loop_start);

    // ADSR direct field adjustments + out-of-range field maps to curve.
    for field in 0..7u8 {
        let _ = send(
            &mut model,
            &mut ui,
            UiMsg::AdjustTrackAdsr {
                field,
                delta: 120.0,
            },
        );
        let _ = send(
            &mut model,
            &mut ui,
            UiMsg::AdjustTrackAdsr {
                field,
                delta: -240.0,
            },
        );
    }
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::AdjustTrackAdsr {
            field: 0,
            delta: 100_000.0,
        },
    );
    assert_f32_close(model.track(R0, T0).adsr.attack_ms, 10_000.0, "adsr max");
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::AdjustTrackAdsr {
            field: 3,
            delta: 10.0,
        },
    );
    assert_f32_close(model.track(R0, T0).adsr.sustain, 1.0, "adsr sustain max");
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::AdjustTrackAdsr {
            field: 3,
            delta: -10.0,
        },
    );
    assert_f32_close(model.track(R0, T0).adsr.sustain, 0.0, "adsr sustain min");

    // LFO cyclic controls + clamps.
    let shape0 = model.track(R0, T0).lfo.shape;
    for _ in 0..8 {
        let _ = send(&mut model, &mut ui, UiMsg::CycleLfoShape);
    }
    assert_eq!(model.track(R0, T0).lfo.shape, shape0);
    let mode0 = model.track(R0, T0).lfo.mode;
    for _ in 0..4 {
        let _ = send(&mut model, &mut ui, UiMsg::CycleLfoMode);
    }
    assert_eq!(model.track(R0, T0).lfo.mode, mode0);
    let sync0 = model.track(R0, T0).lfo.sync;
    let _ = send(&mut model, &mut ui, UiMsg::ToggleLfoSync);
    assert_ne!(model.track(R0, T0).lfo.sync, sync0);
    let dest0 = model.track(R0, T0).lfo.dest;
    for _ in 0..10 {
        let _ = send(&mut model, &mut ui, UiMsg::CycleLfoDest);
    }
    assert_eq!(model.track(R0, T0).lfo.dest, dest0);
    let _ = send(&mut model, &mut ui, UiMsg::AdjustLfoRate(1000.0));
    assert_f32_close(model.track(R0, T0).lfo.rate_hz, 40.0, "lfo rate max");
    let _ = send(&mut model, &mut ui, UiMsg::AdjustLfoRate(-1000.0));
    assert_f32_close(model.track(R0, T0).lfo.rate_hz, 0.05, "lfo rate min");
    let _ = send(&mut model, &mut ui, UiMsg::AdjustLfoDepth(10.0));
    assert_f32_close(model.track(R0, T0).lfo.depth, 1.0, "lfo depth max");
    let _ = send(&mut model, &mut ui, UiMsg::AdjustLfoDepth(-10.0));
    assert_f32_close(model.track(R0, T0).lfo.depth, -1.0, "lfo depth min");

    // Mod matrix slots (including out-of-range clamp slot 9 -> 3).
    for slot in [0u8, 1, 2, 3, 9] {
        let _ = send(&mut model, &mut ui, UiMsg::ToggleModSlot(slot));
        let _ = send(&mut model, &mut ui, UiMsg::CycleModSlotSource(slot));
        let _ = send(&mut model, &mut ui, UiMsg::CycleModSlotDest(slot));
        let _ = send(
            &mut model,
            &mut ui,
            UiMsg::AdjustModSlotAmount { slot, delta: 10.0 },
        );
        let _ = send(
            &mut model,
            &mut ui,
            UiMsg::AdjustModSlotAmount { slot, delta: -10.0 },
        );
    }
    assert!(model.track(R0, T0).mod_matrix[3].enabled);
    assert_plan_geometry(&render_plan(&model, &ui), "track_mod_matrix");

    // AdjustFxSlotParam across Track / Rack / SendA / SendB / Master targets.
    let fx_targets = [
        FxSlotTarget::Track {
            rack: R0,
            track: T0,
            slot: 0,
        },
        FxSlotTarget::Rack { rack: R0, slot: 0 },
        FxSlotTarget::SendA { slot: 0 },
        FxSlotTarget::SendB { slot: 0 },
        FxSlotTarget::Master { slot: 0 },
    ];
    for target in fx_targets {
        for param_idx in 0..7u8 {
            let _ = send(
                &mut model,
                &mut ui,
                UiMsg::AdjustFxSlotParam {
                    target,
                    param_idx,
                    delta: 0.25,
                },
            );
            let _ = send(
                &mut model,
                &mut ui,
                UiMsg::AdjustFxSlotParam {
                    target,
                    param_idx,
                    delta: -0.5,
                },
            );
        }
    }
    assert_plan_geometry(&render_plan(&model, &ui), "track_fx_param_adjust");
}

#[test]
fn sequencer_step_plock_euclid_and_arranger_full_dispatch() {
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    let _ = send(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Sequencer));

    // Sequencer page / scope / pattern / hold / length messages.
    for page in 0..6u8 {
        let _ = send(&mut model, &mut ui, UiMsg::SetSequencerPage(page));
    }
    for scope in [
        sp16_model::PatternLaunchScope::All,
        sp16_model::PatternLaunchScope::Rack,
        sp16_model::PatternLaunchScope::Track,
    ] {
        let _ = send(&mut model, &mut ui, UiMsg::SetPatternLaunchScope(scope));
        assert_eq!(model.pattern_launch_scope(), scope);
    }
    let _ = send(&mut model, &mut ui, UiMsg::CyclePatternLaunchScope);
    let _ = send(&mut model, &mut ui, UiMsg::QueuePattern(200));
    let _ = send(&mut model, &mut ui, UiMsg::CommitQueuedPatterns);
    model.dispatch(Command::SetRackActivePattern {
        rack: R0,
        pattern: 0,
    });
    let _ = send(&mut model, &mut ui, UiMsg::SetTrackPatternLength(200));
    assert_eq!(model.track(R0, T0).pattern_length, 64);
    let _ = send(&mut model, &mut ui, UiMsg::SetTrackPatternLength(0));
    assert_eq!(model.track(R0, T0).pattern_length, 1);
    let _ = send(&mut model, &mut ui, UiMsg::AdjustTrackPatternLength(100));
    assert_eq!(model.track(R0, T0).pattern_length, 64);
    let _ = send(&mut model, &mut ui, UiMsg::AdjustTrackPatternLength(-100));
    assert_eq!(model.track(R0, T0).pattern_length, 1);
    let _ = send(&mut model, &mut ui, UiMsg::SetTrackPatternLength(16));
    let _ = send(&mut model, &mut ui, UiMsg::TogglePolymeterBanner);
    let _ = send(&mut model, &mut ui, UiMsg::TogglePolymeterBanner);
    let _ = send(&mut model, &mut ui, UiMsg::SetPatternHold(true));
    let _ = send(&mut model, &mut ui, UiMsg::SetPatternHold(false));

    // Step toggling / selection / kind cycling / condition.
    let _ = send(&mut model, &mut ui, UiMsg::ToggleSeqStep(200));
    assert_eq!(ui.seq_selected_step, 63);
    let _ = send(&mut model, &mut ui, UiMsg::SelectSeqStep(5));
    assert_eq!(ui.seq_selected_step, 5);
    for _ in 0..7 {
        let _ = send(&mut model, &mut ui, UiMsg::CycleSeqStepKind(5));
    }
    let _ = send(&mut model, &mut ui, UiMsg::CycleSeqStepKind(100));
    for _ in 0..10 {
        let _ = send(&mut model, &mut ui, UiMsg::CycleStepCondition(5));
    }

    // Direct step field adjustments + clamps.
    for (msg, check) in [
        (
            UiMsg::AdjustStepVelocity { step: 5, delta: 20 },
            UiMsg::AdjustStepVelocity {
                step: 5,
                delta: -127,
            },
        ),
        (
            UiMsg::AdjustStepProbability { step: 5, delta: 20 },
            UiMsg::AdjustStepProbability {
                step: 5,
                delta: -120,
            },
        ),
        (
            UiMsg::AdjustStepMicroOffset { step: 5, delta: 20 },
            UiMsg::AdjustStepMicroOffset {
                step: 5,
                delta: -120,
            },
        ),
        (
            UiMsg::AdjustStepRatchet { step: 5, delta: 20 },
            UiMsg::AdjustStepRatchet {
                step: 5,
                delta: -120,
            },
        ),
    ] {
        let _ = send(&mut model, &mut ui, msg);
        let _ = send(&mut model, &mut ui, check);
    }
    let step5 = model.track(R0, T0).pattern_or_default(0).steps[5];
    assert_eq!(step5.velocity, 1);
    assert_eq!(step5.probability, 0);
    assert_eq!(step5.micro_offset, -24);
    assert_eq!(step5.ratchet, 1);

    // P-Locks: toggle on/off, set clamped, clear.
    for param in 0..8u8 {
        let _ = send(
            &mut model,
            &mut ui,
            UiMsg::ToggleStepPLock {
                step: 5,
                param_idx: param,
            },
        );
        let _ = send(
            &mut model,
            &mut ui,
            UiMsg::SetStepPLock {
                step: 5,
                param_idx: param,
                value: Some(2.0),
            },
        );
        let _ = send(
            &mut model,
            &mut ui,
            UiMsg::SetStepPLock {
                step: 5,
                param_idx: param,
                value: Some(-1.0),
            },
        );
        let _ = send(
            &mut model,
            &mut ui,
            UiMsg::SetStepPLock {
                step: 5,
                param_idx: param,
                value: None,
            },
        );
    }
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::ToggleStepPLock {
            step: 5,
            param_idx: 0,
        },
    );
    let _ = send(&mut model, &mut ui, UiMsg::ClearStepPLocks(5));

    // Motion lanes + Euclidean generator.
    for lane in 0..8u8 {
        let _ = send(&mut model, &mut ui, UiMsg::SelectMotionLane(lane));
        assert_eq!(ui.seq_motion_lane, lane.min(5));
        let _ = send(&mut model, &mut ui, UiMsg::ToggleMotionLane(lane));
        let _ = send(
            &mut model,
            &mut ui,
            UiMsg::SetMotionLaneStep {
                lane,
                step: 200,
                value: 200,
            },
        );
    }
    assert!(model.track(R0, T0).pattern_or_default(0).motion_lanes[5][63] > 0);
    let _ = send(&mut model, &mut ui, UiMsg::AdjustEuclidPulses(100));
    let _ = send(&mut model, &mut ui, UiMsg::AdjustEuclidPulses(-100));
    let _ = send(&mut model, &mut ui, UiMsg::AdjustEuclidSteps(100));
    assert_eq!(ui.euclid_steps, 64);
    let _ = send(&mut model, &mut ui, UiMsg::AdjustEuclidSteps(-100));
    assert_eq!(ui.euclid_steps, 1);
    let _ = send(&mut model, &mut ui, UiMsg::AdjustEuclidSteps(15));
    let _ = send(&mut model, &mut ui, UiMsg::AdjustEuclidPulses(5));
    let _ = send(&mut model, &mut ui, UiMsg::AdjustEuclidRotation(120));
    let _ = send(&mut model, &mut ui, UiMsg::AdjustEuclidRotation(-120));
    let _ = send(&mut model, &mut ui, UiMsg::ApplyEuclidean);
    assert!(
        model
            .track(R0, T0)
            .pattern_or_default(0)
            .active_step_count()
            > 0
    );
    let _ = send(&mut model, &mut ui, UiMsg::AdjustPatternSwing(100));
    let _ = send(&mut model, &mut ui, UiMsg::AdjustPatternSwing(-100));
    assert_plan_geometry(&render_plan(&model, &ui), "seq_after_messages");
    let _ = send(&mut model, &mut ui, UiMsg::ClearTrackPattern);
    assert_eq!(
        model
            .track(R0, T0)
            .pattern_or_default(0)
            .active_step_count(),
        0
    );

    // Arranger full lifecycle.
    let _ = send(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Arranger));
    assert_plan_geometry(&render_plan(&model, &ui), "arranger_empty");
    for _ in 0..3 {
        let _ = send(&mut model, &mut ui, UiMsg::ArrangerAddSection);
    }
    assert_eq!(model.arranger().sections.len(), 3);
    let _ = send(&mut model, &mut ui, UiMsg::ArrangerSelectSection(1));
    let _ = send(&mut model, &mut ui, UiMsg::ArrangerDuplicateSection(1));
    assert_eq!(model.arranger().sections.len(), 4);
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::ArrangerMoveSection {
            section: 1,
            delta: 1,
        },
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::ArrangerMoveSection {
            section: 1,
            delta: -1,
        },
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::ArrangerMoveSection {
            section: 1,
            delta: 0,
        },
    );
    for rack_idx in 0..16u8 {
        let rack = RackId::clamped(rack_idx);
        let _ = send(
            &mut model,
            &mut ui,
            UiMsg::ArrangerToggleRackMask { section: 1, rack },
        );
        let _ = send(
            &mut model,
            &mut ui,
            UiMsg::ArrangerCycleRackPattern { section: 1, rack },
        );
    }
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::ArrangerSetSectionBars {
            section: 1,
            bars: 200,
        },
    );
    assert_eq!(model.arranger().sections[1].bars, 99);
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::ArrangerAdjustSectionBars {
            section: 1,
            delta: 50,
        },
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::ArrangerAdjustSectionBars {
            section: 1,
            delta: -120,
        },
    );
    assert_eq!(model.arranger().sections[1].bars, 1);
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::ArrangerAdjustTempoOverride {
            section: 1,
            delta_bpm: 100,
        },
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::ArrangerAdjustTempoOverride {
            section: 1,
            delta_bpm: -1000,
        },
    );
    assert_eq!(
        model.arranger().sections[1].tempo_override_x100,
        Some(3_000)
    );
    let _ = send(&mut model, &mut ui, UiMsg::ArrangerClearTempoOverride(1));
    assert_eq!(model.arranger().sections[1].tempo_override_x100, None);
    let _ = send(&mut model, &mut ui, UiMsg::ArrangerTogglePlayingSong);
    assert!(model.arranger().playing_song);
    assert_plan_geometry(&render_plan(&model, &ui), "arranger_populated");
    let _ = send(&mut model, &mut ui, UiMsg::ArrangerRemoveSection(3));
    assert_eq!(model.arranger().sections.len(), 3);
    let _ = send(&mut model, &mut ui, UiMsg::ArrangerRemoveSection(99));
    assert_eq!(model.arranger().sections.len(), 3);
    let _ = send(&mut model, &mut ui, UiMsg::ArrangerDuplicateSection(99));
    let _ = send(&mut model, &mut ui, UiMsg::ArrangerSelectSection(99));
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::ArrangerAdjustSectionBars {
            section: 99,
            delta: 1,
        },
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::ArrangerCycleRackPattern {
            section: 99,
            rack: R0,
        },
    );
    assert_plan_geometry(&render_plan(&model, &ui), "arranger_after_removes");
}

#[test]
fn buses_tabs_midi_storage_touchcal_and_surface_action_dispatch() {
    let mut model = AppModel::new();
    let mut ui = UiState::new();

    // All 8 Buses alias messages + clamped tab index + per-tab rendering.
    let tabs = [
        sp16_ui::BusesTab::Tracks,
        sp16_ui::BusesTab::Racks,
        sp16_ui::BusesTab::GlobalBuses,
        sp16_ui::BusesTab::Outputs,
    ];
    let _ = send(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::FxBuses));
    for tab in tabs {
        for msg in [
            UiMsg::SetBusesTab(tab),
            UiMsg::SetBusesView(tab),
            UiMsg::SetBusesViewMode(tab),
            UiMsg::SetBusesSubTab(tab),
            UiMsg::SetBusesMode(tab),
            UiMsg::SetBusesScreenTab(tab),
            UiMsg::SelectBusesTab(tab),
            UiMsg::SwitchBusesTab(tab),
        ] {
            let _ = send(&mut model, &mut ui, msg);
            assert_eq!(ui.buses_tab, tab);
            assert_eq!(ui.buses_view, tab);
            assert_eq!(ui.buses_subtab, tab);
            assert_eq!(ui.buses_mode, tab);
            assert_eq!(ui.buses_screen_tab, tab);
        }
        let plan = render_plan(&model, &ui);
        assert_plan_geometry(&plan, &format!("buses_tab_{tab:?}"));
    }
    for idx in 0..8usize {
        let _ = send(&mut model, &mut ui, UiMsg::SetBusesTabIndex(idx));
        let expected = match idx % 4 {
            0 => sp16_ui::BusesTab::Tracks,
            1 => sp16_ui::BusesTab::Racks,
            2 => sp16_ui::BusesTab::GlobalBuses,
            _ => sp16_ui::BusesTab::Outputs,
        };
        assert_eq!(ui.buses_tab, expected);
    }

    // Pro DJ Link / MIDI / Stage-Lock configuration messages.
    let midi0 = *model.midi();
    for (msg, fx_check) in [
        (UiMsg::SetProDjLinkEnabled(true), true),
        (UiMsg::SetSyncGuard(false), true),
        (UiMsg::SetStageLock(false), true),
        (UiMsg::SetMidiDinIn(!midi0.din_in), true),
        (UiMsg::SetMidiDinOut(!midi0.din_out), true),
        (UiMsg::SetMidiUsbBIn(!midi0.usb_b_in), true),
        (UiMsg::SetMidiUsbBOut(!midi0.usb_b_out), true),
        (UiMsg::SetMidiClockTx(!midi0.clock_tx), true),
        (UiMsg::SetMidiClockRx(!midi0.clock_rx), true),
        (UiMsg::SetMidiTransportTx(!midi0.transport_tx), true),
        (UiMsg::SetMidiTransportRx(!midi0.transport_rx), true),
    ] {
        let fx = send(&mut model, &mut ui, msg);
        assert_eq!(fx.save_config, fx_check);
    }
    assert!(model.pro_dj_link().enabled);
    assert!(!model.pro_dj_link().sync_guard);
    assert_eq!(model.midi().din_in, !midi0.din_in);
    assert_eq!(model.midi().din_out, !midi0.din_out);
    assert_eq!(model.midi().usb_b_in, !midi0.usb_b_in);
    assert_eq!(model.midi().usb_b_out, !midi0.usb_b_out);
    assert_eq!(model.midi().clock_tx, !midi0.clock_tx);
    assert_eq!(model.midi().clock_rx, !midi0.clock_rx);
    assert_eq!(model.midi().transport_tx, !midi0.transport_tx);
    assert_eq!(model.midi().transport_rx, !midi0.transport_rx);

    // Stage-Lock branch for .prj import/export, then unlocked branch.
    let _ = send(&mut model, &mut ui, UiMsg::SetStageLock(true));
    let fx_locked_imp = send(&mut model, &mut ui, UiMsg::RequestPrjImport);
    assert!(!fx_locked_imp.request_prj_import);
    let fx_locked_exp = send(&mut model, &mut ui, UiMsg::RequestPrjExport);
    assert!(!fx_locked_exp.request_prj_export);
    let _ = send(&mut model, &mut ui, UiMsg::SetStageLock(false));
    let fx_imp = send(&mut model, &mut ui, UiMsg::RequestPrjImport);
    assert!(fx_imp.request_prj_import);
    let fx_exp = send(&mut model, &mut ui, UiMsg::RequestPrjExport);
    assert!(fx_exp.request_prj_export);

    // Launch mode and StorageLease lifecycle via UiMsg.
    let launch0 = model.launch_mode();
    let _ = send(&mut model, &mut ui, UiMsg::ToggleLaunchMode);
    assert_ne!(model.launch_mode(), launch0);
    let _ = send(&mut model, &mut ui, UiMsg::ToggleLaunchMode);
    let _ = send(&mut model, &mut ui, UiMsg::StorageLeaseBegin);
    let _ = send(&mut model, &mut ui, UiMsg::StorageLeaseAdvance);
    let _ = send(&mut model, &mut ui, UiMsg::StorageLeaseAdvance);
    let _ = send(&mut model, &mut ui, UiMsg::StorageLeaseAdvance);
    let _ = send(&mut model, &mut ui, UiMsg::StorageLeaseAdvance);
    let _ = send(&mut model, &mut ui, UiMsg::StorageLeaseReturnLive);
    let _ = send(&mut model, &mut ui, UiMsg::StorageLeaseAdvance);
    let _ = send(&mut model, &mut ui, UiMsg::StorageLeaseReturnLive);

    // Touch calibration quick lifecycle: start, first raw sample, abort, reset default.
    let _ = send(&mut model, &mut ui, UiMsg::StartTouchCal);
    assert_eq!(model.active_screen(), ScreenId::TouchCal);
    assert_eq!(model.touch_cal().map(|c| c.step), Some(0));
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::TouchCalRawSample(sp16_core::RawTouchSample::new(920, 90)),
    );
    assert_eq!(model.touch_cal().map(|c| c.step), Some(1));
    let _ = send(&mut model, &mut ui, UiMsg::SaveTouchCal);
    let _ = send(&mut model, &mut ui, UiMsg::AbortTouchCal);
    assert_ne!(model.active_screen(), ScreenId::TouchCal);
    let fx_reset = send(&mut model, &mut ui, UiMsg::ResetTouchCalDefault);
    assert!(fx_reset.save_config);

    // SurfaceAction dispatch across hardware surface buttons.
    let _ = send(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Home));
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::Surface(SurfaceAction::ToggleRackLayer),
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::Surface(SurfaceAction::ToggleSilentTrackMode),
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::Surface(SurfaceAction::TogglePolymeterMode),
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::Surface(SurfaceAction::TogglePolymeterMode),
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::Surface(SurfaceAction::ToggleArmMuteLatch),
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::Surface(SurfaceAction::ToggleMuteMode),
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::Surface(SurfaceAction::ToggleSliceMode),
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::Surface(SurfaceAction::ToggleScaleMode),
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::Surface(SurfaceAction::OpenSliceEditor),
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::Surface(SurfaceAction::OpenScaleEditor),
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::Surface(SurfaceAction::TriggerPad {
            index: 3,
            velocity: 100,
        }),
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::Surface(SurfaceAction::SelectTrack { track: T0 }),
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::Surface(SurfaceAction::SetRack { rack: R0 }),
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::Surface(SurfaceAction::SetPadMode(sp16_core::PadMode::Mute)),
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::Surface(SurfaceAction::SetPadMode(sp16_core::PadMode::TrackTrigger)),
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::Surface(SurfaceAction::SetRackLayer(RackLayer::Sample)),
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::Surface(SurfaceAction::ToggleStep {
            step: sp16_core::StepIdx::clamped(4),
        }),
    );
    for target in [
        sp16_core::SoundTarget::Track {
            rack: R0,
            track: T0,
        },
        sp16_core::SoundTarget::RackBus { rack: R0 },
        sp16_core::SoundTarget::SendBus {
            bus: sp16_core::SendBusId::clamped(0),
        },
        sp16_core::SoundTarget::Master,
    ] {
        let _ = send(
            &mut model,
            &mut ui,
            UiMsg::Surface(SurfaceAction::ToggleMute(target)),
        );
        let _ = send(
            &mut model,
            &mut ui,
            UiMsg::Surface(SurfaceAction::ToggleSolo(target)),
        );
    }
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::Surface(SurfaceAction::TransportToggle),
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::Surface(SurfaceAction::TransportRestart),
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::Surface(SurfaceAction::TransportStop),
    );
    let fx_panic = send(
        &mut model,
        &mut ui,
        UiMsg::Surface(SurfaceAction::GLOBAL_PANIC),
    );
    assert!(fx_panic.request_panic);
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::Surface(SurfaceAction::GLOBAL_UNDO),
    );
    let _ = send(&mut model, &mut ui, UiMsg::Surface(SurfaceAction::Redo));
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::Surface(SurfaceAction::OPEN_CONTEXT_SHEET),
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::Surface(SurfaceAction::ToggleAfsActive),
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::Surface(SurfaceAction::OpenAfsRoutingSheet),
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::Surface(SurfaceAction::ResetBoundParam(0)),
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::Surface(SurfaceAction::NavigateBack),
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::Surface(SurfaceAction::RequestPowerSheet),
    );
    let fx_standby = send(
        &mut model,
        &mut ui,
        UiMsg::Surface(SurfaceAction::RequestStandby),
    );
    assert_eq!(fx_standby.write_next_target, Some("poweroff"));
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::Surface(SurfaceAction::UsbSafeEject),
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::Surface(SurfaceAction::RecordArmToggle),
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::Surface(SurfaceAction::RecordArmToggle),
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::Surface(SurfaceAction::MotionRecordArmToggle),
    );
    let fx_save = send(
        &mut model,
        &mut ui,
        UiMsg::Surface(SurfaceAction::SaveProject),
    );
    assert!(fx_save.request_project_save);
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::Surface(SurfaceAction::StripModulate {
            pos: 128,
            two_finger: false,
        }),
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::Surface(SurfaceAction::CycleStripMode),
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::Surface(SurfaceAction::OpenStripAssignSheet),
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::Surface(SurfaceAction::ToggleStripHold),
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::Surface(SurfaceAction::ResetStripHold),
    );
    let fx_usb = send(
        &mut model,
        &mut ui,
        UiMsg::Surface(SurfaceAction::UsbRescan),
    );
    assert!(fx_usb.request_usb_rescan);
    assert!(fx_usb.request_browser_refresh);
    assert_plan_geometry(&render_plan(&model, &ui), "surface_action_end");
    let _ = send(&mut model, &mut ui, UiMsg::NoOp);
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::TouchMove(TouchPoint::new_clamped(10, 10)),
    );
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::TouchUp(TouchPoint::new_clamped(10, 10)),
    );
}

// ===========================================================================
// 5. PR #25/#26 focused coverage: preset delete/rename, project modal cursor/
//    SaveAs/RenderAudio, Arranger SHIFT+tile cycle, beat sync, confirm dialogs
//    and touch-strip parameter selection.
// ===========================================================================

#[test]
fn pr32_preset_delete_rename_and_project_modal_cursor_saveas_render_nav() -> Result<(), String> {
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    let _ = send(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::TrackView));
    model.dispatch(Command::SetFxPresetsList(vec![
        PresetEntry {
            filename: "warm_bass.preset".to_owned(),
            name: "WARM BASS".to_owned(),
            category: "BASS".to_owned(),
            descriptor: FxDescriptorId::STOCK_FILTER,
            plugin_id: None,
        },
        PresetEntry {
            filename: "wide_delay.preset".to_owned(),
            name: "WIDE DELAY".to_owned(),
            category: "DELAY".to_owned(),
            descriptor: FxDescriptorId::STOCK_DELAY,
            plugin_id: None,
        },
    ]));

    // Preset Browser DELETE sends request_preset_delete for selected entry.
    let _ = send(&mut model, &mut ui, UiMsg::OpenPresetPopup);
    let _ = send(&mut model, &mut ui, UiMsg::SelectPresetIndex(1));
    let fx_del = send(&mut model, &mut ui, UiMsg::DeleteSelectedPreset);
    assert!(fx_del.request_preset_delete);
    assert!(!ui.preset_popup_open);
    assert_eq!(
        ui.toast_message.as_deref(),
        Some("PRESET DELETED: WARM BASS")
    );
    assert_eq!(ui.toast_kind, 1);

    // Deleting with no selected preset warns and keeps modal open.
    let _ = send(&mut model, &mut ui, UiMsg::OpenPresetPopup);
    let _ = send(&mut model, &mut ui, UiMsg::SelectPresetIndex(0));
    let fx_none = send(&mut model, &mut ui, UiMsg::DeleteSelectedPreset);
    assert!(!fx_none.request_preset_delete);
    assert!(ui.preset_popup_open);
    assert_eq!(ui.toast_message.as_deref(), Some("NO PRESET SELECTED"));
    assert_eq!(ui.toast_kind, 2);

    // Rename with no selection warns; with selection opens PresetRename keyboard.
    let _ = send(&mut model, &mut ui, UiMsg::RenameSelectedPreset);
    assert!(!ui.keyboard.open);
    assert_eq!(ui.toast_message.as_deref(), Some("NO PRESET SELECTED"));
    let _ = send(&mut model, &mut ui, UiMsg::SelectPresetIndex(2));
    let _ = send(&mut model, &mut ui, UiMsg::RenameSelectedPreset);
    assert!(ui.keyboard.open);
    assert_eq!(ui.keyboard.target, Some(KeyboardTarget::PresetRename));
    assert_eq!(ui.keyboard.buffer, "WIDE DELAY");
    assert!(!ui.preset_popup_open);
    let rename_plan = render_plan(&model, &ui);
    assert_plan_geometry(&rename_plan, "preset_rename_keyboard");
    let _ = send(&mut model, &mut ui, UiMsg::KeyboardClear);
    for ch in "LEAD PAD".chars() {
        let _ = send(&mut model, &mut ui, UiMsg::KeyboardChar(ch));
    }
    let fx_rename = send(&mut model, &mut ui, UiMsg::KeyboardSubmit);
    assert!(fx_rename.request_preset_rename);
    assert!(!ui.keyboard.open);

    // Rename cancel closes without request_preset_rename.
    let _ = send(&mut model, &mut ui, UiMsg::OpenPresetPopup);
    let _ = send(&mut model, &mut ui, UiMsg::SelectPresetIndex(1));
    let _ = send(&mut model, &mut ui, UiMsg::RenameSelectedPreset);
    assert!(ui.keyboard.open);
    let fx_cancel = send(&mut model, &mut ui, UiMsg::KeyboardCancel);
    assert!(!fx_cancel.request_preset_rename);
    assert!(!ui.keyboard.open);

    // Project modal: entry list, prev/next cursor navigation via plan targets.
    let entries = vec![
        ProjectBrowserEntry {
            name: "a.sixteen".to_owned(),
            path: "/projects/a.sixteen".to_owned(),
            format: ProjectFormat::SixteenV2,
            modified_unix_ms: 1,
            size_bytes: 100,
        },
        ProjectBrowserEntry {
            name: "b.sixteen".to_owned(),
            path: "/projects/b.sixteen".to_owned(),
            format: ProjectFormat::SixteenV2,
            modified_unix_ms: 2,
            size_bytes: 200,
        },
        ProjectBrowserEntry {
            name: "c.sixteen".to_owned(),
            path: "/projects/c.sixteen".to_owned(),
            format: ProjectFormat::SixteenV2,
            modified_unix_ms: 3,
            size_bytes: 300,
        },
    ];
    model.dispatch(Command::SetProjectBrowserEntries {
        root_dir: "/projects".to_owned(),
        entries,
    });
    tap_via_plan(
        &mut model,
        &mut ui,
        &UiMsg::OpenProjectPopup,
        "pr32_open_project_popup",
    )?;
    assert!(ui.project_popup_open);
    assert_eq!(model.project_browser().cursor, 0);
    // Prev from cursor 0 wraps to index 2.
    tap_via_plan(
        &mut model,
        &mut ui,
        &UiMsg::ProjectSelectCursor(2),
        "pr32_project_cursor_prev_wrap",
    )?;
    assert_eq!(model.project_browser().cursor, 2);
    // Next from cursor 2 wraps to index 0.
    tap_via_plan(
        &mut model,
        &mut ui,
        &UiMsg::ProjectSelectCursor(0),
        "pr32_project_cursor_next_wrap",
    )?;
    assert_eq!(model.project_browser().cursor, 0);
    // Next from cursor 0 advances to index 1.
    tap_via_plan(
        &mut model,
        &mut ui,
        &UiMsg::ProjectSelectCursor(1),
        "pr32_project_cursor_next",
    )?;
    assert_eq!(model.project_browser().cursor, 1);

    // SAVE AS keyboard reachable from modal and commits new project name.
    tap_via_plan(
        &mut model,
        &mut ui,
        &UiMsg::OpenKeyboard(KeyboardTarget::ProjectSaveAs),
        "pr32_project_saveas_touch",
    )?;
    assert!(ui.keyboard.open);
    assert_eq!(ui.keyboard.target, Some(KeyboardTarget::ProjectSaveAs));
    assert!(!ui.project_popup_open);
    let _ = send(&mut model, &mut ui, UiMsg::KeyboardClear);
    for ch in "WAVE9".chars() {
        let _ = send(&mut model, &mut ui, UiMsg::KeyboardChar(ch));
    }
    let fx_save = send(&mut model, &mut ui, UiMsg::KeyboardSubmit);
    assert!(fx_save.request_project_save);
    assert_eq!(model.project_name(), "WAVE9");
    assert_eq!(
        model.project_browser().pending_action,
        Some(ProjectBrowserAction::SaveAs("WAVE9".to_owned()))
    );

    // RENDER AUDIO closes modal and jumps Utility -> Storage -> OfflineRender.
    tap_via_plan(
        &mut model,
        &mut ui,
        &UiMsg::OpenProjectPopup,
        "pr32_open_project_popup_render",
    )?;
    tap_via_plan(
        &mut model,
        &mut ui,
        &UiMsg::ProjectRenderAudio,
        "pr32_project_render_audio_touch",
    )?;
    assert!(!ui.project_popup_open);
    assert_eq!(
        ui.utility_storage_view,
        UtilityStorageSubView::OfflineRender
    );
    assert_eq!(
        ui.utility_page,
        UtilityPage::from_utility_tab(UtilityTab::StorageUsb)
    );
    assert_eq!(model.active_screen(), ScreenId::Utility);
    assert_eq!(model.utility_tab(), UtilityTab::StorageUsb);
    assert_plan_geometry(&render_plan(&model, &ui), "pr32_offline_render_nav");
    Ok(())
}

#[test]
fn pr32_arranger_shift_tile_cycle_and_toggle_audio_beat_sync() -> Result<(), String> {
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    let _ = send(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Arranger));
    let _ = send(&mut model, &mut ui, UiMsg::ArrangerAddSection);
    assert_eq!(model.arranger().sections.len(), 1);
    let r0 = R0;
    let r1 = RackId::from_const(1);

    // SHIFT+TAP a rack tile cycles its pattern instead of toggling the mask.
    let _ = send(&mut model, &mut ui, UiMsg::SetShift(true));
    assert!(model.shift_held());
    let shift_plan = render_plan(&model, &ui);
    assert!(plan_has_text(
        &shift_plan,
        "SHIFT+TAP TILE TO CYCLE PATTERN"
    ));
    assert_eq!(model.arranger().sections[0].rack_pattern(r0), 0);
    tap_via_plan(
        &mut model,
        &mut ui,
        &UiMsg::ArrangerCycleRackPattern {
            section: 0,
            rack: r0,
        },
        "pr32_arranger_shift_tile_cycle",
    )?;
    assert_eq!(model.arranger().sections[0].rack_pattern(r0), 1);

    // Pattern index wraps from 15 back to 0.
    model.dispatch(Command::ArrangerSetRackPattern {
        section: 0,
        rack: r0,
        pattern: 15,
    });
    let wrap_plan = render_plan(&model, &ui);
    assert_plan_geometry(&wrap_plan, "pr32_arranger_shift_wrap");
    tap_via_plan(
        &mut model,
        &mut ui,
        &UiMsg::ArrangerCycleRackPattern {
            section: 0,
            rack: r0,
        },
        "pr32_arranger_shift_wrap_touch",
    )?;
    assert_eq!(model.arranger().sections[0].rack_pattern(r0), 0);

    // Without SHIFT the tile target toggles the rack mask bit.
    let _ = send(&mut model, &mut ui, UiMsg::SetShift(false));
    assert!(!model.shift_held());
    let plain_plan = render_plan(&model, &ui);
    assert!(plan_has_text(&plain_plan, "TAP TILE TO TOGGLE RACK"));
    assert!(!model.arranger().sections[0].is_rack_enabled(r1));
    tap_via_plan(
        &mut model,
        &mut ui,
        &UiMsg::ArrangerToggleRackMask {
            section: 0,
            rack: r1,
        },
        "pr32_arranger_tile_toggle_mask",
    )?;
    assert!(model.arranger().sections[0].is_rack_enabled(r1));

    // Pro DJ Link audio beat sync toggles and requests config persistence.
    assert!(model.pro_dj_link().audio_beat_sync_enabled);
    let sync_off = send(&mut model, &mut ui, UiMsg::ToggleAudioBeatSync);
    assert!(sync_off.save_config);
    assert!(!model.pro_dj_link().audio_beat_sync_enabled);
    let sync_on = send(&mut model, &mut ui, UiMsg::ToggleAudioBeatSync);
    assert!(sync_on.save_config);
    assert!(model.pro_dj_link().audio_beat_sync_enabled);
    Ok(())
}

#[test]
fn pr32_confirm_dialog_all_actions_and_strip_param_targets() -> Result<(), String> {
    // DELETE TRACK clears the active track pattern + sample slot.
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    model.dispatch(Command::SetTrackSample {
        rack: R0,
        track: T0,
        sample_id: Some("kick.wav".to_owned()),
    });
    model.dispatch(Command::ToggleStep {
        rack: R0,
        track: T0,
        pattern: 0,
        step: 0,
    });
    assert_eq!(model.track(R0, T0).sample_id.as_deref(), Some("kick.wav"));
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::OpenConfirmDialog(ConfirmDialogKind::DeleteTrack),
    );
    tap_via_plan(
        &mut model,
        &mut ui,
        &UiMsg::AcceptConfirmDialog,
        "pr32_confirm_delete_track_accept",
    )?;
    assert!(ui.confirm_dialog.is_none());
    assert_eq!(model.track(R0, T0).sample_id, None);
    assert_eq!(
        model
            .track(R0, T0)
            .pattern_or_default(0)
            .active_step_count(),
        0
    );
    assert_eq!(ui.toast_message.as_deref(), Some("TRACK DELETED"));
    assert_eq!(ui.toast_kind, 2);

    // DELETE RACK mutes the rack and clears every track sample/pattern.
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    model.dispatch(Command::SetTrackSample {
        rack: R0,
        track: T0,
        sample_id: Some("snare.wav".to_owned()),
    });
    model.dispatch(Command::ToggleStep {
        rack: R0,
        track: T0,
        pattern: 0,
        step: 2,
    });
    assert!(!model.rack(R0).mute);
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::OpenConfirmDialog(ConfirmDialogKind::DeleteRack),
    );
    let _ = send(&mut model, &mut ui, UiMsg::AcceptConfirmDialog);
    assert!(model.rack(R0).mute);
    assert_eq!(model.track(R0, T0).sample_id, None);
    assert_eq!(
        model
            .track(R0, T0)
            .pattern_or_default(0)
            .active_step_count(),
        0
    );
    assert_eq!(ui.toast_message.as_deref(), Some("RACK DELETED"));

    // DELETE PROJECT queues a Delete action for the selected project entry.
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    model.dispatch(Command::SetProjectBrowserEntries {
        root_dir: "/projects".to_owned(),
        entries: vec![ProjectBrowserEntry {
            name: "set_a.sixteen".to_owned(),
            path: "/projects/set_a.sixteen".to_owned(),
            format: ProjectFormat::SixteenV2,
            modified_unix_ms: 10,
            size_bytes: 4096,
        }],
    });
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::OpenConfirmDialog(ConfirmDialogKind::DeleteProject),
    );
    let _ = send(&mut model, &mut ui, UiMsg::AcceptConfirmDialog);
    assert_eq!(
        model.project_browser().pending_action,
        Some(ProjectBrowserAction::Delete(
            "/projects/set_a.sixteen".to_owned()
        ))
    );
    assert_eq!(ui.toast_message.as_deref(), Some("PROJECT DELETED"));

    // DISCARD SAMPLE stops recording and disarms resample.
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    model.dispatch(Command::WaveEditStartRecord);
    model.dispatch(Command::WaveEditSetResampleArmed(true));
    assert!(model.wave_edit().recording);
    assert!(model.wave_edit().resample_armed);
    let _ = send(
        &mut model,
        &mut ui,
        UiMsg::OpenConfirmDialog(ConfirmDialogKind::DiscardSample),
    );
    let _ = send(&mut model, &mut ui, UiMsg::AcceptConfirmDialog);
    assert!(!model.wave_edit().recording);
    assert!(!model.wave_edit().resample_armed);
    assert_eq!(ui.toast_message.as_deref(), Some("SAMPLE DISCARDED"));

    // Accept/Cancel without an open dialog are safe no-ops.
    let fx_noop = send(&mut model, &mut ui, UiMsg::AcceptConfirmDialog);
    assert!(!fx_noop.request_panic);
    let _ = send(&mut model, &mut ui, UiMsg::CancelConfirmDialog);

    // SelectStripParam updates the active touch-strip destination + toasts.
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    let dests = [
        ("PAN", sp16_model::LfoDest::Pan),
        ("SEND A", sp16_model::LfoDest::SendA),
        ("SEND B", sp16_model::LfoDest::SendB),
        ("PITCH", sp16_model::LfoDest::Pitch),
        ("CUTOFF", sp16_model::LfoDest::Cutoff),
        ("RESONANCE", sp16_model::LfoDest::Resonance),
        ("AMP DECAY", sp16_model::LfoDest::Volume),
        ("FX MIX", sp16_model::LfoDest::Fx1Param1),
    ];
    for (row, (label, expected_dest)) in dests.iter().enumerate() {
        let _ = send(&mut model, &mut ui, UiMsg::OpenStripParamPopup);
        let _ = send(&mut model, &mut ui, UiMsg::SelectStripParam(row as u8));
        assert_eq!(ui.strip_param_idx, row as u8);
        assert!(!ui.strip_param_popup_open);
        assert_eq!(
            ui.toast_message.as_deref(),
            Some(format!("TOUCH STRIP DEST: {label}").as_str())
        );
        assert_eq!(ui.toast_kind, 1);
        assert!(model
            .touch_strip()
            .user_targets
            .iter()
            .any(|t| t.enabled && t.dest == *expected_dest));
    }
    let _ = send(&mut model, &mut ui, UiMsg::SelectStripParam(99));
    assert_eq!(ui.strip_param_idx, 7);
    assert_eq!(
        ui.toast_message.as_deref(),
        Some("TOUCH STRIP DEST: FX MIX")
    );

    // Popup row touch target dispatches SelectStripParam through the plan.
    let _ = send(&mut model, &mut ui, UiMsg::OpenStripParamPopup);
    assert!(ui.strip_param_popup_open);
    let plan = render_plan(&model, &ui);
    assert_plan_geometry(&plan, "pr32_strip_param_popup");
    assert!(plan_has_text(&plan, "SELECT PARAMETER"));
    tap_via_plan(
        &mut model,
        &mut ui,
        &UiMsg::SelectStripParam(4),
        "pr32_strip_param_row4_touch",
    )?;
    assert_eq!(ui.strip_param_idx, 4);
    assert!(!ui.strip_param_popup_open);
    assert_eq!(
        ui.toast_message.as_deref(),
        Some("TOUCH STRIP DEST: CUTOFF")
    );
    Ok(())
}
