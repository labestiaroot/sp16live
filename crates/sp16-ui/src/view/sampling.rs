//! Pixel-perfect `sixteen-ui` Sampling & 64-Slice Wave Edit, Visual 4x4 Arranger,
//! FX Buses + Prophet-6 AFS (`#E68A3E` copper curve), and Touch Strip Performance Screen.

use sp16_core::{RackId, ScreenId};
use sp16_model::{AppSnapshot, FxSlotTarget, Prophet6Owner, TouchStripMode};

use crate::msg::{BusesTab, DragKind, UiState};
use crate::theme::{
    format_freq_hz, rack_color, rack_color_dim, with_alpha, ACCENT_AMBER, ACCENT_BLUE,
    ACCENT_GREEN, ACCENT_RED, BG_CANVAS, BG_CARD_SEL, BG_GRAPH, BG_PANEL, BORDER_HAIRLINE,
    DSP_COPPER, DSP_COPPER_FILL, GRID_LINE, GRID_ZERO, SURFACE_1, SURFACE_2, SURFACE_3, TEXT_MUTED,
    TEXT_PRIMARY, TEXT_SECONDARY, WAVE_ROSE, WAVE_ROSE_FILL,
};
use crate::view::{fx_slot_label, lfo_dest_label, PlanBuilder, TelemetrySnapshot, BODY_Y};
use crate::{RectI16, UiIcon, UiMsg, UiTextAlign, UiTextStyle, BODY_H, SCREEN_W};

