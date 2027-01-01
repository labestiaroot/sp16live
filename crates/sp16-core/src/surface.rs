use crate::focus::{PadMode, RackLayer};
use crate::ids::{FxSlotId, RackId, SendBusId, StepIdx, TrackId};

pub const POWER_SHEET_HOLD_MS: u16 = 1500;

// B3-04 / B3-05: timed hold safety/utility thresholds.
pub const USB_STOP_EJECT_HOLD_MS: u32 = 2_000;
pub const SHIFT_USB_STOP_RESCAN_HOLD_MS: u32 = 1_500;
pub const SHIFT_HOME_HOLD_MS: u32 = 600;
pub const STUCK_HOLD_WATCHDOG_MS: u32 = 15_000;

/// Generic no_std timed-hold guard with stuck-hold watchdog auto-release (B3-04/B3-05).
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct TimedHoldGuard {
    threshold_ms: u32,
    watchdog_ms: u32,
    held_ms: u32,
    pressed: bool,
    fired: bool,
    watchdog_tripped: bool,
}

impl TimedHoldGuard {
    #[inline]
    pub const fn new(threshold_ms: u32, watchdog_ms: u32) -> Self {
        Self {
            threshold_ms,
            watchdog_ms,
            held_ms: 0,
            pressed: false,
            fired: false,
            watchdog_tripped: false,
        }
    }

    #[inline]
    pub const fn usb_stop_eject() -> Self {
        Self::new(USB_STOP_EJECT_HOLD_MS, STUCK_HOLD_WATCHDOG_MS)
    }

    #[inline]
    pub const fn shift_usb_stop_rescan() -> Self {
        Self::new(SHIFT_USB_STOP_RESCAN_HOLD_MS, STUCK_HOLD_WATCHDOG_MS)
    }

    #[inline]
    pub const fn shift_home() -> Self {
        Self::new(SHIFT_HOME_HOLD_MS, STUCK_HOLD_WATCHDOG_MS)
    }

    /// Update with current pressed state and elapsed delta. Returns true exactly once when threshold is reached.
    pub fn update(&mut self, pressed: bool, dt_ms: u16) -> bool {
        if !pressed {
            self.held_ms = 0;
            self.pressed = false;
            self.fired = false;
            self.watchdog_tripped = false;
            return false;
        }
        if self.watchdog_tripped {
            return false;
        }
        self.pressed = true;
        self.held_ms = self.held_ms.saturating_add(dt_ms as u32);
        if !self.watchdog_tripped && self.held_ms >= self.watchdog_ms {
            // Auto-release on stuck hold.
            self.watchdog_tripped = true;
            self.pressed = false;
            self.fired = false;
            self.held_ms = 0;
            return false;
        }
        if !self.fired && self.held_ms >= self.threshold_ms {
            self.fired = true;
            return true;
        }
        false
    }

    #[inline]
    pub const fn held_ms(&self) -> u32 {
        self.held_ms
    }

    #[inline]
    pub const fn is_pressed(&self) -> bool {
        self.pressed
    }

    #[inline]
    pub const fn fired(&self) -> bool {
        self.fired
    }

    #[inline]
    pub const fn watchdog_tripped(&self) -> bool {
        self.watchdog_tripped
    }

    #[inline]
    pub const fn threshold_ms(&self) -> u32 {
        self.threshold_ms
    }
}

/// Per-step debounce (B3-08). 16 step keys.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct StepDebounce {
    last_change_ms: [u32; 16],
    initialized: u16,
    stable_pressed: u16,
}

impl StepDebounce {
    pub const DEBOUNCE_MS: u32 = 10;

    #[inline]
    pub const fn new() -> Self {
        Self {
            last_change_ms: [0; 16],
            initialized: 0,
            stable_pressed: 0,
        }
    }

    /// Feed raw pressed bitmask for 16 steps. Returns changed bits that became stable.
    pub fn feed(&mut self, raw_pressed_mask: u16, now_ms: u32) -> u16 {
        let mut changed = 0u16;
        let mut i = 0usize;
        while i < 16 {
            let bit = 1u16 << i;
            let raw = (raw_pressed_mask & bit) != 0;
            let stable = (self.stable_pressed & bit) != 0;
            if raw != stable {
                let last = self.last_change_ms[i];
                let elapsed = now_ms.wrapping_sub(last);
                if (self.initialized & bit) == 0 || elapsed >= Self::DEBOUNCE_MS {
                    if raw {
                        self.stable_pressed |= bit;
                    } else {
                        self.stable_pressed &= !bit;
                    }
                    self.initialized |= bit;
                    self.last_change_ms[i] = now_ms;
                    changed |= bit;
                }
            } else {
                self.initialized |= bit;
                self.last_change_ms[i] = now_ms;
            }
            i += 1;
        }
        changed
    }

    #[inline]
    pub const fn stable_pressed_mask(&self) -> u16 {
        self.stable_pressed
    }
}

impl Default for StepDebounce {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

/// Track length anchor helper (B3-08).
#[derive(Copy, Clone, Eq, PartialEq, Debug, Default)]
pub struct TrackLengthAnchor {
    pub start: u8,
    pub end: u8,
}

impl TrackLengthAnchor {
    #[inline]
    pub const fn new(start: u8, end: u8) -> Self {
        Self { start, end }
    }

    /// Move start anchor, clamping to <= end.
    #[inline]
    pub fn set_start(&mut self, start: u8) {
        self.start = start.min(self.end);
    }

    /// Move end anchor, clamping to >= start and <= max.
    #[inline]
    pub fn set_end(&mut self, end: u8, max: u8) {
        let e = if end > max { max } else { end };
        self.end = if e < self.start { self.start } else { e };
    }

    #[inline]
    pub const fn len(&self) -> u8 {
        self.end.saturating_sub(self.start).saturating_add(1)
    }

    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.start > self.end
    }
}

/// Pad mode hold-to-temp / release-to-restore state (B3-03).
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct PadModeHoldState {
    active: PadMode,
    previous: PadMode,
    held_mode: Option<PadMode>,
    hold_ms: u32,
    threshold_ms: u32,
    engaged: bool,
}

