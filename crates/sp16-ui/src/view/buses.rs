//! BUSES (19) screen (`crates/sp16-ui/src/view/buses.rs`).

use sp16_model::AppSnapshot;

use crate::msg::UiState;
use crate::view::{PlanBuilder, TelemetrySnapshot};

pub(crate) fn render_buses_body(
    b: &mut PlanBuilder,
    snap: &AppSnapshot,
    telemetry: &TelemetrySnapshot,
    ui: &UiState,
) {
    crate::view::sampling::render_fx_buses_body(b, snap, telemetry, ui);
}
