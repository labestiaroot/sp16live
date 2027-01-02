#![forbid(unsafe_code)]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::sync::Arc;

use sp16_core::{LockSlot, PadMode, RackId, ScreenId, SurfaceAction, TouchPoint, TrackId};
use sp16_model::{
    clap_descriptor_id, AppModel, BrowserEntry, ClapPluginDescriptor, ClapPluginKind, Command,
    FxCategoryChip, FxDescriptorId, FxPickerTab, FxSlotTarget, LaunchMode, MixerLevel,
    ModelStepLock, PatternLaunchScope, ScaleType, StepData, TrackPatternData,
    CLAP_REMOTE_CONTROL_COUNT, DEFAULT_PATTERN_LENGTH, MOTION_LANE_COUNT,
};
use sp16_ui::{
    update_ui, view_ui, BusesSubTab, ConfirmDialogKind, CopyTargetKind, DragKind, DrawCmd,
    HomeViewMode, KeyboardTarget, RenderPlan, TelemetrySnapshot, UiMsg, UiState, UiTextStyle,
    UtilityPage,
};

fn render_plan(model: &AppModel, ui: &UiState) -> RenderPlan {
    let snap = model.snapshot();
    let tel = TelemetrySnapshot::from_snapshot(&snap);
    view_ui(&snap, &tel, ui)
}

fn plan_has_styled_text(plan: &RenderPlan, expected: &str) -> bool {
    plan.commands.iter().any(|cmd| {
        matches!(
            cmd,
            DrawCmd::StyledText { text, .. } if text == expected
        )
    })
}

fn plan_has_header_strong(plan: &RenderPlan, expected: &str) -> bool {
    plan.commands.iter().any(|cmd| {
        matches!(
            cmd,
            DrawCmd::StyledText { text, style, .. }
                if text == expected && *style == UiTextStyle::BodyStrong
        )
    })
}

#[test]
fn prj_compat_preview_reports_concurrent_studio_clap_fx3_polymeter_and_bus_warnings() {
    let mut model = AppModel::new();
    let mut ui = UiState::default();
    let r0 = RackId::ZERO;
    let t0 = TrackId::ZERO;
    let studio_eq = FxDescriptorId::STUDIO_EQ;
    let clap_id = clap_descriptor_id("org.example.synth");

    // Disable stage_lock so RequestPrjExport runs build_prj_compat_preview.
    model.dispatch(Command::SetStageLock(false));
    model.dispatch(Command::SetLaunchMode(LaunchMode::Concurrent));

    // Rack FX: Studio + CLAP
    model.dispatch(Command::AssignFxSlot {
        target: FxSlotTarget::Rack { rack: r0, slot: 0 },
        descriptor: studio_eq,
    });
    model.dispatch(Command::AssignFxSlot {
        target: FxSlotTarget::Rack { rack: r0, slot: 1 },
        descriptor: clap_id,
    });

    // Track polymeter length + FX1 Studio + FX2 CLAP + FX3 Studio
    model.dispatch(Command::SetTrackPatternLength {
        rack: r0,
        track: t0,
        len: 13,
    });
    model.dispatch(Command::AssignFxSlot {
        target: FxSlotTarget::Track {
            rack: r0,
            track: t0,
            slot: 0,
        },
        descriptor: studio_eq,
    });
    model.dispatch(Command::AssignFxSlot {
        target: FxSlotTarget::Track {
            rack: r0,
            track: t0,
            slot: 1,
        },
        descriptor: clap_id,
    });
    model.dispatch(Command::AssignFxSlot {
        target: FxSlotTarget::Track {
            rack: r0,
            track: t0,
            slot: 2,
        },
        descriptor: studio_eq,
    });

    // Global buses: Send A Studio, Send B CLAP, Master Studio + CLAP
    model.dispatch(Command::AssignFxSlot {
        target: FxSlotTarget::SendA { slot: 0 },
        descriptor: studio_eq,
    });
    model.dispatch(Command::AssignFxSlot {
        target: FxSlotTarget::SendB { slot: 0 },
        descriptor: clap_id,
    });
    model.dispatch(Command::AssignFxSlot {
        target: FxSlotTarget::Master { slot: 0 },
        descriptor: studio_eq,
    });
    model.dispatch(Command::AssignFxSlot {
        target: FxSlotTarget::Master { slot: 1 },
        descriptor: clap_id,
    });

    let eff = update_ui(&mut model, &mut ui, UiMsg::RequestPrjExport);
    assert!(eff.request_prj_export);
    let maybe_report = model.last_prj_report();
    assert!(maybe_report.is_some());
    if let Some(report) = maybe_report {
        assert!(report.warnings.len() >= 10);
        assert!(report.warnings.iter().any(|w| w.contains("Concurrent")));
        assert!(report.warnings.iter().any(|w| w.contains("polymeter")));
        assert!(report.warnings.iter().any(|w| w.contains("FX3")));
        assert!(report.warnings.iter().any(|w| w.contains("SEND A")));
        assert!(report.warnings.iter().any(|w| w.contains("SEND B")));
        assert!(report.warnings.iter().any(|w| w.contains("MASTER")));
    }
}

#[test]
fn selector_step_and_push_cover_context_fx_picker_pattern_track_browser_arranger_mixer_and_home() {
    let mut model = AppModel::new();
    let mut ui = UiState::default();
    let r0 = RackId::ZERO;
    let t0 = TrackId::ZERO;

    // Delta 0 is a no-op.
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectorStep(0));

    // ContextSheet open: step & push.
    model.dispatch(Command::OpenContextSheet);
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectorStep(1));
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectorPush);

    // FxPicker open: step & push.
    model.dispatch(Command::OpenFxPicker(FxSlotTarget::Track {
        rack: r0,
        track: t0,
        slot: 0,
    }));
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectorStep(1));
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectorPush);

    // PadMode::Pattern: step +1 and -1 through all 3 PatternLaunchScope variants.
    model.dispatch(Command::SetPadMode(PadMode::Pattern));
    for _ in 0..3 {
        let _ = update_ui(&mut model, &mut ui, UiMsg::SelectorStep(1));
    }
    for _ in 0..3 {
        let _ = update_ui(&mut model, &mut ui, UiMsg::SelectorStep(-1));
    }
    assert!(matches!(
        model.pattern_launch_scope(),
        PatternLaunchScope::All | PatternLaunchScope::Rack | PatternLaunchScope::Track
    ));
    model.dispatch(Command::SetPadMode(PadMode::TrackTrigger));

    // TrackView: step across chain nodes, push on Src (opens SampleBrowser), push on FX (opens FxPicker).
    model.dispatch(Command::SetScreen(ScreenId::TrackView));
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectorStep(-5));
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectorPush);
    assert_eq!(model.active_screen(), ScreenId::SampleBrowser);

    // SampleBrowser: step & push on dir entry and file entry.
    model.dispatch(Command::SetBrowserEntries(vec![
        BrowserEntry {
            id: "dir_kicks".to_owned(),
            name: "kicks".to_owned(),
            is_dir: true,
            sample_rate_hz: 0,
            channels: 0,
            duration_ms: 0,
        },
        BrowserEntry {
            id: "kick_01.wav".to_owned(),
            name: "kick_01.wav".to_owned(),
            is_dir: false,
            sample_rate_hz: 44_100,
            channels: 2,
            duration_ms: 250,
        },
    ]));
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectorStep(1));
    assert_eq!(model.sample_browser().cursor, 1);
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectorPush);
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectorStep(-1));
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectorPush);

    // TrackView push on FX slot opens FxPicker.
    model.dispatch(Command::SetScreen(ScreenId::TrackView));
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectorStep(4));
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectorPush);
    assert!(model.fx_picker().open);
    model.dispatch(Command::CloseFxPicker);

    // Arranger: step sections.
    model.dispatch(Command::SetScreen(ScreenId::Arranger));
    model.dispatch(Command::ArrangerAddSection);
    model.dispatch(Command::ArrangerAddSection);
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectorStep(1));
    assert_eq!(model.arranger().active_section, 1);

    // Mixer: Racks1To16 step + push -> RackTracks + step.
    model.dispatch(Command::SetScreen(ScreenId::Mixer));
    model.dispatch(Command::SetMixerLevel(MixerLevel::Racks1To16));
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectorStep(2));
    assert_eq!(model.focus().focused_rack.get(), 2);
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectorPush);
    assert!(matches!(model.mixer_level(), MixerLevel::RackTracks(_)));
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectorStep(3));
    assert_eq!(model.focus().selected_track.get(), 3);

    // Home: rack_layer_view true vs false step & push.
    model.dispatch(Command::SetScreen(ScreenId::Home));
    if !model.rack_layer_view() {
        model.dispatch(Command::ToggleRackLayerView);
    }
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectorStep(1));
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectorPush); // toggles rack_layer_view off
    assert!(!model.rack_layer_view());
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectorStep(1));
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectorPush); // opens TrackView
    assert_eq!(model.active_screen(), ScreenId::TrackView);
}

