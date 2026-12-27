//! Shared DEVICE FX visualizer dispatch for all 24 FX types.

use sp16_model::{AppSnapshot, FxDescriptorId, FxSlotState};

use crate::theme::format_ms;
use crate::theme::{
    with_alpha, ACCENT_AMBER, ACCENT_BLUE, ACCENT_GREEN, ACCENT_RED, BG_GRAPH, BG_METER_TRACK,
    DSP_COPPER, DSP_COPPER_FILL, GRID_LINE, GRID_ZERO, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
};
use crate::view::{fx_descriptor_display_name, PlanBuilder, TelemetrySnapshot};
use crate::{RectI16, UiTextAlign, UiTextStyle};

#[allow(dead_code)]
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub(crate) enum FxVisualKind {
    None,
    AutoFilter,
    Chorus,
    Compressor,
    Delay,
    DelayBus,
    Distortion,
    Ducker,
    Eq2,
    Filter,
    Flanger,
    GainTest,
    Lofi,
    MasterLimiter,
    MultiDelay,
    MultiReverb,
    Phaser,
    Plugin,
    Reverb,
    Saturator,
    StudioComp,
    StudioEq,
    Utility,
    Vpitch,
}

#[allow(dead_code)]
pub(crate) fn kind_for(desc: Option<FxDescriptorId>) -> FxVisualKind {
    let Some(id) = desc else {
        return FxVisualKind::None;
    };
    if id.is_plugin() {
        return FxVisualKind::Plugin;
    }
    match id {
        FxDescriptorId::STOCK_FILTER => FxVisualKind::Filter,
        FxDescriptorId::STOCK_DELAY => FxVisualKind::Delay,
        FxDescriptorId::STOCK_REVERB => FxVisualKind::Reverb,
        FxDescriptorId::STOCK_DRIVE => FxVisualKind::Distortion,
        FxDescriptorId::STOCK_BITCRUSHER => FxVisualKind::Lofi,
        FxDescriptorId::STOCK_CHORUS => FxVisualKind::Chorus,
        FxDescriptorId::STOCK_STEREO_WIDTH => FxVisualKind::Utility,
        FxDescriptorId::STOCK_PHASER => FxVisualKind::Phaser,
        FxDescriptorId::STOCK_FLANGER => FxVisualKind::Flanger,
        FxDescriptorId::STOCK_RING_MOD | FxDescriptorId::STOCK_TREMOLO => FxVisualKind::Chorus,
        FxDescriptorId::STOCK_ISOLATOR => FxVisualKind::Eq2,
        FxDescriptorId::STOCK_LOFI_VINYL => FxVisualKind::Lofi,
        FxDescriptorId::STOCK_LIMITER | FxDescriptorId::STUDIO_LIMITER => {
            FxVisualKind::MasterLimiter
        }
        FxDescriptorId::STOCK_TRANSIENT_SHAPER => FxVisualKind::Compressor,
        FxDescriptorId::STOCK_MULTIBAND_COMP | FxDescriptorId::STUDIO_MULTIBAND_COMP => {
            FxVisualKind::Compressor
        }
        FxDescriptorId::STOCK_TAPE_ECHO | FxDescriptorId::STUDIO_TAPE_ECHO => FxVisualKind::Delay,
        FxDescriptorId::STOCK_SHIMMER_REVERB | FxDescriptorId::STUDIO_SHIMMER_REVERB => {
            FxVisualKind::MultiReverb
        }
        FxDescriptorId::STOCK_FORMANT_FILTER | FxDescriptorId::STUDIO_FORMANT_FILTER => {
            FxVisualKind::Filter
        }
        FxDescriptorId::STOCK_MID_SIDE_EQ | FxDescriptorId::STUDIO_MID_SIDE_EQ => FxVisualKind::Eq2,
        FxDescriptorId::STOCK_VINTAGE_PITCH => FxVisualKind::Vpitch,
        FxDescriptorId::STOCK_AUTO_FILTER => FxVisualKind::AutoFilter,
        FxDescriptorId::STOCK_BEAT_REPEAT => FxVisualKind::DelayBus,
        FxDescriptorId::STOCK_UTILITY => FxVisualKind::GainTest,
        FxDescriptorId::STUDIO_EQ => FxVisualKind::StudioEq,
        FxDescriptorId::STUDIO_COMP => FxVisualKind::StudioComp,
        FxDescriptorId::STUDIO_DUCKER => FxVisualKind::Ducker,
        FxDescriptorId::STUDIO_MULTI_DELAY => FxVisualKind::MultiDelay,
        FxDescriptorId::STUDIO_REVERB => FxVisualKind::Reverb,
        FxDescriptorId::STUDIO_SATURATOR => FxVisualKind::Saturator,
        _ => FxVisualKind::Filter,
    }
}

