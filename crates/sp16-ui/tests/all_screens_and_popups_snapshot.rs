//! PR #12 Wave 1 — Full UI screen, sub-view, FX visualizer and floating popup snapshot parity suite.
//!
//! Executable, zero-mock, zero-static-source-string verification covering:
//! - Every `ScreenId` (10 surfaces: Home, TrackView, Mixer, FxBuses, Sequencer, Arranger, Sampling,
//!   Utility, SampleBrowser, TouchCal).
//! - Every Mixer mode (`Tracks`, `Racks`, `Split`, `AFS`).
//! - Every `UtilityTab` (all 7 tabs) and `UtilityStorageSubView` (all 3 sub-views).
//! - Every Track sub-view (Playback, AmpEnv, Lfo, Motion, Sequencer, DeviceFx, Sampling).
//! - Every floating popup/overlay with interactive hit-test and dismissal roundtrip.
//! - All 24 FX visualizers rendered on the DeviceFx screen.
//! - Every rendered `RenderPlan` checked for non-empty valid widgets/primitives inside `800x480`,
//!   `>= 44x40` primary hit targets, zero band overlap, zero dev/debug jargon in musician copy,
//!   and safe LED / dimmer bounds.

use sp16_core::{
    RackId, ScreenId, TouchPoint, TrackId, XyFxMode, SPI_DIMMER_MAX, SPI_DIMMER_MIN,
    SPI_LED_RGB_MAX,
};
use sp16_model::{AppModel, BrowserEntry, Command, FxDescriptorId, FxSlotTarget, UtilityTab};
use sp16_ui::msg::ModSubTab;
use sp16_ui::{
    update_ui, view_ui, ConfirmDialogKind, CopyTargetKind, DrawCmd, KeyboardTarget, MixerViewMode,
    RectI16, RenderPlan, TelemetrySnapshot, UiMsg, UiState, UtilityStorageSubView, BODY_H,
    FOOTER_H, HEADER_H, MIN_FONT_PX, MIN_TOUCH_H, MIN_TOUCH_W, SCREEN_H, SCREEN_W,
};

const FORBIDDEN_JARGON: [&str; 9] = [
    "pin 133",
    "no abs",
    "gaintest",
    "todo",
    "fixme",
    "0x",
    "ad7147",
    "32-bin fft",
    "clap 1.2",
];

fn render_plan(model: &AppModel, ui: &UiState) -> RenderPlan {
    let snap = model.snapshot();
    let tel = TelemetrySnapshot::from_snapshot(&snap);
    view_ui(&snap, &tel, ui)
}

fn assert_rect_inside(rect: RectI16, label: &str) {
    assert!(
        !rect.is_empty(),
        "{label}: empty primitive/target rect {rect:?}"
    );
    assert_eq!(
        rect.clamp_to_screen(),
        rect,
        "{label}: rect {rect:?} escaped 800x480"
    );
}

fn assert_text_clean(text: &str, label: &str) {
    let lower = text.to_ascii_lowercase();
    for forbidden in FORBIDDEN_JARGON {
        assert!(
            !lower.contains(forbidden),
            "{label}: forbidden dev jargon '{forbidden}' in musician text {text:?}"
        );
    }
}