#[test]
fn surface_actions_and_populated_buses_plugins_home_views_render_cleanly() {
    let mut model = AppModel::new();
    let mut ui = UiState::default();
    let r0 = RackId::ZERO;
    let t0 = TrackId::ZERO;

    // OpenScreen closes TouchCal, PowerSheet, FxPicker, ContextSheet cleanly.
    model.dispatch(Command::SetScreen(ScreenId::TouchCal));
    model.dispatch(Command::OpenPowerSheet);
    model.dispatch(Command::OpenFxPicker(FxSlotTarget::Track {
        rack: r0,
        track: t0,
        slot: 0,
    }));
    model.dispatch(Command::OpenContextSheet);
    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::Surface(SurfaceAction::OpenScreen(ScreenId::Mixer)),
    );
    assert_eq!(model.active_screen(), ScreenId::Mixer);
    assert!(!model.fx_picker().open);
    assert!(!model.context_sheet().open);
    assert!(!model.power_sheet().visible);

    // Surface toggles & pad triggers across SampleBrowser, ArmMuteLatch, and PadMode::Mute.
    for action in [
        SurfaceAction::ToggleRackLayer,
        SurfaceAction::ToggleRackLayer,
        SurfaceAction::ToggleSilentTrackMode,
        SurfaceAction::ToggleSilentTrackMode,
        SurfaceAction::TogglePolymeterMode,
        SurfaceAction::ToggleMuteMode,
        SurfaceAction::TriggerPad {
            index: 1,
            velocity: 100,
        },
        SurfaceAction::ToggleMuteMode,
        SurfaceAction::ToggleSliceMode,
        SurfaceAction::ToggleSliceMode,
        SurfaceAction::ToggleScaleMode,
        SurfaceAction::ToggleScaleMode,
        SurfaceAction::OpenSliceEditor,
        SurfaceAction::OpenScaleEditor,
        SurfaceAction::ToggleArmMuteLatch,
        SurfaceAction::TriggerPad {
            index: 2,
            velocity: 100,
        },
        SurfaceAction::ToggleArmMuteLatch,
        SurfaceAction::OpenScreen(ScreenId::SampleBrowser),
        SurfaceAction::TriggerPad {
            index: 3,
            velocity: 100,
        },
    ] {
        let _ = update_ui(&mut model, &mut ui, UiMsg::Surface(action));
    }

    // Populate FX slots + CLAP catalog (including quarantined plugin) and render FxBuses + Utility Plugins + Home DualSplit.
    let remotes: [String; CLAP_REMOTE_CONTROL_COUNT] =
        core::array::from_fn(|i| format!("P{}", i + 1));
    model.dispatch(Command::RegisterClapPlugin(ClapPluginDescriptor {
        id: "org.test.reverb".to_owned(),
        name: "Test Reverb".to_owned(),
        vendor: "SP16".to_owned(),
        kind: ClapPluginKind::Effect,
        abi_verified: true,
        remote_controls: remotes.clone(),
    }));
    model.dispatch(Command::RegisterClapPlugin(ClapPluginDescriptor {
        id: "org.bad.crash".to_owned(),
        name: "Bad Crash".to_owned(),
        vendor: "Bad".to_owned(),
        kind: ClapPluginKind::Instrument,
        abi_verified: false,
        remote_controls: remotes,
    }));
    model.dispatch(Command::AssignFxSlot {
        target: FxSlotTarget::Track {
            rack: r0,
            track: t0,
            slot: 0,
        },
        descriptor: FxDescriptorId::STUDIO_EQ,
    });
    model.dispatch(Command::AssignFxSlot {
        target: FxSlotTarget::Rack { rack: r0, slot: 0 },
        descriptor: clap_descriptor_id("org.test.reverb"),
    });
    model.dispatch(Command::SetClapSlotQuarantined {
        target: FxSlotTarget::Rack { rack: r0, slot: 0 },
        reason: "SIGSEGV in probe".to_owned(),
    });

    // FxBuses Tracks & Racks matrices
    model.dispatch(Command::SetScreen(ScreenId::FxBuses));
    ui.buses_tab = BusesSubTab::Tracks;
    let p_bt = render_plan(&model, &ui);
    assert!(!p_bt.commands.is_empty());
    ui.buses_tab = BusesSubTab::Racks;
    let p_br = render_plan(&model, &ui);
    assert!(!p_br.commands.is_empty());

    // Utility Plugins CLAP catalog (Library page + Plugins utility tab)
    model.dispatch(Command::SetScreen(ScreenId::Utility));
    model.dispatch(Command::SetUtilityTab(sp16_model::UtilityTab::PluginsClap));
    ui.utility_page = UtilityPage::Library;
    let p_up = render_plan(&model, &ui);
    assert!(!p_up.commands.is_empty());

    // Home DualSplit with muted/soloed racks & tracks
    model.dispatch(Command::SetScreen(ScreenId::Home));
    model.dispatch(Command::RackMute {
        rack: RackId::clamped(1),
        muted: true,
    });
    model.dispatch(Command::TrackSolo {
        rack: r0,
        track: TrackId::clamped(2),
        solo: true,
    });
    ui.home_mode = HomeViewMode::DualSplit;
    let p_h = render_plan(&model, &ui);
    assert!(!p_h.commands.is_empty());
}

#[test]
fn ola_d_ui_msg_popups_and_gestures_coverage() {
    let mut model = AppModel::new();
    let mut ui = UiState::default();
    let r0 = RackId::ZERO;
    let t0 = TrackId::ZERO;

    // Project modal open / render-audio / dismiss.
    let _ = update_ui(&mut model, &mut ui, UiMsg::OpenProjectPopup);
    let _ = update_ui(&mut model, &mut ui, UiMsg::ProjectRenderAudio);
    let _ = update_ui(&mut model, &mut ui, UiMsg::CloseProjectPopup);

    // Preset browser open / select / load / save / rename / delete / close.
    let _ = update_ui(&mut model, &mut ui, UiMsg::OpenPresetPopup);
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectPresetIndex(1));
    let _ = update_ui(&mut model, &mut ui, UiMsg::LoadSelectedPreset);
    let _ = update_ui(&mut model, &mut ui, UiMsg::OpenPresetPopup);
    let _ = update_ui(&mut model, &mut ui, UiMsg::SaveSelectedPreset);
    let _ = update_ui(&mut model, &mut ui, UiMsg::OpenPresetPopup);
    let _ = update_ui(&mut model, &mut ui, UiMsg::RenameSelectedPreset);
    let _ = update_ui(&mut model, &mut ui, UiMsg::KeyboardChar('R'));
    let _ = update_ui(&mut model, &mut ui, UiMsg::KeyboardBackspace);
    let _ = update_ui(&mut model, &mut ui, UiMsg::KeyboardQuickTag(2));
    let _ = update_ui(&mut model, &mut ui, UiMsg::KeyboardSubmit);
    let _ = update_ui(&mut model, &mut ui, UiMsg::OpenPresetPopup);
    let _ = update_ui(&mut model, &mut ui, UiMsg::DeleteSelectedPreset);
    let _ = update_ui(&mut model, &mut ui, UiMsg::ClosePresetPopup);

    // BPM quantize popup.
    let _ = update_ui(&mut model, &mut ui, UiMsg::OpenBpmPopup);
    let _ = update_ui(&mut model, &mut ui, UiMsg::SetBpmX100(12_000));
    let _ = update_ui(&mut model, &mut ui, UiMsg::AdjustBpm(100));
    let _ = update_ui(&mut model, &mut ui, UiMsg::TapTempo);
    let _ = update_ui(&mut model, &mut ui, UiMsg::SetRecordQuantize(2));
    let _ = update_ui(&mut model, &mut ui, UiMsg::SetRackLaunchQuantize(3));
    let _ = update_ui(&mut model, &mut ui, UiMsg::CloseBpmPopup);

    // Scale picker popup.
    let _ = update_ui(&mut model, &mut ui, UiMsg::OpenScalePopup);
    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::SelectScaleType(ScaleType::ALL[0]),
    );
    let _ = update_ui(&mut model, &mut ui, UiMsg::OpenScalePopup);
    let _ = update_ui(&mut model, &mut ui, UiMsg::CloseScalePopup);

    // Sidechain source popup.
    let _ = update_ui(&mut model, &mut ui, UiMsg::OpenSidechainPopup);
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectSidechainSource(1));
    let _ = update_ui(&mut model, &mut ui, UiMsg::OpenSidechainPopup);
    let _ = update_ui(&mut model, &mut ui, UiMsg::CloseSidechainPopup);

    // Touch-strip param popup.
    let _ = update_ui(&mut model, &mut ui, UiMsg::OpenStripParamPopup);
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectStripParam(2));
    let _ = update_ui(&mut model, &mut ui, UiMsg::OpenStripParamPopup);
    let _ = update_ui(&mut model, &mut ui, UiMsg::CloseStripParamPopup);

    // Confirm dialog accept/cancel across all kinds.
    for kind in ConfirmDialogKind::ALL {
        let _ = update_ui(&mut model, &mut ui, UiMsg::OpenConfirmDialog(kind));
        let _ = update_ui(&mut model, &mut ui, UiMsg::CancelConfirmDialog);
        let _ = update_ui(&mut model, &mut ui, UiMsg::OpenConfirmDialog(kind));
        let _ = update_ui(&mut model, &mut ui, UiMsg::AcceptConfirmDialog);
    }

    // Copy target popup.
    for kind in [
        CopyTargetKind::Track,
        CopyTargetKind::Rack,
        CopyTargetKind::Scene,
    ] {
        let _ = update_ui(&mut model, &mut ui, UiMsg::OpenCopyPopup(kind));
        let _ = update_ui(&mut model, &mut ui, UiMsg::SelectCopyDestination(1));
        let _ = update_ui(&mut model, &mut ui, UiMsg::OpenCopyPopup(kind));
        let _ = update_ui(&mut model, &mut ui, UiMsg::CloseCopyPopup);
    }

    // Track type popup all five kinds.
    for idx in 0..5u8 {
        let _ = update_ui(&mut model, &mut ui, UiMsg::OpenTrackTypePopup);
        let _ = update_ui(&mut model, &mut ui, UiMsg::SelectTrackType(idx));
    }
    let _ = update_ui(&mut model, &mut ui, UiMsg::OpenTrackTypePopup);
    let _ = update_ui(&mut model, &mut ui, UiMsg::CloseTrackTypePopup);

    // Slice grid popup all counts + transient.
    for idx in 0..6u8 {
        let _ = update_ui(&mut model, &mut ui, UiMsg::OpenSliceGridPopup);
        let _ = update_ui(&mut model, &mut ui, UiMsg::SelectSliceGridCount(idx));
    }
    let _ = update_ui(&mut model, &mut ui, UiMsg::OpenSliceGridPopup);
    let _ = update_ui(&mut model, &mut ui, UiMsg::CloseSliceGridPopup);

    // UiState-only floating popups.
    ui.open_pitch_range_popup();
    ui.select_pitch_range(7);
    ui.open_pitch_range_popup();
    ui.close_pitch_range_popup();
    ui.open_input_sources_popup();
    ui.select_input_source(2);
    ui.open_input_sources_popup();
    ui.close_input_sources_popup();
    ui.open_midi_channels_popup();
    ui.set_midi_in_channel(3);
    ui.set_midi_out_channel(4);
    ui.close_midi_channels_popup();
    ui.open_adsr_setting_popup();
    ui.close_adsr_setting_popup();
    ui.open_lfo_setting_popup();
    ui.close_lfo_setting_popup();
    ui.open_lfo_shape_popup();
    ui.close_lfo_shape_popup();

    // Software keyboard typing / backspace / quick-tags / shift / symbols / cancel.
    for target in [
        KeyboardTarget::BrowserSearch,
        KeyboardTarget::ProjectSaveAs,
        KeyboardTarget::ProjectNew,
        KeyboardTarget::RenameTrack,
        KeyboardTarget::RenameRack,
        KeyboardTarget::PresetRename,
        KeyboardTarget::PresetSaveAs,
    ] {
        let _ = update_ui(&mut model, &mut ui, UiMsg::OpenKeyboard(target));
        let _ = update_ui(&mut model, &mut ui, UiMsg::KeyboardChar('a'));
        let _ = update_ui(&mut model, &mut ui, UiMsg::KeyboardToggleShift);
        let _ = update_ui(&mut model, &mut ui, UiMsg::KeyboardToggleSymbols);
        let _ = update_ui(&mut model, &mut ui, UiMsg::KeyboardQuickTag(1));
        let _ = update_ui(&mut model, &mut ui, UiMsg::KeyboardBackspace);
        let _ = update_ui(&mut model, &mut ui, UiMsg::KeyboardClear);
        let _ = update_ui(&mut model, &mut ui, UiMsg::KeyboardCancel);
    }
    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::OpenKeyboard(KeyboardTarget::RenameTrack),
    );
    let _ = update_ui(&mut model, &mut ui, UiMsg::KeyboardChar('X'));
    let _ = update_ui(&mut model, &mut ui, UiMsg::KeyboardSubmit);

    // FxPickerSheet tab switching / category / index / scroll / assign / close.
    model.dispatch(Command::OpenFxPicker(FxSlotTarget::Track {
        rack: r0,
        track: t0,
        slot: 0,
    }));
    for tab in FxPickerTab::ALL {
        let _ = update_ui(&mut model, &mut ui, UiMsg::SetFxPickerTab(tab));
    }
    for cat in FxCategoryChip::ALL {
        let _ = update_ui(&mut model, &mut ui, UiMsg::SetFxPickerCategory(cat));
    }
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectFxPickerIndex(0));
    let _ = update_ui(&mut model, &mut ui, UiMsg::ScrollFxPicker(1));
    let _ = update_ui(&mut model, &mut ui, UiMsg::AssignSelectedFxFromPicker);
    let _ = update_ui(&mut model, &mut ui, UiMsg::CloseFxPicker);

    // Touch-strip drag/release.
    ui.home_mode = HomeViewMode::PerfStrip;
    let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Home));
    let plan = render_plan(&model, &ui);
    if let Some(dt) = plan
        .drag_targets
        .iter()
        .find(|d| d.kind == DragKind::TouchStripBar)
    {
        let x = dt.rect.x as u16 + dt.rect.w / 2;
        let y = dt.rect.y as u16 + dt.rect.h / 2;
        let pt = TouchPoint::new_clamped(x, y);
        let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(pt));
        let _ = update_ui(&mut model, &mut ui, UiMsg::TouchMove(pt));
        let _ = update_ui(&mut model, &mut ui, UiMsg::TouchUp(pt));
    }

    // XY-pad drag/release.
    let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::FxBuses));
    let _ = update_ui(&mut model, &mut ui, UiMsg::OpenXyFx);
    let plan = render_plan(&model, &ui);
    if let Some(dt) = plan
        .drag_targets
        .iter()
        .find(|d| d.kind == DragKind::XyFxPad)
    {
        let x0 = (dt.rect.x + 2) as u16;
        let y0 = (dt.rect.y + 2) as u16;
        let x1 = (dt.rect.x + (dt.rect.w as i16 / 2)) as u16;
        let y1 = (dt.rect.y + (dt.rect.h as i16 / 2)) as u16;
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::TouchDown(TouchPoint::new_clamped(x0, y0)),
        );
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::TouchMove(TouchPoint::new_clamped(x1, y1)),
        );
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::TouchUp(TouchPoint::new_clamped(x1, y1)),
        );
    }

    // K1-K6 encoder deltas across Home, Mixer, Track, Sequencer, Arranger, Utility.
    for screen in [
        ScreenId::Home,
        ScreenId::Mixer,
        ScreenId::TrackView,
        ScreenId::Sequencer,
        ScreenId::Arranger,
        ScreenId::Utility,
    ] {
        let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(screen));
        for col in 0..6u8 {
            let _ = update_ui(&mut model, &mut ui, UiMsg::TurnKnob { col, delta: 1 });
            let _ = update_ui(&mut model, &mut ui, UiMsg::TurnKnob { col, delta: -1 });
            let _ = update_ui(&mut model, &mut ui, UiMsg::TapKnobCol(col));
        }
    }

    let _ = render_plan(&model, &ui);
}