impl PadModeHoldState {
    pub const DEFAULT_THRESHOLD_MS: u32 = 300;

    #[inline]
    pub const fn new(active: PadMode) -> Self {
        Self {
            active,
            previous: active,
            held_mode: None,
            hold_ms: 0,
            threshold_ms: Self::DEFAULT_THRESHOLD_MS,
            engaged: false,
        }
    }

    #[inline]
    pub const fn active(&self) -> PadMode {
        self.active
    }

    #[inline]
    pub const fn previous(&self) -> PadMode {
        self.previous
    }

    #[inline]
    pub const fn is_engaged(&self) -> bool {
        self.engaged
    }

    /// Press a mode button.
    pub fn press(&mut self, mode: PadMode) {
        self.held_mode = Some(mode);
        self.hold_ms = 0;
        self.engaged = false;
        // Remember current as previous for hold-restore (including re-pressing active mode).
        self.previous = self.active;
    }

    /// Tick while held. When threshold crossed, temporarily switch to held mode.
    pub fn tick(&mut self, dt_ms: u16) {
        if let Some(mode) = self.held_mode {
            self.hold_ms = self.hold_ms.saturating_add(dt_ms as u32);
            if !self.engaged && self.hold_ms >= self.threshold_ms {
                self.engaged = true;
                self.active = mode;
            }
        }
    }

    /// Release the mode button. Returns the resulting active mode.
    /// Short tap (< threshold) latches new mode. Hold-and-release restores previous.
    pub fn release(&mut self, mode: PadMode) -> PadMode {
        if self.held_mode == Some(mode) {
            if self.engaged {
                // hold-and-release restores previous
                self.active = self.previous;
            } else {
                // short tap latches new mode
                self.previous = self.active;
                self.active = mode;
            }
            self.held_mode = None;
            self.hold_ms = 0;
            self.engaged = false;
        }
        self.active
    }
}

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
    pub const SCENE: u16 = 1 << 5;
    pub const TRACK: u16 = 1 << 6;
    pub const PATTERN: u16 = 1 << 7;
    pub const MUTE: u16 = 1 << 8;
    pub const STEP: u16 = 1 << 9;

    const ALL_SINGLE_BITS: [u16; 10] = [
        SHIFT, SCALE, FUNC, COPY, DELETE, SCENE, TRACK, PATTERN, MUTE, STEP,
    ];

    const _: () = {
        let mut i = 0;
        let mut union = 0u16;
        while i < ALL_SINGLE_BITS.len() {
            let bit = ALL_SINGLE_BITS[i];
            assert!(
                bit.count_ones() == 1,
                "every modifier constant must be a single bit"
            );
            assert!(
                (union & bit) == 0,
                "modifier bitmask constants must be pairwise disjoint"
            );
            union |= bit;
            i += 1;
        }
        assert!(NONE == 0);
    };
}

#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum ControlId {
    HomeBtn,
    SceneBtn,
    TrackBtn,
    PatternBtn,
    MuteBtn,
    SliceBtn,
    ScaleBtn,
    BackBtn,
    SelectorTurn,
    SelectorPush,
    Encoder(u8),
    EncoderTap(u8),
    Pad(u8),
    StepBtn(u8),
    BarBtn(u8),
    TransportPlay,
    TransportStop,
    TransportRec,
    StripModeBtn,
    StripHoldBtn,
    StripTouch,
    AfsActiveBtn,
    UsbStopBtn,
    PowerKey,
    RackPrev,
    RackNext,
    ModeBtn(PadMode),
    UndoBtn,
    RedoBtn,
    SaveBtn,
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
    TrackView,
    Mixer,
    FxBuses,
    Sequencer,
    Arranger,
    Sampling,
    Utility,
    SampleBrowser,
    TouchCal,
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
    TransportRestart,
    TransportStop,
    Panic,
    RecordArmToggle,
    MotionRecordArmToggle,
    Undo,
    Redo,
    SaveProject,
    StripModulate {
        pos: u8,
        two_finger: bool,
    },
    OpenScreen(ScreenId),
    ToggleRackLayer,
    ToggleSilentTrackMode,
    TogglePolymeterMode,
    ToggleMuteMode,
    ToggleArmMuteLatch,
    ToggleSliceMode,
    OpenSliceEditor,
    ToggleScaleMode,
    OpenScaleEditor,
    NavigateBack,
    OpenContextActionSheet,
    ResetBoundParam(u8),
    CycleStripMode,
    OpenStripAssignSheet,
    ToggleStripHold,
    ResetStripHold,
    ToggleAfsActive,
    OpenAfsRoutingSheet,
    UsbSafeEject,
    UsbRescan,
    RequestPowerSheet,
    RequestStandby,
}

