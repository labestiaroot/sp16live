//! Milestone M1 Forensic QA Suite for `sp16-ui` (`WF-04..WF-11`).
//!
//! Strictly executable, zero-mock, zero-unwrap/expect/panic verification of:
//! - Real `AppModel` + `sp16_ui::update` + `InputRouter` (`UiMsg::Surface(...)`) + `view_with_telemetry`
//! - Native `800 x 480` (`52 + 364 + 64`) chrome band containment across EVERY screen, sub-mode, and modal
//! - Interactive touch hitbox minimum size (`w >= 44 && h >= 40`) & zero pairwise overlap per Z-layer
//! - Typography (`>= 13 px`) & LED safety (`RGB <= 74`, `dimmer 1..=4`)
//! - Exact `FxSlotTarget` binding (`slot = 1` for `FX2`, never overwriting `FX1`)
//! - Live kit-build `SampleBrowser` persistence across Pads 1..16, Rack switches, and Load

use sp16_core::{
    modifier, ControlId, GestureTrigger, InputRouter, PadMode, RackId, ScreenId, SurfaceAction,
    TouchPoint, TrackId, SPI_DIMMER_MAX, SPI_DIMMER_MIN, SPI_LED_RGB_MAX,
};
use sp16_model::{
    AppModel, BrowserEntry, Command, FxCategoryChip, FxDescriptorId, FxPickerTab, FxSlotTarget,
    MixerLevel, OutputRoute, PatternLaunchScope, UtilityTab,
};
use sp16_ui::{
    update, view_with_telemetry, DrawCmd, RectI16, RenderPlan, TelemetrySnapshot, TrackChainNode,
    UiMsg, BODY_H, FOOTER_H, HEADER_H, MIN_FONT_PX, MIN_TOUCH_H, MIN_TOUCH_W, SCREEN_H, SCREEN_W,
};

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

    // Check every hitbox >= 44x40 and strictly inside 800x480.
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

    // Check typography >= 13 px and inside 800x480.
    for cmd in &plan.commands {
        if let DrawCmd::TextLabel { size, rect, .. } = cmd {
            assert!(
                size.px() >= MIN_FONT_PX,
                "{label}: sub-13px text detected ({} px)",
                size.px()
            );
            assert_eq!(rect.clamp_to_screen(), *rect);
        }
    }

    // Check LED RGB clamp <= 74 and dimmer 1..=4.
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

    // Separate interactive targets by chrome band + modal scrim Z-layer and assert ZERO overlap!
    let scrim = RectI16::FULL_SCREEN;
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
                r.y >= (HEADER_H + BODY_H) as i16 && r.bottom() <= SCREEN_H as i32,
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

fn find_target_center(plan: &RenderPlan, expected: UiMsg) -> Option<TouchPoint> {
    plan.hit_targets.iter().rev().find_map(|t| {
        if t.action == expected && t.rect != RectI16::FULL_SCREEN {
            let cx = (t.rect.x + (t.rect.w as i16) / 2) as u16;
            let cy = (t.rect.y + (t.rect.h as i16) / 2) as u16;
            Some(TouchPoint::new_clamped(cx, cy))
        } else {
            None
        }
    })
}