fn find_target_center(plan: &RenderPlan, expected: UiMsg) -> Option<TouchPoint> {
    plan.hit_targets.iter().rev().find_map(|target| {
        if target.action == expected {
            let cx = (target.rect.x + (target.rect.w as i16) / 2) as u16;
            let cy = (target.rect.y + (target.rect.h as i16) / 2) as u16;
            Some(TouchPoint::new_clamped(cx, cy))
        } else {
            None
        }
    })
}

#[test]
fn c39_copy_track_and_rack_sequence_snapshot_restore_branches() {
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    let r0 = RackId::from_const(0);
    let r2 = RackId::from_const(2);
    let r3 = RackId::from_const(3);
    let r4 = RackId::from_const(4);
    let src = TrackId::from_const(0);
    let dst = TrackId::from_const(1);

    let mut dest_p0 = TrackPatternData::new();
    dest_p0.length = 12;
    dest_p0.swing_pct = Some(55);
    let mut step0 = StepData::trigger(90);
    step0.p_locks[0] = Some(0.4);
    dest_p0.steps[0] = step0;
    dest_p0.steps[2] = StepData::trigger(80);
    dest_p0.motion_lanes[0][1] = 80;
    dest_p0.motion_enabled[0] = false;
    dest_p0.motion_enabled[1] = true;
    dest_p0.motion_lanes[2][4] = 40;
    dest_p0.motion_enabled[2] = true;

    let mut dest_p1 = TrackPatternData::new();
    dest_p1.steps[1] = StepData::trigger(70);

    let mut dest_p2 = TrackPatternData::new();
    dest_p2.length = 20;
    dest_p2.swing_pct = Some(60);
    dest_p2.steps[0] = StepData::trigger(60);

    let mut dest_p3 = TrackPatternData::new();
    dest_p3.length = 20;
    dest_p3.steps[3] = StepData::trigger(50);
    dest_p3.set_step_lock(ModelStepLock {
        step: 3,
        slot: LockSlot::TrackVolume,
        value: 0.75,
        change: Default::default(),
    });
    let locked_p3 = dest_p3.clone();

    {
        let t = model.track_mut(r0, dst);
        t.pattern_length = 12;
        t.patterns[0] = Some(Arc::new(dest_p0.clone()));
        t.patterns[1] = Some(Arc::new(dest_p1.clone()));
        t.patterns[2] = Some(Arc::new(dest_p2.clone()));
        t.patterns[3] = Some(Arc::new(dest_p3.clone()));
    }

    let mut src_p0 = TrackPatternData::new();
    src_p0.steps[5] = StepData::trigger(127);
    let mut src_p2 = TrackPatternData::new();
    src_p2.steps[6] = StepData::trigger(66);
    let mut src_p4 = TrackPatternData::new();
    src_p4.steps[8] = StepData::trigger(44);

    {
        let t = model.track_mut(r0, src);
        t.name = "SRC TRACK".to_owned();
        t.sample_id = Some("kick.wav".to_owned());
        t.volume = 0.42;
        t.pan = -0.25;
        t.patterns[0] = Some(Arc::new(src_p0));
        t.patterns[1] = Some(Arc::new(dest_p1.clone()));
        t.patterns[2] = Some(Arc::new(src_p2));
        t.patterns[3] = Some(Arc::new(locked_p3.clone()));
        t.patterns[4] = Some(Arc::new(src_p4));
    }

    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::OpenCopyPopup(CopyTargetKind::Track),
    );
    let _ = update_ui(&mut model, &mut ui, UiMsg::ToggleCopyIncludeSeq);
    let plan_off = render_plan(&model, &ui);
    assert!(plan_has_styled_text(&plan_off, "INCLUDE SEQ: OFF"));
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectCopyDestination(1));

    let t1 = model.track(r0, dst);
    assert_eq!(t1.name, "SRC TRACK");
    assert_eq!(t1.sample_id.as_deref(), Some("kick.wav"));
    assert!((t1.volume - 0.42).abs() < 1e-6);
    assert!((t1.pan + 0.25).abs() < 1e-6);
    assert_eq!(t1.pattern_length, 12);
    let got0 = t1.pattern_or_default(0);
    assert_eq!(got0.steps[0].p_locks[0], Some(0.4));
    assert_eq!(got0.steps[0].velocity, 90);
    assert_eq!(got0.steps[2].velocity, 80);
    assert_eq!(got0.swing_pct, Some(55));
    assert_eq!(got0.length, 12);
    assert_eq!(got0.motion_lanes[0][1], 80);
    assert!(!got0.motion_enabled[0]);
    assert!(got0.motion_enabled[1]);
    assert_eq!(got0.motion_lanes[2][4], 40);
    assert!(got0.motion_enabled[2]);
    assert!(!got0.motion_enabled[3]);
    assert_eq!(t1.pattern_or_default(1).steps[1].velocity, 70);
    let got2 = t1.pattern_or_default(2);
    assert_eq!(got2.length, 20);
    assert_eq!(got2.swing_pct, Some(60));
    assert!(t1.patterns[2].is_some());
    assert_eq!(t1.pattern_or_default(3), &locked_p3);
    assert!(t1.patterns[4].is_none());
    assert!(t1.patterns[5].is_none());
    assert_eq!(model.rack(r0).active_pattern, 0);

    {
        let t5 = model.track_mut(r0, TrackId::from_const(5));
        t5.sample_id = Some("old.wav".to_owned());
        t5.volume = 0.9;
        let p = t5.pattern_mut(0);
        p.length = 24;
        p.steps[1] = StepData::trigger(33);
        p.swing_pct = Some(70);
    }
    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::OpenCopyPopup(CopyTargetKind::Track),
    );
    let plan_on = render_plan(&model, &ui);
    assert!(plan_has_styled_text(&plan_on, "INCLUDE SEQ: ON"));
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectCopyDestination(5));
    assert_eq!(
        model.track(r0, TrackId::from_const(5)),
        model.track(r0, src)
    );

    model.dispatch(Command::SetTrackSample {
        rack: r0,
        track: TrackId::from_const(1),
        sample_id: Some("src_t1.wav".to_owned()),
    });
    model.dispatch(Command::SetStepData {
        rack: r0,
        track: TrackId::from_const(1),
        pattern: 0,
        step: 1,
        data: StepData::trigger(88),
    });
    model.rack_mut(r0).volume = 0.6;
    model.rack_mut(r0).name = "SRC RACK".to_owned();

    let mut r2_p2 = TrackPatternData::new();
    r2_p2.length = 20;
    r2_p2.swing_pct = Some(65);
    r2_p2.steps[0] = StepData::trigger(75);
    r2_p2.motion_lanes[1][2] = 55;
    r2_p2.motion_enabled[1] = true;
    {
        let rack = model.rack_mut(r2);
        rack.active_pattern = 2;
        let t0 = &mut rack.tracks[0];
        t0.pattern_length = 20;
        t0.patterns[2] = Some(Arc::new(r2_p2.clone()));
        t0.patterns[3] = Some(Arc::new(locked_p3.clone()));
        let t2 = &mut rack.tracks[2];
        let mut p0 = TrackPatternData::new();
        p0.length = 12;
        p0.steps[4] = StepData::trigger(61);
        t2.pattern_length = 12;
        t2.patterns[0] = Some(Arc::new(p0));
    }

    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::OpenCopyPopup(CopyTargetKind::Rack),
    );
    let _ = update_ui(&mut model, &mut ui, UiMsg::ToggleCopyIncludeSeq);
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectCopyDestination(2));

    assert_eq!(model.rack(r2).name, "SRC RACK");
    assert!((model.rack(r2).volume - 0.6).abs() < 1e-6);
    assert_eq!(model.rack(r2).active_pattern, 2);
    let r2t0 = model.track(r2, TrackId::from_const(0));
    assert_eq!(r2t0.sample_id.as_deref(), Some("kick.wav"));
    assert_eq!(r2t0.pattern_length, 20);
    assert!(r2t0.patterns[0].is_none());
    assert!(r2t0.patterns[1].is_none());
    let r2t0p2 = r2t0.pattern_or_default(2);
    assert_eq!(r2t0p2.length, 20);
    assert_eq!(r2t0p2.swing_pct, Some(65));
    assert_eq!(r2t0p2.steps[0].velocity, 75);
    assert_eq!(r2t0p2.motion_lanes[1][2], 55);
    assert!(r2t0p2.motion_enabled[1]);
    assert_eq!(r2t0.pattern_or_default(3), &locked_p3);
    let r2t1 = model.track(r2, TrackId::from_const(1));
    assert!(r2t1.patterns[0].is_none());
    assert_eq!(r2t1.sample_id.as_deref(), Some("src_t1.wav"));
    let r2t2 = model.track(r2, TrackId::from_const(2));
    assert_eq!(r2t2.pattern_length, 12);
    assert_eq!(r2t2.pattern_or_default(0).length, 12);
    assert_eq!(r2t2.pattern_or_default(0).steps[4].velocity, 61);

    {
        let rack = model.rack_mut(r4);
        rack.active_pattern = 5;
        rack.name = "OLD RACK".to_owned();
        rack.volume = 0.1;
        let t0 = &mut rack.tracks[0];
        let p = t0.pattern_mut(0);
        p.length = 24;
        p.steps[1] = StepData::trigger(33);
        p.swing_pct = Some(70);
    }
    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::OpenCopyPopup(CopyTargetKind::Rack),
    );
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectCopyDestination(4));
    assert_eq!(model.rack(r4), model.rack(r0));

    model.rack_mut(r3).active_pattern = 16;
    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::OpenCopyPopup(CopyTargetKind::Rack),
    );
    let _ = update_ui(&mut model, &mut ui, UiMsg::ToggleCopyIncludeSeq);
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectCopyDestination(3));
    assert_eq!(model.rack(r3).active_pattern, 15);
    assert_eq!(
        model.track(r3, TrackId::from_const(0)).sample_id.as_deref(),
        Some("kick.wav")
    );
}