// ===========================================================================
// 1. Live Sampling & 64-Slice Wave Edit (WF-15 — REAL PCM Waveform)
// ===========================================================================
pub(crate) fn render_sampling_body(
    b: &mut PlanBuilder,
    snap: &AppSnapshot,
    telemetry: &TelemetrySnapshot,
    ui: &UiState,
) {
    let we = &snap.wave_edit;
    let total = we.total_frames.max(44_100);

    // Left Compact Action Rail (x=4, y=52, w=116, h=362) mirroring sampling-edit.png:
    // REC -> SOFT LIMITER -> EDIT -> SAVE CHANGES with live status readouts below.
    let rail = RectI16::new(4, BODY_Y, 116, BODY_H);
    b.fill_rounded(rail, 4, BG_PANEL);
    b.stroke_rounded(rail, 4, 1, BORDER_HAIRLINE);
    b.styled_text(
        RectI16::new(10, BODY_Y + 8, 104, 16),
        "SAMPLING",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    let rail_btn_w: u16 = 104;
    let rail_x: i16 = 10;
    let rail_y0: i16 = BODY_Y + 30;
    let rail_h: u16 = 44;
    let rail_gap: i16 = 6;
    b.semantic_button(
        RectI16::new(rail_x, rail_y0, rail_btn_w, rail_h),
        if we.recording { "REC: ON" } else { "REC: OFF" },
        we.recording,
        ACCENT_RED,
        UiMsg::WaveEditToggleRecord,
    );
    b.matte_button(
        RectI16::new(
            rail_x,
            rail_y0 + (rail_h as i16 + rail_gap),
            rail_btn_w,
            rail_h,
        ),
        "SOFT LIMITER",
        ui.wave_threshold_db >= -12,
        UiMsg::WaveEditCycleThreshold,
    );
    b.matte_button(
        RectI16::new(
            rail_x,
            rail_y0 + (rail_h as i16 + rail_gap) * 2,
            rail_btn_w,
            rail_h,
        ),
        format!("EDIT · {}", ui.wave_slice_mode.label()),
        !we.slice_markers.is_empty(),
        UiMsg::WaveEditCycleSliceMode,
    );
    b.semantic_button(
        RectI16::new(
            rail_x,
            rail_y0 + (rail_h as i16 + rail_gap) * 3,
            rail_btn_w,
            rail_h,
        ),
        "SAVE CHANGES",
        true,
        ACCENT_GREEN,
        UiMsg::WaveEditCommit,
    );
    b.fill(RectI16::new(10, BODY_Y + 246, 104, 1), BORDER_HAIRLINE);
    b.styled_text(
        RectI16::new(10, BODY_Y + 256, 104, 16),
        if we.resample_armed {
            "RESAMPLE: ON"
        } else {
            "RESAMPLE: OFF"
        },
        UiTextStyle::Caption,
        UiTextAlign::Left,
        if we.resample_armed {
            ACCENT_AMBER
        } else {
            TEXT_MUTED
        },
    );
    b.styled_text(
        RectI16::new(10, BODY_Y + 278, 104, 16),
        format!("THR {}dB", ui.wave_threshold_db),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    b.styled_text(
        RectI16::new(10, BODY_Y + 300, 104, 16),
        if ui.wave_quantize_bars == 0 {
            "LEN FREE".to_owned()
        } else {
            format!("LEN {}B", ui.wave_quantize_bars)
        },
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    b.styled_text(
        RectI16::new(10, BODY_Y + 322, 104, 16),
        format!("STR: {}", we.stretch_mode.label()),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    b.styled_text(
        RectI16::new(10, BODY_Y + 344, 104, 16),
        if ui.wave_zero_cross {
            "ZC ON"
        } else {
            "ZC OFF"
        },
        UiTextStyle::Caption,
        UiTextAlign::Left,
        if ui.wave_zero_cross {
            ACCENT_BLUE
        } else {
            TEXT_MUTED
        },
    );

    // Vertical Input Meter Column (x=124, y=52, w=38, h=362)
    let meter_col = RectI16::new(124, BODY_Y, 38, BODY_H);
    b.fill_rounded(meter_col, 4, BG_PANEL);
    b.stroke_rounded(meter_col, 4, 1, BORDER_HAIRLINE);
    b.styled_text(
        RectI16::new(126, BODY_Y + 6, 34, 14),
        "IN",
        UiTextStyle::Caption,
        UiTextAlign::Center,
        TEXT_SECONDARY,
    );
    let meter_track = RectI16::new(136, BODY_Y + 24, 14, 308);
    b.fill_rounded(meter_track, 2, BG_GRAPH);
    b.stroke_rounded(meter_track, 2, 1, BORDER_HAIRLINE);
    let in_lvl = if we.recording {
        telemetry.fx_visual.input_level.clamp(0.0, 1.0).max(0.08)
    } else {
        (f32::from(telemetry.master_vu) / 100.0).clamp(0.0, 1.0) * 0.35
    };
    let seg_h: i16 = 6;
    let seg_gap: i16 = 2;
    let seg_count: i16 = 38;
    let active_segs = (in_lvl * seg_count as f32).round() as i16;
    for i in 0..seg_count {
        let sy = meter_track.bottom() as i16 - 4 - (i + 1) * (seg_h + seg_gap) + seg_gap;
        let on = i < active_segs;
        let color = if i >= 32 {
            ACCENT_RED
        } else if i >= 24 {
            ACCENT_AMBER
        } else {
            ACCENT_GREEN
        };
        b.fill_rounded(
            RectI16::new(meter_track.x + 2, sy, 10, seg_h as u16),
            1,
            if on { color } else { SURFACE_2 },
        );
    }
    let thr_norm = ((ui.wave_threshold_db as f32 + 60.0) / 60.0).clamp(0.0, 1.0);
    let thr_y =
        meter_track.bottom() as i16 - 4 - (thr_norm * (meter_track.h as f32 - 8.0)).round() as i16;
    b.fill(RectI16::new(meter_track.x - 2, thr_y, 18, 2), ACCENT_AMBER);
    b.styled_text(
        RectI16::new(126, BODY_Y + 340, 34, 14),
        if we.recording { "LIVE" } else { "IDLE" },
        UiTextStyle::Caption,
        UiTextAlign::Center,
        if we.recording { ACCENT_RED } else { TEXT_MUTED },
    );

    // Full-Height Waveform Canvas (x=166, y=52, w=628, h=274)
    let wave_box = RectI16::new(166, BODY_Y, 628, 274);
    b.fill_rounded(wave_box, 4, BG_GRAPH);
    b.stroke_rounded(wave_box, 4, 1, BORDER_HAIRLINE);

    // Top strip (y=54..94): live source readout left + AUTO TRIM / NORMALIZE / Z-CROSS
    // quick pills and LINE IN · L/R STEREO source badge right (all pills >= 44x40).
    b.styled_text(
        RectI16::new(wave_box.x + 10, wave_box.y + 12, 176, 16),
        format!(
            "R{:02}·T{:02} · {} FRAMES",
            we.source_rack.get() + 1,
            we.source_track.get() + 1,
            we.total_frames
        ),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    b.matte_button(
        RectI16::new(360, wave_box.y + 2, 84, 40),
        "AUTO TRIM",
        false,
        UiMsg::WaveEditTrim {
            start: total / 10,
            end: total.saturating_sub(total / 10),
        },
    );
    b.matte_button(
        RectI16::new(450, wave_box.y + 2, 84, 40),
        "NORMALIZE",
        we.normalized,
        UiMsg::WaveEditNormalize,
    );
    b.matte_button(
        RectI16::new(540, wave_box.y + 2, 84, 40),
        "Z-CROSS",
        ui.wave_zero_cross,
        UiMsg::WaveEditToggleZeroCross,
    );
    let badge = RectI16::new(630, wave_box.y + 6, 158, 20);
    b.fill_rounded(badge, 3, SURFACE_2);
    b.stroke_rounded(badge, 3, 1, BORDER_HAIRLINE);
    b.styled_text(
        badge,
        "LINE IN · L/R STEREO",
        UiTextStyle::Caption,
        UiTextAlign::Center,
        TEXT_SECONDARY,
    );

    let inner = RectI16::new(
        wave_box.x + 10,
        wave_box.y + 44,
        wave_box.w - 20,
        wave_box.h - 68,
    );
    let mid_y = inner.y + (inner.h as i16 / 2);
    b.fill(RectI16::new(inner.x, mid_y, inner.w, 1), GRID_ZERO);

    let peaks = if !we.waveform_peaks.is_empty() {
        &we.waveform_peaks
    } else {
        &snap.racks[we.source_rack.index()].tracks[we.source_track.index()].waveform_peaks
    };

    if !peaks.is_empty() {
        let zoomed_len = (peaks.len() / usize::from(ui.wave_zoom.max(1))).max(1);
        let slice_peaks = peaks[..zoomed_len].to_vec();
        b.waveform(inner, slice_peaks, WAVE_ROSE_FILL, WAVE_ROSE, GRID_ZERO);
    } else {
        b.styled_text(
            inner,
            format!(
                "BUFFER R{:02}·T{:02} ({} FRAMES) · TAP [REC] TO CAPTURE OR LOAD SAMPLE",
                we.source_rack.get() + 1,
                we.source_track.get() + 1,
                we.total_frames
            ),
            UiTextStyle::Body,
            UiTextAlign::Center,
            TEXT_MUTED,
        );
    }

    // Real Slice Markers (up to 64)
    for &marker in we.slice_markers.iter().take(64) {
        let norm = (marker as f32 / total as f32).clamp(0.0, 1.0);
        let mx = inner.x + (norm * f32::from(inner.w)).round() as i16;
        b.fill(
            RectI16::new(mx, inner.y, 1, inner.h),
            with_alpha(DSP_COPPER, 190),
        );
    }

    // Draggable S / L / E Handles (positions computed against actual waveform track_rect = `inner`)
    let s_norm = (we.trim_start as f32 / total as f32).clamp(0.0, 0.96);
    let e_norm = if we.trim_end > 0 {
        (we.trim_end as f32 / total as f32).clamp(s_norm + 0.02, 1.0)
    } else {
        1.0
    };
    let l_norm = (we.loop_start as f32 / total as f32).clamp(0.0, 1.0);
    let sx = inner.x + (s_norm * f32::from(inner.w)).round() as i16;
    let ex = inner.x + (e_norm * f32::from(inner.w)).round() as i16 - 2;
    let lx = inner.x + (l_norm * f32::from(inner.w)).round() as i16;

    b.fill(RectI16::new(sx, inner.y, 1, inner.h), ACCENT_GREEN);
    b.fill_rounded(RectI16::new(sx, inner.y + 2, 18, 16), 2, ACCENT_GREEN);
    b.styled_text(
        RectI16::new(sx, inner.y + 2, 18, 16),
        "S",
        UiTextStyle::Caption,
        UiTextAlign::Center,
        BG_CANVAS,
    );
    b.add_drag_target(
        RectI16::new(sx.saturating_sub(14), inner.y, 34, inner.h),
        DragKind::WaveStartHandle,
    );

    if we.loop_end > we.loop_start {
        b.fill(RectI16::new(lx, inner.y, 1, inner.h), ACCENT_BLUE);
        b.fill_rounded(
            RectI16::new(lx.saturating_sub(9), inner.y + 2, 18, 16),
            2,
            ACCENT_BLUE,
        );
        b.styled_text(
            RectI16::new(lx.saturating_sub(9), inner.y + 2, 18, 16),
            "L",
            UiTextStyle::Caption,
            UiTextAlign::Center,
            BG_CANVAS,
        );
        b.add_drag_target(
            RectI16::new(lx.saturating_sub(14), inner.y, 34, inner.h),
            DragKind::WaveLoopHandle,
        );
    }

    b.fill(RectI16::new(ex, inner.y, 1, inner.h), ACCENT_RED);
    b.fill_rounded(
        RectI16::new(ex.saturating_sub(16), inner.y + 2, 18, 16),
        2,
        ACCENT_RED,
    );
    b.styled_text(
        RectI16::new(ex.saturating_sub(16), inner.y + 2, 18, 16),
        "E",
        UiTextStyle::Caption,
        UiTextAlign::Center,
        BG_CANVAS,
    );
    b.add_drag_target(
        RectI16::new(ex.saturating_sub(20), inner.y, 34, inner.h),
        DragKind::WaveEndHandle,
    );

    let mut status = format!(
        "SLICES: {} · TRIM {}..{} · SCALE {}% · ZOOM {}x · MODE {}",
        we.slice_markers.len(),
        we.trim_start,
        we.trim_end,
        we.scale_pct,
        ui.wave_zoom,
        ui.wave_slice_mode.label(),
    );
    if we.normalized {
        status.push_str(" · [NORM]");
    }
    if we.reversed {
        status.push_str(" · [REV]");
    }
    b.styled_text(
        RectI16::new(wave_box.x + 10, wave_box.bottom() as i16 - 20, 608, 16),
        status,
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );

    // Compact Bottom Wave-Edit Tool Row (x=166, y=330, w=628, h=86)
    let tool = RectI16::new(166, BODY_Y + 260, 628, 86);
    b.fill_rounded(tool, 4, BG_PANEL);
    b.stroke_rounded(tool, 4, 1, BORDER_HAIRLINE);

    let trim_start = total / 10;
    let trim_end = total.saturating_sub(total / 10);
    let fade_len = we.active_frames().max(16) / 16;
    let y1 = BODY_Y + 260;
    let btn_h: u16 = 40;
    let gap: i16 = 4;
    let mut x = 172i16;
    let bw: u16 = 56;
    b.matte_button(
        RectI16::new(x, y1, bw, btn_h),
        "TRIM",
        false,
        UiMsg::WaveEditTrim {
            start: trim_start,
            end: trim_end,
        },
    );
    x += bw as i16 + gap;
    b.matte_button(
        RectI16::new(x, y1, bw, btn_h),
        "NORM",
        we.normalized,
        UiMsg::WaveEditNormalize,
    );
    x += bw as i16 + gap;
    b.matte_button(
        RectI16::new(x, y1, bw, btn_h),
        "FADE",
        false,
        UiMsg::WaveEditFade {
            fade_in_frames: fade_len,
            fade_out_frames: fade_len,
        },
    );
    x += bw as i16 + gap;
    b.matte_button(
        RectI16::new(x, y1, 48, btn_h),
        "REV",
        we.reversed,
        UiMsg::WaveEditReverse,
    );
    x += 48 + gap;
    b.matte_button(
        RectI16::new(x, y1, 68, btn_h),
        format!("SLICE ({})", ui.wave_slice_count),
        !we.slice_markers.is_empty(),
        UiMsg::WaveEditAutoSlice,
    );
    x += 68 + gap;
    b.matte_button(
        RectI16::new(x, y1, 40, btn_h),
        "Z -",
        false,
        UiMsg::WaveEditZoomStep(-1),
    );
    x += 40 + gap;
    b.matte_button(
        RectI16::new(x, y1, 40, btn_h),
        "Z +",
        false,
        UiMsg::WaveEditZoomStep(1),
    );
    x += 40 + gap;
    b.matte_button(
        RectI16::new(x, y1, 52, btn_h),
        format!("{}%", we.scale_pct),
        false,
        UiMsg::WaveEditScaleStep(25),
    );
    x += 52 + gap;
    b.matte_button(
        RectI16::new(x, y1, 40, btn_h),
        "S -",
        false,
        UiMsg::WaveEditScaleStep(-25),
    );
    x += 40 + gap + 2;
    b.matte_button(
        RectI16::new(x, y1, 76, btn_h),
        if we.resample_armed { "STOP ARM" } else { "ARM" },
        we.resample_armed,
        UiMsg::WaveEditToggleResample,
    );
    let _ = x;

    // Secondary compact controls + overview zoom bar.
    let y2 = BODY_Y + 308;
    b.matte_button(
        RectI16::new(172, y2, 52, 40),
        "CNT +",
        false,
        UiMsg::WaveEditSliceCountStep(1),
    );
    b.matte_button(
        RectI16::new(228, y2, 72, 40),
        match ui.wave_slice_mode {
            crate::msg::WaveSliceMode::Grid => "GRID",
            crate::msg::WaveSliceMode::Transient => "TRANS",
            crate::msg::WaveSliceMode::Manual => "MAN",
        },
        true,
        UiMsg::OpenSliceGridPopup,
    );
    b.matte_button(
        RectI16::new(304, y2, 72, 40),
        "SET SLICE",
        false,
        UiMsg::WaveEditAutoSlice,
    );
    b.matte_button(
        RectI16::new(380, y2, 68, 40),
        "BROWSER",
        false,
        UiMsg::OpenSampleBrowser,
    );
    b.matte_button(
        RectI16::new(452, y2, 56, 40),
        "TRACK",
        false,
        UiMsg::NavScreen(ScreenId::TrackView),
    );
    b.semantic_button(
        RectI16::new(512, y2, 62, 40),
        "STOP",
        we.recording,
        ACCENT_RED,
        UiMsg::WaveEditStopRecord,
    );

    let zoom_bar = RectI16::new(580, y2 + 14, 206, 10);
    b.fill_rounded(zoom_bar, 2, BG_GRAPH);
    b.stroke_rounded(zoom_bar, 2, 1, BORDER_HAIRLINE);
    let zoom_norm = ((ui.wave_zoom as f32 - 1.0) / 7.0).clamp(0.0, 1.0);
    let win_w = ((1.0 - zoom_norm * 0.75) * zoom_bar.w as f32).max(18.0) as u16;
    b.fill_rounded(
        RectI16::new(zoom_bar.x + 2, zoom_bar.y + 2, win_w.saturating_sub(4), 6),
        2,
        with_alpha(ACCENT_BLUE, 160),
    );
    b.styled_text(
        RectI16::new(580, y2 - 6, 206, 14),
        format!("ZOOM {}X", ui.wave_zoom),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_MUTED,
    );
}

// ===========================================================================
// 2. Song Arranger with Visual 4x4 Rack Mask & BPM Override (WF-14, INV-V3-11)
// ===========================================================================
pub(crate) fn render_arranger_body(
    b: &mut PlanBuilder,
    snap: &AppSnapshot,
    telemetry: &TelemetrySnapshot,
) {
    let arr = &snap.arranger;
    let active_idx = arr.active_section;

    // Compact Top Bar (x=6, y=52, w=788, h=44)
    let top = RectI16::new(6, BODY_Y, 788, 44);
    b.fill_rounded(top, 4, BG_PANEL);
    b.stroke_rounded(top, 4, 1, BORDER_HAIRLINE);

    b.semantic_button(
        RectI16::new(8, BODY_Y, 100, 40),
        if arr.playing_song {
            "SONG: ON"
        } else {
            "SONG: OFF"
        },
        arr.playing_song,
        ACCENT_GREEN,
        UiMsg::ArrangerTogglePlayingSong,
    );
    b.matte_button(
        RectI16::new(112, BODY_Y, 74, 40),
        "+ SECT",
        true,
        UiMsg::ArrangerAddSection,
    );
    b.matte_button(
        RectI16::new(190, BODY_Y, 62, 40),
        "DUP",
        false,
        UiMsg::ArrangerDuplicateSection(active_idx),
    );
    b.matte_button(
        RectI16::new(256, BODY_Y, 52, 40),
        "UP",
        false,
        UiMsg::ArrangerMoveSection {
            section: active_idx,
            delta: -1,
        },
    );
    b.matte_button(
        RectI16::new(312, BODY_Y, 52, 40),
        "DN",
        false,
        UiMsg::ArrangerMoveSection {
            section: active_idx,
            delta: 1,
        },
    );
    b.matte_button(
        RectI16::new(368, BODY_Y, 64, 40),
        "- BAR",
        false,
        UiMsg::ArrangerAdjustSectionBars {
            section: active_idx,
            delta: -1,
        },
    );
    b.matte_button(
        RectI16::new(436, BODY_Y, 64, 40),
        "+ BAR",
        false,
        UiMsg::ArrangerAdjustSectionBars {
            section: active_idx,
            delta: 1,
        },
    );
    b.matte_button(
        RectI16::new(504, BODY_Y, 68, 40),
        "BPM -",
        false,
        UiMsg::ArrangerAdjustTempoOverride {
            section: active_idx,
            delta_bpm: -2,
        },
    );
    b.matte_button(
        RectI16::new(576, BODY_Y, 68, 40),
        "BPM +",
        false,
        UiMsg::ArrangerAdjustTempoOverride {
            section: active_idx,
            delta_bpm: 2,
        },
    );
    b.matte_button(
        RectI16::new(648, BODY_Y, 66, 40),
        "DEL",
        false,
        UiMsg::ArrangerRemoveSection(active_idx),
    );
    b.styled_text(
        RectI16::new(718, BODY_Y + 10, 70, 18),
        format!("{} SEC", arr.sections.len()),
        UiTextStyle::Caption,
        UiTextAlign::Right,
        TEXT_SECONDARY,
    );

    // Full-Width Arrangement Table (x=6, y=96, w=500, h=316)
    let table = RectI16::new(6, BODY_Y + 44, 500, 316);
    b.fill_rounded(table, 4, BG_PANEL);
    b.stroke_rounded(table, 4, 1, BORDER_HAIRLINE);

    let header_y = table.y + 8;
    b.fill(
        RectI16::new(table.x + 6, header_y + 20, table.w - 12, 1),
        BORDER_HAIRLINE,
    );
    let cols: [(i16, u16, &str); 7] = [
        (12, 34, "NO"),
        (48, 44, "POS"),
        (94, 44, "LEN"),
        (140, 60, "RACK"),
        (202, 68, "PATT"),
        (272, 52, "REP"),
        (326, 170, "BPM / NAME"),
    ];
    for (x, w, lbl) in cols {
        b.styled_text(
            RectI16::new(x, header_y, w, 16),
            lbl,
            UiTextStyle::Caption,
            UiTextAlign::Left,
            TEXT_SECONDARY,
        );
    }

    if arr.sections.is_empty() {
        b.styled_text(
            RectI16::new(table.x + 12, table.y + 120, table.w - 24, 22),
            "NO SECTIONS YET · TAP [+ SECT]",
            UiTextStyle::Body,
            UiTextAlign::Center,
            TEXT_MUTED,
        );
    } else {
        let row_h: i16 = 32;
        let max_rows = ((table.h as i16 - 44) / row_h).max(1) as usize;
        let start = active_idx
            .saturating_sub(2)
            .min(arr.sections.len().saturating_sub(max_rows));
        for (slot, (idx, sec)) in arr
            .sections
            .iter()
            .enumerate()
            .skip(start)
            .take(max_rows)
            .enumerate()
        {
            let y = table.y + 32 + (slot as i16) * row_h;
            let row = RectI16::new(table.x + 6, y, table.w - 12, 30);
            let is_sel = idx == active_idx;
            let is_play = arr.playing_song && idx == active_idx;
            b.fill_rounded(
                row,
                3,
                if is_sel {
                    BG_CARD_SEL
                } else if slot % 2 == 0 {
                    SURFACE_2
                } else {
                    BG_PANEL
                },
            );
            b.stroke_rounded(
                row,
                3,
                1,
                if is_sel { ACCENT_BLUE } else { BORDER_HAIRLINE },
            );
            if is_play {
                b.fill_rounded(RectI16::new(row.x + 2, row.y + 5, 3, 20), 1, ACCENT_GREEN);
            }
            let pos = arr
                .sections
                .iter()
                .take(idx)
                .fold(1u16, |acc, s| acc.saturating_add(u16::from(s.bars.max(1))));
            let tempo_txt = match sec.tempo_override_x100 {
                Some(bpm_x) => format!("{} BPM", bpm_x / 100),
                None => "PROJ".to_owned(),
            };
            b.styled_text(
                RectI16::new(14, y + 7, 30, 16),
                format!("{:02}", idx + 1),
                UiTextStyle::Body,
                UiTextAlign::Left,
                if is_sel { TEXT_PRIMARY } else { TEXT_SECONDARY },
            );
            b.styled_text(
                RectI16::new(50, y + 7, 40, 16),
                format!("{pos}"),
                UiTextStyle::Body,
                UiTextAlign::Left,
                TEXT_PRIMARY,
            );
            b.styled_text(
                RectI16::new(96, y + 7, 40, 16),
                format!("{}B", sec.bars),
                UiTextStyle::Body,
                UiTextAlign::Left,
                TEXT_PRIMARY,
            );
            b.styled_text(
                RectI16::new(142, y + 7, 56, 16),
                format!("{}R", sec.enabled_rack_count()),
                UiTextStyle::Body,
                UiTextAlign::Left,
                TEXT_PRIMARY,
            );
            b.styled_text(
                RectI16::new(204, y + 7, 64, 16),
                format!(
                    "P{:02}-{:02}",
                    snap.focus.focused_rack.get() + 1,
                    sec.rack_pattern(snap.focus.focused_rack) + 1
                ),
                UiTextStyle::Body,
                UiTextAlign::Left,
                TEXT_SECONDARY,
            );
            b.styled_text(
                RectI16::new(274, y + 7, 48, 16),
                format!("x{}", sec.repeat_count.max(1)),
                UiTextStyle::Body,
                UiTextAlign::Left,
                TEXT_SECONDARY,
            );
            b.styled_text(
                RectI16::new(328, y + 7, 168, 16),
                format!("{} · {}", tempo_txt, sec.name),
                UiTextStyle::Body,
                UiTextAlign::Left,
                TEXT_PRIMARY,
            );
            b.add_compact_target(row, UiMsg::ArrangerSelectSection(idx));
        }
        let end_y = table.y + 32 + (arr.sections.len().min(max_rows) as i16) * row_h + 6;
        if end_y <= table.bottom() as i16 - 24 {
            b.styled_text(
                RectI16::new(table.x + 12, end_y, table.w - 24, 16),
                "END OF ARRANGEMENT",
                UiTextStyle::Caption,
                UiTextAlign::Center,
                TEXT_MUTED,
            );
        }
    }

    // Right Visual 4x4 Rack-Mask Inspector (x=512, y=96, w=248, h=316)
    let mask_box = RectI16::new(512, BODY_Y + 44, 248, 316);
    b.fill_rounded(mask_box, 4, BG_GRAPH);
    b.stroke_rounded(mask_box, 4, 1, BORDER_HAIRLINE);

    let header_txt = if let Some(sec) = arr.sections.get(active_idx) {
        let bpm_str = match sec.tempo_override_x100 {
            Some(v) => format!("BPM {:.1}", (v as f32) / 100.0),
            None => "BPM FOLLOW".to_owned(),
        };
        format!("RACK MASK · {} · {}B · {bpm_str}", sec.name, sec.bars)
    } else {
        "RACK MASK · TAP A RACK TO ADD SECTION".to_owned()
    };
    b.styled_text(
        RectI16::new(mask_box.x + 8, mask_box.y + 8, mask_box.w - 16, 16),
        header_txt,
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );

    let tile_w: u16 = 55;
    let tile_h: u16 = 60;
    let gap: i16 = 4;
    let grid_x = mask_box.x + 8;
    let grid_y = mask_box.y + 32;
    for row in 0..4usize {
        let hw_row = 3 - row;
        for col in 0..4usize {
            let r_idx = hw_row * 4 + col;
            let r_id = RackId::clamped(r_idx as u8);
            let rc = rack_color(r_idx);
            let enabled = arr
                .sections
                .get(active_idx)
                .is_some_and(|s| s.is_rack_enabled(r_id));
            let pat = arr
                .sections
                .get(active_idx)
                .map_or(0, |s| s.rack_pattern(r_id));
            let x = grid_x + (col as i16) * (tile_w as i16 + gap);
            let y = grid_y + (row as i16) * (tile_h as i16 + gap);
            let rect = RectI16::new(x, y, tile_w, tile_h);

            b.fill_rounded(rect, 3, if enabled { SURFACE_3 } else { SURFACE_2 });
            b.stroke_rounded(
                rect,
                3,
                1,
                if enabled {
                    ACCENT_BLUE
                } else {
                    BORDER_HAIRLINE
                },
            );
            b.fill_rounded(
                RectI16::new(x + 3, y + 3, tile_w - 6, 3),
                1,
                if enabled { rc } else { rack_color_dim(r_idx) },
            );
            b.styled_text(
                RectI16::new(x + 6, y + 10, tile_w - 12, 16),
                format!("R{:02}", r_idx + 1),
                UiTextStyle::BodyStrong,
                UiTextAlign::Left,
                if enabled { TEXT_PRIMARY } else { TEXT_MUTED },
            );
            b.styled_text(
                RectI16::new(x + 6, y + 34, tile_w - 12, 14),
                format!("PAT P{:02}", pat + 1),
                UiTextStyle::Caption,
                UiTextAlign::Left,
                if enabled { TEXT_SECONDARY } else { TEXT_MUTED },
            );
            let action = if snap.shift_held {
                UiMsg::ArrangerCycleRackPattern {
                    section: active_idx,
                    rack: r_id,
                }
            } else {
                UiMsg::ArrangerToggleRackMask {
                    section: active_idx,
                    rack: r_id,
                }
            };
            b.add_target(rect, action);
        }
    }
    b.styled_text(
        RectI16::new(
            mask_box.x + 8,
            mask_box.bottom() as i16 - 22,
            mask_box.w - 16,
            14,
        ),
        if snap.shift_held {
            "SHIFT+TAP TILE TO CYCLE PATTERN"
        } else {
            "TAP TILE TO TOGGLE RACK"
        },
        UiTextStyle::Caption,
        UiTextAlign::Center,
        TEXT_MUTED,
    );

    // Right-edge vertical MASTER stereo VU meter strip (x=766..794, y=96..412)
    // mirroring core-arranger.png — L/R segment bars + peak-hold ticks, pure display.
    let mst = RectI16::new(766, BODY_Y + 44, 28, 316);
    b.fill_rounded(mst, 4, BG_PANEL);
    b.stroke_rounded(mst, 4, 1, BORDER_HAIRLINE);
    b.styled_text(
        RectI16::new(766, mst.y + 6, 28, 14),
        "MST",
        UiTextStyle::Caption,
        UiTextAlign::Center,
        TEXT_SECONDARY,
    );
    let bar_y = mst.y + 24;
    let bar_h: u16 = 250;
    let l_track = RectI16::new(770, bar_y, 8, bar_h);
    let r_track = RectI16::new(782, bar_y, 8, bar_h);
    for track in [l_track, r_track] {
        b.fill_rounded(track, 2, BG_GRAPH);
        b.stroke_rounded(track, 2, 1, BORDER_HAIRLINE);
    }
    let seg_h: i16 = 5;
    let seg_step: i16 = 7;
    let seg_count: i16 = (bar_h as i16 - 4) / seg_step;
    let lvls = [
        (f32::from(telemetry.master_vu) / 100.0).clamp(0.0, 1.0),
        (f32::from(telemetry.master_vu_r) / 100.0).clamp(0.0, 1.0),
    ];
    for (ch, track) in [l_track, r_track].iter().enumerate() {
        let active = (lvls[ch] * seg_count as f32).round() as i16;
        for i in 0..seg_count {
            let sy = track.bottom() as i16 - 3 - (i + 1) * seg_step + 2;
            let color = if i >= seg_count - 4 {
                ACCENT_RED
            } else if i >= seg_count - 9 {
                ACCENT_AMBER
            } else {
                ACCENT_GREEN
            };
            b.fill_rounded(
                RectI16::new(track.x + 1, sy, 6, seg_h as u16),
                1,
                if i < active { color } else { SURFACE_2 },
            );
        }
    }
    let hold_norm = (f32::from(telemetry.master_peak_hold) / 100.0).clamp(0.0, 1.0);
    let hold_y = l_track.bottom() as i16 - 3 - (hold_norm * f32::from(bar_h - 6)).round() as i16;
    b.fill(RectI16::new(l_track.x - 1, hold_y, 10, 2), TEXT_PRIMARY);
    b.fill(RectI16::new(r_track.x - 1, hold_y, 10, 2), TEXT_PRIMARY);
    b.styled_text(
        RectI16::new(766, mst.bottom() as i16 - 22, 14, 14),
        "L",
        UiTextStyle::Caption,
        UiTextAlign::Center,
        TEXT_SECONDARY,
    );
    b.styled_text(
        RectI16::new(780, mst.bottom() as i16 - 22, 14, 14),
        "R",
        UiTextStyle::Caption,
        UiTextAlign::Center,
        TEXT_SECONDARY,
    );
}

// ===========================================================================
// 3. FX Buses (Send A, Send B, Master) + Prophet-6 AFS Panel (WF-16, ERR-11)
// ===========================================================================
pub(crate) fn render_fx_buses_body(
    b: &mut PlanBuilder,
    snap: &AppSnapshot,
    telemetry: &TelemetrySnapshot,
    ui: &UiState,
) {
    let r_id = snap.focus.focused_rack;
    let t_id = snap.focus.selected_track;
    let rack = &snap.racks[r_id.index()];

    // Compact BUSES (19) sub-tab bar (y = 52..92) mirroring core-buses-tracks.png
    let tab_bar = RectI16::new(0, BODY_Y, SCREEN_W, 40);
    b.fill(tab_bar, BG_PANEL);
    b.fill(RectI16::new(0, BODY_Y + 39, SCREEN_W, 1), BORDER_HAIRLINE);
    let tabs = [
        BusesTab::Tracks,
        BusesTab::Racks,
        BusesTab::GlobalBuses,
        BusesTab::Outputs,
    ];
    let labels = ["TRACKS", "RACKS 1-16", "GLOBAL BUSES", "OUTPUTS"];
    let tab_w: u16 = 128;
    for (idx, (tab, label)) in tabs.iter().zip(labels.iter()).enumerate() {
        let x = 4 + (idx as i16) * (tab_w as i16 + 4);
        let active = ui.buses_tab == *tab;
        b.matte_button(
            RectI16::new(x, BODY_Y, tab_w, 40),
            *label,
            active,
            UiMsg::SetBusesTab(*tab),
        );
    }

    // Active rack pill + chain counter on right of sub-tab bar
    let rack_pill = RectI16::new(536, BODY_Y + 4, 136, 32);
    b.fill_rounded(rack_pill, 3, SURFACE_2);
    b.stroke_rounded(rack_pill, 3, 1, BORDER_HAIRLINE);
    b.fill(
        RectI16::new(rack_pill.x + 1, rack_pill.y + 1, 3, rack_pill.h - 2),
        rack_color(r_id.index()),
    );
    b.styled_text(
        RectI16::new(rack_pill.x + 10, rack_pill.y + 8, rack_pill.w - 16, 16),
        rack_identity_label(r_id.get() + 1, rack.name.as_str()),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );

    let active_chains: usize = rack
        .tracks
        .iter()
        .flat_map(|t| t.fx_slots.iter())
        .filter(|s| !s.is_empty())
        .count();
    let chains_pill = RectI16::new(678, BODY_Y + 4, 118, 32);
    b.fill_rounded(chains_pill, 3, SURFACE_2);
    b.stroke_rounded(chains_pill, 3, 1, BORDER_HAIRLINE);
    b.styled_text(
        RectI16::new(chains_pill.x + 4, chains_pill.y + 8, chains_pill.w - 8, 16),
        format!("CHAINS {active_chains}/48"),
        UiTextStyle::Caption,
        UiTextAlign::Center,
        TEXT_SECONDARY,
    );

    match ui.buses_tab {
        BusesTab::Tracks => render_buses_tracks_matrix(b, snap, r_id, t_id),
        BusesTab::Racks => render_buses_racks_matrix(b, snap, r_id),
        BusesTab::GlobalBuses => render_buses_global_and_afs(b, snap, r_id, t_id),
        BusesTab::Outputs => render_buses_outputs(b, snap, telemetry, r_id, t_id),
    }
}

fn rack_identity_label(num: u8, name: &str) -> String {
    let prefix = format!("R{num:02}");
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case(&prefix) {
        return prefix;
    }
    if let Some(rest) = trimmed.strip_prefix(&prefix) {
        let rest = rest.trim_start_matches([' ', '·', '-']).trim();
        if rest.is_empty() {
            return prefix;
        }
        return format!("{prefix} · {rest}");
    }
    format!("{prefix} · {trimmed}")
}

fn render_buses_tracks_matrix(
    b: &mut PlanBuilder,
    snap: &AppSnapshot,
    r_id: RackId,
    selected_track: sp16_core::TrackId,
) {
    let rack = &snap.racks[r_id.index()];

    // Column headers (y = 94..108)
    let hdr_y = BODY_Y + 42;
    b.styled_text(
        RectI16::new(12, hdr_y, 130, 14),
        "TRACK",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    for (s_idx, lbl) in ["FX 1", "FX 2", "FX 3"].iter().enumerate() {
        let sx = 148 + (s_idx as i16) * 214;
        b.styled_text(
            RectI16::new(sx, hdr_y, 210, 14),
            *lbl,
            UiTextStyle::Caption,
            UiTextAlign::Center,
            TEXT_SECONDARY,
        );
    }

    // 16-row T01..T16 x FX1 | FX2 | FX3 matrix (y = 111..414, 16 rows x 18px + 1px gap = 303px)
    let start_y = BODY_Y + 59;
    for (idx, trk) in rack.tracks.iter().enumerate() {
        let y = start_y + (idx as i16) * 19;
        let is_sel = idx == selected_track.index();
        let tid = sp16_core::TrackId::new(idx as u8).unwrap_or(selected_track);
        let accent = rack_color(idx);

        // Left track cell
        let trk_rect = RectI16::new(6, y, 136, 18);
        b.fill_rounded(trk_rect, 2, if is_sel { BG_CARD_SEL } else { BG_PANEL });
        b.stroke_rounded(
            trk_rect,
            2,
            1,
            if is_sel { ACCENT_BLUE } else { BORDER_HAIRLINE },
        );
        b.fill(RectI16::new(trk_rect.x + 1, trk_rect.y + 1, 3, 16), accent);
        let trk_prefix = format!("T{:02}", idx + 1);
        let trk_name = trk.name.trim();
        let trk_custom =
            !trk_name.eq_ignore_ascii_case(&trk_prefix) && trk_name != format!("{:02}", idx + 1);
        b.styled_text(
            RectI16::new(trk_rect.x + 8, trk_rect.y + 2, 28, 14),
            trk_prefix,
            UiTextStyle::Caption,
            UiTextAlign::Left,
            if is_sel { ACCENT_BLUE } else { TEXT_PRIMARY },
        );
        if trk_custom {
            b.styled_text(
                RectI16::new(trk_rect.x + 36, trk_rect.y + 2, 96, 14),
                trk_name,
                UiTextStyle::Caption,
                UiTextAlign::Left,
                TEXT_SECONDARY,
            );
        }
        b.add_compact_target(trk_rect, UiMsg::SelectTrack(tid));

        // 3 FX slot cells
        for (s_idx, slot) in trk.fx_slots.iter().enumerate() {
            let sx = 148 + (s_idx as i16) * 214;
            let cell = RectI16::new(sx, y, 210, 18);
            let occupied = !slot.is_empty();
            let active_slot = is_sel && usize::from(trk.selected_fx_slot) == s_idx;
            b.fill_rounded(cell, 2, if occupied { SURFACE_2 } else { BG_CANVAS });
            b.stroke_rounded(
                cell,
                2,
                1,
                if active_slot {
                    ACCENT_BLUE
                } else {
                    BORDER_HAIRLINE
                },
            );

            if occupied {
                let lbl = fx_slot_label(snap, slot);
                b.styled_text(
                    RectI16::new(cell.x + 6, cell.y + 2, cell.w - 42, 14),
                    lbl,
                    UiTextStyle::Caption,
                    UiTextAlign::Left,
                    TEXT_PRIMARY,
                );
                let pill = RectI16::new(cell.x + cell.w as i16 - 32, cell.y + 2, 28, 14);
                let on = !slot.bypassed;
                b.fill_rounded(
                    pill,
                    2,
                    if on {
                        with_alpha(ACCENT_BLUE, 42)
                    } else {
                        SURFACE_3
                    },
                );
                b.stroke_rounded(pill, 2, 1, if on { ACCENT_BLUE } else { BORDER_HAIRLINE });
                b.styled_text(
                    pill,
                    if on { "ON" } else { "OFF" },
                    UiTextStyle::Caption,
                    UiTextAlign::Center,
                    if on { ACCENT_BLUE } else { TEXT_MUTED },
                );
            } else {
                b.styled_text(
                    cell,
                    "+",
                    UiTextStyle::Caption,
                    UiTextAlign::Center,
                    TEXT_MUTED,
                );
            }

            let target = FxSlotTarget::Track {
                rack: r_id,
                track: tid,
                slot: s_idx as u8,
            };
            b.add_compact_target(cell, UiMsg::OpenFxPicker(target));
        }
    }

    // Subtle right scrollbar track
    b.fill(RectI16::new(792, start_y, 2, 300), BORDER_HAIRLINE);
}

fn render_buses_racks_matrix(b: &mut PlanBuilder, snap: &AppSnapshot, focused_rack: RackId) {
    let hdr_y = BODY_Y + 42;
    b.styled_text(
        RectI16::new(12, hdr_y, 130, 14),
        "RACK",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    for (s_idx, lbl) in ["FX 1", "FX 2", "FX 3"].iter().enumerate() {
        let sx = 148 + (s_idx as i16) * 214;
        b.styled_text(
            RectI16::new(sx, hdr_y, 210, 14),
            *lbl,
            UiTextStyle::Caption,
            UiTextAlign::Center,
            TEXT_SECONDARY,
        );
    }

    let start_y = BODY_Y + 59;
    for (idx, rack) in snap.racks.iter().enumerate() {
        let y = start_y + (idx as i16) * 19;
        let is_sel = idx == focused_rack.index();
        let rid = RackId::new(idx as u8).unwrap_or(focused_rack);
        let accent = rack_color(idx);

        let rack_rect = RectI16::new(6, y, 136, 18);
        b.fill_rounded(rack_rect, 2, if is_sel { BG_CARD_SEL } else { BG_PANEL });
        b.stroke_rounded(
            rack_rect,
            2,
            1,
            if is_sel { ACCENT_BLUE } else { BORDER_HAIRLINE },
        );
        b.fill(
            RectI16::new(rack_rect.x + 1, rack_rect.y + 1, 3, 16),
            accent,
        );
        let rack_prefix = format!("R{:02}", idx + 1);
        let rack_name = rack.name.trim();
        let rack_custom =
            !rack_name.eq_ignore_ascii_case(&rack_prefix) && rack_name != format!("{:02}", idx + 1);
        b.styled_text(
            RectI16::new(rack_rect.x + 8, rack_rect.y + 2, 28, 14),
            rack_prefix,
            UiTextStyle::Caption,
            UiTextAlign::Left,
            if is_sel { ACCENT_BLUE } else { TEXT_PRIMARY },
        );
        if rack_custom {
            b.styled_text(
                RectI16::new(rack_rect.x + 36, rack_rect.y + 2, 96, 14),
                rack_name,
                UiTextStyle::Caption,
                UiTextAlign::Left,
                TEXT_SECONDARY,
            );
        }
        b.add_compact_target(rack_rect, UiMsg::SelectMiniRack(rid));

        for (s_idx, slot) in rack.fx_slots.iter().enumerate() {
            let sx = 148 + (s_idx as i16) * 214;
            let cell = RectI16::new(sx, y, 210, 18);
            let occupied = !slot.is_empty();
            b.fill_rounded(cell, 2, if occupied { SURFACE_2 } else { BG_CANVAS });
            b.stroke_rounded(cell, 2, 1, BORDER_HAIRLINE);

            if occupied {
                let lbl = fx_slot_label(snap, slot);
                b.styled_text(
                    RectI16::new(cell.x + 6, cell.y + 2, cell.w - 42, 14),
                    lbl,
                    UiTextStyle::Caption,
                    UiTextAlign::Left,
                    TEXT_PRIMARY,
                );
                let pill = RectI16::new(cell.x + cell.w as i16 - 32, cell.y + 2, 28, 14);
                let on = !slot.bypassed;
                b.fill_rounded(
                    pill,
                    2,
                    if on {
                        with_alpha(ACCENT_BLUE, 42)
                    } else {
                        SURFACE_3
                    },
                );
                b.stroke_rounded(pill, 2, 1, if on { ACCENT_BLUE } else { BORDER_HAIRLINE });
                b.styled_text(
                    pill,
                    if on { "ON" } else { "OFF" },
                    UiTextStyle::Caption,
                    UiTextAlign::Center,
                    if on { ACCENT_BLUE } else { TEXT_MUTED },
                );
            } else {
                b.styled_text(
                    cell,
                    "+",
                    UiTextStyle::Caption,
                    UiTextAlign::Center,
                    TEXT_MUTED,
                );
            }

            let target = FxSlotTarget::Rack {
                rack: rid,
                slot: s_idx as u8,
            };
            b.add_compact_target(cell, UiMsg::OpenFxPicker(target));
        }
    }

    b.fill(RectI16::new(792, start_y, 2, 300), BORDER_HAIRLINE);
}

fn render_buses_global_and_afs(
    b: &mut PlanBuilder,
    snap: &AppSnapshot,
    r_id: RackId,
    t_id: sp16_core::TrackId,
) {
    let buses = &snap.global_buses;

    // Top 3 Bus Rows: SEND A (3 slots), SEND B (3 slots), MASTER (4 slots)
    let rows: [(&str, &[sp16_model::FxSlotState], u8); 3] = [
        ("SEND A", &buses.send_a_fx, 0),
        ("SEND B", &buses.send_b_fx, 1),
        ("MASTER", &buses.master_fx, 2),
    ];

    for (row_idx, (name, slots, kind)) in rows.iter().enumerate() {
        let y = BODY_Y + 46 + (row_idx as i16) * 54;
        let row_rect = RectI16::new(4, y, 792, 50);
        b.fill_rounded(row_rect, 4, BG_PANEL);
        b.stroke_rounded(row_rect, 4, 1, BORDER_HAIRLINE);
        b.styled_text(
            RectI16::new(14, y + 15, 86, 20),
            *name,
            UiTextStyle::BodyStrong,
            UiTextAlign::Left,
            TEXT_PRIMARY,
        );

        let slot_w: u16 = if slots.len() == 4 { 166 } else { 222 };
        for (s_idx, slot) in slots.iter().enumerate() {
            let sx = 108 + (s_idx as i16) * (slot_w as i16 + 6);
            let target = match *kind {
                0 => FxSlotTarget::SendA { slot: s_idx as u8 },
                1 => FxSlotTarget::SendB { slot: s_idx as u8 },
                _ => FxSlotTarget::Master { slot: s_idx as u8 },
            };
            let lbl = fx_slot_label(snap, slot);
            b.matte_button(
                RectI16::new(sx, y + 4, slot_w, 42),
                format!("FX{}: {lbl}", s_idx + 1),
                !slot.is_empty(),
                UiMsg::OpenFxPicker(target),
            );
        }
    }

    // Bottom Half: Prophet-6 Analog Filter System Exclusive Arbitration + Warm Copper Curve
    let p6 = &snap.prophet6;
    let p6_box = RectI16::new(4, BODY_Y + 212, 792, 148);
    b.fill_rounded(p6_box, 4, BG_PANEL);
    b.stroke_rounded(
        p6_box,
        4,
        1,
        if p6.owner.is_claimed() && !p6.bypassed {
            DSP_COPPER
        } else {
            BORDER_HAIRLINE
        },
    );

    let owner_txt = match p6.owner {
        Prophet6Owner::None => "AFS: NONE".to_owned(),
        Prophet6Owner::Master => "AFS: MASTER".to_owned(),
        Prophet6Owner::Rack(r) => format!("AFS: R{:02}", r.get() + 1),
        Prophet6Owner::Track(r, t) => format!("AFS: R{:02}·T{:02}", r.get() + 1, t.get() + 1),
    };
    b.styled_text(
        RectI16::new(14, p6_box.y + 8, 420, 18),
        format!("PROPHET-6 ANALOG FILTER · {owner_txt}"),
        UiTextStyle::BodyStrong,
        UiTextAlign::Left,
        DSP_COPPER,
    );
    b.styled_text(
        RectI16::new(p6_box.x + 320, p6_box.y + 9, 460, 16),
        "ANALOG FILTER · SAFE DIGITAL SEND",
        UiTextStyle::Caption,
        UiTextAlign::Right,
        TEXT_SECONDARY,
    );

    // Calm matte Claim / Bypass / Release buttons
    let btn_y = p6_box.y + 32;
    b.matte_button(
        RectI16::new(14, btn_y, 134, 42),
        "CLAIM MST",
        p6.owner == Prophet6Owner::Master,
        UiMsg::Prophet6Claim(Prophet6Owner::Master),
    );
    b.matte_button(
        RectI16::new(152, btn_y, 134, 42),
        format!("CLAIM R{:02}", r_id.get() + 1),
        p6.owner == Prophet6Owner::Rack(r_id),
        UiMsg::Prophet6Claim(Prophet6Owner::Rack(r_id)),
    );
    b.matte_button(
        RectI16::new(290, btn_y, 152, 42),
        format!("CLAIM R{:02}·T{:02}", r_id.get() + 1, t_id.get() + 1),
        p6.owner == Prophet6Owner::Track(r_id, t_id),
        UiMsg::Prophet6Claim(Prophet6Owner::Track(r_id, t_id)),
    );
    b.semantic_button(
        RectI16::new(446, btn_y, 130, 42),
        if p6.bypassed {
            "BYPASSED"
        } else {
            "AFS ACTIVE"
        },
        !p6.bypassed,
        ACCENT_GREEN,
        UiMsg::Prophet6ToggleBypass,
    );
    b.matte_button(
        RectI16::new(580, btn_y, 110, 42),
        "RELEASE",
        false,
        UiMsg::Prophet6Release,
    );

    // Prophet-6 Live Analog Filter Response Curve (deep #0E1116 + warm copper #E68A3E)
    let plot = RectI16::new(14, p6_box.y + 80, 772, 60);
    b.fill_rounded(plot, 3, BG_GRAPH);
    b.stroke_rounded(plot, 3, 1, GRID_LINE);
    let lp_u = p6.cutoff.clamp(0.12, 0.96);
    let hp_u = (p6.hpf * 0.45).clamp(0.0, 0.45);
    let reso = p6.resonance.clamp(0.0, 1.0);
    let base_y = plot.bottom() as i16 - 4;
    let pass_y = plot.y + 24;

    let mut pts: Vec<(i16, i16)> = Vec::with_capacity(48);
    for i in 0..48 {
        let u = (i as f32) / 47.0;
        let hp_att = if u < hp_u {
            ((hp_u - u) * 6.0).min(1.0)
        } else {
            0.0
        };
        let lp_att = if u > lp_u {
            ((u - lp_u) * 5.0).min(1.0)
        } else {
            0.0
        };
        let d = (u - lp_u) / 0.05;
        let bump = reso * 18.0 * (-0.5 * d * d).exp();
        let px = plot.x + 6 + (u * f32::from(plot.w - 12)).round() as i16;
        let py = (f32::from(pass_y) + (hp_att + lp_att).min(1.0) * f32::from(base_y - pass_y)
            - bump)
            .clamp(f32::from(plot.y + 4), f32::from(base_y))
            .round() as i16;
        pts.push((px, py));
    }
    b.polyline(plot, pts, 2, DSP_COPPER, Some(DSP_COPPER_FILL));
    let lp_hz = 20.0 * (1000.0_f32).powf(p6.cutoff.clamp(0.0, 1.0));
    b.styled_text(
        RectI16::new(plot.x + 10, plot.y + 4, 750, 14),
        format!(
            "LPF {} · RESO {}% · DRIVE {}% · HPF {} · K1..K4 CONTROL AFS DIRECTLY",
            format_freq_hz(lp_hz),
            (p6.resonance * 100.0).round() as u16,
            (p6.drive * 100.0).round() as u16,
            format_freq_hz(20.0 * (250.0_f32).powf(p6.hpf.clamp(0.0, 1.0)))
        ),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
}

fn render_buses_outputs(
    b: &mut PlanBuilder,
    snap: &AppSnapshot,
    telemetry: &TelemetrySnapshot,
    _r_id: RackId,
    _t_id: sp16_core::TrackId,
) {
    let toolbar_y = BODY_Y + 42;
    let pill_h: u16 = 26;
    b.fill_rounded(RectI16::new(14, toolbar_y, 126, pill_h), 4, SURFACE_1);
    b.stroke_rounded(
        RectI16::new(14, toolbar_y, 126, pill_h),
        4,
        1,
        BORDER_HAIRLINE,
    );
    b.styled_text(
        RectI16::new(14, toolbar_y, 126, pill_h),
        "ASSIGN: M+6CH",
        UiTextStyle::Caption,
        UiTextAlign::Center,
        TEXT_PRIMARY,
    );
    b.fill_rounded(RectI16::new(144, toolbar_y, 142, pill_h), 4, SURFACE_1);
    b.stroke_rounded(
        RectI16::new(144, toolbar_y, 142, pill_h),
        4,
        1,
        BORDER_HAIRLINE,
    );
    b.styled_text(
        RectI16::new(144, toolbar_y, 142, pill_h),
        "HP CUE: MASTER",
        UiTextStyle::Caption,
        UiTextAlign::Center,
        TEXT_PRIMARY,
    );

    let scopes = [
        ("RACKS", 292i16, true),
        ("TRACKS", 370i16, false),
        ("BUSES", 448i16, false),
    ];
    for (label, x, active) in scopes {
        let rect = RectI16::new(x, toolbar_y, 74, pill_h);
        b.fill_rounded(rect, 4, if active { ACCENT_BLUE } else { SURFACE_1 });
        b.stroke_rounded(
            rect,
            4,
            1,
            if active { ACCENT_BLUE } else { BORDER_HAIRLINE },
        );
        b.styled_text(
            rect,
            label,
            UiTextStyle::Caption,
            UiTextAlign::Center,
            if active { BG_CANVAS } else { TEXT_SECONDARY },
        );
    }

    let hdr_y = BODY_Y + 72;
    for (label, x) in [
        ("RACK", 14i16),
        ("LEVEL", 185i16),
        ("MST", 320i16),
        ("3-4", 455i16),
        ("5-6", 590i16),
        ("7-8", 725i16),
    ] {
        b.styled_text(
            RectI16::new(x, hdr_y, 80, 14),
            label,
            UiTextStyle::Caption,
            UiTextAlign::Left,
            TEXT_MUTED,
        );
    }

    let rack_names = [
        "KICK", "PERC", "BASS", "ACID", "PADS", "FX VOX", "R07", "R08", "R09", "R10", "R11", "R12",
        "R13", "R14", "R15", "R16",
    ];
    let focused = snap.focus.focused_rack;
    for (r, rack_name) in rack_names.iter().enumerate() {
        let y = BODY_Y + 88 + (r as i16) * 16;
        let row_h: u16 = 14;
        let is_focused = r == focused.index();
        let rid = RackId::new(r as u8).unwrap_or(focused);
        let color = rack_color(r);

        let rack_rect = RectI16::new(14, y, 124, row_h);
        b.fill_rounded(rack_rect, 2, SURFACE_1);
        b.stroke_rounded(
            rack_rect,
            2,
            1,
            if is_focused {
                ACCENT_BLUE
            } else {
                BORDER_HAIRLINE
            },
        );
        b.fill(
            RectI16::new(rack_rect.x + 1, rack_rect.y + 1, 3, row_h.saturating_sub(2)),
            color,
        );
        b.styled_text(
            RectI16::new(rack_rect.x + 8, rack_rect.y, 30, row_h),
            format!("R{:02}", r + 1),
            UiTextStyle::Caption,
            UiTextAlign::Left,
            if is_focused {
                ACCENT_BLUE
            } else {
                TEXT_PRIMARY
            },
        );
        b.styled_text(
            RectI16::new(rack_rect.x + 36, rack_rect.y, 84, row_h),
            *rack_name,
            UiTextStyle::Caption,
            UiTextAlign::Left,
            TEXT_SECONDARY,
        );
        b.add_compact_target(rack_rect, UiMsg::SelectMiniRack(rid));

        let meter = RectI16::new(142, y, 116, row_h);
        b.fill_rounded(meter, 2, SURFACE_1);
        b.stroke_rounded(meter, 2, 1, BORDER_HAIRLINE);
        let vu = telemetry.rack_vu.get(r).copied().unwrap_or(0).min(100);
        if vu > 0 {
            let fill_w = ((u32::from(meter.w.saturating_sub(2)) * u32::from(vu)) / 100) as u16;
            let fill_w = fill_w.max(1).min(meter.w.saturating_sub(2));
            let fill_color = if vu >= 85 { ACCENT_AMBER } else { ACCENT_GREEN };
            b.fill(
                RectI16::new(meter.x + 1, meter.y + 2, fill_w, meter.h.saturating_sub(4)),
                fill_color,
            );
        }

        let route_cols = [
            ("MST", 264i16),
            ("3-4", 394i16),
            ("5-6", 524i16),
            ("7-8", 654i16),
        ];
        for (label, x) in route_cols {
            let cell = RectI16::new(x, y, 126, row_h);
            let active = label == "MST";
            b.fill_rounded(cell, 2, if active { ACCENT_BLUE } else { SURFACE_1 });
            b.stroke_rounded(
                cell,
                2,
                1,
                if active { ACCENT_BLUE } else { BORDER_HAIRLINE },
            );
            b.styled_text(
                cell,
                label,
                UiTextStyle::Caption,
                UiTextAlign::Center,
                if active { BG_CANVAS } else { TEXT_MUTED },
            );
            b.add_compact_target(cell, UiMsg::SelectMiniRack(rid));
        }
    }
}

// ===========================================================================
// 4. Touch Strip / Live Performance Screen (AD7147 — 5 Modes + 8 Targets + Hold)
// ===========================================================================
pub(crate) fn render_touch_strip_body(b: &mut PlanBuilder, snap: &AppSnapshot, ui: &UiState) {
    let ts = &snap.touch_strip;

    // Calm matte top 5 Mode Pills + HOLD + PARAM + PERFORM
    b.fill(RectI16::new(0, BODY_Y, SCREEN_W, 44), BG_PANEL);
    b.fill(RectI16::new(0, BODY_Y + 43, SCREEN_W, 1), BORDER_HAIRLINE);

    for (idx, mode) in TouchStripMode::ALL.iter().enumerate() {
        b.matte_button(
            RectI16::new(4 + (idx as i16) * 88, BODY_Y + 2, 84, 40),
            mode.label(),
            ts.mode == *mode,
            UiMsg::SetTouchStripMode(*mode),
        );
    }
    b.semantic_button(
        RectI16::new(444, BODY_Y + 2, 104, 40),
        if ts.hold { "HOLD: ON" } else { "HOLD: OFF" },
        ts.hold,
        ACCENT_AMBER,
        UiMsg::ToggleTouchStripHold,
    );
    b.matte_button(
        RectI16::new(552, BODY_Y + 2, 80, 40),
        "PARAM",
        ui.strip_param_popup_open,
        UiMsg::OpenStripParamPopup,
    );
    b.icon_button(
        RectI16::new(636, BODY_Y + 2, 160, 40),
        UiIcon::Home,
        "PERFORM",
        false,
        ACCENT_BLUE,
        UiMsg::NavScreen(ScreenId::Home),
    );

    // Sleek Touch-Draggable Finger Preview Ribbon (y = 104..186, h = 82 px)
    let ribbon = RectI16::new(12, BODY_Y + 52, 776, 82);
    b.fill_rounded(ribbon, 4, BG_GRAPH);
    b.stroke_rounded(ribbon, 4, 1, ACCENT_BLUE);
    let pos = ts.position.clamp(0.0, 1.0);
    let fill_w = (pos * f32::from(ribbon.w - 16)).round() as u16;
    if fill_w > 0 {
        b.fill_rounded(
            RectI16::new(ribbon.x + 8, ribbon.y + 30, fill_w, 28),
            3,
            BG_CARD_SEL,
        );
    }
    let center_x = ribbon.x + (ribbon.w as i16 / 2);
    b.fill(RectI16::new(center_x, ribbon.y + 22, 1, 44), GRID_ZERO);
    let thumb_x = (ribbon.x + 8 + fill_w as i16).clamp(ribbon.x + 12, ribbon.right() as i16 - 12);
    b.fill_rounded(
        RectI16::new(thumb_x - 6, ribbon.y + 22, 12, 44),
        3,
        ACCENT_BLUE,
    );

    b.styled_text(
        RectI16::new(ribbon.x + 12, ribbon.y + 5, 752, 16),
        format!(
            "TOUCH STRIP · {} · POS {}% · {} · DRAG RIBBON LIVE",
            ts.mode.label(),
            (pos * 100.0).round() as u16,
            if ts.hold { "HOLD LOCKED" } else { "MOMENTARY" }
        ),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    b.add_drag_target(ribbon, DragKind::TouchStripBar);

    // 8 Assignable User Targets Grid (2 rows x 4 cols, y = 196..348)
    b.styled_text(
        RectI16::new(14, BODY_Y + 142, 420, 16),
        "8 ASSIGNABLE USER TARGETS · TAP TO CYCLE DEST",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    for (idx, tgt) in ts.user_targets.iter().enumerate() {
        let col = idx % 4;
        let row = idx / 4;
        let x = 12 + (col as i16) * 196;
        let y = BODY_Y + 162 + (row as i16) * 66;
        let rect = RectI16::new(x, y, 188, 60);
        b.studio_card(
            rect,
            tgt.enabled,
            if tgt.enabled {
                ACCENT_BLUE
            } else {
                BORDER_HAIRLINE
            },
        );
        b.styled_text(
            RectI16::new(x + 10, y + 8, 168, 18),
            format!(
                "U{} · R{:02}·T{:02} · {}",
                idx + 1,
                tgt.rack.get() + 1,
                tgt.track.get() + 1,
                if tgt.enabled { "ON" } else { "OFF" }
            ),
            UiTextStyle::Badge,
            UiTextAlign::Left,
            if tgt.enabled {
                TEXT_PRIMARY
            } else {
                TEXT_MUTED
            },
        );
        b.styled_text(
            RectI16::new(x + 10, y + 32, 168, 18),
            format!(
                "{} ({}..{}%)",
                lfo_dest_label(tgt.dest),
                (tgt.min * 100.0).round() as u16,
                (tgt.max * 100.0).round() as u16
            ),
            UiTextStyle::Caption,
            UiTextAlign::Left,
            if tgt.enabled {
                TEXT_SECONDARY
            } else {
                TEXT_MUTED
            },
        );
        b.add_target(rect, UiMsg::CycleTouchStripTargetDest(idx as u8));
    }

    // Bottom Calm Matte Scale & Chord Row (y = 356..404)
    let sc = &snap.scale_chord;
    let y_sc = BODY_Y + 290;
    b.matte_button(
        RectI16::new(12, y_sc, 160, 48),
        if sc.enabled {
            "SCALE MODE: ON"
        } else {
            "SCALE MODE: OFF"
        },
        sc.enabled,
        UiMsg::ToggleScaleChordEnabled,
    );
    b.matte_button(
        RectI16::new(178, y_sc, 210, 48),
        format!("SCALE: {}", sc.scale.label()),
        false,
        UiMsg::OpenScalePopup,
    );
    b.matte_button(
        RectI16::new(394, y_sc, 194, 48),
        format!("CHORD: {}", sc.chord_mode.label()),
        sc.chord_mode != sp16_model::ChordMode::Off,
        UiMsg::CycleChordMode,
    );
    b.matte_button(
        RectI16::new(594, y_sc, 94, 48),
        "ROOT -",
        false,
        UiMsg::AdjustScaleRoot(-1),
    );
    b.matte_button(
        RectI16::new(694, y_sc, 94, 48),
        "ROOT +",
        false,
        UiMsg::AdjustScaleRoot(1),
    );
}
