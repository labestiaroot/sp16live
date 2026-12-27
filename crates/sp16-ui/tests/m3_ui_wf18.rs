//! Milestone M3 Forensic QA Suite for `sp16-ui` (`WF-18`).
//!
//! Strictly executable, zero-mock, zero-unwrap/expect/panic verification of:
//! - Real `AppModel` + `sp16_ui::update` + `sp16_core::InputRouter` + `sp16_ui::view_with_telemetry`
//! - `WF-18` Storage & USB (`Utility::StorageUsb`):
//!   - Full `StorageLease` lifecycle via real touch hits (`[ENTER USB]` -> `[ADVANCE]` through all
//!     phases -> `[RETURN LIVE]`) and physical `ControlId::UsbStopBtn` via `InputRouter`
//!   - Persistent `NO RAW MMCBLK0` / `NO MNT_DETACH` guard text on every phase (including `FAULTED`)
//!   - `LaunchMode` toggle (`CONCURRENT <-> EXCLUSIVE`)
//!   - `[EXPORT .PRJ]` and `[IMPORT .PRJ]` effects, compatibility report badges, and Stage-Lock
//!     fail-closed blocking of destructive `.prj` and USB lease actions
//!   - Every interactive hitbox satisfies `>= 44x40 px` with zero overlap inside `52+364+64 px`
//! - `WF-18` Prophet-6 Calibration Wizard (`Utility::SystemPower`):
//!   - Tap `[RUN PING CAL]` with valid inverted correlation (`-0.98`, lag `36`), asserting
//!     `P6 CAL: PASS`, `LAG: 36 SMP`, `CORR: -0.98`, `180 DEG INV: OK`, and `PIN 133: 0 (LOCKED)`
//!   - Invalid positive correlation (`0.95`, lag `40`) and non-finite/zero correlations fail closed
//!     (`NO abs()`, `RED-01`) into `P6 CAL: UNCAL` / `180 DEG INV: FAULT` while keeping
//!     `PIN 133: 0 (LOCKED)` (`ERR-11`) and zero hitbox overlap.

use sp16_core::{
    modifier, ControlId, GestureTrigger, InputRouter, ScreenId, SurfaceAction, TouchPoint,
    SPI_DIMMER_MAX, SPI_DIMMER_MIN, SPI_LED_RGB_MAX,
};
use sp16_model::{
    AppModel, LaunchMode, ModelError, StorageLeasePhase, UtilityTab, DEFAULT_PROPHET6_LAG_SAMPLES,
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
        DrawCmd::TextLabel { text, .. } | DrawCmd::StyledText { text, .. } => text.contains(needle),
        _ => false,
    })
}