fn assert_plan_valid(plan: &RenderPlan, label: &str, expected_screen: Option<ScreenId>) {
    assert_eq!(HEADER_H + BODY_H + FOOTER_H, SCREEN_H);
    assert_eq!(SCREEN_W, 800);
    assert_eq!(SCREEN_H, 480);
    if let Some(expected) = expected_screen {
        assert_eq!(
            plan.active_screen, expected,
            "{label}: unexpected active_screen {:?}",
            plan.active_screen
        );
    }

    assert!(
        !plan.commands.is_empty(),
        "{label}: render plan produced zero draw commands"
    );
    assert!(
        !plan.dirty_rects.is_empty(),
        "{label}: render plan produced zero dirty rects"
    );
    for dirty in &plan.dirty_rects {
        assert_rect_inside(*dirty, &format!("{label} dirty_rect"));
    }

    assert_eq!(
        plan.touch_targets.len(),
        plan.hit_targets.len(),
        "{label}: touch_targets/hit_targets length mismatch"
    );
    assert!(
        !plan.hit_targets.is_empty(),
        "{label}: render plan has zero primary touch targets"
    );
    for (rect, target) in plan.touch_targets.iter().zip(plan.hit_targets.iter()) {
        assert_eq!(*rect, target.rect, "{label}: touch_target mismatch");
        assert_rect_inside(*rect, &format!("{label} touch_target"));
        assert!(
            rect.meets_touch_target(),
            "{label}: primary target {rect:?} below 44x40"
        );
        assert!(
            rect.w >= MIN_TOUCH_W && rect.h >= MIN_TOUCH_H,
            "{label}: primary target {rect:?} below constants"
        );
    }
    for target in &plan.compact_hit_targets {
        assert!(
            !target.rect.is_empty(),
            "{label}: compact target rect is empty"
        );
        assert_eq!(
            target.rect.clamp_to_screen(),
            target.rect,
            "{label}: compact target rect {:?} escaped 800x480 screen bounds",
            target.rect
        );
        assert_rect_inside(target.rect, &format!("{label} compact_target"));
    }
    for drag in &plan.drag_targets {
        assert_rect_inside(drag.rect, &format!("{label} drag_target"));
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
                assert!(
                    points.len() >= 2,
                    "{label}: polyline has fewer than 2 points"
                );
            }
            DrawCmd::Crosshair { cx, cy, radius, .. } => {
                assert!(
                    *cx >= 0 && *cx < SCREEN_W as i16 && *cy >= 0 && *cy < SCREEN_H as i16,
                    "{label}: crosshair center ({cx},{cy}) escaped 800x480"
                );
                assert!(
                    i32::from(*cx) - i32::from(*radius) >= 0
                        && i32::from(*cy) - i32::from(*radius) >= 0
                        && i32::from(*cx) + i32::from(*radius) < i32::from(SCREEN_W)
                        && i32::from(*cy) + i32::from(*radius) < i32::from(SCREEN_H),
                    "{label}: crosshair radius {radius} escaped 800x480 at ({cx},{cy})"
                );
            }
            DrawCmd::KnobArc { cx, cy, .. } | DrawCmd::MiniRingKnob { cx, cy, .. } => {
                assert!(
                    *cx >= 0 && *cx < SCREEN_W as i16 && *cy >= 0 && *cy < SCREEN_H as i16,
                    "{label}: knob center ({cx},{cy}) escaped 800x480"
                );
            }
            DrawCmd::TextLabel {
                rect, text, size, ..
            } => {
                assert_rect_inside(*rect, &format!("{label} TextLabel {text:?}"));
                assert!(
                    size.px() >= MIN_FONT_PX,
                    "{label}: TextLabel size {} below {MIN_FONT_PX}px",
                    size.px()
                );
                assert_text_clean(text, label);
            }
            DrawCmd::StyledText { rect, text, .. } => {
                assert_rect_inside(*rect, &format!("{label} StyledText {text:?}"));
                assert_text_clean(text, label);
            }
        }
    }

    for rgb in plan
        .lamp_frame
        .pads_rgb
        .iter()
        .chain(plan.lamp_frame.step_rgb.iter())
    {
        assert!(rgb[0] <= SPI_LED_RGB_MAX, "{label}: pad/step R >74");
        assert!(rgb[1] <= SPI_LED_RGB_MAX, "{label}: pad/step G >74");
        assert!(rgb[2] <= SPI_LED_RGB_MAX, "{label}: pad/step B >74");
    }
    assert!(
        (SPI_DIMMER_MIN..=SPI_DIMMER_MAX).contains(&plan.lamp_frame.dimmer),
        "{label}: dimmer {} out of 1..=4",
        plan.lamp_frame.dimmer
    );

    if plan.active_screen == ScreenId::TouchCal {
        for (i, a) in plan.hit_targets.iter().enumerate() {
            for b in &plan.hit_targets[(i + 1)..] {
                assert!(
                    !a.rect.intersects(b.rect),
                    "{label}: TouchCal targets overlap {:?} vs {:?}",
                    a.rect,
                    b.rect
                );
            }
        }
        return;
    }

    let scrim = RectI16::FULL_SCREEN;
    let scrim_idx = plan.hit_targets.iter().position(|t| t.rect == scrim);
    let mut header = Vec::new();
    let mut body = Vec::new();
    let mut modal = Vec::new();
    let mut footer = Vec::new();

    for (idx, target) in plan.hit_targets.iter().enumerate() {
        let r = target.rect;
        if let Some(sp) = scrim_idx {
            if idx == sp {
                continue;
            }
            if idx > sp {
                assert!(
                    r.y >= HEADER_H as i16 && r.bottom() <= (HEADER_H + BODY_H) as i32,
                    "{label}: modal target {r:?} escaped body band 52..416"
                );
                modal.push(r);
                continue;
            }
        }
        if r.bottom() <= HEADER_H as i32 {
            header.push(r);
        } else if r.y >= HEADER_H as i16 && r.bottom() <= (HEADER_H + BODY_H) as i32 {
            body.push(r);
        } else {
            assert!(
                r.y >= (HEADER_H + BODY_H) as i16 && r.bottom() <= SCREEN_H as i32,
                "{label}: target {r:?} crossed 52+364+64 band boundary"
            );
            footer.push(r);
        }
    }

    for (band, rects) in [
        ("header", &header),
        ("body", &body),
        ("modal", &modal),
        ("footer", &footer),
    ] {
        for (i, a) in rects.iter().enumerate() {
            for b in &rects[(i + 1)..] {
                assert!(
                    !a.intersects(*b),
                    "{label}: overlapping {band} targets {a:?} vs {b:?}"
                );
            }
        }
    }
}