#[allow(dead_code)]
fn kind_label(kind: FxVisualKind) -> &'static str {
    match kind {
        FxVisualKind::None => "none",
        FxVisualKind::AutoFilter => "autoFilter",
        FxVisualKind::Chorus => "chorus",
        FxVisualKind::Compressor => "compressor",
        FxVisualKind::Delay => "delay",
        FxVisualKind::DelayBus => "delayBus",
        FxVisualKind::Distortion => "distortion",
        FxVisualKind::Ducker => "ducker",
        FxVisualKind::Eq2 => "eq2",
        FxVisualKind::Filter => "filter",
        FxVisualKind::Flanger => "flanger",
        FxVisualKind::GainTest => "gainTest",
        FxVisualKind::Lofi => "lofi",
        FxVisualKind::MasterLimiter => "masterLimiter",
        FxVisualKind::MultiDelay => "multiDelay",
        FxVisualKind::MultiReverb => "multiReverb",
        FxVisualKind::Phaser => "phaser",
        FxVisualKind::Plugin => "plugin",
        FxVisualKind::Reverb => "reverb",
        FxVisualKind::Saturator => "saturator",
        FxVisualKind::StudioComp => "studioComp",
        FxVisualKind::StudioEq => "studioEq",
        FxVisualKind::Utility => "utility",
        FxVisualKind::Vpitch => "vpitch",
    }
}

/// Maps a 2D drag over the StudioEq Bode plot to (param_idx, value) updates.
/// Horizontal axis selects band/frequency, vertical axis selects gain (bottom-up 0..1).
pub(crate) fn studio_eq_drag_params(norm_x: f32, norm_y_bottom_up: f32) -> [(u8, f32); 2] {
    let x = if norm_x.is_finite() {
        norm_x.clamp(0.0, 1.0)
    } else {
        0.5
    };
    let y = if norm_y_bottom_up.is_finite() {
        norm_y_bottom_up.clamp(0.0, 1.0)
    } else {
        0.5
    };
    let (gain_idx, freq_idx, freq_norm) = if x < (1.0 / 3.0) {
        (0u8, 1u8, (x / (1.0 / 3.0)).clamp(0.0, 1.0))
    } else if x < (2.0 / 3.0) {
        (3u8, 2u8, ((x - (1.0 / 3.0)) / (1.0 / 3.0)).clamp(0.0, 1.0))
    } else {
        (5u8, 4u8, ((x - (2.0 / 3.0)) / (1.0 / 3.0)).clamp(0.0, 1.0))
    };
    [(gain_idx, y), (freq_idx, freq_norm)]
}