#[test]
fn m1_all_screens_submodes_and_modals_pass_geometry_chrome_and_zero_overlap() {
    let mut model = AppModel::new();
    model.dispatch(Command::SetBrowserEntries(vec![
        BrowserEntry::sample("bd_909.wav", "BD_909.WAV", 320, 44_100, 2),
        BrowserEntry::sample("sd_808.wav", "SD_808.WAV", 280, 44_100, 2),
        BrowserEntry::sample("ch_hat.wav", "CH_HAT.WAV", 110, 44_100, 1),
    ]));
    model.dispatch(Command::TogglePlay);

    let check = |m: &AppModel, label: &str| {
        let snap = m.snapshot();
        let tel = TelemetrySnapshot::from_snapshot(&snap);
        let plan = view_with_telemetry(&snap, &tel);
        assert_plan_geometry_and_safety(&plan, label);
    };

    // Home: Tracks, Racks, Arm Mute Latch
    check(&model, "home_tracks");
    let _ = update(&mut model, UiMsg::SetRackLayerView(true));
    check(&model, "home_racks");
    let _ = update(&mut model, UiMsg::ToggleArmMuteLatch);
    check(&model, "home_arm_mute");
    let _ = update(&mut model, UiMsg::ArmMuteCancel);
    let _ = update(&mut model, UiMsg::SetRackLayerView(false));

    // TrackView: all 6 signal-chain nodes + FxPickerSheet modal
    let _ = update(&mut model, UiMsg::NavScreen(ScreenId::TrackView));
    for node in TrackChainNode::ALL {
        let _ = update(&mut model, UiMsg::SelectTrackChainNode(node));
        check(&model, "track_view_node");
    }
    let _ = update(&mut model, UiMsg::SelectTrackFxSlot(1));
    let _ = update(&mut model, UiMsg::SelectorPush);
    assert!(model.fx_picker().open);
    check(&model, "track_view_fx_picker_modal");
    let _ = update(&mut model, UiMsg::CloseFxPicker);

    // Mixer: Racks1To16, RackTracks, ArmMute
    let _ = update(&mut model, UiMsg::NavScreen(ScreenId::Mixer));
    let _ = update(&mut model, UiMsg::SetMixerLevel(MixerLevel::Racks1To16));
    check(&model, "mixer_racks");
    let _ = update(
        &mut model,
        UiMsg::SetMixerLevel(MixerLevel::RackTracks(RackId::from_const(2))),
    );
    check(&model, "mixer_rack_tracks");
    let _ = update(&mut model, UiMsg::ToggleArmMuteLatch);
    check(&model, "mixer_arm_mute");
    let _ = update(&mut model, UiMsg::ArmMuteCancel);

    // FxBuses + FxPickerSheet on SendA and Master
    let _ = update(&mut model, UiMsg::NavScreen(ScreenId::FxBuses));
    check(&model, "fx_buses");
    let _ = update(
        &mut model,
        UiMsg::OpenFxPicker(FxSlotTarget::SendA { slot: 0 }),
    );
    check(&model, "fx_buses_send_a_picker");
    let _ = update(&mut model, UiMsg::CloseFxPicker);
    let _ = update(
        &mut model,
        UiMsg::OpenFxPicker(FxSlotTarget::Master { slot: 2 }),
    );
    check(&model, "fx_buses_master_picker");
    let _ = update(&mut model, UiMsg::CloseFxPicker);

    // Sequencer: normal, Polymeter amber banner, Pattern Scope hold banner
    let _ = update(&mut model, UiMsg::NavScreen(ScreenId::Sequencer));
    check(&model, "sequencer_normal");
    let _ = update(&mut model, UiMsg::TogglePolymeterBanner);
    check(&model, "sequencer_polymeter");
    let _ = update(&mut model, UiMsg::TogglePolymeterBanner);
    let _ = update(&mut model, UiMsg::SetPatternHold(true));
    check(&model, "sequencer_pattern_scope");
    let _ = update(&mut model, UiMsg::SetPatternHold(false));

    // SampleBrowser, Arranger, Sampling, Utility (all 7 tabs), PowerSheet, TouchCal
    let _ = update(&mut model, UiMsg::OpenSampleBrowser);
    check(&model, "sample_browser");
    let _ = update(&mut model, UiMsg::NavScreen(ScreenId::Arranger));
    check(&model, "arranger");
    let _ = update(&mut model, UiMsg::NavScreen(ScreenId::Sampling));
    check(&model, "sampling");
    let _ = update(&mut model, UiMsg::NavScreen(ScreenId::Utility));
    for tab in UtilityTab::ALL {
        let _ = update(&mut model, UiMsg::SelectUtilityTab(tab));
        check(&model, "utility_tab");
    }
    let _ = update(&mut model, UiMsg::OpenPowerSheet);
    check(&model, "power_sheet");
    let _ = update(&mut model, UiMsg::PowerCancel);
    let _ = update(&mut model, UiMsg::StartTouchCal);
    check(&model, "touch_cal");
    let _ = update(&mut model, UiMsg::AbortTouchCal);
}

