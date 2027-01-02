//! Pixel-perfect `sixteen-ui` Hierarchical Live Kit-Build `SampleBrowser`, 7-Tab `Utility` Hub,
//! On-Screen `SoftwareKeyboard`, Fullscreen `TouchCal`, `PowerSheet`, `ContextSheet`, and `Toast`.

use sp16_core::ScreenId;
use sp16_model::{
    AlsaBufferFrames, AppSnapshot, BrowserSortOrder, BrowserStorageRoot, ClapPluginKind,
    ContextAction, HeaderTelemetryMode, LaunchMode, RenderMode, RenderTailMode, ScaleType,
    StorageLeasePhase, UtilityTab, MAX_BACKLIGHT_LEVEL, MAX_LED_DIMMER, MIN_BACKLIGHT_LEVEL,
    MIN_LED_DIMMER,
};

use crate::msg::{
    sample_browser_selected_entry, sample_browser_selected_orig_index, DragKind, KeyboardTarget,
    UiState, UtilityStorageSubView, WaveSliceMode, KEYBOARD_QUICK_TAGS,
};
use crate::theme::{
    rack_color, with_alpha, ACCENT_AMBER, ACCENT_BLUE, ACCENT_GREEN, ACCENT_RED, BG_CANVAS,
    BG_CARD_SEL, BG_GRAPH, BG_MODAL, BG_MODAL_SCRIM, BORDER_HAIRLINE, BORDER_STRONG, SHADOW_MODAL,
    SURFACE_1, SURFACE_2, SURFACE_3, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
};
use crate::view::{PlanBuilder, TelemetrySnapshot, BODY_Y};
use crate::{ColorRgba8, RectI16, UiIcon, UiMsg, UiTextAlign, UiTextStyle, BODY_H, SCREEN_W};

// ===========================================================================
// 1. Hierarchical Live Kit-Build SampleBrowser (INV-V3-10, WF-04/WF-06)
// ===========================================================================
const OVERLAY_CARD_BG: ColorRgba8 = ColorRgba8::rgb(17, 20, 25);
const OVERLAY_PRIMARY_BLUE: ColorRgba8 = ColorRgba8::rgb(46, 139, 255);

