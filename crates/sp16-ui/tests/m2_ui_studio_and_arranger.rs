//! Milestone M2 Forensic QA Suite for `sp16-ui` (`WF-13..WF-17`).
//!
//! Strictly executable, zero-mock, zero-unwrap/expect/panic verification of:
//! - Real `AppModel` + `sp16_ui::update` + `sp16_core::InputRouter` + `sp16_ui::view_with_telemetry`
//! - `WF-13`: `FxPickerSheet [STUDIO]` (6 Studio FX) & `[PLUGIN]` (CLAP `INST`/`FX` badges),
//!   CLAP assignment to `FX2` (zero `FX1` overwrite), `K1..K6` remote controls footer binding,
//!   and `StudioEq` Track View 32-bin FFT bars with `>= 44x40` non-overlapping hitboxes.
//! - `WF-14`: Arranger visual `4x4` Rack Mask (`R01..R16`), touch toggling + Undo restore,
//!   and strict zero `"0x"` / `"0X"` hex string prohibition across the entire `ViewTree` (`INV-V3-11`).
//! - `WF-15`: Live Sampling & Wave Edit (`TRIM`/`NORM`/`FADE`/`REV`/`SLICE`/`SCALE`) via real
//!   `UiMsg` and touch hit-testing, updating `AppModel::wave_edit` with `>= 44x40` zero-overlap hitboxes.
//! - `WF-16`: Prophet-6 AFS Panel on `FxBuses`, `PIN 133: 0` (`ERR-11`) badge, exclusive `maxActive = 1`
//!   arbitration (`Master -> Track`), live `K1..K4` (`CUTOFF`/`RESO`/`DRIVE`/`HPF`) adjustments, and release.
//! - `WF-17`: `SHIFT + SelectorPush` -> `ContextSheet` (`CopyTrack`/`PasteTrack`) -> `SHIFT + BACK`
//!   (Global Undo) -> `SHIFT + STOP` (Global Panic) -> `Utility::MidiSync` (`ProDjLinkConfig` + `MidiConfig`),
//!   verifying zero hitbox overlap on every rendered frame including while toast alerts are active.

use sp16_core::{
    modifier, ControlId, GestureTrigger, InputRouter, PadMode, RackId, ScreenId, SurfaceAction,
    TouchPoint, TrackId, RACK_COUNT, SPI_DIMMER_MAX, SPI_DIMMER_MIN, SPI_LED_RGB_MAX,
};
use sp16_model::{
    AppModel, ClapPluginDescriptor, ClapPluginKind, Command, ContextAction, FxDescriptorId,
    FxPickerTab, FxSlotTarget, ModalSnapshot, ModelError, Prophet6Owner, Prophet6State, UtilityTab,
    DEFAULT_WAVE_SCALE_PCT, PROPHET6_PARAM_CUTOFF, PROPHET6_PARAM_DRIVE, PROPHET6_PARAM_HPF,
    PROPHET6_PARAM_RESONANCE,
};
use sp16_ui::{
    update, view_with_telemetry, DrawCmd, RectI16, RenderPlan, TelemetrySnapshot, UiMsg, BODY_H,
    FOOTER_H, HEADER_H, MIN_FONT_PX, MIN_TOUCH_H, MIN_TOUCH_W, SCREEN_H, SCREEN_W,
};

const FOOTER_Y: i16 = (HEADER_H + BODY_H) as i16;

fn render_plan(model: &AppModel) -> RenderPlan {
    let snap = model.snapshot();
    let tel = TelemetrySnapshot::from_snapshot(&snap);
    view_with_telemetry(&snap, &tel)
}

fn assert_plan_geometry_and_safety(plan: &RenderPlan, label: &str) {
    assert_eq!(HEADER_H + BODY_H + FOOTER_H, SCREEN_H);
    assert_eq!(HEADER_H, 52);
    assert_eq!(BODY_H, 364);
    assert_eq!(FOOTER_H, 64);
    assert_eq!(SCREEN_W, 800);
    assert_eq!(SCREEN_H, 480);

    assert_eq!(plan.touch_targets.len(), plan.hit_targets.len());
    assert!(
        !plan.hit_targets.is_empty(),
        "{label}: render plan has zero interactive touch targets"
    );

    for (rect, target) in plan.touch_targets.iter().zip(plan.hit_targets.iter()) {
        assert_eq!(*rect, target.rect);
        assert!(
            rect.w >= MIN_TOUCH_W && rect.h >= MIN_TOUCH_H,
            "{label}: hitbox {:?} violates >= 44x40 on {:?}",
            rect,
            plan.active_screen
        );
        assert_eq!(
            rect.clamp_to_screen(),
            *rect,
            "{label}: hitbox {:?} escaped 800x480 on {:?}",
            rect,
            plan.active_screen
        );
    }

    for cmd in &plan.commands {
        if let DrawCmd::TextLabel { size, rect, .. } = cmd {
            assert!(
                size.px() >= MIN_FONT_PX,
                "{label}: sub-13px text detected ({} px)",
                size.px()
            );
            assert_eq!(
                rect.clamp_to_screen(),
                *rect,
                "{label}: text rect {:?} escaped 800x480",
                rect
            );
        }
    }

    for rgb in plan
        .lamp_frame
        .pads_rgb
        .iter()
        .chain(plan.lamp_frame.step_rgb.iter())
    {
        assert!(rgb[0] <= SPI_LED_RGB_MAX);
        assert!(rgb[1] <= SPI_LED_RGB_MAX);
        assert!(rgb[2] <= SPI_LED_RGB_MAX);
    }
    assert!((SPI_DIMMER_MIN..=SPI_DIMMER_MAX).contains(&plan.lamp_frame.dimmer));

    if plan.active_screen == ScreenId::TouchCal {
        for (i, a) in plan.hit_targets.iter().enumerate() {
            for b in &plan.hit_targets[(i + 1)..] {
                assert!(
                    !a.rect.intersects(b.rect),
                    "{label}: TouchCal overlap {:?} vs {:?}",
                    a.rect,
                    b.rect
                );
            }
        }
        return;
    }

    let scrim = RectI16::new(0, HEADER_H as i16, SCREEN_W, BODY_H);
    let scrim_idx = plan.hit_targets.iter().position(|t| t.rect == scrim);

    let mut header = Vec::new();
    let mut body = Vec::new();
    let mut modal = Vec::new();
    let mut footer = Vec::new();

    for (idx, target) in plan.hit_targets.iter().enumerate() {
        let r = target.rect;
        if let Some(sp) = scrim_idx {
            if idx == sp {
                continue;
            }
            if idx > sp {
                assert!(
                    r.y >= HEADER_H as i16 && r.bottom() <= (HEADER_H + BODY_H) as i32,
                    "{label}: modal target {:?} escaped 52..416 body band",
                    r
                );
                modal.push(r);
                continue;
            }
        }

        if r.bottom() <= HEADER_H as i32 {
            header.push(r);
        } else if r.y >= HEADER_H as i16 && r.bottom() <= (HEADER_H + BODY_H) as i32 {
            body.push(r);
        } else {
            assert!(
                r.y >= FOOTER_Y && r.bottom() <= SCREEN_H as i32,
                "{label}: target {:?} crossed 52+364+64 chrome band boundary",
                r
            );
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
                    "{label}: overlapping {band} targets {:?} vs {:?}",
                    a,
                    b
                );
            }
        }
    }
}