impl SurfaceAction {
    /// M2 semantic alias for `SHIFT + SelectorPush` (`OpenContextActionSheet`).
    pub const OPEN_CONTEXT_SHEET: Self = Self::OpenContextActionSheet;
    /// M2 semantic alias for `SHIFT + BACK` (`Undo`).
    pub const GLOBAL_UNDO: Self = Self::Undo;
    /// M2 semantic alias for `SHIFT + STOP` (`Panic`).
    pub const GLOBAL_PANIC: Self = Self::Panic;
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
    // HOME (INV-V3-04: immediate Tap -> Home; SHIFT + HOME -> Utility; zero hidden timers)
    GestureRule {
        control: ControlId::HomeBtn,
        trigger: GestureTrigger::Tap,
        modifier_mask: modifier::NONE,
        required_mode: None,
        action: SurfaceAction::OpenScreen(ScreenId::Home),
        priority: 50,
    },
    GestureRule {
        control: ControlId::HomeBtn,
        trigger: GestureTrigger::Tap,
        modifier_mask: modifier::SHIFT,
        required_mode: None,
        action: SurfaceAction::OpenScreen(ScreenId::Utility),
        priority: 55,
    },
    // SCENE
    GestureRule {
        control: ControlId::SceneBtn,
        trigger: GestureTrigger::Tap,
        modifier_mask: modifier::NONE,
        required_mode: None,
        action: SurfaceAction::ToggleRackLayer,
        priority: 40,
    },
    GestureRule {
        control: ControlId::SceneBtn,
        trigger: GestureTrigger::Tap,
        modifier_mask: modifier::SHIFT,
        required_mode: None,
        action: SurfaceAction::OpenScreen(ScreenId::Mixer),
        priority: 45,
    },
    // TRACK
    GestureRule {
        control: ControlId::TrackBtn,
        trigger: GestureTrigger::Tap,
        modifier_mask: modifier::NONE,
        required_mode: None,
        action: SurfaceAction::ToggleSilentTrackMode,
        priority: 40,
    },
    GestureRule {
        control: ControlId::TrackBtn,
        trigger: GestureTrigger::Tap,
        modifier_mask: modifier::SHIFT,
        required_mode: None,
        action: SurfaceAction::OpenScreen(ScreenId::TrackView),
        priority: 45,
    },
    // PATTERN
    GestureRule {
        control: ControlId::PatternBtn,
        trigger: GestureTrigger::Tap,
        modifier_mask: modifier::NONE,
        required_mode: None,
        action: SurfaceAction::OpenScreen(ScreenId::Sequencer),
        priority: 40,
    },
    GestureRule {
        control: ControlId::PatternBtn,
        trigger: GestureTrigger::Tap,
        modifier_mask: modifier::SHIFT,
        required_mode: None,
        action: SurfaceAction::TogglePolymeterMode,
        priority: 45,
    },
    // MUTE
    GestureRule {
        control: ControlId::MuteBtn,
        trigger: GestureTrigger::Tap,
        modifier_mask: modifier::NONE,
        required_mode: None,
        action: SurfaceAction::ToggleMuteMode,
        priority: 40,
    },
    GestureRule {
        control: ControlId::MuteBtn,
        trigger: GestureTrigger::Tap,
        modifier_mask: modifier::SHIFT,
        required_mode: None,
        action: SurfaceAction::ToggleArmMuteLatch,
        priority: 45,
    },
    // SLICE
    GestureRule {
        control: ControlId::SliceBtn,
        trigger: GestureTrigger::Tap,
        modifier_mask: modifier::NONE,
        required_mode: None,
        action: SurfaceAction::ToggleSliceMode,
        priority: 40,
    },
    GestureRule {
        control: ControlId::SliceBtn,
        trigger: GestureTrigger::Tap,
        modifier_mask: modifier::SHIFT,
        required_mode: None,
        action: SurfaceAction::OpenSliceEditor,
        priority: 45,
    },
    // SCALE
    GestureRule {
        control: ControlId::ScaleBtn,
        trigger: GestureTrigger::Tap,
        modifier_mask: modifier::NONE,
        required_mode: None,
        action: SurfaceAction::ToggleScaleMode,
        priority: 40,
    },
    GestureRule {
        control: ControlId::ScaleBtn,
        trigger: GestureTrigger::Tap,
        modifier_mask: modifier::SHIFT,
        required_mode: None,
        action: SurfaceAction::OpenScaleEditor,
        priority: 45,
    },
    // BACK
    GestureRule {
        control: ControlId::BackBtn,
        trigger: GestureTrigger::Tap,
        modifier_mask: modifier::NONE,
        required_mode: None,
        action: SurfaceAction::NavigateBack,
        priority: 50,
    },
    GestureRule {
        control: ControlId::BackBtn,
        trigger: GestureTrigger::Tap,
        modifier_mask: modifier::SHIFT,
        required_mode: None,
        action: SurfaceAction::Undo,
        priority: 55,
    },
    // SELECTOR PUSH (SHIFT -> 1-hand Context Action Sheet)
    GestureRule {
        control: ControlId::SelectorPush,
        trigger: GestureTrigger::Tap,
        modifier_mask: modifier::SHIFT,
        required_mode: None,
        action: SurfaceAction::OpenContextActionSheet,
        priority: 45,
    },
    // K1-K6 ENCODER COLUMN TAP RESET (INV-V3-07: SHIFT + EncoderTap(0..=5))
    GestureRule {
        control: ControlId::EncoderTap(0),
        trigger: GestureTrigger::Tap,
        modifier_mask: modifier::SHIFT,
        required_mode: None,
        action: SurfaceAction::ResetBoundParam(0),
        priority: 45,
    },
    GestureRule {
        control: ControlId::EncoderTap(1),
        trigger: GestureTrigger::Tap,
        modifier_mask: modifier::SHIFT,
        required_mode: None,
        action: SurfaceAction::ResetBoundParam(1),
        priority: 45,
    },
    GestureRule {
        control: ControlId::EncoderTap(2),
        trigger: GestureTrigger::Tap,
        modifier_mask: modifier::SHIFT,
        required_mode: None,
        action: SurfaceAction::ResetBoundParam(2),
        priority: 45,
    },
    GestureRule {
        control: ControlId::EncoderTap(3),
        trigger: GestureTrigger::Tap,
        modifier_mask: modifier::SHIFT,
        required_mode: None,
        action: SurfaceAction::ResetBoundParam(3),
        priority: 45,
    },
    GestureRule {
        control: ControlId::EncoderTap(4),
        trigger: GestureTrigger::Tap,
        modifier_mask: modifier::SHIFT,
        required_mode: None,
        action: SurfaceAction::ResetBoundParam(4),
        priority: 45,
    },
    GestureRule {
        control: ControlId::EncoderTap(5),
        trigger: GestureTrigger::Tap,
        modifier_mask: modifier::SHIFT,
        required_mode: None,
        action: SurfaceAction::ResetBoundParam(5),
        priority: 45,
    },
    // TRANSPORT
    GestureRule {
        control: ControlId::TransportPlay,
        trigger: GestureTrigger::Tap,
        modifier_mask: modifier::NONE,
        required_mode: None,
        action: SurfaceAction::TransportToggle,
        priority: 10,
    },
    GestureRule {
        control: ControlId::TransportPlay,
        trigger: GestureTrigger::Tap,
        modifier_mask: modifier::SHIFT,
        required_mode: None,
        action: SurfaceAction::TransportRestart,
        priority: 15,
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
        control: ControlId::TransportStop,
        trigger: GestureTrigger::Tap,
        modifier_mask: modifier::SHIFT,
        required_mode: None,
        action: SurfaceAction::Panic,
        priority: 90,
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
        control: ControlId::TransportRec,
        trigger: GestureTrigger::Tap,
        modifier_mask: modifier::SHIFT,
        required_mode: None,
        action: SurfaceAction::MotionRecordArmToggle,
        priority: 20,
    },
    // TOUCH STRIP & PROPHET-6 AFS
    GestureRule {
        control: ControlId::StripModeBtn,
        trigger: GestureTrigger::Tap,
        modifier_mask: modifier::NONE,
        required_mode: None,
        action: SurfaceAction::CycleStripMode,
        priority: 30,
    },
    GestureRule {
        control: ControlId::StripModeBtn,
        trigger: GestureTrigger::Tap,
        modifier_mask: modifier::SHIFT,
        required_mode: None,
        action: SurfaceAction::OpenStripAssignSheet,
        priority: 35,
    },
    GestureRule {
        control: ControlId::StripHoldBtn,
        trigger: GestureTrigger::Tap,
        modifier_mask: modifier::NONE,
        required_mode: None,
        action: SurfaceAction::ToggleStripHold,
        priority: 30,
    },
    GestureRule {
        control: ControlId::StripHoldBtn,
        trigger: GestureTrigger::Tap,
        modifier_mask: modifier::SHIFT,
        required_mode: None,
        action: SurfaceAction::ResetStripHold,
        priority: 35,
    },
    GestureRule {
        control: ControlId::AfsActiveBtn,
        trigger: GestureTrigger::Tap,
        modifier_mask: modifier::NONE,
        required_mode: None,
        action: SurfaceAction::ToggleAfsActive,
        priority: 30,
    },
    GestureRule {
        control: ControlId::AfsActiveBtn,
        trigger: GestureTrigger::Tap,
        modifier_mask: modifier::SHIFT,
        required_mode: None,
        action: SurfaceAction::OpenAfsRoutingSheet,
        priority: 35,
    },
    // USB STOP
    GestureRule {
        control: ControlId::UsbStopBtn,
        trigger: GestureTrigger::Tap,
        modifier_mask: modifier::NONE,
        required_mode: None,
        action: SurfaceAction::UsbSafeEject,
        priority: 60,
    },
    GestureRule {
        control: ControlId::UsbStopBtn,
        trigger: GestureTrigger::Tap,
        modifier_mask: modifier::SHIFT,
        required_mode: None,
        action: SurfaceAction::UsbRescan,
        priority: 65,
    },
    // DEDICATED UNDO / REDO / SAVE CONTROLS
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
        control: ControlId::RedoBtn,
        trigger: GestureTrigger::Tap,
        modifier_mask: modifier::NONE,
        required_mode: None,
        action: SurfaceAction::Redo,
        priority: 20,
    },
    GestureRule {
        control: ControlId::SaveBtn,
        trigger: GestureTrigger::Tap,
        modifier_mask: modifier::NONE,
        required_mode: None,
        action: SurfaceAction::SaveProject,
        priority: 30,
    },
    // POWER KEY (>= 1500 ms hold -> RequestPowerSheet; short taps ignored)
    GestureRule {
        control: ControlId::PowerKey,
        trigger: GestureTrigger::LongPressMs(POWER_SHEET_HOLD_MS),
        modifier_mask: modifier::NONE,
        required_mode: None,
        action: SurfaceAction::RequestPowerSheet,
        priority: 100,
    },
];