fn plan_has_text(plan: &RenderPlan, needle: &str) -> bool {
    plan.commands.iter().any(|cmd| match cmd {
        DrawCmd::TextLabel { text, .. } | DrawCmd::StyledText { text, .. } => text.contains(needle),
        _ => false,
    })
}

fn find_action_rect(plan: &RenderPlan, action: &UiMsg) -> Option<RectI16> {
    plan.hit_targets
        .iter()
        .rev()
        .find(|t| t.rect != RectI16::FULL_SCREEN && &t.action == action)
        .map(|t| t.rect)
        .or_else(|| {
            plan.compact_hit_targets
                .iter()
                .rev()
                .find(|t| &t.action == action)
                .map(|t| t.rect)
        })
}

fn target_center(rect: RectI16) -> TouchPoint {
    let cx = (rect.x + (rect.w as i16) / 2) as u16;
    let cy = (rect.y + (rect.h as i16) / 2) as u16;
    TouchPoint::new_clamped(cx, cy)
}

#[test]
fn all_10_screen_ids_render_valid_clean_plans() {
    let screens = [
        ScreenId::Home,
        ScreenId::TrackView,
        ScreenId::Mixer,
        ScreenId::FxBuses,
        ScreenId::Sequencer,
        ScreenId::Arranger,
        ScreenId::Sampling,
        ScreenId::Utility,
        ScreenId::SampleBrowser,
        ScreenId::TouchCal,
    ];
    assert_eq!(screens.len(), 10);

    for screen in screens {
        let mut model = AppModel::new();
        model.dispatch(Command::SetBrowserEntries(vec![
            BrowserEntry::sample("bd_909.wav", "BD_909.WAV", 420, 44_100, 2),
            BrowserEntry::sample("sd_808.wav", "SD_808.WAV", 350, 44_100, 2),
        ]));
        let mut ui = UiState::new();
        let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(screen));
        let plan = render_plan(&model, &ui);
        assert_plan_valid(&plan, &format!("screen_{screen:?}"), Some(screen));
    }

    let mut model = AppModel::new();
    let mut ui = UiState::new();
    let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Utility));
    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::SelectUtilityTab(UtilityTab::TouchCal),
    );
    let _ = update_ui(&mut model, &mut ui, UiMsg::StartTouchCal);
    let plan = render_plan(&model, &ui);
    assert_plan_valid(&plan, "touch_cal_capturing", Some(ScreenId::TouchCal));
    assert!(plan_has_text(&plan, "TOUCH CALIBRATION"));
    assert!(plan
        .commands
        .iter()
        .any(|cmd| matches!(cmd, DrawCmd::Crosshair { .. })));
}

