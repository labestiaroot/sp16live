//! Regression coverage for PR #45 (Cartographer Audit Batch S-10 Part 2).

use sp16_core::{PadMode, RackId, RackLayer, ScreenId, TouchPoint, TrackId};
use sp16_model::{
    AppModel, ClapPluginDescriptor, ClapPluginKind, Command, FxDescriptorId, FxSlotTarget,
    PresetEntry, UtilityTab,
};
use sp16_ui::msg::ModSubTab;
use sp16_ui::{
    update_ui, view, view_ui, DrawCmd, KeyboardTarget, MidiAs1SubTab, MixerViewMode, RectI16,
    RenderPlan, TelemetrySnapshot, TrackChainNode, UiIcon, UiMsg, UiState,
};

const R0: RackId = RackId::from_const(0);
const T0: TrackId = TrackId::from_const(0);

fn render_plan(model: &AppModel, ui: &UiState) -> RenderPlan {
    let snap = model.snapshot();
    let tel = TelemetrySnapshot::from_snapshot(&snap);
    view_ui(&snap, &tel, ui)
}

fn send(model: &mut AppModel, ui: &mut UiState, msg: UiMsg) {
    let _ = update_ui(model, ui, msg);
}

fn center(rect: RectI16) -> TouchPoint {
    TouchPoint::new_clamped(
        (rect.x + rect.w as i16 / 2) as u16,
        (rect.y + rect.h as i16 / 2) as u16,
    )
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

fn need_rect(plan: &RenderPlan, action: &UiMsg, label: &str) -> Result<RectI16, String> {
    find_action_rect(plan, action).ok_or_else(|| format!("missing target {label}"))
}

fn find_compact_matching(
    plan: &RenderPlan,
    pred: impl Fn(&UiMsg) -> bool,
) -> Option<(RectI16, UiMsg)> {
    plan.compact_hit_targets
        .iter()
        .rev()
        .find(|t| pred(&t.action))
        .map(|t| (t.rect, t.action.clone()))
}

fn plan_has_text(plan: &RenderPlan, needle: &str) -> bool {
    plan.commands.iter().any(|cmd| match cmd {
        DrawCmd::TextLabel { text, .. } | DrawCmd::StyledText { text, .. } => text.contains(needle),
        _ => false,
    })
}

#[test]
fn s10_08_send_pre_post_is_backed_by_model_truth() -> Result<(), String> {
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    send(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Mixer));
    let plan = render_plan(&model, &ui);
    assert!(plan_has_text(&plan, "SND A: POST"));
    assert!(plan_has_text(&plan, "SND B: POST"));

    let a_rect = need_rect(&plan, &UiMsg::ToggleSendAPost, "SND A toggle")?;
    send(&mut model, &mut ui, UiMsg::TouchDown(center(a_rect)));
    assert!(!model.send_a_post());
    assert!(!model.snapshot().send_a_post);
    assert!(plan_has_text(&render_plan(&model, &ui), "SND A: PRE"));
    assert!(plan_has_text(&view(&model.snapshot()), "SND A: PRE"));

    let b_rect = need_rect(&plan, &UiMsg::ToggleSendBPost, "SND B toggle")?;
    send(&mut model, &mut ui, UiMsg::TouchDown(center(b_rect)));
    assert!(!model.send_b_post());
    assert!(!model.snapshot().send_b_post);
    assert!(plan_has_text(&render_plan(&model, &ui), "SND B: PRE"));
    Ok(())
}

#[test]
fn s10_09_motion_record_buttons_use_dedicated_motion_state() -> Result<(), String> {
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    send(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Sequencer));
    let seq_plan = render_plan(&model, &ui);
    assert!(find_action_rect(&seq_plan, &UiMsg::WaveEditToggleRecord).is_none());
    let rec_rect = need_rect(&seq_plan, &UiMsg::ToggleMotionRecord, "Sequencer REC")?;
    send(&mut model, &mut ui, UiMsg::TouchDown(center(rec_rect)));
    assert!(model.motion_rec_armed());
    assert!(!model.wave_edit().recording);

    send(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::TrackView));
    let track_plan = render_plan(&model, &ui);
    let motion_rect = need_rect(&track_plan, &UiMsg::ToggleMotionRecord, "Track Motion REC")?;
    send(&mut model, &mut ui, UiMsg::TouchDown(center(motion_rect)));
    assert!(!model.motion_rec_armed());
    assert!(!model.wave_edit().recording);
    Ok(())
}

