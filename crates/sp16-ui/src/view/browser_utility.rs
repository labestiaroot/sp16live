//! Pixel-perfect `sixteen-ui` Hierarchical Live Kit-Build `SampleBrowser`, 7-Tab `Utility` Hub,
//! On-Screen `SoftwareKeyboard`, Fullscreen `TouchCal`, `PowerSheet`, `ContextSheet`, and `Toast`.

use sp16_model::{
    AlsaBufferFrames, AppSnapshot, BrowserSortOrder, BrowserStorageRoot, ClapPluginKind,
    ContextAction, HeaderTelemetryMode, LaunchMode, RenderMode, RenderTailMode, StorageLeasePhase,
    UtilityTab, MAX_BACKLIGHT_LEVEL, MAX_LED_DIMMER, MIN_BACKLIGHT_LEVEL, MIN_LED_DIMMER,
};

use crate::msg::{DragKind, KeyboardTarget, UiState, UtilityStorageSubView, KEYBOARD_QUICK_TAGS};
use crate::theme::{
    rack_color, ACCENT_AMBER, ACCENT_BLUE, ACCENT_GREEN, ACCENT_RED, BG_CANVAS, BG_GRAPH, BG_MODAL,
    BG_MODAL_SCRIM, BG_PANEL, BORDER_HAIRLINE, BORDER_STRONG, SHADOW_MODAL, SURFACE_2, SURFACE_3,
    TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
};
use crate::view::{PlanBuilder, TelemetrySnapshot, BODY_Y};
use crate::{ColorRgba8, RectI16, UiIcon, UiMsg, UiTextAlign, UiTextStyle, BODY_H, SCREEN_W};

