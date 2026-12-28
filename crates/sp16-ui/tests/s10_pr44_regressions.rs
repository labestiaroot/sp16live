//! Regression coverage for PR #44 (Cartographer Audit Batch S-10 Part 1):
//! compact hit targets, full-screen modal scrims, and XY FX / Sampling / PerfStrip / SampleBrowser knobs.

use sp16_core::{RackId, ScreenId, TouchPoint, TrackId};
use sp16_model::{
    AppModel, BrowserEntry, BrowserSortOrder, BrowserStorageRoot, ChordMode, Command, ScaleType,
    StretchMode, TouchStripMode,
};
use sp16_ui::msg::ModSubTab;
use sp16_ui::{
    update_ui, view_ui, DrawCmd, HomeViewMode, MixerViewMode, RectI16, RenderPlan,
    TelemetrySnapshot, UiMsg, UiState,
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

fn reset_knob(model: &mut AppModel, ui: &mut UiState, col: u8) {
    send(model, ui, UiMsg::SetShift(true));
    send(model, ui, UiMsg::TapKnobCol(col));
    send(model, ui, UiMsg::SetShift(false));
}

#[test]
fn mixer_afs_buttons_and_tiles_are_hittable() -> Result<(), String> {
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    send(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Mixer));
    send(
        &mut model,
        &mut ui,
        UiMsg::SetMixerViewMode(MixerViewMode::Afs),
    );
    let plan = render_plan(&model, &ui);

    for action in [
        UiMsg::Prophet6ToggleBypass,
        UiMsg::Prophet6Release,
        UiMsg::Prophet6Claim(sp16_model::Prophet6Owner::Master),
        UiMsg::Prophet6Claim(sp16_model::Prophet6Owner::Rack(R0)),
        UiMsg::Prophet6Claim(sp16_model::Prophet6Owner::Track(R0, T0)),
        UiMsg::Prophet6Claim(sp16_model::Prophet6Owner::Rack(RackId::from_const(5))),
        UiMsg::Prophet6Claim(sp16_model::Prophet6Owner::Track(R0, TrackId::from_const(7))),
    ] {
        let rect = need_rect(&plan, &action, "AFS button")?;
        assert_eq!(plan.hit_test(center(rect)), Some(action));
    }

    let rack_tile = need_rect(
        &plan,
        &UiMsg::Prophet6Claim(sp16_model::Prophet6Owner::Rack(RackId::from_const(5))),
        "rack tile",
    )?;
    send(&mut model, &mut ui, UiMsg::TouchDown(center(rack_tile)));
    assert_eq!(
        model.prophet6().owner,
        sp16_model::Prophet6Owner::Rack(RackId::from_const(5))
    );
    Ok(())
}

#[test]
fn track_mod_subtabs_and_midi_tabs_are_hittable() -> Result<(), String> {
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    send(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::TrackView));
    send(
        &mut model,
        &mut ui,
        UiMsg::SelectTrackChainNode(sp16_ui::TrackChainNode::Lfo),
    );
    let plan = render_plan(&model, &ui);
    for tab in [
        ModSubTab::AmpEnvelope,
        ModSubTab::Lfo,
        ModSubTab::MidiAs1,
        ModSubTab::Motion,
        ModSubTab::Sequence,
        ModSubTab::Browse,
    ] {
        let action = UiMsg::SetModSubTab(tab);
        let rect = need_rect(&plan, &action, "mod tab")?;
        assert_eq!(plan.hit_test(center(rect)), Some(action));
    }
    let midi_rect = need_rect(
        &plan,
        &UiMsg::SetModSubTab(ModSubTab::MidiAs1),
        "MIDI AS-1 tab",
    )?;
    send(&mut model, &mut ui, UiMsg::TouchDown(center(midi_rect)));
    let plan = render_plan(&model, &ui);
    let back_rect = need_rect(
        &plan,
        &UiMsg::SetModSubTab(ModSubTab::AmpEnvelope),
        "AMP ENV tab",
    )?;
    assert_eq!(
        plan.hit_test(center(back_rect)),
        Some(UiMsg::SetModSubTab(ModSubTab::AmpEnvelope))
    );
    Ok(())
}

#[test]
fn arranger_section_rows_are_hittable() -> Result<(), String> {
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    send(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Arranger));
    send(&mut model, &mut ui, UiMsg::ArrangerAddSection);
    send(&mut model, &mut ui, UiMsg::ArrangerAddSection);
    let plan = render_plan(&model, &ui);
    for idx in 0..2usize {
        let action = UiMsg::ArrangerSelectSection(idx);
        let rect = need_rect(&plan, &action, "arranger row")?;
        assert_eq!(plan.hit_test(center(rect)), Some(action));
    }
    let second = need_rect(&plan, &UiMsg::ArrangerSelectSection(1), "arranger row 1")?;
    send(&mut model, &mut ui, UiMsg::TouchDown(center(second)));
    assert_eq!(model.arranger().active_section, 1);
    Ok(())
}