#[test]
fn s10_10_mod_matrix_amount_is_editable_separately_from_enable() -> Result<(), String> {
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    send(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::TrackView));
    send(
        &mut model,
        &mut ui,
        UiMsg::SelectTrackChainNode(TrackChainNode::Lfo),
    );

    let plan = render_plan(&model, &ui);
    let en_rect = need_rect(&plan, &UiMsg::ToggleModSlot(0), "Mod slot enable")?;
    send(&mut model, &mut ui, UiMsg::TouchDown(center(en_rect)));
    assert!(model.track(R0, T0).mod_matrix[0].enabled);
    let enabled_amount = model.track(R0, T0).mod_matrix[0].amount;

    let plan = render_plan(&model, &ui);
    let (plus_rect, plus_msg) = find_compact_matching(
        &plan,
        |m| matches!(m, UiMsg::AdjustModSlotAmount { slot: 0, delta } if *delta > 0.0),
    )
    .ok_or_else(|| "missing Mod Matrix amount increment control".to_owned())?;
    assert!(!en_rect.intersects(plus_rect));
    assert_eq!(plan.hit_test(center(plus_rect)), Some(plus_msg));
    send(&mut model, &mut ui, UiMsg::TouchDown(center(plus_rect)));
    assert!(model.track(R0, T0).mod_matrix[0].amount > enabled_amount);

    let plan = render_plan(&model, &ui);
    let (minus_rect, minus_msg) = find_compact_matching(
        &plan,
        |m| matches!(m, UiMsg::AdjustModSlotAmount { slot: 0, delta } if *delta < 0.0),
    )
    .ok_or_else(|| "missing Mod Matrix amount decrement control".to_owned())?;
    assert_eq!(plan.hit_test(center(minus_rect)), Some(minus_msg));
    let before = model.track(R0, T0).mod_matrix[0].amount;
    send(&mut model, &mut ui, UiMsg::TouchDown(center(minus_rect)));
    assert!(model.track(R0, T0).mod_matrix[0].amount < before);
    Ok(())
}

#[test]
fn s10_11_midi_subtabs_switch_and_utility_button_navigates() -> Result<(), String> {
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    send(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::TrackView));
    send(
        &mut model,
        &mut ui,
        UiMsg::SelectTrackChainNode(TrackChainNode::Lfo),
    );
    send(&mut model, &mut ui, UiMsg::SetModSubTab(ModSubTab::MidiAs1));

    for tab in MidiAs1SubTab::ALL {
        let plan = render_plan(&model, &ui);
        assert!(find_action_rect(&plan, &UiMsg::SetMidiAs1SubTab(tab)).is_some());
    }

    let plan = render_plan(&model, &ui);
    let cc1 = need_rect(
        &plan,
        &UiMsg::SetMidiAs1SubTab(MidiAs1SubTab::Cc1),
        "CC1 tab",
    )?;
    send(&mut model, &mut ui, UiMsg::TouchDown(center(cc1)));
    assert_eq!(ui.midi_as1_subtab, MidiAs1SubTab::Cc1);
    let plan = render_plan(&model, &ui);
    assert!(plan_has_text(&plan, "CC1 (BANK MSB)"));
    assert!(!plan_has_text(&plan, "MIDI CHANNEL:"));

    let cc2 = need_rect(
        &plan,
        &UiMsg::SetMidiAs1SubTab(MidiAs1SubTab::Cc2),
        "CC2 tab",
    )?;
    send(&mut model, &mut ui, UiMsg::TouchDown(center(cc2)));
    let plan = render_plan(&model, &ui);
    assert!(plan_has_text(&plan, "CC2 (BANK LSB)"));

    let scale = need_rect(
        &plan,
        &UiMsg::SetMidiAs1SubTab(MidiAs1SubTab::SetScale),
        "SET SCALE tab",
    )?;
    send(&mut model, &mut ui, UiMsg::TouchDown(center(scale)));
    let plan = render_plan(&model, &ui);
    assert!(plan_has_text(&plan, "SET SCALE:"));

    let util = need_rect(
        &plan,
        &UiMsg::OpenUtilityTab(UtilityTab::MidiSync),
        "OPEN UTILITY MIDI",
    )?;
    send(&mut model, &mut ui, UiMsg::TouchDown(center(util)));
    assert_eq!(model.active_screen(), ScreenId::Utility);
    assert_eq!(model.utility_tab(), UtilityTab::MidiSync);
    Ok(())
}