#[test]
fn c39_filtered_sample_browser_maps_orig_indexes_and_renders_all_branches() {
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    let r0 = RackId::from_const(0);
    let t0 = TrackId::from_const(0);

    model.dispatch(Command::OpenSampleBrowser {
        rack: r0,
        track: t0,
    });
    model.dispatch(Command::SetBrowserEntries(vec![
        BrowserEntry::sample("kick_a.wav", "kick_a.wav", 100, 44_100, 2),
        BrowserEntry::sample("snare_1.wav", "snare_1.wav", 110, 44_100, 2),
        BrowserEntry::sample("snare_2.wav", "snare_2.wav", 111, 44_100, 2),
        BrowserEntry::sample("snare_3.wav", "snare_3.wav", 112, 44_100, 2),
        BrowserEntry::sample("snare_4.wav", "snare_4.wav", 113, 44_100, 2),
        BrowserEntry::sample("snare_5.wav", "snare_5.wav", 114, 44_100, 2),
        BrowserEntry::sample("kick_b.wav", "kick_b.wav", 130, 44_100, 2),
        BrowserEntry::dir("folder_kick", "folder_kick"),
    ]));
    model.dispatch(Command::SetBrowserSearchQuery("kick".to_owned()));
    assert_eq!(model.sample_browser().cursor, 0);

    let plan = render_plan(&model, &ui);
    assert!(plan_has_styled_text(&plan, "FILTER: kick"));
    assert!(plan_has_styled_text(&plan, "3 ITEMS"));
    assert!(plan_has_header_strong(&plan, "kick_a.wav"));
    assert!(plan_has_styled_text(&plan, "WAV · 100ms · 2ch"));
    assert!(plan_has_styled_text(&plan, "LOAD"));

    if let Some(pt) = find_target_center(&plan, UiMsg::SelectBrowserCursor(1)) {
        let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(pt));
        let _ = update_ui(&mut model, &mut ui, UiMsg::TouchUp(pt));
    }
    assert_eq!(model.sample_browser().cursor, 1);
    let plan_b = render_plan(&model, &ui);
    assert!(plan_has_header_strong(&plan_b, "kick_b.wav"));
    assert!(plan_has_styled_text(&plan_b, "WAV · 130ms · 2ch"));

    let fx_sample_enter = update_ui(&mut model, &mut ui, UiMsg::BrowserEnterSelectedDir);
    assert!(!fx_sample_enter.request_browser_refresh);
    assert!(model.sample_browser().current_path.is_empty());

    let _ = update_ui(&mut model, &mut ui, UiMsg::ScrollBrowser(5));
    assert_eq!(model.sample_browser().cursor, 2);
    let plan_folder = render_plan(&model, &ui);
    assert!(plan_has_header_strong(&plan_folder, "folder_kick"));
    assert!(plan_has_styled_text(&plan_folder, "FOLDER"));
    assert!(plan_has_styled_text(&plan_folder, "OPEN FOLDER"));

    let fx_folder_enter = update_ui(&mut model, &mut ui, UiMsg::BrowserEnterSelectedDir);
    assert!(fx_folder_enter.request_browser_refresh);
    assert_eq!(model.sample_browser().current_path, "folder_kick");
    let _ = update_ui(&mut model, &mut ui, UiMsg::BrowserNavigateUp);
    assert!(model.sample_browser().current_path.is_empty());

    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectBrowserCursor(2));
    let fx_folder_load = update_ui(&mut model, &mut ui, UiMsg::BrowserLoadSelected);
    assert!(fx_folder_load.request_browser_refresh);
    assert_eq!(model.sample_browser().current_path, "folder_kick");
    let _ = update_ui(&mut model, &mut ui, UiMsg::BrowserNavigateUp);

    let _ = update_ui(&mut model, &mut ui, UiMsg::TurnKnob { col: 5, delta: 1 });
    assert_eq!(model.sample_browser().cursor, 1);
    let _ = update_ui(&mut model, &mut ui, UiMsg::TurnKnob { col: 5, delta: -1 });
    assert_eq!(model.sample_browser().cursor, 0);
    let _ = update_ui(&mut model, &mut ui, UiMsg::TurnKnob { col: 2, delta: 1 });
    assert!(model.sample_browser().preview_active);
    let plan_audition = render_plan(&model, &ui);
    assert!(plan_has_styled_text(&plan_audition, "AUDITION: PLAYING"));
    let _ = update_ui(&mut model, &mut ui, UiMsg::ToggleBrowserPreview);
    assert!(!model.sample_browser().preview_active);
    let plan_idle = render_plan(&model, &ui);
    assert!(plan_has_styled_text(&plan_idle, "AUDITION"));
    let _ = update_ui(&mut model, &mut ui, UiMsg::TurnKnob { col: 4, delta: 1 });
    let _ = update_ui(&mut model, &mut ui, UiMsg::TurnKnob { col: 0, delta: 1 });
    let _ = update_ui(&mut model, &mut ui, UiMsg::TurnKnob { col: 0, delta: -1 });

    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectBrowserCursor(1));
    let fx_load = update_ui(&mut model, &mut ui, UiMsg::BrowserLoadSelected);
    assert!(!fx_load.request_browser_refresh);
    assert_eq!(model.track(r0, t0).sample_id.as_deref(), Some("kick_b.wav"));
    assert_eq!(model.sample_browser().cursor, 1);

    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectBrowserCursor(2));
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectorPush);
    assert_eq!(model.sample_browser().current_path, "folder_kick");
    let _ = update_ui(&mut model, &mut ui, UiMsg::BrowserNavigateUp);

    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectBrowserCursor(1));
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectorStep(1));
    assert_eq!(model.sample_browser().cursor, 2);
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectorStep(-1));
    assert_eq!(model.sample_browser().cursor, 1);
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectorPush);
    assert_eq!(model.track(r0, t0).sample_id.as_deref(), Some("kick_b.wav"));
    assert_eq!(model.sample_browser().cursor, 1);

    model.dispatch(Command::SetBrowserSearchQuery("zzz".to_owned()));
    let _ = update_ui(&mut model, &mut ui, UiMsg::ScrollBrowser(2));
    assert_eq!(model.sample_browser().cursor, 0);
    let _ = update_ui(&mut model, &mut ui, UiMsg::TurnKnob { col: 5, delta: 1 });
    assert_eq!(model.sample_browser().cursor, 0);
    let plan_empty = render_plan(&model, &ui);
    assert!(plan_has_styled_text(&plan_empty, "0 ITEMS"));
    assert!(plan_has_styled_text(
        &plan_empty,
        "EMPTY FOLDER OR NO MATCHES · TAP [.. UP] OR [INT/USB]"
    ));
    assert!(plan_has_styled_text(&plan_empty, "NO SELECTION"));
    assert!(plan_has_styled_text(&plan_empty, "Select an item to load"));
    assert!(plan_has_styled_text(&plan_empty, "LOAD"));
    let fx_empty = update_ui(&mut model, &mut ui, UiMsg::BrowserLoadSelected);
    assert!(!fx_empty.request_browser_refresh);
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectorPush);

    model.dispatch(Command::SetBrowserSearchQuery("kick".to_owned()));
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectBrowserCursor(7));
    assert_eq!(model.sample_browser().cursor, 7);
    let plan_none = render_plan(&model, &ui);
    assert!(plan_has_styled_text(&plan_none, "3 ITEMS"));
    assert!(plan_has_styled_text(&plan_none, "NO SELECTION"));
    assert!(plan_has_styled_text(&plan_none, "Select an item to load"));
    assert!(!plan_has_header_strong(&plan_none, "kick_a.wav"));
    assert!(!plan_has_header_strong(&plan_none, "kick_b.wav"));
    let fx_none = update_ui(&mut model, &mut ui, UiMsg::BrowserLoadSelected);
    assert!(!fx_none.request_browser_refresh);
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectBrowserCursor(0));
    let _ = render_plan(&model, &ui);
}

