use crate::focus::{PadMode, RackLayer};
use crate::ids::{FxSlotId, RackId, SendBusId, StepIdx, TrackId};

#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum FxSlotTarget {
    Track {
        rack: RackId,
        track: TrackId,
        slot: FxSlotId,
    },
    RackBus {
        rack: RackId,
        slot: FxSlotId,
    },
    SendBus {
        bus: SendBusId,
        slot: FxSlotId,
    },
    Master {
        slot: FxSlotId,
    },
}

#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum SoundTarget {
    Track { rack: RackId, track: TrackId },
    RackBus { rack: RackId },
    SendBus { bus: SendBusId },
    Master,
}

pub mod modifier {
    pub const NONE: u16 = 0;
    pub const SHIFT: u16 = 1 << 0;
    pub const SCALE: u16 = 1 << 1;
    pub const FUNC: u16 = 1 << 2;
    pub const COPY: u16 = 1 << 3;
    pub const DELETE: u16 = 1 << 4;
}

#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum ControlId {
    Pad(u8),
    StepBtn(u8),
    Encoder(u8),
    TransportPlay,
    TransportStop,
    TransportRec,
    RackPrev,
    RackNext,
    ModeBtn(PadMode),
    UndoBtn,
    RedoBtn,
    SaveBtn,
    StripTouch,
    PowerKey,
}

#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum GestureTrigger {
    Tap,
    DoubleTap,
    LongPressMs(u16),
    EncoderTurn,
    StripSlide,
    HoldRelease,
}

#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum ScreenId {
    #[default]
    Home,
    Mixer,
    Sequencer,
    SampleEdit,
    SynthEdit,
    FxChain,
    ModMatrix,
    FileBrowser,
    Settings,
    Calibration,
}

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum SurfaceAction {
    TriggerPad {
        index: u8,
        velocity: u8,
    },
    ToggleStep {
        step: StepIdx,
    },
    SelectTrack {
        track: TrackId,
    },
    SetRack {
        rack: RackId,
    },
    SetPadMode(PadMode),
    SetRackLayer(RackLayer),
    AdjustParam {
        target: SoundTarget,
        param_id: u16,
        delta: i16,
    },
    ToggleMute(SoundTarget),
    ToggleSolo(SoundTarget),
    TransportToggle,
    TransportStop,
    RecordArmToggle,
    Undo,
    Redo,
    SaveProject,
    StripModulate {
        pos: u8,
        two_finger: bool,
    },
    OpenScreen(ScreenId),
    RequestStandby,
}

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct GestureRule {
    pub control: ControlId,
    pub trigger: GestureTrigger,
    pub modifier_mask: u16,
    pub required_mode: Option<PadMode>,
    pub action: SurfaceAction,
    pub priority: u8,
}

pub const GESTURE_RULES: &[GestureRule] = &[
    GestureRule {
        control: ControlId::TransportPlay,
        trigger: GestureTrigger::Tap,
        modifier_mask: modifier::NONE,
        required_mode: None,
        action: SurfaceAction::TransportToggle,
        priority: 10,
    },
    GestureRule {
        control: ControlId::TransportStop,
        trigger: GestureTrigger::Tap,
        modifier_mask: modifier::NONE,
        required_mode: None,
        action: SurfaceAction::TransportStop,
        priority: 10,
    },
    GestureRule {
        control: ControlId::TransportRec,
        trigger: GestureTrigger::Tap,
        modifier_mask: modifier::NONE,
        required_mode: None,
        action: SurfaceAction::RecordArmToggle,
        priority: 15,
    },
    GestureRule {
        control: ControlId::UndoBtn,
        trigger: GestureTrigger::Tap,
        modifier_mask: modifier::NONE,
        required_mode: None,
        action: SurfaceAction::Undo,
        priority: 20,
    },
    GestureRule {
        control: ControlId::UndoBtn,
        trigger: GestureTrigger::Tap,
        modifier_mask: modifier::SHIFT,
        required_mode: None,
        action: SurfaceAction::Redo,
        priority: 25,
    },
    GestureRule {
        control: ControlId::SaveBtn,
        trigger: GestureTrigger::Tap,
        modifier_mask: modifier::NONE,
        required_mode: None,
        action: SurfaceAction::SaveProject,
        priority: 30,
    },
    GestureRule {
        control: ControlId::PowerKey,
        trigger: GestureTrigger::LongPressMs(1500),
        modifier_mask: modifier::NONE,
        required_mode: None,
        action: SurfaceAction::RequestStandby,
        priority: 100,
    },
];

pub const fn validate_gesture_rules(rules: &[GestureRule]) -> bool {
    let mut i = 0;
    while i < rules.len() {
        if rules[i].modifier_mask.count_ones() > 1 {
            return false;
        }
        i += 1;
    }
    true
}

const _: () = {
    assert!(
        validate_gesture_rules(GESTURE_RULES),
        "GestureRule must allow at most 1 modifier bit"
    );
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gesture_validator_accepts_canonical_and_rejects_multi_modifier() {
        assert!(validate_gesture_rules(GESTURE_RULES));

        let bad_rules = [GestureRule {
            control: ControlId::UndoBtn,
            trigger: GestureTrigger::Tap,
            modifier_mask: modifier::SHIFT | modifier::FUNC,
            required_mode: None,
            action: SurfaceAction::Redo,
            priority: 1,
        }];
        assert!(!validate_gesture_rules(&bad_rules));
    }
}