#[test]
fn m1_wf04_wf06_live_kit_build_sample_browser_persists_across_pads_and_racks() -> Result<(), String>
{
    let mut model = AppModel::new();
    model.dispatch(Command::SetBrowserEntries(vec![
        BrowserEntry::sample("drums/kick.wav", "KICK.WAV", 300, 44_100, 2),
        BrowserEntry::sample("drums/snare.wav", "SNARE.WAV", 250, 44_100, 2),
        BrowserEntry::sample("drums/hat.wav", "HAT.WAV", 120, 44_100, 1),
    ]));

    // Start on TrackView (R02·T01) and open SampleBrowser while transport plays (WF-04 + WF-06).
    let _ = update(&mut model, UiMsg::TogglePlay);
    let _ = update(&mut model, UiMsg::SelectMiniRack(RackId::from_const(1)));
    let _ = update(&mut model, UiMsg::NavScreen(ScreenId::TrackView));
    let _ = update(&mut model, UiMsg::OpenSampleBrowser);
    assert_eq!(model.active_screen(), ScreenId::SampleBrowser);

    // Load 3 samples onto Pad 1, Pad 2, Pad 3 of Rack 2, then switch to Rack 4 Pad 5 via SurfaceAction.
    for (pad_idx, cursor) in [(0u8, 0usize), (1u8, 1usize), (2u8, 2usize)] {
        let _ = update(
            &mut model,
            UiMsg::Surface(SurfaceAction::TriggerPad {
                index: pad_idx,
                velocity: 112,
            }),
        );
        assert_eq!(model.active_screen(), ScreenId::SampleBrowser);
        let _ = update(&mut model, UiMsg::SelectBrowserCursor(cursor));

        let snap = model.snapshot();
        let tel = TelemetrySnapshot::from_snapshot(&snap);
        let plan = view_with_telemetry(&snap, &tel);
        assert_plan_geometry_and_safety(&plan, "wf06_browser_loop");
        let load_pt = find_target_center(&plan, UiMsg::BrowserLoadSelected)
            .ok_or_else(|| "missing LOAD button in SampleBrowser".to_owned())?;
        let _ = update(&mut model, UiMsg::TouchDown(load_pt));
        assert_eq!(model.active_screen(), ScreenId::SampleBrowser);
    }

    // Switch Rack to R04 while staying inside SampleBrowser and load Pad 5 (T05).
    let _ = update(
        &mut model,
        UiMsg::Surface(SurfaceAction::SetRack {
            rack: RackId::from_const(3),
        }),
    );
    let _ = update(
        &mut model,
        UiMsg::Surface(SurfaceAction::TriggerPad {
            index: 4,
            velocity: 100,
        }),
    );
    assert_eq!(model.active_screen(), ScreenId::SampleBrowser);
    let snap = model.snapshot();
    let plan = view_with_telemetry(&snap, &TelemetrySnapshot::from_snapshot(&snap));
    assert!(plan_has_text(&plan, "TARGET: R04 · T05"));
    let _ = update(&mut model, UiMsg::SelectBrowserCursor(0));
    let _ = update(&mut model, UiMsg::BrowserLoadSelected);
    assert_eq!(model.active_screen(), ScreenId::SampleBrowser);

    assert_eq!(
        model
            .track(RackId::from_const(1), TrackId::from_const(0))
            .sample_id
            .as_deref(),
        Some("drums/kick.wav")
    );
    assert_eq!(
        model
            .track(RackId::from_const(1), TrackId::from_const(1))
            .sample_id
            .as_deref(),
        Some("drums/snare.wav")
    );
    assert_eq!(
        model
            .track(RackId::from_const(1), TrackId::from_const(2))
            .sample_id
            .as_deref(),
        Some("drums/hat.wav")
    );
    assert_eq!(
        model
            .track(RackId::from_const(3), TrackId::from_const(4))
            .sample_id
            .as_deref(),
        Some("drums/kick.wav")
    );
    Ok(())
}

