#![no_std]
#![forbid(unsafe_code)]

pub mod budget;
pub mod focus;
pub mod hardware;
pub mod ids;
pub mod surface;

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
pub use surface::{
    modifier, validate_gesture_rules, ControlId, FxSlotTarget, GestureRule, GestureTrigger,
    ScreenId, SoundTarget, SurfaceAction, GESTURE_RULES,
};
