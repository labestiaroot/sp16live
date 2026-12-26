#![forbid(unsafe_code)]

//! Pure Elm/TEA `800 x 480` native chrome UI planner & reducer for SP16:LIVE v3.
//!
//! Strictly pure: zero GL/EGL, zero ALSA, zero `std::fs`, zero `std::net`, zero `Instant::now()`.

pub mod msg;
pub mod theme;
pub mod view;

use sp16_core::{LampFrame, ScreenId, TouchPoint};

pub use msg::{update, UiEffects, UiMsg};
pub use view::view;

pub const SCREEN_W: u16 = 800;
pub const SCREEN_H: u16 = 480;
pub const HEADER_H: u16 = 52;
pub const BODY_H: u16 = 364;
pub const FOOTER_H: u16 = 64;
pub const MIN_TOUCH_W: u16 = 44;
pub const MIN_TOUCH_H: u16 = 40;
pub const MIN_FONT_PX: u8 = 13;

const _: () = {
    assert!(
        HEADER_H + BODY_H + FOOTER_H == SCREEN_H,
        "Native 800x480 chrome bands must sum exactly to SCREEN_H"
    );
    assert!(
        MIN_TOUCH_W >= 44 && MIN_TOUCH_H >= 40,
        "Touch target minimum dimensions must be at least 44x40"
    );
    assert!(
        FontSize::Badge.px() >= MIN_FONT_PX
            && FontSize::Body.px() >= MIN_FONT_PX
            && FontSize::Value.px() >= MIN_FONT_PX,
        "All FontSize tiers must be >= 13 px"
    );
};

const fn min_i32(a: i32, b: i32) -> i32 {
    if a < b {
        a
    } else {
        b
    }
}

const fn max_i32(a: i32, b: i32) -> i32 {
    if a > b {
        a
    } else {
        b
    }
}

/// Canonical native typography scale (`PRD §6.1` — zero sub-13 px text app-wide).
#[repr(u8)]
#[derive(Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Debug, Default)]
pub enum FontSize {
    Badge = 13,
    #[default]
    Body = 15,
    Value = 18,
}

impl FontSize {
    #[inline]
    pub const fn px(self) -> u8 {
        self as u8
    }
}

#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub struct RectI16 {
    pub x: i16,
    pub y: i16,
    pub w: u16,
    pub h: u16,
}

impl RectI16 {
    pub const FULL_SCREEN: Self = Self {
        x: 0,
        y: 0,
        w: SCREEN_W,
        h: SCREEN_H,
    };

    #[inline]
    pub const fn new(x: i16, y: i16, w: u16, h: u16) -> Self {
        Self { x, y, w, h }
    }

    #[inline]
    pub const fn is_empty(self) -> bool {
        self.w == 0 || self.h == 0
    }

    #[inline]
    pub const fn right(self) -> i32 {
        (self.x as i32) + (self.w as i32)
    }

    #[inline]
    pub const fn bottom(self) -> i32 {
        (self.y as i32) + (self.h as i32)
    }

    #[inline]
    pub const fn area(self) -> u32 {
        (self.w as u32) * (self.h as u32)
    }

    #[inline]
    pub const fn meets_touch_target(self) -> bool {
        self.w >= MIN_TOUCH_W && self.h >= MIN_TOUCH_H
    }

    #[inline]
    pub const fn contains_xy(self, x: i32, y: i32) -> bool {
        !self.is_empty()
            && x >= (self.x as i32)
            && x < self.right()
            && y >= (self.y as i32)
            && y < self.bottom()
    }

    #[inline]
    pub const fn contains_point(self, pt: TouchPoint) -> bool {
        self.contains_xy(pt.x as i32, pt.y as i32)
    }

    #[inline]
    pub const fn intersects(self, other: Self) -> bool {
        if self.is_empty() || other.is_empty() {
            return false;
        }
        (self.x as i32) < other.right()
            && (other.x as i32) < self.right()
            && (self.y as i32) < other.bottom()
            && (other.y as i32) < self.bottom()
    }

    #[inline]
    pub const fn intersect(self, other: Self) -> Self {
        if !self.intersects(other) {
            return Self::new(0, 0, 0, 0);
        }
        let x0 = max_i32(self.x as i32, other.x as i32);
        let y0 = max_i32(self.y as i32, other.y as i32);
        let x1 = min_i32(self.right(), other.right());
        let y1 = min_i32(self.bottom(), other.bottom());
        if x1 <= x0 || y1 <= y0 {
            return Self::new(0, 0, 0, 0);
        }
        Self {
            x: x0 as i16,
            y: y0 as i16,
            w: (x1 - x0) as u16,
            h: (y1 - y0) as u16,
        }
    }