#[test]
fn m1_wf07_wf08_wf09_fx2_picker_emits_exact_slot1_never_overwrites_fx1() -> Result<(), String> {
    let mut model = AppModel::new();
    let r1 = RackId::from_const(1);
    let t3 = TrackId::from_const(3);

    // Pre-load FX1 (slot 0) with STOCK_FILTER so we prove FX2 never overwrites FX1.
    model.dispatch(Command::SelectRack(r1));
    model.dispatch(Command::SelectTrack(t3));
    model.dispatch(Command::AssignFxSlot {
        target: FxSlotTarget::Track {
            rack: r1,
            track: t3,
            slot: 0,
        },
        descriptor: FxDescriptorId::STOCK_FILTER,
    });
    let _ = update(&mut model, UiMsg::NavScreen(ScreenId::TrackView));

    // Focus FX2 (slot = 1) via Selector stepping: SRC -> ADSR -> LFO -> FX1 -> FX2.
    for _ in 0..4 {
        let _ = update(&mut model, UiMsg::SelectorStep(1));
    }
    assert_eq!(model.track(r1, t3).selected_fx_slot, 1);

    // Press SelectorPush -> opens FxPickerSheet strictly bound to FxSlotTarget { rack: r1, track: t3, slot: 1 }!
    let _ = update(&mut model, UiMsg::SelectorPush);
    assert!(model.fx_picker().open);
    let expected_target = FxSlotTarget::Track {
        rack: r1,
        track: t3,
        slot: 1,
    };
    assert_eq!(model.fx_picker().target, expected_target);

    let snap = model.snapshot();
    let picker_plan = view_with_telemetry(&snap, &TelemetrySnapshot::from_snapshot(&snap));
    assert_plan_geometry_and_safety(&picker_plan, "wf09_fx2_picker");
    assert!(plan_has_text(&picker_plan, "R02·T04·FX2"));

    // Filter STOCK + DELAY and tap [ASSIGN] -> populates FX2 only; FX1 remains STOCK_FILTER!
    let _ = update(&mut model, UiMsg::SetFxPickerTab(FxPickerTab::Stock));
    let _ = update(
        &mut model,
        UiMsg::SetFxPickerCategory(FxCategoryChip::Delay),
    );
    let filtered_snap = model.snapshot();
    let filtered_plan = view_with_telemetry(
        &filtered_snap,
        &TelemetrySnapshot::from_snapshot(&filtered_snap),
    );
    let assign_pt = find_target_center(&filtered_plan, UiMsg::AssignSelectedFxFromPicker)
        .ok_or_else(|| "missing ASSIGN button on FxPickerSheet".to_owned())?;
    let _ = update(&mut model, UiMsg::TouchDown(assign_pt));

    assert!(!model.fx_picker().open);
    assert_eq!(
        model.track(r1, t3).fx_slots[0].descriptor,
        Some(FxDescriptorId::STOCK_FILTER)
    );
    assert_eq!(
        model.track(r1, t3).fx_slots[1].descriptor,
        Some(FxDescriptorId::STOCK_DELAY)
    );
    assert_eq!(model.track(r1, t3).fx_slots[2].descriptor, None);

    // Swap FX1 <-> FX2 via TrackView touch button and verify swap.
    let trk_snap = model.snapshot();
    let trk_plan = view_with_telemetry(&trk_snap, &TelemetrySnapshot::from_snapshot(&trk_snap));
    assert_plan_geometry_and_safety(&trk_plan, "wf08_track_view_post_assign");
    let swap_pt = find_target_center(
        &trk_plan,
        UiMsg::SwapTrackFxSlots {
            slot_a: 0,
            slot_b: 1,
        },
    )
    .ok_or_else(|| "missing SWAP button on TrackView".to_owned())?;
    let _ = update(&mut model, UiMsg::TouchDown(swap_pt));
    assert_eq!(
        model.track(r1, t3).fx_slots[0].descriptor,
        Some(FxDescriptorId::STOCK_DELAY)
    );
    assert_eq!(
        model.track(r1, t3).fx_slots[1].descriptor,
        Some(FxDescriptorId::STOCK_FILTER)
    );
    Ok(())
}

