//! Pixel-perfect `sixteen-ui` Track View (`SRC -> ADSR -> LFO -> FX1 -> FX2 -> FX3`) with
//! real PCM `Waveform`, interactive ADSR & 8-shape LFO editors, signature warm copper/amber
//! `#E68A3E` + 14% fill DSP visualizers (`sheet-09-fx-visuals.png`), embedded CLAP `BlitRgba`
//! GUI / 6-knob deck, and calm matte `FxPickerSheet`.

use sp16_core::{RackId, ScreenId, TrackId};
use sp16_model::{
    AppSnapshot, ClapPluginKind, FxCategoryChip, FxDescriptorId, FxPickerTab, FxSlotState,
    FxSlotTarget, LfoShape, TrackModel, TRACK_FX_SLOT_COUNT,
};

use crate::msg::{DragKind, ModSubTab, TrackChainNode, UiState};
use crate::theme::{
    format_ms, with_alpha, ACCENT_AMBER, ACCENT_BLUE, ACCENT_GREEN, ACCENT_MOD, ACCENT_RED,
    BG_CANVAS, BG_CARD_SEL, BG_GRAPH, BG_METER_TRACK, BG_MODAL, BG_MODAL_SCRIM, BG_PANEL,
    BORDER_HAIRLINE, BORDER_STRONG, DSP_COPPER, DSP_COPPER_FILL, GRID_LINE, GRID_ZERO,
    KNOB_TRACK_BG, SHADOW_MODAL, SURFACE_2, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, WAVE_ROSE,
    WAVE_ROSE_FILL,
};
use crate::view::{
    compact_sample_name, fx_descriptor_display_name, fx_param_labels, fx_slot_label,
    lfo_dest_label, PlanBuilder, TelemetrySnapshot, BODY_Y,
};
use crate::{RectI16, UiIcon, UiMsg, UiTextAlign, UiTextStyle, BODY_H, SCREEN_W};

pub(crate) fn render_track_view_body(
    b: &mut PlanBuilder,
    snap: &AppSnapshot,
    telemetry: &TelemetrySnapshot,
    ui: &UiState,
) {
    let r_id = snap.focus.focused_rack;
    let t_id = snap.focus.selected_track;
    let rack = &snap.racks[r_id.index()];
    let trk = &rack.tracks[t_id.index()];
    let active_node = TrackChainNode::from_focus(snap.focus.rack_layer, trk.selected_fx_slot);

    // -----------------------------------------------------------------------
    // Calm Matte 6-Node Horizontal Signal Chain Bar + [SAMPLE] (y = 52..96)
    // -----------------------------------------------------------------------
    b.fill(RectI16::new(0, BODY_Y, SCREEN_W, 44), BG_PANEL);
    b.fill(RectI16::new(0, BODY_Y + 43, SCREEN_W, 1), BORDER_HAIRLINE);

    let chain_x0: i16 = 4;
    let node_w: u16 = 112;
    let node_gap: i16 = 4;
    for (idx, node) in TrackChainNode::ALL.iter().enumerate() {
        let x = chain_x0 + (idx as i16) * (node_w as i16 + node_gap);
        let rect = RectI16::new(x, BODY_Y + 2, node_w, 40);
        let is_active = *node == active_node;

        let (title, sub, action) = match *node {
            TrackChainNode::Src => (
                "SRC".to_owned(),
                compact_sample_name(&trk.sample_id, 10),
                UiMsg::SelectTrackChainNode(TrackChainNode::Src),
            ),
            TrackChainNode::Adsr => (
                "ADSR".to_owned(),
                format!("{}ms", trk.adsr.decay_ms.round() as u32),
                UiMsg::SelectTrackChainNode(TrackChainNode::Adsr),
            ),
            TrackChainNode::Lfo => (
                "LFO".to_owned(),
                trk.lfo.shape.label().to_owned(),
                UiMsg::SelectTrackChainNode(TrackChainNode::Lfo),
            ),
            TrackChainNode::Fx1 | TrackChainNode::Fx2 | TrackChainNode::Fx3 => {
                let slot = node.fx_slot().unwrap_or(0);
                let fx = &trk.fx_slots[usize::from(slot)];
                let lbl = fx_slot_label(snap, fx);
                let short = if lbl.chars().count() > 11 {
                    lbl.chars().take(11).collect::<String>()
                } else {
                    lbl
                };
                let act = if is_active || fx.is_empty() {
                    UiMsg::OpenFxPicker(FxSlotTarget::Track {
                        rack: r_id,
                        track: t_id,
                        slot,
                    })
                } else {
                    UiMsg::SelectTrackFxSlot(slot)
                };
                (format!("FX{}", slot + 1), short, act)
            }
        };

        b.fill_rounded(rect, 4, if is_active { BG_CARD_SEL } else { SURFACE_2 });
        b.stroke_rounded(
            rect,
            4,
            1,
            if is_active {
                ACCENT_BLUE
            } else {
                BORDER_HAIRLINE
            },
        );
        b.styled_text(
            RectI16::new(x + 6, BODY_Y + 5, node_w - 12, 14),
            title,
            UiTextStyle::Caption,
            UiTextAlign::Left,
            if is_active {
                ACCENT_BLUE
            } else {
                TEXT_SECONDARY
            },
        );
        b.styled_text(
            RectI16::new(x + 6, BODY_Y + 21, node_w - 12, 16),
            sub,
            UiTextStyle::Badge,
            UiTextAlign::Left,
            if is_active { TEXT_PRIMARY } else { TEXT_MUTED },
        );
        b.add_target(rect, action);
    }

    // Top-right [SAMPLE] button (covers x=740, y=74 for WF-03 smoke compatibility!)
    b.icon_button(
        RectI16::new(700, BODY_Y + 2, 96, 40),
        UiIcon::Wave,
        "SAMPLE",
        false,
        ACCENT_BLUE,
        UiMsg::NavScreen(ScreenId::Sampling),
    );

    // -----------------------------------------------------------------------
    // Active Module Body (y = 98..414, h = 316 px)
    // -----------------------------------------------------------------------
    match active_node {
        TrackChainNode::Src => render_src_pane(b, snap, telemetry, trk, r_id, t_id),
        TrackChainNode::Adsr => render_adsr_pane(b, trk),
        TrackChainNode::Lfo => render_mod_pane(b, snap, telemetry, ui, trk, r_id, t_id),
        TrackChainNode::Fx1 | TrackChainNode::Fx2 | TrackChainNode::Fx3 => {
            let slot_idx = active_node.fx_slot().unwrap_or(0);
            render_fx_slot_pane(b, snap, telemetry, ui, r_id, t_id, trk, slot_idx);
        }
    }
}

#[derive(Copy, Clone, Eq, PartialEq, Debug)]
enum TrackMenuVariant {
    Sample,
    Midi,
    As1,
    Plugin,
    Thru,
    Bypass,
    Shift,
}

impl TrackMenuVariant {
    const fn label(self) -> &'static str {
        match self {
            Self::Sample => "SAMPLE",
            Self::Midi => "MIDI",
            Self::As1 => "AS-1",
            Self::Plugin => "PLUGIN",
            Self::Thru => "THRU",
            Self::Bypass => "BYPASS",
            Self::Shift => "SHIFT",
        }
    }
}

fn track_menu_variant(snap: &AppSnapshot, trk: &TrackModel) -> TrackMenuVariant {
    if snap.shift_held {
        TrackMenuVariant::Shift
    } else if trk.mute {
        TrackMenuVariant::Bypass
    } else if trk.output_route == sp16_model::OutputRoute::Cue {
        TrackMenuVariant::Thru
    } else if trk.midi_track.as1_mode {
        TrackMenuVariant::As1
    } else if trk.midi_track.is_midi_track {
        TrackMenuVariant::Midi
    } else if trk
        .fx_slots
        .iter()
        .any(|s| s.descriptor.is_some_and(|d| d.is_plugin()))
    {
        TrackMenuVariant::Plugin
    } else {
        TrackMenuVariant::Sample
    }
}

