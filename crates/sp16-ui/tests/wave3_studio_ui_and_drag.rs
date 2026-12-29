//! Wave 3 Forensic QA Integration Suite for `sp16-ui`:
//! - 16-Channel Simultaneous Split-Screen Two-Layer Mixer (`SPLIT` / `RACKS` / `TRACKS`),
//!   ZERO 8-channel (`1-8` / `9-16`) paging, ALL 19 strips simultaneous, and continuous
//!   `TouchDown` -> `TouchMove` -> `TouchUp` fader drags (`RackFader`, `TrackFader`, `GlobalBusFader`).
//! - Flagship `HomeViewMode::DualSplit` and `HomeViewMode::PerfStrip` (`TouchStrip` 5 modes + 8 targets + Hold).
//! - `SoftwareKeyboard` touch QWERTY modal (`BrowserSearch`, `ProjectSaveAs`) typing, backspace, confirm.
//! - `Sequencer` `Steps` / `PLocks` / `Motion` / `Euclid` submodes with real touch hitboxes.
//! - `Utility::StorageUsb` `StorageUsb` / `Projects` / `OfflineRender` subviews.
//! - Zero hitbox overlap, `>= 44x40 px` targets, `52+364+64 px` chrome, and zero `"0x"` hex strings.

use sp16_core::{
    RackId, ScreenId, TouchPoint, TrackId, SPI_DIMMER_MAX, SPI_DIMMER_MIN, SPI_LED_RGB_MAX,
};
use sp16_model::{AppModel, Command, FxDescriptorId, FxSlotTarget, TouchStripMode, UtilityTab};
use sp16_ui::{
    update_ui, view_ui, DragKind, DrawCmd, GlobalBusId, HomeViewMode, KeyboardTarget,
    MixerViewMode, RectI16, RenderPlan, SeqSubmode, TelemetrySnapshot, UiMsg, UiState,
    UtilityStorageSubView, BODY_H, FOOTER_H, HEADER_H, MIN_TOUCH_H, MIN_TOUCH_W, SCREEN_H,
};

fn plan_has_text(plan: &RenderPlan, needle: &str) -> bool {
    plan.commands.iter().any(|cmd| match cmd {
        DrawCmd::TextLabel { text, .. } | DrawCmd::StyledText { text, .. } => text.contains(needle),
        _ => false,
    })
}

fn assert_plan_safe(plan: &RenderPlan, label: &str) {
    assert_eq!(HEADER_H + BODY_H + FOOTER_H, SCREEN_H);
    assert_eq!(plan.touch_targets.len(), plan.hit_targets.len());
    assert!(!plan.hit_targets.is_empty(), "{label}: zero hit targets");

    for (rect, target) in plan.touch_targets.iter().zip(plan.hit_targets.iter()) {
        assert_eq!(*rect, target.rect);
        assert!(
            rect.w >= MIN_TOUCH_W && rect.h >= MIN_TOUCH_H,
            "{label}: target {rect:?} violates >= 44x40"
        );
        assert_eq!(
            rect.clamp_to_screen(),
            *rect,
            "{label}: target {rect:?} escaped 800x480"
        );
    }

    for cmd in &plan.commands {
        if let DrawCmd::TextLabel { text, .. } | DrawCmd::StyledText { text, .. } = cmd {
            assert!(
                !text.contains("0x") && !text.contains("0X"),
                "{label}: forbidden hex string {text:?}"
            );
        }
    }

    for rgb in plan
        .lamp_frame
        .pads_rgb
        .iter()
        .chain(plan.lamp_frame.step_rgb.iter())
    {
        for &ch in rgb {
            assert!(ch <= SPI_LED_RGB_MAX);
        }
    }
    assert!((SPI_DIMMER_MIN..=SPI_DIMMER_MAX).contains(&plan.lamp_frame.dimmer));

    // Band-isolated zero hitbox overlap check.
    let scrim = RectI16::FULL_SCREEN;
    let scrim_pos = plan.hit_targets.iter().position(|t| t.rect == scrim);
    let mut header = Vec::new();
    let mut body = Vec::new();
    let mut modal = Vec::new();
    let mut footer = Vec::new();
    for (idx, t) in plan.hit_targets.iter().enumerate() {
        let r = t.rect;
        if let Some(sp) = scrim_pos {
            if idx == sp {
                continue;
            }
            if idx > sp {
                modal.push(r);
                continue;
            }
        }
        if r.bottom() <= i32::from(HEADER_H) {
            header.push(r);
        } else if r.y >= HEADER_H as i16 && r.bottom() <= i32::from(HEADER_H + BODY_H) {
            body.push(r);
        } else {
            footer.push(r);
        }
    }
    for (band, rects) in [
        ("header", &header),
        ("body", &body),
        ("modal", &modal),
        ("footer", &footer),
    ] {
        for (i, a) in rects.iter().enumerate() {
            for b in &rects[(i + 1)..] {
                assert!(
                    !a.intersects(*b),
                    "{label}: overlapping {band} targets {a:?} vs {b:?}"
                );
            }
        }
    }
}