#[test]
fn m1_wf05_wf10_wf11_mixer_polymeter_pattern_scope_and_arm_mute_via_router() -> Result<(), String> {
    let mut model = AppModel::new();
    let router = InputRouter::new();

    // WF-05: 2-level Mixer navigation, output route cycling, and muted zero-cost telemetry display.
    let _ = update(&mut model, UiMsg::NavScreen(ScreenId::Mixer));
    let r0 = RackId::from_const(0);
    let r2 = RackId::from_const(2);
    let t0 = TrackId::from_const(0);
    let _ = update(&mut model, UiMsg::SetMixerLevel(MixerLevel::RackTracks(r0)));
    let _ = update(&mut model, UiMsg::CycleTrackOutputRoute(t0));
    assert_eq!(model.track(r0, t0).output_route, OutputRoute::Out12);

    // WF-10: SHIFT + PATTERN via real InputRouter -> Polymeter mode; set T01 length = 12.
    let poly_action = router
        .resolve(
            ControlId::PatternBtn,
            GestureTrigger::Tap,
            modifier::SHIFT,
            PadMode::TrackTrigger,
        )
        .ok_or_else(|| "InputRouter failed to resolve SHIFT + PATTERN".to_owned())?;
    let _ = update(&mut model, UiMsg::Surface(poly_action));
    assert_eq!(model.active_screen(), ScreenId::Sequencer);

    let poly_snap = model.snapshot();
    let poly_plan = view_with_telemetry(&poly_snap, &TelemetrySnapshot::from_snapshot(&poly_snap));
    assert_plan_geometry_and_safety(&poly_plan, "wf10_polymeter_banner");
    assert!(plan_has_text(&poly_plan, "POLYMETER"));
    let len12_pt = find_target_center(&poly_plan, UiMsg::SetTrackPatternLength(12))
        .ok_or_else(|| "missing step 12 polymeter tile".to_owned())?;
    let _ = update(&mut model, UiMsg::TouchDown(len12_pt));
    assert_eq!(model.track(r0, t0).pattern_length, 12);

    // Pattern Scope hold -> RACK scope -> Queue Pattern 4 on R01 only.
    let _ = update(&mut model, UiMsg::SetPatternHold(true));
    let _ = update(
        &mut model,
        UiMsg::SetPatternLaunchScope(PatternLaunchScope::Rack),
    );
    let _ = update(&mut model, UiMsg::QueuePattern(3));
    assert_eq!(model.rack(r0).queued_pattern, Some(3));
    assert_eq!(model.rack(r2).queued_pattern, None);
    let _ = update(&mut model, UiMsg::SetPatternHold(false));

    // WF-11: SHIFT + MUTE via real InputRouter -> Arm Mute Latch -> stage R03 -> verify zero
    // premature mute -> commit atomically -> verify zero-cost telemetry badge!
    let latch_action = router
        .resolve(
            ControlId::MuteBtn,
            GestureTrigger::Tap,
            modifier::SHIFT,
            PadMode::TrackTrigger,
        )
        .ok_or_else(|| "InputRouter failed to resolve SHIFT + MUTE".to_owned())?;
    let _ = update(&mut model, UiMsg::Surface(latch_action));
    assert!(model.arm_mute_latch().armed);

    let _ = update(&mut model, UiMsg::ToggleRackMute(r2));
    assert!(!model.rack(r2).mute); // Staged only!
    assert!(model.arm_mute_latch().is_rack_staged(r2));

    let _ = update(&mut model, UiMsg::ArmMuteCommit);
    assert!(!model.arm_mute_latch().armed);
    assert!(model.rack(r2).mute);

    let _ = update(&mut model, UiMsg::TogglePlay);
    let final_snap = model.snapshot();
    let final_tel = TelemetrySnapshot::from_snapshot(&final_snap);
    assert!(final_tel.is_rack_zero_cost(2));
    assert_eq!(final_tel.rack_vu[2], 0);
    let final_plan = view_with_telemetry(&final_snap, &final_tel);
    assert_plan_geometry_and_safety(&final_plan, "wf11_post_commit");
    Ok(())
}
