#![forbid(unsafe_code)]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use sp16_core::{PadMode, RackId, ScreenId, SurfaceAction, TrackId};
use sp16_model::{
    clap_descriptor_id, AppModel, BrowserEntry, ClapPluginDescriptor, ClapPluginKind, Command,
    FxDescriptorId, FxSlotTarget, LaunchMode, MixerLevel, PatternLaunchScope,
    CLAP_REMOTE_CONTROL_COUNT,
};
use sp16_ui::{
    update_ui, view_ui, BusesSubTab, HomeViewMode, RenderPlan, TelemetrySnapshot, UiMsg, UiState,
    UtilityPage,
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
