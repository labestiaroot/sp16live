//! Pure Elm/TEA messages (`UiMsg`), side-effect descriptors (`UiEffects`),
//! and state transition reducer (`update`).

use sp16_core::{
    PadMode, RackId, RawTouchSample, ScreenId, SoundTarget, SurfaceAction, TouchPoint, TrackId,
};
use sp16_model::{
    AlsaBufferFrames, AppModel, Command, HeaderTelemetryMode, TouchCalState, UtilityTab,
};

/// Declarative host side effects returned by pure `update()`.
///
/// `sp16-ui` never performs filesystem, hardware, or audio I/O directly; callers
/// (`sp16-app` / `sp16-sim`) inspect `UiEffects` and execute the requested action.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub struct UiEffects {
    /// Target written to `/run/sp16-next` (`Some("menu")` or `Some("poweroff")`).
    pub write_next_target: Option<&'static str>,
    /// Requests atomic persistence of `PlatformConfig` (`config/sp16live.cbor`).
    pub save_config: bool,
    /// Requests immediate RT audio + MIDI All-Notes-Off panic flush.
    pub request_panic: bool,
}

/// Pure Elm/TEA message space covering resistive touch, hardware surface actions,
/// persistent chrome navigation, utility settings, touch calibration, and power sheet.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum UiMsg {
    TouchDown(TouchPoint),
    Surface(SurfaceAction),
    NavScreen(ScreenId),
    SelectMiniRack(RackId),
    TapMatrixCell(u8),
    ToggleRackLayerView,
    SetRackLayerView(bool),
    TogglePlay,
    SelectTrack(TrackId),
    ToggleTrackMute(TrackId),
    SelectUtilityTab(UtilityTab),
    SetBacklight(u8),
    SetDimmer(u8),
    SetHeaderTelemetry(HeaderTelemetryMode),
    SetBufferFrames(AlsaBufferFrames),
    SetAnalogLimiter(bool),
    SetMidiPass(bool),
    StartTouchCal,
    TouchCalRawSample(RawTouchSample),
    SaveTouchCal,
    ResetTouchCalDefault,
    AbortTouchCal,
    OpenPowerSheet,
    PowerReturnToBootmenu,
    PowerSafeOff,
    PowerCancel,
    TapKnobCol(u8),
    TurnKnob { col: u8, delta: i16 },
    SetShift(bool),
    NavigateBack,
    ClearToast,
    NoOp,
}

/// Pure Elm/TEA reducer transforming `AppModel` in response to `UiMsg`.
pub fn update(model: &mut AppModel, msg: UiMsg) -> UiEffects {
    match msg {
        UiMsg::TouchDown(pt) => {
            let plan = crate::view(&model.snapshot());
            let Some(action) = plan.hit_test(pt) else {
                return UiEffects::default();
            };
            // Guard against recursive TouchDown if a caller ever constructed one.
            if matches!(action, UiMsg::TouchDown(_)) {
                return UiEffects::default();
            }
            apply_direct(model, action)
        }
        other => apply_direct(model, other),
    }
}