/// Verifies `INV-V3-04`: `ControlId::HomeBtn` must never bind `DoubleTap` or `LongPressMs(_)`.
pub const fn validate_no_home_timers(rules: &[GestureRule]) -> bool {
    let mut i = 0;
    while i < rules.len() {
        if matches!(rules[i].control, ControlId::HomeBtn)
            && matches!(
                rules[i].trigger,
                GestureTrigger::DoubleTap | GestureTrigger::LongPressMs(_)
            )
        {
            return false;
        }
        i += 1;
    }
    true
}

/// Verifies both `INV-V3-03` (`<= 1` modifier bit per rule) and `INV-V3-04` (no hidden HOME timers).
pub const fn validate_gesture_rules(rules: &[GestureRule]) -> bool {
    let mut i = 0;
    while i < rules.len() {
        if rules[i].modifier_mask.count_ones() > 1 {
            return false;
        }
        if matches!(rules[i].control, ControlId::HomeBtn)
            && matches!(
                rules[i].trigger,
                GestureTrigger::DoubleTap | GestureTrigger::LongPressMs(_)
            )
        {
            return false;
        }
        i += 1;
    }
    true
}

const _: () = {
    assert!(
        validate_gesture_rules(GESTURE_RULES),
        "GestureRule must allow at most 1 modifier bit (INV-V3-03)"
    );
    assert!(
        validate_no_home_timers(GESTURE_RULES),
        "ControlId::HomeBtn must never bind DoubleTap or LongPressMs (INV-V3-04)"
    );
};

/// Deterministic `#![no_std]` 1-hand input router enforcing `INV-V3-03` (zero multi-modifier
/// chords), `INV-V3-04` (zero-delay HOME tap), and `>= 1500 ms` `PowerKey` hold tracking.
#[derive(Copy, Clone, Eq, PartialEq, Debug, Default)]
pub struct InputRouter {
    power_held_ms: u32,
    power_sheet_emitted: bool,
}

