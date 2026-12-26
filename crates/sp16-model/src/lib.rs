#![forbid(unsafe_code)]

pub mod cbor;
pub mod config;

use std::collections::VecDeque;

use sp16_core::{
    FocusContext, PadMode, RackId, RackLayer, RawTouchSample, ScreenId, TouchCalError,
    TouchCalibration, TouchPoint, TrackId, RACK_COUNT, TRACK_COUNT,
};

pub use cbor::{
    decode_cbor, decode_cbor_with_limits, encode_cbor, CborError, CborLimits, CborValue,
    DEFAULT_MAX_ARRAY_ENTRIES, DEFAULT_MAX_DEPTH, DEFAULT_MAX_INPUT_BYTES, DEFAULT_MAX_MAP_ENTRIES,
    DEFAULT_MAX_TOTAL_VALUES,
};
pub use config::{
    validate_config_path, AlsaBufferFrames, ConfigError, HeaderTelemetryMode, PlatformConfig,
    UtilityTab, BACKLIGHT_PWM_STEPS, CONFIG_SCHEMA_VERSION, DEFAULT_BACKLIGHT_LEVEL,
    DEFAULT_LED_DIMMER, MAX_BACKLIGHT_LEVEL, MAX_CONFIG_FILE_BYTES, MAX_LED_DIMMER,
    MIN_BACKLIGHT_LEVEL, MIN_LED_DIMMER,
};

pub const MAX_UNDO_GROUPS: usize = 256;
pub const MIN_BPM_X100: u16 = 2_000;
pub const MAX_BPM_X100: u16 = 30_000;
pub const DEFAULT_BPM_X100: u16 = 12_000;
pub const DEFAULT_TRACK_GAIN_MILLI: u16 = 1_000;
pub const MAX_TRACK_GAIN_MILLI: u16 = 2_000;
pub const DEFAULT_SWING_PCT: u8 = 50;
pub const MAX_SWING_PCT: u8 = 75;
pub const KNOB_COUNT: usize = 6;
pub const SWING_KNOB_COL: usize = 5;

/// Canonical 5-point `DSX1128` calibration crosshair targets on the native `800 x 480` LCD.
pub const TOUCH_CAL_TARGETS: [(u16, u16); 5] =
    [(40, 40), (760, 40), (760, 440), (40, 440), (400, 240)];

/// Default `K1..K6` parameter bindings for `Home/Perform` (`PRD §7.1`).
pub const DEFAULT_HOME_KNOBS: [KnobParam; KNOB_COUNT] = [
    KnobParam::new("RACK VOL", 100, 0, 127, ""),
    KnobParam::new("PAN", 0, -64, 64, ""),
    KnobParam::new("SEND A", 0, 0, 127, ""),
    KnobParam::new("SEND B", 0, 0, 127, ""),
    KnobParam::new("CUTOFF", 127, 0, 127, ""),
    KnobParam::new(
        "SWING",
        DEFAULT_SWING_PCT as i32,
        0,
        MAX_SWING_PCT as i32,
        "%",
    ),
];

#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub struct KnobParam {
    pub name: &'static str,
    pub value: i32,
    pub default_value: i32,
    pub min: i32,
    pub max: i32,
    pub unit: &'static str,
}

impl KnobParam {
    #[inline]
    pub const fn new(
        name: &'static str,
        default_value: i32,
        min: i32,
        max: i32,
        unit: &'static str,
    ) -> Self {
        Self {
            name,
            value: default_value,
            default_value,
            min,
            max,
            unit,
        }
    }

    #[inline]
    pub const fn clamped_value(&self, raw: i32) -> i32 {
        if raw < self.min {
            self.min
        } else if raw > self.max {
            self.max
        } else {
            raw
        }
    }

    /// Computes effective integer step for coarse vs `SHIFT` fine (`10x`) encoder turns.
    #[inline]
    pub const fn effective_delta(delta: i16, fine: bool) -> i32 {
        if delta == 0 {
            return 0;
        }
        if !fine {
            return delta as i32;
        }
        let scaled = (delta as i32) / 10;
        if scaled != 0 {
            scaled
        } else if delta > 0 {
            1
        } else {
            -1
        }
    }
}

#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum ExitRequest {
    ReturnToBootmenu,
    SafePowerOff,
}

#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub struct PowerSheetState {
    pub visible: bool,
    pub pending_exit: Option<ExitRequest>,
}

/// 5-point `DSX1128` resistive touch calibration capture FSM (`WF-02`).
#[derive(Copy, Clone, PartialEq, Debug)]
pub struct TouchCalState {
    pub targets: [(u16, u16); 5],
    pub step: u8,
    pub samples: [Option<RawTouchSample>; 5],
    pub candidate: Option<TouchCalibration>,
    pub last_error: Option<TouchCalError>,
    pub test_point: Option<TouchPoint>,
}

impl TouchCalState {
    pub const fn new() -> Self {
        Self {
            targets: TOUCH_CAL_TARGETS,
            step: 0,
            samples: [None; 5],
            candidate: None,
            last_error: None,
            test_point: None,
        }
    }

    #[inline]
    pub const fn is_capturing(&self) -> bool {
        self.step < 5
    }

