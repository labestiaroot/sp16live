#![no_std]
#![forbid(unsafe_code)]

pub mod budget;
pub mod focus;
pub mod hardware;
pub mod ids;
pub mod panel;
pub mod surface;
pub mod touch;

pub use budget::{
    BudgetError, BudgetGuard, BudgetPool, MemoryBudget, APP_MAX_BYTES, MIB, TOTAL_DDR3_BYTES,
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
pub use panel::{
    crc16_x25, unswab32_rx, PanelRxError, PanelRxFrame, PanelTxFrame, PowerKeyDebouncer,
    PowerKeyEvent, PANEL_CRC_LEN, PANEL_FRAME_LEN, PANEL_FRAME_WORDS, PANEL_LED_COUNT,
    PANEL_RX_HEADER, PANEL_TICK_MS, PANEL_TX_DIMMER_IDX, PANEL_TX_HARD_MUTE_IDX, PANEL_TX_HEADER,
    PANEL_TX_HEARTBEAT_IDX, PANEL_TX_STANDBY_ACK_IDX, PANEL_TX_SYNC_IDX, PANEL_TX_SYNC_MARKER,
    POWER_DEBOUNCE_FRAMES, TX_HARD_MUTE_FRAME, TX_HARD_MUTE_FRAME_SWAB32,
};
pub use surface::{
    modifier, validate_gesture_rules, validate_no_home_timers, ControlId, FxSlotTarget,
    GestureRule, GestureTrigger, InputRouter, ScreenId, SoundTarget, SurfaceAction, GESTURE_RULES,
    POWER_SHEET_HOLD_MS,
};
pub use touch::{
    Dsx1128Debouncer, RawTouchSample, TouchCalError, TouchCalibration, TouchEvent, TouchPoint,
    DEBOUNCE_SAMPLES, FACTORY_OFFSET_X, FACTORY_OFFSET_Y, FACTORY_RAW_BOTTOM, FACTORY_RAW_LEFT,
    FACTORY_RAW_RIGHT, FACTORY_RAW_TOP, FACTORY_TARGET_HEIGHT, FACTORY_TARGET_WIDTH, JUMP_MAX,
    MIN_CAL_DET, MIN_CAL_RAW_SPAN, RAW_IDLE_THRESHOLD, RAW_TOUCH_MAX, SCREEN_HEIGHT, SCREEN_MAX_X,
    SCREEN_MAX_Y, SCREEN_WIDTH,
};
