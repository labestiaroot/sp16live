#![forbid(unsafe_code)]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use sp16_core::{PadMode, RackId, ScreenId, SurfaceAction, TouchPoint, TrackId};
use sp16_model::{
    clap_descriptor_id, AppModel, BrowserEntry, ClapPluginDescriptor, ClapPluginKind, Command,
    FxCategoryChip, FxDescriptorId, FxPickerTab, FxSlotTarget, LaunchMode, MixerLevel,
    PatternLaunchScope, ScaleType, CLAP_REMOTE_CONTROL_COUNT,
};
use sp16_ui::{
    update_ui, view_ui, BusesSubTab, ConfirmDialogKind, CopyTargetKind, DragKind, HomeViewMode,
    KeyboardTarget, RenderPlan, TelemetrySnapshot, UiMsg, UiState, UtilityPage,
};

fn render_plan(model: &AppModel, ui: &UiState) -> RenderPlan {
    let snap = model.snapshot();
    let tel = TelemetrySnapshot::from_snapshot(&snap);
    view_ui(&snap, &tel, ui)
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
    let report = model.last_prj_report().expect("prj compat report recorded");
    assert!(report.warnings.len() >= 10);
    assert!(report.warnings.iter().any(|w| w.contains("Concurrent")));
    assert!(report.warnings.iter().any(|w| w.contains("polymeter")));
    assert!(report.warnings.iter().any(|w| w.contains("FX3")));
    assert!(report.warnings.iter().any(|w| w.contains("SEND A")));
    assert!(report.warnings.iter().any(|w| w.contains("SEND B")));
    assert!(report.warnings.iter().any(|w| w.contains("MASTER")));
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
        rack: RackId::new(1).unwrap(),
        muted: true,
    });
    model.dispatch(Command::TrackSolo {
        rack: r0,
        track: TrackId::new(2).unwrap(),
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