fn apply_direct(model: &mut AppModel, msg: UiMsg) -> UiEffects {
    let mut effects = UiEffects::default();

    match msg {
        UiMsg::TouchDown(_) | UiMsg::NoOp => {}
        UiMsg::Surface(action) => apply_surface_action(model, action, &mut effects),
        UiMsg::NavScreen(screen) => {
            if model.active_screen() == ScreenId::TouchCal && screen != ScreenId::TouchCal {
                model.dispatch(Command::AbortTouchCal);
            }
            if model.power_sheet().visible {
                model.dispatch(Command::ClosePowerSheet);
            }
            model.dispatch(Command::SetScreen(screen));
        }
        UiMsg::SelectMiniRack(rack) => {
            model.dispatch(Command::SelectRack(rack));
        }
        UiMsg::TapMatrixCell(cell) => {
            if model.rack_layer_view() {
                if let Some(rack) = RackId::new(cell) {
                    model.dispatch(Command::SelectRack(rack));
                }
            } else if let Some(track) = TrackId::new(cell) {
                model.dispatch(Command::SelectTrack(track));
            }
        }
        UiMsg::ToggleRackLayerView => {
            model.dispatch(Command::ToggleRackLayerView);
        }
        UiMsg::SetRackLayerView(enabled) => {
            if model.rack_layer_view() != enabled {
                model.dispatch(Command::ToggleRackLayerView);
            }
        }
        UiMsg::TogglePlay => {
            model.dispatch(Command::TogglePlay);
        }
        UiMsg::SelectTrack(track) => {
            model.dispatch(Command::SelectTrack(track));
        }
        UiMsg::ToggleTrackMute(track) => {
            let rack = model.focus().focused_rack;
            let muted = !model.track_muted(rack, track);
            model.dispatch(Command::SetTrackMute { rack, track, muted });
        }
        UiMsg::SelectUtilityTab(tab) => {
            model.dispatch(Command::SetUtilityTab(tab));
        }
        UiMsg::SetBacklight(level) => {
            model.dispatch(Command::SetBacklightLevel(level));
            effects.save_config = true;
        }
        UiMsg::SetDimmer(dimmer) => {
            model.dispatch(Command::SetLedDimmer(dimmer));
            effects.save_config = true;
        }
        UiMsg::SetHeaderTelemetry(mode) => {
            model.dispatch(Command::SetHeaderTelemetry(mode));
            effects.save_config = true;
        }
        UiMsg::SetBufferFrames(frames) => {
            model.dispatch(Command::SetBufferFrames(frames));
            effects.save_config = true;
        }
        UiMsg::SetAnalogLimiter(enabled) => {
            model.dispatch(Command::SetAnalogLimiter(enabled));
            effects.save_config = true;
        }
        UiMsg::SetMidiPass(enabled) => {
            model.dispatch(Command::SetMidiPass(enabled));
            effects.save_config = true;
        }
        UiMsg::StartTouchCal => {
            if model.power_sheet().visible {
                model.dispatch(Command::ClosePowerSheet);
            }
            model.dispatch(Command::StartTouchCal);
        }
        UiMsg::TouchCalRawSample(sample) => {
            let is_capturing = model.touch_cal().is_some_and(TouchCalState::is_capturing);
            let is_ready = model
                .touch_cal()
                .is_some_and(TouchCalState::is_ready_to_save);
            if is_capturing {
                model.dispatch(Command::RecordTouchCalSample(sample));
            } else if is_ready {
                model.dispatch(Command::TestTouchCalSample(sample));
            }
        }
        UiMsg::SaveTouchCal => {
            if model
                .touch_cal()
                .is_some_and(TouchCalState::is_ready_to_save)
            {
                model.dispatch(Command::SaveTouchCal);
                effects.save_config = true;
            }
        }
        UiMsg::ResetTouchCalDefault => {
            model.dispatch(Command::ResetTouchCalDefault);
            effects.save_config = true;
        }
        UiMsg::AbortTouchCal => {
            model.dispatch(Command::AbortTouchCal);
        }
        UiMsg::OpenPowerSheet => {
            model.dispatch(Command::OpenPowerSheet);
        }
        UiMsg::PowerReturnToBootmenu => {
            model.dispatch(Command::RequestReturnToBootmenu);
            effects.write_next_target = Some("menu");
            effects.save_config = true;
        }
        UiMsg::PowerSafeOff => {
            model.dispatch(Command::RequestSafePowerOff);
            effects.write_next_target = Some("poweroff");
            effects.save_config = true;
        }
        UiMsg::PowerCancel => {
            model.dispatch(Command::ClosePowerSheet);
        }
        UiMsg::TapKnobCol(col) => {
            if model.shift_held() {
                model.dispatch(Command::ResetKnobToDefault(col));
            }
        }
        UiMsg::TurnKnob { col, delta } => {
            let fine = model.shift_held();
            model.dispatch(Command::AdjustKnob { col, delta, fine });
        }
        UiMsg::SetShift(held) => {
            model.dispatch(Command::SetShiftHeld(held));
        }
        UiMsg::NavigateBack => {
            model.dispatch(Command::NavigateBack);
        }
        UiMsg::ClearToast => {
            model.dispatch(Command::ClearToast);
        }
    }

    effects
}