#[test]
fn all_mixer_modes_render_valid_clean_plans() {
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Mixer));
    let modes = [
        MixerViewMode::Tracks,
        MixerViewMode::Racks,
        MixerViewMode::Split,
        MixerViewMode::Afs,
        MixerViewMode::AFS,
    ];
    for mode in modes {
        let _ = update_ui(&mut model, &mut ui, UiMsg::SetMixerViewMode(mode));
        let plan = render_plan(&model, &ui);
        assert_plan_valid(&plan, &format!("mixer_{mode:?}"), Some(ScreenId::Mixer));
        assert!(
            !plan.compact_hit_targets.is_empty(),
            "mixer_{mode:?}: expected non-empty compact_hit_targets"
        );
        if matches!(mode, MixerViewMode::Afs | MixerViewMode::AFS) {
            assert!(plan_has_text(&plan, "PROPHET-6 ANALOG FILTER"));
        } else {
            assert!(plan_has_text(&plan, "SND A") || plan_has_text(&plan, "S-A"));
            assert!(plan_has_text(&plan, "SND B") || plan_has_text(&plan, "S-B"));
            assert!(plan_has_text(&plan, "MST"));
        }
    }
}

#[test]
fn all_7_utility_tabs_and_3_storage_subviews_render_valid_clean_plans() {
    assert_eq!(UtilityTab::ALL.len(), 7);
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Utility));
    for tab in UtilityTab::ALL {
        let _ = update_ui(&mut model, &mut ui, UiMsg::SelectUtilityTab(tab));
        let plan = render_plan(&model, &ui);
        assert_plan_valid(&plan, &format!("utility_{tab:?}"), Some(ScreenId::Utility));
        assert!(plan_has_text(&plan, tab.label()));
    }

    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::SelectUtilityTab(UtilityTab::StorageUsb),
    );
    for sub in [
        UtilityStorageSubView::StorageUsb,
        UtilityStorageSubView::Projects,
        UtilityStorageSubView::OfflineRender,
    ] {
        let _ = update_ui(&mut model, &mut ui, UiMsg::SetUtilityStorageSubView(sub));
        let plan = render_plan(&model, &ui);
        assert_plan_valid(
            &plan,
            &format!("utility_storage_{sub:?}"),
            Some(ScreenId::Utility),
        );
    }
}

#[test]
fn all_track_subviews_render_valid_clean_plans() {
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::TrackView));

    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::SelectTrackChainNode(sp16_ui::TrackChainNode::Src),
    );
    let playback = render_plan(&model, &ui);
    assert_plan_valid(&playback, "track_playback", Some(ScreenId::TrackView));
    assert!(plan_has_text(&playback, "PLAYBACK"));

    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::SelectTrackChainNode(sp16_ui::TrackChainNode::Adsr),
    );
    let amp_env = render_plan(&model, &ui);
    assert_plan_valid(&amp_env, "track_amp_env", Some(ScreenId::TrackView));
    assert!(plan_has_text(&amp_env, "AMP ENVELOPE"));

    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::SelectTrackChainNode(sp16_ui::TrackChainNode::Lfo),
    );
    let lfo = render_plan(&model, &ui);
    assert_plan_valid(&lfo, "track_lfo", Some(ScreenId::TrackView));
    assert!(plan_has_text(&lfo, "LFO"));

    for tab in [
        ModSubTab::AmpEnvelope,
        ModSubTab::Lfo,
        ModSubTab::MidiAs1,
        ModSubTab::Motion,
        ModSubTab::Sequence,
        ModSubTab::Browse,
    ] {
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::SelectTrackChainNode(sp16_ui::TrackChainNode::Lfo),
        );
        let _ = update_ui(&mut model, &mut ui, UiMsg::SetModSubTab(tab));
        let plan = render_plan(&model, &ui);
        assert_plan_valid(
            &plan,
            &format!("track_mod_{tab:?}"),
            Some(ScreenId::TrackView),
        );
    }

    let _ = update_ui(&mut model, &mut ui, UiMsg::SetModSubTab(ModSubTab::Motion));
    let motion = render_plan(&model, &ui);
    assert!(plan_has_text(&motion, "MOTION · 16-STEP LANE"));
    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::SetModSubTab(ModSubTab::Sequence),
    );
    let sequence = render_plan(&model, &ui);
    assert!(plan_has_text(&sequence, "SEQUENCE · 16-STEP"));

    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectTrackFxSlot(0));
    let device_fx = render_plan(&model, &ui);
    assert_plan_valid(&device_fx, "track_device_fx", Some(ScreenId::TrackView));
    assert!(plan_has_text(&device_fx, "FX1 SLOT EMPTY"));
    assert!(plan_has_text(&device_fx, "+ EMPTY"));
    assert!(plan_has_text(&device_fx, "TRK"));

    let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Sampling));
    let sampling = render_plan(&model, &ui);
    assert_plan_valid(&sampling, "track_sampling", Some(ScreenId::Sampling));
    assert!(plan_has_text(&sampling, "SAMPLING"));
}