#[test]
fn c39_select_track_type_four_and_bpm_scale_popups_close_fx_presets() {
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    let r0 = RackId::from_const(0);
    let t_full = TrackId::from_const(0);
    let descriptors = [
        FxDescriptorId::STOCK_FILTER,
        FxDescriptorId::STOCK_TAPE_DELAY,
        FxDescriptorId::STOCK_REVERB,
    ];
    for (slot, descriptor) in descriptors.iter().copied().enumerate() {
        model.dispatch(Command::AssignFxSlot {
            target: FxSlotTarget::Track {
                rack: r0,
                track: t_full,
                slot: slot as u8,
            },
            descriptor,
        });
    }
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectTrackType(4));
    let slots_full = model.track(r0, t_full).fx_slots;
    for (slot, expected) in descriptors.iter().copied().enumerate() {
        assert_eq!(slots_full[slot].descriptor, Some(expected));
        assert!(!slots_full[slot]
            .descriptor
            .is_some_and(|desc| desc.is_plugin()));
    }

    let t_gap = TrackId::from_const(1);
    model.dispatch(Command::AssignFxSlot {
        target: FxSlotTarget::Track {
            rack: r0,
            track: t_gap,
            slot: 0,
        },
        descriptor: FxDescriptorId::STOCK_FILTER,
    });
    model.dispatch(Command::AssignFxSlot {
        target: FxSlotTarget::Track {
            rack: r0,
            track: t_gap,
            slot: 2,
        },
        descriptor: FxDescriptorId::STOCK_REVERB,
    });
    model.dispatch(Command::SelectTrack(t_gap));
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectTrackType(4));
    let slots_gap = model.track(r0, t_gap).fx_slots;
    assert_eq!(slots_gap[0].descriptor, Some(FxDescriptorId::STOCK_FILTER));
    assert_eq!(
        slots_gap[1].descriptor,
        Some(FxDescriptorId::new(FxDescriptorId::PLUGIN_ID_BASE))
    );
    assert!(slots_gap[1].descriptor.is_some_and(|desc| desc.is_plugin()));
    assert_eq!(slots_gap[2].descriptor, Some(FxDescriptorId::STOCK_REVERB));

    let t_plugin = TrackId::from_const(2);
    let plugin_id = FxDescriptorId::new(FxDescriptorId::PLUGIN_ID_BASE);
    model.dispatch(Command::AssignFxSlot {
        target: FxSlotTarget::Track {
            rack: r0,
            track: t_plugin,
            slot: 0,
        },
        descriptor: plugin_id,
    });
    model.dispatch(Command::SelectTrack(t_plugin));
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectTrackType(4));
    let slots_plugin = model.track(r0, t_plugin).fx_slots;
    assert_eq!(slots_plugin[0].descriptor, Some(plugin_id));
    assert!(slots_plugin[1].is_empty());
    assert!(slots_plugin[2].is_empty());

    ui.fx_presets_open = true;
    let _ = update_ui(&mut model, &mut ui, UiMsg::OpenBpmPopup);
    assert!(ui.bpm_popup_open);
    assert!(!ui.fx_presets_open);
    ui.fx_presets_open = true;
    let _ = update_ui(&mut model, &mut ui, UiMsg::OpenScalePopup);
    assert!(ui.scale_popup_open);
    assert!(!ui.fx_presets_open);
}

#[test]
fn c39_copy_track_destination_restores_sequence_and_honors_include_seq() {
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    let r0 = RackId::ZERO;
    let t0 = TrackId::clamped(0);
    let t1 = TrackId::clamped(1);
    let t2 = TrackId::clamped(2);

    model.dispatch(Command::SetTrackSample {
        rack: r0,
        track: t0,
        sample_id: Some("src_kick.wav".to_owned()),
    });
    model.dispatch(Command::TrackVolume {
        rack: r0,
        track: t0,
        volume: 0.35,
    });
    model.dispatch(Command::TrackPan {
        rack: r0,
        track: t0,
        pan: 0.25,
    });
    model.dispatch(Command::AssignFxSlot {
        target: FxSlotTarget::Track {
            rack: r0,
            track: t0,
            slot: 0,
        },
        descriptor: FxDescriptorId::STUDIO_EQ,
    });
    model.dispatch(Command::SetPatternSwing {
        rack: r0,
        track: t0,
        pattern: 0,
        swing_pct: Some(60),
    });
    model.dispatch(Command::SetStepData {
        rack: r0,
        track: t0,
        pattern: 0,
        step: 0,
        data: StepData::trigger(50),
    });
    model.dispatch(Command::SetStepData {
        rack: r0,
        track: t0,
        pattern: 0,
        step: 1,
        data: StepData::trigger(123),
    });
    model.dispatch(Command::SetMotionLaneStep {
        rack: r0,
        track: t0,
        pattern: 0,
        lane: 0,
        step: 3,
        value: 99,
    });
    model.dispatch(Command::SetStepData {
        rack: r0,
        track: t0,
        pattern: 7,
        step: 9,
        data: StepData::trigger(88),
    });

    model.dispatch(Command::SetTrackSample {
        rack: r0,
        track: t1,
        sample_id: Some("dst_snare.wav".to_owned()),
    });
    model.dispatch(Command::TrackVolume {
        rack: r0,
        track: t1,
        volume: 1.4,
    });
    model.dispatch(Command::TrackPan {
        rack: r0,
        track: t1,
        pan: -0.5,
    });
    model.dispatch(Command::AssignFxSlot {
        target: FxSlotTarget::Track {
            rack: r0,
            track: t1,
            slot: 2,
        },
        descriptor: FxDescriptorId::STOCK_REVERB,
    });
    let mut dest_step0 = StepData::trigger(111);
    dest_step0.p_locks[0] = Some(0.4);
    let dest_step2 = StepData::trigger(77);
    model.dispatch(Command::SetPatternSwing {
        rack: r0,
        track: t1,
        pattern: 0,
        swing_pct: Some(63),
    });
    model.dispatch(Command::SetStepData {
        rack: r0,
        track: t1,
        pattern: 0,
        step: 0,
        data: dest_step0,
    });
    model.dispatch(Command::SetStepData {
        rack: r0,
        track: t1,
        pattern: 0,
        step: 2,
        data: dest_step2,
    });
    model.dispatch(Command::SetMotionLaneStep {
        rack: r0,
        track: t1,
        pattern: 0,
        lane: 0,
        step: 0,
        value: 200,
    });
    model.dispatch(Command::SetMotionLaneStep {
        rack: r0,
        track: t1,
        pattern: 0,
        lane: 0,
        step: 2,
        value: 120,
    });
    model.dispatch(Command::SetMotionLaneEnabled {
        rack: r0,
        track: t1,
        pattern: 0,
        lane: 0,
        enabled: false,
    });
    model.dispatch(Command::SetMotionLaneStep {
        rack: r0,
        track: t1,
        pattern: 0,
        lane: 1,
        step: 0,
        value: 150,
    });
    model.dispatch(Command::SetMotionLaneEnabled {
        rack: r0,
        track: t1,
        pattern: 0,
        lane: 2,
        enabled: true,
    });

    model.dispatch(Command::SetRackActivePattern {
        rack: r0,
        pattern: 1,
    });
    for track in [t0, t1] {
        model.dispatch(Command::SetTrackPatternLength {
            rack: r0,
            track,
            len: 8,
        });
        model.dispatch(Command::SetPatternSwing {
            rack: r0,
            track,
            pattern: 1,
            swing_pct: Some(55),
        });
        model.dispatch(Command::SetStepData {
            rack: r0,
            track,
            pattern: 1,
            step: 5,
            data: StepData::trigger(99),
        });
    }

    model.dispatch(Command::SetRackActivePattern {
        rack: r0,
        pattern: 2,
    });
    model.dispatch(Command::SetTrackPatternLength {
        rack: r0,
        track: t1,
        len: 12,
    });
    model.dispatch(Command::SetPatternSwing {
        rack: r0,
        track: t1,
        pattern: 2,
        swing_pct: Some(70),
    });
    model.dispatch(Command::SetStepData {
        rack: r0,
        track: t1,
        pattern: 2,
        step: 4,
        data: StepData::trigger(66),
    });

    model.dispatch(Command::SetRackActivePattern {
        rack: r0,
        pattern: 5,
    });
    model.dispatch(Command::SetTrackPatternLength {
        rack: r0,
        track: t1,
        len: 10,
    });
    model.dispatch(Command::SetStepData {
        rack: r0,
        track: t1,
        pattern: 5,
        step: 6,
        data: StepData::trigger(55),
    });

    model.dispatch(Command::SetRackActivePattern {
        rack: r0,
        pattern: 2,
    });
    model.dispatch(Command::SetTrackPatternLength {
        rack: r0,
        track: t1,
        len: 12,
    });
    assert_eq!(model.rack(r0).active_pattern, 2);
    assert_eq!(model.track(r0, t1).pattern_length, 12);

    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::OpenCopyPopup(CopyTargetKind::Track),
    );
    assert!(ui.copy_target_popup.include_seq);
    let on_plan = render_plan(&model, &ui);
    assert!(plan_has_styled_text(&on_plan, "INCLUDE SEQ: ON"));
    let _ = update_ui(&mut model, &mut ui, UiMsg::ToggleCopyIncludeSeq);
    assert!(!ui.copy_target_popup.include_seq);
    let off_plan = render_plan(&model, &ui);
    assert!(plan_has_styled_text(&off_plan, "INCLUDE SEQ: OFF"));
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectCopyDestination(1));
    assert!(ui.copy_popup.is_none());

    assert_eq!(
        model.track(r0, t1).sample_id.as_deref(),
        Some("src_kick.wav")
    );
    assert!((model.track(r0, t1).volume - 0.35).abs() < 1e-6);
    assert!((model.track(r0, t1).pan - 0.25).abs() < 1e-6);
    assert_eq!(
        model.track(r0, t1).fx_slots[0].descriptor,
        Some(FxDescriptorId::STUDIO_EQ)
    );
    assert!(model.track(r0, t1).fx_slots[2].descriptor.is_none());
    assert_eq!(model.track(r0, t1).pattern_length, 12);
    assert_eq!(model.rack(r0).active_pattern, 2);
    assert!(model.track(r0, t1).patterns[7].is_none());

    let restored_pat0 = model.track(r0, t1).pattern_or_default(0);
    assert_eq!(restored_pat0.length, DEFAULT_PATTERN_LENGTH);
    assert_eq!(restored_pat0.swing_pct, Some(63));
    assert_eq!(restored_pat0.steps[0], dest_step0);
    assert_eq!(restored_pat0.steps[1], StepData::empty());
    assert_eq!(restored_pat0.steps[2], dest_step2);
    assert_eq!(restored_pat0.motion_lanes[0][0], 200);
    assert_eq!(restored_pat0.motion_lanes[0][1], 0);
    assert_eq!(restored_pat0.motion_lanes[0][2], 120);
    assert!(!restored_pat0.motion_enabled[0]);
    assert_eq!(restored_pat0.motion_lanes[1][0], 150);
    assert!(restored_pat0.motion_enabled[1]);
    assert_eq!(restored_pat0.motion_lanes[2][0], 0);
    assert!(restored_pat0.motion_enabled[2]);
    for &enabled in &restored_pat0.motion_enabled[3..MOTION_LANE_COUNT] {
        assert!(!enabled);
    }

    let restored_pat1 = model.track(r0, t1).pattern_or_default(1);
    assert_eq!(restored_pat1.length, 8);
    assert_eq!(restored_pat1.swing_pct, Some(55));
    assert_eq!(restored_pat1.steps[5], StepData::trigger(99));

    let restored_pat2 = model.track(r0, t1).pattern_or_default(2);
    assert_eq!(restored_pat2.length, 12);
    assert_eq!(restored_pat2.swing_pct, Some(70));
    assert_eq!(restored_pat2.steps[4], StepData::trigger(66));

    let restored_pat5 = model.track(r0, t1).pattern_or_default(5);
    assert_eq!(restored_pat5.length, 10);
    assert_eq!(restored_pat5.steps[6], StepData::trigger(55));

    model.dispatch(Command::SetTrackSample {
        rack: r0,
        track: t2,
        sample_id: Some("dst_two.wav".to_owned()),
    });
    model.dispatch(Command::TrackVolume {
        rack: r0,
        track: t2,
        volume: 1.3,
    });
    model.dispatch(Command::SetStepData {
        rack: r0,
        track: t2,
        pattern: 0,
        step: 3,
        data: StepData::trigger(44),
    });
    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::OpenCopyPopup(CopyTargetKind::Track),
    );
    assert!(ui.copy_target_popup.include_seq);
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectCopyDestination(2));
    assert_eq!(
        model.track(r0, t2).sample_id.as_deref(),
        Some("src_kick.wav")
    );
    assert!((model.track(r0, t2).volume - 0.35).abs() < 1e-6);
    assert_eq!(model.track(r0, t2).pattern_length, 8);
    assert!(!model.track(r0, t2).pattern_or_default(0).steps[3].active);
    assert_eq!(
        model.track(r0, t2).pattern_or_default(0).steps[0],
        StepData::trigger(50)
    );
    assert_eq!(
        model.track(r0, t2).pattern_or_default(0).steps[1],
        StepData::trigger(123)
    );
    assert_eq!(
        model.track(r0, t2).pattern_or_default(7).steps[9],
        StepData::trigger(88)
    );
    assert!(model.track(r0, t2).patterns[2].is_none());
    assert!(model.track(r0, t2).patterns[5].is_none());
}

