#![no_std]
#![forbid(unsafe_code)]

pub mod budget;
pub mod focus;
pub mod hardware;
pub mod ids;
pub mod lamp_rules;
pub mod midi;
pub mod panel;
pub mod params;
pub mod prodjlink;
pub mod surface;
pub mod touch;
pub mod xy_fx;

pub use budget::{
    BudgetError, BudgetGuard, BudgetPool, MemoryBudget, APP_MAX_BYTES, MIB, SAMPLE_POOL_MAX_BYTES,
    TOTAL_DDR3_BYTES,
};
pub use focus::{
    FocusContext, PadMode, RackLayer, RtFocusSnapshot, RtFocusWord, EPOCH_MASK, EPOCH_MAX,
    EPOCH_SHIFT, PADS_CAPTURED_BIT, PADS_SILENT_BIT, PAD_MODE_MASK, RACK_LAYER_MASK, RACK_MASK,
    TRACK_MASK,
};
pub use hardware::{
    Dac7811Code, DimLevel, LampFrame, LedLevel, DAC7811_CTRL_LOAD, DAC7811_MAX_CODE,
    DAC7811_MIN_CODE, SPI_DIMMER_MAX, SPI_DIMMER_MIN, SPI_LED_RGB_MAX,
};
pub use ids::{
    FxSlotId, PatternId, RackId, SendBusId, StepIdx, TrackId, FX_SLOT_COUNT, PATTERN_COUNT,
    PPQ_PER_QUARTER, RACK_COUNT, SEND_BUS_COUNT, STEP_COUNT, TRACK_COUNT,
};
pub use lamp_rules::LampSchedule;
pub use midi::{
    elapsed_us_wrap_safe, DinBudget, MidiMessage, MidiSynthProfile, MidiTrackTxGen, NrpnAssembler,
    NrpnMessage, RawMidiParser, StaleMidiFilter, DIN_MIDI_BAUD, DIN_MIDI_US_PER_BYTE,
    MIDI_STALE_DROP_US,
};
pub use panel::{
    crc16_x25, unswab32_rx, PanelRxError, PanelRxFrame, PanelTxFrame, PowerKeyDebouncer,
    PowerKeyEvent, PANEL_CRC_LEN, PANEL_FRAME_LEN, PANEL_FRAME_WORDS, PANEL_LED_COUNT,
    PANEL_RX_HEADER, PANEL_TICK_MS, PANEL_TX_DIMMER_IDX, PANEL_TX_HARD_MUTE_IDX, PANEL_TX_HEADER,
    PANEL_TX_HEARTBEAT_IDX, PANEL_TX_STANDBY_ACK_IDX, PANEL_TX_SYNC_IDX, PANEL_TX_SYNC_MARKER,
    POWER_DEBOUNCE_FRAMES, TX_HARD_MUTE_FRAME, TX_HARD_MUTE_FRAME_SWAB32,
};
pub use params::{
    clamp_param, denormalize, lock_slot_for_param, normalize, param_by_lock_slot, param_spec,
    LockSlot, ParamCurve, ParamId, ParamSpec, ParamUnit, PARAM_SPECS,
};
pub use prodjlink::{
    encode_beat_packet, encode_keepalive_packet, encode_status_packet, parse_packet,
    MasterSelectMode, ProDjLinkError, ProDjLinkPacket, SyncGuard, SyncGuardError,
    PRO_DJ_LINK_BEAT_LEN, PRO_DJ_LINK_BEAT_PORT, PRO_DJ_LINK_FLOOD_MAX_PKTS,
    PRO_DJ_LINK_FLOOD_WINDOW_US, PRO_DJ_LINK_KEEPALIVE_LEN, PRO_DJ_LINK_KEEPALIVE_PORT,
    PRO_DJ_LINK_MAGIC, PRO_DJ_LINK_MAGIC_LEN, PRO_DJ_LINK_MAX_PACKET_LEN, PRO_DJ_LINK_NAME_LEN,
    PRO_DJ_LINK_NEUTRAL_PITCH, PRO_DJ_LINK_STATUS_FLAG_MASTER, PRO_DJ_LINK_STATUS_FLAG_PLAYING,
    PRO_DJ_LINK_STATUS_MIN_LEN, PRO_DJ_LINK_STATUS_PORT, PRO_DJ_LINK_SUBTYPE_BEAT,
    PRO_DJ_LINK_SUBTYPE_KEEPALIVE, PRO_DJ_LINK_SUBTYPE_STATUS, PRO_DJ_LINK_UNKNOWN_BPM_X100,
    SYNC_GUARD_MAX_BPM_X100, SYNC_GUARD_MAX_STEP_PERCENT, SYNC_GUARD_MIN_BPM_X100,
};
pub use surface::{
    modifier, validate_gesture_rules, validate_no_home_timers, ControlId, EncoderAccel,
    FxSlotTarget, GestureRule, GestureTrigger, InputRouter, PadModeHoldState, ScreenId,
    SoundTarget, StepDebounce, SurfaceAction, ThermalMonitor, ThermalState, TimedHoldGuard,
    TrackLengthAnchor, GESTURE_RULES, POWER_SHEET_HOLD_MS,
};
pub use touch::{
    Dsx1128Debouncer, RawTouchSample, TouchCalError, TouchCalibration, TouchEvent, TouchPoint,
    DEBOUNCE_SAMPLES, FACTORY_OFFSET_X, FACTORY_OFFSET_Y, FACTORY_RAW_BOTTOM, FACTORY_RAW_LEFT,
    FACTORY_RAW_RIGHT, FACTORY_RAW_TOP, FACTORY_TARGET_HEIGHT, FACTORY_TARGET_WIDTH, JUMP_MAX,
    MIN_CAL_DET, MIN_CAL_RAW_SPAN, RAW_IDLE_THRESHOLD, RAW_TOUCH_MAX, SCREEN_HEIGHT, SCREEN_MAX_X,
    SCREEN_MAX_Y, SCREEN_WIDTH,
};

pub use xy_fx::{XyFxMode, XyFxParams, XyFxTarget};