fn check_popup_roundtrip(
    label: &str,
    setup: impl FnOnce(&mut AppModel, &mut UiState),
    close_action: UiMsg,
    is_open: impl Fn(&AppModel, &UiState) -> bool,
) -> Result<(), String> {
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    setup(&mut model, &mut ui);
    assert!(is_open(&model, &ui), "{label}: popup not open after setup");

    let open_plan = render_plan(&model, &ui);
    assert_plan_valid(&open_plan, label, None);

    let rect = find_action_rect(&open_plan, &close_action)
        .ok_or_else(|| format!("{label}: missing dismissal target action {close_action:?}"))?;
    let pt = target_center(rect);
    assert_eq!(
        open_plan.hit_test(pt),
        Some(close_action.clone()),
        "{label}: hit_test at dismissal target center {pt:?} did not return expected action"
    );

    let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(pt));
    assert!(
        !is_open(&model, &ui),
        "{label}: popup remained open after tapping dismissal target"
    );
    let closed_plan = render_plan(&model, &ui);
    assert_plan_valid(&closed_plan, &format!("{label}_closed"), None);
    Ok(())
}

#[test]
fn all_floating_popups_render_and_dismiss_via_hit_test_roundtrip() -> Result<(), String> {
    check_popup_roundtrip(
        "popup_fx_picker_sheet",
        |model, ui| {
            let _ = update_ui(model, ui, UiMsg::NavScreen(ScreenId::TrackView));
            let _ = update_ui(
                model,
                ui,
                UiMsg::OpenFxPicker(FxSlotTarget::Track {
                    rack: RackId::from_const(0),
                    track: TrackId::from_const(0),
                    slot: 1,
                }),
            );
        },
        UiMsg::CloseFxPicker,
        |model, _ui| model.fx_picker().open,
    )?;

    check_popup_roundtrip(
        "popup_sample_browser",
        |model, ui| {
            let _ = update_ui(model, ui, UiMsg::OpenSampleBrowser);
        },
        UiMsg::NavigateBack,
        |model, _ui| model.active_screen() == ScreenId::SampleBrowser,
    )?;

    check_popup_roundtrip(
        "popup_software_keyboard",
        |model, ui| {
            let _ = update_ui(model, ui, UiMsg::OpenKeyboard(KeyboardTarget::RenameTrack));
        },
        UiMsg::KeyboardCancel,
        |_model, ui| ui.keyboard.open,
    )?;

    check_popup_roundtrip(
        "popup_bpm_quantize",
        |model, ui| {
            let _ = update_ui(model, ui, UiMsg::OpenBpmPopup);
        },
        UiMsg::CloseBpmPopup,
        |_model, ui| ui.bpm_popup_open,
    )?;

    check_popup_roundtrip(
        "popup_scale_picker",
        |model, ui| {
            let _ = update_ui(model, ui, UiMsg::OpenScalePopup);
        },
        UiMsg::CloseScalePopup,
        |_model, ui| ui.scale_popup_open,
    )?;

    check_popup_roundtrip(
        "popup_preset_browser",
        |model, ui| {
            let _ = update_ui(model, ui, UiMsg::OpenPresetPopup);
        },
        UiMsg::ClosePresetPopup,
        |_model, ui| ui.preset_popup_open,
    )?;

    check_popup_roundtrip(
        "popup_project_modal",
        |model, ui| {
            let _ = update_ui(model, ui, UiMsg::OpenProjectPopup);
        },
        UiMsg::CloseProjectPopup,
        |_model, ui| ui.project_popup_open,
    )?;

    check_popup_roundtrip(
        "popup_sidechain_source",
        |model, ui| {
            let _ = update_ui(model, ui, UiMsg::OpenSidechainPopup);
        },
        UiMsg::CloseSidechainPopup,
        |_model, ui| ui.sidechain_popup_open,
    )?;

    check_popup_roundtrip(
        "popup_touch_strip_param",
        |model, ui| {
            let _ = update_ui(model, ui, UiMsg::OpenStripParamPopup);
        },
        UiMsg::CloseStripParamPopup,
        |_model, ui| ui.strip_param_popup_open,
    )?;

    for kind in ConfirmDialogKind::ALL {
        check_popup_roundtrip(
            &format!("popup_confirm_{kind:?}"),
            move |model, ui| {
                let _ = update_ui(model, ui, UiMsg::OpenConfirmDialog(kind));
            },
            UiMsg::CancelConfirmDialog,
            |_model, ui| ui.confirm_dialog.is_some(),
        )?;
    }

    for kind in [CopyTargetKind::Track, CopyTargetKind::Rack] {
        check_popup_roundtrip(
            &format!("popup_copy_{kind:?}"),
            move |model, ui| {
                let _ = update_ui(model, ui, UiMsg::OpenCopyPopup(kind));
            },
            UiMsg::CloseCopyPopup,
            |_model, ui| ui.copy_popup.is_some(),
        )?;
    }

    check_popup_roundtrip(
        "popup_track_type",
        |model, ui| {
            let _ = update_ui(model, ui, UiMsg::OpenTrackTypePopup);
        },
        UiMsg::CloseTrackTypePopup,
        |_model, ui| ui.track_type_popup_open,
    )?;

    check_popup_roundtrip(
        "popup_slice_grid",
        |model, ui| {
            let _ = update_ui(model, ui, UiMsg::OpenSliceGridPopup);
        },
        UiMsg::CloseSliceGridPopup,
        |_model, ui| ui.slice_grid_popup_open,
    )?;

    check_popup_roundtrip(
        "popup_motion_add_param",
        |model, ui| {
            let _ = update_ui(model, ui, UiMsg::OpenMotionParamPopup);
        },
        UiMsg::CloseMotionParamPopup,
        |_model, ui| ui.motion_param_popup_open,
    )?;

    check_popup_roundtrip(
        "popup_context_sheet",
        |model, ui| {
            let _ = update_ui(model, ui, UiMsg::OpenContextSheet);
        },
        UiMsg::CloseContextSheet,
        |model, _ui| model.context_sheet().open,
    )?;

    check_popup_roundtrip(
        "popup_power_sheet",
        |model, ui| {
            let _ = update_ui(model, ui, UiMsg::OpenPowerSheet);
        },
        UiMsg::PowerCancel,
        |model, _ui| model.power_sheet().visible,
    )?;

    Ok(())
}