fn plan_has_text(plan: &RenderPlan, needle: &str) -> bool {
    plan.commands.iter().any(|cmd| match cmd {
        DrawCmd::TextLabel { text, .. } => text.contains(needle),
        _ => false,
    })
}

fn plan_has_footer_text(plan: &RenderPlan, needle: &str) -> bool {
    plan.commands.iter().any(|cmd| match cmd {
        DrawCmd::TextLabel { rect, text, .. } => rect.y >= FOOTER_Y && text.contains(needle),
        _ => false,
    })
}

fn assert_no_hex_strings(plan: &RenderPlan, label: &str) {
    for cmd in &plan.commands {
        if let DrawCmd::TextLabel { text, .. } = cmd {
            assert!(
                !text.contains("0x") && !text.contains("0X"),
                "{label}: forbidden hex string detected in ViewTree: {text:?}"
            );
        }
    }
}

fn target_center(rect: RectI16) -> TouchPoint {
    let cx = (rect.x + (rect.w as i16) / 2) as u16;
    let cy = (rect.y + (rect.h as i16) / 2) as u16;
    TouchPoint::new_clamped(cx, cy)
}

fn find_target_center(plan: &RenderPlan, expected: UiMsg) -> Option<TouchPoint> {
    plan.hit_targets.iter().rev().find_map(|t| {
        if t.action == expected {
            Some(target_center(t.rect))
        } else {
            None
        }
    })
}

fn find_target_center_matching<F>(plan: &RenderPlan, predicate: F) -> Option<TouchPoint>
where
    F: Fn(&UiMsg) -> bool,
{
    plan.hit_targets.iter().rev().find_map(|t| {
        if predicate(&t.action) {
            Some(target_center(t.rect))
        } else {
            None
        }
    })
}