fn resolve_rules(
    rules: &[GestureRule],
    control: ControlId,
    trigger: GestureTrigger,
    active_modifiers: u16,
    active_pad_mode: PadMode,
) -> Option<SurfaceAction> {
    if active_modifiers.count_ones() > 1 {
        return None;
    }

    let mut best: Option<&GestureRule> = None;
    for rule in rules {
        if rule.control != control {
            continue;
        }
        if rule.modifier_mask != active_modifiers {
            continue;
        }
        if let Some(req_mode) = rule.required_mode {
            if req_mode != active_pad_mode {
                continue;
            }
        }
        let trigger_matches = match (rule.trigger, trigger) {
            (GestureTrigger::LongPressMs(min_ms), GestureTrigger::LongPressMs(held_ms)) => {
                held_ms >= min_ms
            }
            (a, b) => a == b,
        };
        if !trigger_matches {
            continue;
        }

        let replace = match best {
            None => true,
            Some(prev) => {
                let rule_specific = rule.required_mode.is_some();
                let prev_specific = prev.required_mode.is_some();
                if rule_specific != prev_specific {
                    rule_specific
                } else {
                    rule.priority > prev.priority
                }
            }
        };
        if replace {
            best = Some(rule);
        }
    }

    best.map(|rule| rule.action)
}

impl InputRouter {
    #[inline]
    pub const fn new() -> Self {
        Self {
            power_held_ms: 0,
            power_sheet_emitted: false,
        }
    }

    /// Resolves a physical control event against `GESTURE_RULES`.
    ///
    /// Rejects any multi-modifier chord (`active_modifiers.count_ones() > 1` -> `None`)
    /// per `INV-V3-03`. For `LongPressMs`, a rule requiring `min_ms` matches any incoming
    /// `LongPressMs(held_ms)` with `held_ms >= min_ms` (ignoring `< 1500 ms` power presses).
    pub fn resolve(
        &self,
        control: ControlId,
        trigger: GestureTrigger,
        active_modifiers: u16,
        active_pad_mode: PadMode,
    ) -> Option<SurfaceAction> {
        resolve_rules(
            GESTURE_RULES,
            control,
            trigger,
            active_modifiers,
            active_pad_mode,
        )
    }

    /// Tracks continuous `PowerKey` press duration across polling ticks.
    ///
    /// Short taps (`< 1500 ms`) are ignored. Emits `Some(SurfaceAction::RequestPowerSheet)`
    /// exactly once per continuous hold when accumulated duration reaches `>= 1500 ms`.
    pub fn update_power_key(&mut self, pressed: bool, dt_ms: u16) -> Option<SurfaceAction> {
        if !pressed {
            self.power_held_ms = 0;
            self.power_sheet_emitted = false;
            return None;
        }

        self.power_held_ms = self.power_held_ms.saturating_add(dt_ms as u32);
        if !self.power_sheet_emitted && self.power_held_ms >= POWER_SHEET_HOLD_MS as u32 {
            self.power_sheet_emitted = true;
            return self.resolve(
                ControlId::PowerKey,
                GestureTrigger::LongPressMs(POWER_SHEET_HOLD_MS),
                modifier::NONE,
                PadMode::TrackTrigger,
            );
        }
        None
    }

    #[inline]
    pub const fn power_held_ms(&self) -> u32 {
        self.power_held_ms
    }

    #[inline]
    pub const fn power_sheet_emitted(&self) -> bool {
        self.power_sheet_emitted
    }

    #[inline]
    pub fn reset_power_key(&mut self) {
        self.power_held_ms = 0;
        self.power_sheet_emitted = false;
    }
}

/// Run-based velocity-sensitive encoder accelerator (per-encoder instance).
#[derive(Copy, Clone, Debug)]
pub struct EncoderAccel {
    last_turn_ms: u64,
    last_direction: i8,
    run_count: u16,
    ema_interval_ms: f32,
    have_ema: bool,
    initialized: bool,
    current_multiplier: i32,
}

impl Default for EncoderAccel {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

impl EncoderAccel {
    pub const IDLE_RESET_MS: u64 = 350;
    pub const ALPHA: f32 = 0.35;

    #[inline]
    pub const fn new() -> Self {
        Self {
            last_turn_ms: 0,
            last_direction: 0,
            run_count: 0,
            ema_interval_ms: 0.0,
            have_ema: false,
            initialized: false,
            current_multiplier: 1,
        }
    }

    #[inline]
    pub const fn max_multiplier_for_steps(knob_steps: u16) -> i32 {
        if knob_steps <= 16 {
            1
        } else if knob_steps <= 64 {
            2
        } else if knob_steps <= 256 {
            4
        } else {
            8
        }
    }

    pub fn accelerate(&mut self, delta: i8, now_ms: u64, knob_steps: u16) -> i32 {
        if delta == 0 {
            return 0;
        }
        let dir = if delta > 0 { 1i8 } else { -1i8 };

        // Idle timeout / direction change resets run.
        let idle_reset = !self.initialized
            || now_ms.saturating_sub(self.last_turn_ms) > Self::IDLE_RESET_MS
            || (self.last_direction != 0 && dir != self.last_direction);

        if idle_reset {
            self.run_count = 0;
            self.have_ema = false;
            self.ema_interval_ms = 0.0;
            self.current_multiplier = 1;
        }

        if self.initialized && !idle_reset {
            let dt = now_ms.saturating_sub(self.last_turn_ms) as f32;
            if self.have_ema {
                self.ema_interval_ms =
                    Self::ALPHA * dt + (1.0 - Self::ALPHA) * self.ema_interval_ms;
            } else {
                self.ema_interval_ms = dt;
                self.have_ema = true;
            }
        }

        self.last_turn_ms = now_ms;
        self.last_direction = dir;
        self.initialized = true;
        self.run_count = self.run_count.saturating_add(1);

        // Warm-up: first 2 detents return 1x.
        if self.run_count <= 2 {
            self.current_multiplier = 1;
        } else if self.have_ema {
            let ema = self.ema_interval_ms;
            // Hysteresis: only change tier on clear crossing.
            let target = if ema < 10.0 {
                8
            } else if ema < 25.0 {
                4
            } else if ema < 70.0 {
                2
            } else {
                1
            };
            // Hysteresis: avoid rapid toggling by requiring a gap.
            let new_mult = if target > self.current_multiplier {
                // speed up only if clearly faster
                if (self.current_multiplier == 1 && ema < 60.0)
                    || (self.current_multiplier == 2 && ema < 20.0)
                    || (self.current_multiplier == 4 && ema < 8.0)
                {
                    target
                } else {
                    self.current_multiplier
                }
            } else if target < self.current_multiplier {
                if (self.current_multiplier == 2 && ema > 80.0)
                    || (self.current_multiplier == 4 && ema > 30.0)
                    || (self.current_multiplier == 8 && ema > 12.0)
                {
                    target
                } else {
                    self.current_multiplier
                }
            } else {
                target
            };
            self.current_multiplier = new_mult;
        }

        let cap = Self::max_multiplier_for_steps(knob_steps);
        let mult = self.current_multiplier.min(cap);
        let result = (delta as i32) * mult;
        result.clamp(-64, 64)
    }
}

/// Thermal state machine with hysteresis.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum ThermalState {
    Normal,
    Caution,
    Critical,
}