    #[inline]
    pub const fn union(self, other: Self) -> Self {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return self;
        }
        let x0 = min_i32(self.x as i32, other.x as i32);
        let y0 = min_i32(self.y as i32, other.y as i32);
        let x1 = max_i32(self.right(), other.right());
        let y1 = max_i32(self.bottom(), other.bottom());
        Self {
            x: x0 as i16,
            y: y0 as i16,
            w: (x1 - x0) as u16,
            h: (y1 - y0) as u16,
        }
    }

    #[inline]
    pub const fn clamp_to_screen(self) -> Self {
        if self.is_empty() {
            return Self::new(0, 0, 0, 0);
        }
        let x0 = max_i32(self.x as i32, 0);
        let y0 = max_i32(self.y as i32, 0);
        let x1 = min_i32(self.right(), SCREEN_W as i32);
        let y1 = min_i32(self.bottom(), SCREEN_H as i32);
        if x1 <= x0 || y1 <= y0 {
            return Self::new(0, 0, 0, 0);
        }
        Self {
            x: x0 as i16,
            y: y0 as i16,
            w: (x1 - x0) as u16,
            h: (y1 - y0) as u16,
        }
    }
}

#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub struct ColorRgba8 {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl ColorRgba8 {
    #[inline]
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    #[inline]
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }
}

#[derive(Clone, Eq, PartialEq, Debug)]
pub enum DrawCmd {
    Clear {
        color: ColorRgba8,
    },
    FillRect {
        rect: RectI16,
        color: ColorRgba8,
    },
    StrokeRect {
        rect: RectI16,
        color: ColorRgba8,
        thickness: u8,
    },
    TextLabel {
        rect: RectI16,
        text: String,
        color: ColorRgba8,
        size: FontSize,
    },
    Crosshair {
        cx: i16,
        cy: i16,
        radius: u16,
        color: ColorRgba8,
    },
}

/// Interactive resistive touch target (`w >= 44 && h >= 40`) bound to a deterministic `UiMsg`.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct TouchTarget {
    pub rect: RectI16,
    pub action: UiMsg,
}

#[derive(Clone, Eq, PartialEq, Debug)]
pub struct RenderPlan {
    pub frame_revision: u64,
    pub active_screen: ScreenId,
    pub full_redraw: bool,
    pub dirty_rects: Vec<RectI16>,
    pub commands: Vec<DrawCmd>,
    pub touch_targets: Vec<RectI16>,
    pub hit_targets: Vec<TouchTarget>,
    pub lamp_frame: LampFrame,
}