#[test]
fn m2_wf13_studio_eq_fft_and_clap_picker_and_k1_k6_remotes() -> Result<(), String> {
    let mut model = AppModel::new();
    let r1 = RackId::from_const(1);
    let t2 = TrackId::from_const(2);

    // Register real CLAP Instrument and CLAP Effect with distinct K1..K6 remote_controls.
    let clap_inst = ClapPluginDescriptor {
        id: "org.sp16.synth.poly".to_owned(),
        name: "SP16 POLY".to_owned(),
        vendor: "SP16LAB".to_owned(),
        kind: ClapPluginKind::Instrument,
        abi_verified: true,
        remote_controls: [
            "OSC".to_owned(),
            "FILT".to_owned(),
            "RESO".to_owned(),
            "ENV".to_owned(),
            "LFO".to_owned(),
            "AMP".to_owned(),
        ],
    };
    let tape_remotes = [
        "TIME".to_owned(),
        "FDBK".to_owned(),
        "WOW".to_owned(),
        "TONE".to_owned(),
        "DRIVE".to_owned(),
        "MIX".to_owned(),
    ];
    let clap_fx = ClapPluginDescriptor {
        id: "org.sp16.fx.tape".to_owned(),
        name: "TAPE ECHO".to_owned(),
        vendor: "SP16LAB".to_owned(),
        kind: ClapPluginKind::Effect,
        abi_verified: true,
        remote_controls: tape_remotes.clone(),
    };
    let clap_fx_id = clap_fx.descriptor_id();
    model.dispatch(Command::RegisterClapPlugin(clap_inst));
    model.dispatch(Command::RegisterClapPlugin(clap_fx));

    // Focus non-Rack-0 track R02·T03 -> TrackView -> FX2 (slot 1) -> SelectorPush opens FxPickerSheet.
    let _ = update(&mut model, UiMsg::SelectMiniRack(r1));
    let _ = update(&mut model, UiMsg::SelectTrack(t2));
    let _ = update(&mut model, UiMsg::NavScreen(ScreenId::TrackView));
    let _ = update(&mut model, UiMsg::SelectTrackFxSlot(1));
    let _ = update(&mut model, UiMsg::SelectorPush);
    assert!(model.fx_picker().open);
    assert_eq!(
        model.fx_picker().target,
        FxSlotTarget::Track {
            rack: r1,
            track: t2,
            slot: 1,
        }
    );

    // Tap [STUDIO] tab inside FxPickerSheet and assert all 6 Studio FX render cleanly.
    let picker_init = render_plan(&model);
    assert_plan_geometry_and_safety(&picker_init, "wf13_picker_open");
    let studio_tab_pt =
        find_target_center(&picker_init, UiMsg::SetFxPickerTab(FxPickerTab::Studio))
            .ok_or_else(|| "missing [STUDIO] tab in FxPickerSheet".to_owned())?;
    let _ = update(&mut model, UiMsg::TouchDown(studio_tab_pt));

    let studio_plan = render_plan(&model);
    assert_plan_geometry_and_safety(&studio_plan, "wf13_picker_studio_tab");
    for expected_studio_fx in [
        "STUDIO EQ",
        "STUDIO COMP",
        "STUDIO DUCKER",
        "MULTI DELAY",
        "MULTI REVERB",
        "SATURATOR",
    ] {
        assert!(
            plan_has_text(&studio_plan, expected_studio_fx),
            "missing Studio FX '{expected_studio_fx}' on FxPickerSheet [STUDIO]"
        );
    }

    // Tap [PLUGIN] tab and assert both CLAP Instrument (INST badge) and CLAP Effect (FX badge) appear.
    let plugin_tab_pt =
        find_target_center(&studio_plan, UiMsg::SetFxPickerTab(FxPickerTab::Plugin))
            .ok_or_else(|| "missing [PLUGIN] tab in FxPickerSheet".to_owned())?;
    let _ = update(&mut model, UiMsg::TouchDown(plugin_tab_pt));

    let plugin_plan = render_plan(&model);
    assert_plan_geometry_and_safety(&plugin_plan, "wf13_picker_plugin_tab");
    assert!(plan_has_text(&plugin_plan, "SP16 POLY"));
    assert!(plan_has_text(&plugin_plan, "CLAP · INST"));
    assert!(plan_has_text(&plugin_plan, "TAPE ECHO"));
    assert!(plan_has_text(&plugin_plan, "CLAP · FX"));

    // Highlight TAPE ECHO (index 1 in plugin catalog) and assign to FX2 via touch hit on [ASSIGN].
    let select_tape_pt = find_target_center(&plugin_plan, UiMsg::SelectFxPickerIndex(1))
        .ok_or_else(|| "missing TAPE ECHO card hitbox in [PLUGIN] tab".to_owned())?;
    let _ = update(&mut model, UiMsg::TouchDown(select_tape_pt));
    let highlighted_plan = render_plan(&model);
    assert_plan_geometry_and_safety(&highlighted_plan, "wf13_picker_plugin_highlighted");

    let assign_pt = find_target_center(&highlighted_plan, UiMsg::AssignSelectedFxFromPicker)
        .ok_or_else(|| "missing [ASSIGN] button on FxPickerSheet".to_owned())?;
    let _ = update(&mut model, UiMsg::TouchDown(assign_pt));

    assert!(!model.fx_picker().open);
    assert_eq!(model.track(r1, t2).fx_slots[0].descriptor, None);
    assert_eq!(model.track(r1, t2).fx_slots[1].descriptor, Some(clap_fx_id));

    // Verify TrackView K1..K6 footer renders TAPE ECHO's exact remote_controls labels.
    let clap_track_plan = render_plan(&model);
    assert_plan_geometry_and_safety(&clap_track_plan, "wf13_track_view_clap_fx2");
    assert!(plan_has_footer_text(
        &clap_track_plan,
        "R02·T03·FX2 · TAPE ECHO"
    ));
    for remote in &tape_remotes {
        assert!(
            plan_has_footer_text(&clap_track_plan, remote),
            "missing CLAP remote control '{remote}' in K1..K6 footer"
        );
    }

    // Assign StudioEq to FX1 via FxPickerSheet [STUDIO] and verify 32-bin FFT bars in TrackView.
    let _ = update(&mut model, UiMsg::SelectTrackFxSlot(0));
    let _ = update(&mut model, UiMsg::SelectorPush);
    let _ = update(&mut model, UiMsg::SetFxPickerTab(FxPickerTab::Studio));
    let eq_picker_plan = render_plan(&model);
    assert_plan_geometry_and_safety(&eq_picker_plan, "wf13_picker_studio_eq");
    let assign_eq_pt = find_target_center(
        &eq_picker_plan,
        UiMsg::AssignFxFromPicker(FxDescriptorId::STUDIO_EQ),
    )
    .ok_or_else(|| "missing STUDIO EQ card hitbox in [STUDIO] tab".to_owned())?;
    let _ = update(&mut model, UiMsg::TouchDown(assign_eq_pt));

    assert!(!model.fx_picker().open);
    assert_eq!(
        model.track(r1, t2).fx_slots[0].descriptor,
        Some(FxDescriptorId::STUDIO_EQ)
    );
    assert_eq!(model.track(r1, t2).fx_slots[1].descriptor, Some(clap_fx_id));

    let snap = model.snapshot();
    let mut tel = TelemetrySnapshot::from_snapshot(&snap);
    for (bin, slot) in tel.eq_spectrum.iter_mut().enumerate() {
        *slot = ((bin + 1) as f32) / 32.0;
    }
    let eq_plan = view_with_telemetry(&snap, &tel);
    assert_plan_geometry_and_safety(&eq_plan, "wf13_track_view_studio_eq_fft");
    assert!(plan_has_text(&eq_plan, "STUDIO EQ · 32-BIN FFT · ACTIVE"));

    // Verify all 32 FFT spectrum bins render both background slot and live height bar inside wave_rect.
    let wave_x: i16 = 14;
    let bar_top: i16 = (HEADER_H as i16) + 192 + 32;
    let bar_max_h: u16 = 68;
    let mut prev_h: u16 = 0;
    for (bin, &mag) in tel.eq_spectrum.iter().enumerate() {
        let bx = wave_x + 16 + (bin as i16) * 23;
        let expected_h = ((mag * (bar_max_h as f32)).round() as u16).min(bar_max_h);
        let expected_y = bar_top + (bar_max_h - expected_h) as i16;
        let has_bg = eq_plan.commands.iter().any(|cmd| {
            matches!(
                cmd,
                DrawCmd::FillRect { rect, .. }
                    if rect.x == bx && rect.y == bar_top && rect.w == 19 && rect.h == bar_max_h
            )
        });
        let has_bar = eq_plan.commands.iter().any(|cmd| {
            matches!(
                cmd,
                DrawCmd::FillRect { rect, .. }
                    if rect.x == bx && rect.y == expected_y && rect.w == 19 && rect.h == expected_h
            )
        });
        assert!(has_bg, "missing FFT bin {bin} background slot at x={bx}");
        assert!(
            has_bar,
            "missing FFT bin {bin} magnitude bar (h={expected_h}) at x={bx}"
        );
        assert!(expected_h >= prev_h && expected_h > 0);
        prev_h = expected_h;
    }

    Ok(())
}