#[test]
fn c39_copy_rack_destination_restores_sequence_and_honors_include_seq() {
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    let r0 = RackId::ZERO;
    let r2 = RackId::clamped(2);
    let r3 = RackId::clamped(3);
    let t0 = TrackId::clamped(0);
    let t1 = TrackId::clamped(1);
    let t2 = TrackId::clamped(2);
    let t15 = TrackId::clamped(15);

    model.dispatch(Command::RackVolume {
        rack: r0,
        volume: 0.4,
    });
    model.dispatch(Command::SetTrackSample {
        rack: r0,
        track: t0,
        sample_id: Some("rack_src_0.wav".to_owned()),
    });
    model.dispatch(Command::TrackVolume {
        rack: r0,
        track: t0,
        volume: 0.22,
    });
    model.dispatch(Command::SetStepData {
        rack: r0,
        track: t0,
        pattern: 0,
        step: 0,
        data: StepData::trigger(41),
    });
    model.dispatch(Command::SetTrackSample {
        rack: r0,
        track: t1,
        sample_id: Some("rack_src_1.wav".to_owned()),
    });
    model.dispatch(Command::TrackVolume {
        rack: r0,
        track: t1,
        volume: 0.27,
    });
    model.dispatch(Command::SetStepData {
        rack: r0,
        track: t2,
        pattern: 7,
        step: 3,
        data: StepData::trigger(66),
    });
    model.dispatch(Command::SetRackActivePattern {
        rack: r0,
        pattern: 1,
    });

    model.dispatch(Command::RackVolume {
        rack: r2,
        volume: 0.9,
    });
    model.dispatch(Command::SetRackActivePattern {
        rack: r2,
        pattern: 3,
    });
    model.dispatch(Command::SetTrackPatternLength {
        rack: r2,
        track: t0,
        len: 12,
    });
    let mut rack_step = StepData::trigger(120);
    rack_step.p_locks[1] = Some(0.75);
    model.dispatch(Command::SetPatternSwing {
        rack: r2,
        track: t0,
        pattern: 3,
        swing_pct: Some(64),
    });
    model.dispatch(Command::SetStepData {
        rack: r2,
        track: t0,
        pattern: 3,
        step: 0,
        data: rack_step,
    });
    model.dispatch(Command::SetMotionLaneStep {
        rack: r2,
        track: t0,
        pattern: 3,
        lane: 0,
        step: 0,
        value: 220,
    });
    model.dispatch(Command::SetMotionLaneEnabled {
        rack: r2,
        track: t0,
        pattern: 3,
        lane: 0,
        enabled: false,
    });
    model.dispatch(Command::SetMotionLaneStep {
        rack: r2,
        track: t0,
        pattern: 3,
        lane: 1,
        step: 0,
        value: 180,
    });
    model.dispatch(Command::SetMotionLaneEnabled {
        rack: r2,
        track: t0,
        pattern: 3,
        lane: 2,
        enabled: true,
    });
    model.dispatch(Command::SetRackActivePattern {
        rack: r2,
        pattern: 2,
    });
    model.dispatch(Command::SetTrackPatternLength {
        rack: r2,
        track: t0,
        len: 10,
    });
    model.dispatch(Command::SetStepData {
        rack: r2,
        track: t0,
        pattern: 2,
        step: 4,
        data: StepData::trigger(55),
    });
    model.dispatch(Command::SetRackActivePattern {
        rack: r2,
        pattern: 3,
    });
    model.dispatch(Command::SetTrackPatternLength {
        rack: r2,
        track: t0,
        len: 12,
    });
    model.dispatch(Command::SetTrackSample {
        rack: r2,
        track: t1,
        sample_id: Some("dst_rack_1.wav".to_owned()),
    });
    model.dispatch(Command::TrackVolume {
        rack: r2,
        track: t1,
        volume: 1.1,
    });
    model.dispatch(Command::SetPatternSwing {
        rack: r2,
        track: t1,
        pattern: 0,
        swing_pct: Some(66),
    });
    model.dispatch(Command::SetStepData {
        rack: r2,
        track: t1,
        pattern: 0,
        step: 2,
        data: StepData::trigger(91),
    });
    model.dispatch(Command::SetStepData {
        rack: r2,
        track: t15,
        pattern: 0,
        step: 7,
        data: StepData::trigger(33),
    });
    assert_eq!(model.rack(r2).active_pattern, 3);
    assert_eq!(model.track(r2, t0).pattern_length, 12);

    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::OpenCopyPopup(CopyTargetKind::Rack),
    );
    assert!(ui.copy_target_popup.include_seq);
    let _ = update_ui(&mut model, &mut ui, UiMsg::ToggleCopyIncludeSeq);
    assert!(!ui.copy_target_popup.include_seq);
    let off_plan = render_plan(&model, &ui);
    assert!(plan_has_styled_text(&off_plan, "INCLUDE SEQ: OFF"));
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectCopyDestination(2));
    assert!(ui.copy_popup.is_none());

    assert_eq!(model.rack(r2).active_pattern, 3);
    assert!((model.rack(r2).volume - 0.4).abs() < 1e-6);
    assert_eq!(
        model.track(r2, t0).sample_id.as_deref(),
        Some("rack_src_0.wav")
    );
    assert!((model.track(r2, t0).volume - 0.22).abs() < 1e-6);
    assert_eq!(
        model.track(r2, t1).sample_id.as_deref(),
        Some("rack_src_1.wav")
    );
    assert!((model.track(r2, t1).volume - 0.27).abs() < 1e-6);
    assert_eq!(model.track(r2, t0).pattern_length, 12);
    assert!(model.track(r2, t0).patterns[0].is_none());
    assert!(model.track(r2, t2).patterns[7].is_none());

    let pat2 = model.track(r2, t0).pattern_or_default(2);
    assert_eq!(pat2.length, 10);
    assert_eq!(pat2.steps[4], StepData::trigger(55));

    let pat3 = model.track(r2, t0).pattern_or_default(3);
    assert_eq!(pat3.length, 12);
    assert_eq!(pat3.swing_pct, Some(64));
    assert_eq!(pat3.steps[0], rack_step);
    assert_eq!(pat3.motion_lanes[0][0], 220);
    assert!(!pat3.motion_enabled[0]);
    assert_eq!(pat3.motion_lanes[1][0], 180);
    assert!(pat3.motion_enabled[1]);
    assert_eq!(pat3.motion_lanes[2][0], 0);
    assert!(pat3.motion_enabled[2]);

    let pat_t1 = model.track(r2, t1).pattern_or_default(0);
    assert_eq!(pat_t1.length, DEFAULT_PATTERN_LENGTH);
    assert_eq!(pat_t1.swing_pct, Some(66));
    assert_eq!(pat_t1.steps[2], StepData::trigger(91));
    assert_eq!(
        model.track(r2, t15).pattern_or_default(0).steps[7],
        StepData::trigger(33)
    );

    model.dispatch(Command::SetRackActivePattern {
        rack: r3,
        pattern: 4,
    });
    model.dispatch(Command::SetTrackSample {
        rack: r3,
        track: t0,
        sample_id: Some("dst_rack3.wav".to_owned()),
    });
    model.dispatch(Command::TrackVolume {
        rack: r3,
        track: t0,
        volume: 1.5,
    });
    model.dispatch(Command::SetStepData {
        rack: r3,
        track: t0,
        pattern: 0,
        step: 1,
        data: StepData::trigger(99),
    });
    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::OpenCopyPopup(CopyTargetKind::Rack),
    );
    assert!(ui.copy_target_popup.include_seq);
    let on_plan = render_plan(&model, &ui);
    assert!(plan_has_styled_text(&on_plan, "INCLUDE SEQ: ON"));
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectCopyDestination(3));
    assert_eq!(model.rack(r3).active_pattern, 1);
    assert!((model.rack(r3).volume - 0.4).abs() < 1e-6);
    assert_eq!(
        model.track(r3, t0).sample_id.as_deref(),
        Some("rack_src_0.wav")
    );
    assert!((model.track(r3, t0).volume - 0.22).abs() < 1e-6);
    assert_eq!(
        model.track(r3, t0).pattern_or_default(0).steps[0],
        StepData::trigger(41)
    );
    assert!(!model.track(r3, t0).pattern_or_default(0).steps[1].active);
    assert!(model.track(r3, t0).patterns[3].is_none());
    assert_eq!(
        model.track(r3, t2).pattern_or_default(7).steps[3],
        StepData::trigger(66)
    );
}