// ===========================================================================
// 1. Hierarchical Live Kit-Build SampleBrowser (INV-V3-10, WF-04/WF-06)
// ===========================================================================
pub(crate) fn render_sample_browser_body(b: &mut PlanBuilder, snap: &AppSnapshot) {
    let sb = &snap.sample_browser;
    let t_rack = sb.target.rack;
    let t_track = sb.target.track;
    let rc = rack_color(t_rack.index());

    // Calm matte top bar (y = 52..96)
    b.fill(RectI16::new(0, BODY_Y, SCREEN_W, 44), BG_PANEL);
    b.fill(RectI16::new(0, BODY_Y + 43, SCREEN_W, 1), BORDER_HAIRLINE);

    b.matte_button(
        RectI16::new(4, BODY_Y + 2, 102, 40),
        "INTERNAL",
        sb.root == BrowserStorageRoot::Emmc,
        UiMsg::SetBrowserStorageRoot(BrowserStorageRoot::Emmc),
    );
    b.icon_button(
        RectI16::new(110, BODY_Y + 2, 74, 40),
        UiIcon::Usb,
        "USB",
        sb.root == BrowserStorageRoot::Usb,
        ACCENT_BLUE,
        UiMsg::SetBrowserStorageRoot(BrowserStorageRoot::Usb),
    );
    b.matte_button(
        RectI16::new(188, BODY_Y + 2, 66, 40),
        ".. UP",
        false,
        UiMsg::BrowserNavigateUp,
    );

    let search_txt = if sb.search_query.is_empty() {
        "SEARCH...".to_owned()
    } else {
        format!("Q: {}", sb.search_query)
    };
    b.icon_button(
        RectI16::new(258, BODY_Y + 2, 168, 40),
        UiIcon::Search,
        search_txt,
        !sb.search_query.is_empty(),
        ACCENT_BLUE,
        UiMsg::OpenKeyboard(KeyboardTarget::BrowserSearch),
    );

    let sort_lbl = match sb.sort_order {
        BrowserSortOrder::DirsFirst => "SORT: DIRS",
        BrowserSortOrder::NameAsc => "SORT: A-Z",
        BrowserSortOrder::NameDesc => "SORT: Z-A",
        BrowserSortOrder::DurationAsc => "SORT: SHORT",
        BrowserSortOrder::DurationDesc => "SORT: LONG",
    };
    b.matte_button(
        RectI16::new(430, BODY_Y + 2, 110, 40),
        sort_lbl,
        false,
        UiMsg::CycleBrowserSortOrder,
    );

    // Live Kit-Build Target Badge
    let tgt_rect = RectI16::new(544, BODY_Y + 2, 178, 40);
    b.fill_rounded(tgt_rect, 4, SURFACE_2);
    b.stroke_rounded(tgt_rect, 4, 1, BORDER_HAIRLINE);
    b.fill_rounded(RectI16::new(546, BODY_Y + 5, 3, 34), 1, rc);
    b.label(
        RectI16::new(554, BODY_Y + 11, 162, 20),
        format!(
            "TARGET: R{:02} · T{:02}",
            t_rack.get() + 1,
            t_track.get() + 1
        ),
        TEXT_PRIMARY,
        crate::FontSize::Badge,
    );
    let next_t = sp16_core::TrackId::clamped((t_track.get() + 1) % 16);
    b.add_target(
        tgt_rect,
        UiMsg::SelectBrowserTarget {
            rack: t_rack,
            track: next_t,
        },
    );

    b.matte_button(
        RectI16::new(726, BODY_Y + 2, 70, 40),
        "CLOSE",
        false,
        UiMsg::NavigateBack,
    );

    // Breadcrumb trail strip (y = 98..118)
    let path_str = if sb.current_path.is_empty() {
        format!("{}:/", sb.root.label())
    } else {
        format!("{}:/{}", sb.root.label(), sb.current_path)
    };
    b.styled_text(
        RectI16::new(10, BODY_Y + 46, 560, 18),
        path_str,
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );
    b.styled_text(
        RectI16::new(580, BODY_Y + 46, 210, 18),
        format!("{} ITEMS · LIVE KIT-BUILD", sb.entries.len()),
        UiTextStyle::Caption,
        UiTextAlign::Right,
        TEXT_MUTED,
    );

    // Filtered Scrollable Directory/File List (x = 6..584, y = 118..360)
    let list_box = RectI16::new(6, BODY_Y + 66, 578, 242);
    b.fill_rounded(list_box, 4, BG_GRAPH);
    b.stroke_rounded(list_box, 4, 1, BORDER_HAIRLINE);
    b.add_drag_target(list_box, DragKind::BrowserListScroll);

    let q_lower = sb.search_query.to_ascii_lowercase();
    let filtered: Vec<(usize, &sp16_model::BrowserEntry)> = sb
        .entries
        .iter()
        .enumerate()
        .filter(|(_, e)| q_lower.is_empty() || e.name.to_ascii_lowercase().contains(&q_lower))
        .collect();

    if filtered.is_empty() {
        b.styled_text(
            RectI16::new(20, BODY_Y + 158, 540, 24),
            "EMPTY DIRECTORY OR NO MATCHES · TAP [.. UP] OR [INTERNAL/USB]",
            UiTextStyle::Body,
            UiTextAlign::Center,
            TEXT_MUTED,
        );
    } else {
        let page_start = (sb.cursor / 5) * 5;
        for (row_idx, &(orig_idx, entry)) in filtered.iter().skip(page_start).take(5).enumerate() {
            let y = BODY_Y + 72 + (row_idx as i16) * 46;
            let is_sel = orig_idx == sb.cursor;
            let row_rect = RectI16::new(12, y, 566, 42);
            let label = if entry.is_dir {
                format!("[DIR] {}", entry.name)
            } else {
                format!(
                    "{} · {}ms · {}ch",
                    entry.name, entry.duration_ms, entry.channels
                )
            };
            b.icon_button(
                row_rect,
                if entry.is_dir {
                    UiIcon::Folder
                } else {
                    UiIcon::Wave
                },
                label,
                is_sel,
                ACCENT_BLUE,
                UiMsg::SelectBrowserCursor(orig_idx),
            );
        }
    }

    // Right Action Deck (x = 590..794, y = 118..360)
    b.semantic_button(
        RectI16::new(590, BODY_Y + 66, 204, 46),
        if sb.preview_active {
            "PREVIEW: PLAYING"
        } else {
            "PREVIEW: OFF"
        },
        sb.preview_active,
        ACCENT_GREEN,
        UiMsg::ToggleBrowserPreview,
    );
    b.matte_button(
        RectI16::new(590, BODY_Y + 118, 98, 44),
        "VOL -",
        false,
        UiMsg::AdjustBrowserPreviewVolume(-0.15),
    );
    b.matte_button(
        RectI16::new(694, BODY_Y + 118, 100, 44),
        format!("VOL {}% +", (sb.preview_volume * 100.0).round() as u16),
        false,
        UiMsg::AdjustBrowserPreviewVolume(0.15),
    );
    b.matte_button(
        RectI16::new(590, BODY_Y + 168, 98, 44),
        "PG UP",
        false,
        UiMsg::ScrollBrowser(-5),
    );
    b.matte_button(
        RectI16::new(694, BODY_Y + 168, 100, 44),
        "PG DN",
        false,
        UiMsg::ScrollBrowser(5),
    );

    let sel_is_dir = sb.selected_entry().is_some_and(|e| e.is_dir);
    b.semantic_button(
        RectI16::new(590, BODY_Y + 220, 204, 88),
        if sel_is_dir {
            "OPEN FOLDER"
        } else {
            "LOAD TO TARGET"
        },
        true,
        ACCENT_GREEN,
        UiMsg::BrowserLoadSelected,
    );

    // Bottom Hint Strip (y = 364..410)
    let hint = RectI16::new(6, BODY_Y + 312, 788, 46);
    b.studio_card(hint, false, BORDER_HAIRLINE);
    b.styled_text(
        RectI16::new(16, BODY_Y + 324, 768, 20),
        "LIVE KIT-BUILD: HIT HARDWARE PADS 1..16 OR HOLD SCENE+PAD TO CHANGE TARGET WITHOUT CLOSING BROWSER",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
}

// ===========================================================================
// 2. 7-Tab Utility Hub (Audio, Display, TouchCal, MidiSync, Storage/Projects/Render, CLAP, System)
// ===========================================================================
pub(crate) fn render_utility_body(
    b: &mut PlanBuilder,
    snap: &AppSnapshot,
    telemetry: &TelemetrySnapshot,
    ui: &UiState,
) {
    // Left Category Rail (x=4, y=52, w=156, h=362)
    let rail = RectI16::new(4, BODY_Y, 156, 362);
    b.fill_rounded(rail, 4, BG_PANEL);
    b.stroke_rounded(rail, 4, 1, BORDER_HAIRLINE);
    b.styled_text(
        RectI16::new(12, BODY_Y + 8, 140, 16),
        "UTILITY",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );

    for (idx, tab) in UtilityTab::ALL.iter().enumerate() {
        let y = BODY_Y + 30 + (idx as i16) * 46;
        b.matte_button(
            RectI16::new(10, y, 144, 40),
            tab.label(),
            snap.utility_tab == *tab,
            UiMsg::SelectUtilityTab(*tab),
        );
    }

    // Right Pane (x=166, y=52, w=630, h=362)
    let pane = RectI16::new(166, BODY_Y, 630, 362);
    b.fill_rounded(pane, 4, BG_PANEL);
    b.stroke_rounded(pane, 4, 1, BORDER_HAIRLINE);

    let (title, settings_count) = match snap.utility_tab {
        UtilityTab::Audio => ("AUDIO", 3u8),
        UtilityTab::Display => ("DISPLAY", 3u8),
        UtilityTab::TouchCal => ("TOUCH CALIBRATION", 2u8),
        UtilityTab::MidiSync => ("MIDI & SYNC", 6u8),
        UtilityTab::StorageUsb => ("STORAGE / PROJECTS / RENDER", 6u8),
        UtilityTab::PluginsClap => ("CLAP PLUGINS", 1u8),
        UtilityTab::SystemPower => ("SYSTEM / POWER", 3u8),
    };
    b.styled_text(
        RectI16::new(pane.x + 10, pane.y + 8, 360, 20),
        title,
        UiTextStyle::BodyStrong,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );
    b.styled_text(
        RectI16::new(pane.x + 430, pane.y + 10, 188, 16),
        format!("{settings_count} SETTINGS"),
        UiTextStyle::Caption,
        UiTextAlign::Right,
        TEXT_SECONDARY,
    );
    b.fill(
        RectI16::new(pane.x + 8, pane.y + 32, pane.w - 16, 1),
        BORDER_HAIRLINE,
    );

    match snap.utility_tab {
        UtilityTab::Audio => render_util_audio(b, snap, pane),
        UtilityTab::Display => render_util_display(b, snap, pane),
        UtilityTab::TouchCal => render_util_touch_cal(b, snap, pane),
        UtilityTab::MidiSync => render_util_midi_sync(b, snap, pane),
        UtilityTab::StorageUsb => render_util_storage_projects_render(b, snap, ui, pane),
        UtilityTab::PluginsClap => render_util_plugins_clap(b, snap, pane),
        UtilityTab::SystemPower => render_util_system_power(b, snap, telemetry, pane),
    }
}

fn util_row_frame(pane: RectI16, row: i16, _h: u16) -> (RectI16, RectI16, RectI16, i16) {
    let y = pane.y + 34 + row * 42;
    let row_h: u16 = 40;
    let row_rect = RectI16::new(pane.x + 8, y, pane.w - 16, row_h);
    let label = RectI16::new(pane.x + 14, y + 10, 276, 18);
    let divider_x = pane.x + 290;
    let value = RectI16::new(pane.x + 298, y, 320, row_h);
    (row_rect, label, value, divider_x)
}

fn draw_util_row_shell(
    b: &mut PlanBuilder,
    pane: RectI16,
    row: i16,
    h: u16,
    label: &str,
) -> RectI16 {
    let (row_rect, label_rect, value_rect, divider_x) = util_row_frame(pane, row, h);
    b.fill_rounded(row_rect, 3, SURFACE_2);
    b.stroke_rounded(row_rect, 3, 1, BORDER_HAIRLINE);
    b.fill(
        RectI16::new(divider_x, row_rect.y + 6, 1, row_rect.h.saturating_sub(12)),
        BORDER_HAIRLINE,
    );
    b.styled_text(
        label_rect,
        label,
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    value_rect
}

fn render_util_audio(b: &mut PlanBuilder, snap: &AppSnapshot, pane: RectI16) {
    let v0 = draw_util_row_shell(b, pane, 0, 40, "AUDIO ENGINE");
    b.styled_text(
        RectI16::new(v0.x + 6, v0.y + 8, v0.w - 12, 16),
        "44.1 kHz FIXED PLL4 · RED-09 SLAVE-FIRST",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );

    let v1 = draw_util_row_shell(b, pane, 1, 40, "DEVICE ROUTING");
    b.styled_text(
        RectI16::new(v1.x + 6, v1.y + 8, v1.w - 12, 16),
        "OUT ak4458audio,0 · IN/AFS ak4452audio,{0,1}",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );

    let v2 = draw_util_row_shell(b, pane, 2, 52, "ALSA PERIOD FRAMES");
    for (idx, frames) in [
        AlsaBufferFrames::F64,
        AlsaBufferFrames::F128,
        AlsaBufferFrames::F256,
    ]
    .iter()
    .enumerate()
    {
        let lbl = match frames {
            AlsaBufferFrames::F64 => "64 (1.45ms)",
            AlsaBufferFrames::F128 => "128 (2.9ms)",
            AlsaBufferFrames::F256 => "256 (5.8ms)",
        };
        b.matte_button(
            RectI16::new(v2.x + (idx as i16) * 106, v2.y + 2, 102, 40),
            lbl,
            snap.config.buffer_frames == *frames,
            UiMsg::SetBufferFrames(*frames),
        );
    }

    let v3 = draw_util_row_shell(b, pane, 3, 52, "ANALOG LIMITER");
    b.matte_button(
        RectI16::new(v3.x, v3.y + 2, 314, 40),
        if snap.config.analog_limiter {
            "ANALOG LIMITER: ON"
        } else {
            "ANALOG LIMITER: OFF"
        },
        snap.config.analog_limiter,
        UiMsg::SetAnalogLimiter(!snap.config.analog_limiter),
    );

    let v4 = draw_util_row_shell(b, pane, 4, 52, "MIDI THRU PASS");
    b.matte_button(
        RectI16::new(v4.x, v4.y + 2, 314, 40),
        if snap.config.midi_pass {
            "MIDI THRU PASS: ON"
        } else {
            "MIDI THRU PASS: OFF"
        },
        snap.config.midi_pass,
        UiMsg::SetMidiPass(!snap.config.midi_pass),
    );

    let v5 = draw_util_row_shell(b, pane, 5, 40, "AUDIO ENGINE");
    b.styled_text(
        RectI16::new(v5.x + 6, v5.y + 8, v5.w - 12, 16),
        "STUDIO AUDIO OUTPUT READY",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_MUTED,
    );
}

fn render_util_display(b: &mut PlanBuilder, snap: &AppSnapshot, pane: RectI16) {
    let v0 = draw_util_row_shell(b, pane, 0, 40, "SCREEN BRIGHTNESS");
    b.styled_text(
        RectI16::new(v0.x + 6, v0.y + 8, v0.w - 12, 16),
        format!(
            "LEVEL {} OF {}",
            snap.config.backlight_level.clamp(1, 5),
            MAX_BACKLIGHT_LEVEL
        ),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );

    let v1 = draw_util_row_shell(b, pane, 1, 52, "SCREEN BRIGHTNESS (1-5)");
    for lvl in MIN_BACKLIGHT_LEVEL..=MAX_BACKLIGHT_LEVEL {
        let x = v1.x + i16::from(lvl - 1) * 62;
        b.matte_button(
            RectI16::new(x, v1.y + 2, 58, 40),
            format!("{lvl}"),
            snap.config.backlight_level == lvl,
            UiMsg::SetBacklight(lvl),
        );
    }

    let v2 = draw_util_row_shell(b, pane, 2, 52, "LED DIMMER (1-4)");
    for dim in MIN_LED_DIMMER..=MAX_LED_DIMMER {
        let x = v2.x + i16::from(dim - 1) * 78;
        b.matte_button(
            RectI16::new(x, v2.y + 2, 74, 40),
            format!("{dim}"),
            snap.config.led_dimmer == dim,
            UiMsg::SetDimmer(dim),
        );
    }

    let v3 = draw_util_row_shell(b, pane, 3, 52, "HEADER TELEMETRY");
    for (idx, (mode, lbl)) in [
        (HeaderTelemetryMode::Dsp, "DSP + °C"),
        (HeaderTelemetryMode::Cpu, "RAM + °C"),
        (HeaderTelemetryMode::Off, "MINIMAL"),
    ]
    .iter()
    .enumerate()
    {
        b.matte_button(
            RectI16::new(v3.x + (idx as i16) * 106, v3.y + 2, 102, 40),
            *lbl,
            snap.config.header_telemetry == *mode,
            UiMsg::SetHeaderTelemetry(*mode),
        );
    }
}

fn render_util_touch_cal(b: &mut PlanBuilder, _snap: &AppSnapshot, pane: RectI16) {
    let v0 = draw_util_row_shell(b, pane, 0, 40, "TOUCH CONTROLLER");
    b.styled_text(
        RectI16::new(v0.x + 6, v0.y + 8, v0.w - 12, 16),
        "DSX1128 RESISTIVE · 5-POINT AFFINE CALIBRATION",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );

    let v1 = draw_util_row_shell(b, pane, 1, 40, "FILTER / GUARD");
    b.styled_text(
        RectI16::new(v1.x + 6, v1.y + 8, v1.w - 12, 16),
        "4-SAMPLE 12 ms DEBOUNCE · JUMP MAX 48 · |DET| >= 1E-6",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );

    let v2 = draw_util_row_shell(b, pane, 2, 52, "CALIBRATION");
    b.matte_button(
        RectI16::new(pane.x + 100, v2.y, 360, 40),
        "START 5-POINT CALIBRATION",
        true,
        UiMsg::StartTouchCal,
    );

    let v3 = draw_util_row_shell(b, pane, 3, 52, "RESET");
    b.matte_button(
        RectI16::new(pane.x + 100, v3.y, 360, 40),
        "RESET CALIBRATION DEFAULT",
        false,
        UiMsg::ResetTouchCalDefault,
    );
}

fn render_util_midi_sync(b: &mut PlanBuilder, snap: &AppSnapshot, pane: RectI16) {
    let pdl = &snap.pro_dj_link;
    let m = &snap.midi;

    let v0 = draw_util_row_shell(b, pane, 0, 40, "PRO DJ LINK");
    b.styled_text(
        RectI16::new(v0.x + 6, v0.y + 8, v0.w - 12, 16),
        format!(
            "PEERS: {} · BPM {:.1}",
            pdl.peer_count,
            (pdl.master_bpm_x100 as f32) / 100.0
        ),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );

    let v1 = draw_util_row_shell(b, pane, 1, 52, "LINK / GUARD");
    b.matte_button(
        RectI16::new(v1.x, v1.y + 2, 102, 40),
        if pdl.enabled { "LINK: ON" } else { "LINK: OFF" },
        pdl.enabled,
        UiMsg::SetProDjLinkEnabled(!pdl.enabled),
    );
    b.matte_button(
        RectI16::new(v1.x + 106, v1.y + 2, 102, 40),
        if pdl.sync_guard {
            "SYNC GUARD: ON"
        } else {
            "SYNC GUARD: OFF"
        },
        pdl.sync_guard,
        UiMsg::SetSyncGuard(!pdl.sync_guard),
    );
    b.semantic_button(
        RectI16::new(v1.x + 212, v1.y + 2, 102, 40),
        if pdl.stage_lock {
            "STAGE LOCK: ON"
        } else {
            "STAGE LOCK: OFF"
        },
        pdl.stage_lock,
        ACCENT_RED,
        UiMsg::SetStageLock(!pdl.stage_lock),
    );

    let v2 = draw_util_row_shell(b, pane, 2, 52, "DIN MIDI");
    b.semantic_button(
        RectI16::new(v2.x, v2.y + 2, 154, 40),
        if m.din_in {
            "DIN IN: ON"
        } else {
            "DIN IN: OFF"
        },
        m.din_in,
        ACCENT_GREEN,
        UiMsg::SetMidiDinIn(!m.din_in),
    );
    b.semantic_button(
        RectI16::new(v2.x + 160, v2.y + 2, 154, 40),
        if m.din_out {
            "DIN OUT: ON"
        } else {
            "DIN OUT: OFF"
        },
        m.din_out,
        ACCENT_GREEN,
        UiMsg::SetMidiDinOut(!m.din_out),
    );

    let v3 = draw_util_row_shell(b, pane, 3, 52, "USB-B MIDI");
    b.matte_button(
        RectI16::new(v3.x, v3.y + 2, 154, 40),
        if m.usb_b_in {
            "USB-B IN: ON"
        } else {
            "USB-B IN: OFF"
        },
        m.usb_b_in,
        UiMsg::SetMidiUsbBIn(!m.usb_b_in),
    );
    b.matte_button(
        RectI16::new(v3.x + 160, v3.y + 2, 154, 40),
        if m.usb_b_out {
            "USB-B OUT: ON"
        } else {
            "USB-B OUT: OFF"
        },
        m.usb_b_out,
        UiMsg::SetMidiUsbBOut(!m.usb_b_out),
    );

    let v4 = draw_util_row_shell(b, pane, 4, 52, "MIDI CLOCK");
    b.matte_button(
        RectI16::new(v4.x, v4.y + 2, 154, 40),
        if m.clock_tx {
            "CLOCK TX: ON"
        } else {
            "CLOCK TX: OFF"
        },
        m.clock_tx,
        UiMsg::SetMidiClockTx(!m.clock_tx),
    );
    b.matte_button(
        RectI16::new(v4.x + 160, v4.y + 2, 154, 40),
        if m.clock_rx {
            "CLOCK RX: ON"
        } else {
            "CLOCK RX: OFF"
        },
        m.clock_rx,
        UiMsg::SetMidiClockRx(!m.clock_rx),
    );
}

fn render_util_storage_projects_render(
    b: &mut PlanBuilder,
    snap: &AppSnapshot,
    ui: &UiState,
    pane: RectI16,
) {
    for (idx, (sv, lbl)) in [
        (UtilityStorageSubView::StorageUsb, "USB & .PRJ"),
        (UtilityStorageSubView::Projects, "PROJECTS"),
        (UtilityStorageSubView::OfflineRender, "STEM RENDER"),
    ]
    .iter()
    .enumerate()
    {
        b.matte_button(
            RectI16::new(pane.x + 10 + (idx as i16) * 202, pane.y + 40, 196, 34),
            *lbl,
            ui.utility_storage_view == *sv,
            UiMsg::SetUtilityStorageSubView(*sv),
        );
    }

    match ui.utility_storage_view {
        UtilityStorageSubView::StorageUsb => {
            let phase = snap.storage_lease.phase();
            let phase_lbl = match phase {
                StorageLeasePhase::LiveMounted => "LIVE MOUNTED",
                StorageLeasePhase::Quiescing => "QUIESCING",
                StorageLeasePhase::Synced => "SYNCED",
                StorageLeasePhase::Unmounted => "UNMOUNTED",
                StorageLeasePhase::UsbExported => "USB EXPORTED",
                StorageLeasePhase::Reclaiming => "RECLAIMING",
                StorageLeasePhase::Faulted => "FAULTED",
            };

            let v0 = draw_util_row_shell(b, pane, 1, 40, "USB STOP LEASE");
            b.styled_text(
                RectI16::new(v0.x + 6, v0.y + 8, v0.w - 12, 16),
                format!("USB STOP LEASE: {phase_lbl}"),
                UiTextStyle::BodyStrong,
                UiTextAlign::Left,
                if phase == StorageLeasePhase::Faulted {
                    ACCENT_RED
                } else if phase == StorageLeasePhase::LiveMounted {
                    ACCENT_GREEN
                } else {
                    ACCENT_AMBER
                },
            );

            let v1 = draw_util_row_shell(b, pane, 2, 40, "SAFETY");
            b.styled_text(
                RectI16::new(v1.x + 6, v1.y + 8, v1.w - 12, 16),
                "NO RAW MMCBLK0 · NO MNT_DETACH · FAT32 B.COMMIT WAL",
                UiTextStyle::Caption,
                UiTextAlign::Left,
                TEXT_SECONDARY,
            );

            let v2 = draw_util_row_shell(b, pane, 3, 52, "LEASE CONTROL");
            match phase {
                StorageLeasePhase::LiveMounted => {
                    b.matte_button(
                        RectI16::new(v2.x, v2.y + 2, 314, 40),
                        "ENTER USB EXPORT",
                        true,
                        UiMsg::StorageLeaseBegin,
                    );
                }
                StorageLeasePhase::UsbExported => {
                    b.semantic_button(
                        RectI16::new(v2.x, v2.y + 2, 154, 40),
                        "RETURN LIVE",
                        true,
                        ACCENT_GREEN,
                        UiMsg::StorageLeaseReturnLive,
                    );
                    b.matte_button(
                        RectI16::new(v2.x + 160, v2.y + 2, 154, 40),
                        "ADVANCE RECLAIM",
                        false,
                        UiMsg::StorageLeaseAdvance,
                    );
                }
                _ => {
                    b.matte_button(
                        RectI16::new(v2.x, v2.y + 2, 154, 40),
                        "ADVANCE PHASE",
                        true,
                        UiMsg::StorageLeaseAdvance,
                    );
                    b.semantic_button(
                        RectI16::new(v2.x + 160, v2.y + 2, 154, 40),
                        "RETURN LIVE",
                        false,
                        ACCENT_GREEN,
                        UiMsg::StorageLeaseReturnLive,
                    );
                }
            }

            let v3 = draw_util_row_shell(b, pane, 4, 52, "LAUNCH / .PRJ");
            let lm_lbl = match snap.launch_mode {
                LaunchMode::Concurrent => "LAUNCH: CONCURRENT",
                LaunchMode::Exclusive => "LAUNCH: EXCLUSIVE",
            };
            b.matte_button(
                RectI16::new(v3.x, v3.y + 2, 120, 40),
                lm_lbl,
                false,
                UiMsg::ToggleLaunchMode,
            );
            b.matte_button(
                RectI16::new(v3.x + 124, v3.y + 2, 92, 40),
                "IMPORT .PRJ",
                false,
                UiMsg::RequestPrjImport,
            );
            b.matte_button(
                RectI16::new(v3.x + 220, v3.y + 2, 94, 40),
                "EXPORT .PRJ",
                false,
                UiMsg::RequestPrjExport,
            );

            let v4 = draw_util_row_shell(b, pane, 5, 40, "LAST REPORT");
            let report_txt = match &snap.last_prj_report {
                Some(rep) => format!(
                    "PRJ REPORT: {} SCENES · {} TRK · {} WARN",
                    rep.exported_scenes,
                    rep.exported_tracks,
                    rep.warnings.len()
                ),
                None => "PRJ REPORT: NONE".to_owned(),
            };
            b.styled_text(
                RectI16::new(v4.x + 6, v4.y + 8, v4.w - 12, 16),
                report_txt,
                UiTextStyle::Caption,
                UiTextAlign::Left,
                TEXT_SECONDARY,
            );
        }
        UtilityStorageSubView::Projects => {
            let pb = &snap.project_browser;
            let v0 = draw_util_row_shell(b, pane, 1, 40, "ACTIVE PROJECT");
            b.styled_text(
                RectI16::new(v0.x + 6, v0.y + 8, v0.w - 12, 16),
                format!("{} (.sixteen CBOR v2)", snap.project_name),
                UiTextStyle::Caption,
                UiTextAlign::Left,
                TEXT_PRIMARY,
            );

            let v1 = draw_util_row_shell(b, pane, 2, 52, "ACTIONS");
            b.matte_button(
                RectI16::new(v1.x, v1.y + 2, 58, 40),
                "NEW",
                false,
                UiMsg::OpenKeyboard(KeyboardTarget::ProjectNew),
            );
            b.semantic_button(
                RectI16::new(v1.x + 62, v1.y + 2, 58, 40),
                "SAVE",
                true,
                ACCENT_GREEN,
                UiMsg::ProjectSaveCurrent,
            );
            b.matte_button(
                RectI16::new(v1.x + 124, v1.y + 2, 72, 40),
                "SAVE AS...",
                false,
                UiMsg::OpenKeyboard(KeyboardTarget::ProjectSaveAs),
            );
            b.matte_button(
                RectI16::new(v1.x + 200, v1.y + 2, 56, 40),
                "OPEN",
                false,
                UiMsg::ProjectOpenSelected,
            );
            b.matte_button(
                RectI16::new(v1.x + 260, v1.y + 2, 58, 40),
                "DELETE",
                false,
                UiMsg::ProjectDeleteSelected,
            );

            let v2 = draw_util_row_shell(b, pane, 3, 170, "PROJECTS");
            if pb.entries.is_empty() {
                b.styled_text(
                    RectI16::new(v2.x + 6, v2.y + 54, v2.w - 12, 24),
                    "NO SAVED PROJECTS DISCOVERED · TAP [SAVE AS...]",
                    UiTextStyle::Caption,
                    UiTextAlign::Center,
                    TEXT_MUTED,
                );
            } else {
                for (idx, entry) in pb.entries.iter().take(4).enumerate() {
                    b.matte_button(
                        RectI16::new(v2.x + 4, v2.y + 6 + (idx as i16) * 40, v2.w - 8, 40),
                        format!("{} [{}]", entry.name, entry.format.label()),
                        idx == pb.cursor,
                        UiMsg::ProjectSelectCursor(idx),
                    );
                }
            }
        }
        UtilityStorageSubView::OfflineRender => {
            let rc = &snap.offline_render;
            let v0 = draw_util_row_shell(b, pane, 1, 40, "OUTPUT");
            b.styled_text(
                RectI16::new(v0.x + 6, v0.y + 8, v0.w - 12, 16),
                format!("OFFLINE WAV STEM RENDER · OUTPUT: {}.WAV", rc.output_name),
                UiTextStyle::Caption,
                UiTextAlign::Left,
                TEXT_PRIMARY,
            );

            let v1 = draw_util_row_shell(b, pane, 2, 52, "FORMAT / MODE / TAIL");
            b.matte_button(
                RectI16::new(v1.x, v1.y + 2, 92, 40),
                rc.bit_depth.label(),
                false,
                UiMsg::RenderCycleBitDepth,
            );
            let mode_lbl = match rc.mode {
                RenderMode::MasterMix => "MODE: MASTER",
                RenderMode::RackStems => "MODE: RACK STEMS",
                RenderMode::TrackStems => "MODE: TRK STEMS",
            };
            b.matte_button(
                RectI16::new(v1.x + 96, v1.y + 2, 110, 40),
                mode_lbl,
                false,
                UiMsg::RenderCycleMode,
            );
            let tail_lbl = match rc.tail_mode {
                RenderTailMode::CutAtEnd => "TAIL: CUT",
                RenderTailMode::LeaveTail { max_tail_secs } => {
                    if max_tail_secs == 4 {
                        "TAIL: LEAVE 4s"
                    } else {
                        "TAIL: LEAVE"
                    }
                }
                RenderTailMode::WrapAround => "TAIL: WRAP",
            };
            b.matte_button(
                RectI16::new(v1.x + 210, v1.y + 2, 104, 40),
                tail_lbl,
                false,
                UiMsg::RenderCycleTailMode,
            );

            let v2 = draw_util_row_shell(b, pane, 3, 52, "RANGE / NORMALIZE");
            b.matte_button(
                RectI16::new(v2.x, v2.y + 2, 104, 40),
                if rc.normalize {
                    "NORMALIZE: ON"
                } else {
                    "NORMALIZE: OFF"
                },
                rc.normalize,
                UiMsg::RenderToggleNormalize,
            );
            b.matte_button(
                RectI16::new(v2.x + 108, v2.y + 2, 102, 40),
                format!("BARS {}..{} -", rc.start_bar, rc.end_bar),
                false,
                UiMsg::RenderAdjustEndBar(-4),
            );
            b.matte_button(
                RectI16::new(v2.x + 214, v2.y + 2, 100, 40),
                "END BAR +4",
                false,
                UiMsg::RenderAdjustEndBar(4),
            );

            let v3 = draw_util_row_shell(b, pane, 4, 40, "PROGRESS");
            let prog_rect = RectI16::new(v3.x + 4, v3.y + 6, v3.w - 8, 18);
            b.meter_bar_h(prog_rect, rc.progress_pct, Some(ACCENT_GREEN));
            b.styled_text(
                prog_rect,
                if rc.active {
                    format!("RENDERING... {}%", rc.progress_pct)
                } else {
                    format!("READY · {}% COMPLETE", rc.progress_pct)
                },
                UiTextStyle::Caption,
                UiTextAlign::Center,
                TEXT_PRIMARY,
            );

            let v4 = draw_util_row_shell(b, pane, 5, 40, "RENDER");
            b.semantic_button(
                RectI16::new(v4.x, v4.y - 2, 314, 40),
                "START OFFLINE RENDER",
                true,
                ACCENT_GREEN,
                UiMsg::StartOfflineRender,
            );
        }
    }
}

fn render_util_plugins_clap(b: &mut PlanBuilder, snap: &AppSnapshot, pane: RectI16) {
    let v0 = draw_util_row_shell(b, pane, 0, 40, "CLAP 1.2 PLUGINS");
    b.styled_text(
        RectI16::new(v0.x + 6, v0.y + 8, 180, 16),
        format!("{} DISCOVERED", snap.clap_catalog.len()),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );
    b.matte_button(
        RectI16::new(v0.x + 170, v0.y + 2, 144, 40),
        "RESCAN CLAP PLUGINS",
        true,
        UiMsg::RescanClapPlugins,
    );

    let v1 = draw_util_row_shell(b, pane, 1, 270, "CATALOG");
    if snap.clap_catalog.is_empty() {
        b.styled_text(
            RectI16::new(v1.x + 8, v1.y + 110, v1.w - 16, 24),
            "NO ELF32 ARMHF CLAP PLUGINS FOUND · TAP [RESCAN CLAP PLUGINS]",
            UiTextStyle::Body,
            UiTextAlign::Center,
            TEXT_MUTED,
        );
    } else {
        for (idx, desc) in snap.clap_catalog.iter().take(5).enumerate() {
            let y = v1.y + 6 + (idx as i16) * 52;
            let card = RectI16::new(v1.x + 4, y, v1.w - 8, 46);
            b.studio_card(card, false, BORDER_HAIRLINE);
            let kind = match desc.kind {
                ClapPluginKind::Instrument => "INST",
                ClapPluginKind::Effect => "FX",
            };
            b.styled_text(
                RectI16::new(card.x + 10, card.y + 6, 290, 18),
                format!("{} · {} [{}]", desc.name, desc.vendor, kind),
                UiTextStyle::BodyStrong,
                UiTextAlign::Left,
                TEXT_PRIMARY,
            );
            b.styled_text(
                RectI16::new(card.x + 10, card.y + 25, 290, 15),
                format!(
                    "ID: {} · ABI: {}",
                    desc.id,
                    if desc.abi_verified {
                        "ELF32 ARMHF OK"
                    } else {
                        "UNVERIFIED"
                    }
                ),
                UiTextStyle::Caption,
                UiTextAlign::Left,
                if desc.abi_verified {
                    ACCENT_GREEN
                } else {
                    ACCENT_RED
                },
            );
        }
    }
}

fn render_util_system_power(
    b: &mut PlanBuilder,
    snap: &AppSnapshot,
    telemetry: &TelemetrySnapshot,
    pane: RectI16,
) {
    let cal = &snap.prophet6.calibration;

    // Row 0: SYSTEM STATUS
    let v0 = draw_util_row_shell(b, pane, 0, 40, "SYSTEM STATUS");
    b.styled_text(
        RectI16::new(v0.x + 6, v0.y + 11, v0.w - 12, 18),
        format!(
            "CPU {}% · {:.0}°C · RAM {}/{} MiB",
            telemetry.dsp_load_pct,
            telemetry.thermal_c,
            telemetry.ram_used_mib,
            telemetry.ram_budget_mib,
        ),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        if telemetry.thermal_c >= 75.0 {
            ACCENT_AMBER
        } else {
            TEXT_PRIMARY
        },
    );

    // Row 1: ANALOG FILTER CAL
    let v1 = draw_util_row_shell(b, pane, 1, 40, "ANALOG FILTER CAL");
    let (cal_label, cal_color) = if cal.calibrated {
        ("ANALOG FILTER: CALIBRATED", ACCENT_GREEN)
    } else if cal.last_run_epoch > 0 {
        ("ANALOG FILTER: FAULT", ACCENT_RED)
    } else {
        ("ANALOG FILTER: READY", TEXT_PRIMARY)
    };
    b.styled_text(
        RectI16::new(v1.x + 6, v1.y + 11, 194, 18),
        cal_label,
        UiTextStyle::Caption,
        UiTextAlign::Left,
        cal_color,
    );
    b.matte_button(
        RectI16::new(v1.x + 204, v1.y, 114, 40),
        "CALIBRATE",
        cal.calibrated,
        UiMsg::RunProphet6PingCal,
    );

    // Row 2: POWER & EXIT
    let v2 = draw_util_row_shell(b, pane, 2, 40, "POWER & EXIT");
    b.icon_button(
        RectI16::new(v2.x, v2.y, 318, 40),
        UiIcon::Power,
        "OPEN POWER & EXIT MENU",
        false,
        ACCENT_RED,
        UiMsg::OpenPowerSheet,
    );
}

// ===========================================================================
// 3. Floating Rename Dialog + Bottom-Docked Compact QWERTY Keyboard Overlay
// ===========================================================================
const KB_SCRIM: ColorRgba8 = ColorRgba8::rgba(0, 0, 0, 175);
const KB_PRIMARY_BLUE: ColorRgba8 = ColorRgba8::rgb(46, 139, 255);
const KB_HEADER_DIVIDER: ColorRgba8 = ColorRgba8::rgb(58, 67, 82);

fn draw_kb_key(
    b: &mut PlanBuilder,
    rect: RectI16,
    label: impl Into<String>,
    fill: ColorRgba8,
    text_color: ColorRgba8,
    border: Option<ColorRgba8>,
    action: UiMsg,
) {
    b.fill_rounded(rect, 3, fill);
    if let Some(bc) = border {
        b.stroke_rounded(rect, 3, 1, bc);
    }
    b.styled_text(
        rect,
        label,
        UiTextStyle::Body,
        UiTextAlign::Center,
        text_color,
    );
    b.add_compact_target(rect, action);
}

pub(crate) fn render_software_keyboard_modal(b: &mut PlanBuilder, ui: &UiState) {
    // 1. Live dimmed background: full-screen semi-transparent scrim over the active screen.
    b.compact_hit_targets.clear();
    b.fill(RectI16::FULL_SCREEN, KB_SCRIM);
    b.add_target(RectI16::new(0, BODY_Y, SCREEN_W, BODY_H), UiMsg::NoOp);

    // 2. Centered top Rename / Input Dialog card (x=130..670, y=30..242, w=540, h=212).
    let dialog = RectI16::new(130, 30, 540, 212);
    b.shadow(dialog, 5, 10, SHADOW_MODAL);
    b.fill_rounded(dialog, 4, BG_MODAL);

    // Dialog header bar with 2px primary blue top accent strip and bottom divider.
    b.fill(RectI16::new(131, 31, 538, 31), SURFACE_2);
    b.fill(RectI16::new(131, 30, 538, 2), KB_PRIMARY_BLUE);
    b.fill(RectI16::new(130, 62, 540, 1), KB_HEADER_DIVIDER);
    b.stroke_rounded(dialog, 4, 1, BORDER_STRONG);

    let title = ui
        .keyboard
        .target
        .map_or("TEXT INPUT", KeyboardTarget::title);
    let subtitle = ui
        .keyboard
        .target
        .map_or("Enter text", KeyboardTarget::subtitle);

    b.styled_text(
        RectI16::new(180, 36, 440, 20),
        title,
        UiTextStyle::BodyStrong,
        UiTextAlign::Center,
        TEXT_PRIMARY,
    );

    // Top-right close 'X' button.
    let close_rect = RectI16::new(634, 33, 32, 26);
    b.styled_text(
        close_rect,
        "X",
        UiTextStyle::Body,
        UiTextAlign::Center,
        TEXT_SECONDARY,
    );
    b.add_compact_target(close_rect, UiMsg::KeyboardCancel);

    // Contextual subtitle.
    b.styled_text(
        RectI16::new(160, 68, 480, 16),
        subtitle,
        UiTextStyle::Caption,
        UiTextAlign::Center,
        TEXT_SECONDARY,
    );

    // Crisp blue-bordered input text box (h=34) with live buffer + caret.
    let input_rect = RectI16::new(160, 87, 480, 34);
    b.fill_rounded(input_rect, 3, BG_MODAL);
    b.stroke_rounded(input_rect, 3, 2, KB_PRIMARY_BLUE);
    b.styled_text(
        RectI16::new(170, 93, 460, 22),
        format!("{}_", ui.keyboard.buffer),
        UiTextStyle::Value,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );

    // Character limit caption.
    b.styled_text(
        RectI16::new(160, 126, 200, 16),
        "Max 24 chars",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_MUTED,
    );

    // Row of 8 quick-tag pills: [KICK] [SNARE] [CLAP] [HAT] [BASS] [LEAD] [PAD] [FX].
    for (idx, &tag) in KEYBOARD_QUICK_TAGS.iter().enumerate() {
        let pill = RectI16::new(160 + (idx as i16) * 60, 147, 56, 28);
        let selected = ui.keyboard.buffer.eq_ignore_ascii_case(tag);
        b.fill_rounded(pill, 3, SURFACE_2);
        b.stroke_rounded(
            pill,
            3,
            1,
            if selected {
                KB_PRIMARY_BLUE
            } else {
                BORDER_STRONG
            },
        );
        b.styled_text(
            pill,
            tag,
            UiTextStyle::Caption,
            UiTextAlign::Center,
            TEXT_PRIMARY,
        );
        b.add_compact_target(pill, UiMsg::KeyboardQuickTag(idx as u8));
    }

    // Action row: [CANCEL] + bright blue primary [OK] (both 150x40 inside BODY band).
    let cancel_rect = RectI16::new(160, 189, 150, 40);
    b.fill_rounded(cancel_rect, 4, SURFACE_2);
    b.stroke_rounded(cancel_rect, 4, 1, BORDER_STRONG);
    b.styled_text(
        cancel_rect,
        "CANCEL",
        UiTextStyle::BodyStrong,
        UiTextAlign::Center,
        TEXT_PRIMARY,
    );
    b.add_target(cancel_rect, UiMsg::KeyboardCancel);

    let ok_rect = RectI16::new(325, 189, 150, 40);
    b.fill_rounded(ok_rect, 4, KB_PRIMARY_BLUE);
    b.styled_text(
        ok_rect,
        "OK",
        UiTextStyle::BodyStrong,
        UiTextAlign::Center,
        BG_CANVAS,
    );
    b.add_target(ok_rect, UiMsg::KeyboardSubmit);

    // 3. Bottom-docked compact 4-row QWERTY keyboard (x=0..800, y=320..480).
    b.fill(RectI16::new(0, 320, SCREEN_W, 160), BG_MODAL);
    b.fill(RectI16::new(0, 320, SCREEN_W, 1), BORDER_HAIRLINE);

    let row0_chars = if ui.keyboard.symbols {
        "1234567890"
    } else {
        "qwertyuiop"
    };
    let row1_chars = if ui.keyboard.symbols {
        "!@#$%&*()"
    } else {
        "asdfghjkl"
    };
    let row2_chars = if ui.keyboard.symbols {
        "+=/:;?,-_."
    } else {
        "zxcvbnm-_."
    };

    // Row 0 (y=328): q w e r t y u i o p [BKSP]
    for (c_idx, ch) in row0_chars.chars().enumerate() {
        let disp = if ui.keyboard.uppercase && !ui.keyboard.symbols {
            ch.to_ascii_uppercase()
        } else {
            ch
        };
        let rect = RectI16::new(14 + (c_idx as i16) * 70, 328, 65, 34);
        draw_kb_key(
            b,
            rect,
            disp.to_string(),
            SURFACE_2,
            TEXT_PRIMARY,
            None,
            UiMsg::KeyboardChar(ch),
        );
    }
    draw_kb_key(
        b,
        RectI16::new(714, 328, 72, 34),
        "BKSP",
        SURFACE_3,
        TEXT_PRIMARY,
        None,
        UiMsg::KeyboardBackspace,
    );

    // Row 1 (y=366): a s d f g h j k l [OK (bright blue)]
    for (c_idx, ch) in row1_chars.chars().enumerate() {
        let disp = if ui.keyboard.uppercase && !ui.keyboard.symbols {
            ch.to_ascii_uppercase()
        } else {
            ch
        };
        let rect = RectI16::new(14 + (c_idx as i16) * 70, 366, 65, 34);
        draw_kb_key(
            b,
            rect,
            disp.to_string(),
            SURFACE_2,
            TEXT_PRIMARY,
            None,
            UiMsg::KeyboardChar(ch),
        );
    }
    draw_kb_key(
        b,
        RectI16::new(644, 366, 142, 34),
        "OK",
        KB_PRIMARY_BLUE,
        BG_CANVAS,
        None,
        UiMsg::KeyboardSubmit,
    );

    // Row 2 (y=404): [SHIFT] z x c v b n m - _ .
    draw_kb_key(
        b,
        RectI16::new(14, 404, 65, 34),
        if ui.keyboard.uppercase {
            "CAPS"
        } else {
            "SHIFT"
        },
        SURFACE_3,
        TEXT_PRIMARY,
        if ui.keyboard.uppercase {
            Some(KB_PRIMARY_BLUE)
        } else {
            None
        },
        UiMsg::KeyboardToggleShift,
    );
    for (c_idx, ch) in row2_chars.chars().enumerate() {
        let disp = if ui.keyboard.uppercase && !ui.keyboard.symbols {
            ch.to_ascii_uppercase()
        } else {
            ch
        };
        let w = if c_idx == 9 { 72 } else { 65 };
        let rect = RectI16::new(84 + (c_idx as i16) * 70, 404, w, 34);
        draw_kb_key(
            b,
            rect,
            disp.to_string(),
            SURFACE_2,
            TEXT_PRIMARY,
            None,
            UiMsg::KeyboardChar(ch),
        );
    }

    // Row 3 (y=442): [123] [SPACE (wide)] [CLR]
    draw_kb_key(
        b,
        RectI16::new(14, 442, 100, 34),
        if ui.keyboard.symbols { "ABC" } else { "123" },
        SURFACE_3,
        TEXT_PRIMARY,
        if ui.keyboard.symbols {
            Some(KB_PRIMARY_BLUE)
        } else {
            None
        },
        UiMsg::KeyboardToggleSymbols,
    );
    draw_kb_key(
        b,
        RectI16::new(120, 442, 544, 34),
        "SPACE",
        SURFACE_3,
        TEXT_PRIMARY,
        None,
        UiMsg::KeyboardChar(' '),
    );
    draw_kb_key(
        b,
        RectI16::new(670, 442, 116, 34),
        "CLR",
        SURFACE_3,
        TEXT_PRIMARY,
        None,
        UiMsg::KeyboardClear,
    );
}

// ===========================================================================
// 4. Fullscreen TouchCal, PowerSheet, ContextSheet, Toast
// ===========================================================================
pub(crate) fn render_touch_cal_fullscreen(b: &mut PlanBuilder, snap: &AppSnapshot) {
    b.clear(BG_CANVAS);

    let Some(cal) = &snap.touch_cal else {
        b.semantic_button(
            RectI16::new(300, 210, 200, 60),
            "ABORT CALIBRATION",
            true,
            ACCENT_RED,
            UiMsg::AbortTouchCal,
        );
        return;
    };

    if cal.is_capturing() {
        let idx = usize::from(cal.step.min(4));
        let target = cal.targets[idx];
        b.crosshair(target.0 as i16, target.1 as i16, 18, ACCENT_BLUE);
        b.styled_text(
            RectI16::new(100, 180, 600, 32),
            format!("TOUCH CALIBRATION · TAP CROSSHAIR {} / 5", idx + 1),
            UiTextStyle::Value,
            UiTextAlign::Center,
            TEXT_PRIMARY,
        );
        b.matte_button(
            RectI16::new(300, 400, 200, 52),
            "ABORT",
            false,
            UiMsg::AbortTouchCal,
        );
    } else if cal.is_ready_to_save() {
        b.styled_text(
            RectI16::new(80, 140, 640, 32),
            "CALIBRATION READY · TAP ANYWHERE TO TEST OR SAVE",
            UiTextStyle::Value,
            UiTextAlign::Center,
            ACCENT_GREEN,
        );
        if let Some(pt) = cal.test_point {
            b.crosshair(pt.x as i16, pt.y as i16, 16, ACCENT_AMBER);
        }
        // Covers (180, 420) for WF-02 smoke and unit tests!
        b.semantic_button(
            RectI16::new(60, 396, 240, 52),
            "SAVE CALIBRATION",
            true,
            ACCENT_GREEN,
            UiMsg::SaveTouchCal,
        );
        b.matte_button(
            RectI16::new(320, 396, 210, 52),
            "RETRY",
            false,
            UiMsg::StartTouchCal,
        );
        b.matte_button(
            RectI16::new(550, 396, 190, 52),
            "ABORT",
            false,
            UiMsg::AbortTouchCal,
        );
    } else {
        let phase_msg = if cal.last_error.is_some() {
            "CALIBRATION FAILED (DEGENERATE POINTS)"
        } else {
            "TOUCH CALIBRATION"
        };
        b.styled_text(
            RectI16::new(80, 160, 640, 32),
            phase_msg,
            UiTextStyle::Value,
            UiTextAlign::Center,
            ACCENT_RED,
        );
        b.matte_button(
            RectI16::new(160, 396, 220, 52),
            "RETRY CALIBRATION",
            true,
            UiMsg::StartTouchCal,
        );
        b.matte_button(
            RectI16::new(420, 396, 220, 52),
            "ABORT",
            false,
            UiMsg::AbortTouchCal,
        );
    }
}

pub(crate) fn render_power_sheet_modal(b: &mut PlanBuilder) {
    let body_rect = RectI16::new(0, BODY_Y, SCREEN_W, BODY_H);
    b.compact_hit_targets.clear();
    b.fill(body_rect, BG_MODAL_SCRIM);
    b.add_target(body_rect, UiMsg::NoOp);

    let modal = RectI16::new(180, BODY_Y + 46, 440, 290);
    b.shadow(modal, 6, 10, SHADOW_MODAL);
    b.fill_rounded(modal, 6, BG_MODAL);
    b.stroke_rounded(modal, 6, 2, BORDER_STRONG);

    b.icon(
        UiIcon::Power,
        RectI16::new(386, BODY_Y + 58, 28, 28),
        ACCENT_RED,
    );
    b.styled_text(
        RectI16::new(200, BODY_Y + 90, 400, 26),
        "SP16:LIVE POWER & EXIT",
        UiTextStyle::Value,
        UiTextAlign::Center,
        TEXT_PRIMARY,
    );
    b.styled_text(
        RectI16::new(200, BODY_Y + 120, 400, 20),
        "AUDIO HARD-MUTE & ATOMIC CONFIG FLUSH BEFORE EXIT",
        UiTextStyle::Caption,
        UiTextAlign::Center,
        TEXT_SECONDARY,
    );

    // Covers (400, 250) for WF-01 smoke and unit tests!
    b.matte_button(
        RectI16::new(220, 224, 360, 50),
        "RETURN TO SP16BOOT",
        true,
        UiMsg::PowerReturnToBootmenu,
    );
    b.semantic_button(
        RectI16::new(220, 280, 360, 44),
        "SAFE POWER OFF",
        true,
        ACCENT_RED,
        UiMsg::PowerSafeOff,
    );
    b.matte_button(
        RectI16::new(220, 330, 360, 44),
        "CANCEL",
        false,
        UiMsg::PowerCancel,
    );
}

pub(crate) fn render_context_sheet_modal(b: &mut PlanBuilder, snap: &AppSnapshot) {
    let body_rect = RectI16::new(0, BODY_Y, SCREEN_W, BODY_H);
    b.compact_hit_targets.clear();
    b.fill(body_rect, BG_MODAL_SCRIM);
    b.add_target(body_rect, UiMsg::NoOp);

    let modal = RectI16::new(120, BODY_Y + 24, 560, 316);
    b.shadow(modal, 6, 10, SHADOW_MODAL);
    b.fill_rounded(modal, 6, BG_MODAL);
    b.stroke_rounded(modal, 6, 2, BORDER_STRONG);

    b.styled_text(
        RectI16::new(140, BODY_Y + 38, 420, 22),
        format!(
            "CONTEXT ACTIONS · R{:02}·T{:02}",
            snap.focus.focused_rack.get() + 1,
            snap.focus.selected_track.get() + 1
        ),
        UiTextStyle::BodyStrong,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );
    b.matte_button(
        RectI16::new(580, BODY_Y + 30, 88, 40),
        "CLOSE",
        false,
        UiMsg::CloseContextSheet,
    );

    let actions: [(ContextAction, &str); 6] = [
        (ContextAction::CopyTrack, "COPY TRACK"),
        (ContextAction::PasteTrack, "PASTE TRACK"),
        (ContextAction::ClearTrack, "CLEAR TRACK"),
        (ContextAction::DuplicateRack, "DUP RACK"),
        (ContextAction::ClearPattern, "CLEAR PAT"),
        (ContextAction::AssignProphet6, "ASSIGN P6 AFS"),
    ];
    for (idx, (act, lbl)) in actions.iter().enumerate() {
        let col = idx % 2;
        let row = idx / 2;
        let x = 140 + (col as i16) * 264;
        let y = BODY_Y + 86 + (row as i16) * 62;
        b.matte_button(
            RectI16::new(x, y, 256, 52),
            *lbl,
            snap.context_sheet.selected == idx,
            UiMsg::ExecuteContextAction(*act),
        );
    }

    b.matte_button(
        RectI16::new(140, BODY_Y + 280, 256, 48),
        "UNDO LAST",
        false,
        UiMsg::GlobalUndo,
    );
    b.semantic_button(
        RectI16::new(404, BODY_Y + 280, 256, 48),
        "GLOBAL PANIC",
        true,
        ACCENT_RED,
        UiMsg::GlobalPanic,
    );
}

pub(crate) fn render_toast_banner(b: &mut PlanBuilder, message: &str) {
    let rect = RectI16::new(120, BODY_Y + 312, 560, 44);
    b.shadow(rect, 4, 8, SHADOW_MODAL);
    b.fill_rounded(rect, 4, BG_MODAL);
    b.stroke_rounded(rect, 4, 1, ACCENT_AMBER);
    b.styled_text(
        RectI16::new(134, BODY_Y + 324, 532, 20),
        message,
        UiTextStyle::Badge,
        UiTextAlign::Left,
        ACCENT_AMBER,
    );
    b.add_compact_target(rect, UiMsg::ClearToast);
}