#[test]
fn m2_wf14_arranger_visual_4x4_rack_mask_zero_hex() -> Result<(), String> {
    let mut model = AppModel::new();
    let router = InputRouter::new();

    // Navigate to Arranger and verify initial empty view has zero hex strings & clean geometry.
    let _ = update(&mut model, UiMsg::NavScreen(ScreenId::Arranger));
    assert_eq!(model.active_screen(), ScreenId::Arranger);
    let empty_plan = render_plan(&model);
    assert_plan_geometry_and_safety(&empty_plan, "wf14_arranger_empty");
    assert_no_hex_strings(&empty_plan, "wf14_arranger_empty");

    // Tap [+ SECT] via real touch hit to create Section 0.
    let add_sect_pt = find_target_center(&empty_plan, UiMsg::ArrangerAddSection)
        .ok_or_else(|| "missing [+ SECT] button on Arranger".to_owned())?;
    let _ = update(&mut model, UiMsg::TouchDown(add_sect_pt));
    assert_eq!(model.arranger().sections.len(), 1);
    assert_eq!(model.arranger().active_section, 0);

    let sec0_plan = render_plan(&model);
    assert_plan_geometry_and_safety(&sec0_plan, "wf14_arranger_section_added");
    assert_no_hex_strings(&sec0_plan, "wf14_arranger_section_added");

    // Verify all 16 visual 4x4 Rack Mask tiles (R01..R16) are rendered as >= 44x40 touch targets.
    for r in 0..RACK_COUNT {
        let rack = RackId::clamped(r as u8);
        assert!(
            plan_has_text(&sec0_plan, &format!("R{:02}", r + 1)),
            "missing Arranger 4x4 tile label R{:02}",
            r + 1
        );
        assert!(
            find_target_center(
                &sec0_plan,
                UiMsg::ArrangerToggleRackMask { section: 0, rack }
            )
            .is_some(),
            "missing Arranger 4x4 touch target for R{:02}",
            r + 1
        );
    }

    // Tap R01, R06, R11, R16 on the visual 4x4 Rack Mask and verify AppModel mask toggles.
    let toggled_racks = [
        RackId::from_const(0),
        RackId::from_const(5),
        RackId::from_const(10),
        RackId::from_const(15),
    ];
    for rack in toggled_racks {
        let before = model.arranger().sections[0].is_rack_enabled(rack);
        let plan = render_plan(&model);
        let pt = find_target_center(&plan, UiMsg::ArrangerToggleRackMask { section: 0, rack })
            .ok_or_else(|| format!("missing Arranger tile for rack {}", rack.get() + 1))?;
        let _ = update(&mut model, UiMsg::TouchDown(pt));
        let after = model.arranger().sections[0].is_rack_enabled(rack);
        assert_eq!(after, !before);

        let post_plan = render_plan(&model);
        assert_plan_geometry_and_safety(&post_plan, "wf14_arranger_post_rack_toggle");
        assert_no_hex_strings(&post_plan, "wf14_arranger_post_rack_toggle");
    }

    assert_eq!(model.arranger().sections[0].enabled_rack_count(), 4);
    assert!(model.arranger().sections[0].is_rack_enabled(RackId::from_const(15)));

    // Undo last rack toggle (R16) via real InputRouter SHIFT + BACK -> GLOBAL_UNDO and verify restore.
    let undo_act = router
        .resolve(
            ControlId::BackBtn,
            GestureTrigger::Tap,
            modifier::SHIFT,
            PadMode::TrackTrigger,
        )
        .ok_or_else(|| "InputRouter failed to resolve SHIFT + BACK".to_owned())?;
    assert_eq!(undo_act, SurfaceAction::GLOBAL_UNDO);
    let _ = update(&mut model, UiMsg::Surface(undo_act));

    assert!(!model.arranger().sections[0].is_rack_enabled(RackId::from_const(15)));
    assert_eq!(model.arranger().sections[0].enabled_rack_count(), 3);

    // Toggle SONG playback + adjust bars + cycle rack pattern and verify zero hex strings throughout.
    let _ = update(&mut model, UiMsg::ArrangerTogglePlayingSong);
    let _ = update(
        &mut model,
        UiMsg::ArrangerAdjustSectionBars {
            section: 0,
            delta: 4,
        },
    );
    let _ = update(
        &mut model,
        UiMsg::ArrangerCycleRackPattern {
            section: 0,
            rack: RackId::from_const(0),
        },
    );
    let final_plan = render_plan(&model);
    assert_plan_geometry_and_safety(&final_plan, "wf14_arranger_final");
    assert_no_hex_strings(&final_plan, "wf14_arranger_final");
    assert!(plan_has_text(&final_plan, "SONG: ON"));

    Ok(())
}