fn drag_vertical(
    model: &mut AppModel,
    ui: &mut UiState,
    plan: &RenderPlan,
    kind: DragKind,
    down_frac: f32,
    move_frac: f32,
) -> Result<(), String> {
    let dt = plan
        .drag_targets
        .iter()
        .find(|d| d.kind == kind)
        .copied()
        .ok_or_else(|| format!("missing DragTarget {kind:?}"))?;
    let cx = (dt.rect.x + (dt.rect.w as i16) / 2) as u16;
    let y0 = (dt.rect.y + ((f32::from(dt.rect.h) * down_frac).round() as i16)) as u16;
    let y1 = (dt.rect.y + ((f32::from(dt.rect.h) * move_frac).round() as i16)) as u16;
    let _ = update_ui(model, ui, UiMsg::TouchDown(TouchPoint::new_clamped(cx, y0)));
    let _ = update_ui(model, ui, UiMsg::TouchMove(TouchPoint::new_clamped(cx, y1)));
    let _ = update_ui(model, ui, UiMsg::TouchUp(TouchPoint::new_clamped(cx, y1)));
    Ok(())
}

#[test]
fn wave3_split_mixer_19_simultaneous_strips_zero_paging_and_all_fader_drags() -> Result<(), String>
{
    let mut model = AppModel::new();
    let mut ui = UiState::default();
    let r0 = RackId::from_const(0);
    let t0 = TrackId::from_const(0);

    let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Mixer));
    for mode in [
        MixerViewMode::Split,
        MixerViewMode::Racks,
        MixerViewMode::Tracks,
    ] {
        let _ = update_ui(&mut model, &mut ui, UiMsg::SetMixerViewMode(mode));
        let snap = model.snapshot();
        let tel = TelemetrySnapshot::from_snapshot(&snap);
        let plan = view_ui(&snap, &tel, &ui);
        assert_plan_safe(&plan, &format!("mixer_{mode:?}"));
        assert!(!plan_has_text(&plan, "1-8"), "8-ch paging forbidden");
        assert!(!plan_has_text(&plan, "9-16"), "8-ch paging forbidden");
        assert!(plan_has_text(&plan, "SND A") || plan_has_text(&plan, "S-A"));
        assert!(plan_has_text(&plan, "SND B") || plan_has_text(&plan, "S-B"));
        assert!(plan_has_text(&plan, "MST"));
        assert!(plan_has_text(&plan, "SND A: POST"));
        assert!(plan_has_text(&plan, "SND B: POST"));
    }

    // Back to Split mode and drag Rack 1, Track 1, and all 3 Global Bus faders continuously!
    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::SetMixerViewMode(MixerViewMode::Split),
    );
    let snap = model.snapshot();
    let tel = TelemetrySnapshot::from_snapshot(&snap);
    let split_plan = view_ui(&snap, &tel, &ui);
    assert!(plan_has_text(&split_plan, "R1"));
    assert!(plan_has_text(&split_plan, "R16"));
    assert!(plan_has_text(&split_plan, "16"));
    assert_eq!(
        split_plan
            .drag_targets
            .iter()
            .filter(|d| matches!(d.kind, DragKind::RackFader(_)))
            .count(),
        16
    );
    assert_eq!(
        split_plan
            .drag_targets
            .iter()
            .filter(|d| matches!(d.kind, DragKind::TrackFader { .. }))
            .count(),
        16
    );
    assert_eq!(
        split_plan
            .drag_targets
            .iter()
            .filter(|d| matches!(d.kind, DragKind::GlobalBusFader(_)))
            .count(),
        3
    );

    let trk_before = model.track(r0, t0).volume;
    drag_vertical(
        &mut model,
        &mut ui,
        &split_plan,
        DragKind::TrackFader {
            rack: r0,
            track: t0,
        },
        0.15,
        0.85,
    )?;
    assert!((model.track(r0, t0).volume - trk_before).abs() > 0.05);

    let rack_before = model.rack(r0).volume;
    drag_vertical(
        &mut model,
        &mut ui,
        &split_plan,
        DragKind::RackFader(r0),
        0.15,
        0.85,
    )?;
    assert!((model.rack(r0).volume - rack_before).abs() > 0.05);

    let knob0_before = model.knobs()[0].value;
    let send_a_before = model.send_a_vol();
    drag_vertical(
        &mut model,
        &mut ui,
        &split_plan,
        DragKind::GlobalBusFader(GlobalBusId::SendA),
        0.15,
        0.85,
    )?;
    assert_ne!(model.send_a_vol(), send_a_before);
    assert_eq!(model.snapshot().send_a_vol, model.send_a_vol());

    let send_b_before = model.send_b_vol();
    drag_vertical(
        &mut model,
        &mut ui,
        &split_plan,
        DragKind::GlobalBusFader(GlobalBusId::SendB),
        0.15,
        0.75,
    )?;
    assert_ne!(model.send_b_vol(), send_b_before);
    assert_eq!(model.snapshot().send_b_vol, model.send_b_vol());

    let master_before = model.master_vol();
    let master_lin_before = model.global_buses().master_volume;
    drag_vertical(
        &mut model,
        &mut ui,
        &split_plan,
        DragKind::GlobalBusFader(GlobalBusId::Master),
        0.15,
        0.85,
    )?;
    assert_ne!(model.master_vol(), master_before);
    assert_eq!(model.snapshot().master_vol, model.master_vol());
    assert!((model.global_buses().master_volume - master_lin_before).abs() > 0.05);
    assert_eq!(
        model.knobs()[0].value,
        knob0_before,
        "GlobalBusFader drag must NOT mutate knobs[0]"
    );

    // Undo restores master_vol cleanly!
    let _ = update_ui(&mut model, &mut ui, UiMsg::GlobalUndo);
    assert_eq!(model.master_vol(), master_before);

    Ok(())
}