impl RenderPlan {
    /// Deterministic hit-testing in reverse Z-order (topmost overlay wins).
    pub fn hit_test(&self, pt: TouchPoint) -> Option<UiMsg> {
        self.hit_targets
            .iter()
            .rev()
            .find(|target| target.rect.contains_point(pt))
            .map(|target| target.action)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sp16_core::{
        modifier, ControlId, GestureTrigger, InputRouter, PadMode, RackId, RawTouchSample,
        SPI_DIMMER_MAX, SPI_DIMMER_MIN, SPI_LED_RGB_MAX,
    };
    use sp16_model::{AppModel, Command, ExitRequest, UtilityTab};

    fn assert_plan_invariants(plan: &RenderPlan) {
        assert_eq!(plan.touch_targets.len(), plan.hit_targets.len());
        assert!(!plan.hit_targets.is_empty());

        for (rect, target) in plan.touch_targets.iter().zip(plan.hit_targets.iter()) {
            assert_eq!(*rect, target.rect);
            assert!(
                rect.meets_touch_target(),
                "touch target {:?} below 44x40 on {:?}",
                rect,
                plan.active_screen
            );
            assert_eq!(
                rect.clamp_to_screen(),
                *rect,
                "touch target {:?} escaped 800x480 on {:?}",
                rect,
                plan.active_screen
            );
        }

        for cmd in &plan.commands {
            if let DrawCmd::TextLabel { size, rect, .. } = cmd {
                assert!(size.px() >= MIN_FONT_PX);
                assert_eq!(rect.clamp_to_screen(), *rect);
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
    }

    #[test]
    fn all_10_screens_and_utility_tabs_pass_touch_font_and_led_invariants() {
        let screens = [
            ScreenId::Home,
            ScreenId::TrackView,
            ScreenId::Mixer,
            ScreenId::FxBuses,
            ScreenId::Sequencer,
            ScreenId::Arranger,
            ScreenId::Sampling,
            ScreenId::SampleBrowser,
            ScreenId::Utility,
        ];

        for screen in screens {
            let mut model = AppModel::new();
            model.dispatch(Command::SetScreen(screen));
            let plan_a = view(&model.snapshot());
            let plan_b = view(&model.snapshot());
            assert_eq!(plan_a, plan_b);
            assert_plan_invariants(&plan_a);

            // Header nav pills must exist on every non-TouchCal screen (INV-V3-05).
            assert_eq!(
                plan_a.hit_test(TouchPoint::new_clamped(520, 24)),
                Some(UiMsg::NavScreen(ScreenId::Home))
            );
            assert_eq!(
                plan_a.hit_test(TouchPoint::new_clamped(770, 24)),
                Some(UiMsg::NavScreen(ScreenId::Utility))
            );
            // Footer K1 column must exist on every non-TouchCal screen.
            assert_eq!(
                plan_a.hit_test(TouchPoint::new_clamped(40, 456)),
                Some(UiMsg::TapKnobCol(0))
            );
        }

        // Verify all 7 Utility tabs.
        let mut model = AppModel::new();
        model.dispatch(Command::SetScreen(ScreenId::Utility));
        for tab in UtilityTab::ALL {
            model.dispatch(Command::SetUtilityTab(tab));
            let plan = view(&model.snapshot());
            assert_plan_invariants(&plan);
        }

        // Verify Arranger renders zero raw uint16 hex strings (INV-V3-11).
        model.dispatch(Command::SetScreen(ScreenId::Arranger));
        let arr_plan = view(&model.snapshot());
        for cmd in &arr_plan.commands {
            if let DrawCmd::TextLabel { text, .. } = cmd {
                assert!(!text.contains("0x") && !text.contains("0X"));
            }
        }
    }

    #[test]
    fn wf01_power_sheet_modal_preserves_header_and_emits_bootmenu_exit() {
        let mut model = AppModel::new();
        let mut router = InputRouter::new();

        // Hold POWER for 1500 ms -> RequestPowerSheet
        assert_eq!(router.update_power_key(true, 1499), None);
        let action = router.update_power_key(true, 1);
        assert!(action.is_some());
        if let Some(act) = action {
            let fx = update(&mut model, UiMsg::Surface(act));
            assert_eq!(fx, UiEffects::default());
        }
        assert!(model.snapshot().power_sheet_open);

        let plan = view(&model.snapshot());
        assert_plan_invariants(&plan);

        // Persistent 52 px header remains rendered and visible above the modal.
        let has_header = plan.commands.iter().any(|cmd| {
            matches!(
                cmd,
                DrawCmd::FillRect { rect, .. } if *rect == RectI16::new(0, 0, SCREEN_W, HEADER_H)
            )
        });
        assert!(has_header);

        // Tapping [RETURN TO SP16BOOT] button in PowerSheet hits modal first (reverse Z-order).
        let return_pt = TouchPoint::new_clamped(400, 250);
        assert_eq!(plan.hit_test(return_pt), Some(UiMsg::PowerReturnToBootmenu));

        let fx = update(&mut model, UiMsg::TouchDown(return_pt));
        assert_eq!(fx.write_next_target, Some("menu"));
        assert!(fx.save_config);
        assert_eq!(
            model.snapshot().pending_exit,
            Some(ExitRequest::ReturnToBootmenu)
        );
        let exit_plan = view(&model.snapshot());
        assert!(exit_plan.lamp_frame.hard_mute);
        assert!(!exit_plan.lamp_frame.standby_req);
    }

    #[test]
    fn wf02_touch_cal_fullscreen_capture_test_and_save() {
        let mut model = AppModel::new();
        let _ = update(&mut model, UiMsg::NavScreen(ScreenId::Utility));
        let _ = update(&mut model, UiMsg::SelectUtilityTab(UtilityTab::TouchCal));

        // Tap [START 5-POINT CALIBRATION] button in Utility -> TouchCal pane.
        let util_plan = view(&model.snapshot());
        assert_eq!(
            util_plan.hit_test(TouchPoint::new_clamped(300, 200)),
            Some(UiMsg::StartTouchCal)
        );
        let _ = update(
            &mut model,
            UiMsg::TouchDown(TouchPoint::new_clamped(300, 200)),
        );
        assert_eq!(model.active_screen(), ScreenId::TouchCal);

        // Header nav pills must be suppressed on fullscreen TouchCal (INV-V3-05).
        let cal_plan = view(&model.snapshot());
        assert_plan_invariants(&cal_plan);
        assert_eq!(cal_plan.hit_test(TouchPoint::new_clamped(520, 24)), None);
        assert!(cal_plan
            .commands
            .iter()
            .any(|c| matches!(c, DrawCmd::Crosshair { cx: 40, cy: 40, .. })));

        // Feed 5 valid raw samples.
        let valid_samples = [
            RawTouchSample::new(920, 90),
            RawTouchSample::new(80, 90),
            RawTouchSample::new(80, 870),
            RawTouchSample::new(920, 870),
            RawTouchSample::new(500, 480),
        ];
        for sample in valid_samples {
            let _ = update(&mut model, UiMsg::TouchCalRawSample(sample));
        }

        // Step 5 test crosshair + [SAVE] button.
        let _ = update(
            &mut model,
            UiMsg::TouchCalRawSample(RawTouchSample::new(500, 480)),
        );
        let ready_plan = view(&model.snapshot());
        assert_plan_invariants(&ready_plan);
        let save_pt = TouchPoint::new_clamped(180, 420);
        assert_eq!(ready_plan.hit_test(save_pt), Some(UiMsg::SaveTouchCal));

        let fx = update(&mut model, UiMsg::TouchDown(save_pt));
        assert!(fx.save_config);
        assert_eq!(model.active_screen(), ScreenId::Utility);
        assert_eq!(model.utility_tab(), UtilityTab::TouchCal);
    }

    #[test]
    fn wf03_1_hand_chrome_home_shift_home_and_shift_tap_knob_reset() {
        let mut model = AppModel::new();
        let router = InputRouter::new();

        // Navigate away, then SHIFT + HOME -> Utility, then HOME -> Home immediately.
        let _ = update(&mut model, UiMsg::NavScreen(ScreenId::Mixer));
        assert_eq!(model.active_screen(), ScreenId::Mixer);

        if let Some(act) = router.resolve(
            ControlId::HomeBtn,
            GestureTrigger::Tap,
            modifier::SHIFT,
            PadMode::TrackTrigger,
        ) {
            let _ = update(&mut model, UiMsg::Surface(act));
        }
        assert_eq!(model.active_screen(), ScreenId::Utility);

        if let Some(act) = router.resolve(
            ControlId::HomeBtn,
            GestureTrigger::Tap,
            modifier::NONE,
            PadMode::TrackTrigger,
        ) {
            let _ = update(&mut model, UiMsg::Surface(act));
        }
        assert_eq!(model.active_screen(), ScreenId::Home);

        // Adjust K1, then SHIFT + Tap K1 resets exact bound parameter to default (INV-V3-07).
        let _ = update(&mut model, UiMsg::TurnKnob { col: 0, delta: -30 });
        assert_eq!(model.knobs()[0].value, 70);

        let _ = update(&mut model, UiMsg::SetShift(true));
        let k1_pt = TouchPoint::new_clamped(50, 456);
        let _ = update(&mut model, UiMsg::TouchDown(k1_pt));
        assert_eq!(model.knobs()[0].value, 100);

        // Mini-rack bar tap updates focused_rack cleanly.
        let r3_pt = TouchPoint::new_clamped(120, 74);
        let _ = update(&mut model, UiMsg::TouchDown(r3_pt));
        assert_eq!(model.focus().focused_rack, RackId::from_const(2));
    }

    #[test]
    fn home_matrix_follows_hardware_pad_order_and_utility_display_persists() {
        let mut model = AppModel::new();
        let home_plan = view(&model.snapshot());

        // Hardware Pad 1 (idx 0) is bottom-left (x=4..199, y=350..414).
        assert_eq!(
            home_plan.hit_test(TouchPoint::new_clamped(50, 380)),
            Some(UiMsg::TapMatrixCell(0))
        );
        // Hardware Pad 16 (idx 15) is top-right (x=601..796, y=146..210).
        assert_eq!(
            home_plan.hit_test(TouchPoint::new_clamped(700, 175)),
            Some(UiMsg::TapMatrixCell(15))
        );

        // Tapping Pad 16 selects Track 16 (index 15).
        let _ = update(
            &mut model,
            UiMsg::TouchDown(TouchPoint::new_clamped(700, 175)),
        );
        assert_eq!(model.focus().selected_track.get(), 15);

        // Utility -> Display controls set backlight/dimmer and flag save_config.
        let _ = update(&mut model, UiMsg::NavScreen(ScreenId::Utility));
        let _ = update(&mut model, UiMsg::SelectUtilityTab(UtilityTab::Display));
        let fx_bl = update(&mut model, UiMsg::SetBacklight(2));
        assert!(fx_bl.save_config);
        assert_eq!(model.config().backlight_level, 2);

        let fx_dim = update(&mut model, UiMsg::SetDimmer(3));
        assert!(fx_dim.save_config);
        assert_eq!(model.config().led_dimmer, 3);
        assert_eq!(view(&model.snapshot()).lamp_frame.dimmer, 3);

        // SurfaceAction::Panic sets request_panic and stops transport.
        let _ = update(&mut model, UiMsg::TogglePlay);
        assert!(model.is_playing());
        let fx_panic = update(&mut model, UiMsg::Surface(sp16_core::SurfaceAction::Panic));
        assert!(fx_panic.request_panic);
        assert!(!model.is_playing());
    }
}