#[test]
fn m2_wf15_sampling_wave_edit_actions_and_hitboxes() -> Result<(), String> {
    let mut model = AppModel::new();
    let r2 = RackId::from_const(2);
    let t4 = TrackId::from_const(4);

    // Load a real 1-second 44.1 kHz buffer on R03·T05 and navigate to Sampling.
    model.dispatch(Command::WaveEditLoadBuffer {
        rack: r2,
        track: t4,
        total_frames: 44_100,
    });
    let _ = update(&mut model, UiMsg::NavScreen(ScreenId::Sampling));
    assert_eq!(model.active_screen(), ScreenId::Sampling);

    let init_plan = render_plan(&model);
    assert_plan_geometry_and_safety(&init_plan, "wf15_sampling_initial");
    assert!(plan_has_text(&init_plan, "TARGET R03·T05"));

    // Toggle REC ON -> STOP and RESAMPLE ON -> OFF via real touch hits.
    let rec_pt = find_target_center(&init_plan, UiMsg::WaveEditToggleRecord)
        .ok_or_else(|| "missing REC button on Sampling".to_owned())?;
    let _ = update(&mut model, UiMsg::TouchDown(rec_pt));
    assert!(model.wave_edit().recording);
    let rec_plan = render_plan(&model);
    assert_plan_geometry_and_safety(&rec_plan, "wf15_sampling_recording");

    let stop_pt = find_target_center(&rec_plan, UiMsg::WaveEditStopRecord)
        .ok_or_else(|| "missing STOP button on Sampling".to_owned())?;
    let _ = update(&mut model, UiMsg::TouchDown(stop_pt));
    assert!(!model.wave_edit().recording);

    let resamp_pt = find_target_center(&rec_plan, UiMsg::WaveEditToggleResample)
        .ok_or_else(|| "missing RESAMPLE button on Sampling".to_owned())?;
    let _ = update(&mut model, UiMsg::TouchDown(resamp_pt));
    assert!(model.wave_edit().resample_armed);
    assert_plan_geometry_and_safety(&render_plan(&model), "wf15_sampling_resample_armed");

    // 1. TRIM via real touch hit
    let pre_trim_plan = render_plan(&model);
    let trim_pt = find_target_center_matching(&pre_trim_plan, |msg| {
        matches!(msg, UiMsg::WaveEditTrim { .. })
    })
    .ok_or_else(|| "missing TRIM button on Sampling".to_owned())?;
    let _ = update(&mut model, UiMsg::TouchDown(trim_pt));
    assert!(model.wave_edit().trim_start > 0);
    assert!(model.wave_edit().trim_end < 44_100);
    assert!(model.wave_edit().active_frames() < 44_100);
    assert_plan_geometry_and_safety(&render_plan(&model), "wf15_sampling_after_trim");

    // 2. NORM via real touch hit
    let norm_plan = render_plan(&model);
    let norm_pt = find_target_center(&norm_plan, UiMsg::WaveEditNormalize)
        .ok_or_else(|| "missing NORM button on Sampling".to_owned())?;
    let _ = update(&mut model, UiMsg::TouchDown(norm_pt));
    assert!(model.wave_edit().normalized);
    let post_norm = render_plan(&model);
    assert_plan_geometry_and_safety(&post_norm, "wf15_sampling_after_norm");
    assert!(plan_has_text(&post_norm, "NORM: ON"));

    // 3. FADE via real touch hit
    let fade_pt =
        find_target_center_matching(&post_norm, |msg| matches!(msg, UiMsg::WaveEditFade { .. }))
            .ok_or_else(|| "missing FADE button on Sampling".to_owned())?;
    let _ = update(&mut model, UiMsg::TouchDown(fade_pt));
    assert!(model.wave_edit().fade_in_frames > 0);
    assert!(model.wave_edit().fade_out_frames > 0);
    let post_fade = render_plan(&model);
    assert_plan_geometry_and_safety(&post_fade, "wf15_sampling_after_fade");
    assert!(plan_has_text(&post_fade, "FADE: ON"));

    // 4. REV via real touch hit
    let rev_pt = find_target_center(&post_fade, UiMsg::WaveEditReverse)
        .ok_or_else(|| "missing REV button on Sampling".to_owned())?;
    let _ = update(&mut model, UiMsg::TouchDown(rev_pt));
    assert!(model.wave_edit().reversed);
    let post_rev = render_plan(&model);
    assert_plan_geometry_and_safety(&post_rev, "wf15_sampling_after_rev");
    assert!(plan_has_text(&post_rev, "REV: ON"));

    // 5. SLICE via real touch hit
    let slice_pt = find_target_center(&post_rev, UiMsg::WaveEditAutoSlice)
        .ok_or_else(|| "missing SLICE button on Sampling".to_owned())?;
    let _ = update(&mut model, UiMsg::TouchDown(slice_pt));
    assert_eq!(model.wave_edit().slice_markers.len(), 8);
    let post_slice = render_plan(&model);
    assert_plan_geometry_and_safety(&post_slice, "wf15_sampling_after_slice");
    assert!(plan_has_text(&post_slice, "SLICE (8)"));

    // 6. SCALE via real touch hit + explicit UiMsg::WaveEditScale + Undo verification
    assert_eq!(model.wave_edit().scale_pct, DEFAULT_WAVE_SCALE_PCT);
    let scale_pt = find_target_center_matching(&post_slice, |msg| {
        matches!(msg, UiMsg::WaveEditScaleStep(_))
    })
    .ok_or_else(|| "missing SCALE button on Sampling".to_owned())?;
    let _ = update(&mut model, UiMsg::TouchDown(scale_pt));
    assert_eq!(model.wave_edit().scale_pct, 125);
    let post_scale = render_plan(&model);
    assert_plan_geometry_and_safety(&post_scale, "wf15_sampling_after_scale");
    assert!(plan_has_text(&post_scale, "SCALE 125%"));

    let _ = update(&mut model, UiMsg::WaveEditScale(150));
    assert_eq!(model.wave_edit().scale_pct, 150);
    let _ = update(&mut model, UiMsg::GlobalUndo);
    assert_eq!(model.wave_edit().scale_pct, 125);
    assert_plan_geometry_and_safety(&render_plan(&model), "wf15_sampling_after_undo");

    Ok(())
}