#[derive(Copy, Clone, Debug)]
pub struct ThermalMonitor {
    state: ThermalState,
}

impl Default for ThermalMonitor {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

impl ThermalMonitor {
    #[inline]
    pub const fn new() -> Self {
        Self {
            state: ThermalState::Normal,
        }
    }

    #[inline]
    pub const fn state(&self) -> ThermalState {
        self.state
    }

    pub fn update(&mut self, millic: i32) -> ThermalState {
        let next = match self.state {
            ThermalState::Normal => {
                if millic >= 90_000 {
                    ThermalState::Critical
                } else if millic >= 80_000 {
                    ThermalState::Caution
                } else {
                    ThermalState::Normal
                }
            }
            ThermalState::Caution => {
                if millic >= 90_000 {
                    ThermalState::Critical
                } else if millic <= 75_000 {
                    ThermalState::Normal
                } else {
                    ThermalState::Caution
                }
            }
            ThermalState::Critical => {
                if millic <= 85_000 {
                    ThermalState::Caution
                } else {
                    ThermalState::Critical
                }
            }
        };
        self.state = next;
        next
    }

    #[inline]
    pub fn feed(&mut self, millic: i32) -> ThermalState {
        self.update(millic)
    }

    #[inline]
    pub fn observe(&mut self, millic: i32) -> ThermalState {
        self.update(millic)
    }

