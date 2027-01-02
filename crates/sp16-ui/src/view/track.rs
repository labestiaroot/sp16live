//! Pixel-perfect `sixteen-ui` Track View (`SRC -> ADSR -> LFO -> FX1 -> FX2 -> FX3`) with
//! real PCM `Waveform`, interactive ADSR & 8-shape LFO editors, signature warm copper/amber
//! `#E68A3E` + 14% fill DSP visualizers (`sheet-09-fx-visuals.png`), embedded CLAP `BlitRgba`
//! GUI / 6-knob deck, and calm matte `FxPickerSheet`.

use sp16_core::{RackId, ScreenId, TrackId};
use sp16_model::{
    AppSnapshot, ClapPluginKind, FxDescriptorId, FxPickerTab, FxSlotState, FxSlotTarget, LfoShape,
    TrackModel, BUILTIN_FX_CATALOG, TRACK_FX_SLOT_COUNT,
};

use crate::msg::{DragKind, MidiAs1SubTab, ModSubTab, TrackChainNode, UiState};
use crate::theme::{
    format_ms, rack_color, with_alpha, ACCENT_AMBER, ACCENT_BLUE, ACCENT_GREEN, ACCENT_MOD,
    ACCENT_RED, BG_CANVAS, BG_CARD_SEL, BG_GRAPH, BG_METER_TRACK, BG_PANEL, BORDER_HAIRLINE,
    BORDER_STRONG, DSP_COPPER, DSP_COPPER_FILL, GRID_LINE, GRID_ZERO, KNOB_TRACK_BG, SHADOW_MODAL,
    SURFACE_1, SURFACE_2, SURFACE_3, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, WAVE_ROSE,
    WAVE_ROSE_FILL,
};
use crate::view::{
    compact_sample_name, fx_descriptor_display_name, fx_param_labels, fx_slot_label,
    lfo_dest_label, PlanBuilder, TelemetrySnapshot, BODY_Y,
};
use crate::{ColorRgba8, RectI16, UiIcon, UiMsg, UiTextAlign, UiTextStyle, SCREEN_W};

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

    if active_node == TrackChainNode::Lfo
        && ui.mod_subtab == ModSubTab::MidiAs1
        && matches!(
            ui.midi_as1_subtab,
            MidiAs1SubTab::MidiNote | MidiAs1SubTab::SetScale
        )
    {
        render_midi_as1_pane(b, snap, trk, ui, r_id, t_id);
        for (i, tab) in [
            ModSubTab::AmpEnvelope,
            ModSubTab::Lfo,
            ModSubTab::MidiAs1,
            ModSubTab::Motion,
            ModSubTab::Sequence,
            ModSubTab::Browse,
        ]
        .iter()
        .enumerate()
        {
            b.add_compact_target(
                RectI16::new(6 + (i as i16) * 132, BODY_Y + 332, 128, 16),
                UiMsg::SetModSubTab(*tab),
            );
        }
        if ui.midi_as1_subtab == MidiAs1SubTab::SetScale {
            b.add_compact_target(
                RectI16::new(660, BODY_Y + 12, 74, 20),
                UiMsg::OpenUtilityTab(sp16_model::UtilityTab::MidiSync),
            );
        }
        return;
    }

    // -----------------------------------------------------------------------
    // Keep 6-Node Signal Chain + [SAMPLE] actions as non-overlapping compact
    // bottom-margin targets so TRACK MENU, MOD, and DEVICE FX match livesp16
    // full-height body layouts cleanly.
    // -----------------------------------------------------------------------
    {
        let compact_y = BODY_Y + 334;
        let compact_h = 14u16;
        let compact_w = 96u16;
        let mut cx = 10i16;
        for node in TrackChainNode::ALL.iter() {
            let is_active = *node == active_node;
            let action = match *node {
                TrackChainNode::Src => UiMsg::SelectTrackChainNode(TrackChainNode::Src),
                TrackChainNode::Adsr => UiMsg::SelectTrackChainNode(TrackChainNode::Adsr),
                TrackChainNode::Lfo => UiMsg::SelectTrackChainNode(TrackChainNode::Lfo),
                TrackChainNode::Fx1 | TrackChainNode::Fx2 | TrackChainNode::Fx3 => {
                    let slot = node.fx_slot().unwrap_or(0);
                    let fx = &trk.fx_slots[usize::from(slot)];
                    if is_active || fx.is_empty() {
                        UiMsg::OpenFxPicker(FxSlotTarget::Track {
                            rack: r_id,
                            track: t_id,
                            slot,
                        })
                    } else {
                        UiMsg::SelectTrackFxSlot(slot)
                    }
                }
            };
            b.add_compact_target(RectI16::new(cx, compact_y, compact_w, compact_h), action);
            cx += compact_w as i16 + 4;
        }
        b.add_compact_target(
            RectI16::new(cx, compact_y, 96, compact_h),
            UiMsg::NavScreen(ScreenId::Sampling),
        );
    }

    // -----------------------------------------------------------------------
    // Active Module Body (y = 98..414, h = 316 px)
    // -----------------------------------------------------------------------
    match active_node {
        TrackChainNode::Src => render_src_pane(b, snap, telemetry, trk, r_id, t_id),
        TrackChainNode::Adsr => {
            render_src_underlay(b, snap, telemetry, trk, r_id, t_id);
            render_adsr_pane(b, trk);
        }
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

/// Track Overview / Track Menu: SRC node layout matching `track-menu-sample.png`.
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

    // Outer container card (fills the former chain-bar gap cleanly).
    let outer = RectI16::new(10, BODY_Y + 6, 780, 336);
    b.fill_rounded(outer, 4, BG_PANEL);
    b.stroke_rounded(outer, 4, 1, rack_color(t_id.index()));

    // Header bar (moved up inside outer card).
    let hdr = RectI16::new(16, BODY_Y + 14, 768, 38);
    b.fill_rounded(hdr, 4, SURFACE_2);
    b.stroke_rounded(hdr, 4, 1, BORDER_HAIRLINE);
    let chip = RectI16::new(22, BODY_Y + 20, 30, 24);
    let chip_col = if trk.mute { SURFACE_3 } else { ACCENT_BLUE };
    b.fill_rounded(chip, 3, chip_col);
    b.styled_text(
        chip,
        format!("{:02}", t_id.get() + 1),
        UiTextStyle::Badge,
        UiTextAlign::Center,
        if trk.mute { TEXT_MUTED } else { BG_CANVAS },
    );
    b.styled_text(
        RectI16::new(58, BODY_Y + 16, 220, 16),
        format!("{} · {}", trk.name, variant.label()),
        UiTextStyle::BodyStrong,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );
    b.styled_text(
        RectI16::new(58, BODY_Y + 32, 220, 14),
        format!(
            "R{:02}·P{:02} · TRACK MENU",
            r_id.get() + 1,
            rack.active_pattern + 1
        ),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    b.add_target(
        RectI16::new(16, BODY_Y + 14, 260, 40),
        UiMsg::OpenTrackTypePopup,
    );
    b.semantic_button(
        RectI16::new(286, BODY_Y + 14, 72, 40),
        if trk.mute { "MUTED" } else { "MUTE" },
        trk.mute,
        ACCENT_RED,
        UiMsg::ToggleTrackMute(t_id),
    );
    b.matte_button(
        RectI16::new(362, BODY_Y + 14, 96, 40),
        "BROWSE",
        true,
        UiMsg::OpenSampleBrowser,
    );
    b.matte_button(
        RectI16::new(462, BODY_Y + 14, 120, 40),
        "SAMPLING/EDIT",
        false,
        UiMsg::NavScreen(ScreenId::Sampling),
    );
    b.matte_button(
        RectI16::new(586, BODY_Y + 14, 72, 40),
        "LIVE",
        snap.playing,
        UiMsg::TogglePlay,
    );
    b.styled_text(
        RectI16::new(664, BODY_Y + 24, 112, 16),
        format!(
            "BAR {}/4 · {}FX",
            telemetry.beat.clamp(1, 4),
            trk.fx_slots.iter().filter(|s| !s.is_empty()).count()
        ),
        UiTextStyle::Caption,
        UiTextAlign::Right,
        TEXT_MUTED,
    );

    // One horizontal row: PLAYBACK | AMP ENV | LFO | DEVICE CHAIN (y=BODY_Y+60, h=196).
    let row_y = BODY_Y + 60;
    let row_h: u16 = 196;

    // PLAYBACK card (x=20, w=126).
    let play = RectI16::new(20, row_y, 126, row_h);
    b.fill_rounded(play, 4, BG_PANEL);
    b.stroke_rounded(play, 4, 1, BORDER_HAIRLINE);
    b.styled_text(
        RectI16::new(play.x + 8, play.y + 6, 100, 14),
        "PLAYBACK",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    let wave_rect = RectI16::new(play.x + 6, play.y + 24, play.w - 12, 132);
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
        wave_rect.x + 3,
        wave_rect.y + 10,
        wave_rect.w - 6,
        wave_rect.h - 16,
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
                "READY"
            } else {
                "NO SAMPLE"
            },
            UiTextStyle::Caption,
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
    b.add_drag_target(
        RectI16::new(sx.saturating_sub(10), wave_rect.y, 24, wave_rect.h),
        DragKind::WaveStartHandle,
    );
    let loop_on = trk.loop_end > trk.loop_start;
    if loop_on {
        b.fill(RectI16::new(lx, inner_wave.y, 1, inner_wave.h), ACCENT_BLUE);
        b.add_drag_target(
            RectI16::new(lx.saturating_sub(10), wave_rect.y, 24, wave_rect.h),
            DragKind::WaveLoopHandle,
        );
    }
    b.fill(RectI16::new(ex, inner_wave.y, 1, inner_wave.h), ACCENT_RED);
    b.add_drag_target(
        RectI16::new(ex.saturating_sub(10), wave_rect.y, 24, wave_rect.h),
        DragKind::WaveEndHandle,
    );
    let play_caption = if loop_on { "LOOP" } else { "1-SHOT" };
    b.styled_text(
        RectI16::new(play.x + 6, play.y + row_h as i16 - 30, play.w - 12, 16),
        play_caption,
        UiTextStyle::Badge,
        UiTextAlign::Center,
        if loop_on { ACCENT_BLUE } else { TEXT_SECONDARY },
    );
    b.add_compact_target(
        RectI16::new(play.x + 6, play.y + row_h as i16 - 34, play.w - 12, 28),
        UiMsg::ToggleTrackLoop,
    );

    // AMP ENV card (x=160, w=106).
    let amp = RectI16::new(160, row_y, 106, row_h);
    b.fill_rounded(amp, 4, BG_PANEL);
    b.stroke_rounded(amp, 4, 1, BORDER_HAIRLINE);
    b.styled_text(
        RectI16::new(amp.x + 8, amp.y + 6, amp.w - 16, 14),
        "AMP ENV",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    let amp_graph = RectI16::new(amp.x + 6, amp.y + 24, amp.w - 12, 132);
    b.fill_rounded(amp_graph, 3, BG_CANVAS);
    b.stroke_rounded(amp_graph, 3, 1, BORDER_HAIRLINE);
    render_mini_adsr(
        b,
        RectI16::new(
            amp_graph.x + 2,
            amp_graph.y + 2,
            amp_graph.w - 4,
            amp_graph.h - 4,
        ),
        trk,
    );
    b.styled_text(
        RectI16::new(amp.x + 6, amp.y + row_h as i16 - 30, amp.w - 12, 16),
        format!("A:{:.0} R:{:.0}", trk.adsr.attack_ms, trk.adsr.release_ms),
        UiTextStyle::Caption,
        UiTextAlign::Center,
        TEXT_MUTED,
    );
    b.add_target(amp, UiMsg::SelectTrackChainNode(TrackChainNode::Adsr));

    // LFO card (x=280, w=106).
    let lfo = RectI16::new(280, row_y, 106, row_h);
    b.fill_rounded(lfo, 4, BG_PANEL);
    b.stroke_rounded(lfo, 4, 1, BORDER_HAIRLINE);
    b.styled_text(
        RectI16::new(lfo.x + 8, lfo.y + 6, lfo.w - 16, 14),
        "LFO",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    let lfo_graph = RectI16::new(lfo.x + 6, lfo.y + 24, lfo.w - 12, 132);
    b.fill_rounded(lfo_graph, 3, BG_CANVAS);
    b.stroke_rounded(lfo_graph, 3, 1, BORDER_HAIRLINE);
    render_mini_lfo(
        b,
        RectI16::new(
            lfo_graph.x + 2,
            lfo_graph.y + 2,
            lfo_graph.w - 4,
            lfo_graph.h - 4,
        ),
        trk,
    );
    b.styled_text(
        RectI16::new(lfo.x + 6, lfo.y + row_h as i16 - 30, lfo.w - 12, 16),
        format!("DEPTH {:+.0}%", trk.lfo.depth * 100.0),
        UiTextStyle::Caption,
        UiTextAlign::Center,
        TEXT_MUTED,
    );
    b.add_target(lfo, UiMsg::SelectTrackChainNode(TrackChainNode::Lfo));

    // DEVICE CHAIN card (x=400, w=380).
    let chain = RectI16::new(400, row_y, 380, row_h);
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
    let slot_specs: [(i16, u8); 3] = [(408, 0), (530, 1), (652, 2)];
    for (sx, slot) in slot_specs {
        let sr = RectI16::new(sx, chain.y + 24, 116, 162);
        let fx = &trk.fx_slots[usize::from(slot)];
        let selected = trk.selected_fx_slot == slot;
        let empty = fx.is_empty();
        let card_fill = if empty {
            BG_CANVAS
        } else if selected {
            BG_CARD_SEL
        } else {
            BG_PANEL
        };
        b.fill_rounded(sr, 4, card_fill);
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
            RectI16::new(sx + 8, sr.y + 6, 40, 14),
            format!("FX{}", slot + 1),
            UiTextStyle::Caption,
            UiTextAlign::Left,
            if selected {
                ACCENT_BLUE
            } else {
                TEXT_SECONDARY
            },
        );

        let name = if empty {
            "EMPTY".to_owned()
        } else {
            fx_slot_label(snap, fx)
        };
        let status = if fx.bypassed { "BYPASSED" } else { "ACTIVE" };

        if !empty {
            let (badge, badge_col) = if fx.bypassed {
                ("BYP".to_owned(), ACCENT_AMBER)
            } else {
                ("ON".to_owned(), ACCENT_BLUE)
            };
            let pill = RectI16::new(sx + 72, sr.y + 4, 36, 16);
            b.fill_rounded(pill, 8, BG_CANVAS);
            b.stroke_rounded(pill, 8, 1, badge_col);
            b.styled_text(
                pill,
                badge,
                UiTextStyle::Caption,
                UiTextAlign::Center,
                badge_col,
            );
        }

        let icon_rect = RectI16::new(sx + 40, sr.y + 40, 36, 36);
        b.fill_rounded(icon_rect, 6, SURFACE_2);
        b.stroke_rounded(icon_rect, 6, 1, BORDER_HAIRLINE);
        let icon = if empty { UiIcon::Plus } else { UiIcon::Plug };
        b.icon(
            icon,
            icon_rect,
            if empty { TEXT_MUTED } else { ACCENT_BLUE },
        );

        b.styled_text(
            RectI16::new(sx + 6, sr.y + 96, sr.w - 12, 18),
            name,
            UiTextStyle::Badge,
            UiTextAlign::Center,
            if empty { TEXT_MUTED } else { TEXT_PRIMARY },
        );
        if !empty {
            b.styled_text(
                RectI16::new(sx + 6, sr.y + 116, sr.w - 12, 14),
                status,
                UiTextStyle::Caption,
                UiTextAlign::Center,
                TEXT_SECONDARY,
            );
        }
        // Bottom green mini-meter.
        let meter = RectI16::new(sx + 10, sr.bottom() as i16 - 18, sr.w - 20, 8);
        b.fill_rounded(meter, 3, BG_METER_TRACK);
        let meter_norm = if fx.is_empty() || fx.bypassed {
            0.0f32
        } else {
            0.72f32
        };
        let fill_w = ((f32::from(meter.w) * meter_norm).round() as u16).min(meter.w);
        if fill_w > 0 {
            let meter_col = if fx.bypassed {
                ACCENT_AMBER
            } else {
                ACCENT_GREEN
            };
            b.fill_rounded(
                RectI16::new(meter.x, meter.y, fill_w.max(2), meter.h),
                3,
                meter_col,
            );
        }

        let action = if fx.is_empty() {
            UiMsg::OpenFxPicker(FxSlotTarget::Track {
                rack: r_id,
                track: t_id,
                slot,
            })
        } else {
            UiMsg::SelectTrackFxSlot(slot)
        };
        b.add_target(sr, action);
    }

    // Bottom row inside outer card: SEQUENCE · P01 + MOTION (no overlap).
    let seq = RectI16::new(20, BODY_Y + 266, 540, 64);
    b.fill_rounded(seq, 4, SURFACE_2);
    b.stroke_rounded(seq, 4, 1, BORDER_HAIRLINE);
    b.styled_text(
        RectI16::new(seq.x + 10, seq.y + 6, 180, 14),
        format!("SEQUENCE · P{:02}", rack.active_pattern + 1),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    b.styled_text(
        RectI16::new(seq.x + 430, seq.y + 6, 100, 14),
        format!("BAR {}/1", telemetry.beat.clamp(1, 4)),
        UiTextStyle::Caption,
        UiTextAlign::Right,
        TEXT_MUTED,
    );
    let step_y = seq.y + 24;
    let step_w: u16 = 26;
    let step_h: u16 = 32;
    let gap: i16 = 2;
    let group_gap: i16 = 6;
    let playhead = telemetry.playhead_step % 16;
    for (i, st) in pat.steps.iter().take(16).enumerate() {
        let group = i / 4;
        let x = seq.x + 10 + (i as i16) * (step_w as i16 + gap) + (group as i16) * group_gap;
        let r = RectI16::new(x, step_y, step_w, step_h);
        let is_play = i as u8 == playhead && snap.playing;
        let fill = if st.active {
            with_alpha(ACCENT_RED, 180)
        } else {
            SURFACE_1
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

    let motion = RectI16::new(568, BODY_Y + 266, 212, 64);
    b.fill_rounded(motion, 4, SURFACE_2);
    b.stroke_rounded(motion, 4, 1, BORDER_HAIRLINE);
    b.styled_text(
        RectI16::new(motion.x + 10, motion.y + 6, 90, 14),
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
        RectI16::new(motion.x + 110, motion.y + 6, 92, 14),
        format!("{motion_count} PARAMS"),
        UiTextStyle::Caption,
        UiTextAlign::Right,
        TEXT_MUTED,
    );
    b.semantic_button(
        RectI16::new(motion.x + 8, motion.y + 22, 94, 40),
        "● REC",
        snap.motion_rec_armed,
        ACCENT_RED,
        UiMsg::ToggleMotionRecord,
    );
    b.matte_button(
        RectI16::new(motion.x + 108, motion.y + 22, 96, 40),
        "EDIT >",
        false,
        UiMsg::SelectTrackChainNode(TrackChainNode::Lfo),
    );
}

const CONTEXT_POPUP_SCRIM: ColorRgba8 = ColorRgba8::rgba(0, 0, 0, 165);

fn render_body_context_scrim(b: &mut PlanBuilder) {
    b.fill(
        RectI16::new(0, BODY_Y, SCREEN_W, BODY_H),
        CONTEXT_POPUP_SCRIM,
    );
}

/// Draws the SRC pane as a dimmed visual backdrop for contextual TrackView popups without
/// leaking its background touch/drag targets into the foreground popup target space.
fn render_src_underlay(
    b: &mut PlanBuilder,
    snap: &AppSnapshot,
    telemetry: &TelemetrySnapshot,
    trk: &TrackModel,
    r_id: RackId,
    t_id: TrackId,
) {
    let touch_len = b.touch_targets.len();
    let hit_len = b.hit_targets.len();
    let compact_len = b.compact_hit_targets.len();
    let drag_len = b.drag_targets.len();
    render_src_pane(b, snap, telemetry, trk, r_id, t_id);
    b.touch_targets.truncate(touch_len);
    b.hit_targets.truncate(hit_len);
    b.compact_hit_targets.truncate(compact_len);
    b.drag_targets.truncate(drag_len);
}

/// Renders Interactive Draggable ADSR Envelope Editor (`WAVE_ROSE` studio curve + A/H/D/S/R handles)
/// with a clean left info/control rail (`SETTING`, `SYNC`) mirroring `mod-amp-envelope.png`.
fn render_adsr_pane(b: &mut PlanBuilder, trk: &TrackModel) {
    render_body_context_scrim(b);
    render_adsr_editor(b, trk);
}

fn render_adsr_editor(b: &mut PlanBuilder, trk: &TrackModel) {
    let a = trk.adsr;

    // Compact contextual popup centered inside body band (y = 94..390)
    let panel = RectI16::new(110, BODY_Y + 24, 580, 296);
    b.shadow(panel, 6, 10, SHADOW_MODAL);
    b.fill_rounded(panel, 4, SURFACE_1);
    b.stroke_rounded(panel, 4, 1, BORDER_HAIRLINE);
    b.fill(
        RectI16::new(panel.x + 1, panel.y, panel.w - 2, 2),
        ACCENT_BLUE,
    );
    b.fill(
        RectI16::new(panel.x + 1, panel.y + 32, panel.w - 2, 1),
        BORDER_HAIRLINE,
    );
    b.styled_text(
        RectI16::new(panel.x + 14, panel.y + 8, 220, 18),
        "AMP ENVELOPE",
        UiTextStyle::BodyStrong,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );
    let close_r = RectI16::new(panel.right() as i16 - 48, panel.y + 2, 44, 40);
    b.styled_text(
        RectI16::new(panel.right() as i16 - 34, panel.y + 7, 24, 18),
        "×",
        UiTextStyle::BodyStrong,
        UiTextAlign::Center,
        TEXT_SECONDARY,
    );
    b.add_target(close_r, UiMsg::SelectTrackChainNode(TrackChainNode::Src));

    // Tight Left Control Column (x = 120..220, w = 100): SETTING and SYNC at inner_y + 8
    let inner_y = panel.y + 42;
    let inner_h = 296u16.saturating_sub(50);
    let setting_rect = RectI16::new(120, inner_y + 8, 100, 66);
    b.fill_rounded(setting_rect, 3, SURFACE_2);
    b.stroke_rounded(setting_rect, 3, 1, BORDER_HAIRLINE);
    b.styled_text(
        RectI16::new(
            setting_rect.x + 4,
            setting_rect.y + 24,
            setting_rect.w - 8,
            18,
        ),
        "SETTING",
        UiTextStyle::Badge,
        UiTextAlign::Center,
        TEXT_PRIMARY,
    );
    b.add_target(setting_rect, UiMsg::OpenAdsrSettingPopup);

    let sync_rect = RectI16::new(120, setting_rect.bottom() as i16 + 10, 100, 66);
    b.fill_rounded(
        sync_rect,
        3,
        if trk.lfo.sync { BG_CARD_SEL } else { SURFACE_2 },
    );
    b.stroke_rounded(
        sync_rect,
        3,
        1,
        if trk.lfo.sync {
            ACCENT_BLUE
        } else {
            BORDER_HAIRLINE
        },
    );
    b.fill(
        RectI16::new(sync_rect.x + 10, sync_rect.y + 8, sync_rect.w - 20, 2),
        if trk.lfo.sync {
            ACCENT_BLUE
        } else {
            BORDER_STRONG
        },
    );
    b.styled_text(
        RectI16::new(sync_rect.x + 4, sync_rect.y + 26, sync_rect.w - 8, 18),
        "SYNC",
        UiTextStyle::Badge,
        UiTextAlign::Center,
        if trk.lfo.sync {
            TEXT_PRIMARY
        } else {
            TEXT_SECONDARY
        },
    );
    b.add_target(sync_rect, UiMsg::ToggleLfoSync);

    // Right Deep #0E1116 ADSR Plot Cavity (x = 230..680, w = 450)
    let graph = RectI16::new(230, inner_y, 450, inner_h);
    b.fill_rounded(graph, 3, BG_GRAPH);
    b.stroke_rounded(graph, 3, 1, BORDER_HAIRLINE);

    // Subtle top-right track/envelope readout
    let caption_h: i16 = 22;
    b.styled_text(
        RectI16::new(graph.x + 10, graph.y + 4, graph.w - 20, 14),
        format!(
            "A {} · D {} · S {}% · R {}",
            format_ms(a.attack_ms),
            format_ms(a.decay_ms),
            (a.sustain * 100.0).round() as u16,
            format_ms(a.release_ms)
        ),
        UiTextStyle::Caption,
        UiTextAlign::Right,
        TEXT_MUTED,
    );

    // Plot ADSR curve & node badges strictly inside `graph.y + 30 .. graph.bottom() - 26`.
    let plot_top = graph.y + 30;
    let plot_bot = graph.y + graph.h as i16 - 24;
    let plot_bounds = RectI16::new(
        graph.x + 2,
        plot_top,
        graph.w - 4,
        (plot_bot - plot_top).max(1) as u16,
    );

    let grid_top = graph.y + caption_h + 2;
    let grid_h = (plot_bot - grid_top).max(1) as u16;
    for i in 1..4 {
        let gy = grid_top + ((i32::from(grid_h) * i) / 4) as i16;
        b.fill(RectI16::new(graph.x + 2, gy, graph.w - 4, 1), GRID_LINE);
    }
    for i in 1..5 {
        let gx = graph.x + 24 + ((i32::from(graph.w - 48) * i) / 5) as i16;
        b.fill(RectI16::new(gx, grid_top, 1, grid_h), GRID_LINE);
    }
    b.fill(
        RectI16::new(graph.x + 2, plot_bot, graph.w - 4, 1),
        GRID_ZERO,
    );

    // Peak 127 axis label & bottom time scale (0 .. 1000 ms)
    b.styled_text(
        RectI16::new(graph.x + 4, plot_top + 16, 22, 14),
        "127",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_MUTED,
    );
    const TIME_TICKS: [&str; 6] = ["0", "200ms", "400ms", "600ms", "800ms", "1000ms"];
    let tick_span = f32::from(graph.w - 68);
    for (idx, lbl) in TIME_TICKS.iter().enumerate() {
        let tx = graph.x + 12 + ((idx as f32 / 5.0) * tick_span).round() as i16;
        b.styled_text(
            RectI16::new(tx, plot_bot + 5, 48, 14),
            *lbl,
            UiTextStyle::Caption,
            UiTextAlign::Left,
            TEXT_MUTED,
        );
    }

    let pad_x: i16 = 28;
    let badge_headroom: i16 = 22;
    let top_curve_y = plot_top + badge_headroom;
    let base_y = plot_bot;
    let usable_w = f32::from(graph.w - 56);
    let usable_h = f32::from((base_y - top_curve_y).max(1));

    let atk_n = (a.attack_ms / 2_000.0).clamp(0.02, 0.25);
    let hold_n = (a.hold_ms / 1_000.0).clamp(0.02, 0.16);
    let dec_n = (a.decay_ms / 4_000.0).clamp(0.06, 0.30);
    let rel_n = (a.release_ms / 4_000.0).clamp(0.04, 0.22);

    let x0 = graph.x + pad_x;
    let x_a = x0 + (atk_n * usable_w).round() as i16;
    let x_h = x_a + (hold_n * usable_w).round() as i16;
    let x_d = x_h + (dec_n * usable_w).round() as i16;
    let rel_w = (rel_n * usable_w).round() as i16;
    let x_s = (graph.right() as i16 - pad_x - rel_w).max(x_d + 40);
    let x_r = (x_s + rel_w).min(graph.right() as i16 - pad_x);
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
    pts.push((x_h, top_curve_y));
    for i in 1..=14 {
        let t = i as f32 / 14.0;
        let shaped = (1.0 - t).powf(1.5 + a.curve * 0.8);
        let px = x_h + (f32::from(x_d - x_h) * t).round() as i16;
        let py = y_s - ((f32::from(y_s - top_curve_y)) * shaped).round() as i16;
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

    b.polyline(
        plot_bounds,
        pts,
        2,
        WAVE_ROSE,
        Some(with_alpha(WAVE_ROSE, 52)),
    );

    // Clean A / H / D / S / R node handles (strictly >= graph.y + 30)
    for (hx, hy, lbl) in [
        (x_a, top_curve_y, "A"),
        (x_h, top_curve_y, "H"),
        (x_d, y_s, "D"),
        (x_s, y_s, "S"),
        (x_r, base_y, "R"),
    ] {
        b.fill_rounded(RectI16::new(hx - 5, hy - 5, 10, 10), 5, DSP_COPPER);
        b.stroke_rounded(RectI16::new(hx - 5, hy - 5, 10, 10), 5, 1, TEXT_PRIMARY);
        b.styled_text(
            RectI16::new(hx - 10, (hy - 22).max(graph.y + 30), 20, 14),
            lbl,
            UiTextStyle::Caption,
            UiTextAlign::Center,
            TEXT_SECONDARY,
        );
    }

    b.add_drag_target(graph, DragKind::AdsrGraph);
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
        b.add_compact_target(
            RectI16::new(x, BODY_Y + 332, tab_w, 16),
            UiMsg::SetModSubTab(*tab),
        );
    }
    match ui.mod_subtab {
        ModSubTab::AmpEnvelope => {
            render_src_underlay(b, snap, telemetry, trk, r_id, t_id);
            render_adsr_mod_pane(b, trk);
        }
        ModSubTab::Lfo => {
            render_src_underlay(b, snap, telemetry, trk, r_id, t_id);
            render_lfo_pane(b, trk, telemetry);
        }
        ModSubTab::MidiAs1 => render_midi_as1_pane(b, snap, trk, ui, r_id, t_id),
        ModSubTab::Motion => render_motion_mod_pane(b, snap, telemetry, ui, trk),
        ModSubTab::Sequence => render_sequence_mod_pane(b, snap, telemetry, ui, trk),
        ModSubTab::Browse => render_browse_mod_pane(b, snap, trk, r_id, t_id),
    }
}

fn render_adsr_mod_pane(b: &mut PlanBuilder, trk: &TrackModel) {
    render_body_context_scrim(b);
    render_adsr_editor(b, trk);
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
fn midi_cc_slot_label(bank: &str, index: usize, cc: u8) -> String {
    let name = match (bank, index) {
        ("CC1", 0) => "CUTOFF",
        ("CC1", 1) => "RES",
        ("CC1", 2) => "ENV",
        ("CC1", 3) => "DECAY",
        ("CC1", 4) => "SEND A",
        ("CC1", 5) => "SEND B",
        ("CC2", 0) => "ATTACK",
        ("CC2", 1) => "HOLD",
        ("CC2", 2) => "SUSTAIN",
        ("CC2", 3) => "RELEASE",
        ("CC2", 4) => "LFO RATE",
        ("CC2", 5) => "LFO DEPTH",
        _ => "CC",
    };
    let _ = cc;
    name.to_owned()
}

fn render_midi_cc_bank_grid(
    b: &mut PlanBuilder,
    _rect: RectI16,
    bank: &str,
    ccs: &[u8],
    active_cc: u8,
) {
    let panel = RectI16::new(44, BODY_Y + 4, 712, 334);
    b.fill_rounded(panel, 4, SURFACE_1);
    b.stroke_rounded(panel, 4, 1, BORDER_HAIRLINE);
    b.fill(RectI16::new(panel.x, panel.y, panel.w, 2), ACCENT_BLUE);

    let header = if bank == "CC1" {
        "MIDI CC1"
    } else {
        "MIDI CC2"
    };
    b.styled_text(
        RectI16::new(60, BODY_Y + 14, 120, 18),
        header,
        UiTextStyle::BodyStrong,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );
    let close = RectI16::new(728, BODY_Y + 10, 20, 20);
    b.fill_rounded(close, 3, SURFACE_2);
    b.stroke_rounded(close, 3, 1, BORDER_HAIRLINE);
    b.styled_text(
        close,
        "×",
        UiTextStyle::BodyStrong,
        UiTextAlign::Center,
        TEXT_SECONDARY,
    );

    let cols: i16 = 6;
    let gap: i16 = 6;
    let col_w: u16 = 110;
    let x0: i16 = 54;
    let y: i16 = BODY_Y + 46;
    let h: u16 = 280;
    for col in 0..cols {
        let idx = col as usize;
        let Some(&cc) = ccs.get(idx) else {
            continue;
        };
        let x = x0 + col * (col_w as i16 + gap);
        let card = RectI16::new(x, y, col_w, h);
        let is_active = cc == active_cc;
        b.fill_rounded(card, 4, BG_PANEL);
        b.stroke_rounded(card, 4, 1, BORDER_HAIRLINE);
        b.styled_text(
            RectI16::new(x + 8, y + 10, 54, 16),
            format!("CC{}", cc),
            UiTextStyle::Caption,
            UiTextAlign::Left,
            TEXT_MUTED,
        );
        let pill = RectI16::new(x + col_w as i16 - 40, y + 8, 32, 18);
        b.fill_rounded(pill, 8, SURFACE_3);
        b.stroke_rounded(pill, 8, 1, BORDER_HAIRLINE);
        b.styled_text(
            pill,
            if is_active { "ON" } else { "RDY" },
            UiTextStyle::Caption,
            UiTextAlign::Center,
            TEXT_SECONDARY,
        );
        b.styled_text(
            RectI16::new(x + 8, y + 40, col_w.saturating_sub(16), 18),
            midi_cc_slot_label(bank, idx, cc),
            UiTextStyle::Badge,
            UiTextAlign::Left,
            TEXT_PRIMARY,
        );
        b.styled_text(
            RectI16::new(x + 8, y + 62, col_w.saturating_sub(16), 16),
            if is_active { "ACTIVE" } else { "READY" },
            UiTextStyle::Caption,
            UiTextAlign::Left,
            TEXT_SECONDARY,
        );
        let value = format!("{}", cc.min(127));
        b.styled_text(
            RectI16::new(x + 8, y + 100, col_w.saturating_sub(16), 28),
            value,
            UiTextStyle::Value,
            UiTextAlign::Center,
            TEXT_PRIMARY,
        );
        if is_active {
            b.styled_text(
                RectI16::new(x + 8, y + h as i16 - 28, col_w.saturating_sub(16), 14),
                "ACTIVE",
                UiTextStyle::Caption,
                UiTextAlign::Center,
                TEXT_MUTED,
            );
        }
    }
}

fn render_midi_as1_pane(
    b: &mut PlanBuilder,
    snap: &AppSnapshot,
    trk: &TrackModel,
    ui: &UiState,
    r_id: RackId,
    t_id: TrackId,
) {
    let m = &trk.midi_track;
    let root = [
        "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
    ][usize::from(snap.scale_chord.root_note % 12)];

    match ui.midi_as1_subtab {
        MidiAs1SubTab::MidiNote => {
            b.fill(RectI16::new(0, BODY_Y, SCREEN_W, 350), BG_CANVAS);
            let tab_y = BODY_Y + 312;
            let tab_h: u16 = 16;
            let tab_w: u16 = 96;
            let gap: i16 = 4;
            for (i, tab) in MidiAs1SubTab::ALL.iter().enumerate() {
                let rect =
                    RectI16::new(10 + (i as i16) * (tab_w as i16 + gap), tab_y, tab_w, tab_h);
                b.add_compact_target(rect, UiMsg::SetMidiAs1SubTab(*tab));
            }
            let util_rect = RectI16::new(420, tab_y, 150, tab_h);
            b.add_compact_target(
                util_rect,
                UiMsg::OpenUtilityTab(sp16_model::UtilityTab::MidiSync),
            );

            b.styled_text(
                RectI16::new(18, BODY_Y + 18, 40, 14),
                "C4",
                UiTextStyle::Caption,
                UiTextAlign::Left,
                TEXT_SECONDARY,
            );
            b.styled_text(
                RectI16::new(412, BODY_Y + 18, 40, 14),
                "C5",
                UiTextStyle::Caption,
                UiTextAlign::Left,
                TEXT_SECONDARY,
            );

            let key_top = BODY_Y + 50;
            let key_h: u16 = 215;
            let white_w: u16 = 54;
            let white_gap: i16 = 2;
            let white_names = [
                "C4", "D4", "E4", "F4", "G4", "A4", "B4", "C5", "D5", "E5", "F5", "G5", "A5", "B5",
            ];
            for (i, name) in white_names.iter().enumerate() {
                let x = 10 + (i as i16) * (white_w as i16 + white_gap);
                let rect = RectI16::new(x, key_top, white_w, key_h);
                let is_c5 = i == 7;
                b.fill_rounded(rect, 2, if is_c5 { ACCENT_MOD } else { TEXT_PRIMARY });
                b.stroke_rounded(
                    rect,
                    2,
                    if is_c5 { 2 } else { 1 },
                    if is_c5 { ACCENT_BLUE } else { BG_CANVAS },
                );
                b.styled_text(
                    RectI16::new(x, key_top + key_h as i16 - 22, white_w, 16),
                    *name,
                    UiTextStyle::Caption,
                    UiTextAlign::Center,
                    BG_CANVAS,
                );
                if is_c5 {
                    let badge = RectI16::new(x + 18, key_top + 170, 18, 14);
                    b.fill_rounded(badge, 3, BG_CANVAS);
                    b.styled_text(
                        badge,
                        "1",
                        UiTextStyle::Caption,
                        UiTextAlign::Center,
                        TEXT_PRIMARY,
                    );
                }
            }
            let black_after = [0i16, 1, 3, 4, 5, 7, 8, 10, 11, 12];
            for k in black_after {
                let x = 10 + (k + 1) * (white_w as i16 + white_gap) - 17;
                let rect = RectI16::new(x, key_top, 32, 118);
                b.fill_rounded(rect, 2, SURFACE_2);
                b.stroke_rounded(rect, 2, 1, BG_CANVAS);
            }

            let mini_x: i16 = 50;
            let mini_y: i16 = 370;
            let mini_key_w: u16 = 9;
            let mini_gap: i16 = 1;
            let mini_h: u16 = 22;
            for i in 0..70i16 {
                let x = mini_x + i * (mini_key_w as i16 + mini_gap);
                let is_c5 = i == 35;
                b.fill(
                    RectI16::new(x, mini_y, mini_key_w, mini_h),
                    if is_c5 { ACCENT_MOD } else { TEXT_SECONDARY },
                );
            }
            for i in 0..70i16 {
                let in_oct = i % 7;
                let has_black = matches!(in_oct, 0 | 1 | 3 | 4 | 5);
                if has_black && i < 69 {
                    let x = mini_x + i * (mini_key_w as i16 + mini_gap) + 6;
                    b.fill(RectI16::new(x, mini_y, 6, 18), SURFACE_1);
                }
            }
            b.stroke_rounded(RectI16::new(330, mini_y - 2, 140, 36), 2, 2, TEXT_PRIMARY);
            b.styled_text(
                RectI16::new(30, mini_y + 40, 16, 16),
                "<",
                UiTextStyle::Caption,
                UiTextAlign::Center,
                TEXT_SECONDARY,
            );
            b.styled_text(
                RectI16::new(754, mini_y + 40, 16, 16),
                ">",
                UiTextStyle::Caption,
                UiTextAlign::Center,
                TEXT_SECONDARY,
            );

            let _ = (snap, trk, r_id, t_id);
        }
        MidiAs1SubTab::Cc1 => {
            render_midi_cc_bank_grid(
                b,
                RectI16::new(44, BODY_Y + 4, 712, 334),
                "CC1",
                &m.cc_map,
                m.cc_bank2.first().copied().unwrap_or(0),
            );
            let tab_y = BODY_Y + 312;
            for (i, tab) in MidiAs1SubTab::ALL.iter().enumerate() {
                let tab_rect = RectI16::new(10 + (i as i16) * 100, tab_y, 96, 16);
                b.add_compact_target(tab_rect, UiMsg::SetMidiAs1SubTab(*tab));
            }
            b.add_compact_target(
                RectI16::new(420, tab_y, 150, 16),
                UiMsg::OpenUtilityTab(sp16_model::UtilityTab::MidiSync),
            );
            b.styled_text(
                RectI16::new(180, BODY_Y + 14, 360, 18),
                format!(
                    "CC1 (BANK MSB): {} · NOTE {} · VEL 100 · CHORD {} · CH {}",
                    m.bank_msb.unwrap_or(0),
                    m.program_change.unwrap_or(0),
                    snap.scale_chord.chord_mode.label(),
                    m.midi_channel
                ),
                UiTextStyle::Caption,
                UiTextAlign::Left,
                TEXT_SECONDARY,
            );
        }
        MidiAs1SubTab::Cc2 => {
            render_midi_cc_bank_grid(
                b,
                RectI16::new(44, BODY_Y + 4, 712, 334),
                "CC2",
                &m.cc_bank2,
                m.cc_map.first().copied().unwrap_or(0),
            );
            let tab_y = BODY_Y + 312;
            for (i, tab) in MidiAs1SubTab::ALL.iter().enumerate() {
                let tab_rect = RectI16::new(10 + (i as i16) * 100, tab_y, 96, 16);
                b.add_compact_target(tab_rect, UiMsg::SetMidiAs1SubTab(*tab));
            }
            b.add_compact_target(
                RectI16::new(420, tab_y, 150, 16),
                UiMsg::OpenUtilityTab(sp16_model::UtilityTab::MidiSync),
            );
            b.styled_text(
                RectI16::new(180, BODY_Y + 14, 360, 18),
                format!(
                    "CC2 (BANK LSB): {} · NOTE {} · VEL 100 · CHORD {} · CH {}",
                    m.bank_lsb.unwrap_or(0),
                    m.program_change.unwrap_or(0),
                    snap.scale_chord.chord_mode.label(),
                    m.midi_channel
                ),
                UiTextStyle::Caption,
                UiTextAlign::Left,
                TEXT_SECONDARY,
            );
        }
        MidiAs1SubTab::SetScale => {
            b.fill(RectI16::new(0, BODY_Y, SCREEN_W, 350), BG_CANVAS);
            let panel = RectI16::new(54, BODY_Y + 8, 692, 334);
            b.fill_rounded(panel, 4, SURFACE_1);
            b.stroke_rounded(panel, 4, 1, BORDER_HAIRLINE);
            b.fill(RectI16::new(panel.x, panel.y, panel.w, 2), ACCENT_BLUE);
            b.styled_text(
                RectI16::new(68, BODY_Y + 16, 120, 18),
                "SET SCALE",
                UiTextStyle::BodyStrong,
                UiTextAlign::Left,
                TEXT_PRIMARY,
            );
            let tab_y = BODY_Y + 312;
            let tab_w: u16 = 90;
            let tab_h: u16 = 16;
            for (i, tab) in MidiAs1SubTab::ALL.iter().enumerate() {
                let rect = RectI16::new(320 + (i as i16) * (tab_w as i16 + 4), tab_y, tab_w, tab_h);
                b.add_compact_target(rect, UiMsg::SetMidiAs1SubTab(*tab));
            }

            let scale_rect = RectI16::new(62, BODY_Y + 46, 106, 72);
            b.fill_rounded(scale_rect, 4, SURFACE_2);
            b.stroke_rounded(scale_rect, 4, 1, ACCENT_BLUE);
            b.styled_text(
                RectI16::new(scale_rect.x + 8, scale_rect.y + 8, scale_rect.w - 16, 14),
                "SCALE",
                UiTextStyle::Caption,
                UiTextAlign::Left,
                TEXT_SECONDARY,
            );
            b.styled_text(
                RectI16::new(scale_rect.x + 8, scale_rect.y + 30, scale_rect.w - 16, 22),
                snap.scale_chord.scale.label(),
                UiTextStyle::BodyStrong,
                UiTextAlign::Left,
                TEXT_PRIMARY,
            );
            b.add_target(scale_rect, UiMsg::OpenScalePopup);

            b.styled_text(
                RectI16::new(62, BODY_Y + 130, 106, 16),
                format!("ROOT {}", root),
                UiTextStyle::Caption,
                UiTextAlign::Left,
                TEXT_SECONDARY,
            );
            b.styled_text(
                RectI16::new(62, BODY_Y + 150, 106, 16),
                format!("CHORD {}", snap.scale_chord.chord_mode.label()),
                UiTextStyle::Caption,
                UiTextAlign::Left,
                TEXT_MUTED,
            );

            let dark_rose = crate::ColorRgba8::rgb(97, 52, 65);
            let grid_x: i16 = 176;
            let grid_y: i16 = BODY_Y + 46;
            let cell_w: u16 = 42;
            let cell_h: u16 = 22;
            let cell_gap: i16 = 2;
            for row in 0..13i16 {
                for col in 0..4i16 {
                    let x = grid_x + col * (cell_w as i16 + cell_gap);
                    let y = grid_y + row * (cell_h as i16 + cell_gap);
                    let rect = RectI16::new(x, y, cell_w, cell_h);
                    let octave_row = 12 - row;
                    let is_c = octave_row % 4 == 0;
                    let is_root = octave_row == 5 && col == 0;
                    let fill = if is_root {
                        TEXT_PRIMARY
                    } else if is_c && col == 0 {
                        ACCENT_MOD
                    } else {
                        dark_rose
                    };
                    b.fill_rounded(rect, 2, fill);
                    b.stroke_rounded(rect, 2, 1, BORDER_HAIRLINE);
                    if col == 0 {
                        let label = format!("C{}", octave_row - 1);
                        b.styled_text(
                            RectI16::new(x + 2, y + 4, cell_w - 4, 12),
                            label,
                            UiTextStyle::Caption,
                            UiTextAlign::Center,
                            if is_root { BG_CANVAS } else { TEXT_PRIMARY },
                        );
                    }
                }
            }
            let frame_w = ((cell_w as i16 + cell_gap) * 4 - cell_gap + 2).max(0) as u16;
            let frame_h = ((cell_h as i16 + cell_gap) * 4 - cell_gap + 2).max(0) as u16;
            let frame = RectI16::new(
                grid_x - 1,
                grid_y + 4 * (cell_h as i16 + cell_gap) - 1,
                frame_w,
                frame_h,
            );
            b.stroke_rounded(frame, 2, 1, TEXT_PRIMARY);

            let pad_names = [
                ["C5", "C#5", "D5", "D#5"],
                ["E5", "F5", "F#5", "G5"],
                ["G#5", "A5", "A#5", "B5"],
                ["C6", "C#6", "D6", "D#6"],
            ];
            let pad_x0: i16 = 364;
            let pad_y0: i16 = BODY_Y + 46;
            let pad_w: u16 = 86;
            let pad_h: u16 = 66;
            let pad_gap: i16 = 8;
            for row in 0..4i16 {
                for col in 0..4i16 {
                    let name = pad_names[row as usize][col as usize];
                    let draw_row = 3 - row;
                    let x = pad_x0 + col * (pad_w as i16 + pad_gap);
                    let y = pad_y0 + draw_row * (pad_h as i16 + pad_gap);
                    let rect = RectI16::new(x, y, pad_w, pad_h);
                    let is_root_pad = name == "C5";
                    let is_top_left = name == "C6";
                    let fill = if is_root_pad {
                        TEXT_PRIMARY
                    } else if is_top_left {
                        ACCENT_MOD
                    } else {
                        dark_rose
                    };
                    b.fill_rounded(rect, 4, fill);
                    b.stroke_rounded(
                        rect,
                        4,
                        if is_root_pad { 2 } else { 1 },
                        if is_root_pad {
                            ACCENT_BLUE
                        } else {
                            BORDER_HAIRLINE
                        },
                    );
                    let label_col = if is_root_pad || is_top_left {
                        BG_CANVAS
                    } else {
                        TEXT_PRIMARY
                    };
                    b.styled_text(
                        RectI16::new(x + 8, y + 10, pad_w - 16, 18),
                        name,
                        UiTextStyle::BodyStrong,
                        UiTextAlign::Left,
                        label_col,
                    );
                    if is_root_pad {
                        b.styled_text(
                            RectI16::new(x + 8, y + 38, pad_w - 16, 14),
                            "ROOT · PAD 1",
                            UiTextStyle::Caption,
                            UiTextAlign::Left,
                            BG_CANVAS,
                        );
                    }
                }
            }
            let _ = (trk, r_id, t_id);
        }
    }
}
fn render_motion_mod_pane(
    b: &mut PlanBuilder,
    snap: &AppSnapshot,
    _telemetry: &TelemetrySnapshot,
    ui: &UiState,
    trk: &TrackModel,
) {
    let rack = &snap.racks[snap.focus.focused_rack.index()];
    let pat = trk.pattern_or_default(rack.active_pattern);
    let page = snap.focus.rack_layer.as_u8() & 0x03;
    let rack_no = snap.focus.focused_rack.index() + 1;
    let track_no = snap.focus.selected_track.index() + 1;
    let any_enabled = pat.motion_enabled.iter().any(|&e| e);
    let lane_idx = (ui.seq_motion_lane as usize).min(pat.motion_lanes.len().saturating_sub(1));
    let lane_label = if any_enabled {
        format!("L{}", lane_idx + 1)
    } else {
        "NO LANES".to_owned()
    };

    let ty = BODY_Y + 4;
    let th: u16 = 28;
    b.fill_rounded(RectI16::new(8, ty, 54, th), 4, ACCENT_MOD);
    b.styled_text(
        RectI16::new(8, ty, 54, th),
        format!("R{rack_no:02} T{track_no:02}"),
        UiTextStyle::Caption,
        UiTextAlign::Center,
        BG_CANVAS,
    );

    b.matte_button_compact(RectI16::new(66, ty, 34, th), "TRK", true, UiMsg::NoOp);
    b.matte_button_compact(RectI16::new(103, ty, 34, th), "RCK", false, UiMsg::NoOp);
    b.matte_button_compact(RectI16::new(140, ty, 34, th), "SND", false, UiMsg::NoOp);
    b.matte_button_compact(RectI16::new(178, ty, 58, th), "BAR 1/1", false, UiMsg::NoOp);

    let lane_prev = lane_idx.saturating_sub(1) as u8;
    let lane_next = (lane_idx + 1).min(pat.motion_lanes.len().saturating_sub(1)) as u8;
    b.matte_button_compact(
        RectI16::new(240, ty, 24, th),
        "<",
        false,
        UiMsg::SelectMotionLane(lane_prev),
    );
    b.fill_rounded(RectI16::new(267, ty, 74, th), 4, SURFACE_2);
    b.stroke_rounded(RectI16::new(267, ty, 74, th), 4, 1, BORDER_HAIRLINE);
    b.styled_text(
        RectI16::new(267, ty, 74, th),
        lane_label,
        UiTextStyle::Caption,
        UiTextAlign::Center,
        if any_enabled {
            TEXT_PRIMARY
        } else {
            TEXT_MUTED
        },
    );
    b.matte_button_compact(
        RectI16::new(344, ty, 24, th),
        ">",
        false,
        UiMsg::SelectMotionLane(lane_next),
    );

    let add_rect = RectI16::new(370, ty, 92, th);
    b.fill_rounded(add_rect, 4, SURFACE_2);
    b.stroke_rounded(add_rect, 4, 1, ACCENT_BLUE);
    b.styled_text(
        RectI16::new(
            add_rect.x + 4,
            add_rect.y + 2,
            add_rect.w - 8,
            add_rect.h - 4,
        ),
        "ADD PARAM",
        UiTextStyle::Badge,
        UiTextAlign::Center,
        TEXT_PRIMARY,
    );
    b.add_compact_target(add_rect, UiMsg::OpenMotionParamPopup);

    b.matte_button_compact(
        RectI16::new(466, ty, 78, th),
        "CLR STEP",
        false,
        UiMsg::NoOp,
    );
    b.matte_button_compact(RectI16::new(548, ty, 70, th), "CLEAR", false, UiMsg::NoOp);
    b.matte_button_compact(RectI16::new(622, ty, 74, th), "CLR ALL", false, UiMsg::NoOp);

    b.semantic_button_compact(
        RectI16::new(700, ty, 92, th),
        "● REC",
        snap.motion_rec_armed,
        ACCENT_RED,
        UiMsg::ToggleMotionRecord,
    );

    let panel = RectI16::new(8, BODY_Y + 38, 784, 304);
    b.fill(panel, BG_CANVAS);
    b.stroke_rounded(panel, 0, 1, BORDER_HAIRLINE);
    if !any_enabled {
        b.styled_text(
            RectI16::new(panel.x, panel.y + 124, panel.w, 20),
            "NO MOTION ON THIS TRACK",
            UiTextStyle::BodyStrong,
            UiTextAlign::Center,
            TEXT_SECONDARY,
        );
        b.styled_text(
            RectI16::new(panel.x, panel.y + 148, panel.w, 16),
            "Enable REC and turn a knob while playing, or tap ADD PARAM to draw",
            UiTextStyle::Caption,
            UiTextAlign::Center,
            TEXT_MUTED,
        );
    } else {
        super::sequencer::render_motion_lane_editor_pub(b, pat, page, ui.seq_motion_lane, panel);
    }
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
    let panel = RectI16::new(10, BODY_Y + 8, 780, 286);
    b.fill(panel, BG_PANEL);
    b.stroke_rounded(panel, 0, 1, BORDER_HAIRLINE);

    let page_base = (ui.seq_selected_step / 16) * 16;
    for i in 0..16u8 {
        let abs = page_base + i;
        let step = &pat.steps[usize::from(abs.min(63))];
        let x = 44 + (i as i16) * 44;
        let caption = RectI16::new(x, BODY_Y + 20, 34, 16);
        let step_no = i + 1;
        if matches!(step_no, 1 | 5 | 9 | 13) {
            b.stroke_rounded(caption, 0, 1, BORDER_STRONG);
        }
        b.styled_text(
            caption,
            format!("{step_no}"),
            UiTextStyle::Caption,
            UiTextAlign::Center,
            if step.active {
                TEXT_PRIMARY
            } else {
                TEXT_SECONDARY
            },
        );

        let bar = RectI16::new(x, BODY_Y + 44, 34, 78);
        let fill = if step.active { ACCENT_MOD } else { SURFACE_2 };
        b.fill_rounded(bar, 3, fill);
        b.stroke_rounded(bar, 3, 1, BORDER_HAIRLINE);
        b.add_compact_target(
            bar,
            UiMsg::Surface(sp16_core::SurfaceAction::ToggleStep {
                step: sp16_core::StepIdx::clamped(i),
            }),
        );
    }

    let timeline_y = BODY_Y + 258;
    b.fill(
        RectI16::new(panel.x + 8, timeline_y, panel.w - 16, 1),
        BORDER_HAIRLINE,
    );
    for beat in 0..4i16 {
        let x = 44 + beat * (44 * 4);
        let label = format!("1.{}", beat + 1);
        b.styled_text(
            RectI16::new(x, BODY_Y + 264, 34, 12),
            label,
            UiTextStyle::Caption,
            UiTextAlign::Center,
            TEXT_MUTED,
        );
    }
    for i in 0..16u8 {
        let abs = page_base + i;
        let step = &pat.steps[usize::from(abs.min(63))];
        if step.active {
            let x = 44 + (i as i16) * 44 + 16;
            b.fill(RectI16::new(x, timeline_y - 40, 2, 40), ACCENT_MOD);
        }
    }

    let row_y = BODY_Y + 298;
    let row_h = 42u16;

    let full = RectI16::new(10, row_y, 88, row_h);
    b.fill_rounded(full, 2, crate::theme::BG_CARD_ACTIVE);
    b.stroke_rounded(full, 2, 1, BORDER_HAIRLINE);
    b.fill(RectI16::new(full.x, full.y, full.w, 2), ACCENT_BLUE);
    b.styled_text(
        full,
        "FULL",
        UiTextStyle::BodyStrong,
        UiTextAlign::Center,
        TEXT_PRIMARY,
    );
    b.add_compact_target(full, UiMsg::NavScreen(ScreenId::Sequencer));

    let half = RectI16::new(100, row_y, 88, row_h);
    b.matte_button(half, "HALF", false, UiMsg::NavScreen(ScreenId::Sequencer));

    let param = RectI16::new(190, row_y, 88, row_h);
    b.matte_button(param, "PARAM", false, UiMsg::NavScreen(ScreenId::Sequencer));

    let rand = RectI16::new(284, row_y, 86, row_h);
    b.fill_rounded(rand, 2, ACCENT_BLUE);
    b.stroke_rounded(rand, 2, 1, ACCENT_BLUE);
    b.styled_text(
        rand,
        "RAND SLICES",
        UiTextStyle::BodyStrong,
        UiTextAlign::Center,
        BG_CANVAS,
    );
    b.add_compact_target(rand, UiMsg::NoOp);

    let bar = RectI16::new(376, row_y, 84, row_h);
    b.matte_button(bar, "BAR 1/1", false, UiMsg::NoOp);

    let clear = RectI16::new(466, row_y, 160, row_h);
    b.matte_button(clear, "CLEAR TRIGGERS", false, UiMsg::ClearTrackPattern);

    let quant = RectI16::new(632, row_y, 158, row_h);
    b.matte_button(quant, "QUANTIZE", false, UiMsg::NoOp);
    let _ = telemetry;
}

fn render_browse_mod_pane(
    b: &mut PlanBuilder,
    snap: &AppSnapshot,
    trk: &TrackModel,
    r_id: RackId,
    t_id: TrackId,
) {
    let win = RectI16::new(54, BODY_Y + 4, 692, 340);
    b.fill_rounded(win, 4, BG_PANEL);
    b.stroke_rounded(win, 4, 1, BORDER_HAIRLINE);
    b.fill(RectI16::new(win.x + 1, win.y, win.w - 2, 2), ACCENT_BLUE);

    let header = RectI16::new(win.x, BODY_Y + 6, win.w, 28);
    b.styled_text(
        RectI16::new(header.x + 12, header.y + 6, 120, 16),
        "BROWSE",
        UiTextStyle::BodyStrong,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );
    let close = RectI16::new(win.right() as i16 - 36, header.y + 2, 24, 24);
    b.styled_text(
        close,
        "X",
        UiTextStyle::BodyStrong,
        UiTextAlign::Center,
        TEXT_SECONDARY,
    );
    b.add_compact_target(close, UiMsg::SelectTrackChainNode(TrackChainNode::Src));
    b.fill(
        RectI16::new(win.x + 1, header.bottom() as i16, win.w - 2, 1),
        BORDER_HAIRLINE,
    );

    let sidebar_x = 64i16;
    let sidebar_w = 102u16;
    let btn_h = 44u16;
    let gap = 4i16;
    let start_y = BODY_Y + 42;
    let labels = [
        "FOLDER",
        "PREVIEW",
        "SETTING",
        "ASSIGNED SAMPLE",
        "UNLOAD",
        "DELETE",
    ];
    for (i, label) in labels.iter().enumerate() {
        let y = start_y + (i as i16) * (btn_h as i16 + gap);
        let r = RectI16::new(sidebar_x, y, sidebar_w, btn_h);
        let preview = *label == "PREVIEW";
        b.fill_rounded(r, 3, if preview { BG_CARD_SEL } else { SURFACE_2 });
        b.stroke_rounded(
            r,
            3,
            1,
            if preview {
                ACCENT_BLUE
            } else {
                BORDER_HAIRLINE
            },
        );
        if preview {
            b.fill(RectI16::new(r.x + 1, r.y, r.w - 2, 2), ACCENT_BLUE);
        }
        let text_color = if *label == "DELETE" {
            ACCENT_RED
        } else {
            TEXT_PRIMARY
        };
        b.styled_text(
            r,
            *label,
            UiTextStyle::Caption,
            UiTextAlign::Center,
            text_color,
        );
        let msg = match *label {
            "FOLDER" => UiMsg::OpenSampleBrowser,
            "PREVIEW" => UiMsg::ToggleBrowserPreview,
            "SETTING" => UiMsg::NoOp,
            "ASSIGNED SAMPLE" => UiMsg::NoOp,
            "UNLOAD" => UiMsg::NoOp,
            "DELETE" => UiMsg::NoOp,
            _ => UiMsg::NoOp,
        };
        b.add_target(r, msg);
    }

    let list = RectI16::new(176, BODY_Y + 42, 560, 292);
    b.fill_rounded(list, 3, BG_CANVAS);
    b.stroke_rounded(list, 3, 1, BORDER_HAIRLINE);
    let list_header = RectI16::new(list.x, list.y, list.w, 24);
    b.fill_rounded(list_header, 3, BG_PANEL);
    b.fill(
        RectI16::new(list.x, list_header.bottom() as i16 - 1, list.w, 1),
        BORDER_HAIRLINE,
    );
    b.styled_text(
        RectI16::new(list.x + 10, list.y + 5, 120, 14),
        "FOLDER",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    b.styled_text(
        RectI16::new(list.right() as i16 - 52, list.y + 5, 40, 14),
        "A-Z",
        UiTextStyle::Caption,
        UiTextAlign::Right,
        TEXT_SECONDARY,
    );

    let row_h = 28i16;
    let rows_y = list.y + 28;
    let max_rows = 8usize;
    let entries = &snap.sample_browser.entries;
    let selected = snap.sample_browser.cursor;
    for i in 0..max_rows {
        let y = rows_y + (i as i16) * row_h;
        let row = RectI16::new(list.x + 4, y, list.w - 8, row_h as u16 - 2);
        let is_sel = i < entries.len() && i == selected;
        let fill = if is_sel {
            with_alpha(ACCENT_BLUE, 48)
        } else if i % 2 == 0 {
            BG_PANEL
        } else {
            SURFACE_2
        };
        b.fill_rounded(row, 2, fill);
        if is_sel {
            b.stroke_rounded(row, 2, 1, ACCENT_BLUE);
        }
        let (name, is_dir) = if i < entries.len() {
            (entries[i].name.clone(), entries[i].is_dir)
        } else if i == 0 && entries.is_empty() {
            (
                format!(
                    "{}  (R{:02} T{:02})",
                    compact_sample_name(&trk.sample_id, 34),
                    r_id.get() + 1,
                    t_id.get() + 1
                ),
                false,
            )
        } else {
            (String::new(), false)
        };
        if is_dir || (entries.is_empty() && i < 8) {
            b.icon(
                UiIcon::Folder,
                RectI16::new(row.x + 8, row.y + 6, 14, 14),
                if is_sel { ACCENT_BLUE } else { TEXT_SECONDARY },
            );
        }
        if !name.is_empty() {
            b.styled_text(
                RectI16::new(row.x + 28, row.y + 6, row.w - 36, 14),
                name,
                UiTextStyle::Caption,
                UiTextAlign::Left,
                if is_sel { TEXT_PRIMARY } else { TEXT_SECONDARY },
            );
        }
        if i < entries.len() {
            b.add_compact_target(row, UiMsg::SelectBrowserCursor(i));
        }
    }
}

/// Renders Interactive 8-Shape LFO Waveform Graph + Left Controls Rail + 4-Slot Mod Matrix
/// mirroring `mod-lfo.png`.
fn render_lfo_pane(b: &mut PlanBuilder, trk: &TrackModel, telemetry: &TelemetrySnapshot) {
    render_body_context_scrim(b);
    let lfo = trk.lfo;

    // Compact contextual popup centered inside body band (y = 94..390)
    let panel = RectI16::new(110, BODY_Y + 24, 580, 296);
    b.shadow(panel, 6, 10, SHADOW_MODAL);
    b.fill_rounded(panel, 4, SURFACE_1);
    b.stroke_rounded(panel, 4, 1, BORDER_HAIRLINE);
    b.fill(
        RectI16::new(panel.x + 1, panel.y, panel.w - 2, 2),
        ACCENT_BLUE,
    );
    b.fill(
        RectI16::new(panel.x + 1, panel.y + 32, panel.w - 2, 1),
        BORDER_HAIRLINE,
    );
    b.styled_text(
        RectI16::new(panel.x + 14, panel.y + 8, 180, 18),
        "LFO",
        UiTextStyle::BodyStrong,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );
    b.styled_text(
        RectI16::new(panel.right() as i16 - 34, panel.y + 7, 24, 18),
        "×",
        UiTextStyle::BodyStrong,
        UiTextAlign::Center,
        TEXT_SECONDARY,
    );
    b.add_target(
        RectI16::new(panel.right() as i16 - 48, panel.y + 2, 44, 40),
        UiMsg::SelectTrackChainNode(TrackChainNode::Src),
    );

    let inner_y = panel.y + 42;
    let rail_x = 120i16;
    let card_w = 100u16;
    let card_h = 46u16;
    let card_gap = 4i16;

    // 1. Tight Left Controls Column (x = 120..220): SETTING, SYNC, DESTINATION, SHAPE
    let mode_r = RectI16::new(rail_x, inner_y + 8, card_w, card_h);
    b.fill_rounded(mode_r, 4, SURFACE_2);
    b.stroke_rounded(mode_r, 4, 1, BORDER_HAIRLINE);
    b.styled_text(
        RectI16::new(mode_r.x + 8, mode_r.y + 4, mode_r.w - 16, 12),
        "SETTING",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    b.styled_text(
        RectI16::new(mode_r.x + 8, mode_r.y + 22, mode_r.w - 16, 18),
        format!("PHASE {}°", lfo.phase_deg),
        UiTextStyle::Badge,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );
    b.add_target(mode_r, UiMsg::CycleLfoMode);

    let sync_r = RectI16::new(rail_x, mode_r.bottom() as i16 + card_gap, card_w, card_h);
    b.fill_rounded(sync_r, 4, if lfo.sync { BG_CARD_SEL } else { SURFACE_2 });
    b.stroke_rounded(
        sync_r,
        4,
        1,
        if lfo.sync {
            ACCENT_BLUE
        } else {
            BORDER_HAIRLINE
        },
    );
    b.fill(
        RectI16::new(sync_r.x + 10, sync_r.y + 6, sync_r.w - 20, 2),
        if lfo.sync { ACCENT_BLUE } else { BORDER_STRONG },
    );
    b.styled_text(
        RectI16::new(sync_r.x + 8, sync_r.y + 14, sync_r.w - 16, 14),
        "SYNC",
        UiTextStyle::Badge,
        UiTextAlign::Center,
        if lfo.sync {
            TEXT_PRIMARY
        } else {
            TEXT_SECONDARY
        },
    );
    b.styled_text(
        RectI16::new(sync_r.x + 8, sync_r.y + 30, sync_r.w - 16, 12),
        if lfo.sync { "BPM SYNC" } else { "FREE" },
        UiTextStyle::Caption,
        UiTextAlign::Center,
        if lfo.sync { ACCENT_BLUE } else { TEXT_MUTED },
    );
    b.add_target(sync_r, UiMsg::ToggleLfoSync);

    let dest_r = RectI16::new(rail_x, sync_r.bottom() as i16 + card_gap, card_w, card_h);
    b.fill_rounded(dest_r, 4, BG_CARD_SEL);
    b.stroke_rounded(dest_r, 4, 1, ACCENT_BLUE);
    b.styled_text(
        RectI16::new(dest_r.x + 8, dest_r.y + 4, dest_r.w - 16, 12),
        "DESTINATION",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    b.styled_text(
        RectI16::new(dest_r.x + 8, dest_r.y + 22, dest_r.w - 16, 18),
        lfo_dest_label(lfo.dest),
        UiTextStyle::BodyStrong,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );
    b.add_target(dest_r, UiMsg::CycleLfoDest);

    let shape_r = RectI16::new(rail_x, dest_r.bottom() as i16 + card_gap, card_w, card_h);
    b.fill_rounded(shape_r, 4, SURFACE_2);
    b.stroke_rounded(shape_r, 4, 1, BORDER_HAIRLINE);
    b.styled_text(
        RectI16::new(shape_r.x + 8, shape_r.y + 4, shape_r.w - 16, 12),
        "SHAPE",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    b.styled_text(
        RectI16::new(shape_r.x + 8, shape_r.y + 22, shape_r.w - 16, 18),
        lfo.shape.label(),
        UiTextStyle::BodyStrong,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );
    b.add_target(shape_r, UiMsg::CycleLfoShape);

    // Compact RATE / DEPTH adjustment buttons below SHAPE (x = 120..216, y = 344..386)
    let adjust_y = shape_r.bottom() as i16 + 4;
    for (row, label, action) in [
        (0i16, "R-", UiMsg::AdjustLfoRate(-0.25)),
        (0i16, "R+", UiMsg::AdjustLfoRate(0.25)),
        (22i16, "D-", UiMsg::AdjustLfoDepth(-0.1)),
        (22i16, "D+", UiMsg::AdjustLfoDepth(0.1)),
    ] {
        let is_rate = label.starts_with('R');
        let x = if label.ends_with('-') {
            rail_x
        } else {
            rail_x + 50
        };
        let r = RectI16::new(x, adjust_y + row, 46, 20);
        b.fill_rounded(r, 3, SURFACE_2);
        b.stroke_rounded(r, 3, 1, BORDER_HAIRLINE);
        b.styled_text(
            r,
            label,
            UiTextStyle::Caption,
            UiTextAlign::Center,
            if is_rate {
                ACCENT_BLUE
            } else {
                ACCENT_GREEN
            },
        );
        b.add_compact_target(r, action);
    }

    // 2. Center/Right: LFO Waveform Graph (x = 230..680, w = 450, h = 146)
    let graph = RectI16::new(230, inner_y, 450, 146);
    b.fill_rounded(graph, 3, BG_GRAPH);
    b.stroke_rounded(graph, 3, 1, BORDER_HAIRLINE);

    let plot_top = graph.y + 16;
    let plot_bot = graph.bottom() as i16 - 22;
    let mid_y = (plot_top + plot_bot) / 2;
    let plot_x0 = graph.x + 26;
    let plot_w = graph.w.saturating_sub(36);

    b.fill(RectI16::new(plot_x0, mid_y, plot_w, 1), GRID_ZERO);
    for frac in [0.25f32, 0.75] {
        let gy = plot_top + (f32::from(plot_bot - plot_top) * frac).round() as i16;
        b.fill(RectI16::new(plot_x0, gy, plot_w, 1), GRID_LINE);
    }
    for i in 0..=3 {
        let gx = plot_x0 + ((i32::from(plot_w) * i) / 3) as i16;
        b.fill(
            RectI16::new(gx, plot_top, 1, (plot_bot - plot_top).max(1) as u16),
            GRID_LINE,
        );
        let lbl = match i {
            0 => "0",
            1 => "1s",
            2 => "2s",
            _ => "3s",
        };
        b.styled_text(
            RectI16::new(gx - 8, plot_bot + 4, 24, 14),
            lbl,
            UiTextStyle::Caption,
            UiTextAlign::Center,
            TEXT_MUTED,
        );
    }
    b.styled_text(
        RectI16::new(graph.x + 4, plot_top - 4, 22, 14),
        "+63",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_MUTED,
    );
    b.styled_text(
        RectI16::new(graph.x + 4, plot_bot - 10, 22, 14),
        "-63",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_MUTED,
    );

    let mut pts: Vec<(i16, i16)> = Vec::with_capacity(65);
    let draw_w = f32::from(plot_w.saturating_sub(4));
    let amp = f32::from((plot_bot - plot_top).max(1)) * 0.42;
    let phase_off = f32::from(lfo.phase_deg) / 360.0;
    for i in 0..=64 {
        let u = (i as f32) / 64.0;
        let t = (u * 2.0 + phase_off).fract();
        let val = eval_lfo_shape(lfo.shape, t);
        let px = plot_x0 + 2 + (u * draw_w).round() as i16;
        let py = (f32::from(mid_y) - val * amp).round() as i16;
        pts.push((px, py));
    }
    b.polyline(graph, pts, 2, WAVE_ROSE, Some(with_alpha(WAVE_ROSE, 34)));

    // Live phase dot
    let live_u = telemetry.fx_visual.lfo_phase_01.clamp(0.0, 1.0);
    let live_t = (live_u * 2.0 + phase_off).fract();
    let live_val = eval_lfo_shape(lfo.shape, live_t);
    let dot_x = plot_x0 + 2 + (live_u * draw_w).round() as i16;
    let dot_y = (f32::from(mid_y) - live_val * amp).round() as i16;
    b.fill_rounded(RectI16::new(dot_x - 4, dot_y - 4, 8, 8), 4, TEXT_PRIMARY);

    // 3. Compact 4-Slot Modulation Matrix (2×2 cells, y = 298..388)
    let mat_label_y = graph.bottom() as i16 + 2;
    b.styled_text(
        RectI16::new(230, mat_label_y, 450, 12),
        format!(
            "MOD MATRIX · 4 SLOTS · SHAPE {} · {:.2} Hz · DEPTH {:+.0}%",
            lfo.shape.label(),
            lfo.rate_hz,
            lfo.depth * 100.0
        ),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );

    let cell_y0 = mat_label_y + 14;
    for (slot, ms) in trk.mod_matrix.iter().enumerate() {
        let col = (slot % 2) as i16;
        let row = (slot / 2) as i16;
        let cx = 230 + col * 227;
        let cy = cell_y0 + row * 46;

        let src_rect = RectI16::new(cx, cy, 68, 44);
        let dst_rect = RectI16::new(cx + 72, cy, 68, 44);
        let en_rect = RectI16::new(cx + 144, cy, 44, 44);
        let amt_rect = RectI16::new(cx + 192, cy, 31, 44);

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
            format!("T{} {src_lbl}", slot + 1),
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
            en_rect,
            if ms.enabled { "ON" } else { "OFF" },
            ms.enabled,
            ACCENT_GREEN,
            UiMsg::ToggleModSlot(slot as u8),
        );

        b.fill_rounded(
            amt_rect,
            3,
            if ms.enabled { BG_CARD_SEL } else { SURFACE_2 },
        );
        b.stroke_rounded(amt_rect, 3, 1, BORDER_HAIRLINE);
        let plus_rect = RectI16::new(amt_rect.x, amt_rect.y + 2, amt_rect.w, 18);
        let minus_rect = RectI16::new(amt_rect.x, amt_rect.y + 24, amt_rect.w, 18);
        for (r, lbl, delta) in [(plus_rect, "+", 0.1f32), (minus_rect, "-", -0.1f32)] {
            b.fill_rounded(r, 2, SURFACE_3);
            b.styled_text(
                r,
                lbl,
                UiTextStyle::Caption,
                UiTextAlign::Center,
                if ms.enabled {
                    ACCENT_GREEN
                } else {
                    TEXT_MUTED
                },
            );
            b.add_compact_target(
                r,
                UiMsg::AdjustModSlotAmount {
                    slot: slot as u8,
                    delta,
                },
            );
        }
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
    // Row 1 (y = BODY_Y + 4, h = 28): Flat TRK|RCK|SND A|SND B|MST tabs + < > +ADD DEL SC POST AFS
    let tab_y = BODY_Y + 4;
    let tab_h: u16 = 28;
    for (i, (lbl, tgt, active)) in scopes.iter().enumerate() {
        let tx = 10 + (i as i16) * 70;
        let tr = RectI16::new(tx, tab_y, 68, tab_h);
        b.fill_rounded(tr, 2, if *active { SURFACE_2 } else { SURFACE_1 });
        b.stroke_rounded(tr, 2, 1, BORDER_HAIRLINE);
        if *active {
            b.fill(RectI16::new(tr.x + 1, tr.y, tr.w - 2, 2), ACCENT_BLUE);
        }
        b.styled_text(
            tr,
            *lbl,
            UiTextStyle::Badge,
            UiTextAlign::Center,
            if *active {
                TEXT_PRIMARY
            } else {
                TEXT_SECONDARY
            },
        );
        b.add_compact_target(tr, UiMsg::OpenFxPicker(*tgt));
    }

    let left_neighbor = if slot_idx > 0 { slot_idx - 1 } else { 2 };
    let right_neighbor = if slot_idx < 2 { slot_idx + 1 } else { 0 };
    let sidechain_active = ui.sidechain_popup_open || trk.sidechain_source.is_some();
    let sc_lbl = if trk.sidechain_source.is_some() {
        "SC ON"
    } else {
        "SC OFF"
    };
    let right_btns: [(i16, u16, &str, bool, ColorRgba8, UiMsg); 7] = [
        (
            364,
            28,
            "<",
            false,
            TEXT_SECONDARY,
            UiMsg::SwapTrackFxSlots {
                slot_a: left_neighbor,
                slot_b: slot_idx,
            },
        ),
        (
            394,
            28,
            ">",
            false,
            TEXT_SECONDARY,
            UiMsg::SwapTrackFxSlots {
                slot_a: slot_idx,
                slot_b: right_neighbor,
            },
        ),
        (
            426,
            56,
            "+ ADD",
            false,
            TEXT_PRIMARY,
            UiMsg::OpenFxPicker(target),
        ),
        (
            486,
            40,
            "DEL",
            false,
            ACCENT_RED,
            UiMsg::RemoveFxSlot(target),
        ),
        (
            530,
            134,
            sc_lbl,
            sidechain_active,
            if sidechain_active {
                ACCENT_BLUE
            } else {
                TEXT_PRIMARY
            },
            UiMsg::OpenSidechainPopup,
        ),
        (
            668,
            54,
            "PRESET",
            ui.preset_popup_open,
            TEXT_SECONDARY,
            UiMsg::OpenPresetPopup,
        ),
        (
            726,
            64,
            if slot.bypassed { "BYP" } else { "AFS" },
            slot.bypassed,
            if slot.bypassed {
                ACCENT_AMBER
            } else {
                TEXT_PRIMARY
            },
            UiMsg::BypassFxSlot(target),
        ),
    ];
    for (bx, bw, lbl, active, fg, msg) in right_btns {
        let br = RectI16::new(bx, tab_y, bw, tab_h);
        b.fill_rounded(br, 3, if active { BG_CARD_SEL } else { SURFACE_1 });
        b.stroke_rounded(br, 3, 1, if active { ACCENT_BLUE } else { BORDER_HAIRLINE });
        b.styled_text(br, lbl, UiTextStyle::Caption, UiTextAlign::Center, fg);
        b.add_compact_target(br, msg);
    }

    // Row 2 (y = BODY_Y + 36, h = 34): 3 Horizontal FX Slot Cards ([FX1 | ON] > [FX2 | ON] > [FX3])
    let slot_y = BODY_Y + 36;
    let slot_h: u16 = 34;
    let slot_w: u16 = 186;
    for i in 0..3u8 {
        let sx = 10 + (i as i16) * (slot_w as i16 + 12);
        let sr = RectI16::new(sx, slot_y, slot_w, slot_h);
        let fx_s = &trk.fx_slots[usize::from(i)];
        let is_sel = i == slot_idx;
        let is_empty = fx_s.is_empty();
        b.fill_rounded(sr, 3, if is_sel { BG_CARD_SEL } else { SURFACE_1 });
        b.stroke_rounded(sr, 3, 1, if is_sel { ACCENT_BLUE } else { BORDER_HAIRLINE });
        if is_empty {
            b.styled_text(
                sr,
                "+ EMPTY",
                UiTextStyle::Caption,
                UiTextAlign::Center,
                TEXT_MUTED,
            );
        } else {
            let name = fx_slot_label(snap, fx_s);
            b.styled_text(
                RectI16::new(sr.x + 10, sr.y + 8, sr.w.saturating_sub(54), 18),
                name,
                UiTextStyle::Badge,
                UiTextAlign::Left,
                TEXT_PRIMARY,
            );
            let on_r = RectI16::new(sr.right() as i16 - 40, sr.y + 6, 34, 22);
            b.fill_rounded(
                on_r,
                3,
                if fx_s.bypassed {
                    SURFACE_2
                } else {
                    BG_CARD_SEL
                },
            );
            b.stroke_rounded(
                on_r,
                3,
                1,
                if fx_s.bypassed {
                    BORDER_HAIRLINE
                } else {
                    ACCENT_BLUE
                },
            );
            b.styled_text(
                on_r,
                if fx_s.bypassed { "BYP" } else { "ON" },
                UiTextStyle::Caption,
                UiTextAlign::Center,
                if fx_s.bypassed {
                    TEXT_MUTED
                } else {
                    ACCENT_BLUE
                },
            );
        }
        if i < 2 {
            b.styled_text(
                RectI16::new(sr.right() as i16, slot_y + 8, 12, 18),
                ">",
                UiTextStyle::Caption,
                UiTextAlign::Center,
                TEXT_MUTED,
            );
        }
        let slot_tgt = FxSlotTarget::Track {
            rack: r_id,
            track: t_id,
            slot: i,
        };
        let slot_msg = if is_sel || is_empty {
            UiMsg::OpenFxPicker(slot_tgt)
        } else {
            UiMsg::SelectTrackFxSlot(i)
        };
        b.add_target(RectI16::new(sx, slot_y - 2, slot_w, 40), slot_msg);
    }

    // Non-overlapping >=44x40 primary touch targets for preset/sidechain/swap actions along right empty band
    b.add_target(
        RectI16::new(604, slot_y - 2, 46, 40),
        UiMsg::SwapTrackFxSlots {
            slot_a: left_neighbor,
            slot_b: slot_idx,
        },
    );
    b.add_target(
        RectI16::new(652, slot_y - 2, 46, 40),
        UiMsg::SwapTrackFxSlots {
            slot_a: slot_idx,
            slot_b: right_neighbor,
        },
    );
    b.add_target(
        RectI16::new(700, slot_y - 2, 44, 40),
        UiMsg::OpenSidechainPopup,
    );
    b.add_target(
        RectI16::new(746, slot_y - 2, 44, 40),
        UiMsg::OpenPresetPopup,
    );

    // Main Deep #0E1116 DSP Visualizer Cavity (y = 146..414, h = 268 px)
    let canvas = RectI16::new(10, BODY_Y + 76, 780, 268);
    b.fill_rounded(canvas, 3, BG_GRAPH);
    b.stroke_rounded(canvas, 3, 1, BORDER_HAIRLINE);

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
fn mode_chip(b: &mut PlanBuilder, x: i16, y: i16, w: u16, label: &str, active: bool) {
    let rect = RectI16::new(x, y, w, 18);
    b.fill_rounded(rect, 3, if active { BG_CARD_SEL } else { SURFACE_2 });
    b.stroke_rounded(
        rect,
        3,
        1,
        if active { ACCENT_BLUE } else { BORDER_HAIRLINE },
    );
    b.styled_text(
        rect,
        label,
        UiTextStyle::Caption,
        UiTextAlign::Center,
        if active { TEXT_PRIMARY } else { TEXT_SECONDARY },
    );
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
        RectI16::new(canvas.x + 280, canvas.y + 24, 220, 16),
        format!("{title} · RESPONSE"),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );

    let low_db = (slot.params[0] - 0.5) * 24.0;
    let low_hz = (40.0 * (400.0f32 / 40.0).powf(slot.params[1].clamp(0.0, 1.0))).round() as u32;
    let mid_pos = slot.params[2].clamp(0.18, 0.72);
    let mid_db = (slot.params[3] - 0.5) * 24.0;
    let mid_q = 0.06 + (1.0 - slot.params[4].clamp(0.0, 1.0)) * 0.16;
    let hi_db = (slot.params[5] - 0.5) * 24.0;

    b.styled_text(
        RectI16::new(canvas.right() as i16 - 290, canvas.y + 5, 278, 16),
        format!("LOW {low_db:+.1}dB · MID {mid_db:+.1}dB · HI {hi_db:+.1}dB"),
        UiTextStyle::Caption,
        UiTextAlign::Right,
        TEXT_MUTED,
    );

    let draw_seg =
        |b: &mut PlanBuilder, x: i16, y: i16, w: u16, h: u16, label: &str, active: bool| {
            let rect = RectI16::new(x, y, w, h);
            b.fill_rounded(rect, 3, if active { SURFACE_2 } else { BG_PANEL });
            b.stroke_rounded(
                rect,
                3,
                1,
                if active {
                    BORDER_STRONG
                } else {
                    BORDER_HAIRLINE
                },
            );
            if active {
                b.fill(RectI16::new(x + 2, y, w.saturating_sub(4), 2), ACCENT_BLUE);
            }
            b.styled_text(
                rect,
                label,
                UiTextStyle::Caption,
                UiTextAlign::Center,
                if active { TEXT_PRIMARY } else { TEXT_SECONDARY },
            );
        };

    b.styled_text(
        RectI16::new(canvas.x + 12, canvas.y + 6, 60, 14),
        "CH MODE",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_MUTED,
    );
    let ch_y = canvas.y + 22;
    draw_seg(b, canvas.x + 12, ch_y, 56, 18, "STEREO", true);
    draw_seg(b, canvas.x + 70, ch_y, 60, 18, "MID/SIDE", false);

    b.styled_text(
        RectI16::new(canvas.x + 140, canvas.y + 6, 52, 14),
        "LOW CUT",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_MUTED,
    );
    let lc_y = canvas.y + 22;
    draw_seg(b, canvas.x + 140, lc_y, 38, 18, "OFF", true);
    draw_seg(b, canvas.x + 180, lc_y, 42, 18, "12 dB", false);
    draw_seg(b, canvas.x + 224, lc_y, 42, 18, "24 dB", false);

    // Plot cavity: bottom <= 390 (strictly <= HEADER_H + 340 = 392)
    let plot = RectI16::new(
        canvas.x + 34,
        canvas.y + 46,
        canvas.w.saturating_sub(46),
        canvas.h.saturating_sub(68),
    );
    let mid_y = plot.y + (plot.h as i16 / 2);

    // Clean dB grid (+12, +6, 0, -6, -12) + left dB scale
    const DB_ROWS: [(f32, &str, bool); 5] = [
        (0.10, "+12", false),
        (0.30, "+6", false),
        (0.50, "0", true),
        (0.70, "-6", false),
        (0.90, "-12", false),
    ];
    for (frac, lbl, is_zero) in DB_ROWS {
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

    // Subtle warm-copper background 32-bin FFT spectrum bars (alpha=130 preserved for test parity)
    // Clamped so bar top >= 174 (HEADER_H + 122) and bottom <= 390 (HEADER_H + 338).
    let bin_w = (plot.w / 32).max(12);
    let max_fft_h = (plot.bottom() as i16 - 174).clamp(40, plot.h as i16) as u16;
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
                RectI16::new(bx + 1, by, bin_w.saturating_sub(2).max(10), bh),
                crate::ColorRgba8::rgba(74, 42, 26, 130),
            );
        }
    }

    // Hero 64-point amber/copper Bode response curve drawn ON TOP of subtle FFT bars
    let eval_eq_db = |u: f32| -> f32 {
        let low_shelf = low_db * (1.0 / (1.0 + ((u - 0.18) * 14.0).exp()));
        let d_mid = (u - mid_pos) / mid_q;
        let bell = mid_db * (-0.5 * d_mid * d_mid).exp();
        let hi_shelf = hi_db * (1.0 / (1.0 + ((0.78 - u) * 14.0).exp()));
        (low_shelf + bell + hi_shelf).clamp(-15.0, 15.0)
    };
    let mut pts: Vec<(i16, i16)> = Vec::with_capacity(64);
    for i in 0..64 {
        let u = (i as f32) / 63.0;
        let total_db = eval_eq_db(u);
        let px = plot.x + (u * f32::from(plot.w)).round() as i16;
        let py = (f32::from(mid_y) - (total_db / 15.0) * f32::from(plot.h) * 0.42).round() as i16;
        pts.push((px, py));
    }
    b.polyline(plot, pts, 2, DSP_COPPER, Some(DSP_COPPER_FILL));

    // Clean numbered band nodes (1, 2, 3, 4) with dark interior & active readout pill on node 1
    let nodes: [(f32, &str, bool); 4] = [
        (0.18, "1", true),
        (mid_pos, "2", false),
        (0.76, "3", false),
        (0.90, "4", false),
    ];
    for (u, num, is_active) in nodes {
        let db = eval_eq_db(u);
        let nx = plot.x + (u * f32::from(plot.w)).round() as i16;
        let ny = (f32::from(mid_y) - (db / 15.0) * f32::from(plot.h) * 0.42).round() as i16;
        if is_active {
            b.stroke_rounded(RectI16::new(nx - 11, ny - 11, 22, 22), 11, 2, ACCENT_BLUE);
            let pill = RectI16::new((nx - 42).max(plot.x + 2), (ny - 34).max(plot.y + 2), 84, 18);
            b.fill_rounded(pill, 3, BG_CARD_SEL);
            b.stroke_rounded(pill, 3, 1, ACCENT_BLUE);
            b.styled_text(
                pill,
                format!("{low_hz}Hz {low_db:+.1}dB"),
                UiTextStyle::Caption,
                UiTextAlign::Center,
                TEXT_PRIMARY,
            );
        }
        b.fill_rounded(RectI16::new(nx - 8, ny - 8, 16, 16), 8, BG_CANVAS);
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
    let col_w = plot.w / 8;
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
    b.add_drag_target(plot, DragKind::EqBodeGraph);
}

/// Studio Comp / Master Limiter / Multiband Comp: 3 crisp studio panels mirroring `fx-studioComp.png`:
/// Transfer Curve (left) + GR History timeline (center) + IN / GR / OUT vertical meters (right).
fn render_dynamics_visualizer(
    b: &mut PlanBuilder,
    _snap: &AppSnapshot,
    desc: FxDescriptorId,
    slot: &FxSlotState,
    telemetry: &TelemetrySnapshot,
    canvas: RectI16,
) {
    let title = crate::view::fx_descriptor_name(desc);
    let thresh = slot.params[0].clamp(0.1, 0.95);
    let thresh_db = -48.0 + thresh * 48.0;
    let ratio = 1.0 + slot.params[1].clamp(0.0, 1.0) * 19.0;
    let gr_db = telemetry.fx_visual.gain_reduction_db.max(0.0);

    b.styled_text(
        RectI16::new(canvas.x + 12, canvas.y + 5, 420, 16),
        format!("{title} · TRANSFER · HISTORY · IN / GR / OUT"),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );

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

    // 1. Left Panel: TRANSFER CURVE (w = 214)
    let sq = RectI16::new(canvas.x + 12, panel_y, 214, panel_h);
    b.fill_rounded(sq, 3, BG_GRAPH);
    b.stroke_rounded(sq, 3, 1, BORDER_HAIRLINE);
    b.styled_text(
        RectI16::new(sq.x + 8, sq.y + 4, 80, 14),
        "TRANSFER",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_MUTED,
    );
    b.styled_text(
        RectI16::new(sq.x + 84, sq.y + 4, sq.w - 92, 14),
        format!("THR {:.0}dB {:.1}:1", thresh_db, ratio),
        UiTextStyle::Caption,
        UiTextAlign::Right,
        TEXT_SECONDARY,
    );
    let tr_plot = RectI16::new(sq.x + 6, sq.y + 22, sq.w - 12, sq.h.saturating_sub(28));
    for i in 1..4 {
        let gx = tr_plot.x + ((i32::from(tr_plot.w) * i) / 4) as i16;
        let gy = tr_plot.y + ((i32::from(tr_plot.h) * i) / 4) as i16;
        b.fill(RectI16::new(gx, tr_plot.y, 1, tr_plot.h), GRID_LINE);
        b.fill(RectI16::new(tr_plot.x, gy, tr_plot.w, 1), GRID_LINE);
    }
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
    let mut curve: Vec<(i16, i16)> = Vec::with_capacity(40);
    for i in 0..40 {
        let x_in = (i as f32) / 39.0;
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
    let knee_x = tr_plot.x + 2 + (thresh * f32::from(tr_plot.w - 4)).round() as i16;
    let knee_y = tr_plot.bottom() as i16 - 2 - (thresh * f32::from(tr_plot.h - 4)).round() as i16;
    b.fill_rounded(RectI16::new(knee_x - 4, knee_y - 4, 8, 8), 4, TEXT_PRIMARY);
    b.stroke_rounded(RectI16::new(knee_x - 4, knee_y - 4, 8, 8), 4, 2, DSP_COPPER);

    // 2. Center Panel: GR HISTORY TIMELINE (w = 342)
    let hist = RectI16::new(sq.right() as i16 + 8, panel_y, 342, panel_h);
    b.fill_rounded(hist, 3, BG_GRAPH);
    b.stroke_rounded(hist, 3, 1, BORDER_HAIRLINE);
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
    for i in 1..4 {
        let gy = h_plot.y + ((i32::from(h_plot.h) * i) / 4) as i16;
        b.fill(RectI16::new(h_plot.x, gy, h_plot.w, 1), GRID_LINE);
    }
    for i in 1..6 {
        let gx = h_plot.x + ((i32::from(h_plot.w) * i) / 6) as i16;
        b.fill(RectI16::new(gx, h_plot.y, 1, h_plot.h), GRID_LINE);
    }
    b.fill(RectI16::new(h_plot.x, h_plot.y + 2, h_plot.w, 1), GRID_ZERO);

    // Warm copper-brown GR timeline bars (24 slices across history window)
    let gr_norm = (gr_db / 24.0).clamp(0.0, 1.0);
    let in_lvl = telemetry.fx_visual.input_level.clamp(0.0, 1.0);
    let out_lvl = telemetry.fx_visual.output_level.clamp(0.0, 1.0);
    let bar_count = 24usize;
    let bar_step = (h_plot.w / bar_count as u16).max(6);
    for idx in 0..bar_count {
        let u = (idx as f32) / ((bar_count - 1) as f32);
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
            let gr_bar_h =
                ((f32::from(h_plot.h - 12) * gr_norm * env).round() as u16).min(h_plot.h / 2);
            if gr_bar_h > 1 {
                b.fill(
                    RectI16::new(
                        bx,
                        h_plot.y + 3,
                        bar_step.saturating_sub(3).max(4),
                        gr_bar_h,
                    ),
                    with_alpha(DSP_COPPER, 165),
                );
            }
        }
    }

    // 3. Right Panel: IN / GR / OUT Vertical Studio Meters (w = 198)
    let m_panel = RectI16::new(hist.right() as i16 + 8, panel_y, 198, panel_h);
    b.fill_rounded(m_panel, 3, BG_GRAPH);
    b.stroke_rounded(m_panel, 3, 1, BORDER_HAIRLINE);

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

    // Stereo dual-bar IN meter
    b.led_meter(
        RectI16::new(in_x, m_top, 10, m_h),
        in_lvl,
        in_lvl,
        ACCENT_GREEN,
        ACCENT_AMBER,
        ACCENT_RED,
    );
    b.led_meter(
        RectI16::new(in_x + 12, m_top, 10, m_h),
        in_lvl * 0.96,
        in_lvl,
        ACCENT_GREEN,
        ACCENT_AMBER,
        ACCENT_RED,
    );

    // Top-down amber GR meter
    let gr_box = RectI16::new(gr_x, m_top, 14, m_h);
    b.fill(gr_box, BG_METER_TRACK);
    let gr_h = (f32::from(m_h) * gr_norm).round() as u16;
    if gr_h > 0 {
        b.fill(RectI16::new(gr_x, m_top, 14, gr_h), DSP_COPPER);
    }

    // Stereo dual-bar OUT meter
    b.led_meter(
        RectI16::new(out_x, m_top, 10, m_h),
        out_lvl,
        out_lvl,
        ACCENT_GREEN,
        ACCENT_AMBER,
        ACCENT_RED,
    );
    b.led_meter(
        RectI16::new(out_x + 12, m_top, 10, m_h),
        out_lvl * 0.96,
        out_lvl,
        ACCENT_GREEN,
        ACCENT_AMBER,
        ACCENT_RED,
    );

    let in_db = if in_lvl > 0.001 {
        20.0 * in_lvl.log10()
    } else {
        -60.0
    };
    let out_db = if out_lvl > 0.001 {
        20.0 * out_lvl.log10()
    } else {
        -60.0
    };
    let val_y = m_top + m_h as i16 + 4;
    b.styled_text(
        RectI16::new(in_x - 14, val_y, 50, 14),
        format!("{in_db:.1}"),
        UiTextStyle::Caption,
        UiTextAlign::Center,
        TEXT_MUTED,
    );
    b.styled_text(
        RectI16::new(gr_x - 14, val_y, 44, 14),
        format!("{gr_db:.1}"),
        UiTextStyle::Caption,
        UiTextAlign::Center,
        DSP_COPPER,
    );
    b.styled_text(
        RectI16::new(out_x - 14, val_y, 50, 14),
        format!("{out_db:.1}"),
        UiTextStyle::Caption,
        UiTextAlign::Center,
        TEXT_MUTED,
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

/// Delay / MultiDelay / TapeEcho: HI CUT strip + echo-tap decay bars on clean time grid
/// (`250ms | 500ms | 1000ms | 1.5s`) + feedback curve + right-side vertical `MIX` bar (`fx-delay.png`).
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
    let time_ms = 20.0 + slot.params[0].clamp(0.0, 1.0) * 1_980.0;
    let fdbk = slot.params[1].clamp(0.05, 0.92);
    let hi_cut_norm = slot.params[3].clamp(0.10, 1.0);
    let hi_cut_khz = 1.0 + hi_cut_norm * 19.0;
    let mix = slot.params[5].clamp(0.0, 1.0);

    b.styled_text(
        RectI16::new(canvas.x + 12, canvas.y + 5, 420, 16),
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
    b.styled_text(
        RectI16::new(canvas.right() as i16 - 290, canvas.y + 5, 278, 16),
        format!(
            "TIME {} · FDBK {}% · MIX {}%",
            format_ms(time_ms),
            (fdbk * 100.0).round() as u16,
            (mix * 100.0).round() as u16
        ),
        UiTextStyle::Caption,
        UiTextAlign::Right,
        TEXT_MUTED,
    );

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

    // 1. Top HI CUT low-pass strip (h = 34)
    let hicut = RectI16::new(canvas.x + 12, canvas.y + 44, main_w, 34);
    b.fill_rounded(hicut, 3, BG_GRAPH);
    b.stroke_rounded(hicut, 3, 1, BORDER_HAIRLINE);
    b.styled_text(
        RectI16::new(hicut.x + 8, hicut.y + 10, 48, 14),
        "HI CUT",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_MUTED,
    );
    let hc_plot = RectI16::new(hicut.x + 58, hicut.y + 5, hicut.w.saturating_sub(112), 24);
    let mut hc_pts: Vec<(i16, i16)> = Vec::with_capacity(32);
    for i in 0..32 {
        let u = (i as f32) / 31.0;
        let roll = if u <= hi_cut_norm {
            0.0
        } else {
            ((u - hi_cut_norm) * 4.5).min(1.0)
        };
        let px = hc_plot.x + (u * f32::from(hc_plot.w)).round() as i16;
        let py = hc_plot.y + 2 + (roll * f32::from(hc_plot.h - 4)).round() as i16;
        hc_pts.push((px, py));
    }
    b.polyline(hc_plot, hc_pts, 2, DSP_COPPER, Some(DSP_COPPER_FILL));
    b.styled_text(
        RectI16::new(hicut.right() as i16 - 52, hicut.y + 10, 46, 14),
        format!("{hi_cut_khz:.1}k"),
        UiTextStyle::Caption,
        UiTextAlign::Right,
        TEXT_SECONDARY,
    );

    // 2. Main Echo-Tap Decay Timeline (y = canvas.y + 84, h = canvas.h - 96)
    let plot = RectI16::new(
        canvas.x + 12,
        canvas.y + 84,
        main_w,
        canvas.h.saturating_sub(96),
    );
    b.fill_rounded(plot, 3, BG_GRAPH);
    b.stroke_rounded(plot, 3, 1, BORDER_HAIRLINE);
    b.styled_text(
        RectI16::new(plot.x + 8, plot.y + 5, 44, 14),
        "DRY",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_MUTED,
    );

    let axis_y = plot.bottom() as i16 - 20;
    let draw_top = plot.y + 22;
    let draw_h = (axis_y - draw_top).max(20);
    let x_start = plot.x + 16;
    let x_span = plot.w.saturating_sub(32);
    b.fill(RectI16::new(x_start, axis_y, x_span, 1), GRID_ZERO);

    // Time grid: 250ms | 500ms | 1000ms | 1.5s (over 2000 ms window)
    const TIME_GRID: [(f32, &str); 4] = [
        (0.125, "250ms"),
        (0.250, "500ms"),
        (0.500, "1000ms"),
        (0.750, "1.5s"),
    ];
    for (u, lbl) in TIME_GRID {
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

    // DRY reference bar at t = 0
    let dry_h = ((f32::from(draw_h) * 0.88).round() as u16).max(8);
    b.fill(
        RectI16::new(x_start, axis_y - dry_h as i16, 4, dry_h),
        TEXT_SECONDARY,
    );

    // Echo-tap decay bars along 2000ms window + smooth feedback curve
    let tap_step_ms = time_ms.clamp(120.0, 650.0);
    let mut env_pts: Vec<(i16, i16)> = Vec::with_capacity(10);
    env_pts.push((x_start + 2, axis_y - dry_h as i16));
    for tap in 1..=8usize {
        let t_ms = tap_step_ms * (tap as f32);
        let u = t_ms / 2_000.0;
        if u > 0.98 {
            break;
        }
        let gain = fdbk.powi(tap as i32);
        let tx = x_start + (u * f32::from(x_span)).round() as i16;
        let stem_h = ((gain * f32::from(draw_h) * 0.88).round() as u16).max(4);
        let ty = axis_y - stem_h as i16;
        b.fill(RectI16::new(tx - 2, ty, 4, stem_h), DSP_COPPER);
        b.fill_rounded(RectI16::new(tx - 3, ty - 3, 6, 6), 3, DSP_COPPER);
        env_pts.push((tx, ty));
    }
    if env_pts.len() >= 2 {
        b.polyline(
            plot,
            env_pts,
            1,
            with_alpha(DSP_COPPER, 175),
            Some(DSP_COPPER_FILL),
        );
    }

    // 3. Right-side vertical MIX bar (w = 54)
    let mix_box = RectI16::new(
        plot.right() as i16 + 8,
        canvas.y + 44,
        54,
        canvas.h.saturating_sub(56),
    );
    b.fill_rounded(mix_box, 3, BG_GRAPH);
    b.stroke_rounded(mix_box, 3, 1, BORDER_HAIRLINE);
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
        RectI16::new(canvas.x + 382, canvas.y + 8, 380, 16),
        format!("{title} · 24 dB/OCT RESONANT RESPONSE"),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );

    let draw_seg =
        |b: &mut PlanBuilder, x: i16, y: i16, w: u16, h: u16, label: &str, active: bool| {
            let rect = RectI16::new(x, y, w, h);
            b.fill_rounded(rect, 3, if active { SURFACE_2 } else { BG_PANEL });
            b.stroke_rounded(
                rect,
                3,
                1,
                if active {
                    BORDER_STRONG
                } else {
                    BORDER_HAIRLINE
                },
            );
            if active {
                b.fill(RectI16::new(x + 2, y, w.saturating_sub(4), 2), ACCENT_BLUE);
            }
            b.styled_text(
                rect,
                label,
                UiTextStyle::Caption,
                UiTextAlign::Center,
                if active { TEXT_PRIMARY } else { TEXT_SECONDARY },
            );
        };

    let row_y = canvas.y + 8;
    b.styled_text(
        RectI16::new(canvas.x + 12, row_y, 34, 14),
        "TYPE",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_MUTED,
    );
    let mut tx = canvas.x + 50;
    for (label, w, active) in [
        ("LPF", 34u16, true),
        ("HPF", 34, false),
        ("BPF", 34, false),
        ("OFF", 34, false),
    ] {
        draw_seg(b, tx, row_y, w, 20, label, active);
        tx += w as i16 + 2;
    }
    b.styled_text(
        RectI16::new(canvas.x + 206, row_y, 42, 14),
        "SLOPE",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_MUTED,
    );
    draw_seg(b, canvas.x + 252, row_y, 56, 20, "12 dB/Oct", true);
    draw_seg(b, canvas.x + 310, row_y, 56, 20, "24 dB/Oct", false);

    let plot = RectI16::new(
        canvas.x + 34,
        canvas.y + 32,
        canvas.w.saturating_sub(46),
        canvas.h.saturating_sub(54),
    );
    b.fill_rounded(plot, 3, BG_GRAPH);
    b.stroke_rounded(plot, 3, 1, GRID_LINE);

    const DB_ROWS: [(f32, &str, bool); 5] = [
        (0.10, "+12", false),
        (0.30, "+6", false),
        (0.50, "0", true),
        (0.70, "-6", false),
        (0.90, "-12", false),
    ];
    for (frac, lbl, is_zero) in DB_ROWS {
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
    const FREQ_TICKS: [&str; 8] = ["50", "100", "200", "500", "1K", "2K", "5K", "10K"];
    let col_w = plot.w / 8;
    for (idx, lbl) in FREQ_TICKS.iter().enumerate() {
        let gx = plot.x + (idx as i16) * (col_w as i16);
        b.fill(RectI16::new(gx, plot.y, 1, plot.h), GRID_LINE);
        b.styled_text(
            RectI16::new(gx, plot.bottom() as i16 + 3, col_w, 14),
            *lbl,
            UiTextStyle::Caption,
            UiTextAlign::Center,
            TEXT_MUTED,
        );
    }

    let cutoff_u = slot.params[0].clamp(0.08, 0.92);
    let reso = slot.params[1].clamp(0.0, 1.0);
    let base_y = plot.bottom() as i16 - 10;
    let pass_y = plot.y + (f32::from(plot.h) * 0.55).round() as i16;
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
        let px = plot.x + 4 + (u * f32::from(plot.w.saturating_sub(8))).round() as i16;
        let py = (f32::from(pass_y) + slope * f32::from(base_y - pass_y) - bump * f32::from(plot.h))
            .clamp(f32::from(plot.y + 8), f32::from(base_y))
            .round() as i16;
        pts.push((px, py));
    }
    let cutoff_x = plot.x + 4 + (cutoff_u * f32::from(plot.w.saturating_sub(8))).round() as i16;
    let cutoff_y = pts
        .iter()
        .min_by_key(|p| (p.0 - cutoff_x).abs())
        .map(|p| p.1)
        .unwrap_or(pass_y);
    b.fill(
        RectI16::new(cutoff_x, plot.y + 4, 1, plot.h.saturating_sub(8)),
        with_alpha(TEXT_SECONDARY, 120),
    );
    b.polyline(plot, pts, 2, DSP_COPPER, Some(DSP_COPPER_FILL));
    b.fill_rounded(
        RectI16::new(cutoff_x - 3, cutoff_y - 3, 6, 6),
        3,
        DSP_COPPER,
    );

    let pill = RectI16::new(plot.right() as i16 - 56, plot.y + 6, 48, 18);
    b.fill_rounded(pill, 3, SURFACE_2);
    b.stroke_rounded(pill, 3, 1, DSP_COPPER);
    b.styled_text(
        pill,
        "LPF 12",
        UiTextStyle::Caption,
        UiTextAlign::Center,
        TEXT_PRIMARY,
    );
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
    let header = RectI16::new(canvas.x + 8, canvas.y + 6, canvas.w - 16, 28);
    b.fill_rounded(header, 4, SURFACE_2);
    b.stroke_rounded(header, 4, 1, BORDER_HAIRLINE);
    b.styled_text(
        RectI16::new(header.x + 8, header.y + 6, 274, 16),
        format!("PLUGIN · {name} · REMOTE CONTROLS"),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        ACCENT_MOD,
    );

    let chip_y = header.y + 4;
    let chips: [(&str, bool, ColorRgba8, i16, u16); 4] = [
        ("PG 1/1", true, ACCENT_BLUE, header.x + 286, 58),
        (
            "PRESETS",
            ui.preset_popup_open,
            ACCENT_AMBER,
            header.x + 348,
            70,
        ),
        ("SELECT", true, TEXT_SECONDARY, header.x + 422, 62),
        ("BYPASS", slot.bypassed, ACCENT_RED, header.x + 488, 66),
    ];
    for (label, active, col, x, w) in chips {
        let r = RectI16::new(x, chip_y, w, 20);
        b.fill_rounded(
            r,
            10,
            if active {
                with_alpha(col, 38)
            } else {
                SURFACE_3
            },
        );
        b.stroke_rounded(r, 10, 1, if active { col } else { BORDER_HAIRLINE });
        b.styled_text(
            r,
            label,
            UiTextStyle::Caption,
            UiTextAlign::Center,
            if active { col } else { TEXT_MUTED },
        );
    }
    b.styled_text(
        RectI16::new(header.x + 562, header.y + 6, 190, 16),
        "SHIFT REMOTE: S7 S8",
        UiTextStyle::Caption,
        UiTextAlign::Right,
        TEXT_SECONDARY,
    );

    if let Some(frame) = &ui.clap_gui {
        if frame.target == target && !frame.pixels.is_empty() {
            let gui_rect = RectI16::new(canvas.x + 12, canvas.y + 40, canvas.w - 24, canvas.h - 48);
            b.blit_rgba(gui_rect, frame.width, frame.height, frame.pixels.clone());
            return;
        }
    }

    let labels = fx_param_labels(snap, Some(desc));
    let slot_labels = ["K1", "K2", "K3", "K4", "K5", "K6", "S7", "S8"];
    let knob_y = canvas.y + 46;
    for i in 0..6usize {
        let kx = canvas.x + 16 + (i as i16) * 98;
        let card = RectI16::new(kx, knob_y, 92, 192);
        b.studio_card(card, false, BORDER_HAIRLINE);
        b.styled_text(
            RectI16::new(kx + 4, knob_y + 6, 24, 14),
            slot_labels[i],
            UiTextStyle::Caption,
            UiTextAlign::Left,
            TEXT_MUTED,
        );
        b.styled_text(
            RectI16::new(kx + 4, knob_y + 22, 84, 16),
            labels[i].clone(),
            UiTextStyle::Caption,
            UiTextAlign::Center,
            TEXT_SECONDARY,
        );
        b.knob_arc(
            kx + 46,
            knob_y + 92,
            24,
            slot.params[i],
            false,
            DSP_COPPER,
            KNOB_TRACK_BG,
        );
        b.styled_text(
            RectI16::new(kx + 4, knob_y + 146, 84, 22),
            format!("{}%", (slot.params[i] * 100.0).round() as u16),
            UiTextStyle::Value,
            UiTextAlign::Center,
            TEXT_PRIMARY,
        );
    }

    let shift_x = canvas.x + 610;
    for (idx, slot_name) in [(6usize, "S7"), (7usize, "S8")] {
        let y = knob_y + ((idx - 6) as i16) * 98;
        let card = RectI16::new(shift_x, y, 112, 92);
        b.fill_rounded(card, 4, SURFACE_2);
        b.stroke_rounded(card, 4, 1, BORDER_HAIRLINE);
        b.styled_text(
            RectI16::new(card.x + 8, card.y + 8, 28, 14),
            slot_name,
            UiTextStyle::Caption,
            UiTextAlign::Left,
            ACCENT_AMBER,
        );
        b.styled_text(
            RectI16::new(card.x + 36, card.y + 8, 68, 14),
            "SHIFT",
            UiTextStyle::Caption,
            UiTextAlign::Right,
            TEXT_MUTED,
        );
        b.styled_text(
            RectI16::new(card.x + 8, card.y + 34, 96, 18),
            format!("SLOT {}", idx + 1),
            UiTextStyle::Badge,
            UiTextAlign::Left,
            TEXT_PRIMARY,
        );
        b.styled_text(
            RectI16::new(card.x + 8, card.y + 60, 96, 16),
            "REMOTE CTRL",
            UiTextStyle::Caption,
            UiTextAlign::Left,
            TEXT_SECONDARY,
        );
    }

    let out_lvl = telemetry.fx_visual.output_level.clamp(0.0, 1.0);
    b.led_meter(
        RectI16::new(canvas.right() as i16 - 46, knob_y + 4, 12, 188),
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
        format!("FX PRESETS · {} SAVED", snap.fx_presets.len()),
        UiTextStyle::BodyStrong,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );
    if snap.fx_presets.is_empty() {
        b.styled_text(
            RectI16::new(canvas.x + 14, canvas.y + 96, canvas.w - 28, 24),
            "NO USER PRESETS SAVED · TAP SAVE IN PRESET BROWSER",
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

const FX_MODAL_SCRIM: ColorRgba8 = ColorRgba8::rgba(0, 0, 0, 175);
const FX_MODAL_BG: ColorRgba8 = ColorRgba8::rgb(17, 20, 25);
const FX_PRIMARY_BLUE: ColorRgba8 = ColorRgba8::rgb(46, 139, 255);

/// Draws a clean centered geometric vector icon inside an FX Picker card mirroring `pop-fx-select.png`.
fn draw_fx_card_glyph(b: &mut PlanBuilder, card: RectI16, id: FxDescriptorId, color: ColorRgba8) {
    let cx = card.x + (card.w as i16) / 2;
    let cy = card.y + 30;
    let bounds = RectI16::new(cx - 22, cy - 12, 44, 24);
    let dim = with_alpha(color, 130);

    if id.is_plugin() {
        b.icon(UiIcon::Plug, RectI16::new(cx - 10, cy - 10, 20, 20), color);
        return;
    }

    match id {
        FxDescriptorId::STOCK_CHORUS => {
            // Interlocking rings
            b.stroke_rounded(RectI16::new(cx - 14, cy - 7, 14, 14), 7, 2, color);
            b.stroke_rounded(RectI16::new(cx - 7, cy - 7, 14, 14), 7, 2, color);
            b.stroke_rounded(RectI16::new(cx, cy - 7, 14, 14), 7, 2, dim);
        }
        FxDescriptorId::STOCK_FLANGER => {
            // Sweeping parallel wave ribbons
            let pts1 = vec![
                (cx - 14, cy + 7),
                (cx - 5, cy + 2),
                (cx + 5, cy - 3),
                (cx + 14, cy - 8),
            ];
            let pts2 = vec![
                (cx - 14, cy + 11),
                (cx - 5, cy + 6),
                (cx + 5, cy + 1),
                (cx + 14, cy - 4),
            ];
            b.polyline(bounds, pts1, 2, color, None);
            b.polyline(bounds, pts2, 1, dim, None);
        }
        FxDescriptorId::STUDIO_EQ => {
            // 2-band / parametric EQ curve
            let pts = vec![
                (cx - 16, cy + 4),
                (cx - 9, cy - 5),
                (cx, cy + 2),
                (cx + 9, cy - 7),
                (cx + 16, cy - 4),
            ];
            b.polyline(bounds, pts, 2, color, None);
            b.fill(RectI16::new(cx - 16, cy + 9, 32, 1), dim);
        }
        FxDescriptorId::STOCK_FILTER | FxDescriptorId::STOCK_AUTO_FILTER => {
            // Low-pass filter response slope
            let pts = vec![
                (cx - 15, cy - 5),
                (cx + 1, cy - 5),
                (cx + 5, cy - 8),
                (cx + 14, cy + 9),
            ];
            b.polyline(bounds, pts, 2, color, None);
            b.fill(RectI16::new(cx - 16, cy + 9, 32, 1), dim);
        }
        FxDescriptorId::STOCK_DELAY
        | FxDescriptorId::STOCK_TAPE_ECHO
        | FxDescriptorId::STUDIO_MULTI_DELAY
        | FxDescriptorId::STOCK_BEAT_REPEAT => {
            // Decaying echo taps
            b.stroke_rounded(RectI16::new(cx - 15, cy - 6, 12, 12), 6, 2, color);
            b.stroke_rounded(RectI16::new(cx - 2, cy - 5, 10, 10), 5, 1, dim);
            b.stroke_rounded(RectI16::new(cx + 9, cy - 4, 8, 8), 4, 1, dim);
        }
        FxDescriptorId::STOCK_BITCRUSHER | FxDescriptorId::STOCK_LOFI_VINYL => {
            // Quantized stepped waveform
            let pts = vec![
                (cx - 15, cy + 2),
                (cx - 10, cy + 2),
                (cx - 10, cy - 6),
                (cx - 3, cy - 6),
                (cx - 3, cy + 7),
                (cx + 4, cy + 7),
                (cx + 4, cy - 2),
                (cx + 11, cy - 2),
                (cx + 11, cy + 3),
                (cx + 15, cy + 3),
            ];
            b.polyline(bounds, pts, 2, color, None);
        }
        FxDescriptorId::STOCK_DRIVE | FxDescriptorId::STUDIO_SATURATOR => {
            // Soft-clipped sine wave between ceiling rails
            b.fill(RectI16::new(cx - 16, cy - 7, 32, 1), dim);
            b.fill(RectI16::new(cx - 16, cy + 7, 32, 1), dim);
            let pts = vec![
                (cx - 14, cy + 2),
                (cx - 10, cy - 6),
                (cx - 4, cy - 6),
                (cx, cy),
                (cx + 4, cy + 6),
                (cx + 10, cy + 6),
                (cx + 14, cy - 2),
            ];
            b.polyline(bounds, pts, 2, color, None);
        }
        FxDescriptorId::STUDIO_COMP
        | FxDescriptorId::STOCK_LIMITER
        | FxDescriptorId::STOCK_MULTIBAND_COMP => {
            // Compression transfer knee inside axes
            b.fill(RectI16::new(cx - 14, cy - 8, 1, 17), dim);
            b.fill(RectI16::new(cx - 14, cy + 8, 28, 1), dim);
            let pts = vec![(cx - 13, cy + 7), (cx, cy - 2), (cx + 13, cy - 6)];
            b.polyline(bounds, pts, 2, color, None);
        }
        FxDescriptorId::STOCK_PHASER => {
            // Swept harmonic notch wave
            let pts = vec![
                (cx - 15, cy - 6),
                (cx - 10, cy + 7),
                (cx - 5, cy - 6),
                (cx, cy + 7),
                (cx + 5, cy - 6),
                (cx + 10, cy + 5),
                (cx + 15, cy - 4),
            ];
            b.polyline(bounds, pts, 2, color, None);
        }
        FxDescriptorId::STUDIO_DUCKER => {
            // Sidechain ducking dip & recovery curve
            let pts = vec![
                (cx - 15, cy - 6),
                (cx - 7, cy - 6),
                (cx - 5, cy + 8),
                (cx + 2, cy - 1),
                (cx + 10, cy - 5),
                (cx + 15, cy - 6),
            ];
            b.polyline(bounds, pts, 2, color, None);
            b.fill(RectI16::new(cx - 5, cy - 9, 1, 18), dim);
        }
        FxDescriptorId::STOCK_REVERB | FxDescriptorId::STUDIO_REVERB => {
            // Expanding acoustic reflection arcs
            b.fill_rounded(RectI16::new(cx - 12, cy - 2, 4, 4), 2, color);
            b.polyline(
                bounds,
                vec![(cx - 4, cy - 5), (cx - 1, cy), (cx - 4, cy + 5)],
                2,
                color,
                None,
            );
            b.polyline(
                bounds,
                vec![(cx + 2, cy - 8), (cx + 6, cy), (cx + 2, cy + 8)],
                2,
                color,
                None,
            );
            b.polyline(
                bounds,
                vec![(cx + 8, cy - 10), (cx + 13, cy), (cx + 8, cy + 10)],
                1,
                dim,
                None,
            );
        }
        _ => {
            b.icon(
                UiIcon::Sliders,
                RectI16::new(cx - 10, cy - 10, 20, 20),
                color,
            );
        }
    }
}

/// True Floating Modal `FxPickerSheet` Popup (`ALL | STOCK | STUDIO | PLUGIN` + 5×3 Icon Card Grid).
pub(crate) fn render_fx_picker_sheet(b: &mut PlanBuilder, snap: &AppSnapshot) {
    // 1. Live dimmed background restricted strictly to the body band (header 0..70 and
    //    K1..K6 footer 420..480 remain fully visible).
    b.fill(RectI16::new(0, BODY_Y, SCREEN_W, BODY_H), FX_MODAL_SCRIM);

    // 2. Centered floating modal card (x = 28..772, y = 72..418, w = 744, h = 346)
    let modal = RectI16::new(28, BODY_Y + 2, 744, BODY_H - 4);
    b.shadow(modal, 6, 10, SHADOW_MODAL);
    b.fill_rounded(modal, 6, FX_MODAL_BG);
    b.stroke_rounded(modal, 6, 1, BORDER_STRONG);

    // Modal Header Bar (y = 72..102)
    b.fill(RectI16::new(29, 102, 742, 1), BORDER_HAIRLINE);
    let picker = &snap.fx_picker;
    let target_label = fx_target_label(picker.target);
    b.styled_text(
        RectI16::new(44, 78, 114, 18),
        "SELECT FX",
        UiTextStyle::BodyStrong,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );
    b.label(
        RectI16::new(162, 80, 260, 16),
        target_label,
        TEXT_SECONDARY,
        crate::FontSize::Badge,
    );

    // Top-right close 'X' button (compact target inside modal header)
    let close_rect = RectI16::new(734, 74, 30, 26);
    b.styled_text(
        close_rect,
        "X",
        UiTextStyle::Body,
        UiTextAlign::Center,
        TEXT_SECONDARY,
    );
    b.add_compact_target(close_rect, UiMsg::CloseFxPicker);

    // 3. Top Tab Bar Inside Modal (y = 106..146, h = 40): ALL | STOCK | STUDIO | PLUGIN
    let stock_count = BUILTIN_FX_CATALOG
        .iter()
        .filter(|e| !e.id.is_studio())
        .count();
    let studio_count = BUILTIN_FX_CATALOG
        .iter()
        .filter(|e| e.id.is_studio())
        .count();
    let plugin_count = snap.clap_catalog.len();
    let all_count = stock_count + studio_count + plugin_count;

    for (idx, tab) in FxPickerTab::ALL.iter().enumerate() {
        let count = match tab {
            FxPickerTab::All => all_count,
            FxPickerTab::Stock => stock_count,
            FxPickerTab::Studio => studio_count,
            FxPickerTab::Plugin => plugin_count,
        };
        let tx = 44 + (idx as i16) * 180;
        let rect = RectI16::new(tx, 106, 172, 40);
        let active = picker.tab == *tab;
        if active {
            b.fill_rounded(rect, 4, FX_PRIMARY_BLUE);
            b.styled_text(
                rect,
                format!("{} ({count})", tab.label()),
                UiTextStyle::BodyStrong,
                UiTextAlign::Center,
                BG_CANVAS,
            );
        } else {
            b.fill_rounded(rect, 4, SURFACE_2);
            b.stroke_rounded(rect, 4, 1, BORDER_HAIRLINE);
            b.styled_text(
                rect,
                format!("{} ({count})", tab.label()),
                UiTextStyle::Badge,
                UiTextAlign::Center,
                TEXT_PRIMARY,
            );
        }
        b.add_target(rect, UiMsg::SetFxPickerTab(*tab));
    }

    // 4. 5-Column × 3-Row Icon Card Grid (y = 150..366, 15 cards per page, each 136×68 >= 44×40)
    let entries = snap.active_fx_picker_entries();
    const PAGE_SIZE: usize = 15;
    let page_total = entries.len().div_ceil(PAGE_SIZE).max(1);
    let page_idx = (picker.selected_index / PAGE_SIZE).min(page_total - 1);
    let page_start = page_idx * PAGE_SIZE;

    if entries.is_empty() {
        b.styled_text(
            RectI16::new(44, 224, 712, 24),
            "NO EFFECTS MATCH FILTER · TRY [ALL] OR RESCAN CLAP PLUGINS",
            UiTextStyle::Body,
            UiTextAlign::Center,
            TEXT_MUTED,
        );
    } else {
        for (slot_pos, (abs_idx, entry)) in entries
            .iter()
            .enumerate()
            .skip(page_start)
            .take(PAGE_SIZE)
            .enumerate()
        {
            let col = slot_pos % 5;
            let row = slot_pos / 5;
            let x = 44 + (col as i16) * 144;
            let y = 150 + (row as i16) * 72;
            let rect = RectI16::new(x, y, 136, 68);
            let is_sel = abs_idx == picker.selected_index;

            let is_quarantined = snap.clap_slots.values().any(|rec| {
                rec.quarantined
                    && snap
                        .clap_catalog
                        .iter()
                        .any(|d| d.id == rec.plugin_id && d.descriptor_id() == entry.id)
            });

            let fill = if is_quarantined {
                SURFACE_3
            } else if is_sel {
                BG_CARD_SEL
            } else {
                SURFACE_2
            };
            let border = if is_quarantined {
                ACCENT_RED
            } else if is_sel {
                FX_PRIMARY_BLUE
            } else {
                BORDER_HAIRLINE
            };
            b.fill_rounded(rect, 4, fill);
            b.stroke_rounded(rect, 4, if is_sel { 2 } else { 1 }, border);

            // Subtle category/plugin badge in top-left when applicable
            let card_name = if is_quarantined {
                b.styled_text(
                    RectI16::new(x + 6, y + 4, 102, 12),
                    "QUARANTINED",
                    UiTextStyle::Caption,
                    UiTextAlign::Left,
                    ACCENT_RED,
                );
                format!("{} [QUARANTINED]", entry.name)
            } else if let Some(kind) = entry.plugin_kind {
                let kind_tag = match kind {
                    ClapPluginKind::Instrument => "INST",
                    ClapPluginKind::Effect => "FX",
                };
                b.styled_text(
                    RectI16::new(x + 6, y + 4, 60, 12),
                    "[CLAP]",
                    UiTextStyle::Caption,
                    UiTextAlign::Left,
                    ACCENT_MOD,
                );
                format!("{} [{kind_tag}]", entry.name)
            } else {
                if entry.id.is_studio() {
                    b.styled_text(
                        RectI16::new(x + 6, y + 4, 64, 12),
                        "[STUDIO]",
                        UiTextStyle::Caption,
                        UiTextAlign::Left,
                        ACCENT_AMBER,
                    );
                }
                entry.name.clone()
            };

            // Corner checkmark when selected
            if is_sel {
                b.icon(
                    UiIcon::Check,
                    RectI16::new(x + 116, y + 5, 14, 14),
                    FX_PRIMARY_BLUE,
                );
            }

            // Centered vector/geometric FX icon
            let icon_col = if is_quarantined {
                ACCENT_RED
            } else if is_sel {
                FX_PRIMARY_BLUE
            } else {
                TEXT_PRIMARY
            };
            draw_fx_card_glyph(b, rect, entry.id, icon_col);

            // Centered FX name below
            b.styled_text(
                RectI16::new(x + 4, y + 46, 128, 18),
                card_name,
                UiTextStyle::Caption,
                UiTextAlign::Center,
                if is_quarantined {
                    ACCENT_RED
                } else if is_sel {
                    FX_PRIMARY_BLUE
                } else {
                    TEXT_PRIMARY
                },
            );

            b.add_target(rect, UiMsg::SelectFxPickerIndex(abs_idx));
        }
    }

    // 5. Bottom Action Row inside modal (y = 372..412, h = 40)
    b.matte_button(
        RectI16::new(44, 372, 88, 40),
        "< PREV",
        false,
        UiMsg::ScrollFxPicker(-1),
    );
    b.matte_button(
        RectI16::new(138, 372, 88, 40),
        "NEXT >",
        false,
        UiMsg::ScrollFxPicker(1),
    );
    b.matte_button(
        RectI16::new(232, 372, 88, 40),
        "CLEAR",
        false,
        UiMsg::RemoveFxSlot(picker.target),
    );

    b.styled_text(
        RectI16::new(526, 80, 198, 14),
        format!(
            "{} FX · PAGE {}/{}",
            entries.len(),
            page_idx + 1,
            page_total
        ),
        UiTextStyle::Caption,
        UiTextAlign::Right,
        TEXT_MUTED,
    );

    let assign_rect = RectI16::new(576, 372, 180, 40);
    b.fill_rounded(assign_rect, 4, FX_PRIMARY_BLUE);
    b.styled_text(
        assign_rect,
        "ASSIGN TO SLOT",
        UiTextStyle::BodyStrong,
        UiTextAlign::Center,
        BG_CANVAS,
    );
    b.add_target(assign_rect, UiMsg::AssignSelectedFxFromPicker);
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

    fn rects_overlap(a: RectI16, b: RectI16) -> bool {
        let ax2 = i32::from(a.x) + i32::from(a.w);
        let ay2 = i32::from(a.y) + i32::from(a.h);
        let bx2 = i32::from(b.x) + i32::from(b.w);
        let by2 = i32::from(b.y) + i32::from(b.h);
        i32::from(a.x) < bx2 && i32::from(b.x) < ax2 && i32::from(a.y) < by2 && i32::from(b.y) < ay2
    }

    fn assert_text_rects_clean(commands: &[crate::DrawCmd]) {
        let mut texts: Vec<(RectI16, String)> = Vec::new();
        for cmd in commands {
            match cmd {
                crate::DrawCmd::TextLabel { rect, text, .. }
                | crate::DrawCmd::StyledText { rect, text, .. } => {
                    assert!(rect.x >= 0, "text x out of bounds: {text}");
                    assert!(rect.y >= 0, "text y out of bounds: {text}");
                    assert!(
                        i32::from(rect.x) + i32::from(rect.w) <= 800,
                        "text right overflow: {text}"
                    );
                    assert!(
                        i32::from(rect.y) + i32::from(rect.h) <= 480,
                        "text bottom overflow: {text}"
                    );
                    texts.push((*rect, text.clone()));
                }
                _ => {}
            }
        }
        for i in 0..texts.len() {
            for j in (i + 1)..texts.len() {
                assert!(
                    !rects_overlap(texts[i].0, texts[j].0),
                    "text overlap: '{}' {:?} vs '{}' {:?}",
                    texts[i].1,
                    texts[i].0,
                    texts[j].1,
                    texts[j].0
                );
            }
        }
    }

    #[test]
    fn midi_cc_bank_cards_render_six_cards_without_overlap() {
        let mut model = AppModel::new();
        model.dispatch(Command::SetScreen(ScreenId::TrackView));
        let Some(rack) = RackId::new(0) else {
            return;
        };
        let Some(track) = TrackId::new(0) else {
            return;
        };
        let mut mt = model.track(rack, track).midi_track;
        mt.is_midi_track = true;
        mt.midi_channel = 7;
        mt.program_change = Some(12);
        mt.bank_msb = Some(21);
        mt.bank_lsb = Some(34);
        mt.cc_map = [74, 71, 73, 72, 91, 93];
        mt.cc_bank2 = [10, 11, 12, 13, 14, 15];
        model.dispatch(Command::SetTrackMidiConfig {
            rack,
            track,
            midi: mt,
        });

        model.dispatch(Command::SetRackLayer(sp16_core::RackLayer::Mod));
        for tab in [
            crate::msg::MidiAs1SubTab::Cc1,
            crate::msg::MidiAs1SubTab::Cc2,
        ] {
            let snap = model.snapshot();
            let tel = TelemetrySnapshot::default();
            let mut ui = UiState::from_snapshot(&snap);
            ui.mod_subtab = ModSubTab::MidiAs1;
            ui.midi_as1_subtab = tab;
            let mut b = PlanBuilder::new();
            render_track_view_body(&mut b, &snap, &tel, &ui);

            for needle in ["CH ", "NOTE 12", "CHORD "] {
                assert!(
                    b.commands.iter().any(|cmd| matches!(
                        cmd,
                        crate::DrawCmd::TextLabel { text, .. } | crate::DrawCmd::StyledText { text, .. }
                            if text.contains(needle)
                    )),
                    "missing text '{needle}' for tab {:?}",
                    tab
                );
            }
            for cc in match tab {
                crate::msg::MidiAs1SubTab::Cc1 => ["CC74", "CC71", "CC73", "CC72", "CC91", "CC93"],
                crate::msg::MidiAs1SubTab::Cc2 => ["CC10", "CC11", "CC12", "CC13", "CC14", "CC15"],
                _ => [""; 6],
            } {
                assert!(
                    b.commands.iter().any(|cmd| matches!(
                        cmd,
                        crate::DrawCmd::TextLabel { text, .. } | crate::DrawCmd::StyledText { text, .. }
                            if text.contains(cc)
                    )),
                    "missing CC card '{cc}' for tab {:?}",
                    tab
                );
            }
            assert_text_rects_clean(&b.commands);
        }
    }

    #[test]
    fn clap_visualizer_shows_header_and_shift_remote_slots_without_overlap() {
        let mut model = AppModel::new();
        model.dispatch(Command::SetScreen(ScreenId::TrackView));
        let Some(rack) = RackId::new(0) else {
            return;
        };
        let Some(track) = TrackId::new(0) else {
            return;
        };
        model.dispatch(Command::AssignFxSlot {
            target: FxSlotTarget::Track {
                rack,
                track,
                slot: 0,
            },
            descriptor: FxDescriptorId::new(FxDescriptorId::PLUGIN_ID_BASE),
        });
        model.dispatch(Command::SetRackLayer(sp16_core::RackLayer::Fx));
        model.dispatch(Command::SelectTrackFxSlot {
            rack,
            track,
            slot: 0,
        });
        let snap = model.snapshot();
        let tel = TelemetrySnapshot::default();
        let ui = UiState::from_snapshot(&snap);
        let mut b = PlanBuilder::new();
        render_track_view_body(&mut b, &snap, &tel, &ui);

        for needle in [
            "PG 1/1", "PRESETS", "SELECT", "BYPASS", "S7", "S8", "SLOT 7", "SLOT 8",
        ] {
            assert!(
                b.commands.iter().any(|cmd| matches!(
                    cmd,
                    crate::DrawCmd::TextLabel { text, .. } | crate::DrawCmd::StyledText { text, .. }
                        if text.contains(needle)
                )),
                "missing CLAP header/slot text '{needle}'"
            );
        }
        assert_text_rects_clean(&b.commands);
    }
}