#[test]
fn c39_filtered_sample_browser_covers_filtered_index_mapping_and_controls() {
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    let r0 = RackId::ZERO;
    let t0 = TrackId::ZERO;

    let _ = update_ui(&mut model, &mut ui, UiMsg::OpenSampleBrowser);
    assert_eq!(model.active_screen(), ScreenId::SampleBrowser);
    model.dispatch(Command::SetTrackSample {
        rack: r0,
        track: t0,
        sample_id: Some("initial.wav".to_owned()),
    });
    model.dispatch(Command::SetBrowserEntries(vec![
        BrowserEntry::sample("kick_a.wav", "KICK_A.WAV", 100, 44_100, 2),
        BrowserEntry::sample("snare_1.wav", "SNARE_1.WAV", 110, 44_100, 2),
        BrowserEntry::sample("snare_2.wav", "SNARE_2.WAV", 120, 44_100, 2),
        BrowserEntry::sample("snare_3.wav", "SNARE_3.WAV", 130, 44_100, 2),
        BrowserEntry::sample("snare_4.wav", "SNARE_4.WAV", 140, 44_100, 2),
        BrowserEntry::sample("snare_5.wav", "SNARE_5.WAV", 150, 44_100, 2),
        BrowserEntry::sample("kick_b.wav", "KICK_B.WAV", 420, 44_100, 2),
        BrowserEntry::dir("folder_kick", "FOLDER_KICK"),
    ]));

    let initial_plan = render_plan(&model, &ui);
    assert!(plan_has_styled_text(&initial_plan, "8 ITEMS"));
    assert!(plan_has_header_strong(&initial_plan, "KICK_A.WAV"));
    assert!(plan_has_styled_text(
        &initial_plan,
        "WAV \u{00b7} 100ms \u{00b7} 2ch"
    ));
    for row in 0..5usize {
        assert!(initial_plan
            .hit_targets
            .iter()
            .any(|t| t.action == UiMsg::SelectBrowserCursor(row)));
    }
    assert!(!initial_plan
        .hit_targets
        .iter()
        .any(|t| matches!(&t.action, UiMsg::SelectBrowserCursor(n) if *n >= 5)));

    model.dispatch(Command::SetBrowserCursor(6));
    let second_page = render_plan(&model, &ui);
    assert!(plan_has_header_strong(&second_page, "KICK_B.WAV"));
    for row in 5..8usize {
        assert!(second_page
            .hit_targets
            .iter()
            .any(|t| t.action == UiMsg::SelectBrowserCursor(row)));
    }
    assert!(!second_page
        .hit_targets
        .iter()
        .any(|t| t.action == UiMsg::SelectBrowserCursor(0)));

    model.dispatch(Command::SetBrowserSearchQuery("snare".to_owned()));
    let snare_plan = render_plan(&model, &ui);
    assert!(plan_has_styled_text(&snare_plan, "5 ITEMS"));
    for row in 0..5usize {
        assert!(snare_plan
            .hit_targets
            .iter()
            .any(|t| t.action == UiMsg::SelectBrowserCursor(row)));
    }
    assert!(!snare_plan
        .hit_targets
        .iter()
        .any(|t| t.action == UiMsg::SelectBrowserCursor(5)));
    let snare_row4 = snare_plan
        .hit_targets
        .iter()
        .find(|t| t.action == UiMsg::SelectBrowserCursor(4));
    assert!(snare_row4.is_some());
    if let Some(target) = snare_row4 {
        let cx = (i32::from(target.rect.x) + i32::from(target.rect.w / 2)).max(0) as u16;
        let cy = (i32::from(target.rect.y) + i32::from(target.rect.h / 2)).max(0) as u16;
        let pt = TouchPoint::new_clamped(cx, cy);
        let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(pt));
        let _ = update_ui(&mut model, &mut ui, UiMsg::TouchUp(pt));
    }
    assert_eq!(model.sample_browser().cursor, 4);
    let snare_selected = render_plan(&model, &ui);
    assert!(plan_has_header_strong(&snare_selected, "SNARE_5.WAV"));
    assert!(plan_has_styled_text(
        &snare_selected,
        "WAV \u{00b7} 150ms \u{00b7} 2ch"
    ));

    model.dispatch(Command::SetBrowserSearchQuery("kick".to_owned()));
    let kick_plan = render_plan(&model, &ui);
    assert!(plan_has_styled_text(&kick_plan, "3 ITEMS"));
    assert!(plan_has_styled_text(&kick_plan, "FILTER: kick"));
    for row in 0..3usize {
        assert!(kick_plan
            .hit_targets
            .iter()
            .any(|t| t.action == UiMsg::SelectBrowserCursor(row)));
    }
    assert!(!kick_plan
        .hit_targets
        .iter()
        .any(|t| matches!(&t.action, UiMsg::SelectBrowserCursor(n) if *n >= 3)));
    let kick_row1 = kick_plan
        .hit_targets
        .iter()
        .find(|t| t.action == UiMsg::SelectBrowserCursor(1));
    assert!(kick_row1.is_some());
    if let Some(target) = kick_row1 {
        let cx = (i32::from(target.rect.x) + i32::from(target.rect.w / 2)).max(0) as u16;
        let cy = (i32::from(target.rect.y) + i32::from(target.rect.h / 2)).max(0) as u16;
        let pt = TouchPoint::new_clamped(cx, cy);
        let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(pt));
        let _ = update_ui(&mut model, &mut ui, UiMsg::TouchUp(pt));
    }
    assert_eq!(model.sample_browser().cursor, 1);
    let kick_selected = render_plan(&model, &ui);
    assert!(plan_has_header_strong(&kick_selected, "KICK_B.WAV"));
    assert!(plan_has_styled_text(
        &kick_selected,
        "WAV \u{00b7} 420ms \u{00b7} 2ch"
    ));

    let _ = update_ui(&mut model, &mut ui, UiMsg::TurnKnob { col: 5, delta: -1 });
    assert_eq!(model.sample_browser().cursor, 0);
    let _ = update_ui(&mut model, &mut ui, UiMsg::TurnKnob { col: 5, delta: 1 });
    assert_eq!(model.sample_browser().cursor, 1);
    let _ = update_ui(&mut model, &mut ui, UiMsg::ScrollBrowser(5));
    assert_eq!(model.sample_browser().cursor, 2);
    let _ = update_ui(&mut model, &mut ui, UiMsg::ScrollBrowser(-5));
    assert_eq!(model.sample_browser().cursor, 0);
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectorStep(1));
    assert_eq!(model.sample_browser().cursor, 1);
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectorStep(-1));
    assert_eq!(model.sample_browser().cursor, 0);

    let _ = update_ui(&mut model, &mut ui, UiMsg::ToggleBrowserPreview);
    assert!(model.sample_browser().preview_active);
    let preview_on = render_plan(&model, &ui);
    assert!(plan_has_styled_text(&preview_on, "AUDITION: PLAYING"));
    let _ = update_ui(&mut model, &mut ui, UiMsg::ToggleBrowserPreview);
    assert!(!model.sample_browser().preview_active);
    let preview_off = render_plan(&model, &ui);
    assert!(plan_has_styled_text(&preview_off, "AUDITION"));

    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectBrowserCursor(1));
    let load_mapped = update_ui(&mut model, &mut ui, UiMsg::BrowserLoadSelected);
    assert!(!load_mapped.request_browser_refresh);
    assert_eq!(model.sample_browser().cursor, 1);
    assert_eq!(model.track(r0, t0).sample_id.as_deref(), Some("kick_b.wav"));
    assert_eq!(model.active_screen(), ScreenId::SampleBrowser);

    model.dispatch(Command::SetBrowserSearchQuery("kick_a".to_owned()));
    let load_same_index = update_ui(&mut model, &mut ui, UiMsg::BrowserLoadSelected);
    assert!(!load_same_index.request_browser_refresh);
    assert_eq!(model.sample_browser().cursor, 0);
    assert_eq!(model.track(r0, t0).sample_id.as_deref(), Some("kick_a.wav"));
    let enter_sample = update_ui(&mut model, &mut ui, UiMsg::BrowserEnterSelectedDir);
    assert!(!enter_sample.request_browser_refresh);
    assert_eq!(model.sample_browser().current_path, "");

    model.dispatch(Command::SetBrowserSearchQuery("kick".to_owned()));
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectBrowserCursor(1));
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectorPush);
    assert_eq!(model.track(r0, t0).sample_id.as_deref(), Some("kick_b.wav"));
    assert_eq!(model.sample_browser().cursor, 1);

    model.dispatch(Command::SetBrowserCursor(5));
    let invalid_filtered = render_plan(&model, &ui);
    assert!(plan_has_styled_text(&invalid_filtered, "3 ITEMS"));
    assert!(plan_has_styled_text(&invalid_filtered, "NO SELECTION"));
    assert!(plan_has_styled_text(
        &invalid_filtered,
        "Select an item to load"
    ));
    assert!(!invalid_filtered.commands.iter().any(|cmd| {
        matches!(
            cmd,
            DrawCmd::StyledText { text, style, .. }
                if *style == UiTextStyle::BodyStrong
                    && (text == "KICK_A.WAV"
                        || text == "KICK_B.WAV"
                        || text == "FOLDER_KICK")
        )
    }));
    let _ = update_ui(&mut model, &mut ui, UiMsg::ScrollBrowser(5));
    assert_eq!(model.sample_browser().cursor, 2);

    model.dispatch(Command::SetBrowserSearchQuery("folder".to_owned()));
    let folder_plan = render_plan(&model, &ui);
    assert!(plan_has_styled_text(&folder_plan, "1 ITEMS"));
    assert!(plan_has_header_strong(&folder_plan, "FOLDER_KICK"));
    assert!(plan_has_styled_text(&folder_plan, "FOLDER"));
    assert!(plan_has_styled_text(&folder_plan, "OPEN FOLDER"));
    let enter_dir = update_ui(&mut model, &mut ui, UiMsg::BrowserEnterSelectedDir);
    assert!(enter_dir.request_browser_refresh);
    assert_eq!(model.sample_browser().current_path, "FOLDER_KICK");
    assert_eq!(model.sample_browser().cursor, 0);
    let nav_up = update_ui(&mut model, &mut ui, UiMsg::BrowserNavigateUp);
    assert!(nav_up.request_browser_refresh);
    assert_eq!(model.sample_browser().current_path, "");

    let load_dir = update_ui(&mut model, &mut ui, UiMsg::BrowserLoadSelected);
    assert!(load_dir.request_browser_refresh);
    assert_eq!(model.sample_browser().current_path, "FOLDER_KICK");
    let _ = update_ui(&mut model, &mut ui, UiMsg::BrowserNavigateUp);
    assert_eq!(model.sample_browser().current_path, "");

    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectorPush);
    assert_eq!(model.sample_browser().current_path, "FOLDER_KICK");
    let _ = update_ui(&mut model, &mut ui, UiMsg::BrowserNavigateUp);
    assert_eq!(model.sample_browser().current_path, "");

    model.dispatch(Command::SetBrowserSearchQuery("zzz_no_match".to_owned()));
    let empty_plan = render_plan(&model, &ui);
    assert!(plan_has_styled_text(&empty_plan, "0 ITEMS"));
    assert!(plan_has_styled_text(
        &empty_plan,
        "EMPTY FOLDER OR NO MATCHES \u{00b7} TAP [.. UP] OR [INT/USB]"
    ));
    assert!(plan_has_styled_text(&empty_plan, "NO SELECTION"));
    assert!(plan_has_styled_text(&empty_plan, "Select an item to load"));
    assert!(plan_has_styled_text(&empty_plan, "LOAD"));
    assert!(!empty_plan
        .hit_targets
        .iter()
        .any(|t| matches!(&t.action, UiMsg::SelectBrowserCursor(_))));
    let _ = update_ui(&mut model, &mut ui, UiMsg::ScrollBrowser(5));
    assert_eq!(model.sample_browser().cursor, 0);
    let _ = update_ui(&mut model, &mut ui, UiMsg::TurnKnob { col: 5, delta: 1 });
    assert_eq!(model.sample_browser().cursor, 0);
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectorStep(1));
    assert_eq!(model.sample_browser().cursor, 0);
    let empty_enter = update_ui(&mut model, &mut ui, UiMsg::BrowserEnterSelectedDir);
    assert!(!empty_enter.request_browser_refresh);
    assert_eq!(model.sample_browser().current_path, "");

    model.dispatch(Command::SetBrowserEntries(Vec::new()));
    assert!(model.sample_browser().entries.is_empty());
    let before_empty_load = model.track(r0, t0).sample_id.clone();
    let empty_load = update_ui(&mut model, &mut ui, UiMsg::BrowserLoadSelected);
    assert!(!empty_load.request_browser_refresh);
    assert_eq!(model.track(r0, t0).sample_id, before_empty_load);
    let empty_dir = update_ui(&mut model, &mut ui, UiMsg::BrowserEnterSelectedDir);
    assert!(!empty_dir.request_browser_refresh);
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectorPush);
    assert_eq!(model.track(r0, t0).sample_id, before_empty_load);
}