    #[inline]
    pub fn on_reading(&mut self, millic: i32) -> Option<ThermalState> {
        let prev = self.state;
        let next = self.update(millic);
        if next != prev {
            Some(next)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gesture_validator_accepts_canonical_and_rejects_multi_modifier() {
        assert!(validate_gesture_rules(GESTURE_RULES));
        assert!(validate_no_home_timers(GESTURE_RULES));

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

    #[test]
    fn gesture_validator_rejects_home_hidden_timers() {
        let bad_double_tap = [GestureRule {
            control: ControlId::HomeBtn,
            trigger: GestureTrigger::DoubleTap,
            modifier_mask: modifier::NONE,
            required_mode: None,
            action: SurfaceAction::OpenScreen(ScreenId::Utility),
            priority: 1,
        }];
        assert!(!validate_no_home_timers(&bad_double_tap));
        assert!(!validate_gesture_rules(&bad_double_tap));

        let bad_long_press = [GestureRule {
            control: ControlId::HomeBtn,
            trigger: GestureTrigger::LongPressMs(500),
            modifier_mask: modifier::NONE,
            required_mode: None,
            action: SurfaceAction::OpenScreen(ScreenId::Utility),
            priority: 1,
        }];
        assert!(!validate_no_home_timers(&bad_long_press));
        assert!(!validate_gesture_rules(&bad_long_press));
    }

    #[test]
    fn input_router_prefers_mode_specific_rule_over_higher_priority_generic() {
        let rules = [
            GestureRule {
                control: ControlId::MuteBtn,
                trigger: GestureTrigger::Tap,
                modifier_mask: modifier::NONE,
                required_mode: None,
                action: SurfaceAction::ToggleMuteMode,
                priority: 90,
            },
            GestureRule {
                control: ControlId::MuteBtn,
                trigger: GestureTrigger::Tap,
                modifier_mask: modifier::NONE,
                required_mode: Some(PadMode::Mute),
                action: SurfaceAction::OpenScreen(ScreenId::Mixer),
                priority: 10,
            },
        ];

        assert_eq!(
            resolve_rules(
                &rules,
                ControlId::MuteBtn,
                GestureTrigger::Tap,
                modifier::NONE,
                PadMode::Mute,
            ),
            Some(SurfaceAction::OpenScreen(ScreenId::Mixer))
        );
        assert_eq!(
            resolve_rules(
                &rules,
                ControlId::MuteBtn,
                GestureTrigger::Tap,
                modifier::NONE,
                PadMode::TrackTrigger,
            ),
            Some(SurfaceAction::ToggleMuteMode)
        );
    }

    #[test]
    fn input_router_resolves_all_canonical_1_hand_bindings() {
        let router = InputRouter::new();
        let m = PadMode::TrackTrigger;

        assert_eq!(
            router.resolve(ControlId::HomeBtn, GestureTrigger::Tap, modifier::NONE, m),
            Some(SurfaceAction::OpenScreen(ScreenId::Home))
        );
        assert_eq!(
            router.resolve(ControlId::HomeBtn, GestureTrigger::Tap, modifier::SHIFT, m),
            Some(SurfaceAction::OpenScreen(ScreenId::Utility))
        );
        assert_eq!(
            router.resolve(
                ControlId::HomeBtn,
                GestureTrigger::LongPressMs(1500),
                modifier::NONE,
                m
            ),
            None
        );

        assert_eq!(
            router.resolve(ControlId::SceneBtn, GestureTrigger::Tap, modifier::NONE, m),
            Some(SurfaceAction::ToggleRackLayer)
        );
        assert_eq!(
            router.resolve(ControlId::SceneBtn, GestureTrigger::Tap, modifier::SHIFT, m),
            Some(SurfaceAction::OpenScreen(ScreenId::Mixer))
        );
        assert_eq!(
            router.resolve(ControlId::TrackBtn, GestureTrigger::Tap, modifier::NONE, m),
            Some(SurfaceAction::ToggleSilentTrackMode)
        );
        assert_eq!(
            router.resolve(ControlId::TrackBtn, GestureTrigger::Tap, modifier::SHIFT, m),
            Some(SurfaceAction::OpenScreen(ScreenId::TrackView))
        );
        assert_eq!(
            router.resolve(
                ControlId::PatternBtn,
                GestureTrigger::Tap,
                modifier::NONE,
                m
            ),
            Some(SurfaceAction::OpenScreen(ScreenId::Sequencer))
        );
        assert_eq!(
            router.resolve(
                ControlId::PatternBtn,
                GestureTrigger::Tap,
                modifier::SHIFT,
                m
            ),
            Some(SurfaceAction::TogglePolymeterMode)
        );
        assert_eq!(
            router.resolve(ControlId::MuteBtn, GestureTrigger::Tap, modifier::NONE, m),
            Some(SurfaceAction::ToggleMuteMode)
        );
        assert_eq!(
            router.resolve(ControlId::MuteBtn, GestureTrigger::Tap, modifier::SHIFT, m),
            Some(SurfaceAction::ToggleArmMuteLatch)
        );
        assert_eq!(
            router.resolve(ControlId::SliceBtn, GestureTrigger::Tap, modifier::NONE, m),
            Some(SurfaceAction::ToggleSliceMode)
        );
        assert_eq!(
            router.resolve(ControlId::SliceBtn, GestureTrigger::Tap, modifier::SHIFT, m),
            Some(SurfaceAction::OpenSliceEditor)
        );
        assert_eq!(
            router.resolve(ControlId::ScaleBtn, GestureTrigger::Tap, modifier::NONE, m),
            Some(SurfaceAction::ToggleScaleMode)
        );
        assert_eq!(
            router.resolve(ControlId::ScaleBtn, GestureTrigger::Tap, modifier::SHIFT, m),
            Some(SurfaceAction::OpenScaleEditor)
        );
        assert_eq!(
            router.resolve(ControlId::BackBtn, GestureTrigger::Tap, modifier::NONE, m),
            Some(SurfaceAction::NavigateBack)
        );
        assert_eq!(
            router.resolve(ControlId::BackBtn, GestureTrigger::Tap, modifier::SHIFT, m),
            Some(SurfaceAction::Undo)
        );
        assert_eq!(
            router.resolve(
                ControlId::SelectorPush,
                GestureTrigger::Tap,
                modifier::SHIFT,
                m
            ),
            Some(SurfaceAction::OpenContextActionSheet)
        );

        for col in 0..=5u8 {
            assert_eq!(
                router.resolve(
                    ControlId::EncoderTap(col),
                    GestureTrigger::Tap,
                    modifier::SHIFT,
                    m
                ),
                Some(SurfaceAction::ResetBoundParam(col))
            );
        }

        assert_eq!(
            router.resolve(
                ControlId::TransportPlay,
                GestureTrigger::Tap,
                modifier::NONE,
                m
            ),
            Some(SurfaceAction::TransportToggle)
        );
        assert_eq!(
            router.resolve(
                ControlId::TransportStop,
                GestureTrigger::Tap,
                modifier::NONE,
                m
            ),
            Some(SurfaceAction::TransportStop)
        );
        assert_eq!(
            router.resolve(
                ControlId::TransportStop,
                GestureTrigger::Tap,
                modifier::SHIFT,
                m
            ),
            Some(SurfaceAction::Panic)
        );
        assert_eq!(
            router.resolve(
                ControlId::TransportRec,
                GestureTrigger::Tap,
                modifier::NONE,
                m
            ),
            Some(SurfaceAction::RecordArmToggle)
        );
        assert_eq!(
            router.resolve(
                ControlId::UsbStopBtn,
                GestureTrigger::Tap,
                modifier::NONE,
                m
            ),
            Some(SurfaceAction::UsbSafeEject)
        );
    }

    #[test]
    fn input_router_rejects_multi_modifier_chords_and_tracks_power_hold() {
        let mut router = InputRouter::new();
        let m = PadMode::TrackTrigger;

        // Multi-modifier chords MUST always return None (INV-V3-03).
        assert_eq!(
            router.resolve(
                ControlId::HomeBtn,
                GestureTrigger::Tap,
                modifier::SHIFT | modifier::SCENE,
                m
            ),
            None
        );
        assert_eq!(
            router.resolve(
                ControlId::TransportStop,
                GestureTrigger::Tap,
                modifier::SHIFT | modifier::MUTE,
                m
            ),
            None
        );

        // Short taps and < 1500 ms holds on PowerKey are ignored.
        assert_eq!(
            router.resolve(ControlId::PowerKey, GestureTrigger::Tap, modifier::NONE, m),
            None
        );
        assert_eq!(
            router.resolve(
                ControlId::PowerKey,
                GestureTrigger::LongPressMs(1499),
                modifier::NONE,
                m
            ),
            None
        );
        assert_eq!(
            router.resolve(
                ControlId::PowerKey,
                GestureTrigger::LongPressMs(1500),
                modifier::NONE,
                m
            ),
            Some(SurfaceAction::RequestPowerSheet)
        );

        // Incremental tick tracking: short 900 ms tap ignored, 1500 ms hold emits once.
        for _ in 0..300 {
            assert_eq!(router.update_power_key(true, 3), None);
        }
        assert_eq!(router.power_held_ms(), 900);
        assert_eq!(router.update_power_key(false, 3), None);
        assert_eq!(router.power_held_ms(), 0);

        for _ in 0..499 {
            assert_eq!(router.update_power_key(true, 3), None);
        }
        assert_eq!(router.power_held_ms(), 1497);
        assert_eq!(
            router.update_power_key(true, 3),
            Some(SurfaceAction::RequestPowerSheet)
        );
        assert!(router.power_sheet_emitted());
        assert_eq!(router.update_power_key(true, 3), None);
        assert_eq!(router.update_power_key(false, 3), None);
        assert!(!router.power_sheet_emitted());
    }

    #[test]
    fn screen_id_default_is_home() {
        assert_eq!(ScreenId::default(), ScreenId::Home);
    }

    #[test]
    fn m2_one_hand_gestures_and_invariants_verified() {
        assert!(validate_gesture_rules(GESTURE_RULES));
        assert!(validate_no_home_timers(GESTURE_RULES));

        let router = InputRouter::new();
        let all_modes = [
            PadMode::TrackTrigger,
            PadMode::Mute,
            PadMode::Chromatic,
            PadMode::Slice,
            PadMode::StepSelect,
            PadMode::Scene,
            PadMode::Pattern,
            PadMode::RackSelect,
        ];

        for mode in all_modes {
            // SHIFT + SelectorPush -> OpenContextActionSheet (OPEN_CONTEXT_SHEET)
            assert_eq!(
                router.resolve(
                    ControlId::SelectorPush,
                    GestureTrigger::Tap,
                    modifier::SHIFT,
                    mode
                ),
                Some(SurfaceAction::OPEN_CONTEXT_SHEET)
            );
            // SHIFT + BACK -> Undo (GLOBAL_UNDO), plain BACK -> NavigateBack
            assert_eq!(
                router.resolve(
                    ControlId::BackBtn,
                    GestureTrigger::Tap,
                    modifier::SHIFT,
                    mode
                ),
                Some(SurfaceAction::GLOBAL_UNDO)
            );
            assert_eq!(
                router.resolve(
                    ControlId::BackBtn,
                    GestureTrigger::Tap,
                    modifier::NONE,
                    mode
                ),
                Some(SurfaceAction::NavigateBack)
            );
            // SHIFT + STOP -> Panic (GLOBAL_PANIC), plain STOP -> TransportStop
            assert_eq!(
                router.resolve(
                    ControlId::TransportStop,
                    GestureTrigger::Tap,
                    modifier::SHIFT,
                    mode
                ),
                Some(SurfaceAction::GLOBAL_PANIC)
            );
            assert_eq!(
                router.resolve(
                    ControlId::TransportStop,
                    GestureTrigger::Tap,
                    modifier::NONE,
                    mode
                ),
                Some(SurfaceAction::TransportStop)
            );

            // Multi-modifier chords on M2 global shortcuts MUST be rejected (INV-V3-03).
            for ctrl in [
                ControlId::SelectorPush,
                ControlId::BackBtn,
                ControlId::TransportStop,
            ] {
                assert_eq!(
                    router.resolve(
                        ctrl,
                        GestureTrigger::Tap,
                        modifier::SHIFT | modifier::FUNC,
                        mode
                    ),
                    None
                );
            }
        }
    }

    #[test]
    fn pad_mode_hold_repress_active_keeps_active_on_release() {
        let mut state = PadModeHoldState::new(PadMode::TrackTrigger);
        state.press(PadMode::Mute);
        assert_eq!(state.release(PadMode::Mute), PadMode::Mute);
        assert_eq!(state.previous(), PadMode::TrackTrigger);

        // Press and hold the already-active mode: release must not restore stale previous.
        state.press(PadMode::Mute);
        state.tick((PadModeHoldState::DEFAULT_THRESHOLD_MS + 1) as u16);
        assert!(state.is_engaged());
        assert_eq!(state.release(PadMode::Mute), PadMode::Mute);
        assert_eq!(state.previous(), PadMode::Mute);
    }

    #[test]
    fn encoder_accel_zero_timestamp_initializes_and_accelerates() {
        let mut accel = EncoderAccel::new();
        assert_eq!(accel.accelerate(1, 0, 1024), 1);
        assert_eq!(accel.accelerate(1, 4, 1024), 1);
        assert_eq!(accel.accelerate(1, 8, 1024), 8);
    }

    #[test]
    fn encoder_accel_warmup_and_reset() {
        let mut a = EncoderAccel::new();
        assert_eq!(a.accelerate(1, 100, 256), 1);
        assert_eq!(a.accelerate(1, 105, 256), 1); // warmup second
                                                  // direction change resets
        assert_eq!(a.accelerate(-1, 110, 256), -1);
        // idle timeout reset
        let mut b = EncoderAccel::new();
        let _ = b.accelerate(1, 100, 256);
        let _ = b.accelerate(1, 105, 256);
        let _ = b.accelerate(1, 110, 256);
        assert_eq!(b.accelerate(1, 500, 256), 1); // idle >350 resets run -> warmup
    }

    #[test]
    fn encoder_accel_max_multiplier_for_steps() {
        assert_eq!(EncoderAccel::max_multiplier_for_steps(8), 1);
        assert_eq!(EncoderAccel::max_multiplier_for_steps(16), 1);
        assert_eq!(EncoderAccel::max_multiplier_for_steps(32), 2);
        assert_eq!(EncoderAccel::max_multiplier_for_steps(64), 2);
        assert_eq!(EncoderAccel::max_multiplier_for_steps(128), 4);
        assert_eq!(EncoderAccel::max_multiplier_for_steps(256), 4);
        assert_eq!(EncoderAccel::max_multiplier_for_steps(512), 8);
    }

    #[test]
    fn thermal_monitor_hysteresis() {
        let mut t = ThermalMonitor::new();
        assert_eq!(t.state(), ThermalState::Normal);
        assert_eq!(t.update(79_999), ThermalState::Normal);
        assert_eq!(t.update(80_000), ThermalState::Caution);
        // clear only at <=75k
        assert_eq!(t.update(76_000), ThermalState::Caution);
        assert_eq!(t.update(75_000), ThermalState::Normal);
        // critical
        let mut t2 = ThermalMonitor::new();
        assert_eq!(t2.update(90_000), ThermalState::Critical);
        assert_eq!(t2.update(86_000), ThermalState::Critical);
        assert_eq!(t2.update(85_000), ThermalState::Caution);
    }

    #[test]
    fn step_debounce_initial_change_at_zero_is_still_debounced() {
        let mut db = StepDebounce::new();
        assert_eq!(db.feed(1, 0), 1);
        assert_eq!(db.stable_pressed_mask(), 1);
        assert_eq!(db.feed(0, 1), 0);
        assert_eq!(db.stable_pressed_mask(), 1);
        assert_eq!(db.feed(0, 10), 1);
        assert_eq!(db.stable_pressed_mask(), 0);
    }
}