#[test]
fn s10_12_arranger_patt_uses_focused_rack_and_repeat_count() {
    let mut model = AppModel::new();
    let r3 = RackId::from_const(3);
    model.dispatch(Command::ArrangerAddSection);
    model.dispatch(Command::ArrangerSetRackPattern {
        section: 0,
        rack: r3,
        pattern: 4,
    });
    model.dispatch(Command::SelectRack(r3));
    let _ = update_ui(
        &mut model,
        &mut UiState::new(),
        UiMsg::NavScreen(ScreenId::Arranger),
    );
    let plan = view(&model.snapshot());
    assert!(
        plan_has_text(&plan, "P04-05"),
        "Arranger PATT column must use focused rack R04 pattern 05"
    );
    assert!(!plan_has_text(&plan, "P01-01"));

    let mut snap = model.snapshot();
    snap.arranger.sections[0].repeat_count = 3;
    let plan = view(&snap);
    assert!(plan_has_text(&plan, "x3"));
}

#[test]
fn s10_13_lamp_step_select_uses_absolute_step_on_page_two() {
    let mut model = AppModel::new();
    model.dispatch(Command::SetTrackPatternLength {
        rack: R0,
        track: T0,
        len: 20,
    });
    model.dispatch(Command::SetPadMode(PadMode::StepSelect));
    model.dispatch(Command::SetRackLayer(RackLayer::Synth));
    let plan = view(&model.snapshot());
    for (i, &rgb) in plan.lamp_frame.step_rgb.iter().enumerate() {
        if i < 4 {
            assert_ne!(rgb, [0, 0, 0], "absolute step {i} on page 2 should light");
        } else {
            assert_eq!(
                rgb,
                [0, 0, 0],
                "step {i} beyond pattern length must stay off"
            );
        }
    }
}

#[test]
fn s10_14_scrub_hardware_jargon_and_s10_15_folder_icon() -> Result<(), String> {
    let mut model = AppModel::new();
    let mut ui = UiState::new();

    send(&mut model, &mut ui, UiMsg::OpenTouchStripScreen);
    let plan = render_plan(&model, &ui);
    assert!(plan_has_text(&plan, "TOUCH STRIP"));
    assert!(!plan_has_text(&plan, "AD7147"));

    let target = FxSlotTarget::Track {
        rack: R0,
        track: T0,
        slot: 0,
    };
    model.dispatch(Command::AssignFxSlot {
        target,
        descriptor: FxDescriptorId::STUDIO_EQ,
    });
    send(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::TrackView));
    send(
        &mut model,
        &mut ui,
        UiMsg::SelectTrackChainNode(TrackChainNode::Fx1),
    );
    let eq_plan = render_plan(&model, &ui);
    assert!(plan_has_text(&eq_plan, "STUDIO EQ · RESPONSE"));
    assert!(!plan_has_text(&eq_plan, "32-BIN FFT"));
    assert!(!plan_has_text(&eq_plan, "64-PT BODE"));

    send(&mut model, &mut ui, UiMsg::ToggleFxPresetsDrawer);
    let drawer_plan = render_plan(&model, &ui);
    assert!(plan_has_text(&drawer_plan, "FX PRESETS"));
    assert!(!plan_has_text(&drawer_plan, "FX PRESET STORE"));

    let clap = ClapPluginDescriptor {
        id: "org.sp16.fx.tape".to_owned(),
        name: "TAPE ECHO".to_owned(),
        vendor: "SP16LAB".to_owned(),
        kind: ClapPluginKind::Effect,
        abi_verified: true,
        remote_controls: [
            "TIME".to_owned(),
            "FDBK".to_owned(),
            "WOW".to_owned(),
            "TONE".to_owned(),
            "DRIVE".to_owned(),
            "MIX".to_owned(),
        ],
    };
    let clap_id = clap.descriptor_id();
    model.dispatch(Command::RegisterClapPlugin(clap));
    model.dispatch(Command::AssignFxSlot {
        target: FxSlotTarget::Track {
            rack: R0,
            track: T0,
            slot: 1,
        },
        descriptor: clap_id,
    });
    send(
        &mut model,
        &mut ui,
        UiMsg::SelectTrackChainNode(TrackChainNode::Fx2),
    );
    let clap_plan = render_plan(&model, &ui);
    assert!(plan_has_text(
        &clap_plan,
        "PLUGIN · TAPE ECHO · REMOTE CONTROLS"
    ));
    assert!(!plan_has_text(&clap_plan, "CLAP 1.2"));

    send(
        &mut model,
        &mut ui,
        UiMsg::SelectTrackChainNode(TrackChainNode::Lfo),
    );
    send(&mut model, &mut ui, UiMsg::SetModSubTab(ModSubTab::Browse));
    let browse_plan = render_plan(&model, &ui);
    let folder_icons = browse_plan
        .commands
        .iter()
        .filter(|cmd| {
            matches!(
                cmd,
                DrawCmd::Icon {
                    icon: UiIcon::Folder,
                    ..
                }
            )
        })
        .count();
    assert!(
        folder_icons >= 8,
        "expected 8 folder vector icons, got {folder_icons}"
    );
    assert!(!plan_has_text(&browse_plan, "📁"));
    Ok(())
}