pub(crate) fn render_sample_browser_body(b: &mut PlanBuilder, snap: &AppSnapshot) {
    let sb = &snap.sample_browser;
    let t_rack = sb.target.rack;
    let t_track = sb.target.track;
    let rc = rack_color(t_rack.index());

    // Subtle dimmed backdrop inside the body band so the floating console stands out.
    b.fill(
        RectI16::new(0, BODY_Y, SCREEN_W, BODY_H),
        ColorRgba8::rgba(0, 0, 0, 120),
    );

    // Floating console overlay window (x = 28..772, y = 72..418, w = 744, h = 346)
    let win = RectI16::new(28, BODY_Y + 2, 744, BODY_H - 4);
    b.shadow(win, 6, 10, SHADOW_MODAL);
    b.fill_rounded(win, 6, OVERLAY_CARD_BG);
    b.stroke_rounded(win, 6, 1, BORDER_STRONG);

    // Header bar (y = 72..116)
    b.fill(
        RectI16::new(win.x + 1, BODY_Y + 46, win.w.saturating_sub(2), 1),
        BORDER_HAIRLINE,
    );
    b.styled_text(
        RectI16::new(40, BODY_Y + 8, 198, 18),
        "SAMPLE BROWSER",
        UiTextStyle::BodyStrong,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );
    let path_str = if sb.current_path.is_empty() {
        format!("{}:/", sb.root.label())
    } else {
        format!("{}:/{}", sb.root.label(), sb.current_path)
    };
    b.styled_text(
        RectI16::new(40, BODY_Y + 26, 200, 14),
        path_str,
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_MUTED,
    );

    // Header controls (all >= 44x40, y = 74..114, zero overlap)
    b.matte_button(
        RectI16::new(246, BODY_Y + 4, 56, 40),
        "INT",
        sb.root == BrowserStorageRoot::Emmc,
        UiMsg::SetBrowserStorageRoot(BrowserStorageRoot::Emmc),
    );
    b.matte_button(
        RectI16::new(306, BODY_Y + 4, 54, 40),
        "USB",
        sb.root == BrowserStorageRoot::Usb,
        UiMsg::SetBrowserStorageRoot(BrowserStorageRoot::Usb),
    );
    b.matte_button(
        RectI16::new(364, BODY_Y + 4, 58, 40),
        ".. UP",
        false,
        UiMsg::BrowserNavigateUp,
    );
    let sort_lbl = match sb.sort_order {
        BrowserSortOrder::DirsFirst => "DIRS",
        BrowserSortOrder::NameAsc => "A-Z",
        BrowserSortOrder::NameDesc => "Z-A",
        BrowserSortOrder::DurationAsc => "SHORT",
        BrowserSortOrder::DurationDesc => "LONG",
    };
    b.matte_button(
        RectI16::new(426, BODY_Y + 4, 72, 40),
        sort_lbl,
        false,
        UiMsg::CycleBrowserSortOrder,
    );

    // Live Kit-Build Target Badge (preserves exact "TARGET: R{:02} · T{:02}" contract)
    let tgt_rect = RectI16::new(504, BODY_Y + 4, 186, 40);
    b.fill_rounded(tgt_rect, 4, SURFACE_2);
    b.stroke_rounded(tgt_rect, 4, 1, BORDER_HAIRLINE);
    b.fill_rounded(
        RectI16::new(tgt_rect.x + 2, tgt_rect.y + 4, 3, tgt_rect.h - 8),
        1,
        rc,
    );
    b.label(
        RectI16::new(tgt_rect.x + 10, tgt_rect.y + 8, 170, 20),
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
        RectI16::new(696, BODY_Y + 4, 68, 40),
        "X CLOSE",
        false,
        UiMsg::NavigateBack,
    );

    // Filtered list preparation
    let q_lower = sb.search_query.to_ascii_lowercase();
    let filtered: Vec<(usize, &sp16_model::BrowserEntry)> = sb
        .entries
        .iter()
        .enumerate()
        .filter(|(_, e)| q_lower.is_empty() || e.name.to_ascii_lowercase().contains(&q_lower))
        .collect();

    // Left 2/3 Pane: Scrollable File/Folder List (x = 40..520, y = 122..384)
    let list_box = RectI16::new(40, 122, 480, 262);
    b.fill_rounded(list_box, 4, BG_GRAPH);
    b.stroke_rounded(list_box, 4, 1, BORDER_HAIRLINE);
    b.add_drag_target(list_box, DragKind::BrowserListScroll);

    // List header strip
    b.fill(RectI16::new(41, 123, 478, 22), SURFACE_2);
    b.fill(RectI16::new(41, 145, 478, 1), BORDER_HAIRLINE);
    b.styled_text(
        RectI16::new(50, 127, 310, 14),
        if sb.search_query.is_empty() {
            "FILES & FOLDERS".to_owned()
        } else {
            format!("FILTER: {}", sb.search_query)
        },
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    b.styled_text(
        RectI16::new(370, 127, 140, 14),
        format!("{} ITEMS", filtered.len()),
        UiTextStyle::Caption,
        UiTextAlign::Right,
        TEXT_MUTED,
    );

    if filtered.is_empty() {
        b.styled_text(
            RectI16::new(56, 244, 448, 24),
            "EMPTY FOLDER OR NO MATCHES · TAP [.. UP] OR [INT/USB]",
            UiTextStyle::Body,
            UiTextAlign::Center,
            TEXT_MUTED,
        );
    } else {
        let last_page_start = (filtered.len().saturating_sub(1) / 5) * 5;
        let page_start = ((sb.cursor / 5) * 5).min(last_page_start);
        let selected_orig = sample_browser_selected_orig_index(sb);
        for (row_idx, &(orig_idx, entry)) in filtered.iter().skip(page_start).take(5).enumerate() {
            let y = 151 + (row_idx as i16) * 46;
            let is_sel = selected_orig == Some(orig_idx);
            let row_rect = RectI16::new(46, y, 468, 44);
            let fill = if is_sel {
                crate::theme::BG_CARD_SEL
            } else {
                SURFACE_2
            };
            b.fill_rounded(row_rect, 3, fill);
            b.stroke_rounded(
                row_rect,
                3,
                1,
                if is_sel {
                    OVERLAY_PRIMARY_BLUE
                } else {
                    BORDER_HAIRLINE
                },
            );
            if is_sel {
                b.fill(
                    RectI16::new(row_rect.x, row_rect.y + 1, 3, row_rect.h - 2),
                    OVERLAY_PRIMARY_BLUE,
                );
            }
            b.icon(
                if entry.is_dir {
                    UiIcon::Folder
                } else {
                    UiIcon::Wave
                },
                RectI16::new(row_rect.x + 12, row_rect.y + 15, 14, 14),
                if is_sel {
                    OVERLAY_PRIMARY_BLUE
                } else {
                    TEXT_SECONDARY
                },
            );
            b.styled_text(
                RectI16::new(row_rect.x + 32, row_rect.y + 12, 270, 20),
                entry.name.clone(),
                if is_sel {
                    UiTextStyle::BodyStrong
                } else {
                    UiTextStyle::Body
                },
                UiTextAlign::Left,
                if is_sel {
                    OVERLAY_PRIMARY_BLUE
                } else {
                    TEXT_PRIMARY
                },
            );
            let meta = if entry.is_dir {
                "FOLDER".to_owned()
            } else {
                format!("{}ms · {}ch", entry.duration_ms, entry.channels)
            };
            b.styled_text(
                RectI16::new(row_rect.x + 306, row_rect.y + 14, 134, 16),
                meta,
                UiTextStyle::Caption,
                UiTextAlign::Right,
                TEXT_SECONDARY,
            );
            if is_sel {
                b.icon(
                    UiIcon::Check,
                    RectI16::new(row_rect.x + 446, row_rect.y + 15, 14, 14),
                    OVERLAY_PRIMARY_BLUE,
                );
            }
            b.add_target(row_rect, UiMsg::SelectBrowserCursor(page_start + row_idx));
        }
    }

    // Right 1/3 Pane: SELECTED SAMPLE Preview Card + Action Deck (x = 532..760, y = 122..384)
    let preview_card = RectI16::new(532, 122, 228, 86);
    b.fill_rounded(preview_card, 4, SURFACE_2);
    b.stroke_rounded(preview_card, 4, 1, BORDER_HAIRLINE);
    b.styled_text(
        RectI16::new(544, 129, 204, 14),
        "SELECTED SAMPLE",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_MUTED,
    );
    let sel_entry = sample_browser_selected_entry(sb);
    let sel_name = sel_entry.map_or("NO SELECTION", |e| e.name.as_str());
    let sel_meta = match sel_entry {
        Some(e) if e.is_dir => "FOLDER".to_owned(),
        Some(e) => format!("WAV · {}ms · {}ch", e.duration_ms, e.channels),
        None => "Select an item to load".to_owned(),
    };
    b.styled_text(
        RectI16::new(544, 147, 204, 20),
        sel_name,
        UiTextStyle::BodyStrong,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );
    b.styled_text(
        RectI16::new(544, 170, 204, 14),
        sel_meta,
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    b.styled_text(
        RectI16::new(544, 188, 204, 14),
        "Live kit-build · stays open",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_MUTED,
    );

    // Primary bright blue [LOAD] / [OPEN FOLDER] button
    let sel_is_dir = sel_entry.is_some_and(|e| e.is_dir);
    let load_rect = RectI16::new(532, 216, 228, 44);
    b.fill_rounded(load_rect, 4, OVERLAY_PRIMARY_BLUE);
    b.styled_text(
        load_rect,
        if sel_is_dir { "OPEN FOLDER" } else { "LOAD" },
        UiTextStyle::BodyStrong,
        UiTextAlign::Center,
        BG_CANVAS,
    );
    b.add_target(load_rect, UiMsg::BrowserLoadSelected);

    // [AUDITION] toggle button
    b.semantic_button(
        RectI16::new(532, 266, 228, 40),
        if sb.preview_active {
            "AUDITION: PLAYING"
        } else {
            "AUDITION"
        },
        sb.preview_active,
        ACCENT_GREEN,
        UiMsg::ToggleBrowserPreview,
    );

    // [SEARCH...] keyboard trigger button
    let search_txt = if sb.search_query.is_empty() {
        "SEARCH...".to_owned()
    } else {
        format!("Q: {}", sb.search_query)
    };
    b.icon_button(
        RectI16::new(532, 312, 228, 40),
        UiIcon::Search,
        search_txt,
        !sb.search_query.is_empty(),
        ACCENT_BLUE,
        UiMsg::OpenKeyboard(KeyboardTarget::BrowserSearch),
    );

    // Bottom page navigation row
    b.matte_button(
        RectI16::new(532, 358, 110, 40),
        "PG UP",
        false,
        UiMsg::ScrollBrowser(-5),
    );
    b.matte_button(
        RectI16::new(650, 358, 110, 40),
        "PG DN",
        false,
        UiMsg::ScrollBrowser(5),
    );

    // Bottom hint strip inside floating overlay (y = 402..416)
    b.styled_text(
        RectI16::new(40, 402, 560, 14),
        "Turn: browse · push/tap: load · pads: switch target · BACK: close",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_MUTED,
    );
    b.styled_text(
        RectI16::new(610, 402, 150, 14),
        format!("VOL {}%", (sb.preview_volume * 100.0).round() as u16),
        UiTextStyle::Caption,
        UiTextAlign::Right,
        TEXT_MUTED,
    );
}

// ===========================================================================
// 2. 7-Tab Utility Hub (Audio, Display, TouchCal, MidiSync, Storage/Projects/Render, CLAP, System)
// ===========================================================================
fn utility_tab_icon(tab: UtilityTab) -> UiIcon {
    match tab {
        UtilityTab::Audio => UiIcon::Speaker,
        UtilityTab::Display => UiIcon::Sliders,
        UtilityTab::TouchCal => UiIcon::Track,
        UtilityTab::MidiSync => UiIcon::Midi,
        UtilityTab::StorageUsb => UiIcon::Usb,
        UtilityTab::PluginsClap => UiIcon::Plug,
        UtilityTab::SystemPower => UiIcon::Power,
    }
}

pub(crate) fn render_utility_body(
    b: &mut PlanBuilder,
    snap: &AppSnapshot,
    telemetry: &TelemetrySnapshot,
    ui: &UiState,
) {
    // Dim scrim confined to the 350 px body band (never dims header or footer).
    b.fill(
        RectI16::new(0, BODY_Y, SCREEN_W, BODY_H),
        with_alpha(BG_CANVAS, 220),
    );

    // Centered UTILITY modal card inside the body band (x=54..746, y=72..418, w=692, h=346).
    let win = RectI16::new(54, BODY_Y + 2, 692, BODY_H - 4);
    b.shadow(win, 4, 10, SHADOW_MODAL);
    b.fill_rounded(win, 4, SURFACE_2);
    b.stroke_rounded(win, 4, 1, BORDER_STRONG);
    // 2px ACCENT_BLUE top accent bar across top edge of card.
    b.fill(
        RectI16::new(win.x + 1, win.y + 1, win.w.saturating_sub(2), 2),
        ACCENT_BLUE,
    );

    // Modal header (y=72..114): 'UTILITY' title left + 'X' close + divider below.
    b.styled_text(
        RectI16::new(70, win.y + 8, 260, 20),
        "UTILITY",
        UiTextStyle::BodyStrong,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );
    let close_rect = RectI16::new(698, win.y + 4, 44, 32);
    b.fill_rounded(close_rect, 3, SURFACE_2);
    b.stroke_rounded(close_rect, 3, 1, BORDER_HAIRLINE);
    b.styled_text(
        close_rect,
        "X",
        UiTextStyle::BodyStrong,
        UiTextAlign::Center,
        TEXT_SECONDARY,
    );
    b.add_target(
        RectI16::new(698, win.y + 2, 44, 40),
        UiMsg::NavScreen(ScreenId::Home),
    );
    b.fill(
        RectI16::new(win.x + 1, win.y + 37, win.w.saturating_sub(2), 1),
        BORDER_HAIRLINE,
    );

    // Left category sidebar (x=62..212, w=150): 7 tabs x 42 px step starting at win.y+38.
    let tabs_y = win.y + 38;
    for (idx, tab) in UtilityTab::ALL.iter().enumerate() {
        let y = tabs_y + (idx as i16) * 42;
        let tab_rect = RectI16::new(62, y, 150, 40);
        let active = snap.utility_tab == *tab;
        b.fill_rounded(tab_rect, 3, if active { BG_CARD_SEL } else { SURFACE_1 });
        b.stroke_rounded(
            tab_rect,
            3,
            1,
            if active { ACCENT_BLUE } else { BORDER_HAIRLINE },
        );
        if active {
            b.fill(
                RectI16::new(
                    tab_rect.x + 1,
                    tab_rect.y + 2,
                    3,
                    tab_rect.h.saturating_sub(4),
                ),
                ACCENT_BLUE,
            );
        }
        b.icon(
            utility_tab_icon(*tab),
            RectI16::new(tab_rect.x + 10, tab_rect.y + 13, 14, 14),
            if active { ACCENT_BLUE } else { TEXT_SECONDARY },
        );
        b.styled_text(
            RectI16::new(tab_rect.x + 30, tab_rect.y + 2, tab_rect.w - 36, 36),
            tab.label(),
            if active {
                UiTextStyle::BodyStrong
            } else {
                UiTextStyle::Badge
            },
            UiTextAlign::Left,
            if active { TEXT_PRIMARY } else { TEXT_SECONDARY },
        );
        b.add_target(tab_rect, UiMsg::SelectUtilityTab(*tab));
    }
    b.fill(
        RectI16::new(218, tabs_y, 1, win.h.saturating_sub(38 + 10)),
        BORDER_HAIRLINE,
    );

    // Right settings content panel (x=222..736, w=514, y=114..408).
    let pane = RectI16::new(222, win.y + 42, 514, win.h.saturating_sub(42 + 10));
    let hdr = RectI16::new(pane.x + 6, pane.y, pane.w - 12, 28);
    b.fill_rounded(hdr, 3, SURFACE_2);
    b.stroke_rounded(hdr, 3, 1, BORDER_HAIRLINE);

    let (title, settings_count) = match snap.utility_tab {
        UtilityTab::Audio => ("AUDIO", 6u8),
        UtilityTab::Display => ("DISPLAY", 4u8),
        UtilityTab::TouchCal => ("TOUCH CALIBRATION", 4u8),
        UtilityTab::MidiSync => ("MIDI & SYNC", 6u8),
        UtilityTab::StorageUsb => ("STORAGE / PROJECTS / RENDER", 6u8),
        UtilityTab::PluginsClap => ("CLAP PLUGINS", 2u8),
        UtilityTab::SystemPower => ("SYSTEM / POWER", 4u8),
    };
    b.styled_text(
        RectI16::new(hdr.x + 10, hdr.y + 5, 300, 18),
        title,
        UiTextStyle::BodyStrong,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );
    b.styled_text(
        RectI16::new(hdr.x + 320, hdr.y + 6, hdr.w - 332, 16),
        format!("{settings_count} settings"),
        UiTextStyle::Caption,
        UiTextAlign::Right,
        TEXT_SECONDARY,
    );

    match snap.utility_tab {
        UtilityTab::Audio => render_util_audio(b, snap, pane),
        UtilityTab::Display => render_util_display(b, snap, pane),
        UtilityTab::TouchCal => render_util_touch_cal(b, snap, pane),
        UtilityTab::MidiSync => render_util_midi_sync(b, snap, telemetry, pane),
        UtilityTab::StorageUsb => render_util_storage_projects_render(b, snap, ui, pane),
        UtilityTab::PluginsClap => render_util_plugins_clap(b, snap, pane),
        UtilityTab::SystemPower => render_util_system_power(b, snap, telemetry, pane),
    }
}

fn util_row_rect(pane: RectI16, row: i16) -> RectI16 {
    let y = pane.y + 32 + row * 42;
    RectI16::new(pane.x + 6, y, pane.w.saturating_sub(12), 40)
}

fn util_row_frame_with_label_w(
    pane: RectI16,
    row: i16,
    _h: u16,
    label_w: u16,
) -> (RectI16, RectI16, RectI16, i16) {
    let row_rect = util_row_rect(pane, row);
    let y = row_rect.y;
    let label = RectI16::new(pane.x + 12, y + 10, label_w, 18);
    let divider_x = pane.x + 210;
    let value_x = pane.x + 218;
    let value_w = (row_rect.x + row_rect.w as i16 - value_x).max(0) as u16;
    let value = RectI16::new(value_x, y, value_w, row_rect.h);
    (row_rect, label, value, divider_x)
}

fn draw_util_row_shell(
    b: &mut PlanBuilder,
    pane: RectI16,
    row: i16,
    h: u16,
    label: &str,
) -> RectI16 {
    draw_util_row_shell_with_label_w(b, pane, row, h, label, 196)
}

fn draw_util_row_shell_with_label_w(
    b: &mut PlanBuilder,
    pane: RectI16,
    row: i16,
    h: u16,
    label: &str,
    label_w: u16,
) -> RectI16 {
    let (row_rect, label_rect, value_rect, divider_x) =
        util_row_frame_with_label_w(pane, row, h, label_w);
    let bg = if row % 2 == 0 { SURFACE_2 } else { SURFACE_1 };
    b.fill_rounded(row_rect, 3, bg);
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
        "44.1 kHz STUDIO CLOCK · LOCKED",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );

    let v1 = draw_util_row_shell(b, pane, 1, 40, "DEVICE ROUTING");
    b.styled_text(
        RectI16::new(v1.x + 6, v1.y + 8, v1.w - 12, 16),
        "MAIN OUT · LINE IN / AFS RETURN",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );

    let v2 = draw_util_row_shell(b, pane, 2, 52, "BUFFER SIZE");
    for (idx, frames) in [
        AlsaBufferFrames::F64,
        AlsaBufferFrames::F128,
        AlsaBufferFrames::F256,
    ]
    .iter()
    .enumerate()
    {
        let lbl = match frames {
            AlsaBufferFrames::F64 => "64 · 1.5 ms",
            AlsaBufferFrames::F128 => "128 · 2.9 ms",
            AlsaBufferFrames::F256 => "256 · 5.8 ms",
        };
        b.matte_button(
            RectI16::new(v2.x + (idx as i16) * 98, v2.y + 2, 90, 40),
            lbl,
            snap.config.buffer_frames == *frames,
            UiMsg::SetBufferFrames(*frames),
        );
    }

    let v3 = draw_util_row_shell(b, pane, 3, 52, "ANALOG LIMITER");
    b.matte_button(
        RectI16::new(v3.x, v3.y + 2, v3.w.saturating_sub(4), 40),
        if snap.config.analog_limiter {
            "ANALOG LIMITER: ON"
        } else {
            "ANALOG LIMITER: OFF"
        },
        snap.config.analog_limiter,
        UiMsg::SetAnalogLimiter(!snap.config.analog_limiter),
    );

    let v4 = draw_util_row_shell(b, pane, 4, 52, "MIDI THRU");
    b.matte_button(
        RectI16::new(v4.x, v4.y + 2, v4.w.saturating_sub(4), 40),
        if snap.config.midi_pass {
            "MIDI THRU: ON"
        } else {
            "MIDI THRU: OFF"
        },
        snap.config.midi_pass,
        UiMsg::SetMidiPass(!snap.config.midi_pass),
    );

    let v5 = draw_util_row_shell(b, pane, 5, 40, "AUDIO STATUS");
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

    let v1 = draw_util_row_shell(b, pane, 1, 52, "BRIGHTNESS LEVEL");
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

    let v3 = draw_util_row_shell(b, pane, 3, 52, "HEADER INFO");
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
        "5-POINT RESISTIVE TOUCH CALIBRATION",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );

    // Row 1 (y=188..228, button y=192..232): covers (300, 200) for WF-02 TouchCal tests.
    let v1 = draw_util_row_shell_with_label_w(b, pane, 1, 52, "CAL", 56);
    let cal_x = pane.x + 74;
    let cal_w = (v1.right() as i16 - cal_x).max(240) as u16;
    b.matte_button(
        RectI16::new(cal_x, v1.y, cal_w, 40),
        "START 5-POINT CALIBRATION",
        true,
        UiMsg::StartTouchCal,
    );

    let v2 = draw_util_row_shell_with_label_w(b, pane, 2, 52, "RESET", 80);
    let rst_x = pane.x + 98;
    let rst_w = (v2.right() as i16 - rst_x).max(240) as u16;
    b.matte_button(
        RectI16::new(rst_x, v2.y, rst_w, 40),
        "RESET TO DEFAULT",
        false,
        UiMsg::ResetTouchCalDefault,
    );

    let v3 = draw_util_row_shell(b, pane, 3, 40, "TOUCH FILTER");
    b.styled_text(
        RectI16::new(v3.x + 6, v3.y + 8, v3.w - 12, 16),
        "SMOOTH ON - MOVE GUARD - ACCURACY CHK",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
}

fn render_util_midi_sync(
    b: &mut PlanBuilder,
    snap: &AppSnapshot,
    telemetry: &TelemetrySnapshot,
    pane: RectI16,
) {
    let pdl = &snap.pro_dj_link;
    let m = &snap.midi;

    let detected = telemetry
        .detected_input_bpm
        .filter(|b| b.is_finite())
        .filter(|_| pdl.audio_beat_sync_enabled);
    let (beat_lbl, beat_color) = if !pdl.audio_beat_sync_enabled {
        ("OFF", TEXT_SECONDARY)
    } else if detected.is_some() {
        ("LOCKED", ACCENT_GREEN)
    } else if pdl.sync_guard && pdl.enabled {
        ("READY", TEXT_PRIMARY)
    } else {
        ("STANDBY", TEXT_SECONDARY)
    };
    let detected_txt = match detected {
        Some(bpm) => format!("{bpm:.1}"),
        None => "--".to_owned(),
    };
    let v0 = draw_util_row_shell(b, pane, 0, 40, "PRO DJ LINK");
    b.styled_text(
        RectI16::new(v0.x + 4, v0.y + 4, v0.w - 142, 14),
        format!(
            "PEERS: {} · BPM {:.1}",
            pdl.peer_count,
            (pdl.master_bpm_x100 as f32) / 100.0
        ),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );
    b.styled_text(
        RectI16::new(v0.x + 4, v0.y + 21, v0.w - 142, 14),
        format!("IN {detected_txt} · {beat_lbl}"),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        beat_color,
    );
    b.matte_button(
        RectI16::new(v0.x + v0.w as i16 - 134, v0.y, 132, 40),
        if pdl.audio_beat_sync_enabled {
            "BEAT SYNC: ON"
        } else {
            "BEAT SYNC: OFF"
        },
        pdl.audio_beat_sync_enabled,
        UiMsg::ToggleAudioBeatSync,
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

    let v5 = draw_util_row_shell(b, pane, 5, 52, "TRANSPORT");
    b.semantic_button(
        RectI16::new(v5.x, v5.y + 2, 154, 40),
        if m.transport_rx {
            "TRANSPORT RX: ON"
        } else {
            "TRANSPORT RX: OFF"
        },
        m.transport_rx,
        ACCENT_GREEN,
        UiMsg::SetMidiTransportRx(!m.transport_rx),
    );
    b.semantic_button(
        RectI16::new(v5.x + 160, v5.y + 2, 154, 40),
        if m.transport_tx {
            "TRANSPORT TX: ON"
        } else {
            "TRANSPORT TX: OFF"
        },
        m.transport_tx,
        ACCENT_GREEN,
        UiMsg::SetMidiTransportTx(!m.transport_tx),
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
            RectI16::new(pane.x + 8 + (idx as i16) * 190, pane.y + 30, 186, 40),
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
                "FLASH PROTECTED · SAFE EJECT · AUTO-RECOVERY ON",
                UiTextStyle::Caption,
                UiTextAlign::Left,
                TEXT_SECONDARY,
            );

            let v2 = draw_util_row_shell(b, pane, 3, 52, "USB EXPORT");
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
                        "NEXT STEP",
                        false,
                        UiMsg::StorageLeaseAdvance,
                    );
                }
                _ => {
                    b.matte_button(
                        RectI16::new(v2.x, v2.y + 2, 154, 40),
                        "NEXT STEP",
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

            let v3 = draw_util_row_shell(b, pane, 4, 52, "LAUNCH / PROJECT");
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
            // Current Project Banner (x = pane.x + 8, y = pane.y + 74, w = 566, h = 26)
            let banner = RectI16::new(pane.x + 8, pane.y + 74, pane.w - 16, 26);
            b.fill_rounded(banner, 4, SURFACE_2);
            b.stroke_rounded(banner, 4, 1, BORDER_HAIRLINE);
            b.styled_text(
                RectI16::new(banner.x + 12, banner.y + 5, 180, 16),
                "CURRENT PROJECT",
                UiTextStyle::Caption,
                UiTextAlign::Left,
                TEXT_MUTED,
            );
            b.styled_text(
                RectI16::new(banner.x + 200, banner.y + 4, banner.w - 212, 18),
                snap.project_name.clone(),
                UiTextStyle::BodyStrong,
                UiTextAlign::Right,
                TEXT_PRIMARY,
            );

            // Clean 2-column card grid mirroring `proj-main.png` (4 rows × 2 cols, 280×44 each)
            let cards: [(&str, &str, bool, bool, UiMsg); 8] = [
                (
                    "CREATE NEW",
                    "Start an empty project",
                    true,
                    false,
                    UiMsg::OpenKeyboard(KeyboardTarget::ProjectNew),
                ),
                (
                    "RENDER AUDIO",
                    "Export racks & track stems",
                    false,
                    false,
                    UiMsg::SetUtilityStorageSubView(UtilityStorageSubView::OfflineRender),
                ),
                (
                    "OPEN",
                    "Load from internal or USB",
                    false,
                    false,
                    UiMsg::ProjectOpenSelected,
                ),
                (
                    "IMPORT .PRJ",
                    "Import Pioneer project",
                    false,
                    false,
                    UiMsg::RequestPrjImport,
                ),
                (
                    "SAVE",
                    "Overwrite current project",
                    false,
                    false,
                    UiMsg::ProjectSaveCurrent,
                ),
                (
                    "EXPORT .PRJ",
                    "Export Pioneer project",
                    false,
                    false,
                    UiMsg::RequestPrjExport,
                ),
                (
                    "SAVE AS",
                    "Save a copy or to USB",
                    false,
                    false,
                    UiMsg::OpenKeyboard(KeyboardTarget::ProjectSaveAs),
                ),
                (
                    "DELETE",
                    "Move a project to Trash",
                    false,
                    true,
                    UiMsg::ProjectDeleteSelected,
                ),
            ];

            for (idx, (title, desc, primary, destructive, action)) in cards.into_iter().enumerate()
            {
                let col = (idx % 2) as i16;
                let row = (idx / 2) as i16;
                let cx = pane.x + 8 + col * 286;
                let cy = pane.y + 104 + row * 48;
                let rect = RectI16::new(cx, cy, 280, 44);
                let fill = if primary { BG_CARD_SEL } else { SURFACE_2 };
                let border = if primary {
                    OVERLAY_PRIMARY_BLUE
                } else {
                    BORDER_HAIRLINE
                };
                b.fill_rounded(rect, 4, fill);
                b.stroke_rounded(rect, 4, if primary { 2 } else { 1 }, border);
                b.styled_text(
                    RectI16::new(cx + 12, cy + 5, 236, 16),
                    title,
                    UiTextStyle::BodyStrong,
                    UiTextAlign::Left,
                    if destructive {
                        ACCENT_RED
                    } else {
                        TEXT_PRIMARY
                    },
                );
                b.styled_text(
                    RectI16::new(cx + 12, cy + 23, 236, 14),
                    desc,
                    UiTextStyle::Caption,
                    UiTextAlign::Left,
                    TEXT_SECONDARY,
                );
                b.icon(
                    UiIcon::ChevronRight,
                    RectI16::new(cx + 258, cy + 15, 12, 14),
                    if primary {
                        OVERLAY_PRIMARY_BLUE
                    } else {
                        TEXT_MUTED
                    },
                );
                b.add_target(rect, action);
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
    let v0 = draw_util_row_shell(b, pane, 0, 40, "PLUGINS");
    b.styled_text(
        RectI16::new(v0.x + 6, v0.y + 8, 158, 16),
        format!("{} FOUND", snap.clap_catalog.len()),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );
    b.matte_button(
        RectI16::new(v0.x + 170, v0.y + 2, 144, 40),
        "RESCAN PLUGINS",
        true,
        UiMsg::RescanClapPlugins,
    );

    let v1 = draw_util_row_shell(b, pane, 1, 270, "INSTALLED PLUGINS");
    if snap.clap_catalog.is_empty() {
        b.styled_text(
            RectI16::new(v1.x + 8, v1.y + 110, v1.w - 16, 24),
            "NO COMPATIBLE PLUGINS FOUND · TAP [RESCAN PLUGINS]",
            UiTextStyle::Body,
            UiTextAlign::Center,
            TEXT_MUTED,
        );
    } else {
        for (idx, desc) in snap.clap_catalog.iter().take(5).enumerate() {
            let y = v1.y + 4 + (idx as i16) * 43;
            let card = RectI16::new(v1.x + 4, y, v1.w - 8, 40);
            b.studio_card(card, false, BORDER_HAIRLINE);
            let kind = match desc.kind {
                ClapPluginKind::Instrument => "INST",
                ClapPluginKind::Effect => "FX",
            };
            b.styled_text(
                RectI16::new(card.x + 10, card.y + 5, 290, 18),
                format!("{} · {} [{}]", desc.name, desc.vendor, kind),
                UiTextStyle::BodyStrong,
                UiTextAlign::Left,
                TEXT_PRIMARY,
            );
            b.styled_text(
                RectI16::new(card.x + 10, card.y + 23, 290, 15),
                format!(
                    "ID: {} · {}",
                    desc.id,
                    if desc.abi_verified {
                        "VERIFIED"
                    } else {
                        "NOT VERIFIED"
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
    let v1 = draw_util_row_shell(b, pane, 1, 40, "ANALOG FILTER");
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
    let cal_x = v1.x + 204;
    let cal_w = 114u16.min((730i16 - cal_x).max(0) as u16);
    b.matte_button(
        RectI16::new(cal_x, v1.y, cal_w, 40),
        "CALIBRATE",
        cal.calibrated,
        UiMsg::RunProphet6PingCal,
    );

    // Row 2: POWER & EXIT
    let v2 = draw_util_row_shell(b, pane, 2, 40, "POWER & EXIT");
    let pwr_w = 318u16.min((730i16 - v2.x).max(0) as u16);
    b.icon_button(
        RectI16::new(v2.x, v2.y, pwr_w, 40),
        UiIcon::Power,
        "OPEN POWER & EXIT MENU",
        false,
        ACCENT_RED,
        UiMsg::OpenPowerSheet,
    );

    // Row 3: TELEMETRY LOG / DISK STREAM sub-status (compact, y = 256..296).
    let v3 = draw_util_row_shell(b, pane, 3, 40, "LOG / STREAM");
    let usb_status = if snap.storage_lease.phase() == StorageLeasePhase::UsbExported {
        "USB READY"
    } else {
        "STANDBY"
    };
    b.styled_text(
        RectI16::new(v3.x + 6, v3.y + 11, v3.w - 12, 18),
        format!("USB LOG: {usb_status} · DISK STREAM: OK"),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        if usb_status == "USB READY" {
            ACCENT_GREEN
        } else {
            TEXT_PRIMARY
        },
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
    b.fill(RectI16::FULL_SCREEN, KB_SCRIM);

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
    let body_rect = RectI16::FULL_SCREEN;
    b.fill(body_rect, BG_MODAL_SCRIM);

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
    let body_rect = RectI16::FULL_SCREEN;
    b.fill(body_rect, BG_MODAL_SCRIM);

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
    let rect = RectI16::new(120, BODY_Y + 306, 560, 44);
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

// ===========================================================================
// 5. Live Floating Popups: BPM / QUANTIZE & SCALE PICKER (Pass 6 / 10)
// ===========================================================================
const QUANTIZE_LABELS: [&str; 6] = ["OFF", "1/32", "1/16T", "1/16", "1/8T", "1/8"];
const RACK_LAUNCH_LABELS: [&str; 5] = ["OFF", "STEP", "BEAT", "BAR", "PAT"];

pub(crate) fn render_bpm_quantize_popup(b: &mut PlanBuilder, snap: &AppSnapshot, ui: &UiState) {
    b.fill(RectI16::FULL_SCREEN, KB_SCRIM);

    // Centered modal card (x=54..746, y=38..442, w=692, h=404)
    let modal = RectI16::new(54, 38, 692, 404);
    b.shadow(modal, 5, 10, SHADOW_MODAL);
    b.fill_rounded(modal, 5, BG_MODAL);
    b.fill(RectI16::new(55, 40, 690, 32), SURFACE_2);
    b.fill(RectI16::new(55, 38, 690, 2), OVERLAY_PRIMARY_BLUE);
    b.fill(RectI16::new(54, 72, 692, 1), KB_HEADER_DIVIDER);
    b.stroke_rounded(modal, 5, 1, BORDER_STRONG);

    b.styled_text(
        RectI16::new(140, 46, 520, 20),
        "BPM / QUANTIZE",
        UiTextStyle::BodyStrong,
        UiTextAlign::Center,
        TEXT_PRIMARY,
    );
    let close_rect = RectI16::new(708, 42, 32, 26);
    b.styled_text(
        close_rect,
        "X",
        UiTextStyle::BodyStrong,
        UiTextAlign::Center,
        TEXT_SECONDARY,
    );
    b.add_compact_target(close_rect, UiMsg::CloseBpmPopup);

    // Column captions above top 3 cards
    b.styled_text(
        RectI16::new(284, 75, 232, 12),
        "BPM",
        UiTextStyle::Caption,
        UiTextAlign::Center,
        TEXT_MUTED,
    );
    b.styled_text(
        RectI16::new(526, 75, 206, 12),
        "SWING",
        UiTextStyle::Caption,
        UiTextAlign::Center,
        TEXT_MUTED,
    );

    // Top Card 1: [TAP] tempo button (x=68..274, y=88..184)
    let tap_rect = RectI16::new(68, 88, 206, 96);
    b.fill_rounded(tap_rect, 4, SURFACE_2);
    b.stroke_rounded(tap_rect, 4, 1, BORDER_STRONG);
    b.styled_text(
        tap_rect,
        "TAP",
        UiTextStyle::BodyStrong,
        UiTextAlign::Center,
        TEXT_PRIMARY,
    );
    b.add_target(tap_rect, UiMsg::TapTempo);

    // Top Card 2: Large BPM readout + [-] / [+] nudge buttons (x=284..516, y=88..184)
    let bpm_card = RectI16::new(284, 88, 232, 96);
    b.fill_rounded(bpm_card, 4, SURFACE_2);
    b.stroke_rounded(bpm_card, 4, 2, OVERLAY_PRIMARY_BLUE);
    let bpm_whole = snap.bpm_x100 / 100;
    let bpm_frac = (snap.bpm_x100 % 100) / 10;
    b.styled_text(
        RectI16::new(294, 114, 162, 44),
        format!("{bpm_whole}.{bpm_frac}"),
        UiTextStyle::Display,
        UiTextAlign::Center,
        TEXT_PRIMARY,
    );
    b.matte_button(
        RectI16::new(464, 92, 46, 42),
        "+",
        false,
        UiMsg::AdjustBpm(100),
    );
    b.matte_button(
        RectI16::new(464, 138, 46, 42),
        "-",
        false,
        UiMsg::AdjustBpm(-100),
    );

    // Top Card 3: SWING readout + [-] / [+] buttons (x=526..732, y=88..184)
    let swing_card = RectI16::new(526, 88, 206, 96);
    b.fill_rounded(swing_card, 4, SURFACE_2);
    b.stroke_rounded(swing_card, 4, 1, BORDER_STRONG);
    b.styled_text(
        RectI16::new(534, 96, 190, 38),
        format!("{}%", snap.swing_pct),
        UiTextStyle::Display,
        UiTextAlign::Center,
        TEXT_PRIMARY,
    );
    b.matte_button(
        RectI16::new(532, 138, 46, 40),
        "-",
        false,
        UiMsg::AdjustPatternSwing(-1),
    );
    b.matte_button(
        RectI16::new(680, 138, 46, 40),
        "+",
        false,
        UiMsg::AdjustPatternSwing(1),
    );

    // Middle Row: QUANTIZE record grid selector (x=68..732, y=198..290)
    let q_card = RectI16::new(68, 198, 664, 92);
    b.fill_rounded(q_card, 4, OVERLAY_CARD_BG);
    b.stroke_rounded(q_card, 4, 1, BORDER_STRONG);
    b.fill(RectI16::new(68, 199, 3, 90), OVERLAY_PRIMARY_BLUE);

    let q_idx = usize::from(ui.bpm_quantize_idx.min(5));
    b.styled_text(
        RectI16::new(82, 204, 100, 16),
        "QUANTIZE",
        UiTextStyle::BodyStrong,
        UiTextAlign::Left,
        OVERLAY_PRIMARY_BLUE,
    );
    b.styled_text(
        RectI16::new(186, 205, 180, 14),
        "RECORD STEP GRID",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_MUTED,
    );
    let q_badge = RectI16::new(664, 203, 56, 18);
    b.fill_rounded(q_badge, 3, BG_CARD_SEL);
    b.stroke_rounded(q_badge, 3, 1, OVERLAY_PRIMARY_BLUE);
    b.styled_text(
        q_badge,
        QUANTIZE_LABELS[q_idx],
        UiTextStyle::Caption,
        UiTextAlign::Center,
        OVERLAY_PRIMARY_BLUE,
    );

    for (idx, &lbl) in QUANTIZE_LABELS.iter().enumerate() {
        let cell = RectI16::new(76 + (idx as i16) * 108, 234, 104, 46);
        let active = idx == q_idx;
        b.fill_rounded(cell, 3, if active { BG_CARD_SEL } else { SURFACE_2 });
        b.stroke_rounded(
            cell,
            3,
            1,
            if active {
                OVERLAY_PRIMARY_BLUE
            } else {
                BORDER_HAIRLINE
            },
        );
        if active {
            b.fill(
                RectI16::new(cell.x + 1, cell.y, cell.w - 2, 2),
                OVERLAY_PRIMARY_BLUE,
            );
        }
        b.styled_text(
            cell,
            lbl,
            if active {
                UiTextStyle::BodyStrong
            } else {
                UiTextStyle::Body
            },
            UiTextAlign::Center,
            if active { TEXT_PRIMARY } else { TEXT_SECONDARY },
        );
        b.add_target(cell, UiMsg::SetRecordQuantize(idx as u8));
    }

    // Bottom Row: RACK LAUNCH selector (x=68..732, y=304..360)
    let rl_idx = usize::from(ui.bpm_rack_launch_idx.min(4));
    b.styled_text(
        RectI16::new(76, 322, 114, 18),
        "RACK LAUNCH",
        UiTextStyle::Badge,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    for (idx, &lbl) in RACK_LAUNCH_LABELS.iter().enumerate() {
        let cell = RectI16::new(198 + (idx as i16) * 106, 310, 102, 44);
        let active = idx == rl_idx;
        b.fill_rounded(cell, 3, if active { BG_CARD_SEL } else { SURFACE_2 });
        b.stroke_rounded(
            cell,
            3,
            1,
            if active {
                OVERLAY_PRIMARY_BLUE
            } else {
                BORDER_HAIRLINE
            },
        );
        if active {
            b.fill(
                RectI16::new(cell.x + 1, cell.y, cell.w - 2, 2),
                OVERLAY_PRIMARY_BLUE,
            );
        }
        b.styled_text(
            cell,
            lbl,
            if active {
                UiTextStyle::BodyStrong
            } else {
                UiTextStyle::Body
            },
            UiTextAlign::Center,
            if active { TEXT_PRIMARY } else { TEXT_SECONDARY },
        );
        b.add_target(cell, UiMsg::SetRackLaunchQuantize(idx as u8));
    }

    // Bottom hint bar
    b.styled_text(
        RectI16::new(68, 412, 664, 18),
        "Turn selector to edit · SHIFT+turn for 0.1 BPM · BACK closes",
        UiTextStyle::Caption,
        UiTextAlign::Center,
        TEXT_MUTED,
    );
}

fn scale_popup_label(scale: ScaleType) -> &'static str {
    match scale {
        ScaleType::Chromatic => "CHROMATIC",
        ScaleType::Major => "IONIAN",
        ScaleType::Minor => "AEOLIAN",
        ScaleType::Dorian => "DORIAN",
        ScaleType::Phrygian => "PHRYGIAN",
        ScaleType::Lydian => "LYDIAN",
        ScaleType::Mixolydian => "MIXOLYDIAN",
        ScaleType::Locrian => "LOCRIAN",
        _ => scale.label(),
    }
}

pub(crate) fn render_scale_picker_popup(b: &mut PlanBuilder, snap: &AppSnapshot) {
    b.fill(RectI16::FULL_SCREEN, KB_SCRIM);

    // Centered modal showing all 16 scales in a clean 4x4 grid.
    let modal = RectI16::new(120, 84, 560, 312);
    b.shadow(modal, 5, 10, SHADOW_MODAL);
    b.fill_rounded(modal, 4, BG_MODAL);
    b.fill(RectI16::new(121, 86, 558, 40), SURFACE_2);
    b.fill(RectI16::new(121, 84, 558, 2), OVERLAY_PRIMARY_BLUE);
    b.fill(RectI16::new(120, 126, 560, 1), KB_HEADER_DIVIDER);
    b.stroke_rounded(modal, 4, 1, BORDER_STRONG);

    b.styled_text(
        RectI16::new(136, 96, 280, 20),
        "SCALE",
        UiTextStyle::BodyStrong,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );
    b.styled_text(
        RectI16::new(220, 99, 280, 14),
        "16 SCALES · TAP TO APPLY",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_MUTED,
    );
    let close_rect = RectI16::new(628, 86, 44, 40);
    b.styled_text(
        close_rect,
        "X",
        UiTextStyle::BodyStrong,
        UiTextAlign::Center,
        TEXT_SECONDARY,
    );
    b.add_target(close_rect, UiMsg::CloseScalePopup);

    let active_scale = snap.scale_chord.scale;
    let cols: i16 = 4;
    let rows: i16 = 4;
    let grid = RectI16::new(136, 140, 528, 236);
    let gap_x: i16 = 8;
    let gap_y: i16 = 10;
    let cell_w =
        ((i32::from(grid.w) - i32::from(gap_x) * i32::from(cols - 1)) / i32::from(cols)) as u16;
    let cell_h =
        ((i32::from(grid.h) - i32::from(gap_y) * i32::from(rows - 1)) / i32::from(rows)) as u16;

    for (idx, &scale) in ScaleType::ALL.iter().enumerate() {
        let row = (idx as i16) / cols;
        let col = (idx as i16) % cols;
        let x = grid.x + col * (cell_w as i16 + gap_x);
        let y = grid.y + row * (cell_h as i16 + gap_y);
        let cell = RectI16::new(x, y, cell_w, cell_h);
        let is_active = scale == active_scale;
        b.fill_rounded(cell, 4, if is_active { BG_CARD_SEL } else { SURFACE_2 });
        b.stroke_rounded(
            cell,
            4,
            1,
            if is_active {
                OVERLAY_PRIMARY_BLUE
            } else {
                BORDER_HAIRLINE
            },
        );
        if is_active {
            b.fill(
                RectI16::new(cell.x + 1, cell.y + 1, cell.w - 2, 2),
                OVERLAY_PRIMARY_BLUE,
            );
            b.icon(
                UiIcon::Check,
                RectI16::new(cell.right() as i16 - 18, cell.y + 6, 12, 12),
                OVERLAY_PRIMARY_BLUE,
            );
        }
        b.styled_text(
            RectI16::new(x + 6, y + 8, cell_w.saturating_sub(24), 16),
            scale_popup_label(scale),
            if is_active {
                UiTextStyle::Badge
            } else {
                UiTextStyle::Caption
            },
            UiTextAlign::Left,
            if is_active {
                TEXT_PRIMARY
            } else {
                TEXT_SECONDARY
            },
        );
        b.styled_text(
            RectI16::new(x + 6, y + 28, cell_w.saturating_sub(12), 14),
            scale.label(),
            UiTextStyle::Caption,
            UiTextAlign::Left,
            if is_active {
                OVERLAY_PRIMARY_BLUE
            } else {
                TEXT_MUTED
            },
        );
        b.add_target(cell, UiMsg::SelectScaleType(scale));
    }
}

// ===========================================================================
// 6. Live Floating Modals: PRESET BROWSER & PROJECT (Pass 9 / 10)
// ===========================================================================
const PRESET_MODAL_SCRIM: ColorRgba8 = ColorRgba8::rgba(0, 0, 0, 175);

pub(crate) fn render_preset_browser_popup(b: &mut PlanBuilder, snap: &AppSnapshot, ui: &UiState) {
    b.fill(RectI16::FULL_SCREEN, PRESET_MODAL_SCRIM);

    // Centered floating modal (x = 28..772, y = 32..446)
    let modal = RectI16::new(28, 32, 744, 414);
    b.shadow(modal, 5, 10, SHADOW_MODAL);
    b.fill_rounded(modal, 5, BG_MODAL);
    b.fill(RectI16::new(29, 32, 742, 2), OVERLAY_PRIMARY_BLUE);
    b.fill(RectI16::new(29, 78, 742, 1), KB_HEADER_DIVIDER);
    b.stroke_rounded(modal, 5, 1, BORDER_STRONG);

    b.styled_text(
        RectI16::new(44, 46, 360, 22),
        "PRESETS",
        UiTextStyle::BodyStrong,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );
    b.styled_text(
        RectI16::new(734, 44, 24, 22),
        "×",
        UiTextStyle::BodyStrong,
        UiTextAlign::Center,
        TEXT_SECONDARY,
    );
    let close_rect = RectI16::new(720, BODY_Y, 44, 40);
    b.add_target(close_rect, UiMsg::ClosePresetPopup);

    // Left preset list pane (x = 42..508, y = 104..402)
    let list_box = RectI16::new(42, 104, 466, 298);
    b.fill_rounded(list_box, 4, BG_GRAPH);
    b.stroke_rounded(list_box, 4, 1, BORDER_HAIRLINE);
    b.fill(RectI16::new(43, 105, 464, 22), SURFACE_2);
    b.fill(RectI16::new(43, 127, 464, 1), BORDER_HAIRLINE);
    b.styled_text(
        RectI16::new(54, 109, 220, 16),
        "FACTORY",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_MUTED,
    );

    let selected = ui.preset_selected_idx;
    for row in 0..5usize {
        let (name, meta) = if row == 0 {
            ("INIT".to_owned(), "defaults".to_owned())
        } else if let Some(entry) = snap.fx_presets.get(row - 1) {
            (
                entry.name.clone(),
                if entry.category.is_empty() {
                    "user".to_owned()
                } else {
                    entry.category.clone()
                },
            )
        } else {
            break;
        };
        let y = 132 + (row as i16) * 46;
        let row_rect = RectI16::new(48, y, 454, 42);
        let is_sel = row == selected;
        b.fill_rounded(row_rect, 3, if is_sel { BG_CARD_SEL } else { SURFACE_2 });
        b.stroke_rounded(
            row_rect,
            3,
            1,
            if is_sel {
                OVERLAY_PRIMARY_BLUE
            } else {
                BORDER_HAIRLINE
            },
        );
        if is_sel {
            b.fill(
                RectI16::new(row_rect.x, row_rect.y + 1, 3, row_rect.h - 2),
                OVERLAY_PRIMARY_BLUE,
            );
        }
        b.styled_text(
            RectI16::new(row_rect.x + 14, row_rect.y + 11, 290, 20),
            name,
            if is_sel {
                UiTextStyle::BodyStrong
            } else {
                UiTextStyle::Body
            },
            UiTextAlign::Left,
            if is_sel {
                OVERLAY_PRIMARY_BLUE
            } else {
                TEXT_PRIMARY
            },
        );
        b.styled_text(
            RectI16::new(row_rect.x + 284, row_rect.y + 12, 118, 16),
            meta,
            UiTextStyle::Caption,
            UiTextAlign::Right,
            TEXT_SECONDARY,
        );
        if is_sel {
            b.icon(
                UiIcon::Check,
                RectI16::new(row_rect.x + 422, row_rect.y + 14, 14, 14),
                OVERLAY_PRIMARY_BLUE,
            );
        }
        b.add_target(row_rect, UiMsg::SelectPresetIndex(row));
    }

    // Right CURRENT PRESET card (x = 520..760, y = 104..176)
    let cur_card = RectI16::new(520, 104, 240, 72);
    b.fill_rounded(cur_card, 4, SURFACE_2);
    b.stroke_rounded(cur_card, 4, 1, BORDER_HAIRLINE);
    b.styled_text(
        RectI16::new(532, 110, 216, 14),
        "CURRENT PRESET",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_MUTED,
    );
    let (cur_name, cur_sub) = if selected == 0 {
        ("INIT".to_owned(), "INIT".to_owned())
    } else if let Some(entry) = snap.fx_presets.get(selected - 1) {
        (
            entry.name.clone(),
            if entry.category.is_empty() {
                "USER".to_owned()
            } else {
                entry.category.clone()
            },
        )
    } else {
        ("INIT".to_owned(), "INIT".to_owned())
    };
    b.styled_text(
        RectI16::new(532, 128, 216, 20),
        cur_name,
        UiTextStyle::BodyStrong,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );
    b.styled_text(
        RectI16::new(532, 148, 216, 14),
        cur_sub,
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    b.styled_text(
        RectI16::new(532, 162, 216, 12),
        "Unchanged since loaded or saved",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_MUTED,
    );

    // Bright blue [LOAD] + matte [SAVE], [SAVE AS...], [RENAME...], [DELETE...]
    let load_rect = RectI16::new(520, 184, 240, 40);
    b.fill_rounded(load_rect, 4, OVERLAY_PRIMARY_BLUE);
    b.styled_text(
        load_rect,
        "LOAD",
        UiTextStyle::BodyStrong,
        UiTextAlign::Center,
        BG_CANVAS,
    );
    b.add_target(load_rect, UiMsg::LoadSelectedPreset);

    let action_buttons: [(&str, UiMsg); 4] = [
        ("SAVE", UiMsg::SaveSelectedPreset),
        (
            "SAVE AS...",
            UiMsg::OpenKeyboard(KeyboardTarget::PresetSaveAs),
        ),
        ("RENAME...", UiMsg::RenameSelectedPreset),
        ("DELETE...", UiMsg::DeleteSelectedPreset),
    ];
    for (idx, (label, action)) in action_buttons.iter().enumerate() {
        let rect = RectI16::new(520, 228 + (idx as i16) * 44, 240, 40);
        b.fill_rounded(rect, 4, SURFACE_2);
        b.stroke_rounded(rect, 4, 1, BORDER_HAIRLINE);
        b.styled_text(
            rect,
            *label,
            UiTextStyle::Badge,
            UiTextAlign::Center,
            TEXT_SECONDARY,
        );
        b.add_target(rect, action.clone());
    }

    b.styled_text(
        RectI16::new(44, 414, 580, 16),
        "Turn to browse · push or tap loads · BACK closes",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_MUTED,
    );
    b.styled_text(
        RectI16::new(620, 414, 120, 16),
        format!("{} USER · 1 FACTORY", snap.fx_presets.len()),
        UiTextStyle::Caption,
        UiTextAlign::Right,
        TEXT_MUTED,
    );
}

pub(crate) fn render_project_modal_popup(b: &mut PlanBuilder, snap: &AppSnapshot) {
    b.fill(RectI16::FULL_SCREEN, PRESET_MODAL_SCRIM);

    // Centered floating modal (x = 42..758, y = 28..448)
    let modal = RectI16::new(42, 28, 716, 420);
    b.shadow(modal, 5, 10, SHADOW_MODAL);
    b.fill_rounded(modal, 5, BG_MODAL);
    b.fill(RectI16::new(43, 30, 714, 64), SURFACE_2);
    b.fill(RectI16::new(43, 28, 714, 2), OVERLAY_PRIMARY_BLUE);
    b.fill(RectI16::new(42, 96, 716, 1), KB_HEADER_DIVIDER);
    b.stroke_rounded(modal, 5, 1, BORDER_STRONG);

    b.styled_text(
        RectI16::new(56, 52, 180, 20),
        "PROJECT",
        UiTextStyle::BodyStrong,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );
    let proj_browser = &snap.project_browser;
    let proj_count = proj_browser.entries.len();
    let subtitle = if let Some(entry) = proj_browser.selected_entry() {
        format!(
            "SELECTED: {} ({}/{})",
            entry.name,
            proj_browser.cursor + 1,
            proj_count
        )
    } else {
        format!("SELECTED: NONE · CURRENT: {}", snap.project_name)
    };
    b.styled_text(
        RectI16::new(56, 74, 488, 14),
        subtitle,
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    if proj_count > 0 {
        let cur = proj_browser.cursor.min(proj_count - 1);
        let prev = if cur == 0 { proj_count - 1 } else { cur - 1 };
        let next = (cur + 1) % proj_count;
        b.matte_button(
            RectI16::new(552, BODY_Y, 44, 40),
            "<",
            false,
            UiMsg::ProjectSelectCursor(prev),
        );
        b.matte_button(
            RectI16::new(600, BODY_Y, 44, 40),
            ">",
            false,
            UiMsg::ProjectSelectCursor(next),
        );
    }
    let close_rect = RectI16::new(706, BODY_Y, 44, 40);
    b.styled_text(
        close_rect,
        "X",
        UiTextStyle::BodyStrong,
        UiTextAlign::Center,
        TEXT_SECONDARY,
    );
    b.add_target(close_rect, UiMsg::CloseProjectPopup);

    // CURRENT PROJECT banner (x = 56..744, y = 104..132)
    let banner = RectI16::new(56, 104, 688, 28);
    b.fill_rounded(banner, 4, SURFACE_2);
    b.stroke_rounded(banner, 4, 1, BORDER_HAIRLINE);
    b.styled_text(
        RectI16::new(banner.x + 12, banner.y + 6, 160, 16),
        "CURRENT PROJECT",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_MUTED,
    );
    b.styled_text(
        RectI16::new(banner.x + 176, banner.y + 5, banner.w - 188, 18),
        snap.project_name.clone(),
        UiTextStyle::BodyStrong,
        UiTextAlign::Right,
        TEXT_PRIMARY,
    );

    let left_cards: [(&str, &str, bool, UiMsg); 5] = [
        (
            "CREATE NEW",
            "Start an empty project",
            false,
            UiMsg::OpenKeyboard(KeyboardTarget::ProjectNew),
        ),
        (
            "OPEN",
            "Load from internal or USB",
            false,
            UiMsg::ProjectOpenSelected,
        ),
        (
            "SAVE",
            "Overwrite current project",
            false,
            UiMsg::ProjectSaveCurrent,
        ),
        (
            "SAVE AS",
            "Save a copy or to USB",
            false,
            UiMsg::OpenKeyboard(KeyboardTarget::ProjectSaveAs),
        ),
        (
            "DELETE",
            "Move a project to Trash",
            true,
            UiMsg::ProjectDeleteSelected,
        ),
    ];
    let right_cards: [(&str, &str, UiMsg); 4] = [
        (
            "SAVE AS PACKAGE",
            "Name & bundle project + samples",
            UiMsg::OpenKeyboard(KeyboardTarget::ProjectSaveAs),
        ),
        (
            "RENDER AUDIO",
            "Export racks & track stems",
            UiMsg::ProjectRenderAudio,
        ),
        (
            "EXPORT RACK",
            "Save active rack file",
            UiMsg::RequestPrjExport,
        ),
        ("IMPORT RACK", "Load rack file", UiMsg::RequestPrjImport),
    ];

    for (row, (title, desc, destructive, action)) in left_cards.iter().enumerate() {
        draw_project_modal_card(
            b,
            56,
            140 + (row as i16) * 56,
            title,
            desc,
            row == 0,
            *destructive,
            action.clone(),
        );
    }
    for (row, (title, desc, action)) in right_cards.iter().enumerate() {
        draw_project_modal_card(
            b,
            408,
            140 + (row as i16) * 56,
            title,
            desc,
            false,
            false,
            action.clone(),
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_project_modal_card(
    b: &mut PlanBuilder,
    x: i16,
    y: i16,
    title: &str,
    desc: &str,
    primary: bool,
    destructive: bool,
    action: UiMsg,
) {
    let rect = RectI16::new(x, y, 336, 48);
    let fill = if primary { BG_CARD_SEL } else { SURFACE_2 };
    let border = if primary {
        OVERLAY_PRIMARY_BLUE
    } else {
        BORDER_HAIRLINE
    };
    b.fill_rounded(rect, 4, fill);
    b.stroke_rounded(rect, 4, if primary { 2 } else { 1 }, border);
    b.styled_text(
        RectI16::new(x + 12, y + 6, 284, 16),
        title,
        UiTextStyle::BodyStrong,
        UiTextAlign::Left,
        if destructive {
            ACCENT_RED
        } else {
            TEXT_PRIMARY
        },
    );
    b.styled_text(
        RectI16::new(x + 12, y + 25, 284, 14),
        desc,
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    b.icon(
        UiIcon::ChevronRight,
        RectI16::new(x + 306, y + 17, 12, 14),
        if primary {
            OVERLAY_PRIMARY_BLUE
        } else {
            TEXT_MUTED
        },
    );
    b.add_target(rect, action);
}

// ===========================================================================
// 7. Pass 10/10 Floating Popups: SIDECHAIN SOURCE, TOUCH STRIP PARAM & CONFIRM
// ===========================================================================
const SIDECHAIN_ROW_COUNT: usize = 9;
const STRIP_PARAM_LABELS: [&str; 8] = [
    "PAN",
    "SEND A",
    "SEND B",
    "PITCH",
    "CUTOFF",
    "RESONANCE",
    "AMP DECAY",
    "FX MIX",
];

fn draw_popup_list_row(
    b: &mut PlanBuilder,
    rect: RectI16,
    label: &str,
    selected: bool,
    zebra: bool,
    action: UiMsg,
) {
    let bg = if selected {
        BG_CARD_SEL
    } else if zebra {
        SURFACE_2
    } else {
        BG_MODAL
    };
    b.fill(rect, bg);
    if selected {
        b.fill(
            RectI16::new(rect.x, rect.y, 3, rect.h),
            OVERLAY_PRIMARY_BLUE,
        );
    }
    b.styled_text(
        RectI16::new(rect.x + 14, rect.y + 7, rect.w.saturating_sub(42), 16),
        label,
        if selected {
            UiTextStyle::BodyStrong
        } else {
            UiTextStyle::Body
        },
        UiTextAlign::Left,
        if selected {
            OVERLAY_PRIMARY_BLUE
        } else {
            TEXT_PRIMARY
        },
    );
    if selected {
        b.icon(
            UiIcon::Check,
            RectI16::new(rect.x + rect.w as i16 - 26, rect.y + 8, 14, 14),
            OVERLAY_PRIMARY_BLUE,
        );
    }
    b.add_compact_target(rect, action);
}

pub(crate) fn render_sidechain_source_popup(b: &mut PlanBuilder, ui: &UiState) {
    b.fill(RectI16::FULL_SCREEN, PRESET_MODAL_SCRIM);

    // Centered floating vertical list modal (x=150..650, y=58..408).
    let modal = RectI16::new(150, 58, 500, 350);
    b.shadow(modal, 5, 10, SHADOW_MODAL);
    b.fill_rounded(modal, 4, BG_MODAL);
    b.fill(RectI16::new(151, 60, 498, 40), SURFACE_2);
    b.fill(RectI16::new(151, 58, 498, 2), OVERLAY_PRIMARY_BLUE);
    b.fill(RectI16::new(150, 100, 500, 1), KB_HEADER_DIVIDER);
    b.stroke_rounded(modal, 4, 1, BORDER_STRONG);

    b.styled_text(
        RectI16::new(168, 70, 340, 20),
        "SIDECHAIN SOURCE",
        UiTextStyle::BodyStrong,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );
    let close_rect = RectI16::new(596, BODY_Y, 44, 40);
    b.styled_text(
        close_rect,
        "X",
        UiTextStyle::BodyStrong,
        UiTextAlign::Center,
        TEXT_SECONDARY,
    );
    b.add_target(close_rect, UiMsg::CloseSidechainPopup);

    let selected = usize::from(ui.sidechain_source_idx.min(16));
    for col in 0..2usize {
        let col_x = if col == 0 { 164 } else { 412 };
        let first_idx = if col == 0 { 0 } else { SIDECHAIN_ROW_COUNT };
        let count = if col == 0 { SIDECHAIN_ROW_COUNT } else { 8 };
        for row in 0..count {
            let idx = first_idx + row;
            let y = 110 + (row as i16) * 31;
            let label = if idx == 0 {
                "OFF".to_owned()
            } else {
                format!("T{idx:02}")
            };
            draw_popup_list_row(
                b,
                RectI16::new(col_x, y, 224, 30),
                &label,
                idx == selected,
                row % 2 == 1,
                UiMsg::SelectSidechainSource(idx as u8),
            );
        }
    }

    b.styled_text(
        RectI16::new(168, 391, 460, 14),
        "Tap a track to duck against it · BACK closes",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_MUTED,
    );
}

pub(crate) fn render_strip_param_popup(b: &mut PlanBuilder, ui: &UiState) {
    b.fill(RectI16::FULL_SCREEN, PRESET_MODAL_SCRIM);

    // Centered floating vertical list modal (x=200..600, y=58..406).
    let modal = RectI16::new(200, 58, 400, 348);
    b.shadow(modal, 5, 10, SHADOW_MODAL);
    b.fill_rounded(modal, 4, BG_MODAL);
    b.fill(RectI16::new(201, 60, 398, 40), SURFACE_2);
    b.fill(RectI16::new(201, 58, 398, 2), OVERLAY_PRIMARY_BLUE);
    b.fill(RectI16::new(200, 100, 400, 1), KB_HEADER_DIVIDER);
    b.stroke_rounded(modal, 4, 1, BORDER_STRONG);

    b.styled_text(
        RectI16::new(218, 70, 300, 20),
        "SELECT PARAMETER",
        UiTextStyle::BodyStrong,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );
    let close_rect = RectI16::new(552, BODY_Y, 44, 40);
    b.styled_text(
        close_rect,
        "X",
        UiTextStyle::BodyStrong,
        UiTextAlign::Center,
        TEXT_SECONDARY,
    );
    b.add_target(close_rect, UiMsg::CloseStripParamPopup);

    let selected = usize::from(ui.strip_param_idx.min(7));
    for (row, label) in STRIP_PARAM_LABELS.iter().enumerate() {
        let y = 108 + (row as i16) * 36;
        draw_popup_list_row(
            b,
            RectI16::new(212, y, 376, 32),
            label,
            row == selected,
            row % 2 == 1,
            UiMsg::SelectStripParam(row as u8),
        );
    }
}

pub(crate) fn render_confirm_dialog_popup(b: &mut PlanBuilder, ui: &UiState) {
    let Some(kind) = ui.confirm_dialog else {
        return;
    };
    b.fill(RectI16::FULL_SCREEN, PRESET_MODAL_SCRIM);

    // Compact centered floating dialog (x=180..620, y=140..336).
    let modal = RectI16::new(180, 140, 440, 196);
    b.shadow(modal, 5, 10, SHADOW_MODAL);
    b.fill_rounded(modal, 5, BG_MODAL);
    b.fill(RectI16::new(181, 140, 438, 2), ACCENT_RED);
    b.stroke_rounded(modal, 5, 1, BORDER_STRONG);

    b.icon(UiIcon::Warn, RectI16::new(204, 162, 24, 24), ACCENT_AMBER);
    b.styled_text(
        RectI16::new(240, 163, 360, 22),
        kind.title(),
        UiTextStyle::BodyStrong,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );
    b.styled_text(
        RectI16::new(204, 204, 392, 36),
        kind.message(),
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );

    b.matte_button(
        RectI16::new(204, 276, 190, 44),
        "CANCEL",
        false,
        UiMsg::CancelConfirmDialog,
    );
    let confirm_rect = RectI16::new(406, 276, 190, 44);
    b.fill_rounded(confirm_rect, 4, ACCENT_RED);
    b.styled_text(
        confirm_rect,
        "CONFIRM",
        UiTextStyle::BodyStrong,
        UiTextAlign::Center,
        TEXT_PRIMARY,
    );
    b.add_target(confirm_rect, UiMsg::AcceptConfirmDialog);
}

// ===========================================================================
// 8. PR #7 Floating Popups: COPY TARGET, TRACK TYPE, SLICE GRID,
//    ADD MOTION PARAMETER & PROGRESS MODAL
// ===========================================================================
const TRACK_TYPE_LABELS: [&str; 5] = ["SAMPLE", "THRU", "MIDI", "AS-1", "CLAP INSTRUMENT"];
const SLICE_GRID_LABELS: [&str; 6] = [
    "4 SLICES",
    "8 SLICES",
    "16 SLICES",
    "32 SLICES",
    "64 SLICES",
    "TRANSIENT AUTO",
];
const MOTION_PARAM_LABELS: [&str; 8] = [
    "LEVEL",
    "PAN",
    "PITCH",
    "CUTOFF",
    "RESONANCE",
    "AMP DECAY",
    "SEND A",
    "SEND B",
];

fn clear_modal_surfaces(b: &mut PlanBuilder) {
    b.fill(RectI16::FULL_SCREEN, PRESET_MODAL_SCRIM);
}

pub(crate) fn render_copy_target_popup(b: &mut PlanBuilder, ui: &UiState) {
    let Some(kind) = ui.copy_popup else {
        return;
    };
    b.fill(RectI16::FULL_SCREEN, PRESET_MODAL_SCRIM);

    // Centered full-height livesp16 Copy modal (x=54..746, y=42..442, w=692, h=400).
    let modal = RectI16::new(54, 42, 692, 400);
    b.shadow(modal, 4, 10, SHADOW_MODAL);
    b.fill_rounded(modal, 4, BG_MODAL);
    b.fill(RectI16::new(55, 42, 690, 2), OVERLAY_PRIMARY_BLUE);
    b.fill(RectI16::new(55, 76, 690, 1), BORDER_HAIRLINE);
    b.stroke_rounded(modal, 4, 1, BORDER_STRONG);

    b.styled_text(
        RectI16::new(68, 50, 360, 20),
        kind.title(),
        UiTextStyle::BodyStrong,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );
    b.styled_text(
        RectI16::new(718, 48, 20, 20),
        "×",
        UiTextStyle::BodyStrong,
        UiTextAlign::Center,
        TEXT_SECONDARY,
    );
    b.add_target(RectI16::new(698, BODY_Y, 44, 40), UiMsg::CloseCopyPopup);

    // Subtitle row: SOURCE left, TARGET blue right
    b.styled_text(
        RectI16::new(68, 84, 240, 16),
        "SOURCE: R01 > T01",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_SECONDARY,
    );
    b.styled_text(
        RectI16::new(510, 84, 222, 16),
        format!("TARGET: {}02", kind.prefix()),
        UiTextStyle::Caption,
        UiTextAlign::Right,
        ACCENT_BLUE,
    );

    // Column captions + vertical hairline divider
    b.styled_text(
        RectI16::new(68, 104, 180, 14),
        "RACK (R01-R16)",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_MUTED,
    );
    b.styled_text(
        RectI16::new(416, 104, 180, 14),
        "TRACK (T01-T16)",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_MUTED,
    );
    b.fill(RectI16::new(400, 106, 1, 256), BORDER_HAIRLINE);

    // Dual 4x4 grids in hardware bottom-to-top pad order (row 0 = 13..16, row 3 = 1..4)
    let tile_w: u16 = 74;
    let tile_h: u16 = 54;
    let gap_x: i16 = 6;
    let gap_y: i16 = 6;
    for grid_side in 0..2usize {
        let x0: i16 = if grid_side == 0 { 68 } else { 416 };
        let prefix = if grid_side == 0 { "R" } else { "T" };
        let is_target_grid = match kind {
            crate::CopyTargetKind::Rack => grid_side == 0,
            _ => grid_side == 1,
        };
        for row in 0..4usize {
            let hw_row = 3 - row;
            for col in 0..4usize {
                let idx = hw_row * 4 + col;
                let tx = x0 + (col as i16) * (tile_w as i16 + gap_x);
                let ty = 122 + (row as i16) * (tile_h as i16 + gap_y);
                let tile = RectI16::new(tx, ty, tile_w, tile_h);
                let is_src = idx == 0;
                let is_sel = is_target_grid && idx == 1;
                b.fill_rounded(
                    tile,
                    3,
                    if is_sel {
                        BG_CARD_SEL
                    } else if is_src {
                        SURFACE_3
                    } else {
                        SURFACE_2
                    },
                );
                b.stroke_rounded(
                    tile,
                    3,
                    1,
                    if is_sel || is_src {
                        ACCENT_BLUE
                    } else {
                        BORDER_HAIRLINE
                    },
                );
                // Small colored corner pill (R01..R16 / T01..T16)
                let pill = RectI16::new(tx + 5, ty + 5, 26, 14);
                b.fill_rounded(pill, 2, rack_color(idx));
                b.styled_text(
                    pill,
                    format!("{prefix}{:02}", idx + 1),
                    UiTextStyle::Caption,
                    UiTextAlign::Center,
                    BG_CANVAS,
                );
                if is_src {
                    b.styled_text(
                        RectI16::new(tx + 36, ty + 5, 32, 14),
                        "SRC",
                        UiTextStyle::Caption,
                        UiTextAlign::Right,
                        TEXT_SECONDARY,
                    );
                }
                b.styled_text(
                    RectI16::new(tx + 5, ty + 26, tile_w - 10, 18),
                    format!(
                        "{} {:02}",
                        if grid_side == 0 { "RACK" } else { "TRK" },
                        idx + 1
                    ),
                    UiTextStyle::Caption,
                    UiTextAlign::Left,
                    if idx < 6 { TEXT_PRIMARY } else { TEXT_MUTED },
                );
                if is_target_grid {
                    b.add_target(tile, UiMsg::SelectCopyDestination(idx as u8));
                }
            }
        }
    }

    // Bottom action bar: INCLUDE SEQ toggle left, CANCEL & solid blue COPY right
    b.fill(RectI16::new(68, 370, 664, 1), BORDER_HAIRLINE);
    let inc_rect = RectI16::new(68, 380, 164, 44);
    b.fill_rounded(inc_rect, 3, SURFACE_2);
    b.stroke_rounded(inc_rect, 3, 1, BORDER_HAIRLINE);
    b.fill(
        RectI16::new(inc_rect.x + 10, inc_rect.y + 6, inc_rect.w - 20, 2),
        ACCENT_BLUE,
    );
    b.styled_text(
        RectI16::new(inc_rect.x + 6, inc_rect.y + 14, inc_rect.w - 12, 20),
        if ui.copy_target_popup.include_seq {
            "INCLUDE SEQ: ON"
        } else {
            "INCLUDE SEQ: OFF"
        },
        UiTextStyle::Caption,
        UiTextAlign::Center,
        TEXT_PRIMARY,
    );
    b.add_target(
        RectI16::new(inc_rect.x, 376, inc_rect.w, 40),
        UiMsg::ToggleCopyIncludeSeq,
    );

    let cancel_rect = RectI16::new(502, 380, 110, 44);
    b.fill_rounded(cancel_rect, 3, SURFACE_2);
    b.stroke_rounded(cancel_rect, 3, 1, BORDER_HAIRLINE);
    b.styled_text(
        cancel_rect,
        "CANCEL",
        UiTextStyle::Badge,
        UiTextAlign::Center,
        TEXT_PRIMARY,
    );
    b.add_target(
        RectI16::new(cancel_rect.x, 376, cancel_rect.w, 40),
        UiMsg::CloseCopyPopup,
    );

    let copy_rect = RectI16::new(620, 380, 112, 44);
    b.fill_rounded(copy_rect, 3, OVERLAY_PRIMARY_BLUE);
    b.styled_text(
        copy_rect,
        "COPY",
        UiTextStyle::BodyStrong,
        UiTextAlign::Center,
        BG_CANVAS,
    );
    b.add_target(
        RectI16::new(copy_rect.x, 376, copy_rect.w, 40),
        UiMsg::SelectCopyDestination(1),
    );
}

pub(crate) fn render_track_type_popup(b: &mut PlanBuilder, _ui: &UiState) {
    clear_modal_surfaces(b);

    // Centered floating vertical picker (x=200..600, y=80..400).
    let modal = RectI16::new(200, 80, 400, 320);
    b.shadow(modal, 5, 10, SHADOW_MODAL);
    b.fill_rounded(modal, 4, BG_MODAL);
    b.fill(RectI16::new(201, 82, 398, 40), SURFACE_2);
    b.fill(RectI16::new(201, 80, 398, 2), ACCENT_BLUE);
    b.fill(RectI16::new(200, 122, 400, 1), BORDER_HAIRLINE);
    b.stroke_rounded(modal, 4, 1, BORDER_STRONG);

    b.styled_text(
        RectI16::new(218, 92, 280, 20),
        "TRACK TYPE",
        UiTextStyle::BodyStrong,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );
    let close_rect = RectI16::new(548, 86, 44, 40);
    b.styled_text(
        close_rect,
        "X",
        UiTextStyle::BodyStrong,
        UiTextAlign::Center,
        TEXT_SECONDARY,
    );
    b.add_target(close_rect, UiMsg::CloseTrackTypePopup);

    for (row, label) in TRACK_TYPE_LABELS.iter().enumerate() {
        let y = 134 + (row as i16) * 44;
        draw_popup_list_row(
            b,
            RectI16::new(212, y, 376, 36),
            label,
            row == 0,
            row % 2 == 1,
            UiMsg::SelectTrackType(row as u8),
        );
    }
}

pub(crate) fn render_slice_grid_popup(b: &mut PlanBuilder, ui: &UiState) {
    clear_modal_surfaces(b);

    // Centered floating vertical picker (x=200..600, y=64..408).
    let modal = RectI16::new(200, BODY_Y, 400, 344);
    b.shadow(modal, 5, 10, SHADOW_MODAL);
    b.fill_rounded(modal, 4, BG_MODAL);
    b.fill(RectI16::new(201, 66, 398, 40), SURFACE_2);
    b.fill(RectI16::new(201, 64, 398, 2), ACCENT_BLUE);
    b.fill(RectI16::new(200, 106, 400, 1), BORDER_HAIRLINE);
    b.stroke_rounded(modal, 4, 1, BORDER_STRONG);

    b.styled_text(
        RectI16::new(218, 76, 280, 20),
        "SLICE GRID",
        UiTextStyle::BodyStrong,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );
    let close_rect = RectI16::new(548, 70, 44, 40);
    b.styled_text(
        close_rect,
        "X",
        UiTextStyle::BodyStrong,
        UiTextAlign::Center,
        TEXT_SECONDARY,
    );
    b.add_target(close_rect, UiMsg::CloseSliceGridPopup);

    let selected = match ui.wave_slice_mode {
        WaveSliceMode::Grid => match ui.wave_slice_count {
            4 => 0usize,
            8 => 1,
            16 => 2,
            32 => 3,
            64 => 4,
            _ => usize::MAX,
        },
        WaveSliceMode::Transient => 5,
        WaveSliceMode::Manual => usize::MAX,
    };
    for (row, label) in SLICE_GRID_LABELS.iter().enumerate() {
        let y = 118 + (row as i16) * 40;
        draw_popup_list_row(
            b,
            RectI16::new(212, y, 376, 36),
            label,
            row == selected,
            row % 2 == 1,
            UiMsg::SelectSliceGridCount(row as u8),
        );
    }

    b.styled_text(
        RectI16::new(218, 378, 364, 14),
        "Tap a grid count · BACK closes",
        UiTextStyle::Caption,
        UiTextAlign::Left,
        TEXT_MUTED,
    );
}

pub(crate) fn render_motion_param_popup(b: &mut PlanBuilder, ui: &UiState) {
    clear_modal_surfaces(b);

    // Centered floating vertical picker (x=200..600, y=58..406).
    let modal = RectI16::new(200, 58, 400, 348);
    b.shadow(modal, 5, 10, SHADOW_MODAL);
    b.fill_rounded(modal, 4, BG_MODAL);
    b.fill(RectI16::new(201, 60, 398, 40), SURFACE_2);
    b.fill(RectI16::new(201, 58, 398, 2), ACCENT_BLUE);
    b.fill(RectI16::new(200, 100, 400, 1), BORDER_HAIRLINE);
    b.stroke_rounded(modal, 4, 1, BORDER_STRONG);

    b.styled_text(
        RectI16::new(218, 70, 320, 20),
        "ADD MOTION PARAMETER",
        UiTextStyle::BodyStrong,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );
    let close_rect = RectI16::new(548, BODY_Y, 44, 40);
    b.styled_text(
        close_rect,
        "X",
        UiTextStyle::BodyStrong,
        UiTextAlign::Center,
        TEXT_SECONDARY,
    );
    b.add_target(close_rect, UiMsg::CloseMotionParamPopup);

    let selected = usize::from(ui.seq_motion_lane);
    for (row, label) in MOTION_PARAM_LABELS.iter().enumerate() {
        let y = 108 + (row as i16) * 36;
        draw_popup_list_row(
            b,
            RectI16::new(212, y, 376, 32),
            label,
            row == selected,
            row % 2 == 1,
            UiMsg::AddMotionParam(row as u8),
        );
    }
}

pub(crate) fn render_progress_modal(b: &mut PlanBuilder, ui: &UiState) {
    let Some((title, pct)) = ui.progress_modal.as_ref() else {
        return;
    };
    let pct = (*pct).min(100);
    clear_modal_surfaces(b);

    // Compact centered floating card (x=190..610, y=168..312).
    let modal = RectI16::new(190, 168, 420, 144);
    b.shadow(modal, 5, 10, SHADOW_MODAL);
    b.fill_rounded(modal, 5, BG_MODAL);
    b.fill(RectI16::new(191, 168, 418, 2), ACCENT_BLUE);
    b.stroke_rounded(modal, 5, 1, BORDER_STRONG);

    b.styled_text(
        RectI16::new(210, 186, 380, 20),
        title.as_str(),
        UiTextStyle::BodyStrong,
        UiTextAlign::Left,
        TEXT_PRIMARY,
    );

    let bar_rect = RectI16::new(210, 224, 380, 18);
    b.fill_rounded(bar_rect, 6, SURFACE_3);
    let fill_w = (u32::from(bar_rect.w) * u32::from(pct) / 100) as u16;
    if fill_w > 0 {
        let radius = ((fill_w / 2).min(6)) as u8;
        b.fill_rounded(RectI16::new(210, 224, fill_w, 18), radius, ACCENT_BLUE);
    }

    b.styled_text(
        RectI16::new(210, 256, 380, 22),
        format!("{pct}%"),
        UiTextStyle::BodyStrong,
        UiTextAlign::Center,
        TEXT_PRIMARY,
    );
    b.styled_text(
        RectI16::new(210, 284, 380, 14),
        "WORKING",
        UiTextStyle::Caption,
        UiTextAlign::Center,
        TEXT_MUTED,
    );
}

#[cfg(test)]
mod c38_browser_utility_tests {
    use crate::{update_ui, view_ui, TelemetrySnapshot, UiMsg, UiState};
    use sp16_core::{ScreenId, TouchPoint};
    use sp16_model::{AlsaBufferFrames, AppModel, UtilityTab};

    #[test]
    fn c38_utility_close_visible_center_hits_home() {
        let mut model = AppModel::new();
        let mut ui = UiState::new();
        let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Utility));
        let snap = model.snapshot();
        let tel = TelemetrySnapshot::from_snapshot(&snap);
        let plan = view_ui(&snap, &tel, &ui);
        let visible_center = TouchPoint::new_clamped(720, 92);
        assert_eq!(
            plan.hit_test(visible_center),
            Some(UiMsg::NavScreen(ScreenId::Home))
        );
        assert_eq!(
            plan.hit_test(TouchPoint::new_clamped(720, 74)),
            Some(UiMsg::NavScreen(ScreenId::Home))
        );
        assert_eq!(
            plan.hit_test(TouchPoint::new_clamped(770, 40)),
            Some(UiMsg::NavScreen(ScreenId::Utility))
        );
        let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(visible_center));
        assert_eq!(model.active_screen(), ScreenId::Home);
    }

    #[test]
    fn c38_utility_audio_buffer_buttons_stay_inside_row_and_card() {
        let mut model = AppModel::new();
        let mut ui = UiState::new();
        let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Utility));
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::SelectUtilityTab(UtilityTab::Audio),
        );
        let snap = model.snapshot();
        let tel = TelemetrySnapshot::from_snapshot(&snap);
        let plan = view_ui(&snap, &tel, &ui);
        let mut rects = Vec::new();
        for frames in [
            AlsaBufferFrames::F64,
            AlsaBufferFrames::F128,
            AlsaBufferFrames::F256,
        ] {
            let action = UiMsg::SetBufferFrames(frames);
            if let Some(target) = plan.hit_targets.iter().find(|t| t.action == action) {
                assert!(target.rect.right() <= 730);
                assert!(target.rect.right() <= 746);
                assert!(target.rect.w >= 44 && target.rect.h >= 40);
                rects.push(target.rect);
            }
        }
        assert_eq!(rects.len(), 3);
        if let (Some(a), Some(b), Some(c)) = (rects.first(), rects.get(1), rects.get(2)) {
            assert!(a.right() <= b.x as i32);
            assert!(b.right() <= c.x as i32);
        }
    }
}