    #[inline]
    pub const fn is_ready_to_save(&self) -> bool {
        self.step == 5 && self.candidate.is_some()
    }

    #[inline]
    pub const fn current_target(&self) -> Option<(u16, u16)> {
        if self.step < 5 {
            Some(self.targets[self.step as usize])
        } else {
            None
        }
    }

    /// Records one raw sample in the 5-point sequence. On the 5th sample, solves
    /// the affine transform via `TouchCalibration::solve_5_point`; on error,
    /// stores `last_error` and resets capture cleanly to step `0`.
    pub fn record_sample(
        &mut self,
        sample: RawTouchSample,
    ) -> Result<Option<TouchCalibration>, TouchCalError> {
        if self.step >= 5 {
            return Ok(self.candidate);
        }

        if self.step == 0 {
            self.last_error = None;
            self.test_point = None;
        }

        self.samples[self.step as usize] = Some(sample);
        self.step += 1;

        if self.step < 5 {
            return Ok(None);
        }

        let mut targets_f32 = [(0.0f32, 0.0f32); 5];
        let mut raw = [RawTouchSample::IDLE; 5];
        let mut i = 0usize;
        while i < 5 {
            targets_f32[i] = (self.targets[i].0 as f32, self.targets[i].1 as f32);
            raw[i] = self.samples[i].unwrap_or(RawTouchSample::IDLE);
            i += 1;
        }

        match TouchCalibration::solve_5_point(targets_f32, raw) {
            Ok(cal) => {
                self.candidate = Some(cal);
                self.last_error = None;
                self.test_point = None;
                Ok(Some(cal))
            }
            Err(err) => {
                self.step = 0;
                self.samples = [None; 5];
                self.candidate = None;
                self.test_point = None;
                self.last_error = Some(err);
                Err(err)
            }
        }
    }

    /// Maps a live raw test touch through the solved `candidate` calibration.
    pub fn test_sample(&mut self, sample: RawTouchSample) -> Option<TouchPoint> {
        let cal = self.candidate?;
        let pt = cal.map(sample);
        self.test_point = Some(pt);
        Some(pt)
    }
}

impl Default for TouchCalState {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Eq, PartialEq, Debug)]
pub enum ModalSnapshot {
    PowerSheet,
    ContextSheet,
    Toast(String),
}

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum Command {
    SetFocus(FocusContext),
    SelectRack(RackId),
    SelectTrack(TrackId),
    SetPadMode(PadMode),
    SetRackLayer(RackLayer),
    SetScreen(ScreenId),
    SetTrackGainMilli {
        rack: RackId,
        track: TrackId,
        gain_milli: u16,
    },
    SetTrackMute {
        rack: RackId,
        track: TrackId,
        muted: bool,
    },
    SetBpmX100(u16),
    TogglePlay,
    Stop,
    Undo,
    Redo,
    StartTouchCal,
    RecordTouchCalSample(RawTouchSample),
    TestTouchCalSample(RawTouchSample),
    SaveTouchCal,
    ResetTouchCalDefault,
    AbortTouchCal,
    OpenPowerSheet,
    ClosePowerSheet,
    RequestReturnToBootmenu,
    RequestSafePowerOff,
    AdjustKnob {
        col: u8,
        delta: i16,
        fine: bool,
    },
    ResetKnobToDefault(u8),
    SetUtilityTab(UtilityTab),
    SetBacklightLevel(u8),
    SetLedDimmer(u8),
    ToggleRackLayerView,
    SetHeaderTelemetry(HeaderTelemetryMode),
    SetBufferFrames(AlsaBufferFrames),
    SetAnalogLimiter(bool),
    SetMidiPass(bool),
    SetShiftHeld(bool),
    ClearToast,
    NavigateBack,
}

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum ReversibleOp {
    Focus {
        before: FocusContext,
        after: FocusContext,
    },
    Screen {
        before: ScreenId,
        after: ScreenId,
    },
    TrackGainMilli {
        rack: RackId,
        track: TrackId,
        before: u16,
        after: u16,
    },
    TrackMute {
        rack: RackId,
        track: TrackId,
        before: bool,
        after: bool,
    },
    BpmX100 {
        before: u16,
        after: u16,
    },
    KnobValue {
        col: u8,
        before: i32,
        after: i32,
    },
}

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum UndoError {
    TransactionAlreadyOpen,
    NoActiveTransaction,
}

#[derive(Clone, Eq, PartialEq, Debug)]
pub struct UndoGroup {
    pub tx_id: u64,
    pub label_id: u16,
    pub ops: Vec<ReversibleOp>,
}

#[derive(Clone, Debug)]
pub struct UndoLog {
    past: VecDeque<UndoGroup>,
    future: Vec<UndoGroup>,
    active_tx: Option<UndoGroup>,
    max_groups: usize,
    next_tx_id: u64,
}

impl UndoLog {
    pub fn new() -> Self {
        Self::with_capacity(MAX_UNDO_GROUPS)
    }

    pub fn with_capacity(max_groups: usize) -> Self {
        let cap = max_groups.max(1);
        Self {
            past: VecDeque::with_capacity(cap.min(MAX_UNDO_GROUPS)),
            future: Vec::new(),
            active_tx: None,
            max_groups: cap,
            next_tx_id: 1,
        }
    }