#[allow(dead_code)]
pub(crate) fn render_fx_visual(
    b: &mut PlanBuilder,
    snap: &AppSnapshot,
    telemetry: &TelemetrySnapshot,
    desc: Option<FxDescriptorId>,
    slot: &FxSlotState,
    canvas: RectI16,
) {
    let kind = kind_for(desc);
    let title = desc
        .map(|d| fx_descriptor_display_name(snap, d))
        .unwrap_or_else(|| "NONE".to_owned());
    b.styled_text(
        RectI16::new(canvas.x + 12, canvas.y + 6, 520, 16),
        format!("{title} · {}", kind_label(kind)),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    match kind {
        FxVisualKind::None => b.styled_text(
            RectI16::new(canvas.x, canvas.y + 110, canvas.w, 24),
            "EMPTY SLOT · SELECT FX",
            UiTextStyle::Value,
            UiTextAlign::Center,
            TEXT_MUTED,
        ),
        FxVisualKind::AutoFilter | FxVisualKind::Filter => render_filter(b, slot, canvas),
        FxVisualKind::Chorus | FxVisualKind::Flanger | FxVisualKind::Phaser => {
            render_mod(b, slot, telemetry, canvas)
        }
        FxVisualKind::Compressor | FxVisualKind::MasterLimiter | FxVisualKind::StudioComp => {
            render_comp(
                b,
                slot,
                telemetry,
                canvas,
                matches!(kind, FxVisualKind::MasterLimiter),
            )
        }
        FxVisualKind::Delay | FxVisualKind::DelayBus | FxVisualKind::MultiDelay => {
            render_delay(b, slot, canvas, kind)
        }
        FxVisualKind::Distortion | FxVisualKind::Saturator | FxVisualKind::Lofi => {
            render_drive(b, slot, canvas, matches!(kind, FxVisualKind::Lofi))
        }
        FxVisualKind::Ducker => render_ducker(b, slot, telemetry, canvas),
        FxVisualKind::Eq2 | FxVisualKind::StudioEq => render_eq(b, slot, telemetry, canvas),
        FxVisualKind::GainTest => render_gain_test(b, slot, telemetry, canvas),
        FxVisualKind::MultiReverb | FxVisualKind::Reverb => render_reverb(b, slot, canvas),
        FxVisualKind::Plugin => {
            let plugin_name = desc
                .map(|d| fx_descriptor_display_name(snap, d))
                .unwrap_or_else(|| "PLUGIN".to_owned());
            b.styled_text(
                RectI16::new(canvas.x + 12, canvas.y + 6, 520, 16),
                format!(
                    "CLAP 1.2 · {} · REMOTE CONTROLS",
                    plugin_name.to_ascii_uppercase()
                ),
                UiTextStyle::Caption,
                UiTextAlign::Left,
                TEXT_SECONDARY,
            );
            b.styled_text(
                RectI16::new(canvas.x, canvas.y + 108, canvas.w, 22),
                "CLAP PLUGIN GUI / REMOTE CONTROLS",
                UiTextStyle::Value,
                UiTextAlign::Center,
                TEXT_MUTED,
            );
        }
        FxVisualKind::Utility => render_utility(b, slot, telemetry, canvas),
        FxVisualKind::Vpitch => render_vpitch(b, slot, canvas),
    }
}

#[allow(dead_code)]
fn plot_rect(canvas: RectI16) -> RectI16 {
    RectI16::new(
        canvas.x + 16,
        canvas.y + 30,
        canvas.w.saturating_sub(32),
        canvas.h.saturating_sub(48),
    )
}

#[allow(dead_code)]
fn render_filter(b: &mut PlanBuilder, slot: &FxSlotState, canvas: RectI16) {
    let plot = plot_rect(canvas);
    b.fill_rounded(plot, 3, BG_GRAPH);
    b.stroke_rounded(plot, 3, 1, GRID_LINE);
    let cutoff = slot.params[0].clamp(0.05, 0.95);
    let reso = slot.params[1].clamp(0.0, 1.0);
    let mut pts = Vec::with_capacity(64);
    let base_y = plot.bottom() as i16 - 10;
    let pass_y = plot.y + (plot.h as i16 / 2);
    for i in 0..64 {
        let u = i as f32 / 63.0;
        let slope = if u <= cutoff {
            0.0
        } else {
            ((u - cutoff) * 5.2).min(1.0)
        };
        let d = (u - cutoff) / 0.055;
        let bump = reso * 0.42 * (-0.5 * d * d).exp();
        let px = plot.x + 4 + (u * f32::from(plot.w - 8)).round() as i16;
        let py = (f32::from(pass_y) + slope * f32::from(base_y - pass_y) - bump * f32::from(plot.h))
            .clamp(f32::from(plot.y + 8), f32::from(base_y))
            .round() as i16;
        pts.push((px, py));
    }
    b.polyline(plot, pts, 2, DSP_COPPER, Some(DSP_COPPER_FILL));
}

#[allow(dead_code)]
fn render_eq(
    b: &mut PlanBuilder,
    slot: &FxSlotState,
    telemetry: &TelemetrySnapshot,
    canvas: RectI16,
) {
    b.styled_text(
        RectI16::new(canvas.x + 12, canvas.y + 6, 300, 16),
        "32-BIN FFT · 64-PT BODE",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    let plot = RectI16::new(
        canvas.x + 14,
        canvas.y + 28,
        canvas.w.saturating_sub(28),
        canvas.h.saturating_sub(46),
    );
    b.fill_rounded(plot, 3, BG_GRAPH);
    b.stroke_rounded(plot, 3, 1, GRID_LINE);
    let mid_y = plot.y + (plot.h as i16 / 2);
    b.fill(RectI16::new(plot.x, mid_y, plot.w, 1), GRID_ZERO);
    let bin_w = (plot.w / 32).max(4);
    for (idx, &mag) in telemetry.eq_spectrum.iter().enumerate() {
        let clamped = if mag.is_finite() {
            mag.clamp(0.0, 1.0)
        } else {
            0.0
        };
        if clamped > 0.001 {
            let bh = ((f32::from(plot.h) * clamped).round() as u16).max(2);
            let bx = plot.x + (idx as i16) * (bin_w as i16);
            let by = plot.y + (plot.h - bh) as i16;
            b.fill(
                RectI16::new(bx + 1, by, bin_w.saturating_sub(2).max(2), bh),
                crate::ColorRgba8::rgba(46, 146, 98, 130),
            );
        }
    }
    let low_db = (slot.params[0] - 0.5) * 24.0;
    let mid_u = slot.params[2].clamp(0.10, 0.90);
    let mid_db = (slot.params[3] - 0.5) * 24.0;
    let mid_q = 0.06 + (1.0 - slot.params[4].clamp(0.0, 1.0)) * 0.16;
    let hi_db = (slot.params[5] - 0.5) * 24.0;
    let mut pts = Vec::with_capacity(64);
    for i in 0..64 {
        let u = i as f32 / 63.0;
        let low_shelf = low_db * (1.0 / (1.0 + ((u - 0.18) * 14.0).exp()));
        let d_mid = (u - mid_u) / mid_q;
        let bell = mid_db * (-0.5 * d_mid * d_mid).exp();
        let hi_shelf = hi_db * (1.0 / (1.0 + ((0.78 - u) * 14.0).exp()));
        let total_db = (low_shelf + bell + hi_shelf).clamp(-15.0, 15.0);
        let px = plot.x + (u * f32::from(plot.w)).round() as i16;
        let py = (f32::from(mid_y) - (total_db / 15.0) * f32::from(plot.h) * 0.45).round() as i16;
        pts.push((px, py));
    }
    b.polyline(plot, pts, 2, DSP_COPPER, Some(DSP_COPPER_FILL));
    for (u, db, col, tag) in [
        (0.16f32, low_db, DSP_COPPER, "L"),
        (mid_u, mid_db, ACCENT_BLUE, "M"),
        (0.84f32, hi_db, DSP_COPPER, "H"),
    ] {
        let nx = plot.x + (u * f32::from(plot.w)).round() as i16;
        let ny = (f32::from(mid_y) - (db / 15.0) * f32::from(plot.h) * 0.45).round() as i16;
        b.fill_rounded(RectI16::new(nx - 6, ny - 6, 12, 12), 6, col);
        b.stroke_rounded(RectI16::new(nx - 6, ny - 6, 12, 12), 6, 1, TEXT_PRIMARY);
        b.styled_text(
            RectI16::new(nx - 8, ny - 20, 16, 13),
            tag,
            UiTextStyle::Caption,
            UiTextAlign::Center,
            TEXT_SECONDARY,
        );
    }
    b.add_drag_target(plot, crate::DragKind::EqBodeGraph);
}

#[allow(dead_code)]
fn render_comp(
    b: &mut PlanBuilder,
    slot: &FxSlotState,
    telemetry: &TelemetrySnapshot,
    canvas: RectI16,
    limiter: bool,
) {
    let plot = RectI16::new(canvas.x + 18, canvas.y + 30, 220, 210);
    b.fill_rounded(plot, 3, BG_GRAPH);
    b.stroke_rounded(plot, 3, 1, GRID_LINE);
    b.polyline(
        plot,
        vec![
            (plot.x + 4, plot.bottom() as i16 - 4),
            (plot.right() as i16 - 4, plot.y + 4),
        ],
        1,
        GRID_ZERO,
        None,
    );
    let thresh = slot.params[0].clamp(0.1, 0.95);
    let ratio = if limiter {
        20.0
    } else {
        1.0 + slot.params[1].clamp(0.0, 1.0) * 19.0
    };
    let mut curve = Vec::with_capacity(40);
    for i in 0..40 {
        let x_in = i as f32 / 39.0;
        let y_out = if x_in <= thresh {
            x_in
        } else {
            (thresh + (x_in - thresh) / ratio).min(1.0)
        };
        let px = plot.x + 4 + (x_in * f32::from(plot.w - 8)).round() as i16;
        let py = plot.bottom() as i16 - 4 - (y_out * f32::from(plot.h - 8)).round() as i16;
        curve.push((px, py));
    }
    b.polyline(plot, curve, 2, DSP_COPPER, Some(DSP_COPPER_FILL));
    let in_lvl = telemetry.fx_visual.input_level.clamp(0.0, 1.0);
    let out_lvl = telemetry.fx_visual.output_level.clamp(0.0, 1.0);
    let gr = ((telemetry.fx_visual.gain_reduction_db / 24.0).clamp(0.0, 1.0)
        * f32::from(plot.h - 8))
    .round() as u16;
    b.led_meter(
        RectI16::new(560, canvas.y + 40, 12, 190),
        in_lvl,
        in_lvl,
        ACCENT_GREEN,
        ACCENT_AMBER,
        ACCENT_RED,
    );
    b.styled_text(
        RectI16::new(548, canvas.y + 234, 36, 14),
        "IN",
        UiTextStyle::Caption,
        UiTextAlign::Center,
        TEXT_SECONDARY,
    );
    let gr_box = RectI16::new(604, canvas.y + 40, 12, 190);
    b.fill(gr_box, BG_METER_TRACK);
    if gr > 0 {
        b.fill(RectI16::new(604, canvas.y + 40, 12, gr), DSP_COPPER);
    }
    b.styled_text(
        RectI16::new(592, canvas.y + 234, 36, 14),
        "GR",
        UiTextStyle::Caption,
        UiTextAlign::Center,
        DSP_COPPER,
    );
    b.led_meter(
        RectI16::new(648, canvas.y + 40, 12, 190),
        out_lvl,
        out_lvl,
        ACCENT_GREEN,
        ACCENT_AMBER,
        ACCENT_RED,
    );
    b.styled_text(
        RectI16::new(636, canvas.y + 234, 36, 14),
        "OUT",
        UiTextStyle::Caption,
        UiTextAlign::Center,
        TEXT_SECONDARY,
    );
    b.styled_text(
        RectI16::new(plot.right() as i16 + 20, canvas.y + 64, 220, 20),
        format!("GR -{:.1} dB", telemetry.fx_visual.gain_reduction_db),
        UiTextStyle::Value,
        UiTextAlign::Left,
        DSP_COPPER,
    );
    b.styled_text(
        RectI16::new(plot.right() as i16 + 20, canvas.y + 96, 220, 16),
        format!("RATIO {:.1}:1", ratio),
        UiTextStyle::Body,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
}

#[allow(dead_code)]
fn render_ducker(
    b: &mut PlanBuilder,
    slot: &FxSlotState,
    telemetry: &TelemetrySnapshot,
    canvas: RectI16,
) {
    let plot = plot_rect(canvas);
    b.fill_rounded(plot, 3, BG_GRAPH);
    b.stroke_rounded(plot, 3, 1, GRID_LINE);
    let depth = slot.params[3].clamp(0.0, 1.0);
    let mut pts = Vec::with_capacity(48);
    for i in 0..48 {
        let u = i as f32 / 47.0;
        let beat = (u * 2.0).fract();
        let dip = if beat < 0.08 {
            depth * (beat / 0.08)
        } else {
            depth * (1.0 - ((beat - 0.08) / 0.5).min(1.0)).powf(1.6)
        };
        let px = plot.x + 4 + (u * f32::from(plot.w - 8)).round() as i16;
        let py = plot.y + 16 + (dip * f32::from(plot.h - 32)).round() as i16;
        pts.push((px, py));
    }
    b.polyline(plot, pts, 2, DSP_COPPER, Some(DSP_COPPER_FILL));
    let sc = telemetry.fx_visual.sidechain_env.clamp(0.0, 1.0);
    b.led_meter(
        RectI16::new(canvas.right() as i16 - 80, canvas.y + 40, 12, 180),
        sc,
        sc,
        ACCENT_GREEN,
        ACCENT_AMBER,
        ACCENT_RED,
    );
    b.styled_text(
        RectI16::new(canvas.right() as i16 - 92, canvas.y + 224, 36, 14),
        "SC",
        UiTextStyle::Caption,
        UiTextAlign::Center,
        TEXT_SECONDARY,
    );
}

#[allow(dead_code)]
fn render_delay(b: &mut PlanBuilder, slot: &FxSlotState, canvas: RectI16, kind: FxVisualKind) {
    let plot = plot_rect(canvas);
    b.fill_rounded(plot, 3, BG_GRAPH);
    b.stroke_rounded(plot, 3, 1, GRID_LINE);
    let fdbk = slot.params[1].clamp(0.05, 0.92);
    let mut env = Vec::new();
    for tap in 0..8usize {
        let norm_x = ((tap as f32 + 0.5) * (0.08 + slot.params[0] * 0.14)).min(0.96);
        let gain = fdbk.powi(tap as i32);
        let tx = plot.x + 12 + (norm_x * f32::from(plot.w - 24)).round() as i16;
        let stem_h = (gain * f32::from(plot.h - 36)).round().max(4.0) as u16;
        let ty = plot.bottom() as i16 - 8 - stem_h as i16;
        let col = if tap == 0 { ACCENT_BLUE } else { DSP_COPPER };
        b.fill(RectI16::new(tx - 1, ty, 3, stem_h), col);
        b.fill_rounded(RectI16::new(tx - 4, ty - 4, 8, 8), 4, col);
        env.push((tx, ty));
    }
    if env.len() >= 2 {
        b.polyline(
            plot,
            env,
            1,
            with_alpha(DSP_COPPER, 170),
            Some(DSP_COPPER_FILL),
        );
    }
    let label = match kind {
        FxVisualKind::MultiDelay => "MULTI-TAP",
        FxVisualKind::DelayBus => "BUS DELAY",
        _ => "DELAY",
    };
    b.styled_text(
        RectI16::new(plot.x + 10, plot.y + 6, 220, 16),
        format!("{label} · {}", format_ms(20.0 + slot.params[0] * 1980.0)),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_MUTED,
    );
}

#[allow(dead_code)]
fn render_reverb(b: &mut PlanBuilder, slot: &FxSlotState, canvas: RectI16) {
    let plot = plot_rect(canvas);
    b.fill_rounded(plot, 3, BG_GRAPH);
    b.stroke_rounded(plot, 3, 1, GRID_LINE);
    let decay = 0.2 + slot.params[0].clamp(0.0, 1.0) * 7.8;
    let pred = (slot.params[1].clamp(0.0, 1.0) * 0.16).max(0.02);
    let pre_x = plot.x + 8 + (pred * f32::from(plot.w - 16)).round() as i16;
    b.fill(RectI16::new(pre_x, plot.y + 8, 1, plot.h - 16), ACCENT_BLUE);
    let mut pts = Vec::with_capacity(48);
    for i in 0..48 {
        let u = i as f32 / 47.0;
        let t = u * 8.0;
        let amp = (-3.0 * t / decay).exp();
        let px = pre_x + (u * f32::from(plot.right() as i16 - pre_x - 8)).round() as i16;
        let py = plot.bottom() as i16 - 10 - (amp * f32::from(plot.h - 32)).round() as i16;
        pts.push((px, py));
    }
    b.polyline(plot, pts, 2, DSP_COPPER, Some(DSP_COPPER_FILL));
}

#[allow(dead_code)]
fn render_mod(
    b: &mut PlanBuilder,
    slot: &FxSlotState,
    telemetry: &TelemetrySnapshot,
    canvas: RectI16,
) {
    let plot = plot_rect(canvas);
    b.fill_rounded(plot, 3, BG_GRAPH);
    b.stroke_rounded(plot, 3, 1, GRID_LINE);
    let mid_y = plot.y + (plot.h as i16 / 2);
    b.fill(RectI16::new(plot.x, mid_y, plot.w, 1), GRID_ZERO);
    let cycles = 1.0 + slot.params[0].clamp(0.0, 1.0) * 3.0;
    let depth = (0.15 + slot.params[1].clamp(0.0, 1.0) * 0.85) * f32::from(plot.h) * 0.4;
    let phase = telemetry.fx_visual.lfo_phase_01 * core::f32::consts::TAU;
    let mut l = Vec::with_capacity(64);
    let mut r = Vec::with_capacity(64);
    for i in 0..64 {
        let u = i as f32 / 63.0;
        let px = plot.x + 4 + (u * f32::from(plot.w - 8)).round() as i16;
        let yl = (f32::from(mid_y) - (u * cycles * core::f32::consts::TAU + phase).sin() * depth)
            .round() as i16;
        let yr = (f32::from(mid_y)
            - (u * cycles * core::f32::consts::TAU + phase + 1.2).sin() * depth * 0.8)
            .round() as i16;
        l.push((px, yl));
        r.push((px, yr));
    }
    b.polyline(plot, r, 1, with_alpha(TEXT_SECONDARY, 140), None);
    b.polyline(plot, l, 2, DSP_COPPER, Some(DSP_COPPER_FILL));
}

#[allow(dead_code)]
fn render_drive(b: &mut PlanBuilder, slot: &FxSlotState, canvas: RectI16, crush: bool) {
    let plot = plot_rect(canvas);
    b.fill_rounded(plot, 3, BG_GRAPH);
    b.stroke_rounded(plot, 3, 1, GRID_LINE);
    let mid_y = plot.y + (plot.h as i16 / 2);
    b.fill(RectI16::new(plot.x, mid_y, plot.w, 1), GRID_ZERO);
    let drive = 1.0 + slot.params[0].clamp(0.0, 1.0) * 7.0;
    let mut pts = Vec::with_capacity(64);
    for i in 0..64 {
        let u = i as f32 / 63.0;
        let x_in = u * 2.0 - 1.0;
        let y_out = if crush {
            let steps = (2.0 + (1.0 - slot.params[0].clamp(0.0, 1.0)) * 12.0).round();
            (x_in * steps).round() / steps
        } else {
            (x_in * drive).tanh()
        };
        let px = plot.x + 8 + (u * f32::from(plot.w - 16)).round() as i16;
        let py = (f32::from(mid_y) - y_out * f32::from(plot.h) * 0.42).round() as i16;
        pts.push((px, py));
    }
    b.polyline(plot, pts, 2, DSP_COPPER, Some(DSP_COPPER_FILL));
}

#[allow(dead_code)]
fn render_utility(
    b: &mut PlanBuilder,
    slot: &FxSlotState,
    telemetry: &TelemetrySnapshot,
    canvas: RectI16,
) {
    let plot = plot_rect(canvas);
    b.fill_rounded(plot, 3, BG_GRAPH);
    b.stroke_rounded(plot, 3, 1, GRID_LINE);
    let cx = plot.x + (plot.w as i16 / 2);
    let cy = plot.y + (plot.h as i16 / 2);
    let w = (0.2 + slot.params[1].clamp(0.0, 1.0) * 0.8) * 70.0;
    let r = w.round() as i16;
    b.polyline(
        plot,
        vec![
            (cx, cy - 62),
            (cx + r, cy),
            (cx, cy + 62),
            (cx - r, cy),
            (cx, cy - 62),
        ],
        2,
        DSP_COPPER,
        Some(DSP_COPPER_FILL),
    );
    b.styled_text(
        RectI16::new(plot.x + 10, plot.bottom() as i16 - 22, plot.w - 20, 16),
        format!(
            "WIDTH {}% · CORR {:+.2}",
            (slot.params[1] * 200.0).round() as u16,
            telemetry.fx_visual.stereo_corr.clamp(-1.0, 1.0)
        ),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_MUTED,
    );
}

#[allow(dead_code)]
fn render_gain_test(
    b: &mut PlanBuilder,
    slot: &FxSlotState,
    telemetry: &TelemetrySnapshot,
    canvas: RectI16,
) {
    let plot = plot_rect(canvas);
    b.fill_rounded(plot, 3, BG_GRAPH);
    b.stroke_rounded(plot, 3, 1, GRID_LINE);
    let gain = -24.0 + slot.params[0].clamp(0.0, 1.0) * 48.0;
    let out = telemetry.fx_visual.output_level.clamp(0.0, 1.0);
    b.styled_text(
        RectI16::new(plot.x + 16, plot.y + 20, 280, 26),
        format!("GAIN {gain:+.1} dB"),
        UiTextStyle::Value,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );
    b.led_meter(
        RectI16::new(plot.x + 16, plot.y + 70, plot.w - 32, 24),
        out,
        out,
        ACCENT_GREEN,
        ACCENT_AMBER,
        ACCENT_RED,
    );
    b.styled_text(
        RectI16::new(plot.x + 16, plot.y + 110, plot.w - 32, 16),
        "SINE / NOISE / DC GAIN TEST",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
}

#[allow(dead_code)]
fn render_vpitch(b: &mut PlanBuilder, slot: &FxSlotState, canvas: RectI16) {
    let plot = plot_rect(canvas);
    b.fill_rounded(plot, 3, BG_GRAPH);
    b.stroke_rounded(plot, 3, 1, GRID_LINE);
    let mid_y = plot.y + (plot.h as i16 / 2);
    b.fill(RectI16::new(plot.x, mid_y, plot.w, 1), GRID_ZERO);
    let pitch = (slot.params[0] - 0.5) * 24.0;
    let mut pts = Vec::with_capacity(64);
    for i in 0..64 {
        let u = i as f32 / 63.0;
        let px = plot.x + 4 + (u * f32::from(plot.w - 8)).round() as i16;
        let wobble = ((u * 6.0).sin()) * slot.params[2] * 0.15;
        let py =
            (f32::from(mid_y) - (pitch / 24.0 + wobble) * f32::from(plot.h) * 0.35).round() as i16;
        pts.push((px, py));
    }
    b.polyline(plot, pts, 2, DSP_COPPER, Some(DSP_COPPER_FILL));
    b.styled_text(
        RectI16::new(plot.x + 10, plot.y + 8, 220, 16),
        format!("PITCH {pitch:+.1} st"),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_MUTED,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use sp16_model::{AppModel, FxSlotState};

    fn make_canvas() -> RectI16 {
        RectI16::new(6, 148, 788, 260)
    }

    #[test]
    fn all_24_fx_visual_kinds_render_non_empty_without_panic() {
        let model = AppModel::new();
        let snap = model.snapshot();
        let tel = TelemetrySnapshot::default();
        let canvas = make_canvas();
        let cases: [(FxVisualKind, Option<FxDescriptorId>); 24] = [
            (FxVisualKind::None, None),
            (
                FxVisualKind::AutoFilter,
                Some(FxDescriptorId::STOCK_AUTO_FILTER),
            ),
            (FxVisualKind::Chorus, Some(FxDescriptorId::STOCK_CHORUS)),
            (
                FxVisualKind::Compressor,
                Some(FxDescriptorId::STOCK_MULTIBAND_COMP),
            ),
            (FxVisualKind::Delay, Some(FxDescriptorId::STOCK_DELAY)),
            (
                FxVisualKind::DelayBus,
                Some(FxDescriptorId::STOCK_BEAT_REPEAT),
            ),
            (FxVisualKind::Distortion, Some(FxDescriptorId::STOCK_DRIVE)),
            (FxVisualKind::Ducker, Some(FxDescriptorId::STUDIO_DUCKER)),
            (FxVisualKind::Eq2, Some(FxDescriptorId::STUDIO_MID_SIDE_EQ)),
            (FxVisualKind::Filter, Some(FxDescriptorId::STOCK_FILTER)),
            (FxVisualKind::Flanger, Some(FxDescriptorId::STOCK_FLANGER)),
            (FxVisualKind::GainTest, Some(FxDescriptorId::STOCK_UTILITY)),
            (FxVisualKind::Lofi, Some(FxDescriptorId::STOCK_LOFI_VINYL)),
            (
                FxVisualKind::MasterLimiter,
                Some(FxDescriptorId::STOCK_LIMITER),
            ),
            (
                FxVisualKind::MultiDelay,
                Some(FxDescriptorId::STUDIO_MULTI_DELAY),
            ),
            (
                FxVisualKind::MultiReverb,
                Some(FxDescriptorId::STUDIO_SHIMMER_REVERB),
            ),
            (FxVisualKind::Phaser, Some(FxDescriptorId::STOCK_PHASER)),
            (
                FxVisualKind::Plugin,
                Some(FxDescriptorId::new(FxDescriptorId::PLUGIN_ID_BASE)),
            ),
            (FxVisualKind::Reverb, Some(FxDescriptorId::STOCK_REVERB)),
            (
                FxVisualKind::Saturator,
                Some(FxDescriptorId::STUDIO_SATURATOR),
            ),
            (FxVisualKind::StudioComp, Some(FxDescriptorId::STUDIO_COMP)),
            (FxVisualKind::StudioEq, Some(FxDescriptorId::STUDIO_EQ)),
            (
                FxVisualKind::Utility,
                Some(FxDescriptorId::STOCK_STEREO_WIDTH),
            ),
            (
                FxVisualKind::Vpitch,
                Some(FxDescriptorId::STOCK_VINTAGE_PITCH),
            ),
        ];
        for (expected_kind, desc) in cases {
            assert_eq!(
                kind_for(desc),
                expected_kind,
                "kind mapping mismatch for {:?}",
                desc
            );
            let slot = desc
                .map(FxSlotState::with_descriptor)
                .unwrap_or_else(FxSlotState::empty);
            let mut b = PlanBuilder::new();
            render_fx_visual(&mut b, &snap, &tel, desc, &slot, canvas);
            assert!(
                !b.commands.is_empty(),
                "visualizer produced no cmds for kind {:?}",
                expected_kind
            );
        }
    }

    #[test]
    fn studio_eq_2d_drag_updates_freq_and_gain() {
        let low = studio_eq_drag_params(0.10, 0.80);
        assert_eq!(low[0].0, 0);
        assert!((low[0].1 - 0.80).abs() < 0.001);
        assert_eq!(low[1].0, 1);
        assert!(low[1].1 > 0.0 && low[1].1 < 0.5);

        let mid = studio_eq_drag_params(0.50, 0.25);
        assert_eq!(mid[0].0, 3);
        assert!((mid[0].1 - 0.25).abs() < 0.001);
        assert_eq!(mid[1].0, 2);
        assert!((mid[1].1 - 0.5).abs() < 0.05);

        let high = studio_eq_drag_params(0.90, 0.60);
        assert_eq!(high[0].0, 5);
        assert!((high[0].1 - 0.60).abs() < 0.001);
        assert_eq!(high[1].0, 4);
        assert!(high[1].1 > 0.5);
    }
}
