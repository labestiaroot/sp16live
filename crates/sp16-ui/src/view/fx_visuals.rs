//! Shared DEVICE FX visualizer dispatch for all 24 FX types.

use sp16_model::{AppSnapshot, FxDescriptorId, FxSlotState};

use crate::theme::format_ms;
use crate::theme::{
    with_alpha, ACCENT_AMBER, ACCENT_BLUE, ACCENT_GREEN, ACCENT_RED, BG_CARD_SEL, BG_GRAPH,
    BG_METER_TRACK, DSP_COPPER, DSP_COPPER_FILL, GRID_LINE, GRID_ZERO, SURFACE_2, TEXT_MUTED,
    TEXT_PRIMARY, TEXT_SECONDARY,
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
    GainTrim,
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
        FxDescriptorId::STOCK_UTILITY => FxVisualKind::GainTrim,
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
        FxVisualKind::None => "EMPTY",
        FxVisualKind::AutoFilter => "AUTO FILTER",
        FxVisualKind::Chorus => "CHORUS",
        FxVisualKind::Compressor => "COMPRESSOR",
        FxVisualKind::Delay => "DELAY",
        FxVisualKind::DelayBus => "BEAT REPEAT",
        FxVisualKind::Distortion => "DISTORTION",
        FxVisualKind::Ducker => "DUCKER",
        FxVisualKind::Eq2 => "EQ",
        FxVisualKind::Filter => "FILTER",
        FxVisualKind::Flanger => "FLANGER",
        FxVisualKind::GainTrim => "GAIN TRIM",
        FxVisualKind::Lofi => "LO-FI",
        FxVisualKind::MasterLimiter => "LIMITER",
        FxVisualKind::MultiDelay => "MULTI DELAY",
        FxVisualKind::MultiReverb => "MULTI REVERB",
        FxVisualKind::Phaser => "PHASER",
        FxVisualKind::Plugin => "PLUGIN",
        FxVisualKind::Reverb => "REVERB",
        FxVisualKind::Saturator => "SATURATOR",
        FxVisualKind::StudioComp => "STUDIO COMP",
        FxVisualKind::StudioEq => "STUDIO EQ",
        FxVisualKind::Utility => "STEREO WIDTH",
        FxVisualKind::Vpitch => "VINTAGE PITCH",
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
    let header = if kind == FxVisualKind::Plugin {
        if title.eq_ignore_ascii_case("CLAP PLUGIN") {
            "PLUGIN CONTROLS".to_owned()
        } else {
            format!("{} · PLUGIN CONTROLS", title.to_ascii_uppercase())
        }
    } else {
        format!("{title} · {}", kind_label(kind))
    };
    b.styled_text(
        RectI16::new(canvas.x + 12, canvas.y + 6, 520, 16),
        header,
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
        FxVisualKind::GainTrim => render_gain_trim(b, slot, telemetry, canvas),
        FxVisualKind::MultiReverb | FxVisualKind::Reverb => render_reverb(b, slot, canvas),
        FxVisualKind::Plugin => {
            b.styled_text(
                RectI16::new(canvas.x, canvas.y + 108, canvas.w, 22),
                "PLUGIN GUI · K1..K6 REMOTE CONTROLS",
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
    b.styled_text(
        RectI16::new(plot.x + 10, plot.y + 8, 220, 16),
        format!(
            "CUTOFF {:>3}% · RESO {:>3}%",
            (slot.params[0].clamp(0.0, 1.0) * 100.0).round() as u16,
            (reso * 100.0).round() as u16
        ),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
}

#[allow(dead_code)]
fn mode_chip(b: &mut PlanBuilder, x: i16, y: i16, w: u16, label: &str, active: bool) {
    let rect = RectI16::new(x, y, w, 18);
    b.fill_rounded(rect, 3, if active { BG_CARD_SEL } else { SURFACE_2 });
    b.stroke_rounded(
        rect,
        3,
        if active { 2 } else { 1 },
        if active { ACCENT_BLUE } else { GRID_LINE },
    );
    b.styled_text(
        rect,
        label,
        UiTextStyle::Caption,
        UiTextAlign::Center,
        if active { TEXT_PRIMARY } else { TEXT_SECONDARY },
    );
}

#[allow(dead_code)]
fn render_eq(
    b: &mut PlanBuilder,
    slot: &FxSlotState,
    telemetry: &TelemetrySnapshot,
    canvas: RectI16,
) {
    mode_chip(
        b,
        canvas.x + 12,
        canvas.y + 22,
        196,
        "CH MODE: STEREO | MID/SIDE",
        true,
    );
    mode_chip(
        b,
        canvas.x + 216,
        canvas.y + 22,
        208,
        "LOW CUT: OFF | 12 dB | 24 dB",
        false,
    );
    let plot = RectI16::new(
        canvas.x + 34,
        canvas.y + 44,
        canvas.w.saturating_sub(46),
        canvas.h.saturating_sub(66),
    );
    b.fill_rounded(plot, 3, BG_GRAPH);
    b.stroke_rounded(plot, 3, 1, GRID_LINE);
    let mid_y = plot.y + (plot.h as i16 / 2);
    for (frac, lbl, is_zero) in [
        (0.10f32, "+12", false),
        (0.30, "+6", false),
        (0.50, "0", true),
        (0.70, "-6", false),
        (0.90, "-12", false),
    ] {
        let gy = plot.y + (f32::from(plot.h) * frac).round() as i16;
        b.fill(
            RectI16::new(plot.x, gy, plot.w, 1),
            if is_zero { GRID_ZERO } else { GRID_LINE },
        );
        b.styled_text(
            RectI16::new(canvas.x + 4, gy - 7, 26, 14),
            lbl,
            UiTextStyle::Caption,
            UiTextAlign::Right,
            TEXT_MUTED,
        );
    }
    for i in 1..8 {
        let gx = plot.x + ((i32::from(plot.w) * i) / 8) as i16;
        b.fill(RectI16::new(gx, plot.y, 1, plot.h), GRID_LINE);
    }
    let bin_w = (plot.w / 32).max(10);
    let max_fft_h = (f32::from(plot.h) * 0.72).round().max(24.0) as u16;
    for (idx, &mag) in telemetry.eq_spectrum.iter().enumerate() {
        let clamped = if mag.is_finite() {
            mag.clamp(0.0, 1.0)
        } else {
            0.0
        };
        if clamped > 0.001 {
            let bh = ((f32::from(max_fft_h) * clamped).round() as u16).max(2);
            let bx = plot.x + (idx as i16) * (bin_w as i16);
            let by = plot.bottom() as i16 - bh as i16;
            b.fill(
                RectI16::new(bx + 1, by, bin_w.saturating_sub(2).max(4), bh),
                crate::ColorRgba8::rgba(74, 42, 26, 130),
            );
        }
    }
    let low_db = (slot.params[0] - 0.5) * 24.0;
    let low_hz = (40.0 * (400.0f32 / 40.0).powf(slot.params[1].clamp(0.0, 1.0))).round() as u32;
    let mid_u = slot.params[2].clamp(0.18, 0.72);
    let mid_db = (slot.params[3] - 0.5) * 24.0;
    let mid_q = 0.06 + (1.0 - slot.params[4].clamp(0.0, 1.0)) * 0.16;
    let hi_db = (slot.params[5] - 0.5) * 24.0;
    let eval_db = |u: f32| -> f32 {
        let low_shelf = low_db * (1.0 / (1.0 + ((u - 0.18) * 14.0).exp()));
        let d_mid = (u - mid_u) / mid_q;
        let bell = mid_db * (-0.5 * d_mid * d_mid).exp();
        let hi_shelf = hi_db * (1.0 / (1.0 + ((0.78 - u) * 14.0).exp()));
        (low_shelf + bell + hi_shelf).clamp(-15.0, 15.0)
    };
    let mut pts = Vec::with_capacity(64);
    for i in 0..64 {
        let u = i as f32 / 63.0;
        let total_db = eval_db(u);
        let px = plot.x + (u * f32::from(plot.w)).round() as i16;
        let py = (f32::from(mid_y) - (total_db / 15.0) * f32::from(plot.h) * 0.42).round() as i16;
        pts.push((px, py));
    }
    b.polyline(plot, pts, 2, DSP_COPPER, Some(DSP_COPPER_FILL));
    for (u, num, is_active) in [
        (0.18f32, "1", true),
        (mid_u, "2", false),
        (0.76f32, "3", false),
        (0.90f32, "4", false),
    ] {
        let db = eval_db(u);
        let nx = plot.x + (u * f32::from(plot.w)).round() as i16;
        let ny = (f32::from(mid_y) - (db / 15.0) * f32::from(plot.h) * 0.42).round() as i16;
        if is_active {
            let pill = RectI16::new((nx - 42).max(plot.x + 2), (ny - 34).max(plot.y + 2), 84, 18);
            b.fill_rounded(pill, 3, BG_GRAPH);
            b.stroke_rounded(pill, 3, 1, ACCENT_BLUE);
            b.styled_text(
                pill,
                format!("{low_hz}Hz {low_db:+.1}dB"),
                UiTextStyle::Caption,
                UiTextAlign::Center,
                TEXT_PRIMARY,
            );
        }
        b.fill_rounded(RectI16::new(nx - 8, ny - 8, 16, 16), 8, BG_GRAPH);
        b.stroke_rounded(
            RectI16::new(nx - 8, ny - 8, 16, 16),
            8,
            2,
            if is_active { ACCENT_BLUE } else { DSP_COPPER },
        );
        b.styled_text(
            RectI16::new(nx - 8, ny - 7, 16, 14),
            num,
            UiTextStyle::Caption,
            UiTextAlign::Center,
            TEXT_PRIMARY,
        );
    }
    const FREQ_TICKS: [&str; 8] = ["50", "100", "200", "500", "1K", "2K", "5K", "10K"];
    let col_w = (plot.w / 8).max(12);
    for (idx, lbl) in FREQ_TICKS.iter().enumerate() {
        let lx = plot.x + (idx as i16) * (col_w as i16);
        b.styled_text(
            RectI16::new(lx, plot.bottom() as i16 + 3, col_w, 14),
            *lbl,
            UiTextStyle::Caption,
            UiTextAlign::Center,
            TEXT_MUTED,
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
    mode_chip(
        b,
        canvas.x + 12,
        canvas.y + 22,
        188,
        "MODE: PEAK | RMS | OPTO",
        true,
    );
    mode_chip(b, canvas.x + 206, canvas.y + 22, 92, "SC FILTER", false);
    mode_chip(b, canvas.x + 304, canvas.y + 22, 104, "LOOK AHEAD", false);
    let panel_y = canvas.y + 44;
    let panel_h = canvas.h.saturating_sub(54);
    let thresh = slot.params[0].clamp(0.1, 0.95);
    let thresh_db = -48.0 + thresh * 48.0;
    let ratio = if limiter {
        20.0
    } else {
        1.0 + slot.params[1].clamp(0.0, 1.0) * 19.0
    };
    let gr_db = telemetry.fx_visual.gain_reduction_db.max(0.0);

    // 1. Transfer Curve
    let plot = RectI16::new(canvas.x + 12, panel_y, 214, panel_h);
    b.fill_rounded(plot, 3, BG_GRAPH);
    b.stroke_rounded(plot, 3, 1, GRID_LINE);
    b.styled_text(
        RectI16::new(plot.x + 8, plot.y + 4, 80, 14),
        "TRANSFER",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_MUTED,
    );
    b.styled_text(
        RectI16::new(plot.x + 94, plot.y + 4, plot.w - 102, 14),
        format!("THR {:.0}dB {:.1}:1", thresh_db, ratio),
        UiTextStyle::Caption,
        UiTextAlign::Right,
        TEXT_SECONDARY,
    );
    let tr_plot = RectI16::new(
        plot.x + 6,
        plot.y + 22,
        plot.w - 12,
        plot.h.saturating_sub(28),
    );
    b.polyline(
        tr_plot,
        vec![
            (tr_plot.x + 2, tr_plot.bottom() as i16 - 2),
            (tr_plot.right() as i16 - 2, tr_plot.y + 2),
        ],
        1,
        GRID_ZERO,
        None,
    );
    let mut curve = Vec::with_capacity(40);
    for i in 0..40 {
        let x_in = i as f32 / 39.0;
        let y_out = if x_in <= thresh {
            x_in
        } else {
            (thresh + (x_in - thresh) / ratio).min(1.0)
        };
        let px = tr_plot.x + 2 + (x_in * f32::from(tr_plot.w - 4)).round() as i16;
        let py = tr_plot.bottom() as i16 - 2 - (y_out * f32::from(tr_plot.h - 4)).round() as i16;
        curve.push((px, py));
    }
    b.polyline(tr_plot, curve, 2, DSP_COPPER, Some(DSP_COPPER_FILL));

    // 2. GR History Timeline
    let hist = RectI16::new(plot.right() as i16 + 8, panel_y, 342, panel_h);
    b.fill_rounded(hist, 3, BG_GRAPH);
    b.stroke_rounded(hist, 3, 1, GRID_LINE);
    b.styled_text(
        RectI16::new(hist.x + 8, hist.y + 4, 96, 14),
        "HISTORY",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_MUTED,
    );
    b.styled_text(
        RectI16::new(hist.right() as i16 - 140, hist.y + 4, 132, 14),
        format!("GR -{gr_db:.1} dB"),
        UiTextStyle::Caption,
        UiTextAlign::Right,
        DSP_COPPER,
    );
    let h_plot = RectI16::new(
        hist.x + 6,
        hist.y + 22,
        hist.w - 12,
        hist.h.saturating_sub(28),
    );
    let in_lvl = telemetry.fx_visual.input_level.clamp(0.0, 1.0);
    let out_lvl = telemetry.fx_visual.output_level.clamp(0.0, 1.0);
    let gr_norm = (gr_db / 24.0).clamp(0.0, 1.0);
    let bar_step = (h_plot.w / 24).max(6);
    for idx in 0..24usize {
        let u = (idx as f32) / 23.0;
        let env = (0.35 + 0.65 * (u * 3.1 + 0.6).sin().abs()) * (0.4 + 0.6 * u);
        let mag = (in_lvl * 0.45 + gr_norm * 0.55) * env;
        if mag > 0.02 {
            let bh = ((f32::from(h_plot.h - 8) * mag).round() as u16).max(2);
            let bx = h_plot.x + (idx as i16) * (bar_step as i16) + 1;
            let by = h_plot.bottom() as i16 - bh as i16;
            b.fill(
                RectI16::new(bx, by, bar_step.saturating_sub(3).max(4), bh),
                crate::ColorRgba8::rgba(118, 68, 42, 115),
            );
        }
    }

    // 3. IN / GR / OUT Vertical Meters
    let m_panel = RectI16::new(hist.right() as i16 + 8, panel_y, 198, panel_h);
    b.fill_rounded(m_panel, 3, BG_GRAPH);
    b.stroke_rounded(m_panel, 3, 1, GRID_LINE);
    let m_top = m_panel.y + 22;
    let m_h = m_panel.h.saturating_sub(44);
    let in_x = m_panel.x + 26;
    let gr_x = m_panel.x + 92;
    let out_x = m_panel.x + 148;
    b.styled_text(
        RectI16::new(in_x - 10, m_panel.y + 4, 44, 14),
        "IN",
        UiTextStyle::Caption,
        UiTextAlign::Center,
        TEXT_SECONDARY,
    );
    b.styled_text(
        RectI16::new(gr_x - 12, m_panel.y + 4, 40, 14),
        "GR",
        UiTextStyle::Caption,
        UiTextAlign::Center,
        DSP_COPPER,
    );
    b.styled_text(
        RectI16::new(out_x - 10, m_panel.y + 4, 44, 14),
        "OUT",
        UiTextStyle::Caption,
        UiTextAlign::Center,
        TEXT_SECONDARY,
    );
    b.led_meter(
        RectI16::new(in_x, m_top, 12, m_h),
        in_lvl,
        in_lvl,
        ACCENT_GREEN,
        ACCENT_AMBER,
        ACCENT_RED,
    );
    b.fill(RectI16::new(gr_x, m_top, 14, m_h), BG_METER_TRACK);
    let gr_h = (f32::from(m_h) * gr_norm).round() as u16;
    if gr_h > 0 {
        b.fill(RectI16::new(gr_x, m_top, 14, gr_h), DSP_COPPER);
    }
    b.led_meter(
        RectI16::new(out_x, m_top, 12, m_h),
        out_lvl,
        out_lvl,
        ACCENT_GREEN,
        ACCENT_AMBER,
        ACCENT_RED,
    );
}

#[allow(dead_code)]
fn render_ducker(
    b: &mut PlanBuilder,
    slot: &FxSlotState,
    telemetry: &TelemetrySnapshot,
    canvas: RectI16,
) {
    let mut plot = plot_rect(canvas);
    plot.w = plot.w.saturating_sub(96);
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
    let time_ms = 20.0 + slot.params[0].clamp(0.0, 1.0) * 1_980.0;
    let fdbk = slot.params[1].clamp(0.05, 0.92);
    let hi_cut_norm = slot.params[3].clamp(0.10, 1.0);
    let hi_cut_khz = 1.0 + hi_cut_norm * 19.0;
    let mix = slot.params[5].clamp(0.0, 1.0);
    mode_chip(b, canvas.x + 12, canvas.y + 22, 70, "SYNC", true);
    mode_chip(
        b,
        canvas.x + 88,
        canvas.y + 22,
        168,
        "MODE: DIGITAL | TAPE",
        false,
    );

    let main_w = canvas.w.saturating_sub(82);

    // 1. HI CUT strip
    let hicut = RectI16::new(canvas.x + 12, canvas.y + 44, main_w, 32);
    b.fill_rounded(hicut, 3, BG_GRAPH);
    b.stroke_rounded(hicut, 3, 1, GRID_LINE);
    b.styled_text(
        RectI16::new(hicut.x + 8, hicut.y + 9, 48, 14),
        "HI CUT",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_MUTED,
    );
    b.styled_text(
        RectI16::new(hicut.right() as i16 - 52, hicut.y + 9, 46, 14),
        format!("{hi_cut_khz:.1}k"),
        UiTextStyle::Caption,
        UiTextAlign::Right,
        TEXT_SECONDARY,
    );

    // 2. Echo-Tap Decay Timeline
    let plot = RectI16::new(
        canvas.x + 12,
        canvas.y + 82,
        main_w,
        canvas.h.saturating_sub(94),
    );
    b.fill_rounded(plot, 3, BG_GRAPH);
    b.stroke_rounded(plot, 3, 1, GRID_LINE);
    let axis_y = plot.bottom() as i16 - 20;
    let draw_top = plot.y + 20;
    let draw_h = (axis_y - draw_top).max(20);
    let x_start = plot.x + 16;
    let x_span = plot.w.saturating_sub(32);
    b.fill(RectI16::new(x_start, axis_y, x_span, 1), GRID_ZERO);

    for (u, lbl) in [
        (0.125f32, "250ms"),
        (0.250, "500ms"),
        (0.500, "1000ms"),
        (0.750, "1.5s"),
    ] {
        let gx = x_start + (u * f32::from(x_span)).round() as i16;
        b.fill(RectI16::new(gx, draw_top, 1, draw_h as u16), GRID_LINE);
        b.styled_text(
            RectI16::new(gx - 22, axis_y + 4, 48, 14),
            lbl,
            UiTextStyle::Caption,
            UiTextAlign::Center,
            TEXT_MUTED,
        );
    }

    let dry_h = ((f32::from(draw_h) * 0.88).round() as u16).max(8);
    b.fill(
        RectI16::new(x_start, axis_y - dry_h as i16, 4, dry_h),
        TEXT_SECONDARY,
    );
    let tap_step_ms = time_ms.clamp(120.0, 650.0);
    let mut env = Vec::with_capacity(10);
    env.push((x_start + 2, axis_y - dry_h as i16));
    for tap in 1..=8usize {
        let u = (tap_step_ms * (tap as f32)) / 2_000.0;
        if u > 0.98 {
            break;
        }
        let gain = fdbk.powi(tap as i32);
        let tx = x_start + (u * f32::from(x_span)).round() as i16;
        let stem_h = ((gain * f32::from(draw_h) * 0.88).round() as u16).max(4);
        let ty = axis_y - stem_h as i16;
        b.fill(RectI16::new(tx - 2, ty, 4, stem_h), DSP_COPPER);
        b.fill_rounded(RectI16::new(tx - 3, ty - 3, 6, 6), 3, DSP_COPPER);
        env.push((tx, ty));
    }
    if env.len() >= 2 {
        b.polyline(
            plot,
            env,
            1,
            with_alpha(DSP_COPPER, 175),
            Some(DSP_COPPER_FILL),
        );
    }
    let label = match kind {
        FxVisualKind::MultiDelay => "MULTI-TAP",
        FxVisualKind::DelayBus => "BUS DELAY",
        _ => "DELAY",
    };
    b.styled_text(
        RectI16::new(plot.x + 8, plot.y + 4, 220, 14),
        format!("{label} · {}", format_ms(time_ms)),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_MUTED,
    );

    // 3. Right-side vertical MIX bar
    let mix_box = RectI16::new(
        plot.right() as i16 + 8,
        canvas.y + 44,
        54,
        canvas.h.saturating_sub(56),
    );
    b.fill_rounded(mix_box, 3, BG_GRAPH);
    b.stroke_rounded(mix_box, 3, 1, GRID_LINE);
    b.styled_text(
        RectI16::new(mix_box.x + 2, mix_box.y + 5, mix_box.w - 4, 14),
        "MIX",
        UiTextStyle::Caption,
        UiTextAlign::Center,
        TEXT_SECONDARY,
    );
    let bar_top = mix_box.y + 24;
    let bar_h = mix_box.h.saturating_sub(48);
    let bar_x = mix_box.x + (mix_box.w as i16 - 14) / 2;
    b.fill_rounded(RectI16::new(bar_x, bar_top, 14, bar_h), 2, BG_METER_TRACK);
    let fill_h = (f32::from(bar_h) * mix).round() as u16;
    if fill_h > 0 {
        b.fill_rounded(
            RectI16::new(bar_x, bar_top + (bar_h - fill_h) as i16, 14, fill_h),
            2,
            DSP_COPPER,
        );
    }
    b.styled_text(
        RectI16::new(
            mix_box.x + 2,
            mix_box.bottom() as i16 - 18,
            mix_box.w - 4,
            14,
        ),
        format!("{}%", (mix * 100.0).round() as u16),
        UiTextStyle::Caption,
        UiTextAlign::Center,
        TEXT_PRIMARY,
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
    b.styled_text(
        RectI16::new(plot.x + 10, plot.bottom() as i16 - 24, 260, 16),
        format!("DECAY {:.1} s · PRE {:.0} ms", decay, pred * 1_000.0),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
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
    b.styled_text(
        RectI16::new(plot.x + 10, plot.y + 8, 220, 16),
        format!(
            "RATE {:.1}x · DEPTH {:>3}%",
            cycles,
            (slot.params[1].clamp(0.0, 1.0) * 100.0).round() as u16
        ),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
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
    b.styled_text(
        RectI16::new(plot.x + 10, plot.y + 8, 220, 16),
        if crush {
            format!(
                "BIT DEPTH {:>2} · CRUSH {:>3}%",
                (2.0 + (1.0 - slot.params[0].clamp(0.0, 1.0)) * 12.0).round() as u16,
                (slot.params[0].clamp(0.0, 1.0) * 100.0).round() as u16
            )
        } else {
            format!(
                "DRIVE {:.1}x · SAT {:>3}%",
                drive,
                (slot.params[0].clamp(0.0, 1.0) * 100.0).round() as u16
            )
        },
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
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
fn render_gain_trim(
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
        "GAIN TRIM · OUTPUT LEVEL",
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
            (FxVisualKind::GainTrim, Some(FxDescriptorId::STOCK_UTILITY)),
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
    fn all_24_fx_visuals_have_zero_text_overlap_and_clean_copy() {
        let model = AppModel::new();
        let snap = model.snapshot();
        let tel = TelemetrySnapshot::default();
        let canvas = RectI16::new(6, 148, 788, 260);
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
            (FxVisualKind::GainTrim, Some(FxDescriptorId::STOCK_UTILITY)),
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
        let forbidden = ["CLAP", "ELF32", "ARMHF", "ABI", "DEBUG", "TODO", "0x"];
        for (expected_kind, desc) in cases {
            let slot = desc
                .map(FxSlotState::with_descriptor)
                .unwrap_or_else(FxSlotState::empty);
            let mut b = PlanBuilder::new();
            render_fx_visual(&mut b, &snap, &tel, desc, &slot, canvas);
            let mut texts: Vec<(RectI16, String)> = Vec::new();
            for cmd in &b.commands {
                match cmd {
                    crate::DrawCmd::StyledText { rect, text, .. }
                    | crate::DrawCmd::TextLabel { rect, text, .. } => {
                        for word in forbidden {
                            assert!(
                                !text.contains(word),
                                "FX visual {:?} contains dev jargon '{word}': {text:?}",
                                expected_kind
                            );
                        }
                        texts.push((*rect, text.clone()));
                    }
                    _ => {}
                }
            }
            for (i, (ra, ta)) in texts.iter().enumerate() {
                for (rb, tb) in &texts[(i + 1)..] {
                    assert!(
                        !ra.intersects(*rb),
                        "FX visual {:?} overlapping text rects: {ta:?} {ra:?} vs {tb:?} {rb:?}",
                        expected_kind
                    );
                }
            }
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