#[test]
fn modal_scrim_is_fullscreen_blocks_underlying_and_dismisses() {
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    send(&mut model, &mut ui, UiMsg::OpenBpmPopup);
    let plan = render_plan(&model, &ui);
    assert!(plan
        .hit_targets
        .iter()
        .any(|t| t.rect == RectI16::FULL_SCREEN && t.action == UiMsg::CloseBpmPopup));
    assert!(plan
        .hit_targets
        .iter()
        .all(|t| t.rect != RectI16::new(0, 0, 800, 52)));
    assert_eq!(
        plan.hit_test(TouchPoint::new_clamped(400, 20)),
        Some(UiMsg::CloseBpmPopup)
    );
    assert_eq!(
        plan.hit_test(TouchPoint::new_clamped(400, 460)),
        Some(UiMsg::CloseBpmPopup)
    );
    send(
        &mut model,
        &mut ui,
        UiMsg::TouchDown(TouchPoint::new_clamped(400, 20)),
    );
    assert!(!ui.bpm_popup_open);

    send(
        &mut model,
        &mut ui,
        UiMsg::ShowProgressModal("TEST".to_owned(), 50),
    );
    let plan = render_plan(&model, &ui);
    assert!(plan
        .hit_targets
        .iter()
        .any(|t| t.rect == RectI16::FULL_SCREEN && t.action == UiMsg::NoOp));
    assert_eq!(
        plan.hit_test(TouchPoint::new_clamped(400, 460)),
        Some(UiMsg::NoOp)
    );
    assert!(plan.drag_targets.is_empty());

    send(&mut model, &mut ui, UiMsg::HideProgressModal);
    send(&mut model, &mut ui, UiMsg::OpenContextSheet);
    let plan = render_plan(&model, &ui);
    assert!(plan.drag_targets.is_empty());
    assert_eq!(
        plan.hit_test(TouchPoint::new_clamped(400, 20)),
        Some(UiMsg::CloseContextSheet)
    );
    send(
        &mut model,
        &mut ui,
        UiMsg::TouchDown(TouchPoint::new_clamped(400, 20)),
    );
    assert!(!model.context_sheet().open);
}

#[test]
fn xy_fx_k1_k6_and_shift_reset_mutate_xy_fx_params() {
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    send(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::FxBuses));
    send(&mut model, &mut ui, UiMsg::OpenXyFx);
    let p6_before = model.prophet6().param(0).unwrap_or(0.0);
    let send_a_before = model.send_a_vol();

    for col in 0..6u8 {
        reset_knob(&mut model, &mut ui, col);
        let before = *model.xy_fx();
        send(&mut model, &mut ui, UiMsg::TurnKnob { col, delta: 1 });
        let after = *model.xy_fx();
        match col {
            0 => assert_ne!(after.mode, before.mode),
            1 => assert!(after.x > before.x),
            2 => assert!(after.y > before.y),
            3 => assert!(after.mix >= before.mix),
            4 => assert_ne!(after.hold, before.hold),
            5 => assert_ne!(after.target, before.target),
            _ => {}
        }
    }
    for col in 0..6u8 {
        reset_knob(&mut model, &mut ui, col);
    }
    let def = sp16_core::XyFxParams::default();
    assert_eq!(model.xy_fx().mode, def.mode);
    assert!((model.xy_fx().x - def.x).abs() < 1e-5);
    assert!((model.xy_fx().y - def.y).abs() < 1e-5);
    assert!((model.xy_fx().mix - def.mix).abs() < 1e-5);
    assert_eq!(model.xy_fx().hold, def.hold);
    assert_eq!(model.xy_fx().target, def.target);
    assert_eq!(model.prophet6().param(0).unwrap_or(0.0), p6_before);
    assert_eq!(model.send_a_vol(), send_a_before);
}

#[test]
fn sampling_k1_k6_mutate_displayed_fields_and_reset() {
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    model.dispatch(Command::WaveEditLoadBuffer {
        rack: R0,
        track: T0,
        total_frames: 44_100,
    });
    model.dispatch(Command::WaveEditTrim {
        start: 1_000,
        end: 40_000,
    });
    send(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Sampling));

    let before_start = model.wave_edit().trim_start;
    send(&mut model, &mut ui, UiMsg::TurnKnob { col: 0, delta: 1 });
    assert_ne!(model.wave_edit().trim_start, before_start);

    let before_end = model.wave_edit().trim_end;
    send(&mut model, &mut ui, UiMsg::TurnKnob { col: 1, delta: -1 });
    assert_ne!(model.wave_edit().trim_end, before_end);

    let before_scale = model.wave_edit().scale_pct;
    send(&mut model, &mut ui, UiMsg::TurnKnob { col: 2, delta: 1 });
    assert_ne!(model.wave_edit().scale_pct, before_scale);

    let before_slices = ui.wave_slice_count;
    send(&mut model, &mut ui, UiMsg::TurnKnob { col: 3, delta: 1 });
    assert_ne!(ui.wave_slice_count, before_slices);

    let before_zoom = ui.wave_zoom;
    send(&mut model, &mut ui, UiMsg::TurnKnob { col: 4, delta: 1 });
    assert_ne!(ui.wave_zoom, before_zoom);

    let before_stretch = model.wave_edit().stretch_mode;
    send(&mut model, &mut ui, UiMsg::TurnKnob { col: 5, delta: 1 });
    assert_ne!(model.wave_edit().stretch_mode, before_stretch);

    for col in 0..6u8 {
        reset_knob(&mut model, &mut ui, col);
    }
    assert_eq!(model.wave_edit().trim_start, 0);
    assert_eq!(model.wave_edit().trim_end, 44_100);
    assert_eq!(model.wave_edit().scale_pct, 100);
    assert_eq!(ui.wave_slice_count, 8);
    assert_eq!(ui.wave_zoom, 1);
    assert_eq!(model.wave_edit().stretch_mode, StretchMode::Off);
}