    pub fn begin_tx(&mut self, label_id: u16) -> Result<u64, UndoError> {
        if self.active_tx.is_some() {
            return Err(UndoError::TransactionAlreadyOpen);
        }
        let tx_id = self.next_tx_id;
        self.next_tx_id = self.next_tx_id.wrapping_add(1).max(1);
        self.active_tx = Some(UndoGroup {
            tx_id,
            label_id,
            ops: Vec::new(),
        });
        Ok(tx_id)
    }

    pub fn record(&mut self, op: ReversibleOp) -> Result<(), UndoError> {
        match self.active_tx.as_mut() {
            Some(group) => {
                group.ops.push(op);
                Ok(())
            }
            None => Err(UndoError::NoActiveTransaction),
        }
    }

    pub fn commit_tx(&mut self) -> Result<Option<u64>, UndoError> {
        let Some(group) = self.active_tx.take() else {
            return Err(UndoError::NoActiveTransaction);
        };
        if group.ops.is_empty() {
            return Ok(None);
        }
        let tx_id = group.tx_id;
        self.future.clear();
        if self.past.len() >= self.max_groups {
            let _ = self.past.pop_front();
        }
        self.past.push_back(group);
        Ok(Some(tx_id))
    }

    pub fn rollback_tx(&mut self) -> Result<Vec<ReversibleOp>, UndoError> {
        let Some(mut group) = self.active_tx.take() else {
            return Err(UndoError::NoActiveTransaction);
        };
        group.ops.reverse();
        Ok(group.ops)
    }

    pub fn undo(&mut self) -> Option<Vec<ReversibleOp>> {
        if self.active_tx.is_some() {
            return None;
        }
        let group = self.past.pop_back()?;
        let mut inverse_order = group.ops.clone();
        inverse_order.reverse();
        self.future.push(group);
        Some(inverse_order)
    }

    pub fn redo(&mut self) -> Option<Vec<ReversibleOp>> {
        if self.active_tx.is_some() {
            return None;
        }
        let group = self.future.pop()?;
        let forward_order = group.ops.clone();
        if self.past.len() >= self.max_groups {
            let _ = self.past.pop_front();
        }
        self.past.push_back(group);
        Some(forward_order)
    }

    #[inline]
    pub fn undo_len(&self) -> usize {
        self.past.len()
    }

    #[inline]
    pub fn redo_len(&self) -> usize {
        self.future.len()
    }

    #[inline]
    pub fn has_active_tx(&self) -> bool {
        self.active_tx.is_some()
    }
}

impl Default for UndoLog {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct AppSnapshot {
    pub revision: u64,
    pub focus: FocusContext,
    pub active_screen: ScreenId,
    pub previous_screen: ScreenId,
    pub utility_tab: UtilityTab,
    pub playing: bool,
    pub bpm_x100: u16,
    pub swing_pct: u8,
    pub selected_track_gain_milli: u16,
    pub selected_track_muted: bool,
    pub rack_layer_view: bool,
    pub shift_held: bool,
    pub knobs: [KnobParam; KNOB_COUNT],
    pub config: PlatformConfig,
    pub touch_cal: Option<TouchCalState>,
    pub power_sheet_open: bool,
    pub pending_exit: Option<ExitRequest>,
    pub toast: Option<String>,
    pub undo_depth: usize,
    pub redo_depth: usize,
}

impl AppSnapshot {
    /// Returns the highest-priority active modal overlay, if any.
    pub fn active_modal(&self) -> Option<ModalSnapshot> {
        if self.power_sheet_open {
            Some(ModalSnapshot::PowerSheet)
        } else {
            self.toast
                .as_ref()
                .map(|msg| ModalSnapshot::Toast(msg.clone()))
        }
    }
}

#[derive(Clone, Debug)]
pub struct AppModel {
    focus: FocusContext,
    active_screen: ScreenId,
    previous_screen: ScreenId,
    utility_tab: UtilityTab,
    playing: bool,
    bpm_x100: u16,
    swing_pct: u8,
    track_gain_milli: [[u16; TRACK_COUNT]; RACK_COUNT],
    track_muted: [[bool; TRACK_COUNT]; RACK_COUNT],
    rack_layer_view: bool,
    shift_held: bool,
    knobs: [KnobParam; KNOB_COUNT],
    config: PlatformConfig,
    touch_cal: Option<TouchCalState>,
    power_sheet: PowerSheetState,
    toast: Option<String>,
    revision: u64,
    undo_log: UndoLog,
}

impl AppModel {
    pub fn new() -> Self {
        Self::with_config(PlatformConfig::default())
    }