#[test]
fn m2_wf16_prophet6_afs_panel_and_err11_badge() -> Result<(), String> {
    let mut model = AppModel::new();
    let r3 = RackId::from_const(3);
    let t6 = TrackId::from_const(6);

    // Focus R04·T07 and navigate to FxBuses.
    let _ = update(&mut model, UiMsg::SelectMiniRack(r3));
    let _ = update(&mut model, UiMsg::SelectTrack(t6));
    let _ = update(&mut model, UiMsg::NavScreen(ScreenId::FxBuses));
    assert_eq!(model.active_screen(), ScreenId::FxBuses);

    // Verify ERR-11 pin 133 = 0 badge and initial unclaimed state.
    assert!(model.prophet6().pin133_locked_zero);
    assert_eq!(model.prophet6().owner, Prophet6Owner::None);
    assert_eq!(model.prophet6().active_owner_count(), 0);

    let init_plan = render_plan(&model);
    assert_plan_geometry_and_safety(&init_plan, "wf16_fx_buses_initial");
    assert!(plan_has_text(&init_plan, "PIN 133: 0 (DIGITAL SEND/RET)"));
    assert!(plan_has_footer_text(&init_plan, "PIN 133: 0"));
    assert!(plan_has_text(&init_plan, "AFS: NONE · MAX 1"));

    // Claim AFS on Master via real touch hit on [CLAIM MST].
    let claim_mst_pt = find_target_center(&init_plan, UiMsg::Prophet6Claim(Prophet6Owner::Master))
        .ok_or_else(|| "missing [CLAIM MST] button on FxBuses".to_owned())?;
    let _ = update(&mut model, UiMsg::TouchDown(claim_mst_pt));
    assert_eq!(model.prophet6().owner, Prophet6Owner::Master);
    assert_eq!(model.prophet6().active_owner_count(), 1);
    assert!(model.prophet6().pin133_locked_zero);

    let mst_plan = render_plan(&model);
    assert_plan_geometry_and_safety(&mst_plan, "wf16_fx_buses_claimed_master");
    assert!(plan_has_text(&mst_plan, "AFS: MASTER · MAX 1"));
    assert!(plan_has_text(&mst_plan, "PROPHET-6: CLAIMED"));
    assert!(plan_has_text(&mst_plan, "PIN 133: 0"));

    // Claim AFS on Track (R04·T07) via real touch hit on [CLAIM TRK] -> atomic maxActive = 1 transition!
    let claim_trk_pt = find_target_center(
        &mst_plan,
        UiMsg::Prophet6Claim(Prophet6Owner::Track(r3, t6)),
    )
    .ok_or_else(|| "missing [CLAIM TRK] button on FxBuses".to_owned())?;
    let _ = update(&mut model, UiMsg::TouchDown(claim_trk_pt));
    assert_eq!(model.prophet6().owner, Prophet6Owner::Track(r3, t6));
    assert_eq!(model.prophet6().active_owner_count(), 1);
    assert!(model.prophet6().pin133_locked_zero);

    let trk_plan = render_plan(&model);
    assert_plan_geometry_and_safety(&trk_plan, "wf16_fx_buses_claimed_track");
    assert!(plan_has_text(&trk_plan, "AFS: R04·T07 · MAX 1"));

    // Adjust K1..K4 (CUTOFF, RESO, DRIVE, HPF) via TurnKnob and verify both model & footer/panel labels.
    let before_cutoff = model.prophet6().cutoff;
    let before_reso = model.prophet6().resonance;
    let before_drive = model.prophet6().drive;
    let before_hpf = model.prophet6().hpf;

    let _ = update(&mut model, UiMsg::TurnKnob { col: 0, delta: -10 });
    let _ = update(&mut model, UiMsg::TurnKnob { col: 1, delta: 15 });
    let _ = update(&mut model, UiMsg::TurnKnob { col: 2, delta: 20 });
    let _ = update(&mut model, UiMsg::TurnKnob { col: 3, delta: 12 });

    assert!(model.prophet6().cutoff < before_cutoff);
    assert!(model.prophet6().resonance > before_reso);
    assert!(model.prophet6().drive > before_drive);
    assert!(model.prophet6().hpf > before_hpf);

    // Also exercise explicit Prophet6AdjustParam on each index 0..4 and verify finite clamped bounds.
    let _ = update(
        &mut model,
        UiMsg::Prophet6AdjustParam {
            index: PROPHET6_PARAM_CUTOFF,
            delta: -2,
        },
    );
    let _ = update(
        &mut model,
        UiMsg::Prophet6AdjustParam {
            index: PROPHET6_PARAM_RESONANCE,
            delta: 2,
        },
    );
    let _ = update(
        &mut model,
        UiMsg::Prophet6AdjustParam {
            index: PROPHET6_PARAM_DRIVE,
            delta: 2,
        },
    );
    let _ = update(
        &mut model,
        UiMsg::Prophet6AdjustParam {
            index: PROPHET6_PARAM_HPF,
            delta: 2,
        },
    );

    let tuned_plan = render_plan(&model);
    assert_plan_geometry_and_safety(&tuned_plan, "wf16_fx_buses_k1_k4_tuned");
    for lbl in ["CUTOFF", "RESO", "DRIVE", "HPF"] {
        assert!(
            plan_has_footer_text(&tuned_plan, lbl),
            "missing Prophet-6 footer label '{lbl}'"
        );
    }
    assert!(plan_has_text(&tuned_plan, "K1 CUTOFF"));
    assert!(plan_has_text(&tuned_plan, "K2 RESO"));
    assert!(plan_has_text(&tuned_plan, "K3 DRIVE"));
    assert!(plan_has_text(&tuned_plan, "K4 HPF"));

    // SHIFT + Tap K1 resets CUTOFF to default cleanly (INV-V3-07).
    let _ = update(&mut model, UiMsg::SetShift(true));
    let k1_pt = find_target_center(&tuned_plan, UiMsg::TapKnobCol(0))
        .ok_or_else(|| "missing K1 footer hitbox on FxBuses".to_owned())?;
    let _ = update(&mut model, UiMsg::TouchDown(k1_pt));
    let _ = update(&mut model, UiMsg::SetShift(false));
    let expected_cutoff = Prophet6State::default_param(PROPHET6_PARAM_CUTOFF)
        .ok_or_else(|| "missing default cutoff param".to_owned())?;
    assert!((model.prophet6().cutoff - expected_cutoff).abs() < 1e-6);

    // Toggle bypass via touch hit, then release AFS cleanly via [RELEASE].
    let byp_pt = find_target_center(&tuned_plan, UiMsg::Prophet6ToggleBypass)
        .ok_or_else(|| "missing [BYP] button on FxBuses".to_owned())?;
    let _ = update(&mut model, UiMsg::TouchDown(byp_pt));
    assert!(model.prophet6().bypassed);
    let byp_plan = render_plan(&model);
    assert_plan_geometry_and_safety(&byp_plan, "wf16_fx_buses_bypassed");
    assert!(plan_has_text(&byp_plan, "BYP: ON"));

    let release_pt = find_target_center(&byp_plan, UiMsg::Prophet6Release)
        .ok_or_else(|| "missing [RELEASE] button on FxBuses".to_owned())?;
    let _ = update(&mut model, UiMsg::TouchDown(release_pt));
    assert_eq!(model.prophet6().owner, Prophet6Owner::None);
    assert_eq!(model.prophet6().active_owner_count(), 0);
    assert!(model.prophet6().pin133_locked_zero);

    let released_plan = render_plan(&model);
    assert_plan_geometry_and_safety(&released_plan, "wf16_fx_buses_released");
    assert!(plan_has_text(&released_plan, "AFS: NONE · MAX 1"));
    assert!(plan_has_text(&released_plan, "PIN 133: 0"));

    Ok(())
}