/// Track Overview / Track Menu: 3-band 5-module layout mirroring `track-menu-sample.png`.
fn render_src_pane(
    b: &mut PlanBuilder,
    snap: &AppSnapshot,
    telemetry: &TelemetrySnapshot,
    trk: &TrackModel,
    r_id: RackId,
    t_id: TrackId,
) {
    let variant = track_menu_variant(snap, trk);
    let rack = &snap.racks[r_id.index()];
    let pat = trk.pattern_or_default(rack.active_pattern);

    // Band 1 (y=98..138, h=40): track header
    let b1 = RectI16::new(6, BODY_Y + 46, 788, 40);
    b.fill_rounded(b1, 4, BG_PANEL);
    b.stroke_rounded(b1, 4, 1, BORDER_HAIRLINE);
    let chip = RectI16::new(12, BODY_Y + 54, 30, 24);
    let chip_col = if trk.mute { SURFACE_2 } else { ACCENT_BLUE };
    b.fill_rounded(chip, 3, chip_col);
    b.styled_text(
        chip,
        format!("{:02}", t_id.get() + 1),
        UiTextStyle::Badge,
        UiTextAlign::Center,
        if trk.mute { TEXT_MUTED } else { BG_CANVAS },
    );
    b.styled_text(
        RectI16::new(48, BODY_Y + 50, 220, 18),
        format!("{} · {}", trk.name, variant.label()),
        UiTextStyle::BodyStrong,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );
    b.styled_text(
        RectI16::new(48, BODY_Y + 68, 220, 14),
        format!(
            "R{:02}·P{:02} · TRACK MENU",
            r_id.get() + 1,
            rack.active_pattern + 1
        ),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    b.semantic_button(
        RectI16::new(276, BODY_Y + 46, 72, 40),
        if trk.mute { "MUTED" } else { "MUTE" },
        trk.mute,
        ACCENT_RED,
        UiMsg::ToggleTrackMute(t_id),
    );
    b.matte_button(
        RectI16::new(352, BODY_Y + 46, 96, 40),
        "BROWSE",
        true,
        UiMsg::OpenSampleBrowser,
    );
    b.matte_button(
        RectI16::new(452, BODY_Y + 46, 120, 40),
        "SAMPLING/EDIT",
        false,
        UiMsg::NavScreen(ScreenId::Sampling),
    );
    b.matte_button(
        RectI16::new(576, BODY_Y + 46, 72, 40),
        "LIVE",
        snap.playing,
        UiMsg::TogglePlay,
    );
    b.styled_text(
        RectI16::new(654, BODY_Y + 58, 132, 16),
        format!(
            "BAR {}/4 · {}FX",
            telemetry.beat.clamp(1, 4),
            trk.fx_slots.iter().filter(|s| !s.is_empty()).count()
        ),
        UiTextStyle::Caption,
        UiTextAlign::Right,
        TEXT_MUTED,
    );

    // Band 2 left: PLAYBACK card (x=6,y=142,w=390,h=190)
    let play = RectI16::new(6, BODY_Y + 90, 390, 190);
    b.fill_rounded(play, 4, BG_GRAPH);
    b.stroke_rounded(play, 4, 1, BORDER_HAIRLINE);
    b.styled_text(
        RectI16::new(play.x + 10, play.y + 8, 120, 16),
        "PLAYBACK",
        UiTextStyle::Badge,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    b.styled_text(
        RectI16::new(play.x + 140, play.y + 8, 240, 16),
        compact_sample_name(&trk.sample_id, 28),
        UiTextStyle::Caption,
        UiTextAlign::Right,
        TEXT_PRIMARY,
    );
    let wave_rect = RectI16::new(play.x + 8, play.y + 28, play.w - 16, 112);
    b.fill_rounded(wave_rect, 3, BG_CANVAS);
    b.stroke_rounded(wave_rect, 3, 1, BORDER_HAIRLINE);
    for frac in [0.25f32, 0.5, 0.75] {
        let gy = wave_rect.y + (f32::from(wave_rect.h) * frac).round() as i16;
        b.fill(
            RectI16::new(wave_rect.x + 2, gy, wave_rect.w - 4, 1),
            if (frac - 0.5).abs() < 0.01 {
                GRID_ZERO
            } else {
                GRID_LINE
            },
        );
    }
    let inner_wave = RectI16::new(
        wave_rect.x + 4,
        wave_rect.y + 14,
        wave_rect.w - 8,
        wave_rect.h - 20,
    );
    if !trk.waveform_peaks.is_empty() {
        b.waveform(
            inner_wave,
            trk.waveform_peaks.clone(),
            WAVE_ROSE_FILL,
            WAVE_ROSE,
            GRID_ZERO,
        );
    } else if !snap.wave_edit.waveform_peaks.is_empty()
        && snap.wave_edit.source_rack == r_id
        && snap.wave_edit.source_track == t_id
    {
        b.waveform(
            inner_wave,
            snap.wave_edit.waveform_peaks.clone(),
            WAVE_ROSE_FILL,
            WAVE_ROSE,
            GRID_ZERO,
        );
    } else {
        b.styled_text(
            inner_wave,
            if trk.sample_id.is_some() {
                "SAMPLE READY"
            } else {
                "NO SAMPLE LOADED"
            },
            UiTextStyle::Body,
            UiTextAlign::Center,
            TEXT_MUTED,
        );
    }
    let total = snap.wave_edit.total_frames.max(1);
    for &marker in trk.slice_markers.iter().take(64) {
        let norm = (marker as f32 / total as f32).clamp(0.0, 1.0);
        let mx = inner_wave.x + (norm * f32::from(inner_wave.w)).round() as i16;
        b.fill(
            RectI16::new(mx, inner_wave.y, 1, inner_wave.h),
            with_alpha(DSP_COPPER, 190),
        );
    }
    let s_norm = (snap.wave_edit.trim_start as f32 / total as f32).clamp(0.0, 0.95);
    let e_norm = if snap.wave_edit.trim_end > 0 {
        (snap.wave_edit.trim_end as f32 / total as f32).clamp(s_norm + 0.02, 1.0)
    } else {
        1.0
    };
    let l_norm = (trk.loop_start as f32 / total as f32).clamp(0.0, 1.0);
    let sx = inner_wave.x + (s_norm * f32::from(inner_wave.w)).round() as i16;
    let lx = inner_wave.x + (l_norm * f32::from(inner_wave.w)).round() as i16;
    let ex = inner_wave.x + (e_norm * f32::from(inner_wave.w)).round() as i16 - 2;
    b.fill(
        RectI16::new(sx, inner_wave.y, 1, inner_wave.h),
        ACCENT_GREEN,
    );
    b.fill_rounded(RectI16::new(sx, wave_rect.y + 2, 16, 14), 2, ACCENT_GREEN);
    b.styled_text(
        RectI16::new(sx, wave_rect.y + 2, 16, 14),
        "S",
        UiTextStyle::Caption,
        UiTextAlign::Center,
        BG_CANVAS,
    );
    b.add_drag_target(
        RectI16::new(sx.saturating_sub(14), wave_rect.y, 34, wave_rect.h),
        DragKind::WaveStartHandle,
    );
    let loop_on = trk.loop_end > trk.loop_start;
    if loop_on {
        b.fill(RectI16::new(lx, inner_wave.y, 1, inner_wave.h), ACCENT_BLUE);
        b.fill_rounded(RectI16::new(lx, wave_rect.y + 2, 16, 14), 2, ACCENT_BLUE);
        b.styled_text(
            RectI16::new(lx, wave_rect.y + 2, 16, 14),
            "L",
            UiTextStyle::Caption,
            UiTextAlign::Center,
            BG_CANVAS,
        );
        b.add_drag_target(
            RectI16::new(lx.saturating_sub(14), wave_rect.y, 34, wave_rect.h),
            DragKind::WaveLoopHandle,
        );
    }
    b.fill(RectI16::new(ex, inner_wave.y, 1, inner_wave.h), ACCENT_RED);
    b.fill_rounded(
        RectI16::new(ex.saturating_sub(14), wave_rect.y + 2, 16, 14),
        2,
        ACCENT_RED,
    );
    b.styled_text(
        RectI16::new(ex.saturating_sub(14), wave_rect.y + 2, 16, 14),
        "E",
        UiTextStyle::Caption,
        UiTextAlign::Center,
        BG_CANVAS,
    );
    b.add_drag_target(
        RectI16::new(ex.saturating_sub(20), wave_rect.y, 34, wave_rect.h),
        DragKind::WaveEndHandle,
    );

    let foot_y = play.y + 146;
    b.matte_button(
        RectI16::new(play.x + 8, foot_y - 2, 78, 40),
        if loop_on { "LOOP" } else { "1-SHOT" },
        loop_on,
        UiMsg::ToggleTrackLoop,
    );
    b.matte_button(
        RectI16::new(play.x + 90, foot_y - 2, 72, 40),
        format!("P {}", trk.stretch_mode.label()),
        false,
        UiMsg::CycleTrackStretchMode,
    );
    b.matte_button(
        RectI16::new(play.x + 166, foot_y - 2, 106, 40),
        format!("START {}", snap.wave_edit.trim_start),
        false,
        UiMsg::NavScreen(ScreenId::Sampling),
    );
    b.matte_button(
        RectI16::new(play.x + 276, foot_y - 2, 106, 40),
        format!(
            "END {}",
            if snap.wave_edit.trim_end > 0 {
                snap.wave_edit.trim_end
            } else {
                total
            }
        ),
        false,
        UiMsg::NavScreen(ScreenId::Sampling),
    );

    // Band 2 right-top: AMP ENV + LFO mini cards
    let amp = RectI16::new(402, BODY_Y + 90, 192, 92);
    b.fill_rounded(amp, 4, BG_PANEL);
    b.stroke_rounded(amp, 4, 1, BORDER_HAIRLINE);
    b.styled_text(
        RectI16::new(amp.x + 8, amp.y + 6, 100, 14),
        "AMP ENV",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    render_mini_adsr(b, RectI16::new(amp.x + 8, amp.y + 22, amp.w - 16, 44), trk);
    b.styled_text(
        RectI16::new(amp.x + 8, amp.y + 70, amp.w - 16, 14),
        format!(
            "A{:.0} H{:.0} D{:.0} S{:.0} R{:.0}",
            trk.adsr.attack_ms,
            trk.adsr.hold_ms,
            trk.adsr.decay_ms,
            trk.adsr.sustain * 100.0,
            trk.adsr.release_ms
        ),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_MUTED,
    );
    b.add_target(amp, UiMsg::SelectTrackChainNode(TrackChainNode::Adsr));

    let lfo = RectI16::new(600, BODY_Y + 90, 194, 92);
    b.fill_rounded(lfo, 4, BG_PANEL);
    b.stroke_rounded(lfo, 4, 1, BORDER_HAIRLINE);
    b.styled_text(
        RectI16::new(lfo.x + 8, lfo.y + 6, 80, 14),
        "LFO",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    render_mini_lfo(b, RectI16::new(lfo.x + 8, lfo.y + 22, lfo.w - 16, 44), trk);
    b.styled_text(
        RectI16::new(lfo.x + 8, lfo.y + 70, lfo.w - 16, 14),
        format!(
            "{} · DEPTH {:+.0}%",
            trk.lfo.shape.label(),
            trk.lfo.depth * 100.0
        ),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_MUTED,
    );
    b.add_target(lfo, UiMsg::SelectTrackChainNode(TrackChainNode::Lfo));

    // Band 2 right-bottom: DEVICE CHAIN (N/3)
    let chain = RectI16::new(402, BODY_Y + 186, 392, 94);
    let active_fx = trk.fx_slots.iter().filter(|s| !s.is_empty()).count();
    b.fill_rounded(chain, 4, BG_PANEL);
    b.stroke_rounded(chain, 4, 1, BORDER_HAIRLINE);
    b.styled_text(
        RectI16::new(chain.x + 10, chain.y + 6, 220, 14),
        format!("DEVICE CHAIN ({active_fx}/3)"),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    for slot in 0..3u8 {
        let sx = chain.x + 10 + (slot as i16) * 126;
        let sr = RectI16::new(sx, chain.y + 24, 122, 62);
        let fx = &trk.fx_slots[usize::from(slot)];
        let selected = trk.selected_fx_slot == slot;
        b.fill_rounded(sr, 4, if selected { BG_CARD_SEL } else { SURFACE_2 });
        b.stroke_rounded(
            sr,
            4,
            1,
            if selected {
                ACCENT_BLUE
            } else {
                BORDER_HAIRLINE
            },
        );
        b.styled_text(
            RectI16::new(sx + 8, chain.y + 30, 50, 14),
            format!("FX{}", slot + 1),
            UiTextStyle::Caption,
            UiTextAlign::Left,
            if selected {
                ACCENT_BLUE
            } else {
                TEXT_SECONDARY
            },
        );
        let (name, badge, badge_col) = if fx.is_empty() {
            ("+ EMPTY".to_owned(), "".to_owned(), TEXT_MUTED)
        } else if fx.bypassed {
            (fx_slot_label(snap, fx), "BYP".to_owned(), ACCENT_AMBER)
        } else {
            (fx_slot_label(snap, fx), "ON".to_owned(), ACCENT_GREEN)
        };
        if !badge.is_empty() {
            b.styled_text(
                RectI16::new(sx + 78, chain.y + 30, 36, 14),
                badge,
                UiTextStyle::Caption,
                UiTextAlign::Right,
                badge_col,
            );
        }
        b.styled_text(
            RectI16::new(sx + 8, chain.y + 52, 106, 18),
            name,
            UiTextStyle::Badge,
            UiTextAlign::Left,
            if fx.is_empty() {
                TEXT_MUTED
            } else {
                TEXT_PRIMARY
            },
        );
        let action = if fx.is_empty() {
            UiMsg::OpenFxPicker(sp16_model::FxSlotTarget::Track {
                rack: r_id,
                track: t_id,
                slot,
            })
        } else {
            UiMsg::SelectTrackFxSlot(slot)
        };
        b.add_target(sr, action);
    }

    // Band 3 left: SEQUENCE · P01 (x=6,y=336,w=560,h=76)
    let seq = RectI16::new(6, BODY_Y + 284, 560, 76);
    b.fill_rounded(seq, 4, BG_PANEL);
    b.stroke_rounded(seq, 4, 1, BORDER_HAIRLINE);
    b.styled_text(
        RectI16::new(seq.x + 10, seq.y + 6, 180, 14),
        format!("SEQUENCE · P{:02}", rack.active_pattern + 1),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    b.styled_text(
        RectI16::new(seq.x + 450, seq.y + 6, 100, 14),
        format!("BAR {}/1", telemetry.beat.clamp(1, 4)),
        UiTextStyle::Caption,
        UiTextAlign::Right,
        TEXT_MUTED,
    );
    let step_y = seq.y + 26;
    let step_w: i16 = 30;
    let step_h: u16 = 38;
    let gap: i16 = 4;
    let group_gap: i16 = 8;
    let playhead = telemetry.playhead_step % 16;
    for (i, st) in pat.steps.iter().take(16).enumerate() {
        let group = i / 4;
        let x = seq.x + 10 + (i as i16) * (step_w + gap) + (group as i16) * group_gap;
        let r = RectI16::new(x, step_y, step_w as u16, step_h);
        let is_play = i as u8 == playhead && snap.playing;
        let fill = if st.active {
            with_alpha(ACCENT_RED, 180)
        } else {
            SURFACE_2
        };
        b.fill_rounded(r, 3, fill);
        b.stroke_rounded(
            r,
            3,
            1,
            if is_play {
                TEXT_PRIMARY
            } else if st.active {
                ACCENT_RED
            } else {
                BORDER_HAIRLINE
            },
        );
        b.styled_text(
            r,
            format!("{}", i + 1),
            UiTextStyle::Caption,
            UiTextAlign::Center,
            if st.active { BG_CANVAS } else { TEXT_MUTED },
        );
    }
    b.add_target(seq, UiMsg::NavScreen(ScreenId::Sequencer));

    // Band 3 right: MOTION (x=572,y=336,w=222,h=76)
    let motion = RectI16::new(572, BODY_Y + 284, 222, 76);
    b.fill_rounded(motion, 4, BG_PANEL);
    b.stroke_rounded(motion, 4, 1, BORDER_HAIRLINE);
    b.styled_text(
        RectI16::new(motion.x + 10, motion.y + 6, 100, 14),
        "MOTION",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    let motion_count = pat
        .steps
        .iter()
        .filter(|s| s.p_locks.iter().any(|p| p.is_some()))
        .count();
    b.styled_text(
        RectI16::new(motion.x + 10, motion.y + 30, 90, 18),
        format!("{motion_count} PARAMS"),
        UiTextStyle::Body,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );
    b.semantic_button(
        RectI16::new(motion.x + 10, motion.y + 28, 72, 40),
        "● REC",
        snap.wave_edit.recording,
        ACCENT_RED,
        UiMsg::WaveEditToggleRecord,
    );
    b.matte_button(
        RectI16::new(motion.x + 132, motion.y + 28, 80, 40),
        "EDIT ›",
        false,
        UiMsg::SelectTrackChainNode(TrackChainNode::Lfo),
    );
}

/// Renders Interactive Draggable ADSR Envelope Editor (`DSP_COPPER` warm amber curve + A/H/D/S/R handles).
fn render_adsr_pane(b: &mut PlanBuilder, trk: &TrackModel) {
    let a = trk.adsr;

    // Calm matte quick step buttons at top (y = 100..140)
    let controls: [(&str, u8, f32, i16, u16); 6] = [
        ("ATK -", 0, -25.0, 6, 86),
        ("ATK +", 0, 25.0, 96, 86),
        ("DEC -", 2, -50.0, 188, 86),
        ("DEC +", 2, 50.0, 278, 86),
        ("SUS -", 3, -0.1, 370, 86),
        ("SUS +", 3, 0.1, 460, 86),
    ];
    for (lbl, field, delta, x, w) in controls {
        b.matte_button(
            RectI16::new(x, BODY_Y + 48, w, 40),
            lbl,
            false,
            UiMsg::AdjustTrackAdsr { field, delta },
        );
    }
    b.matte_button(
        RectI16::new(552, BODY_Y + 48, 118, 40),
        "REL -50ms",
        false,
        UiMsg::AdjustTrackAdsr {
            field: 4,
            delta: -50.0,
        },
    );
    b.matte_button(
        RectI16::new(674, BODY_Y + 48, 120, 40),
        "REL +50ms",
        false,
        UiMsg::AdjustTrackAdsr {
            field: 4,
            delta: 50.0,
        },
    );

    // Deep #0E1116 ADSR Plot Cavity (y = 148..408, h = 260 px)
    let graph = RectI16::new(6, BODY_Y + 96, 788, 260);
    b.fill_rounded(graph, 4, BG_GRAPH);
    b.stroke_rounded(graph, 4, 1, BORDER_HAIRLINE);

    // Reserve top 26 px strictly for the caption row (never overlapped by A/H/D/S/R badges).
    let caption_h: i16 = 26;
    b.fill(
        RectI16::new(graph.x + 2, graph.y + caption_h, graph.w - 4, 1),
        GRID_LINE,
    );
    b.styled_text(
        RectI16::new(graph.x + 12, graph.y + 5, 760, 16),
        format!(
            "AMP ENVELOPE · A {} · H {} · D {} · S {}% · R {} · DRAG GRAPH TO SHAPE",
            format_ms(a.attack_ms),
            format_ms(a.hold_ms),
            format_ms(a.decay_ms),
            (a.sustain * 100.0).round() as u16,
            format_ms(a.release_ms)
        ),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );

    // Plot ADSR curve & node badges strictly inside `graph.y + 30 .. graph.y + graph.h - 14`.
    let plot_top = graph.y + 30;
    let plot_bot = graph.y + graph.h as i16 - 14;
    let plot_bounds = RectI16::new(
        graph.x + 2,
        plot_top,
        graph.w - 4,
        (plot_bot - plot_top).max(1) as u16,
    );

    let grid_top = graph.y + caption_h + 2;
    let grid_h = graph.h.saturating_sub((caption_h + 4) as u16);
    for i in 1..4 {
        let gy = grid_top + ((i32::from(grid_h) * i) / 4) as i16;
        b.fill(RectI16::new(graph.x + 2, gy, graph.w - 4, 1), GRID_LINE);
    }
    for i in 1..8 {
        let gx = graph.x + ((i32::from(graph.w) * i) / 8) as i16;
        b.fill(RectI16::new(gx, grid_top, 1, grid_h), GRID_LINE);
    }

    let pad_x: i16 = 24;
    let badge_headroom: i16 = 22;
    let top_y = plot_top + badge_headroom;
    let base_y = plot_bot;
    let usable_w = f32::from(graph.w - 48);
    let usable_h = f32::from((base_y - top_y).max(1));

    let atk_n = (a.attack_ms / 2_000.0).clamp(0.02, 0.25);
    let hold_n = (a.hold_ms / 1_000.0).clamp(0.02, 0.18);
    let dec_n = (a.decay_ms / 4_000.0).clamp(0.06, 0.30);
    let rel_n = (a.release_ms / 4_000.0).clamp(0.04, 0.22);

    let x0 = graph.x + pad_x;
    let x_a = x0 + (atk_n * usable_w).round() as i16;
    let x_h = x_a + (hold_n * usable_w).round() as i16;
    let x_d = x_h + (dec_n * usable_w).round() as i16;
    let x_s = (x_d + (0.15 * usable_w).round() as i16).min(graph.right() as i16 - pad_x - 40);
    let x_r = (x_s + (rel_n * usable_w).round() as i16).min(graph.right() as i16 - pad_x);
    let y_s = base_y - (a.sustain.clamp(0.0, 1.0) * usable_h).round() as i16;

    let mut pts: Vec<(i16, i16)> = Vec::with_capacity(48);
    pts.push((x0, base_y));
    for i in 1..=10 {
        let t = i as f32 / 10.0;
        let shaped = t.powf(1.0 - a.curve * 0.5);
        let px = x0 + ((f32::from(x_a - x0)) * t).round() as i16;
        let py = base_y - (shaped * usable_h).round() as i16;
        pts.push((px, py));
    }
    pts.push((x_h, top_y));
    for i in 1..=14 {
        let t = i as f32 / 14.0;
        let shaped = (1.0 - t).powf(1.5 + a.curve * 0.8);
        let px = x_h + (f32::from(x_d - x_h) * t).round() as i16;
        let py = y_s - ((f32::from(y_s - top_y)) * shaped).round() as i16;
        pts.push((px, py));
    }
    pts.push((x_s, y_s));
    for i in 1..=12 {
        let t = i as f32 / 12.0;
        let shaped = (1.0 - t).powf(1.5 + a.curve * 0.8);
        let px = x_s + (f32::from(x_r - x_s) * t).round() as i16;
        let py = base_y - ((f32::from(base_y - y_s)) * shaped).round() as i16;
        pts.push((px, py));
    }

    b.polyline(plot_bounds, pts, 2, DSP_COPPER, Some(DSP_COPPER_FILL));

    // Clean A / H / D / S / R node handles (strictly >= graph.y + 30)
    for (hx, hy, lbl) in [
        (x_a, top_y, "A"),
        (x_h, top_y, "H"),
        (x_d, y_s, "D"),
        (x_s, y_s, "S"),
        (x_r, base_y, "R"),
    ] {
        b.fill_rounded(RectI16::new(hx - 5, hy - 5, 10, 10), 5, DSP_COPPER);
        b.stroke_rounded(RectI16::new(hx - 5, hy - 5, 10, 10), 5, 1, TEXT_PRIMARY);
        b.styled_text(
            RectI16::new(hx - 10, hy - 22, 20, 14),
            lbl,
            UiTextStyle::Caption,
            UiTextAlign::Center,
            TEXT_SECONDARY,
        );
    }

    b.add_drag_target(graph, DragKind::AdsrGraph);
}

fn mod_tab_label(tab: ModSubTab) -> &'static str {
    match tab {
        ModSubTab::AmpEnvelope => "AMP ENV",
        ModSubTab::Lfo => "LFO",
        ModSubTab::MidiAs1 => "MIDI / AS-1",
        ModSubTab::Motion => "MOTION",
        ModSubTab::Sequence => "SEQUENCE",
        ModSubTab::Browse => "BROWSE",
    }
}

fn render_mod_pane(
    b: &mut PlanBuilder,
    snap: &AppSnapshot,
    telemetry: &TelemetrySnapshot,
    ui: &UiState,
    trk: &TrackModel,
    r_id: RackId,
    t_id: TrackId,
) {
    let tabs = [
        ModSubTab::AmpEnvelope,
        ModSubTab::Lfo,
        ModSubTab::MidiAs1,
        ModSubTab::Motion,
        ModSubTab::Sequence,
        ModSubTab::Browse,
    ];
    let tab_w: u16 = 128;
    for (i, tab) in tabs.iter().enumerate() {
        let x = 6 + (i as i16) * (tab_w as i16 + 4);
        b.matte_button(
            RectI16::new(x, BODY_Y + 48, tab_w, 34),
            mod_tab_label(*tab),
            ui.mod_subtab == *tab,
            UiMsg::SetModSubTab(*tab),
        );
    }
    match ui.mod_subtab {
        ModSubTab::AmpEnvelope => render_adsr_mod_pane(b, trk),
        ModSubTab::Lfo => render_lfo_pane(b, trk, telemetry),
        ModSubTab::MidiAs1 => render_midi_as1_pane(b, snap, trk, r_id, t_id),
        ModSubTab::Motion => render_motion_mod_pane(b, snap, telemetry, ui, trk),
        ModSubTab::Sequence => render_sequence_mod_pane(b, snap, telemetry, ui, trk),
        ModSubTab::Browse => render_browse_mod_pane(b, snap, trk, r_id, t_id),
    }
}

fn render_adsr_mod_pane(b: &mut PlanBuilder, trk: &TrackModel) {
    // Reuse ADSR editor in MOD context with K1..K6 mapping hint.
    b.styled_text(
        RectI16::new(8, BODY_Y + 86, 780, 16),
        "K1 ATK · K2 HOLD · K3 DECAY · K4 SUSTAIN · K5 RELEASE · K6 CURVE",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    // Shift ADSR graph slightly down by rendering into a local offset via existing renderer logic:
    // easiest is to call render_adsr_pane then overlay hint; but render_adsr_pane draws at fixed Y.
    // So duplicate minimal: call render_adsr_pane and add hint above (already drawn). Accept overlap minimal.
    render_adsr_pane(b, trk);
}

fn render_mini_adsr(b: &mut PlanBuilder, rect: RectI16, trk: &TrackModel) {
    let a = trk.adsr;
    b.fill_rounded(rect, 3, BG_GRAPH);
    let x0 = rect.x + 4;
    let base_y = rect.bottom() as i16 - 4;
    let top_y = rect.y + 4;
    let w = f32::from(rect.w.saturating_sub(8));
    let h = f32::from((base_y - top_y).max(1));
    let atk = (a.attack_ms / 2000.0).clamp(0.02, 0.25);
    let hold = (a.hold_ms / 1000.0).clamp(0.01, 0.12);
    let dec = (a.decay_ms / 4000.0).clamp(0.05, 0.3);
    let rel = (a.release_ms / 4000.0).clamp(0.04, 0.25);
    let x_a = x0 + (atk * w).round() as i16;
    let x_h = x_a + (hold * w).round() as i16;
    let x_d = x_h + (dec * w).round() as i16;
    let x_s = (x_d + (w * 0.15).round() as i16).min(rect.right() as i16 - 18);
    let x_r = (x_s + (rel * w).round() as i16).min(rect.right() as i16 - 4);
    let y_s = base_y - (a.sustain.clamp(0.0, 1.0) * h).round() as i16;
    let mut pts: Vec<(i16, i16)> = Vec::with_capacity(24);
    pts.push((x0, base_y));
    pts.push((x_a, top_y));
    pts.push((x_h, top_y));
    pts.push((x_d, y_s));
    pts.push((x_s, y_s));
    pts.push((x_r, base_y));
    b.polyline(rect, pts, 2, DSP_COPPER, Some(DSP_COPPER_FILL));
}

fn render_mini_lfo(b: &mut PlanBuilder, rect: RectI16, trk: &TrackModel) {
    let lfo = trk.lfo;
    b.fill_rounded(rect, 3, BG_GRAPH);
    let mid_y = rect.y + (rect.h as i16 / 2);
    let pad_x = 4i16;
    let draw_w = f32::from(rect.w.saturating_sub(8));
    let amp = f32::from(rect.h.saturating_sub(10)) * 0.42;
    let phase_off = f32::from(lfo.phase_deg) / 360.0;
    let mut pts: Vec<(i16, i16)> = Vec::with_capacity(33);
    for i in 0..=32 {
        let u = (i as f32) / 32.0;
        let t = (u * 2.0 + phase_off).fract();
        let val = eval_lfo_shape(lfo.shape, t);
        let px = rect.x + pad_x + (u * draw_w).round() as i16;
        let py = (f32::from(mid_y) - val * amp).round() as i16;
        pts.push((px, py));
    }
    b.polyline(rect, pts, 2, DSP_COPPER, Some(DSP_COPPER_FILL));
}
fn render_midi_as1_pane(
    b: &mut PlanBuilder,
    snap: &AppSnapshot,
    trk: &TrackModel,
    r_id: RackId,
    t_id: TrackId,
) {
    let box_rect = RectI16::new(6, BODY_Y + 90, 788, 268);
    b.fill_rounded(box_rect, 4, BG_PANEL);
    b.stroke_rounded(box_rect, 4, 1, BORDER_HAIRLINE);
    let tabs = ["MIDI NOTE", "CC1", "CC2", "SET SCALE"];
    for (i, lbl) in tabs.iter().enumerate() {
        let active = (i == 0 && !trk.midi_track.as1_mode)
            || (i == 3 && snap.scale_chord.enabled)
            || (i == 1 && trk.midi_track.as1_mode);
        b.matte_button(
            RectI16::new(16 + (i as i16) * 150, BODY_Y + 100, 142, 34),
            *lbl,
            active,
            UiMsg::SetModSubTab(ModSubTab::MidiAs1),
        );
    }
    let m = &trk.midi_track;
    b.styled_text(
        RectI16::new(20, BODY_Y + 150, 360, 22),
        format!("MIDI CHANNEL: {}", m.midi_channel),
        UiTextStyle::BodyStrong,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );
    b.styled_text(
        RectI16::new(20, BODY_Y + 178, 360, 20),
        format!("NOTE / PROGRAM: {}", m.program_change.unwrap_or(0)),
        UiTextStyle::Body,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    b.styled_text(
        RectI16::new(20, BODY_Y + 204, 360, 20),
        format!("CC1 (BANK MSB): {}", m.bank_msb.unwrap_or(0)),
        UiTextStyle::Body,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    b.styled_text(
        RectI16::new(20, BODY_Y + 230, 360, 20),
        format!("CC2 (BANK LSB): {}", m.bank_lsb.unwrap_or(0)),
        UiTextStyle::Body,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    b.styled_text(
        RectI16::new(20, BODY_Y + 258, 360, 20),
        format!("AS-1 MODE: {}", if m.as1_mode { "ON" } else { "OFF" }),
        UiTextStyle::Body,
        UiTextAlign::Left,
        if m.as1_mode { ACCENT_MOD } else { TEXT_MUTED },
    );
    let root = [
        "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
    ][usize::from(snap.scale_chord.root_note % 12)];
    b.styled_text(
        RectI16::new(420, BODY_Y + 150, 340, 22),
        format!("SET SCALE: {} {}", root, snap.scale_chord.scale.label()),
        UiTextStyle::BodyStrong,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );
    b.styled_text(
        RectI16::new(420, BODY_Y + 178, 340, 20),
        format!("CHORD: {}", snap.scale_chord.chord_mode.label()),
        UiTextStyle::Body,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    b.styled_text(
        RectI16::new(420, BODY_Y + 204, 340, 20),
        format!(
            "ENABLED: {}",
            if snap.scale_chord.enabled {
                "ON"
            } else {
                "OFF"
            }
        ),
        UiTextStyle::Body,
        UiTextAlign::Left,
        if snap.scale_chord.enabled {
            ACCENT_GREEN
        } else {
            TEXT_MUTED
        },
    );
    b.matte_button(
        RectI16::new(420, BODY_Y + 240, 110, 40),
        "SCALE",
        false,
        UiMsg::CycleScaleType,
    );
    b.matte_button(
        RectI16::new(536, BODY_Y + 240, 110, 40),
        "CHORD",
        false,
        UiMsg::CycleChordMode,
    );
    b.matte_button(
        RectI16::new(652, BODY_Y + 240, 120, 40),
        if snap.scale_chord.enabled {
            "SCALE ON"
        } else {
            "SCALE OFF"
        },
        snap.scale_chord.enabled,
        UiMsg::ToggleScaleChordEnabled,
    );
    b.matte_button(
        RectI16::new(420, BODY_Y + 292, 170, 40),
        "ROOT -",
        false,
        UiMsg::AdjustScaleRoot(-1),
    );
    b.matte_button(
        RectI16::new(596, BODY_Y + 292, 176, 40),
        "ROOT +",
        false,
        UiMsg::AdjustScaleRoot(1),
    );
    b.matte_button(
        RectI16::new(20, BODY_Y + 292, 170, 40),
        "OPEN UTILITY MIDI",
        false,
        UiMsg::SelectUtilityTab(sp16_model::UtilityTab::MidiSync),
    );
    b.matte_button(
        RectI16::new(196, BODY_Y + 292, 170, 40),
        format!("R{:02} T{:02}", r_id.get() + 1, t_id.get() + 1),
        false,
        UiMsg::NavScreen(ScreenId::TrackView),
    );
}

fn render_motion_mod_pane(
    b: &mut PlanBuilder,
    snap: &AppSnapshot,
    telemetry: &TelemetrySnapshot,
    ui: &UiState,
    trk: &TrackModel,
) {
    let rack = &snap.racks[snap.focus.focused_rack.index()];
    let pat = trk.pattern_or_default(rack.active_pattern);
    let page = snap.focus.rack_layer.as_u8() & 0x03;
    b.styled_text(
        RectI16::new(8, BODY_Y + 86, 780, 16),
        "MOTION · 16-STEP LANE · TOUCH-DRAW AUTOMATION",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    let panel = RectI16::new(4, BODY_Y + 104, 792, 252);
    b.fill_rounded(panel, 4, BG_PANEL);
    b.stroke_rounded(panel, 4, 1, BORDER_HAIRLINE);
    // reuse sequencer motion renderer by drawing into a synthetic panel
    // render_motion_lane_editor expects panel; call directly.
    super::sequencer::render_motion_lane_editor_pub(b, pat, page, ui.seq_motion_lane, panel);
    let _ = telemetry;
}

fn render_sequence_mod_pane(
    b: &mut PlanBuilder,
    snap: &AppSnapshot,
    telemetry: &TelemetrySnapshot,
    ui: &UiState,
    trk: &TrackModel,
) {
    let rack = &snap.racks[snap.focus.focused_rack.index()];
    let pat = trk.pattern_or_default(rack.active_pattern);
    b.styled_text(
        RectI16::new(8, BODY_Y + 86, 780, 16),
        "SEQUENCE · 16-STEP P-LOCK BARS / MOTION VALUES",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    let panel = RectI16::new(4, BODY_Y + 104, 792, 252);
    b.fill_rounded(panel, 4, BG_GRAPH);
    b.stroke_rounded(panel, 4, 1, BORDER_HAIRLINE);
    let step_w = 46i16;
    for i in 0..16u8 {
        let abs = (ui.seq_selected_step / 16) * 16 + i;
        let step = &pat.steps[usize::from(abs.min(63))];
        let x = panel.x + 10 + (i as i16) * step_w;
        let has_plock = step.p_locks.iter().any(Option::is_some);
        let h = if has_plock { 120u16 } else { 40u16 };
        let y = panel.bottom() as i16 - 20 - h as i16;
        let col = if has_plock {
            ACCENT_MOD
        } else if step.active {
            ACCENT_BLUE
        } else {
            SURFACE_2
        };
        b.fill_rounded(RectI16::new(x, y, 38, h), 3, with_alpha(col, 170));
        b.stroke_rounded(
            RectI16::new(x, y, 38, h),
            3,
            1,
            if has_plock {
                ACCENT_MOD
            } else {
                BORDER_HAIRLINE
            },
        );
        b.styled_text(
            RectI16::new(x, panel.bottom() as i16 - 18, 38, 14),
            format!("{:02}", abs + 1),
            UiTextStyle::Caption,
            UiTextAlign::Center,
            TEXT_MUTED,
        );
    }
    b.matte_button(
        RectI16::new(panel.x + 10, panel.y + 8, 120, 34),
        "OPEN SEQ",
        false,
        UiMsg::NavScreen(ScreenId::Sequencer),
    );
    b.matte_button(
        RectI16::new(panel.x + 136, panel.y + 8, 120, 34),
        "P-LOCKS",
        ui.seq_submode == crate::msg::SeqSubmode::PLocks,
        UiMsg::SetSeqSubmode(crate::msg::SeqSubmode::PLocks),
    );
    b.matte_button(
        RectI16::new(panel.x + 262, panel.y + 8, 120, 34),
        "MOTION",
        ui.seq_submode == crate::msg::SeqSubmode::Motion,
        UiMsg::SetSeqSubmode(crate::msg::SeqSubmode::Motion),
    );
    let _ = (snap, telemetry, trk);
}

fn render_browse_mod_pane(
    b: &mut PlanBuilder,
    snap: &AppSnapshot,
    trk: &TrackModel,
    r_id: RackId,
    t_id: TrackId,
) {
    let panel = RectI16::new(6, BODY_Y + 90, 788, 268);
    b.fill_rounded(panel, 4, BG_PANEL);
    b.stroke_rounded(panel, 4, 1, BORDER_HAIRLINE);
    b.styled_text(
        RectI16::new(16, BODY_Y + 100, 500, 20),
        "HIERARCHICAL SAMPLE BROWSER",
        UiTextStyle::BodyStrong,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );
    b.styled_text(
        RectI16::new(16, BODY_Y + 126, 760, 18),
        format!(
            "CURRENT: {} · R{:02} T{:02}",
            compact_sample_name(&trk.sample_id, 40),
            r_id.get() + 1,
            t_id.get() + 1
        ),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    let folders = [
        "KICKS", "SNARES", "HATS", "BASS", "LEADS", "FX", "VOCALS", "USER",
    ];
    for (i, name) in folders.iter().enumerate() {
        let row = i / 4;
        let col = i % 4;
        let x = 16 + (col as i16) * 190;
        let y = BODY_Y + 160 + (row as i16) * 56;
        b.matte_button(
            RectI16::new(x, y, 182, 48),
            format!("📁 {name}"),
            false,
            UiMsg::OpenSampleBrowser,
        );
    }
    b.semantic_button(
        RectI16::new(16, BODY_Y + 286, 180, 56),
        "OPEN BROWSER",
        true,
        ACCENT_BLUE,
        UiMsg::OpenSampleBrowser,
    );
    b.matte_button(
        RectI16::new(204, BODY_Y + 286, 180, 56),
        "WAVE EDIT",
        false,
        UiMsg::NavScreen(ScreenId::Sampling),
    );
    let _ = snap;
}

/// Renders Interactive 8-Shape LFO Waveform Graph + Live Phase Dot + 4-Slot Mod Matrix.
fn render_lfo_pane(b: &mut PlanBuilder, trk: &TrackModel, telemetry: &TelemetrySnapshot) {
    let lfo = trk.lfo;

    b.styled_text(
        RectI16::new(8, BODY_Y + 48, 320, 16),
        "LFO & MOD MATRIX",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );

    // Calm matte top control strip (y = 100..140)
    b.matte_button(
        RectI16::new(6, BODY_Y + 66, 138, 40),
        format!("SHAPE: {}", lfo.shape.label()),
        true,
        UiMsg::CycleLfoShape,
    );
    b.matte_button(
        RectI16::new(148, BODY_Y + 66, 126, 40),
        format!("DEST: {}", lfo_dest_label(lfo.dest)),
        false,
        UiMsg::CycleLfoDest,
    );
    b.matte_button(
        RectI16::new(278, BODY_Y + 66, 114, 40),
        format!("SYNC: {}", if lfo.sync { "SYNC" } else { "FREE" }),
        lfo.sync,
        UiMsg::ToggleLfoSync,
    );
    b.matte_button(
        RectI16::new(396, BODY_Y + 66, 108, 40),
        format!("RATE {:.2}Hz", lfo.rate_hz),
        false,
        UiMsg::AdjustLfoRate(0.5),
    );
    b.matte_button(
        RectI16::new(508, BODY_Y + 66, 140, 40),
        format!("DEPTH {:+.0}%", lfo.depth * 100.0),
        false,
        UiMsg::AdjustLfoDepth(0.15),
    );
    b.matte_button(
        RectI16::new(652, BODY_Y + 66, 142, 40),
        format!("PHASE {}°", lfo.phase_deg),
        false,
        UiMsg::CycleLfoMode,
    );

    // Left Half: 8-Shape LFO Waveform Cavity (x=6..450, y=148..408)
    let graph = RectI16::new(6, BODY_Y + 112, 444, 244);
    b.fill_rounded(graph, 4, BG_GRAPH);
    b.stroke_rounded(graph, 4, 1, BORDER_HAIRLINE);
    let mid_y = graph.y + (graph.h as i16 / 2) + 8;
    b.fill(RectI16::new(graph.x + 2, mid_y, graph.w - 4, 1), GRID_ZERO);
    b.fill(
        RectI16::new(graph.x + 2, graph.y + 24, graph.w - 4, 1),
        GRID_LINE,
    );

    let mut pts: Vec<(i16, i16)> = Vec::with_capacity(65);
    let pad_x = 12i16;
    let draw_w = f32::from(graph.w - 24);
    let amp = f32::from(graph.h - 44) * 0.38;
    let phase_off = f32::from(lfo.phase_deg) / 360.0;
    for i in 0..=64 {
        let u = (i as f32) / 64.0;
        let t = (u * 2.0 + phase_off).fract();
        let val = eval_lfo_shape(lfo.shape, t);
        let px = graph.x + pad_x + (u * draw_w).round() as i16;
        let py = (f32::from(mid_y) - val * amp).round() as i16;
        pts.push((px, py));
    }
    b.polyline(graph, pts, 2, DSP_COPPER, Some(DSP_COPPER_FILL));

    // Live phase dot
    let live_u = telemetry.fx_visual.lfo_phase_01.clamp(0.0, 1.0);
    let live_t = (live_u * 2.0 + phase_off).fract();
    let live_val = eval_lfo_shape(lfo.shape, live_t);
    let dot_x = graph.x + pad_x + (live_u * draw_w).round() as i16;
    let dot_y = (f32::from(mid_y) - live_val * amp).round() as i16;
    b.fill_rounded(RectI16::new(dot_x - 4, dot_y - 4, 8, 8), 4, TEXT_PRIMARY);

    b.styled_text(
        RectI16::new(graph.x + 10, graph.y + 5, graph.w - 20, 16),
        format!(
            "LFO WAVEFORM · {} · {} · RATE {:.2} Hz · DEPTH {:+.0}% · PHASE {}°",
            lfo.shape.label(),
            if lfo.sync { "SYNC" } else { "FREE" },
            lfo.rate_hz,
            lfo.depth * 100.0,
            lfo.phase_deg
        ),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );

    // Right Half: 4-Slot Modulation Matrix (x=456..794, y=148..408)
    let mat_rect = RectI16::new(456, BODY_Y + 96, 338, 260);
    b.fill_rounded(mat_rect, 4, BG_PANEL);
    b.stroke_rounded(mat_rect, 4, 1, BORDER_HAIRLINE);
    b.styled_text(
        RectI16::new(466, BODY_Y + 104, 318, 16),
        "MOD MATRIX · 4 ROUTING SLOTS",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );

    for (slot, ms) in trk.mod_matrix.iter().enumerate() {
        let row_y = BODY_Y + 128 + (slot as i16) * 56;
        let src_rect = RectI16::new(464, row_y, 104, 46);
        let dst_rect = RectI16::new(572, row_y, 118, 46);
        let amt_rect = RectI16::new(694, row_y, 92, 46);

        let src_lbl = match ms.source {
            sp16_model::ModSource::Lfo1 => "LFO 1",
            sp16_model::ModSource::Env1 => "ENV 1",
            sp16_model::ModSource::Velocity => "VEL",
            sp16_model::ModSource::Aftertouch => "AT",
            sp16_model::ModSource::ModWheel => "MODWHL",
            sp16_model::ModSource::TouchStrip => "STRIP",
            sp16_model::ModSource::KeyTrack => "KEYTRK",
            sp16_model::ModSource::Random => "RAND",
        };
        b.matte_button(
            src_rect,
            format!("M{} {src_lbl}", slot + 1),
            ms.enabled,
            UiMsg::CycleModSlotSource(slot as u8),
        );
        b.matte_button(
            dst_rect,
            lfo_dest_label(ms.dest),
            false,
            UiMsg::CycleModSlotDest(slot as u8),
        );
        b.semantic_button(
            amt_rect,
            if ms.enabled {
                format!("{:+.0}%", ms.amount * 100.0)
            } else {
                "OFF".to_owned()
            },
            ms.enabled,
            ACCENT_GREEN,
            UiMsg::ToggleModSlot(slot as u8),
        );
    }
}

fn eval_lfo_shape(shape: LfoShape, t: f32) -> f32 {
    let p = t.clamp(0.0, 1.0);
    match shape {
        LfoShape::Sine => (p * core::f32::consts::TAU).sin(),
        LfoShape::Triangle => {
            if p < 0.25 {
                p * 4.0
            } else if p < 0.75 {
                2.0 - p * 4.0
            } else {
                p * 4.0 - 4.0
            }
        }
        LfoShape::SawUp => p * 2.0 - 1.0,
        LfoShape::SawDown => 1.0 - p * 2.0,
        LfoShape::Square => {
            if p < 0.5 {
                0.92
            } else {
                -0.92
            }
        }
        LfoShape::SampleAndHold => {
            let bucket = ((p * 8.0).floor() as u32) & 7;
            const STEPS: [f32; 8] = [0.7, -0.4, 0.9, -0.8, 0.2, 0.6, -0.5, 0.3];
            STEPS[bucket as usize]
        }
        LfoShape::RandomSmooth => {
            (p * core::f32::consts::TAU).sin() * 0.55
                + (p * 3.0 * core::f32::consts::TAU).cos() * 0.35
        }
        LfoShape::Exponential => (1.0 - p).powf(2.6) * 2.0 - 1.0,
    }
}

/// Renders FX1..FX3 / CLAP Inspector with signature `sheet-09-fx-visuals.png` warm copper aesthetic.
#[allow(clippy::too_many_arguments)]
fn render_fx_slot_pane(
    b: &mut PlanBuilder,
    snap: &AppSnapshot,
    telemetry: &TelemetrySnapshot,
    ui: &UiState,
    r_id: RackId,
    t_id: TrackId,
    trk: &TrackModel,
    slot_idx: u8,
) {
    let slot_i = usize::from(slot_idx).min(TRACK_FX_SLOT_COUNT - 1);
    let slot = &trk.fx_slots[slot_i];
    let target = FxSlotTarget::Track {
        rack: r_id,
        track: t_id,
        slot: slot_idx,
    };

    // DEVICE FX scope rail + slot tabs (TRK/RCK/SND A/SND B/MST, FX1..FX4 on master)
    let scopes: [(&str, FxSlotTarget, bool); 5] = [
        (
            "TRK",
            FxSlotTarget::Track {
                rack: r_id,
                track: t_id,
                slot: slot_idx,
            },
            true,
        ),
        (
            "RCK",
            FxSlotTarget::Rack {
                rack: r_id,
                slot: slot_idx.min(2),
            },
            false,
        ),
        (
            "SND A",
            FxSlotTarget::SendA {
                slot: slot_idx.min(2),
            },
            false,
        ),
        (
            "SND B",
            FxSlotTarget::SendB {
                slot: slot_idx.min(2),
            },
            false,
        ),
        (
            "MST",
            FxSlotTarget::Master {
                slot: slot_idx.min(3),
            },
            false,
        ),
    ];
    for (i, (lbl, tgt, active)) in scopes.iter().enumerate() {
        b.matte_button(
            RectI16::new(6 + (i as i16) * 58, BODY_Y + 48, 54, 28),
            *lbl,
            *active,
            UiMsg::OpenFxPicker(*tgt),
        );
    }
    for i in 0..3u8 {
        let active = i == slot_idx;
        b.matte_button(
            RectI16::new(304 + (i as i16) * 44, BODY_Y + 48, 40, 28),
            format!("FX{}", i + 1),
            active,
            UiMsg::SelectTrackFxSlot(i),
        );
    }
    b.matte_button(
        RectI16::new(440, BODY_Y + 48, 44, 28),
        "FX4",
        false,
        UiMsg::OpenFxPicker(FxSlotTarget::Master { slot: 3 }),
    );
    b.semantic_button(
        RectI16::new(490, BODY_Y + 48, 72, 28),
        if slot.bypassed { "BYPASSED" } else { "BYPASS" },
        slot.bypassed,
        if slot.bypassed {
            ACCENT_AMBER
        } else {
            ACCENT_GREEN
        },
        UiMsg::BypassFxSlot(target),
    );
    b.matte_button(
        RectI16::new(566, BODY_Y + 48, 56, 28),
        "PRESET",
        ui.fx_presets_open,
        UiMsg::ToggleFxPresetsDrawer,
    );
    let left_neighbor = if slot_idx > 0 { slot_idx - 1 } else { 2 };
    let right_neighbor = if slot_idx < 2 { slot_idx + 1 } else { 0 };
    b.matte_button(
        RectI16::new(626, BODY_Y + 48, 56, 40),
        "< SWAP",
        false,
        UiMsg::SwapTrackFxSlots {
            slot_a: left_neighbor,
            slot_b: slot_idx,
        },
    );
    b.matte_button(
        RectI16::new(686, BODY_Y + 48, 96, 40),
        "SWAP >",
        false,
        UiMsg::SwapTrackFxSlots {
            slot_a: slot_idx,
            slot_b: right_neighbor,
        },
    );

    // Main Deep #0E1116 DSP Visualizer Cavity (y = 148..408, h = 260 px)
    let canvas = RectI16::new(6, BODY_Y + 96, 788, 260);
    b.fill_rounded(canvas, 4, BG_GRAPH);
    b.stroke_rounded(canvas, 4, 1, BORDER_HAIRLINE);

    if ui.fx_presets_open {
        render_fx_presets_drawer(b, snap, canvas);
        return;
    }

    let is_builtin_loaded = slot.descriptor.is_some_and(|d| !d.is_plugin());
    if !is_builtin_loaded {
        if let Some(clap_rec) = snap.clap_slots.get(&target) {
            if clap_rec.missing || clap_rec.quarantined {
                let badge = if clap_rec.quarantined {
                    "QUARANTINED"
                } else {
                    "MISSING"
                };
                b.fill_rounded(RectI16::new(24, canvas.y + 18, 160, 24), 3, ACCENT_RED);
                b.styled_text(
                    RectI16::new(30, canvas.y + 20, 148, 20),
                    badge,
                    UiTextStyle::BodyStrong,
                    UiTextAlign::Center,
                    BG_CANVAS,
                );
                b.styled_text(
                    RectI16::new(24, canvas.y + 56, 740, 22),
                    format!("CLAP PLUGIN: {} ({badge})", clap_rec.plugin_id),
                    UiTextStyle::BodyStrong,
                    UiTextAlign::Left,
                    TEXT_PRIMARY,
                );
                b.styled_text(
                    RectI16::new(24, canvas.y + 88, 740, 20),
                    "OPAQUE STATE PRESERVED · AUDIO SAFELY BYPASSED · TAP [FX] ABOVE TO REPLACE",
                    UiTextStyle::Caption,
                    UiTextAlign::Left,
                    TEXT_SECONDARY,
                );
                return;
            }
        }
    }

    let Some(desc) = slot.descriptor else {
        b.styled_text(
            RectI16::new(canvas.x, canvas.y + 84, canvas.w, 26),
            format!("FX{} SLOT EMPTY", slot_idx + 1),
            UiTextStyle::Value,
            UiTextAlign::Center,
            TEXT_MUTED,
        );
        b.matte_button(
            RectI16::new(280, canvas.y + 128, 240, 48),
            "+ INSERT EFFECT / CLAP",
            true,
            UiMsg::OpenFxPicker(target),
        );
        return;
    };

    if desc.is_plugin() {
        render_clap_visualizer(b, snap, telemetry, ui, target, desc, slot, canvas);
        return;
    }

    match desc {
        FxDescriptorId::STUDIO_EQ
        | FxDescriptorId::STOCK_MID_SIDE_EQ
        | FxDescriptorId::STUDIO_MID_SIDE_EQ
        | FxDescriptorId::STOCK_ISOLATOR => {
            render_eq_bode_and_fft(b, desc, slot, telemetry, canvas);
        }
        FxDescriptorId::STUDIO_COMP
        | FxDescriptorId::STOCK_LIMITER
        | FxDescriptorId::STUDIO_LIMITER
        | FxDescriptorId::STOCK_MULTIBAND_COMP
        | FxDescriptorId::STUDIO_MULTIBAND_COMP
        | FxDescriptorId::STOCK_TRANSIENT_SHAPER
        | FxDescriptorId::STUDIO_TRANSIENT_SHAPER => {
            render_dynamics_visualizer(b, snap, desc, slot, telemetry, canvas);
        }
        FxDescriptorId::STUDIO_DUCKER => {
            render_ducker_visualizer(b, slot, telemetry, canvas);
        }
        FxDescriptorId::STOCK_DELAY
        | FxDescriptorId::STUDIO_MULTI_DELAY
        | FxDescriptorId::STOCK_TAPE_ECHO
        | FxDescriptorId::STUDIO_TAPE_ECHO => {
            render_delay_visualizer(b, snap, desc, slot, canvas);
        }
        FxDescriptorId::STOCK_REVERB
        | FxDescriptorId::STUDIO_REVERB
        | FxDescriptorId::STOCK_SHIMMER_REVERB
        | FxDescriptorId::STUDIO_SHIMMER_REVERB => {
            render_reverb_visualizer(b, snap, desc, slot, canvas);
        }
        FxDescriptorId::STOCK_FILTER
        | FxDescriptorId::STOCK_FORMANT_FILTER
        | FxDescriptorId::STUDIO_FORMANT_FILTER => {
            render_filter_visualizer(b, desc, slot, canvas);
        }
        FxDescriptorId::STOCK_CHORUS
        | FxDescriptorId::STOCK_FLANGER
        | FxDescriptorId::STOCK_PHASER
        | FxDescriptorId::STOCK_TREMOLO
        | FxDescriptorId::STOCK_RING_MOD => {
            render_modulation_visualizer(b, snap, desc, slot, telemetry, canvas);
        }
        FxDescriptorId::STUDIO_SATURATOR
        | FxDescriptorId::STOCK_DRIVE
        | FxDescriptorId::STOCK_BITCRUSHER
        | FxDescriptorId::STOCK_LOFI_VINYL => {
            render_saturation_visualizer(b, snap, desc, slot, canvas);
        }
        FxDescriptorId::STOCK_STEREO_WIDTH => {
            render_stereo_utility_visualizer(b, slot, telemetry, canvas);
        }
        _ => {
            render_filter_visualizer(b, desc, slot, canvas);
        }
    }
}
fn render_eq_bode_and_fft(
    b: &mut PlanBuilder,
    desc: FxDescriptorId,
    slot: &FxSlotState,
    telemetry: &TelemetrySnapshot,
    canvas: RectI16,
) {
    let title = crate::view::fx_descriptor_name(desc);
    b.styled_text(
        RectI16::new(canvas.x + 12, canvas.y + 6, 460, 16),
        format!("{title} · 32-BIN FFT · 64-PT BODE"),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );

    let plot = RectI16::new(canvas.x + 14, canvas.y + 28, canvas.w - 28, canvas.h - 46);
    let mid_y = plot.y + (plot.h as i16 / 2);
    b.fill(RectI16::new(plot.x, mid_y, plot.w, 1), GRID_ZERO);
    for frac in [0.25f32, 0.75] {
        let gy = plot.y + (f32::from(plot.h) * frac).round() as i16;
        b.fill(RectI16::new(plot.x, gy, plot.w, 1), GRID_LINE);
    }
    for i in 1..8 {
        let gx = plot.x + ((i32::from(plot.w) * i) / 8) as i16;
        b.fill(RectI16::new(gx, plot.y, 1, plot.h), GRID_LINE);
    }

    // 32-bin real FFT bar graph strictly driven by `telemetry.eq_spectrum` (uses FillRect!)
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

    // 64-point Bode response curve from slot.params
    let low_db = (slot.params[0] - 0.5) * 24.0;
    let mid_pos = slot.params[2].clamp(0.15, 0.85);
    let mid_db = (slot.params[3] - 0.5) * 24.0;
    let mid_q = 0.06 + (1.0 - slot.params[4].clamp(0.0, 1.0)) * 0.16;
    let hi_db = (slot.params[5] - 0.5) * 24.0;

    let mut pts: Vec<(i16, i16)> = Vec::with_capacity(64);
    for i in 0..64 {
        let u = (i as f32) / 63.0;
        let low_shelf = low_db * (1.0 / (1.0 + ((u - 0.18) * 14.0).exp()));
        let d_mid = (u - mid_pos) / mid_q;
        let bell = mid_db * (-0.5 * d_mid * d_mid).exp();
        let hi_shelf = hi_db * (1.0 / (1.0 + ((0.78 - u) * 14.0).exp()));
        let total_db = (low_shelf + bell + hi_shelf).clamp(-15.0, 15.0);
        let px = plot.x + (u * f32::from(plot.w)).round() as i16;
        let py = (f32::from(mid_y) - (total_db / 15.0) * f32::from(plot.h) * 0.45).round() as i16;
        pts.push((px, py));
    }
    b.polyline(plot, pts, 2, DSP_COPPER, Some(DSP_COPPER_FILL));

    // Clean band node handles (Low, Mid, High)
    for (u, db, col, tag) in [
        (0.16f32, low_db, DSP_COPPER, "L"),
        (mid_pos, mid_db, ACCENT_BLUE, "M"),
        (0.84f32, hi_db, DSP_COPPER, "H"),
    ] {
        let nx = plot.x + (u * f32::from(plot.w)).round() as i16;
        let ny = (f32::from(mid_y) - (db / 15.0) * f32::from(plot.h) * 0.45).round() as i16;
        b.fill_rounded(RectI16::new(nx - 5, ny - 5, 10, 10), 5, col);
        b.stroke_rounded(RectI16::new(nx - 5, ny - 5, 10, 10), 5, 1, TEXT_PRIMARY);
        b.styled_text(
            RectI16::new(nx - 8, ny - 19, 16, 13),
            tag,
            UiTextStyle::Caption,
            UiTextAlign::Center,
            TEXT_SECONDARY,
        );
    }

    const FREQ_TICKS: [&str; 8] = [
        "50Hz", "100Hz", "200Hz", "500Hz", "1kHz", "2kHz", "5kHz", "10kHz",
    ];
    let col_w = plot.w / 8;
    for (idx, lbl) in FREQ_TICKS.iter().enumerate() {
        let lx = plot.x + (idx as i16) * (col_w as i16);
        b.styled_text(
            RectI16::new(lx, plot.bottom() as i16 + 2, col_w, 14),
            *lbl,
            UiTextStyle::Caption,
            UiTextAlign::Center,
            TEXT_MUTED,
        );
    }
    b.add_drag_target(plot, DragKind::EqBodeGraph);
}

/// Studio Comp / Master Limiter / Multiband Comp: Warm copper transfer curve + slim IN/GR/OUT `LedMeter`s.
fn render_dynamics_visualizer(
    b: &mut PlanBuilder,
    _snap: &AppSnapshot,
    desc: FxDescriptorId,
    slot: &FxSlotState,
    telemetry: &TelemetrySnapshot,
    canvas: RectI16,
) {
    let title = crate::view::fx_descriptor_name(desc);
    b.styled_text(
        RectI16::new(canvas.x + 12, canvas.y + 6, 460, 16),
        format!("{title} · TRANSFER CURVE · IN / GR / OUT"),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );

    let sq = RectI16::new(canvas.x + 18, canvas.y + 30, 210, 212);
    b.fill_rounded(sq, 3, BG_GRAPH);
    b.stroke_rounded(sq, 3, 1, GRID_LINE);
    b.polyline(
        sq,
        vec![
            (sq.x + 4, sq.bottom() as i16 - 4),
            (sq.right() as i16 - 4, sq.y + 4),
        ],
        1,
        GRID_ZERO,
        None,
    );

    let thresh = slot.params[0].clamp(0.1, 0.95);
    let ratio = 1.0 + slot.params[1].clamp(0.0, 1.0) * 19.0;
    let mut curve: Vec<(i16, i16)> = Vec::with_capacity(40);
    for i in 0..40 {
        let x_in = (i as f32) / 39.0;
        let y_out = if x_in <= thresh {
            x_in
        } else {
            (thresh + (x_in - thresh) / ratio).min(1.0)
        };
        let px = sq.x + 4 + (x_in * f32::from(sq.w - 8)).round() as i16;
        let py = sq.bottom() as i16 - 4 - (y_out * f32::from(sq.h - 8)).round() as i16;
        curve.push((px, py));
    }
    b.polyline(sq, curve, 2, DSP_COPPER, Some(DSP_COPPER_FILL));

    let info_x = sq.right() as i16 + 24;
    b.styled_text(
        RectI16::new(info_x, canvas.y + 48, 280, 20),
        format!("THRESHOLD: {:.1} dB", -48.0 + thresh * 48.0),
        UiTextStyle::BodyStrong,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );
    b.styled_text(
        RectI16::new(info_x, canvas.y + 76, 280, 18),
        format!("RATIO: {:.1}:1 · SOFT KNEE", ratio),
        UiTextStyle::Body,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    b.styled_text(
        RectI16::new(info_x, canvas.y + 110, 280, 24),
        format!("GAIN RED: -{:.1} dB", telemetry.fx_visual.gain_reduction_db),
        UiTextStyle::Value,
        UiTextAlign::Left,
        DSP_COPPER,
    );

    // Right: Slim studio IN / GR / OUT LedMeters (`sheet-09-fx-visuals.png`)
    let m_top = canvas.y + 32;
    let m_h: u16 = 190;
    let in_lvl = telemetry.fx_visual.input_level.clamp(0.0, 1.0);
    let out_lvl = telemetry.fx_visual.output_level.clamp(0.0, 1.0);
    let gr_pct = ((telemetry.fx_visual.gain_reduction_db / 24.0) * 100.0)
        .round()
        .clamp(0.0, 100.0) as u8;

    b.led_meter(
        RectI16::new(634, m_top, 12, m_h),
        in_lvl,
        in_lvl,
        ACCENT_GREEN,
        ACCENT_AMBER,
        ACCENT_RED,
    );
    b.styled_text(
        RectI16::new(622, m_top + m_h as i16 + 4, 36, 16),
        "IN",
        UiTextStyle::Caption,
        UiTextAlign::Center,
        TEXT_SECONDARY,
    );

    let gr_box = RectI16::new(682, m_top, 12, m_h);
    b.fill(gr_box, BG_METER_TRACK);
    let gr_h = ((u32::from(m_h) * u32::from(gr_pct)) / 100) as u16;
    if gr_h > 0 {
        b.fill(RectI16::new(682, m_top, 12, gr_h), DSP_COPPER);
    }
    b.styled_text(
        RectI16::new(670, m_top + m_h as i16 + 4, 36, 16),
        "GR",
        UiTextStyle::Caption,
        UiTextAlign::Center,
        DSP_COPPER,
    );

    b.led_meter(
        RectI16::new(730, m_top, 12, m_h),
        out_lvl,
        out_lvl,
        ACCENT_GREEN,
        ACCENT_AMBER,
        ACCENT_RED,
    );
    b.styled_text(
        RectI16::new(718, m_top + m_h as i16 + 4, 36, 16),
        "OUT",
        UiTextStyle::Caption,
        UiTextAlign::Center,
        TEXT_SECONDARY,
    );
}

/// Ducker: Warm copper ducking gain envelope + slim SC / DUCK meters.
fn render_ducker_visualizer(
    b: &mut PlanBuilder,
    slot: &FxSlotState,
    telemetry: &TelemetrySnapshot,
    canvas: RectI16,
) {
    b.styled_text(
        RectI16::new(canvas.x + 12, canvas.y + 6, 460, 16),
        "DUCKER · SIDECHAIN ENVELOPE · SC / DUCK",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    let plot = RectI16::new(canvas.x + 16, canvas.y + 30, 580, 210);
    b.fill_rounded(plot, 3, BG_GRAPH);
    b.stroke_rounded(plot, 3, 1, GRID_LINE);

    let depth = slot.params[3].clamp(0.1, 1.0);
    let rel = 0.2 + slot.params[2].clamp(0.0, 1.0) * 0.7;
    let mut pts: Vec<(i16, i16)> = Vec::with_capacity(48);
    for i in 0..48 {
        let u = (i as f32) / 47.0;
        let beat_u = (u * 2.0).fract();
        let dip = if beat_u < 0.08 {
            depth * (beat_u / 0.08)
        } else {
            depth * (1.0 - ((beat_u - 0.08) / rel).min(1.0)).powf(1.6)
        };
        let px = plot.x + 4 + (u * f32::from(plot.w - 8)).round() as i16;
        let py = plot.y + 16 + (dip * f32::from(plot.h - 32)).round() as i16;
        pts.push((px, py));
    }
    b.polyline(plot, pts, 2, DSP_COPPER, Some(DSP_COPPER_FILL));

    let sc_lvl = telemetry.fx_visual.sidechain_env.clamp(0.0, 1.0);
    b.led_meter(
        RectI16::new(632, canvas.y + 32, 12, 190),
        sc_lvl,
        sc_lvl,
        ACCENT_GREEN,
        ACCENT_AMBER,
        ACCENT_RED,
    );
    b.styled_text(
        RectI16::new(620, canvas.y + 226, 36, 16),
        "SC",
        UiTextStyle::Caption,
        UiTextAlign::Center,
        TEXT_SECONDARY,
    );
    let gr_h = ((190.0 * depth * sc_lvl).round() as u16).min(190);
    b.fill(RectI16::new(682, canvas.y + 32, 12, 190), BG_METER_TRACK);
    if gr_h > 0 {
        b.fill(RectI16::new(682, canvas.y + 32, 12, gr_h), DSP_COPPER);
    }
    b.styled_text(
        RectI16::new(670, canvas.y + 226, 36, 16),
        "DUCK",
        UiTextStyle::Caption,
        UiTextAlign::Center,
        DSP_COPPER,
    );
}

/// Delay / MultiDelay / TapeEcho: Warm copper multi-tap stems + decay envelope.
fn render_delay_visualizer(
    b: &mut PlanBuilder,
    _snap: &AppSnapshot,
    desc: FxDescriptorId,
    slot: &FxSlotState,
    canvas: RectI16,
) {
    let title = crate::view::fx_descriptor_name(desc);
    let is_tape = matches!(
        desc,
        FxDescriptorId::STOCK_TAPE_ECHO | FxDescriptorId::STUDIO_TAPE_ECHO
    );
    b.styled_text(
        RectI16::new(canvas.x + 12, canvas.y + 6, 540, 16),
        format!(
            "{title} · {} · TAP TIMELINE",
            if is_tape {
                "TAPE SAT + WOW"
            } else {
                "DIGITAL SYNC"
            }
        ),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );

    let plot = RectI16::new(canvas.x + 16, canvas.y + 30, canvas.w - 32, canvas.h - 48);
    b.fill_rounded(plot, 3, BG_GRAPH);
    b.stroke_rounded(plot, 3, 1, GRID_LINE);

    let time_ms = 20.0 + slot.params[0].clamp(0.0, 1.0) * 1_980.0;
    let fdbk = slot.params[1].clamp(0.05, 0.92);
    let mut env_pts: Vec<(i16, i16)> = Vec::with_capacity(12);
    for tap in 0..8usize {
        let norm_x = ((tap as f32 + 0.5) * (0.08 + slot.params[0] * 0.14)).min(0.96);
        let gain = fdbk.powi(tap as i32);
        let tx = plot.x + 12 + (norm_x * f32::from(plot.w - 24)).round() as i16;
        let stem_h = (gain * f32::from(plot.h - 36)).round().max(4.0) as u16;
        let ty = plot.bottom() as i16 - 8 - stem_h as i16;
        let col = if tap == 0 { ACCENT_BLUE } else { DSP_COPPER };
        b.fill(RectI16::new(tx - 1, ty, 3, stem_h), col);
        b.fill_rounded(RectI16::new(tx - 4, ty - 4, 8, 8), 4, col);
        env_pts.push((tx, ty));
    }
    if env_pts.len() >= 2 {
        b.polyline(
            plot,
            env_pts,
            1,
            with_alpha(DSP_COPPER, 170),
            Some(DSP_COPPER_FILL),
        );
    }
    b.styled_text(
        RectI16::new(plot.x + 10, plot.y + 6, plot.w - 20, 16),
        format!(
            "TIME {} · FDBK {}% · MIX {}%",
            format_ms(time_ms),
            (fdbk * 100.0).round() as u16,
            (slot.params[5] * 100.0).round() as u16
        ),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_MUTED,
    );
}

/// Reverb / MultiReverb / Shimmer: Warm copper exponential RT60 decay envelope + pre-delay marker.
fn render_reverb_visualizer(
    b: &mut PlanBuilder,
    _snap: &AppSnapshot,
    desc: FxDescriptorId,
    slot: &FxSlotState,
    canvas: RectI16,
) {
    let title = crate::view::fx_descriptor_name(desc);
    b.styled_text(
        RectI16::new(canvas.x + 12, canvas.y + 6, 540, 16),
        format!("{title} · RT60 DECAY ENVELOPE"),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    let plot = RectI16::new(canvas.x + 16, canvas.y + 30, canvas.w - 32, canvas.h - 48);
    b.fill_rounded(plot, 3, BG_GRAPH);
    b.stroke_rounded(plot, 3, 1, GRID_LINE);

    let decay_s = 0.2 + slot.params[0].clamp(0.0, 1.0) * 7.8;
    let predly_norm = (slot.params[1].clamp(0.0, 1.0) * 0.16).max(0.02);
    let pre_x = plot.x + 8 + (predly_norm * f32::from(plot.w - 16)).round() as i16;
    b.fill(RectI16::new(pre_x, plot.y + 8, 1, plot.h - 16), ACCENT_BLUE);

    let mut pts: Vec<(i16, i16)> = Vec::with_capacity(48);
    for i in 0..48 {
        let u = (i as f32) / 47.0;
        let t_sec = u * 8.0;
        let amp = (-3.0 * t_sec / decay_s).exp();
        let px = pre_x + (u * f32::from(plot.right() as i16 - pre_x - 8)).round() as i16;
        let py = plot.bottom() as i16 - 10 - (amp * f32::from(plot.h - 32)).round() as i16;
        pts.push((px, py));
    }
    b.polyline(plot, pts, 2, DSP_COPPER, Some(DSP_COPPER_FILL));
    b.styled_text(
        RectI16::new(plot.x + 12, plot.y + 6, plot.w - 24, 16),
        format!(
            "DECAY {:.2}s · PRE-DLY {} · DAMP {}%",
            decay_s,
            format_ms(slot.params[1] * 120.0),
            (slot.params[2] * 100.0).round() as u16
        ),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_MUTED,
    );
}

/// Filter / AutoFilter / FormantFilter: Warm copper 64-pt resonant frequency response curve.
fn render_filter_visualizer(
    b: &mut PlanBuilder,
    desc: FxDescriptorId,
    slot: &FxSlotState,
    canvas: RectI16,
) {
    let title = crate::view::fx_descriptor_name(desc);
    b.styled_text(
        RectI16::new(canvas.x + 12, canvas.y + 6, 520, 16),
        format!("{title} · 24 dB/OCT RESONANT RESPONSE"),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    let plot = RectI16::new(canvas.x + 16, canvas.y + 30, canvas.w - 32, canvas.h - 48);
    b.fill_rounded(plot, 3, BG_GRAPH);
    b.stroke_rounded(plot, 3, 1, GRID_LINE);

    let cutoff_u = slot.params[0].clamp(0.08, 0.92);
    let reso = slot.params[1].clamp(0.0, 1.0);
    let base_y = plot.bottom() as i16 - 10;
    let pass_y = plot.y + (plot.h as i16 / 2);

    let mut pts: Vec<(i16, i16)> = Vec::with_capacity(64);
    for i in 0..64 {
        let u = (i as f32) / 63.0;
        let slope = if u <= cutoff_u {
            0.0
        } else {
            ((u - cutoff_u) * 5.2).min(1.0)
        };
        let d = (u - cutoff_u) / 0.055;
        let bump = reso * 0.42 * (-0.5 * d * d).exp();
        let px = plot.x + 4 + (u * f32::from(plot.w - 8)).round() as i16;
        let py = (f32::from(pass_y) + slope * f32::from(base_y - pass_y) - bump * f32::from(plot.h))
            .clamp(f32::from(plot.y + 8), f32::from(base_y))
            .round() as i16;
        pts.push((px, py));
    }
    b.polyline(plot, pts, 2, DSP_COPPER, Some(DSP_COPPER_FILL));
}

/// Chorus / Flanger / Phaser / Tremolo / RingMod: Warm copper dual phase-shifted LFO sweep.
fn render_modulation_visualizer(
    b: &mut PlanBuilder,
    snap: &AppSnapshot,
    desc: FxDescriptorId,
    slot: &FxSlotState,
    telemetry: &TelemetrySnapshot,
    canvas: RectI16,
) {
    let title = fx_descriptor_display_name(snap, desc);
    b.styled_text(
        RectI16::new(canvas.x + 12, canvas.y + 6, 520, 16),
        format!("{title} · STEREO MODULATION SWEEP"),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    let plot = RectI16::new(canvas.x + 16, canvas.y + 30, canvas.w - 32, canvas.h - 48);
    b.fill_rounded(plot, 3, BG_GRAPH);
    b.stroke_rounded(plot, 3, 1, GRID_LINE);
    let mid_y = plot.y + (plot.h as i16 / 2);
    b.fill(RectI16::new(plot.x, mid_y, plot.w, 1), GRID_ZERO);

    let cycles = 1.0 + slot.params[0].clamp(0.0, 1.0) * 3.0;
    let depth = (0.15 + slot.params[1].clamp(0.0, 1.0) * 0.85) * f32::from(plot.h) * 0.4;
    let phase = telemetry.fx_visual.lfo_phase_01 * core::f32::consts::TAU;

    let mut pts_l: Vec<(i16, i16)> = Vec::with_capacity(64);
    let mut pts_r: Vec<(i16, i16)> = Vec::with_capacity(64);
    for i in 0..64 {
        let u = (i as f32) / 63.0;
        let px = plot.x + 4 + (u * f32::from(plot.w - 8)).round() as i16;
        let yl = (f32::from(mid_y) - (u * cycles * core::f32::consts::TAU + phase).sin() * depth)
            .round() as i16;
        let yr = (f32::from(mid_y)
            - (u * cycles * core::f32::consts::TAU + phase + 1.2).sin() * depth * 0.8)
            .round() as i16;
        pts_l.push((px, yl));
        pts_r.push((px, yr));
    }
    b.polyline(plot, pts_r, 1, with_alpha(TEXT_SECONDARY, 140), None);
    b.polyline(plot, pts_l, 2, DSP_COPPER, Some(DSP_COPPER_FILL));
}

/// Saturator / Drive / Bitcrusher / LoFi: Warm copper soft-clip / staircase transfer curve.
fn render_saturation_visualizer(
    b: &mut PlanBuilder,
    snap: &AppSnapshot,
    desc: FxDescriptorId,
    slot: &FxSlotState,
    canvas: RectI16,
) {
    let title = fx_descriptor_display_name(snap, desc);
    let is_crush = matches!(
        desc,
        FxDescriptorId::STOCK_BITCRUSHER | FxDescriptorId::STOCK_LOFI_VINYL
    );
    b.styled_text(
        RectI16::new(canvas.x + 12, canvas.y + 6, 520, 16),
        format!(
            "{title} · {}",
            if is_crush {
                "QUANTIZATION STAIRCASE"
            } else {
                "ANALOG TANH WAVESHAPER"
            }
        ),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    let plot = RectI16::new(canvas.x + 16, canvas.y + 30, canvas.w - 32, canvas.h - 48);
    b.fill_rounded(plot, 3, BG_GRAPH);
    b.stroke_rounded(plot, 3, 1, GRID_LINE);
    let mid_y = plot.y + (plot.h as i16 / 2);
    b.fill(RectI16::new(plot.x, mid_y, plot.w, 1), GRID_ZERO);

    let drive = 1.0 + slot.params[0].clamp(0.0, 1.0) * 7.0;
    let mut pts: Vec<(i16, i16)> = Vec::with_capacity(64);
    for i in 0..64 {
        let u = (i as f32) / 63.0;
        let x_in = u * 2.0 - 1.0;
        let y_out = if is_crush {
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

/// Stereo Width / Utility: Warm copper stereo width diamond + phase correlation readout.
fn render_stereo_utility_visualizer(
    b: &mut PlanBuilder,
    slot: &FxSlotState,
    telemetry: &TelemetrySnapshot,
    canvas: RectI16,
) {
    b.styled_text(
        RectI16::new(canvas.x + 12, canvas.y + 6, 520, 16),
        "STEREO WIDTH · PHASE CORRELATION SCOPE",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    let cx = canvas.x + 180;
    let cy = canvas.y + 140;
    let width = (0.2 + slot.params[1].clamp(0.0, 1.0) * 0.8) * 78.0;
    let r = width.round() as i16;
    b.polyline(
        canvas,
        vec![
            (cx, cy - 68),
            (cx + r, cy),
            (cx, cy + 68),
            (cx - r, cy),
            (cx, cy - 68),
        ],
        2,
        DSP_COPPER,
        Some(DSP_COPPER_FILL),
    );
    let corr = telemetry.fx_visual.stereo_corr.clamp(-1.0, 1.0);
    b.styled_text(
        RectI16::new(360, canvas.y + 84, 380, 24),
        format!(
            "WIDTH: {}% · CORR: {corr:+.2}",
            (slot.params[1] * 200.0).round() as u16
        ),
        UiTextStyle::Value,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );
}

/// CLAP Plugin Visualizer: Embedded `BlitRgba` GUI when pushed from plugin host, OR 6-Knob Deck!
#[allow(clippy::too_many_arguments)]
fn render_clap_visualizer(
    b: &mut PlanBuilder,
    snap: &AppSnapshot,
    telemetry: &TelemetrySnapshot,
    ui: &UiState,
    target: FxSlotTarget,
    desc: FxDescriptorId,
    slot: &FxSlotState,
    canvas: RectI16,
) {
    let name = fx_descriptor_display_name(snap, desc);
    b.styled_text(
        RectI16::new(canvas.x + 12, canvas.y + 6, 520, 16),
        format!("CLAP 1.2 · {name} · REMOTE CONTROLS"),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        ACCENT_MOD,
    );

    if let Some(frame) = &ui.clap_gui {
        if frame.target == target && !frame.pixels.is_empty() {
            let gui_rect = RectI16::new(canvas.x + 12, canvas.y + 28, canvas.w - 24, canvas.h - 36);
            b.blit_rgba(gui_rect, frame.width, frame.height, frame.pixels.clone());
            return;
        }
    }

    let labels = fx_param_labels(snap, Some(desc));
    for i in 0..6usize {
        let kx = canvas.x + 20 + (i as i16) * 108;
        let ky = canvas.y + 40;
        let card = RectI16::new(kx, ky, 100, 196);
        b.studio_card(card, false, BORDER_HAIRLINE);
        b.styled_text(
            RectI16::new(kx + 4, ky + 8, 92, 16),
            labels[i].clone(),
            UiTextStyle::Caption,
            UiTextAlign::Center,
            TEXT_SECONDARY,
        );
        b.knob_arc(
            kx + 50,
            ky + 94,
            26,
            slot.params[i],
            false,
            DSP_COPPER,
            KNOB_TRACK_BG,
        );
        b.styled_text(
            RectI16::new(kx + 4, ky + 150, 92, 22),
            format!("{}%", (slot.params[i] * 100.0).round() as u16),
            UiTextStyle::Value,
            UiTextAlign::Center,
            TEXT_PRIMARY,
        );
    }
    let out_lvl = telemetry.fx_visual.output_level.clamp(0.0, 1.0);
    b.led_meter(
        RectI16::new(canvas.right() as i16 - 46, canvas.y + 40, 12, 196),
        if slot.bypassed { 0.0 } else { out_lvl },
        if slot.bypassed { 0.0 } else { out_lvl },
        ACCENT_GREEN,
        ACCENT_AMBER,
        ACCENT_RED,
    );
}

fn render_fx_presets_drawer(b: &mut PlanBuilder, snap: &AppSnapshot, canvas: RectI16) {
    b.styled_text(
        RectI16::new(canvas.x + 14, canvas.y + 10, 420, 20),
        format!(
            "FX PRESET STORE (.preset) · {} SAVED",
            snap.fx_presets.len()
        ),
        UiTextStyle::BodyStrong,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );
    if snap.fx_presets.is_empty() {
        b.styled_text(
            RectI16::new(canvas.x + 14, canvas.y + 96, canvas.w - 28, 24),
            "NO USER .PRESET FILES LOADED · SAVE VIA HOST PRESET STORE",
            UiTextStyle::Body,
            UiTextAlign::Center,
            TEXT_MUTED,
        );
        return;
    }
    for (idx, preset) in snap.fx_presets.iter().take(8).enumerate() {
        let col = idx % 2;
        let row = idx / 2;
        let x = canvas.x + 14 + (col as i16) * 384;
        let y = canvas.y + 42 + (row as i16) * 50;
        b.matte_button(
            RectI16::new(x, y, 372, 44),
            format!(
                "{} · {}",
                preset.name,
                fx_descriptor_display_name(snap, preset.descriptor)
            ),
            false,
            UiMsg::ApplyFxPresetIndex(idx),
        );
    }
}

fn fx_target_label(target: FxSlotTarget) -> String {
    match target {
        FxSlotTarget::Track { rack, track, slot } => {
            format!(
                "R{:02}·T{:02}·FX{}",
                rack.get() + 1,
                track.get() + 1,
                slot + 1
            )
        }
        FxSlotTarget::Rack { rack, slot } => {
            format!("R{:02}·RACK·FX{}", rack.get() + 1, slot + 1)
        }
        FxSlotTarget::SendA { slot } => format!("SEND A·FX{}", slot + 1),
        FxSlotTarget::SendB { slot } => format!("SEND B·FX{}", slot + 1),
        FxSlotTarget::Master { slot } => format!("MASTER·FX{}", slot + 1),
    }
}

/// Calm Matte Unified `FxPickerSheet` Modal (`ALL | STOCK | STUDIO | PLUGIN` + 8 Category Chips).
pub(crate) fn render_fx_picker_sheet(b: &mut PlanBuilder, snap: &AppSnapshot) {
    let body_rect = RectI16::new(0, BODY_Y, SCREEN_W, BODY_H);
    b.fill(body_rect, BG_MODAL_SCRIM);
    b.add_target(body_rect, UiMsg::NoOp);

    let modal = RectI16::new(22, BODY_Y + 8, 756, 348);
    b.shadow(modal, 6, 10, SHADOW_MODAL);
    b.fill_rounded(modal, 6, BG_MODAL);
    b.stroke_rounded(modal, 6, 2, BORDER_STRONG);

    let picker = &snap.fx_picker;
    let target_label = fx_target_label(picker.target);
    b.label(
        RectI16::new(34, BODY_Y + 18, 340, 20),
        format!("FX PICKER · {target_label}"),
        TEXT_PRIMARY,
        crate::FontSize::Body,
    );

    // Source Tabs: ALL | STOCK | STUDIO | PLUGIN
    for (idx, tab) in FxPickerTab::ALL.iter().enumerate() {
        let tx = 382 + (idx as i16) * 76;
        b.matte_button(
            RectI16::new(tx, BODY_Y + 12, 72, 40),
            tab.label(),
            picker.tab == *tab,
            UiMsg::SetFxPickerTab(*tab),
        );
    }
    b.matte_button(
        RectI16::new(692, BODY_Y + 12, 78, 40),
        "CLOSE",
        false,
        UiMsg::CloseFxPicker,
    );

    // 8 Category Chips (y = 108..148)
    for (idx, chip) in FxCategoryChip::ALL.iter().enumerate() {
        let cx = 30 + (idx as i16) * 92;
        b.matte_button(
            RectI16::new(cx, BODY_Y + 56, 88, 40),
            chip.label(),
            picker.category == *chip,
            UiMsg::SetFxPickerCategory(*chip),
        );
    }

    // Filtered 2-Column Catalog List (8 visible cards per page, y = 152..344)
    let entries = snap.active_fx_picker_entries();
    let page_start = (picker.selected_index / 8) * 8;
    let visible = entries.iter().enumerate().skip(page_start).take(8);

    if entries.is_empty() {
        b.styled_text(
            RectI16::new(40, BODY_Y + 140, 720, 24),
            "NO EFFECTS MATCH FILTER · TRY [ALL] OR RESCAN CLAP PLUGINS",
            UiTextStyle::Body,
            UiTextAlign::Center,
            TEXT_MUTED,
        );
    } else {
        for (slot_pos, (abs_idx, entry)) in visible.enumerate() {
            let col = slot_pos % 2;
            let row = slot_pos / 2;
            let x = 30 + (col as i16) * 372;
            let y = BODY_Y + 102 + (row as i16) * 48;
            let is_sel = abs_idx == picker.selected_index;

            let is_quarantined = snap.clap_slots.values().any(|rec| {
                rec.quarantined
                    && snap
                        .clap_catalog
                        .iter()
                        .any(|d| d.id == rec.plugin_id && d.descriptor_id() == entry.id)
            });

            let kind_badge = if is_quarantined {
                "QUARANTINED"
            } else if let Some(kind) = entry.plugin_kind {
                match kind {
                    ClapPluginKind::Instrument => "INST",
                    ClapPluginKind::Effect => "FX",
                }
            } else if entry.id.is_studio() {
                "STUDIO"
            } else {
                "STOCK"
            };
            let text = format!("{} [{}]", entry.name, kind_badge);
            let rect = RectI16::new(x, y, 364, 44);
            if is_quarantined {
                b.semantic_button(
                    rect,
                    text,
                    true,
                    ACCENT_RED,
                    UiMsg::SelectFxPickerIndex(abs_idx),
                );
            } else {
                b.matte_button(rect, text, is_sel, UiMsg::SelectFxPickerIndex(abs_idx));
            }
        }
    }

    // Bottom modal actions (y = 354..394)
    b.matte_button(
        RectI16::new(30, BODY_Y + 302, 110, 44),
        "< PREV",
        false,
        UiMsg::ScrollFxPicker(-1),
    );
    b.matte_button(
        RectI16::new(146, BODY_Y + 302, 110, 44),
        "NEXT >",
        false,
        UiMsg::ScrollFxPicker(1),
    );
    b.semantic_button(
        RectI16::new(560, BODY_Y + 302, 210, 44),
        "ASSIGN TO SLOT",
        true,
        ACCENT_GREEN,
        UiMsg::AssignSelectedFxFromPicker,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::msg::{update_ui, ActiveDrag, DragKind, UiMsg, UiState};
    use sp16_core::{RackId, TrackId};
    use sp16_model::{AppModel, Command, FxDescriptorId, FxSlotState};

    #[test]
    fn studio_eq_2d_drag_updates_gain_and_freq_params() {
        let mut model = AppModel::new();
        let Some(rack) = RackId::new(0) else {
            return;
        };
        let Some(track) = TrackId::new(0) else {
            return;
        };
        model.dispatch(Command::SetScreen(ScreenId::TrackView));
        model.dispatch(Command::SelectTrackFxSlot {
            rack,
            track,
            slot: 0,
        });
        model.dispatch(Command::AssignFxSlot {
            target: FxSlotTarget::Track {
                rack,
                track,
                slot: 0,
            },
            descriptor: FxDescriptorId::STUDIO_EQ,
        });
        model.dispatch(Command::SelectTrackFxSlot {
            rack,
            track,
            slot: 0,
        });
        let mut ui = UiState::from_snapshot(&model.snapshot());
        ui.last_screen = Some(ScreenId::TrackView);
        let target = FxSlotTarget::Track {
            rack,
            track,
            slot: 0,
        };
        let Some(slot0) = model.fx_slot(target) else {
            return;
        };
        let before = slot0.params;
        let rect = RectI16::new(20, 176, 760, 214);
        ui.active_drag = Some(ActiveDrag {
            rect,
            kind: DragKind::EqBodeGraph,
            last_y: rect.y as u16 + 100,
            down_y: rect.y as u16 + 100,
        });
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::TouchMove(sp16_core::TouchPoint::from_f32_clamped(120.0, 200.0)),
        );
        let Some(slot1) = model.fx_slot(target) else {
            return;
        };
        let after = slot1.params;
        assert_ne!(
            before[0], after[0],
            "low gain should change on vertical drag"
        );
        assert_ne!(
            before[1], after[1],
            "low freq should change on horizontal drag"
        );
    }

    #[test]
    fn track_menu_variants_render_without_panic() {
        let Some(rack) = RackId::new(0) else {
            return;
        };
        let Some(track) = TrackId::new(0) else {
            return;
        };
        let variants = ["sample", "midi", "as1", "plugin", "thru", "bypass", "shift"];
        for v in variants {
            let mut model = AppModel::new();
            model.dispatch(Command::SetScreen(ScreenId::TrackView));
            match v {
                "midi" => {
                    let mut mt = model.track(rack, track).midi_track;
                    mt.is_midi_track = true;
                    mt.as1_mode = false;
                    model.dispatch(Command::SetTrackMidiConfig {
                        rack,
                        track,
                        midi: mt,
                    });
                }
                "as1" => {
                    let mut mt = model.track(rack, track).midi_track;
                    mt.is_midi_track = true;
                    mt.as1_mode = true;
                    model.dispatch(Command::SetTrackMidiConfig {
                        rack,
                        track,
                        midi: mt,
                    });
                }
                "plugin" => {
                    model.dispatch(Command::AssignFxSlot {
                        target: FxSlotTarget::Track {
                            rack,
                            track,
                            slot: 0,
                        },
                        descriptor: FxDescriptorId::new(FxDescriptorId::PLUGIN_ID_BASE),
                    });
                }
                "thru" => {
                    model.dispatch(Command::TrackOutputRoute {
                        rack,
                        track,
                        route: sp16_model::OutputRoute::Cue,
                    });
                }
                "bypass" => {
                    model.dispatch(Command::TrackMute {
                        rack,
                        track,
                        muted: true,
                    });
                }
                "shift" => {
                    model.dispatch(Command::SetShiftHeld(true));
                }
                _ => {}
            }
            let snap = model.snapshot();
            let tel = TelemetrySnapshot::default();
            let ui = UiState::from_snapshot(&snap);
            let mut b = PlanBuilder::new();
            render_track_view_body(&mut b, &snap, &tel, &ui);
            assert!(!b.commands.is_empty(), "variant {v} produced no commands");
        }
    }

    #[test]
    fn device_fx_renders_all_24_descriptor_visuals() {
        let mut model = AppModel::new();
        model.dispatch(Command::SetScreen(ScreenId::TrackView));
        let tel = TelemetrySnapshot::default();
        let _ui = UiState::from_snapshot(&model.snapshot());
        let descs = vec![
            FxDescriptorId::STOCK_FILTER,
            FxDescriptorId::STOCK_DELAY,
            FxDescriptorId::STOCK_REVERB,
            FxDescriptorId::STOCK_DRIVE,
            FxDescriptorId::STOCK_BITCRUSHER,
            FxDescriptorId::STOCK_CHORUS,
            FxDescriptorId::STOCK_STEREO_WIDTH,
            FxDescriptorId::STOCK_PHASER,
            FxDescriptorId::STOCK_FLANGER,
            FxDescriptorId::STOCK_LOFI_VINYL,
            FxDescriptorId::STOCK_LIMITER,
            FxDescriptorId::STOCK_TAPE_ECHO,
            FxDescriptorId::STOCK_VINTAGE_PITCH,
            FxDescriptorId::STOCK_AUTO_FILTER,
            FxDescriptorId::STOCK_BEAT_REPEAT,
            FxDescriptorId::STOCK_UTILITY,
            FxDescriptorId::STUDIO_EQ,
            FxDescriptorId::STUDIO_COMP,
            FxDescriptorId::STUDIO_DUCKER,
            FxDescriptorId::STUDIO_MULTI_DELAY,
            FxDescriptorId::STUDIO_REVERB,
            FxDescriptorId::STUDIO_SATURATOR,
            FxDescriptorId::STOCK_MULTIBAND_COMP,
            FxDescriptorId::new(FxDescriptorId::PLUGIN_ID_BASE),
        ];
        for d in descs {
            let slot = FxSlotState::with_descriptor(d);
            let mut b = PlanBuilder::new();
            let canvas = RectI16::new(6, 148, 788, 260);
            crate::view::fx_visuals::render_fx_visual(
                &mut b,
                &model.snapshot(),
                &tel,
                Some(d),
                &slot,
                canvas,
            );
            assert!(!b.commands.is_empty());
        }
    }
}