    pub fn with_config(mut config: PlatformConfig) -> Self {
        config.backlight_level = config
            .backlight_level
            .clamp(MIN_BACKLIGHT_LEVEL, MAX_BACKLIGHT_LEVEL);
        config.led_dimmer = config.led_dimmer.clamp(MIN_LED_DIMMER, MAX_LED_DIMMER);
        Self {
            focus: FocusContext::default(),
            active_screen: ScreenId::Home,
            previous_screen: ScreenId::Home,
            utility_tab: UtilityTab::Audio,
            playing: false,
            bpm_x100: DEFAULT_BPM_X100,
            swing_pct: DEFAULT_SWING_PCT,
            track_gain_milli: [[DEFAULT_TRACK_GAIN_MILLI; TRACK_COUNT]; RACK_COUNT],
            track_muted: [[false; TRACK_COUNT]; RACK_COUNT],
            rack_layer_view: false,
            shift_held: false,
            knobs: DEFAULT_HOME_KNOBS,
            config,
            touch_cal: None,
            power_sheet: PowerSheetState::default(),
            toast: None,
            revision: 0,
            undo_log: UndoLog::new(),
        }
    }

    #[inline]
    pub fn focus(&self) -> &FocusContext {
        &self.focus
    }

    #[inline]
    pub fn active_screen(&self) -> ScreenId {
        self.active_screen
    }

    #[inline]
    pub fn previous_screen(&self) -> ScreenId {
        self.previous_screen
    }

    #[inline]
    pub fn utility_tab(&self) -> UtilityTab {
        self.utility_tab
    }

    #[inline]
    pub fn bpm_x100(&self) -> u16 {
        self.bpm_x100
    }

    #[inline]
    pub fn swing_pct(&self) -> u8 {
        self.swing_pct
    }

    #[inline]
    pub fn is_playing(&self) -> bool {
        self.playing
    }

    #[inline]
    pub fn track_gain_milli(&self, rack: RackId, track: TrackId) -> u16 {
        self.track_gain_milli[rack.index()][track.index()]
    }

    #[inline]
    pub fn track_muted(&self, rack: RackId, track: TrackId) -> bool {
        self.track_muted[rack.index()][track.index()]
    }

    #[inline]
    pub fn rack_layer_view(&self) -> bool {
        self.rack_layer_view
    }

    #[inline]
    pub fn shift_held(&self) -> bool {
        self.shift_held
    }

    #[inline]
    pub fn knobs(&self) -> &[KnobParam; KNOB_COUNT] {
        &self.knobs
    }

    #[inline]
    pub fn config(&self) -> &PlatformConfig {
        &self.config
    }

    #[inline]
    pub fn touch_cal(&self) -> Option<&TouchCalState> {
        self.touch_cal.as_ref()
    }

    #[inline]
    pub fn power_sheet(&self) -> PowerSheetState {
        self.power_sheet
    }

    #[inline]
    pub fn toast(&self) -> Option<&str> {
        self.toast.as_deref()
    }

    #[inline]
    pub fn undo_log(&self) -> &UndoLog {
        &self.undo_log
    }

    pub fn begin_tx(&mut self, label_id: u16) -> Result<u64, UndoError> {
        self.undo_log.begin_tx(label_id)
    }

    pub fn commit_tx(&mut self) -> Result<Option<u64>, UndoError> {
        self.undo_log.commit_tx()
    }

    pub fn rollback_tx(&mut self) -> Result<(), UndoError> {
        let ops = self.undo_log.rollback_tx()?;
        if !ops.is_empty() {
            for op in ops {
                self.apply_op_before(op);
            }
            self.revision = self.revision.wrapping_add(1);
        }
        Ok(())
    }