#[test]
fn progress_modal_blocks_underlying_hits_and_dismisses_cleanly() -> Result<(), String> {
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::ShowProgressModal("RENDERING STEMS".to_owned(), 65),
    );
    assert!(ui.progress_modal.is_some());

    let open_plan = render_plan(&model, &ui);
    assert_plan_valid(&open_plan, "popup_progress_modal", None);
    assert!(plan_has_text(&open_plan, "RENDERING STEMS"));
    assert_eq!(
        open_plan.hit_test(TouchPoint::new_clamped(400, 240)),
        Some(UiMsg::NoOp),
        "progress modal scrim must block underlying touches"
    );

    let _ = update_ui(&mut model, &mut ui, UiMsg::NavigateBack);
    assert!(
        ui.progress_modal.is_none(),
        "NavigateBack must dismiss progress modal cleanly"
    );
    let closed_plan = render_plan(&model, &ui);
    assert_plan_valid(&closed_plan, "popup_progress_modal_closed", None);

    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::ShowProgressModal("EXPORTING".to_owned(), 250),
    );
    assert_eq!(ui.progress_modal.as_ref().map(|(_, pct)| *pct), Some(100));
    let _ = update_ui(&mut model, &mut ui, UiMsg::HideProgressModal);
    assert!(ui.progress_modal.is_none());
    Ok(())
}