#[test]
fn perfstrip_k1_k6_mutate_displayed_fields_and_reset() {
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    ui.home_mode = HomeViewMode::PerfStrip;

    send(&mut model, &mut ui, UiMsg::TurnKnob { col: 0, delta: 1 });
    assert_ne!(model.touch_strip().mode, TouchStripMode::Pitch);
    send(&mut model, &mut ui, UiMsg::TurnKnob { col: 1, delta: 1 });
    assert!(model.touch_strip().position > 0.5);
    send(&mut model, &mut ui, UiMsg::TurnKnob { col: 2, delta: 1 });
    assert!(model.touch_strip().hold);
    send(&mut model, &mut ui, UiMsg::TurnKnob { col: 3, delta: 1 });
    assert_eq!(model.scale_chord().scale, ScaleType::Dorian);
    assert!(model.scale_chord().enabled);
    send(&mut model, &mut ui, UiMsg::TurnKnob { col: 4, delta: 1 });
    assert_eq!(model.scale_chord().chord_mode, ChordMode::Triad);
    send(&mut model, &mut ui, UiMsg::TurnKnob { col: 5, delta: 1 });
    assert_eq!(
        model
            .touch_strip()
            .user_targets
            .iter()
            .filter(|t| t.enabled)
            .count(),
        1
    );

    for col in 0..6u8 {
        reset_knob(&mut model, &mut ui, col);
    }
    assert_eq!(model.touch_strip().mode, TouchStripMode::Pitch);
    assert!((model.touch_strip().position - 0.5).abs() < 1e-5);
    assert!(!model.touch_strip().hold);
    assert_eq!(model.scale_chord().scale, ScaleType::Minor);
    assert_eq!(model.scale_chord().chord_mode, ChordMode::Off);
    assert_eq!(
        model
            .touch_strip()
            .user_targets
            .iter()
            .filter(|t| t.enabled)
            .count(),
        0
    );
}

#[test]
fn samplebrowser_k1_k6_mutate_displayed_fields_and_reset() {
    let mut model = AppModel::new();
    let mut ui = UiState::new();
    model.dispatch(Command::SetBrowserEntries(vec![
        BrowserEntry::dir("drums", "drums"),
        BrowserEntry::sample("kick", "kick.wav", 420, 44_100, 2),
        BrowserEntry::sample("snare", "snare.wav", 350, 44_100, 2),
    ]));
    send(
        &mut model,
        &mut ui,
        UiMsg::NavScreen(ScreenId::SampleBrowser),
    );
    let plan = render_plan(&model, &ui);
    assert!(plan.commands.iter().any(|cmd| matches!(
        cmd,
        DrawCmd::StyledText { text, .. } | DrawCmd::TextLabel { text, .. }
        if text == "STORAGE"
    )));

    send(&mut model, &mut ui, UiMsg::TurnKnob { col: 0, delta: 1 });
    assert_eq!(model.sample_browser().root, BrowserStorageRoot::Usb);
    send(&mut model, &mut ui, UiMsg::TurnKnob { col: 1, delta: 1 });
    assert_eq!(model.sample_browser().sort_order, BrowserSortOrder::NameAsc);
    send(&mut model, &mut ui, UiMsg::TurnKnob { col: 2, delta: 1 });
    assert!(model.sample_browser().preview_active);
    send(&mut model, &mut ui, UiMsg::TurnKnob { col: 3, delta: 1 });
    assert_eq!(model.sample_browser().target.track, TrackId::from_const(1));
    send(&mut model, &mut ui, UiMsg::TurnKnob { col: 4, delta: 1 });
    assert!(model.sample_browser().preview_volume > 0.8);
    send(&mut model, &mut ui, UiMsg::TurnKnob { col: 5, delta: 1 });
    assert_eq!(model.sample_browser().cursor, 1);

    for col in 0..6u8 {
        reset_knob(&mut model, &mut ui, col);
    }
    assert_eq!(model.sample_browser().root, BrowserStorageRoot::Emmc);
    assert_eq!(
        model.sample_browser().sort_order,
        BrowserSortOrder::DirsFirst
    );
    assert!(!model.sample_browser().preview_active);
    assert_eq!(model.sample_browser().target.rack, R0);
    assert_eq!(model.sample_browser().target.track, T0);
    assert!((model.sample_browser().preview_volume - 0.8).abs() < 1e-5);
    assert_eq!(model.sample_browser().cursor, 0);
}