    pub fn dispatch(&mut self, cmd: Command) {
        match cmd {
            Command::Undo => {
                if let Some(ops) = self.undo_log.undo() {
                    for op in ops {
                        self.apply_op_before(op);
                    }
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::Redo => {
                if let Some(ops) = self.undo_log.redo() {
                    for op in ops {
                        self.apply_op_after(op);
                    }
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::TogglePlay => {
                self.playing = !self.playing;
                self.revision = self.revision.wrapping_add(1);
            }
            Command::Stop => {
                self.playing = false;
                self.revision = self.revision.wrapping_add(1);
            }
            Command::StartTouchCal => {
                if self.active_screen != ScreenId::TouchCal {
                    self.previous_screen = self.active_screen;
                }
                self.active_screen = ScreenId::TouchCal;
                self.touch_cal = Some(TouchCalState::new());
                self.revision = self.revision.wrapping_add(1);
            }
            Command::RecordTouchCalSample(sample) => {
                if let Some(cal_state) = self.touch_cal.as_mut() {
                    if cal_state.record_sample(sample).is_err() {
                        self.toast = Some("TOUCH CAL FAILED — RETRY".to_owned());
                    }
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::TestTouchCalSample(sample) => {
                if let Some(cal_state) = self.touch_cal.as_mut() {
                    if cal_state.test_sample(sample).is_some() {
                        self.revision = self.revision.wrapping_add(1);
                    }
                }
            }
            Command::SaveTouchCal => {
                if let Some(cal) = self.touch_cal.as_ref().and_then(|s| s.candidate) {
                    self.config.touch_calibration = cal;
                    self.touch_cal = None;
                    self.utility_tab = UtilityTab::TouchCal;
                    self.active_screen = ScreenId::Utility;
                    self.toast = Some("TOUCH CALIBRATION SAVED".to_owned());
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::ResetTouchCalDefault => {
                self.config.touch_calibration = TouchCalibration::factory_default();
                if self.touch_cal.is_some() || self.active_screen == ScreenId::TouchCal {
                    self.touch_cal = None;
                    self.utility_tab = UtilityTab::TouchCal;
                    self.active_screen = ScreenId::Utility;
                }
                self.toast = Some("TOUCH CAL RESET TO DEFAULT".to_owned());
                self.revision = self.revision.wrapping_add(1);
            }
            Command::AbortTouchCal => {
                self.abort_touch_cal();
            }
            Command::OpenPowerSheet => {
                if !self.power_sheet.visible {
                    self.power_sheet.visible = true;
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::ClosePowerSheet => {
                if self.power_sheet.visible {
                    self.power_sheet.visible = false;
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::RequestReturnToBootmenu => {
                self.power_sheet.visible = false;
                self.power_sheet.pending_exit = Some(ExitRequest::ReturnToBootmenu);
                self.revision = self.revision.wrapping_add(1);
            }
            Command::RequestSafePowerOff => {
                self.power_sheet.visible = false;
                self.power_sheet.pending_exit = Some(ExitRequest::SafePowerOff);
                self.revision = self.revision.wrapping_add(1);
            }
            Command::SetUtilityTab(tab) => {
                if self.utility_tab != tab {
                    self.utility_tab = tab;
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::SetBacklightLevel(level) => {
                let clamped = level.clamp(MIN_BACKLIGHT_LEVEL, MAX_BACKLIGHT_LEVEL);
                if self.config.backlight_level != clamped {
                    self.config.backlight_level = clamped;
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::SetLedDimmer(dimmer) => {
                let clamped = dimmer.clamp(MIN_LED_DIMMER, MAX_LED_DIMMER);
                if self.config.led_dimmer != clamped {
                    self.config.led_dimmer = clamped;
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::ToggleRackLayerView => {
                self.rack_layer_view = !self.rack_layer_view;
                self.revision = self.revision.wrapping_add(1);
            }
            Command::SetHeaderTelemetry(mode) => {
                if self.config.header_telemetry != mode {
                    self.config.header_telemetry = mode;
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::SetBufferFrames(frames) => {
                if self.config.buffer_frames != frames {
                    self.config.buffer_frames = frames;
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::SetAnalogLimiter(enabled) => {
                if self.config.analog_limiter != enabled {
                    self.config.analog_limiter = enabled;
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::SetMidiPass(enabled) => {
                if self.config.midi_pass != enabled {
                    self.config.midi_pass = enabled;
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::SetShiftHeld(held) => {
                if self.shift_held != held {
                    self.shift_held = held;
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::ClearToast => {
                if self.toast.is_some() {
                    self.toast = None;
                    self.revision = self.revision.wrapping_add(1);
                }
            }
            Command::NavigateBack => {
                self.navigate_back();
            }
            reversible => {
                if let Some(op) = self.build_reversible_op(reversible) {
                    self.apply_op_after(op);
                    self.record_op(op);
                    self.revision = self.revision.wrapping_add(1);
                }
            }
        }
    }

    pub fn snapshot(&self) -> AppSnapshot {
        let r = self.focus.focused_rack.index();
        let t = self.focus.selected_track.index();
        AppSnapshot {
            revision: self.revision,
            focus: self.focus,
            active_screen: self.active_screen,
            previous_screen: self.previous_screen,
            utility_tab: self.utility_tab,
            playing: self.playing,
            bpm_x100: self.bpm_x100,
            swing_pct: self.swing_pct,
            selected_track_gain_milli: self.track_gain_milli[r][t],
            selected_track_muted: self.track_muted[r][t],
            rack_layer_view: self.rack_layer_view,
            shift_held: self.shift_held,
            knobs: self.knobs,
            config: self.config,
            touch_cal: self.touch_cal,
            power_sheet_open: self.power_sheet.visible,
            pending_exit: self.power_sheet.pending_exit,
            toast: self.toast.clone(),
            undo_depth: self.undo_log.undo_len(),
            redo_depth: self.undo_log.redo_len(),
        }
    }

    fn abort_touch_cal(&mut self) {
        if self.touch_cal.is_some() || self.active_screen == ScreenId::TouchCal {
            self.touch_cal = None;
            self.utility_tab = UtilityTab::TouchCal;
            self.active_screen = ScreenId::Utility;
            self.revision = self.revision.wrapping_add(1);
        }
    }

    fn navigate_back(&mut self) {
        if self.power_sheet.visible {
            self.power_sheet.visible = false;
            self.revision = self.revision.wrapping_add(1);
            return;
        }
        if self.active_screen == ScreenId::TouchCal || self.touch_cal.is_some() {
            self.abort_touch_cal();
            return;
        }
        if self.active_screen == ScreenId::Home && self.rack_layer_view {
            self.rack_layer_view = false;
            self.revision = self.revision.wrapping_add(1);
            return;
        }
        if self.active_screen != ScreenId::Home {
            let target = if self.previous_screen != self.active_screen
                && self.previous_screen != ScreenId::TouchCal
            {
                self.previous_screen
            } else {
                ScreenId::Home
            };
            self.active_screen = target;
            self.previous_screen = ScreenId::Home;
            self.revision = self.revision.wrapping_add(1);
        }
    }

    fn build_reversible_op(&self, cmd: Command) -> Option<ReversibleOp> {
        match cmd {
            Command::SetFocus(after) => {
                if after == self.focus {
                    None
                } else {
                    Some(ReversibleOp::Focus {
                        before: self.focus,
                        after,
                    })
                }
            }
            Command::SelectRack(rack) => {
                if rack == self.focus.focused_rack {
                    None
                } else {
                    let mut after = self.focus;
                    after.focused_rack = rack;
                    after.epoch = after.epoch.wrapping_add(1);
                    Some(ReversibleOp::Focus {
                        before: self.focus,
                        after,
                    })
                }
            }
            Command::SelectTrack(track) => {
                if track == self.focus.selected_track {
                    None
                } else {
                    let mut after = self.focus;
                    after.selected_track = track;
                    after.epoch = after.epoch.wrapping_add(1);
                    Some(ReversibleOp::Focus {
                        before: self.focus,
                        after,
                    })
                }
            }
            Command::SetPadMode(mode) => {
                if mode == self.focus.pad_mode {
                    None
                } else {
                    let mut after = self.focus;
                    after.pad_mode = mode;
                    after.epoch = after.epoch.wrapping_add(1);
                    Some(ReversibleOp::Focus {
                        before: self.focus,
                        after,
                    })
                }
            }
            Command::SetRackLayer(layer) => {
                if layer == self.focus.rack_layer {
                    None
                } else {
                    let mut after = self.focus;
                    after.rack_layer = layer;
                    after.epoch = after.epoch.wrapping_add(1);
                    Some(ReversibleOp::Focus {
                        before: self.focus,
                        after,
                    })
                }
            }
            Command::SetScreen(after) => {
                if after == self.active_screen {
                    None
                } else {
                    Some(ReversibleOp::Screen {
                        before: self.active_screen,
                        after,
                    })
                }
            }
            Command::SetTrackGainMilli {
                rack,
                track,
                gain_milli,
            } => {
                let after = gain_milli.min(MAX_TRACK_GAIN_MILLI);
                let before = self.track_gain_milli[rack.index()][track.index()];
                if after == before {
                    None
                } else {
                    Some(ReversibleOp::TrackGainMilli {
                        rack,
                        track,
                        before,
                        after,
                    })
                }
            }
            Command::SetTrackMute { rack, track, muted } => {
                let before = self.track_muted[rack.index()][track.index()];
                if muted == before {
                    None
                } else {
                    Some(ReversibleOp::TrackMute {
                        rack,
                        track,
                        before,
                        after: muted,
                    })
                }
            }
            Command::SetBpmX100(raw) => {
                let after = raw.clamp(MIN_BPM_X100, MAX_BPM_X100);
                if after == self.bpm_x100 {
                    None
                } else {
                    Some(ReversibleOp::BpmX100 {
                        before: self.bpm_x100,
                        after,
                    })
                }
            }
            Command::AdjustKnob { col, delta, fine } => {
                let idx = col as usize;
                let param = self.knobs.get(idx)?;
                let step = KnobParam::effective_delta(delta, fine);
                let after = param.clamped_value(param.value.saturating_add(step));
                if after == param.value {
                    None
                } else {
                    Some(ReversibleOp::KnobValue {
                        col,
                        before: param.value,
                        after,
                    })
                }
            }
            Command::ResetKnobToDefault(col) => {
                let idx = col as usize;
                let param = self.knobs.get(idx)?;
                if param.value == param.default_value {
                    None
                } else {
                    Some(ReversibleOp::KnobValue {
                        col,
                        before: param.value,
                        after: param.default_value,
                    })
                }
            }
            _ => None,
        }
    }

    fn record_op(&mut self, op: ReversibleOp) {
        if self.undo_log.has_active_tx() {
            let _ = self.undo_log.record(op);
        } else if self.undo_log.begin_tx(0).is_ok() {
            let _ = self.undo_log.record(op);
            let _ = self.undo_log.commit_tx();
        }
    }

    fn set_knob_value(&mut self, col: u8, val: i32) {
        let idx = col as usize;
        if let Some(param) = self.knobs.get_mut(idx) {
            let clamped = param.clamped_value(val);
            param.value = clamped;
            if idx == SWING_KNOB_COL {
                self.swing_pct = clamped as u8;
            }
        }
    }

    fn apply_op_after(&mut self, op: ReversibleOp) {
        match op {
            ReversibleOp::Focus { after, .. } => self.focus = after,
            ReversibleOp::Screen { before, after } => {
                if before != ScreenId::TouchCal {
                    self.previous_screen = before;
                }
                self.active_screen = after;
            }
            ReversibleOp::TrackGainMilli {
                rack, track, after, ..
            } => {
                self.track_gain_milli[rack.index()][track.index()] = after;
            }
            ReversibleOp::TrackMute {
                rack, track, after, ..
            } => {
                self.track_muted[rack.index()][track.index()] = after;
            }
            ReversibleOp::BpmX100 { after, .. } => self.bpm_x100 = after,
            ReversibleOp::KnobValue { col, after, .. } => self.set_knob_value(col, after),
        }
    }

    fn apply_op_before(&mut self, op: ReversibleOp) {
        match op {
            ReversibleOp::Focus { before, .. } => self.focus = before,
            ReversibleOp::Screen { before, .. } => {
                self.active_screen = before;
                if before == ScreenId::Home {
                    self.previous_screen = ScreenId::Home;
                }
            }
            ReversibleOp::TrackGainMilli {
                rack,
                track,
                before,
                ..
            } => {
                self.track_gain_milli[rack.index()][track.index()] = before;
            }
            ReversibleOp::TrackMute {
                rack,
                track,
                before,
                ..
            } => {
                self.track_muted[rack.index()][track.index()] = before;
            }
            ReversibleOp::BpmX100 { before, .. } => self.bpm_x100 = before,
            ReversibleOp::KnobValue { col, before, .. } => self.set_knob_value(col, before),
        }
    }
}

impl Default for AppModel {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transactional_undo_log_commit_rollback_undo_redo_and_bound() {
        let mut model = AppModel::new();
        let r0 = RackId::from_const(0);
        let t2 = TrackId::from_const(2);

        assert!(model.begin_tx(10).is_ok());
        model.dispatch(Command::SetBpmX100(13_500));
        model.dispatch(Command::SetTrackGainMilli {
            rack: r0,
            track: t2,
            gain_milli: 750,
        });
        assert_eq!(model.bpm_x100(), 13_500);
        assert_eq!(model.track_gain_milli(r0, t2), 750);

        assert_eq!(model.rollback_tx(), Ok(()));
        assert_eq!(model.bpm_x100(), DEFAULT_BPM_X100);
        assert_eq!(model.track_gain_milli(r0, t2), DEFAULT_TRACK_GAIN_MILLI);
        assert_eq!(model.undo_log().undo_len(), 0);

        assert!(model.begin_tx(11).is_ok());
        model.dispatch(Command::SetBpmX100(12_800));
        model.dispatch(Command::SetTrackMute {
            rack: r0,
            track: t2,
            muted: true,
        });
        assert!(model.commit_tx().is_ok());
        assert_eq!(model.undo_log().undo_len(), 1);

        model.dispatch(Command::Undo);
        assert_eq!(model.bpm_x100(), DEFAULT_BPM_X100);
        assert!(!model.track_muted(r0, t2));
        assert_eq!(model.undo_log().redo_len(), 1);

        model.dispatch(Command::Redo);
        assert_eq!(model.bpm_x100(), 12_800);
        assert!(model.track_muted(r0, t2));
    }

    #[test]
    fn undo_log_evicts_oldest_beyond_256_groups() {
        let mut model = AppModel::new();
        for idx in 0u16..300u16 {
            let bpm = MIN_BPM_X100 + 100 + idx;
            model.dispatch(Command::SetBpmX100(bpm));
        }
        assert_eq!(model.undo_log().undo_len(), MAX_UNDO_GROUPS);
    }

    #[test]
    fn touch_cal_5_point_fsm_solve_test_save_abort_and_singular_rejection() {
        let mut model = AppModel::new();
        let initial_cal = model.config().touch_calibration;

        model.dispatch(Command::SetScreen(ScreenId::Utility));
        model.dispatch(Command::SetUtilityTab(UtilityTab::TouchCal));
        model.dispatch(Command::StartTouchCal);
        assert_eq!(model.active_screen(), ScreenId::TouchCal);
        assert_eq!(model.touch_cal().map(|s| s.step), Some(0));

        // Collinear samples must fail with SingularMatrix, reset step to 0, and leave saved cal untouched.
        let collinear = [
            RawTouchSample::new(100, 100),
            RawTouchSample::new(250, 250),
            RawTouchSample::new(400, 400),
            RawTouchSample::new(550, 550),
            RawTouchSample::new(700, 700),
        ];
        for s in collinear {
            model.dispatch(Command::RecordTouchCalSample(s));
        }
        if let Some(cal_state) = model.touch_cal() {
            assert_eq!(cal_state.step, 0);
            assert_eq!(cal_state.candidate, None);
            assert_eq!(cal_state.last_error, Some(TouchCalError::SingularMatrix));
        }
        assert_eq!(model.config().touch_calibration, initial_cal);

        // SaveTouchCal without candidate is a safe no-op.
        model.dispatch(Command::SaveTouchCal);
        assert_eq!(model.active_screen(), ScreenId::TouchCal);

        // Valid 5-point capture matching targets: (40,40), (760,40), (760,440), (40,440), (400,240).
        let valid_samples = [
            RawTouchSample::new(920, 90),
            RawTouchSample::new(80, 90),
            RawTouchSample::new(80, 870),
            RawTouchSample::new(920, 870),
            RawTouchSample::new(500, 480),
        ];
        for s in valid_samples {
            model.dispatch(Command::RecordTouchCalSample(s));
        }
        assert!(model
            .touch_cal()
            .is_some_and(TouchCalState::is_ready_to_save));

        // Test live crosshair mapping via candidate before saving.
        model.dispatch(Command::TestTouchCalSample(RawTouchSample::new(500, 480)));
        let test_pt = model.touch_cal().and_then(|s| s.test_point);
        assert!(test_pt.is_some());
        if let Some(pt) = test_pt {
            assert!(pt.x.abs_diff(400) <= 2 && pt.y.abs_diff(240) <= 2);
        }

        // Abort via NavigateBack preserves prior calibration and returns to Utility/TouchCal.
        model.dispatch(Command::NavigateBack);
        assert_eq!(model.active_screen(), ScreenId::Utility);
        assert_eq!(model.utility_tab(), UtilityTab::TouchCal);
        assert!(model.touch_cal().is_none());
        assert_eq!(model.config().touch_calibration, initial_cal);

        // Repeat valid capture and commit via SaveTouchCal.
        model.dispatch(Command::StartTouchCal);
        for s in valid_samples {
            model.dispatch(Command::RecordTouchCalSample(s));
        }
        let solved_candidate = model.touch_cal().and_then(|s| s.candidate);
        assert!(solved_candidate.is_some());
        model.dispatch(Command::SaveTouchCal);
        assert_eq!(model.active_screen(), ScreenId::Utility);
        assert_eq!(model.utility_tab(), UtilityTab::TouchCal);
        assert!(model.touch_cal().is_none());
        assert_eq!(Some(model.config().touch_calibration), solved_candidate);

        // ResetTouchCalDefault restores factory_default().
        model.dispatch(Command::ResetTouchCalDefault);
        assert_eq!(
            model.config().touch_calibration,
            TouchCalibration::factory_default()
        );
    }

    #[test]
    fn power_sheet_knobs_undo_and_navigate_back_workflows() {
        let mut model = AppModel::new();

        // WF-01 Power sheet open, close via BACK, and exit requests.
        model.dispatch(Command::OpenPowerSheet);
        let snap_open = model.snapshot();
        assert!(snap_open.power_sheet_open);
        assert_eq!(snap_open.active_modal(), Some(ModalSnapshot::PowerSheet));

        model.dispatch(Command::NavigateBack);
        assert!(!model.snapshot().power_sheet_open);

        model.dispatch(Command::OpenPowerSheet);
        model.dispatch(Command::RequestReturnToBootmenu);
        assert_eq!(
            model.snapshot().pending_exit,
            Some(ExitRequest::ReturnToBootmenu)
        );
        assert!(!model.snapshot().power_sheet_open);

        model.dispatch(Command::RequestSafePowerOff);
        assert_eq!(
            model.snapshot().pending_exit,
            Some(ExitRequest::SafePowerOff)
        );

        // WF-03 Knobs adjust (coarse & fine), SWING sync, INV-V3-07 ResetKnobToDefault + Undo/Redo.
        model.dispatch(Command::AdjustKnob {
            col: 0,
            delta: -25,
            fine: false,
        });
        assert_eq!(model.knobs()[0].value, 75);

        model.dispatch(Command::AdjustKnob {
            col: 0,
            delta: 20,
            fine: true,
        });
        assert_eq!(model.knobs()[0].value, 77);

        model.dispatch(Command::ResetKnobToDefault(0));
        assert_eq!(model.knobs()[0].value, 100);

        model.dispatch(Command::Undo);
        assert_eq!(model.knobs()[0].value, 77);
        model.dispatch(Command::Redo);
        assert_eq!(model.knobs()[0].value, 100);

        // SWING knob (col 5) stays synced with swing_pct and clamps to 0..=75.
        model.dispatch(Command::AdjustKnob {
            col: 5,
            delta: 40,
            fine: false,
        });
        assert_eq!(model.swing_pct(), MAX_SWING_PCT);
        assert_eq!(model.knobs()[5].value, MAX_SWING_PCT as i32);

        model.dispatch(Command::ResetKnobToDefault(5));
        assert_eq!(model.swing_pct(), DEFAULT_SWING_PCT);

        // Utility controls clamp properly.
        model.dispatch(Command::SetBacklightLevel(99));
        assert_eq!(model.config().backlight_level, MAX_BACKLIGHT_LEVEL);
        model.dispatch(Command::SetBacklightLevel(0));
        assert_eq!(model.config().backlight_level, MIN_BACKLIGHT_LEVEL);

        model.dispatch(Command::SetLedDimmer(99));
        assert_eq!(model.config().led_dimmer, MAX_LED_DIMMER);
        model.dispatch(Command::SetLedDimmer(0));
        assert_eq!(model.config().led_dimmer, MIN_LED_DIMMER);

        model.dispatch(Command::SetHeaderTelemetry(HeaderTelemetryMode::Cpu));
        assert_eq!(model.config().header_telemetry, HeaderTelemetryMode::Cpu);

        // Rack layer toggle + BACK on Home returns to Track layer.
        model.dispatch(Command::ToggleRackLayerView);
        assert!(model.rack_layer_view());
        model.dispatch(Command::NavigateBack);
        assert!(!model.rack_layer_view());

        // Navigation stack: Home -> Mixer -> Utility -> BACK -> Mixer -> BACK -> Home.
        model.dispatch(Command::SetScreen(ScreenId::Mixer));
        model.dispatch(Command::SetScreen(ScreenId::Utility));
        assert_eq!(model.active_screen(), ScreenId::Utility);
        assert_eq!(model.previous_screen(), ScreenId::Mixer);

        model.dispatch(Command::NavigateBack);
        assert_eq!(model.active_screen(), ScreenId::Mixer);
        model.dispatch(Command::NavigateBack);
        assert_eq!(model.active_screen(), ScreenId::Home);
    }
}