#[test]
fn all_24_fx_visualizers_render_on_device_fx_screen() {
    let descriptors = [
        FxDescriptorId::STOCK_FILTER,
        FxDescriptorId::STOCK_DELAY,
        FxDescriptorId::STOCK_REVERB,
        FxDescriptorId::STOCK_DRIVE,
        FxDescriptorId::STOCK_BITCRUSHER,
        FxDescriptorId::STOCK_CHORUS,
        FxDescriptorId::STOCK_STEREO_WIDTH,
        FxDescriptorId::STOCK_PHASER,
        FxDescriptorId::STOCK_FLANGER,
        FxDescriptorId::STOCK_LOFI_VINYL,
        FxDescriptorId::STOCK_LIMITER,
        FxDescriptorId::STOCK_TAPE_ECHO,
        FxDescriptorId::STOCK_VINTAGE_PITCH,
        FxDescriptorId::STOCK_AUTO_FILTER,
        FxDescriptorId::STOCK_BEAT_REPEAT,
        FxDescriptorId::STOCK_UTILITY,
        FxDescriptorId::STUDIO_EQ,
        FxDescriptorId::STUDIO_COMP,
        FxDescriptorId::STUDIO_DUCKER,
        FxDescriptorId::STUDIO_MULTI_DELAY,
        FxDescriptorId::STUDIO_REVERB,
        FxDescriptorId::STUDIO_SATURATOR,
        FxDescriptorId::STOCK_MULTIBAND_COMP,
        FxDescriptorId::new(FxDescriptorId::PLUGIN_ID_BASE),
    ];
    assert_eq!(descriptors.len(), 24);

    let mut model = AppModel::new();
    let mut ui = UiState::new();
    let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::TrackView));
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectTrackFxSlot(0));
    let target = FxSlotTarget::Track {
        rack: RackId::from_const(0),
        track: TrackId::from_const(0),
        slot: 0,
    };

    for descriptor in descriptors {
        model.dispatch(Command::AssignFxSlot { target, descriptor });
        let plan = render_plan(&model, &ui);
        assert_plan_valid(
            &plan,
            &format!("device_fx_{descriptor:?}"),
            Some(ScreenId::TrackView),
        );
        assert!(
            !plan_has_text(&plan, "FX1 SLOT EMPTY"),
            "device_fx_{descriptor:?}: visualizer did not render"
        );
        assert!(
            plan_has_text(&plan, "·"),
            "device_fx_{descriptor:?}: visualizer header missing"
        );
    }
}

#[test]
fn all_22_xy_fx_modes_render_valid_clean_plans() {
    assert_eq!(XyFxMode::ALL.len(), 22);
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::FxBuses));
    let _ = update_ui(&mut model, &mut ui, UiMsg::OpenXyFx);
    for mode in XyFxMode::ALL {
        let _ = update_ui(&mut model, &mut ui, UiMsg::SetXyFxMode(mode));
        let plan = render_plan(&model, &ui);
        assert_plan_valid(&plan, &format!("xy_fx_{mode:?}"), Some(ScreenId::FxBuses));
        assert!(plan_has_text(&plan, "XY FX"));
    }
}