#[test]
fn c39_select_track_type_clap_guard_leaves_or_fills_fx_slots() {
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    let r0 = RackId::ZERO;
    let t0 = TrackId::clamped(0);
    let t1 = TrackId::clamped(1);
    let t2 = TrackId::clamped(2);
    let stock = [
        FxDescriptorId::STOCK_FILTER,
        FxDescriptorId::STOCK_TAPE_DELAY,
        FxDescriptorId::STOCK_REVERB,
    ];
    for (slot, descriptor) in stock.iter().copied().enumerate() {
        model.dispatch(Command::AssignFxSlot {
            target: FxSlotTarget::Track {
                rack: r0,
                track: t0,
                slot: slot as u8,
            },
            descriptor,
        });
    }
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectTrackType(4));
    for (slot, descriptor) in stock.iter().copied().enumerate() {
        assert_eq!(
            model.track(r0, t0).fx_slots[slot].descriptor,
            Some(descriptor)
        );
        assert!(!model.track(r0, t0).fx_slots[slot]
            .descriptor
            .is_some_and(|desc| desc.is_plugin()));
    }

    model.dispatch(Command::SelectTrack(t1));
    let plugin_id = clap_descriptor_id("org.example.synth");
    model.dispatch(Command::AssignFxSlot {
        target: FxSlotTarget::Track {
            rack: r0,
            track: t1,
            slot: 0,
        },
        descriptor: plugin_id,
    });
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectTrackType(4));
    assert_eq!(model.track(r0, t1).fx_slots[0].descriptor, Some(plugin_id));
    assert!(model.track(r0, t1).fx_slots[1].descriptor.is_none());
    assert!(model.track(r0, t1).fx_slots[2].descriptor.is_none());

    model.dispatch(Command::SelectTrack(t2));
    model.dispatch(Command::AssignFxSlot {
        target: FxSlotTarget::Track {
            rack: r0,
            track: t2,
            slot: 0,
        },
        descriptor: FxDescriptorId::STOCK_FILTER,
    });
    model.dispatch(Command::AssignFxSlot {
        target: FxSlotTarget::Track {
            rack: r0,
            track: t2,
            slot: 2,
        },
        descriptor: FxDescriptorId::STOCK_REVERB,
    });
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectTrackType(4));
    assert_eq!(
        model.track(r0, t2).fx_slots[0].descriptor,
        Some(FxDescriptorId::STOCK_FILTER)
    );
    assert_eq!(
        model.track(r0, t2).fx_slots[1].descriptor,
        Some(FxDescriptorId::new(FxDescriptorId::PLUGIN_ID_BASE))
    );
    assert!(model.track(r0, t2).fx_slots[1]
        .descriptor
        .is_some_and(|desc| desc.is_plugin()));
    assert_eq!(
        model.track(r0, t2).fx_slots[2].descriptor,
        Some(FxDescriptorId::STOCK_REVERB)
    );
}

#[test]
fn c39_open_bpm_and_scale_popup_clear_fx_presets() {
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    ui.fx_presets_open = true;
    let _ = update_ui(&mut model, &mut ui, UiMsg::OpenBpmPopup);
    assert!(ui.bpm_popup_open);
    assert!(!ui.fx_presets_open);
    ui.fx_presets_open = true;
    let _ = update_ui(&mut model, &mut ui, UiMsg::OpenScalePopup);
    assert!(ui.scale_popup_open);
    assert!(!ui.fx_presets_open);
}

#[test]
fn bm04_home_dual_split_focus_and_selector_routing() {
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    let build_pro_render_plan = |model: &AppModel, ui: &UiState| -> RenderPlan {
        render_plan(model, ui)
    };

    // 1) Switch Home into DualSplit; default focus is the Tracks pane.
    let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Home));
    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::SetHomeViewMode(HomeViewMode::DualSplit),
    );
    assert_eq!(model.active_screen(), ScreenId::Home);
    assert_eq!(ui.home_mode, HomeViewMode::DualSplit);
    assert!(!model.rack_layer_view());
    assert_eq!(model.focus().focused_rack, RackId::ZERO);
    assert_eq!(model.focus().selected_track, TrackId::ZERO);

    // 2) Toggle HomePanelFocus via UiMsg::ToggleRackLayerView ...
    let _ = update_ui(&mut model, &mut ui, UiMsg::ToggleRackLayerView);
    assert_eq!(ui.home_mode, HomeViewMode::DualSplit);
    assert!(model.rack_layer_view());

    // ... and via touch coordinates on the Tracks pane vs the Racks pane.
    let tracks_pt = TouchPoint::new_clamped(454, 360);
    let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(tracks_pt));
    let _ = update_ui(&mut model, &mut ui, UiMsg::TouchUp(tracks_pt));
    assert_eq!(ui.home_mode, HomeViewMode::DualSplit);
    assert!(!model.rack_layer_view());
    assert_eq!(model.focus().selected_track, TrackId::ZERO);

    let racks_pt = TouchPoint::new_clamped(250, 350);
    let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(racks_pt));
    let _ = update_ui(&mut model, &mut ui, UiMsg::TouchUp(racks_pt));
    assert_eq!(ui.home_mode, HomeViewMode::DualSplit);
    assert!(model.rack_layer_view());
    assert_eq!(model.focus().focused_rack, RackId::from_const(2));

    // 3) Rotate the Selector knob in Racks focus: focused_rack moves, track stays.
    let rack_before = model.focus().focused_rack;
    let track_before = model.focus().selected_track;
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectorStep(2));
    assert_eq!(model.focus().focused_rack, RackId::from_const(4));
    assert_ne!(model.focus().focused_rack, rack_before);
    assert_eq!(model.focus().selected_track, track_before);

    // Switch to Tracks focus via ToggleRackLayerView and rotate the Selector knob:
    // selected_track moves while focused_rack stays unchanged.
    let _ = update_ui(&mut model, &mut ui, UiMsg::ToggleRackLayerView);
    assert_eq!(ui.home_mode, HomeViewMode::DualSplit);
    assert!(!model.rack_layer_view());

    let rack_before = model.focus().focused_rack;
    let track_before = model.focus().selected_track;
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectorStep(3));
    assert_eq!(model.focus().selected_track, TrackId::from_const(3));
    assert_ne!(model.focus().selected_track, track_before);
    assert_eq!(model.focus().focused_rack, rack_before);

    // 4) Render both focus states and verify non-empty commands.
    let tracks_plan = build_pro_render_plan(&model, &ui);
    assert!(!tracks_plan.commands.is_empty());

    let _ = update_ui(&mut model, &mut ui, UiMsg::ToggleRackLayerView);
    assert!(model.rack_layer_view());
    let racks_plan = build_pro_render_plan(&model, &ui);
    assert!(!racks_plan.commands.is_empty());
}