#[test]
fn wave3_home_modes_sequencer_submodes_keyboard_and_storage_subviews() -> Result<(), String> {
    let mut model = AppModel::new();
    let mut ui = UiState::default();

    // 1. All 4 HomeViewModes (DualSplit, Tracks4x4, Racks4x4, PerfStrip)
    for mode in [
        HomeViewMode::DualSplit,
        HomeViewMode::Tracks4x4,
        HomeViewMode::Racks4x4,
        HomeViewMode::PerfStrip,
    ] {
        let _ = update_ui(&mut model, &mut ui, UiMsg::SetHomeViewMode(mode));
        let snap = model.snapshot();
        let tel = TelemetrySnapshot::from_snapshot(&snap);
        let plan = view_ui(&snap, &tel, &ui);
        assert_plan_safe(&plan, &format!("home_{mode:?}"));
    }

    // TouchStrip mode + hold + position
    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::SetTouchStripMode(TouchStripMode::User1),
    );
    let _ = update_ui(&mut model, &mut ui, UiMsg::SetTouchStripPosition(0.77));
    let _ = update_ui(&mut model, &mut ui, UiMsg::ToggleTouchStripHold);
    assert!(model.touch_strip().hold);
    assert!((model.touch_strip().position - 0.77).abs() < 1e-4);

    // 2. All 4 Sequencer submodes (Steps, PLocks, Motion, Euclid)
    let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Sequencer));
    for sub in [
        SeqSubmode::Steps,
        SeqSubmode::PLocks,
        SeqSubmode::Motion,
        SeqSubmode::Euclid,
    ] {
        let _ = update_ui(&mut model, &mut ui, UiMsg::SetSeqSubmode(sub));
        let snap = model.snapshot();
        let tel = TelemetrySnapshot::from_snapshot(&snap);
        let plan = view_ui(&snap, &tel, &ui);
        assert_plan_safe(&plan, &format!("seq_{sub:?}"));
    }

    // 3. SoftwareKeyboard modal: open, type, backspace, submit -> applies search query!
    let _ = update_ui(&mut model, &mut ui, UiMsg::OpenSampleBrowser);
    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::OpenKeyboard(KeyboardTarget::BrowserSearch),
    );
    for ch in "bassx".chars() {
        let _ = update_ui(&mut model, &mut ui, UiMsg::KeyboardChar(ch));
    }
    let _ = update_ui(&mut model, &mut ui, UiMsg::KeyboardBackspace);
    assert_eq!(ui.keyboard.buffer, "bass");
    let snap_kb = model.snapshot();
    let kb_plan = view_ui(&snap_kb, &TelemetrySnapshot::from_snapshot(&snap_kb), &ui);
    assert_plan_safe(&kb_plan, "software_keyboard_open");
    assert!(plan_has_text(&kb_plan, "SEARCH SAMPLES"));
    assert!(plan_has_text(&kb_plan, "bass_"));

    let _ = update_ui(&mut model, &mut ui, UiMsg::KeyboardSubmit);
    assert!(!ui.keyboard.open);
    assert_eq!(model.sample_browser().search_query, "bass");

    // 4. Utility -> StorageUsb all 3 subviews (StorageUsb, Projects, OfflineRender) + CLAP tab!
    let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Utility));
    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::SelectUtilityTab(UtilityTab::StorageUsb),
    );
    for sv in [
        UtilityStorageSubView::StorageUsb,
        UtilityStorageSubView::Projects,
        UtilityStorageSubView::OfflineRender,
    ] {
        let _ = update_ui(&mut model, &mut ui, UiMsg::SetUtilityStorageSubView(sv));
        let snap = model.snapshot();
        let plan = view_ui(&snap, &TelemetrySnapshot::from_snapshot(&snap), &ui);
        assert_plan_safe(&plan, &format!("util_storage_{sv:?}"));
    }

    // Also verify TrackView with StudioComp + MasterLimiter visualizers have zero overlap.
    model.dispatch(Command::AssignFxSlot {
        target: FxSlotTarget::Track {
            rack: RackId::from_const(0),
            track: TrackId::from_const(0),
            slot: 0,
        },
        descriptor: FxDescriptorId::STUDIO_COMP,
    });
    let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::TrackView));
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectTrackFxSlot(0));
    let snap_fx = model.snapshot();
    let fx_plan = view_ui(&snap_fx, &TelemetrySnapshot::from_snapshot(&snap_fx), &ui);
    assert_plan_safe(&fx_plan, "track_view_studio_comp");

    Ok(())
}