fn assert_no_hex_strings(plan: &RenderPlan, label: &str) {
    for cmd in &plan.commands {
        if let DrawCmd::TextLabel { text, .. } | DrawCmd::StyledText { text, .. } = cmd {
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

fn navigate_to_utility_via_router(
    model: &mut AppModel,
    router: &InputRouter,
) -> Result<RenderPlan, String> {
    let open_util = router
        .resolve(
            ControlId::HomeBtn,
            GestureTrigger::Tap,
            modifier::SHIFT,
            model.focus().pad_mode,
        )
        .ok_or_else(|| "InputRouter failed to resolve SHIFT + HOME".to_owned())?;
    assert_eq!(open_util, SurfaceAction::OpenScreen(ScreenId::Utility));
    let _ = update(model, UiMsg::Surface(open_util));
    assert_eq!(model.active_screen(), ScreenId::Utility);

    let plan = render_plan(model);
    assert_plan_geometry_and_safety(&plan, "wf18_utility_entry");
    Ok(plan)
}

fn assert_storage_guard_badges(plan: &RenderPlan, label: &str) {
    assert!(
        plan_has_text(plan, "NO RAW MMCBLK0"),
        "{label}: missing NO RAW MMCBLK0 safety guard badge"
    );
    assert!(
        plan_has_text(plan, "NO MNT_DETACH"),
        "{label}: missing NO MNT_DETACH safety guard badge"
    );
    assert!(
        plan_has_text(plan, "FAT32 B.COMMIT WAL"),
        "{label}: missing FAT32 B.COMMIT WAL safety guard badge"
    );
    assert_no_hex_strings(plan, label);
}

#[test]
fn m3_wf18_storage_usb_lease_lifecycle_and_safety_badges() -> Result<(), String> {
    let mut model = AppModel::new();
    let router = InputRouter::new();

    // 1. Navigate to Utility via real InputRouter (SHIFT + HOME), then tap Storage & USB rail tab.
    let util_plan = navigate_to_utility_via_router(&mut model, &router)?;
    let storage_tab_pt =
        find_target_center(&util_plan, UiMsg::SelectUtilityTab(UtilityTab::StorageUsb))
            .ok_or_else(|| "missing StorageUsb rail tab in Utility".to_owned())?;
    let _ = update(&mut model, UiMsg::TouchDown(storage_tab_pt));
    assert_eq!(model.utility_tab(), UtilityTab::StorageUsb);
    assert_eq!(
        model.storage_lease().phase(),
        StorageLeasePhase::LiveMounted
    );

    let live_plan = render_plan(&model);
    assert_plan_geometry_and_safety(&live_plan, "wf18_storage_live_initial");
    assert_storage_guard_badges(&live_plan, "wf18_storage_live_initial");
    assert!(plan_has_text(&live_plan, "USB STOP LEASE: LIVE MOUNTED"));
    assert!(plan_has_text(&live_plan, "LAUNCH: CONCURRENT"));

    // 2. Walk full StorageLease lifecycle via real touch hits:
    //    [ENTER USB] -> [ADVANCE] (Synced -> Unmounted -> UsbExported -> Reclaiming) -> [RETURN LIVE].
    let enter_usb_pt = find_target_center(&live_plan, UiMsg::StorageLeaseBegin)
        .ok_or_else(|| "missing [ENTER USB] hitbox in Utility::StorageUsb".to_owned())?;
    let _ = update(&mut model, UiMsg::TouchDown(enter_usb_pt));
    assert_eq!(model.storage_lease().phase(), StorageLeasePhase::Quiescing);

    let quiesce_plan = render_plan(&model);
    assert_plan_geometry_and_safety(&quiesce_plan, "wf18_storage_quiescing");
    assert_storage_guard_badges(&quiesce_plan, "wf18_storage_quiescing");
    assert!(plan_has_text(&quiesce_plan, "USB STOP LEASE: QUIESCING"));

    let advance_stages = [
        (
            StorageLeasePhase::Synced,
            "USB STOP LEASE: SYNCED",
            "wf18_storage_synced",
        ),
        (
            StorageLeasePhase::Unmounted,
            "USB STOP LEASE: UNMOUNTED",
            "wf18_storage_unmounted",
        ),
        (
            StorageLeasePhase::UsbExported,
            "USB STOP LEASE: USB EXPORTED",
            "wf18_storage_usb_exported",
        ),
        (
            StorageLeasePhase::Reclaiming,
            "USB STOP LEASE: RECLAIMING",
            "wf18_storage_reclaiming",
        ),
    ];

    let mut current_plan = quiesce_plan;
    for (expected_phase, expected_badge, label) in advance_stages {
        let adv_pt = find_target_center(&current_plan, UiMsg::StorageLeaseAdvance)
            .ok_or_else(|| format!("missing [ADVANCE] hitbox at {label}"))?;
        let _ = update(&mut model, UiMsg::TouchDown(adv_pt));
        assert_eq!(model.storage_lease().phase(), expected_phase);

        let next_plan = render_plan(&model);
        assert_plan_geometry_and_safety(&next_plan, label);
        assert_storage_guard_badges(&next_plan, label);
        assert!(
            plan_has_text(&next_plan, expected_badge),
            "{label}: missing expected phase badge {expected_badge:?}"
        );
        current_plan = next_plan;
    }

    let return_live_pt = find_target_center(&current_plan, UiMsg::StorageLeaseReturnLive)
        .ok_or_else(|| "missing [RETURN LIVE] hitbox in Utility::StorageUsb".to_owned())?;
    let _ = update(&mut model, UiMsg::TouchDown(return_live_pt));
    assert_eq!(
        model.storage_lease().phase(),
        StorageLeasePhase::LiveMounted
    );

    let back_live_plan = render_plan(&model);
    assert_plan_geometry_and_safety(&back_live_plan, "wf18_storage_returned_live");
    assert_storage_guard_badges(&back_live_plan, "wf18_storage_returned_live");
    assert!(plan_has_text(
        &back_live_plan,
        "USB STOP LEASE: LIVE MOUNTED"
    ));

    // 3. Also verify physical USB STOP button through InputRouter -> UsbSafeEject -> UsbExported ->
    //    direct [RETURN LIVE] touch hit back to LiveMounted, plus FAULTED guard rendering.
    let usb_stop_action = router
        .resolve(
            ControlId::UsbStopBtn,
            GestureTrigger::Tap,
            modifier::NONE,
            model.focus().pad_mode,
        )
        .ok_or_else(|| "InputRouter failed to resolve ControlId::UsbStopBtn".to_owned())?;
    assert_eq!(usb_stop_action, SurfaceAction::UsbSafeEject);
    let _ = update(&mut model, UiMsg::Surface(usb_stop_action));
    assert_eq!(model.storage_lease().phase(), StorageLeasePhase::Quiescing);

    for expected_phase in [
        StorageLeasePhase::Synced,
        StorageLeasePhase::Unmounted,
        StorageLeasePhase::UsbExported,
    ] {
        let p = render_plan(&model);
        let adv_pt = find_target_center(&p, UiMsg::StorageLeaseAdvance)
            .ok_or_else(|| "missing [ADVANCE] hitbox during UsbStopBtn cycle".to_owned())?;
        let _ = update(&mut model, UiMsg::TouchDown(adv_pt));
        assert_eq!(model.storage_lease().phase(), expected_phase);
    }

    let exported_plan = render_plan(&model);
    assert_plan_geometry_and_safety(&exported_plan, "wf18_storage_direct_return_from_exported");
    assert_storage_guard_badges(&exported_plan, "wf18_storage_direct_return_from_exported");
    let direct_return_pt = find_target_center(&exported_plan, UiMsg::StorageLeaseReturnLive)
        .ok_or_else(|| "missing [RETURN LIVE] hitbox from UsbExported".to_owned())?;
    let _ = update(&mut model, UiMsg::TouchDown(direct_return_pt));
    assert_eq!(
        model.storage_lease().phase(),
        StorageLeasePhase::LiveMounted
    );

    let mut fault_snap = model.snapshot();
    fault_snap.storage_lease.fail_closed("io error on remount");
    assert_eq!(fault_snap.storage_lease.phase(), StorageLeasePhase::Faulted);
    let fault_tel = TelemetrySnapshot::from_snapshot(&fault_snap);
    let fault_plan = view_with_telemetry(&fault_snap, &fault_tel);
    assert_plan_geometry_and_safety(&fault_plan, "wf18_storage_faulted");
    assert_storage_guard_badges(&fault_plan, "wf18_storage_faulted");
    assert!(plan_has_text(&fault_plan, "USB STOP LEASE: FAULTED"));

    // 4. Toggle LaunchMode (CONCURRENT <-> EXCLUSIVE) via real touch hits.
    assert_eq!(model.launch_mode(), LaunchMode::Concurrent);
    let pre_toggle_plan = render_plan(&model);
    let launch_pt = find_target_center(&pre_toggle_plan, UiMsg::ToggleLaunchMode)
        .ok_or_else(|| "missing [LAUNCH] toggle hitbox in Utility::StorageUsb".to_owned())?;
    let _ = update(&mut model, UiMsg::TouchDown(launch_pt));
    assert_eq!(model.launch_mode(), LaunchMode::Exclusive);

    let excl_plan = render_plan(&model);
    assert_plan_geometry_and_safety(&excl_plan, "wf18_launch_mode_exclusive");
    assert_storage_guard_badges(&excl_plan, "wf18_launch_mode_exclusive");
    assert!(plan_has_text(&excl_plan, "LAUNCH: EXCLUSIVE"));

    let launch_pt_2 = find_target_center(&excl_plan, UiMsg::ToggleLaunchMode)
        .ok_or_else(|| "missing [LAUNCH] toggle hitbox when Exclusive".to_owned())?;
    let _ = update(&mut model, UiMsg::TouchDown(launch_pt_2));
    assert_eq!(model.launch_mode(), LaunchMode::Concurrent);

    let conc_plan = render_plan(&model);
    assert_plan_geometry_and_safety(&conc_plan, "wf18_launch_mode_concurrent");
    assert_storage_guard_badges(&conc_plan, "wf18_launch_mode_concurrent");
    assert!(plan_has_text(&conc_plan, "LAUNCH: CONCURRENT"));

    // 5. Trigger [EXPORT .PRJ] while Concurrent (records Concurrent->Exclusive downgrade warning)
    //    and [IMPORT .PRJ] (forces Exclusive + records lossless import report) via real touch hits.
    let export_pt = find_target_center(&conc_plan, UiMsg::RequestPrjExport)
        .ok_or_else(|| "missing [EXPORT .PRJ] hitbox in Utility::StorageUsb".to_owned())?;
    let fx_export = update(&mut model, UiMsg::TouchDown(export_pt));
    assert!(fx_export.request_prj_export);
    assert!(!fx_export.request_prj_import);
    let exp_report = model
        .last_prj_report()
        .ok_or_else(|| "missing PrjCompatReport after [EXPORT .PRJ]".to_owned())?;
    assert_eq!(exp_report.exported_scenes, 16);
    assert_eq!(exp_report.exported_tracks, 256);
    assert_eq!(exp_report.warnings.len(), 1);
    assert!(!exp_report.is_lossless());

    let after_export_plan = render_plan(&model);
    assert_plan_geometry_and_safety(&after_export_plan, "wf18_after_prj_export");
    assert_storage_guard_badges(&after_export_plan, "wf18_after_prj_export");
    assert!(plan_has_text(
        &after_export_plan,
        "PRJ REPORT: 16 SCENES · 256 TRK · 1 WARN"
    ));

    let import_pt = find_target_center(&after_export_plan, UiMsg::RequestPrjImport)
        .ok_or_else(|| "missing [IMPORT .PRJ] hitbox in Utility::StorageUsb".to_owned())?;
    let fx_import = update(&mut model, UiMsg::TouchDown(import_pt));
    assert!(fx_import.request_prj_import);
    assert!(!fx_import.request_prj_export);
    assert_eq!(model.launch_mode(), LaunchMode::Exclusive);
    let imp_report = model
        .last_prj_report()
        .ok_or_else(|| "missing PrjCompatReport after [IMPORT .PRJ]".to_owned())?;
    assert_eq!(imp_report.exported_scenes, 16);
    assert_eq!(imp_report.exported_tracks, 256);
    assert!(imp_report.is_lossless());

    let after_import_plan = render_plan(&model);
    assert_plan_geometry_and_safety(&after_import_plan, "wf18_after_prj_import");
    assert_storage_guard_badges(&after_import_plan, "wf18_after_prj_import");
    assert!(plan_has_text(&after_import_plan, "LAUNCH: EXCLUSIVE"));
    assert!(plan_has_text(
        &after_import_plan,
        "PRJ REPORT: 16 SCENES · 256 TRK · 0 WARN"
    ));

    // Switch back to Concurrent so Stage-Lock test proves [IMPORT .PRJ] cannot mutate LaunchMode.
    let back_conc_pt = find_target_center(&after_import_plan, UiMsg::ToggleLaunchMode)
        .ok_or_else(|| "missing [LAUNCH] toggle before Stage-Lock check".to_owned())?;
    let _ = update(&mut model, UiMsg::TouchDown(back_conc_pt));
    assert_eq!(model.launch_mode(), LaunchMode::Concurrent);

    // 6. Arm Stage-Lock via real touch hits on Utility::MidiSync, return to Utility::StorageUsb,
    //    and verify Stage-Lock blocks [IMPORT .PRJ], [EXPORT .PRJ], and [ENTER USB] fail-closed.
    let cur_storage_plan = render_plan(&model);
    let midi_tab_pt = find_target_center(
        &cur_storage_plan,
        UiMsg::SelectUtilityTab(UtilityTab::MidiSync),
    )
    .ok_or_else(|| "missing MidiSync rail tab in Utility".to_owned())?;
    let _ = update(&mut model, UiMsg::TouchDown(midi_tab_pt));
    assert_eq!(model.utility_tab(), UtilityTab::MidiSync);

    let midi_plan = render_plan(&model);
    assert_plan_geometry_and_safety(&midi_plan, "wf18_midisync_before_stage_lock");
    let stage_lock_on_pt = find_target_center(&midi_plan, UiMsg::SetStageLock(true))
        .ok_or_else(|| "missing STAGE LOCK toggle on Utility::MidiSync".to_owned())?;
    let fx_lock = update(&mut model, UiMsg::TouchDown(stage_lock_on_pt));
    assert!(fx_lock.save_config);
    assert!(model.pro_dj_link().stage_lock);

    let midi_locked_plan = render_plan(&model);
    let storage_tab_pt_2 = find_target_center(
        &midi_locked_plan,
        UiMsg::SelectUtilityTab(UtilityTab::StorageUsb),
    )
    .ok_or_else(|| "missing StorageUsb rail tab when returning from MidiSync".to_owned())?;
    let _ = update(&mut model, UiMsg::TouchDown(storage_tab_pt_2));
    assert_eq!(model.utility_tab(), UtilityTab::StorageUsb);

    let locked_storage_plan = render_plan(&model);
    assert_plan_geometry_and_safety(&locked_storage_plan, "wf18_storage_under_stage_lock");
    assert_storage_guard_badges(&locked_storage_plan, "wf18_storage_under_stage_lock");

    // Stage-Lock blocks [IMPORT .PRJ]: zero effect, LaunchMode stays Concurrent, StageLockActive error.
    let locked_import_pt = find_target_center(&locked_storage_plan, UiMsg::RequestPrjImport)
        .ok_or_else(|| "missing [IMPORT .PRJ] hitbox under Stage-Lock".to_owned())?;
    let fx_locked_imp = update(&mut model, UiMsg::TouchDown(locked_import_pt));
    assert!(!fx_locked_imp.request_prj_import);
    assert!(!fx_locked_imp.request_prj_export);
    assert_eq!(model.launch_mode(), LaunchMode::Concurrent);
    assert_eq!(model.last_error(), Some(ModelError::StageLockActive));
    assert!(model
        .toast()
        .is_some_and(|t| t.contains("STAGE LOCK ACTIVE")));

    let after_locked_imp_plan = render_plan(&model);
    assert_plan_geometry_and_safety(&after_locked_imp_plan, "wf18_locked_import_toast");
    assert_storage_guard_badges(&after_locked_imp_plan, "wf18_locked_import_toast");
    assert!(plan_has_text(&after_locked_imp_plan, "STAGE LOCK ACTIVE"));

    // Stage-Lock blocks [EXPORT .PRJ]: zero effect, StageLockActive error.
    let locked_export_pt = find_target_center(&after_locked_imp_plan, UiMsg::RequestPrjExport)
        .ok_or_else(|| "missing [EXPORT .PRJ] hitbox under Stage-Lock".to_owned())?;
    let fx_locked_exp = update(&mut model, UiMsg::TouchDown(locked_export_pt));
    assert!(!fx_locked_exp.request_prj_export);
    assert!(!fx_locked_exp.request_prj_import);
    assert_eq!(model.last_error(), Some(ModelError::StageLockActive));

    let after_locked_exp_plan = render_plan(&model);
    assert_plan_geometry_and_safety(&after_locked_exp_plan, "wf18_locked_export_toast");
    assert_storage_guard_badges(&after_locked_exp_plan, "wf18_locked_export_toast");

    // Stage-Lock also blocks [ENTER USB]: lease stays LiveMounted.
    let locked_enter_pt = find_target_center(&after_locked_exp_plan, UiMsg::StorageLeaseBegin)
        .ok_or_else(|| "missing [ENTER USB] hitbox under Stage-Lock".to_owned())?;
    let _ = update(&mut model, UiMsg::TouchDown(locked_enter_pt));
    assert_eq!(
        model.storage_lease().phase(),
        StorageLeasePhase::LiveMounted
    );
    assert_eq!(model.last_error(), Some(ModelError::StageLockActive));

    let after_locked_usb_plan = render_plan(&model);
    assert_plan_geometry_and_safety(&after_locked_usb_plan, "wf18_locked_usb_toast");
    assert_storage_guard_badges(&after_locked_usb_plan, "wf18_locked_usb_toast");
    assert!(plan_has_text(
        &after_locked_usb_plan,
        "USB STOP LEASE: LIVE MOUNTED"
    ));

    Ok(())
}

#[test]
fn m3_wf18_prophet6_calibration_wizard_and_pin133_lock() -> Result<(), String> {
    let mut model = AppModel::new();
    let router = InputRouter::new();

    // 1. Navigate to Utility via real InputRouter (SHIFT + HOME), then tap System / Power rail tab.
    let util_plan = navigate_to_utility_via_router(&mut model, &router)?;
    let sys_tab_pt =
        find_target_center(&util_plan, UiMsg::SelectUtilityTab(UtilityTab::SystemPower))
            .ok_or_else(|| "missing SystemPower rail tab in Utility".to_owned())?;
    let _ = update(&mut model, UiMsg::TouchDown(sys_tab_pt));
    assert_eq!(model.utility_tab(), UtilityTab::SystemPower);

    // Verify READY state before first ping calibration run.
    let ready_plan = render_plan(&model);
    assert_plan_geometry_and_safety(&ready_plan, "wf18_p6_cal_ready");
    assert_no_hex_strings(&ready_plan, "wf18_p6_cal_ready");
    assert!(plan_has_text(&ready_plan, "P6 CAL: READY"));
    assert!(plan_has_text(&ready_plan, "LAG: 36 SMP"));
    assert!(plan_has_text(&ready_plan, "CORR: 0.00"));
    assert!(plan_has_text(&ready_plan, "PIN 133: 0 (LOCKED)"));
    assert!(plan_has_text(&ready_plan, "NO ABS()"));
    assert!(!model.prophet6().calibration.calibrated);
    assert!(model.prophet6().pin133_locked_zero);
    assert_eq!(model.prophet6().calibration.last_run_epoch, 0);

    // 2. Tap [RUN PING CAL] via real touch hit -> emits real host ping-cal effect (NO hardcoded -0.98!),
    //    then host feeds real measured inverted correlation (-0.98, lag 36).
    let run_cal_pt = find_target_center(&ready_plan, UiMsg::RunProphet6PingCal)
        .ok_or_else(|| "missing [RUN PING CAL] hitbox on Utility::SystemPower".to_owned())?;
    let ping_fx = update(&mut model, UiMsg::TouchDown(run_cal_pt));
    assert!(
        ping_fx.request_prophet6_ping_cal,
        "[RUN PING CAL] must dispatch UiEffects::request_prophet6_ping_cal to host"
    );
    let _ = update(
        &mut model,
        UiMsg::RunProphet6Calibration {
            lag_samples: DEFAULT_PROPHET6_LAG_SAMPLES,
            signed_corr: -0.98,
            polarity_ok: true,
        },
    );

    let cal = model.prophet6().calibration;
    assert!(cal.calibrated);
    assert!(cal.inverted_polarity_ok);
    assert_eq!(cal.measured_lag_samples, DEFAULT_PROPHET6_LAG_SAMPLES);
    assert!((cal.signed_correlation - (-0.98)).abs() < 1e-5);
    assert_eq!(cal.last_run_epoch, 1);
    assert!(model.prophet6().pin133_locked_zero);
    assert_eq!(model.toast(), Some("PROPHET-6 CAL OK (36 SMP)"));

    let pass_plan = render_plan(&model);
    assert_plan_geometry_and_safety(&pass_plan, "wf18_p6_cal_pass");
    assert_no_hex_strings(&pass_plan, "wf18_p6_cal_pass");
    assert!(plan_has_text(&pass_plan, "P6 CAL: PASS"));
    assert!(plan_has_text(&pass_plan, "LAG: 36 SMP"));
    assert!(plan_has_text(&pass_plan, "CORR: -0.98"));
    assert!(plan_has_text(&pass_plan, "180 DEG INV: OK"));
    assert!(plan_has_text(&pass_plan, "PIN 133: 0 (LOCKED)"));

    // 3. Invalid positive correlation (NO abs(), RED-01): must fail closed into fault while keeping
    //    PIN 133 locked to 0 (ERR-11) and zero hitbox overlap.
    let _ = update(
        &mut model,
        UiMsg::RunProphet6Calibration {
            lag_samples: 40,
            signed_corr: 0.95,
            polarity_ok: true,
        },
    );
    let fault_cal = model.prophet6().calibration;
    assert!(!fault_cal.calibrated);
    assert!(!fault_cal.inverted_polarity_ok);
    assert_eq!(fault_cal.measured_lag_samples, 40);
    assert!((fault_cal.signed_correlation - 0.95).abs() < 1e-5);
    assert_eq!(fault_cal.last_run_epoch, 2);
    assert!(model.prophet6().pin133_locked_zero);
    assert_eq!(model.toast(), Some("PROPHET-6 CAL POLARITY FAULT"));

    let fault_plan = render_plan(&model);
    assert_plan_geometry_and_safety(&fault_plan, "wf18_p6_cal_positive_corr_fault");
    assert_no_hex_strings(&fault_plan, "wf18_p6_cal_positive_corr_fault");
    assert!(plan_has_text(&fault_plan, "P6 CAL: UNCAL"));
    assert!(plan_has_text(&fault_plan, "LAG: 40 SMP"));
    assert!(plan_has_text(&fault_plan, "CORR: 0.95"));
    assert!(plan_has_text(&fault_plan, "180 DEG INV: FAULT"));
    assert!(plan_has_text(&fault_plan, "PIN 133: 0 (LOCKED)"));

    // 4. Non-finite correlation (NaN) must sanitize cleanly without rendering NaN and remain faulted.
    let _ = update(
        &mut model,
        UiMsg::RunProphet6Calibration {
            lag_samples: 36,
            signed_corr: f32::NAN,
            polarity_ok: true,
        },
    );
    assert!(!model.prophet6().calibration.calibrated);
    assert!(!model.prophet6().calibration.inverted_polarity_ok);
    assert!(model.prophet6().pin133_locked_zero);

    let nan_plan = render_plan(&model);
    assert_plan_geometry_and_safety(&nan_plan, "wf18_p6_cal_nan_fault");
    assert_no_hex_strings(&nan_plan, "wf18_p6_cal_nan_fault");
    assert!(plan_has_text(&nan_plan, "CORR: 0.00"));
    assert!(plan_has_text(&nan_plan, "180 DEG INV: FAULT"));
    assert!(plan_has_text(&nan_plan, "PIN 133: 0 (LOCKED)"));
    assert!(!plan_has_text(&nan_plan, "NaN"));

    // 5. Re-tap [RUN PING CAL] via real touch hit -> dispatches ping request & recovers to PASS.
    let recover_pt = find_target_center(&nan_plan, UiMsg::RunProphet6PingCal)
        .ok_or_else(|| "missing [RUN PING CAL] hitbox after fault".to_owned())?;
    let recover_fx = update(&mut model, UiMsg::TouchDown(recover_pt));
    assert!(recover_fx.request_prophet6_ping_cal);
    let _ = update(
        &mut model,
        UiMsg::RunProphet6Calibration {
            lag_samples: DEFAULT_PROPHET6_LAG_SAMPLES,
            signed_corr: -0.98,
            polarity_ok: true,
        },
    );
    assert!(model.prophet6().calibration.calibrated);
    assert!(model.prophet6().calibration.inverted_polarity_ok);
    assert!(model.prophet6().pin133_locked_zero);

    let recovered_plan = render_plan(&model);
    assert_plan_geometry_and_safety(&recovered_plan, "wf18_p6_cal_recovered_pass");
    assert_no_hex_strings(&recovered_plan, "wf18_p6_cal_recovered_pass");
    assert!(plan_has_text(&recovered_plan, "P6 CAL: PASS"));
    assert!(plan_has_text(&recovered_plan, "LAG: 36 SMP"));
    assert!(plan_has_text(&recovered_plan, "CORR: -0.98"));
    assert!(plan_has_text(&recovered_plan, "180 DEG INV: OK"));
    assert!(plan_has_text(&recovered_plan, "PIN 133: 0 (LOCKED)"));

    Ok(())
}