#[test]
fn s10_17_mixer_compact_targets_enlarged_without_overlap() -> Result<(), String> {
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    send(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Mixer));
    send(
        &mut model,
        &mut ui,
        UiMsg::SetMixerViewMode(MixerViewMode::Split),
    );
    let plan = render_plan(&model, &ui);
    let solo0 = need_rect(&plan, &UiMsg::ToggleTrackSolo(T0), "T0 solo")?;
    let route0 = need_rect(&plan, &UiMsg::CycleTrackOutputRoute(T0), "T0 route")?;
    assert!(
        solo0.w >= 18 && solo0.h >= 18,
        "solo target too small: {solo0:?}"
    );
    assert!(
        route0.w >= 18 && route0.h >= 18,
        "route target too small: {route0:?}"
    );
    assert!(!solo0.intersects(route0));
    let solo1 = need_rect(
        &plan,
        &UiMsg::ToggleTrackSolo(TrackId::from_const(1)),
        "T1 solo",
    )?;
    assert!(!route0.intersects(solo1));
    Ok(())
}

#[test]
fn s10_18_preset_save_as_opens_naming_keyboard() -> Result<(), String> {
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    let target = FxSlotTarget::Track {
        rack: R0,
        track: T0,
        slot: 0,
    };
    model.dispatch(Command::AssignFxSlot {
        target,
        descriptor: FxDescriptorId::STOCK_FILTER,
    });
    model.dispatch(Command::SetFxPresetsList(vec![PresetEntry {
        filename: "warm_bass.preset".to_owned(),
        name: "WARM BASS".to_owned(),
        category: "BASS".to_owned(),
        descriptor: FxDescriptorId::STOCK_FILTER,
        plugin_id: None,
    }]));
    send(&mut model, &mut ui, UiMsg::OpenPresetPopup);
    send(&mut model, &mut ui, UiMsg::SelectPresetIndex(1));
    let plan = render_plan(&model, &ui);
    let save_as = need_rect(
        &plan,
        &UiMsg::OpenKeyboard(KeyboardTarget::PresetSaveAs),
        "SAVE AS button",
    )?;
    send(&mut model, &mut ui, UiMsg::TouchDown(center(save_as)));
    assert!(ui.keyboard.open);
    assert_eq!(ui.keyboard.target, Some(KeyboardTarget::PresetSaveAs));
    assert!(!ui.preset_popup_open);

    send(&mut model, &mut ui, UiMsg::KeyboardClear);
    for ch in "NEW LEAD".chars() {
        send(&mut model, &mut ui, UiMsg::KeyboardChar(ch));
    }
    send(&mut model, &mut ui, UiMsg::KeyboardSubmit);
    assert!(!ui.keyboard.open);
    assert_eq!(ui.toast_message.as_deref(), Some("PRESET SAVED: NEW LEAD"));
    Ok(())
}