#[test]
fn m2_wf17_context_sheet_global_undo_panic_and_midi_sync() -> Result<(), String> {
    let mut model = AppModel::new();
    let router = InputRouter::new();
    let r1 = RackId::from_const(1);
    let t0 = TrackId::from_const(0);
    let t1 = TrackId::from_const(1);

    // Populate R02·T01 with real sample + polymeter length.
    model.dispatch(Command::SelectRack(r1));
    model.dispatch(Command::SelectTrack(t0));
    model.dispatch(Command::SetTrackSample {
        rack: r1,
        track: t0,
        sample_id: Some("drums/kick_m2.wav".to_owned()),
    });
    model.dispatch(Command::SetTrackPatternLength {
        rack: r1,
        track: t0,
        len: 12,
    });

    // 1. SHIFT + SelectorPush via InputRouter -> OpenContextSheet.
    let ctx_action = router
        .resolve(
            ControlId::SelectorPush,
            GestureTrigger::Tap,
            modifier::SHIFT,
            PadMode::TrackTrigger,
        )
        .ok_or_else(|| "InputRouter failed to resolve SHIFT + SelectorPush".to_owned())?;
    assert_eq!(ctx_action, SurfaceAction::OPEN_CONTEXT_SHEET);
    let _ = update(&mut model, UiMsg::Surface(ctx_action));
    assert!(model.context_sheet().open);
    assert_eq!(
        model.snapshot().active_modal(),
        Some(ModalSnapshot::ContextSheet)
    );

    let ctx_plan = render_plan(&model);
    assert_plan_geometry_and_safety(&ctx_plan, "wf17_context_sheet_open");
    assert!(plan_has_text(&ctx_plan, "CONTEXT ACTIONS · R02·T01"));

    // Tap [COPY TRACK] inside ContextSheet -> closes sheet, sets clipboard & "TRACK COPIED" toast!
    let copy_pt = find_target_center(
        &ctx_plan,
        UiMsg::ExecuteContextAction(ContextAction::CopyTrack),
    )
    .ok_or_else(|| "missing [COPY TRACK] button in ContextSheet".to_owned())?;
    let _ = update(&mut model, UiMsg::TouchDown(copy_pt));
    assert!(!model.context_sheet().open);
    assert!(model.context_sheet().clipboard_track.is_some());
    assert_eq!(model.toast(), Some("TRACK COPIED"));

    let copy_toast_plan = render_plan(&model);
    assert_plan_geometry_and_safety(&copy_toast_plan, "wf17_toast_track_copied");
    assert!(plan_has_text(&copy_toast_plan, "TRACK COPIED"));

    // Select T02, reopen ContextSheet via SHIFT + SelectorPush, tap [PASTE TRACK].
    let _ = update(&mut model, UiMsg::SelectTrack(t1));
    let _ = update(&mut model, UiMsg::Surface(ctx_action));
    assert!(model.context_sheet().open);
    let ctx_plan_t2 = render_plan(&model);
    assert_plan_geometry_and_safety(&ctx_plan_t2, "wf17_context_sheet_t2");
    assert!(plan_has_text(&ctx_plan_t2, "CLIPBOARD READY"));

    let paste_pt = find_target_center(
        &ctx_plan_t2,
        UiMsg::ExecuteContextAction(ContextAction::PasteTrack),
    )
    .ok_or_else(|| "missing [PASTE TRACK] button in ContextSheet".to_owned())?;
    let _ = update(&mut model, UiMsg::TouchDown(paste_pt));
    assert!(!model.context_sheet().open);
    assert_eq!(
        model.track(r1, t1).sample_id.as_deref(),
        Some("drums/kick_m2.wav")
    );
    assert_eq!(model.track(r1, t1).pattern_length, 12);
    assert!(model.toast().is_some());
    assert_plan_geometry_and_safety(&render_plan(&model), "wf17_toast_track_pasted");

    // 2. SHIFT + BACK via InputRouter -> GLOBAL_UNDO restores empty R02·T02.
    let undo_action = router
        .resolve(
            ControlId::BackBtn,
            GestureTrigger::Tap,
            modifier::SHIFT,
            PadMode::TrackTrigger,
        )
        .ok_or_else(|| "InputRouter failed to resolve SHIFT + BACK".to_owned())?;
    assert_eq!(undo_action, SurfaceAction::GLOBAL_UNDO);
    let _ = update(&mut model, UiMsg::Surface(undo_action));
    assert_eq!(model.track(r1, t1).sample_id, None);
    assert_plan_geometry_and_safety(&render_plan(&model), "wf17_after_global_undo");

    // 3. Arm live playback, song mode, mute latch, queued pattern, recording, and preview ->
    //    drive SHIFT + STOP via InputRouter -> GLOBAL_PANIC flushes all + emits toast!
    let _ = update(&mut model, UiMsg::TogglePlay);
    let _ = update(&mut model, UiMsg::ArrangerTogglePlayingSong);
    let _ = update(&mut model, UiMsg::ToggleArmMuteLatch);
    let _ = update(&mut model, UiMsg::QueuePattern(4));
    let _ = update(&mut model, UiMsg::WaveEditToggleRecord);
    let _ = update(&mut model, UiMsg::ToggleBrowserPreview);
    assert!(model.is_playing());
    assert!(model.arm_mute_latch().is_armed());
    assert!(model.wave_edit().recording);

    let panic_action = router
        .resolve(
            ControlId::TransportStop,
            GestureTrigger::Tap,
            modifier::SHIFT,
            PadMode::TrackTrigger,
        )
        .ok_or_else(|| "InputRouter failed to resolve SHIFT + STOP".to_owned())?;
    assert_eq!(panic_action, SurfaceAction::GLOBAL_PANIC);
    let panic_fx = update(&mut model, UiMsg::Surface(panic_action));
    assert!(panic_fx.request_panic);
    assert_eq!(model.panic_epoch(), 1);
    assert!(!model.is_playing());
    assert!(!model.arranger().playing_song);
    assert!(!model.arm_mute_latch().is_armed());
    assert!(model.racks().iter().all(|r| r.queued_pattern.is_none()));
    assert!(!model.wave_edit().recording);
    assert!(!model.sample_browser().preview_active);
    assert_eq!(model.toast(), Some("PANIC — ALL SOUND OFF"));

    let panic_toast_plan = render_plan(&model);
    assert_plan_geometry_and_safety(&panic_toast_plan, "wf17_toast_global_panic");
    assert!(plan_has_text(&panic_toast_plan, "PANIC — ALL SOUND OFF"));

    // 4. Navigate to Utility -> MidiSync and exercise ProDjLinkConfig + MidiConfig via touch hits,
    //    including verifying zero hitbox overlap while Stage Lock toast alert is active!
    let _ = update(&mut model, UiMsg::NavScreen(ScreenId::Utility));
    let util_plan = render_plan(&model);
    assert_plan_geometry_and_safety(&util_plan, "wf17_utility_entry");

    let midi_tab_pt = find_target_center(&util_plan, UiMsg::SelectUtilityTab(UtilityTab::MidiSync))
        .ok_or_else(|| "missing MidiSync tab in Utility".to_owned())?;
    let _ = update(&mut model, UiMsg::TouchDown(midi_tab_pt));
    assert_eq!(model.utility_tab(), UtilityTab::MidiSync);

    model.dispatch(Command::UpdateProDjLinkTelemetry {
        peer_count: 2,
        master_bpm_x100: 12_800,
        beat_phase: 1,
    });

    let midi_plan = render_plan(&model);
    assert_plan_geometry_and_safety(&midi_plan, "wf17_utility_midisync_initial");
    assert!(plan_has_text(
        &midi_plan,
        "PRO DJ LINK · PEERS: 2 · MASTER BPM: 128.0 · BEAT 2"
    ));

    // Toggle ProDjLinkConfig controls (LINK, SYNC GUARD, STAGE LOCK) via real touch hits.
    let link_pt = find_target_center(&midi_plan, UiMsg::SetProDjLinkEnabled(true))
        .ok_or_else(|| "missing LINK toggle in Utility::MidiSync".to_owned())?;
    let fx_link = update(&mut model, UiMsg::TouchDown(link_pt));
    assert!(fx_link.save_config);
    assert!(model.pro_dj_link().enabled);
    assert_plan_geometry_and_safety(&render_plan(&model), "wf17_midisync_link_on");

    let next_sync_guard = !model.pro_dj_link().sync_guard;
    let sync_pt = find_target_center(&render_plan(&model), UiMsg::SetSyncGuard(next_sync_guard))
        .ok_or_else(|| "missing SYNC GUARD toggle in Utility::MidiSync".to_owned())?;
    let fx_sync = update(&mut model, UiMsg::TouchDown(sync_pt));
    assert!(fx_sync.save_config);
    assert_eq!(model.pro_dj_link().sync_guard, next_sync_guard);
    assert_plan_geometry_and_safety(&render_plan(&model), "wf17_midisync_sync_guard");

    let stage_pt = find_target_center(&render_plan(&model), UiMsg::SetStageLock(true))
        .ok_or_else(|| "missing STAGE LOCK toggle in Utility::MidiSync".to_owned())?;
    let fx_stage = update(&mut model, UiMsg::TouchDown(stage_pt));
    assert!(fx_stage.save_config);
    assert!(model.pro_dj_link().stage_lock);

    // Trigger Stage Lock toast alert and verify zero hitbox overlap on Utility::MidiSync with active toast!
    assert_eq!(
        model.try_dispatch(Command::ResetProject),
        Err(ModelError::StageLockActive)
    );
    assert!(model
        .toast()
        .is_some_and(|t| t.contains("STAGE LOCK ACTIVE")));
    let stage_toast_plan = render_plan(&model);
    assert_plan_geometry_and_safety(&stage_toast_plan, "wf17_midisync_stage_lock_toast");
    assert!(plan_has_text(&stage_toast_plan, "STAGE LOCK ACTIVE"));
    assert!(plan_has_text(
        &stage_toast_plan,
        "STAGE LOCK ARMED: DESTRUCTIVE PROJECT LOADS BLOCKED"
    ));

    // Toggle all 6 MidiConfig controls (DIN IN/OUT, USB-B IN/OUT, CLOCK TX/RX) via real touch hits.
    let midi_before = *model.midi();
    let midi_toggles: [(&str, UiMsg); 6] = [
        ("DIN IN", UiMsg::SetMidiDinIn(!midi_before.din_in)),
        ("DIN OUT", UiMsg::SetMidiDinOut(!midi_before.din_out)),
        ("USB-B IN", UiMsg::SetMidiUsbBIn(!midi_before.usb_b_in)),
        ("USB-B OUT", UiMsg::SetMidiUsbBOut(!midi_before.usb_b_out)),
        ("CLOCK TX", UiMsg::SetMidiClockTx(!midi_before.clock_tx)),
        ("CLOCK RX", UiMsg::SetMidiClockRx(!midi_before.clock_rx)),
    ];
    for (name, msg) in midi_toggles {
        let cur_plan = render_plan(&model);
        let pt = find_target_center(&cur_plan, msg)
            .ok_or_else(|| format!("missing {name} toggle in Utility::MidiSync"))?;
        let fx = update(&mut model, UiMsg::TouchDown(pt));
        assert!(fx.save_config, "{name} toggle must request save_config");
        assert_plan_geometry_and_safety(&render_plan(&model), "wf17_midisync_midi_toggle");
    }

    assert_eq!(model.midi().din_in, !midi_before.din_in);
    assert_eq!(model.midi().din_out, !midi_before.din_out);
    assert_eq!(model.midi().usb_b_in, !midi_before.usb_b_in);
    assert_eq!(model.midi().usb_b_out, !midi_before.usb_b_out);
    assert_eq!(model.midi().clock_tx, !midi_before.clock_tx);
    assert_eq!(model.midi().clock_rx, !midi_before.clock_rx);

    Ok(())
}