fn apply_surface_action(model: &mut AppModel, action: SurfaceAction, effects: &mut UiEffects) {
    match action {
        SurfaceAction::OpenScreen(screen) => {
            if model.active_screen() == ScreenId::TouchCal && screen != ScreenId::TouchCal {
                model.dispatch(Command::AbortTouchCal);
            }
            if model.power_sheet().visible {
                model.dispatch(Command::ClosePowerSheet);
            }
            model.dispatch(Command::SetScreen(screen));
        }
        SurfaceAction::ToggleRackLayer => {
            model.dispatch(Command::ToggleRackLayerView);
        }
        SurfaceAction::ToggleSilentTrackMode => {
            let mut next = *model.focus();
            next.pads_silent = !next.pads_silent;
            next.epoch = next.epoch.wrapping_add(1);
            model.dispatch(Command::SetFocus(next));
        }
        SurfaceAction::ToggleMuteMode => {
            let next_mode = if model.focus().pad_mode == PadMode::Mute {
                PadMode::TrackTrigger
            } else {
                PadMode::Mute
            };
            model.dispatch(Command::SetPadMode(next_mode));
        }
        SurfaceAction::ToggleSliceMode => {
            let next_mode = if model.focus().pad_mode == PadMode::Slice {
                PadMode::TrackTrigger
            } else {
                PadMode::Slice
            };
            model.dispatch(Command::SetPadMode(next_mode));
        }
        SurfaceAction::ToggleScaleMode => {
            let next_mode = if model.focus().pad_mode == PadMode::Chromatic {
                PadMode::TrackTrigger
            } else {
                PadMode::Chromatic
            };
            model.dispatch(Command::SetPadMode(next_mode));
        }
        SurfaceAction::OpenSliceEditor | SurfaceAction::OpenScaleEditor => {
            model.dispatch(Command::SetScreen(ScreenId::TrackView));
        }
        SurfaceAction::TriggerPad { index, .. } => {
            if model.rack_layer_view() {
                if let Some(rack) = RackId::new(index) {
                    model.dispatch(Command::SelectRack(rack));
                }
            } else if let Some(track) = TrackId::new(index) {
                model.dispatch(Command::SelectTrack(track));
            }
        }
        SurfaceAction::SelectTrack { track } => {
            model.dispatch(Command::SelectTrack(track));
        }
        SurfaceAction::SetRack { rack } => {
            model.dispatch(Command::SelectRack(rack));
        }
        SurfaceAction::SetPadMode(mode) => {
            model.dispatch(Command::SetPadMode(mode));
        }
        SurfaceAction::SetRackLayer(layer) => {
            model.dispatch(Command::SetRackLayer(layer));
        }
        SurfaceAction::ToggleMute(SoundTarget::Track { rack, track }) => {
            let muted = !model.track_muted(rack, track);
            model.dispatch(Command::SetTrackMute { rack, track, muted });
        }
        SurfaceAction::TransportToggle => {
            model.dispatch(Command::TogglePlay);
        }
        SurfaceAction::TransportRestart => {
            if !model.is_playing() {
                model.dispatch(Command::TogglePlay);
            }
        }
        SurfaceAction::TransportStop => {
            model.dispatch(Command::Stop);
        }
        SurfaceAction::Panic => {
            model.dispatch(Command::Stop);
            effects.request_panic = true;
        }
        SurfaceAction::Undo => {
            model.dispatch(Command::Undo);
        }
        SurfaceAction::Redo => {
            model.dispatch(Command::Redo);
        }
        SurfaceAction::ResetBoundParam(col) => {
            model.dispatch(Command::ResetKnobToDefault(col));
        }
        SurfaceAction::NavigateBack => {
            model.dispatch(Command::NavigateBack);
        }
        SurfaceAction::RequestPowerSheet => {
            model.dispatch(Command::OpenPowerSheet);
        }
        SurfaceAction::RequestStandby => {
            model.dispatch(Command::RequestSafePowerOff);
            effects.write_next_target = Some("poweroff");
            effects.save_config = true;
        }
        SurfaceAction::ToggleStep { .. }
        | SurfaceAction::AdjustParam { .. }
        | SurfaceAction::ToggleMute(_)
        | SurfaceAction::ToggleSolo(_)
        | SurfaceAction::RecordArmToggle
        | SurfaceAction::MotionRecordArmToggle
        | SurfaceAction::SaveProject
        | SurfaceAction::StripModulate { .. }
        | SurfaceAction::TogglePolymeterMode
        | SurfaceAction::ToggleArmMuteLatch
        | SurfaceAction::OpenContextActionSheet
        | SurfaceAction::CycleStripMode
        | SurfaceAction::OpenStripAssignSheet
        | SurfaceAction::ToggleStripHold
        | SurfaceAction::ResetStripHold
        | SurfaceAction::ToggleAfsActive
        | SurfaceAction::OpenAfsRoutingSheet
        | SurfaceAction::UsbSafeEject
        | SurfaceAction::UsbRescan => {}
    }
}
