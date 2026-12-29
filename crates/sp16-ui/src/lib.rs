#![forbid(unsafe_code)]

//! Pure Elm/TEA `800 x 480` native chrome UI planner & reducer for SP16:LIVE v3.
//!
//! Strictly pure: zero GL/EGL, zero ALSA, zero `std::fs`, zero `std::net`, zero `Instant::now()`.

pub mod msg;
pub mod theme;
pub mod view;
pub mod view_models;

use sp16_core::{LampFrame, ScreenId, TouchPoint};

pub use msg::{
    update, update_ui, ActiveDrag, BusesMode, BusesScreenTab, BusesSubTab, BusesTab, BusesView,
    BusesViewMode, ClapGuiFrame, ConfirmDialogKind, CopyTargetKind, DragKind, DragTarget,
    GlobalBusId, HomeViewMode, KeyboardTarget, MidiAs1SubTab, MixerViewMode, SeqSubmode,
    SoftwareKeyboardState, TrackChainNode, UiEffects, UiMsg, UiState, UtilityPage,
    UtilityStorageSubView,
};
pub use view::{view, view_ui, view_with_telemetry, FxVisualSnapshot, TelemetrySnapshot};

pub const SCREEN_W: u16 = 800;
pub const SCREEN_H: u16 = 480;
pub const HEADER_H: u16 = 70;
pub const BODY_H: u16 = 350;
pub const FOOTER_H: u16 = 60;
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

/// 6 native `800 x 480` Inter 4.1 typography tiers mapped 1:1 to `sp16_render::TextStyle`.
#[repr(u8)]
#[derive(Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Debug, Default)]
pub enum UiTextStyle {
    /// 10 px Medium — micro-captions, axis legends, dB scales, breadcrumbs.
    Caption = 0,
    /// 10 px SemiBold — badges, channel tags, header pills.
    Badge = 1,
    /// 12 px Regular — standard list rows & body copy.
    #[default]
    Body = 2,
    /// 12 px SemiBold — active tabs, button titles, card headers.
    BodyStrong = 3,
    /// 18 px Medium — tabular live values (BPM, dB, Hz, K1..K6 footer readouts).
    Value = 4,
    /// 22 px Medium — hero numeric readouts & modal titles.
    Display = 5,
}

/// Horizontal text alignment mapped 1:1 to `sp16_render::TextAlign`.
#[repr(u8)]
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum UiTextAlign {
    #[default]
    Left = 0,
    Center = 1,
    Right = 2,
}

/// Canonical studio vector icons mapped to `sp16_render::VectorIcon` / `VectorIcons`.
#[repr(u8)]
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum UiIcon {
    Play = 0,
    Stop = 1,
    Rec = 2,
    Mixer = 3,
    Fx = 4,
    Song = 5,
    Utility = 6,
    Home = 7,
    Track = 8,
    Folder = 9,
    Usb = 10,
    Lock = 11,
    Power = 12,
    Wave = 13,
    Mute = 14,
    Solo = 15,
    Link = 16,
    Midi = 17,
    Plug = 18,
    Check = 19,
    Warn = 20,
    Undo = 21,
    Sliders = 22,
    Speaker = 23,
    Settings = 24,
    Search = 25,
    Trash = 26,
    Plus = 27,
    Minus = 28,
    ChevronLeft = 29,
    ChevronRight = 30,
    Close = 31,
    Document = 32,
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

#[derive(Clone, PartialEq, Debug)]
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
    FillRoundedRect {
        rect: RectI16,
        radius: u8,
        color: ColorRgba8,
    },
    StrokeRoundedRect {
        rect: RectI16,
        radius: u8,
        stroke_width: u8,
        color: ColorRgba8,
    },
    FillGradientRect {
        rect: RectI16,
        radius: u8,
        top_color: ColorRgba8,
        bottom_color: ColorRgba8,
    },
    DropShadow {
        rect: RectI16,
        radius: u8,
        blur: u8,
        color: ColorRgba8,
    },
    Polyline {
        bounds: RectI16,
        points: Vec<(i16, i16)>,
        thickness: u8,
        color: ColorRgba8,
        fill_under: Option<ColorRgba8>,
    },
    KnobArc {
        cx: i16,
        cy: i16,
        radius: u8,
        value_01: f32,
        bipolar: bool,
        accent: ColorRgba8,
        track_bg: ColorRgba8,
    },
    Waveform {
        rect: RectI16,
        peaks: Vec<(i8, i8)>,
        fill_color: ColorRgba8,
        crest_color: ColorRgba8,
        zero_color: ColorRgba8,
    },
    Icon {
        icon: UiIcon,
        rect: RectI16,
        color: ColorRgba8,
    },
    StyledText {
        rect: RectI16,
        text: String,
        style: UiTextStyle,
        align: UiTextAlign,
        color: ColorRgba8,
    },
    BlitRgba {
        rect: RectI16,
        width: u16,
        height: u16,
        pixels: Vec<u8>,
    },
    ConsoleFader {
        rect: RectI16,
        value_01: f32,
        active: bool,
    },
    LedMeter {
        rect: RectI16,
        level_01: f32,
        peak_01: f32,
        low_color: ColorRgba8,
        mid_color: ColorRgba8,
        high_color: ColorRgba8,
    },
    MiniRingKnob {
        cx: i16,
        cy: i16,
        radius: u8,
        value_01: f32,
        bipolar: bool,
        letter: char,
        active_arc: ColorRgba8,
        bg: ColorRgba8,
    },
    FooterSlider {
        rect: RectI16,
        value_01: f32,
        bipolar: bool,
        stepped_enum: bool,
        active_color: ColorRgba8,
        track_color: ColorRgba8,
    },
}

/// Interactive resistive touch target bound to a deterministic `UiMsg`.
#[derive(Clone, PartialEq, Debug)]
pub struct TouchTarget {
    pub rect: RectI16,
    pub action: UiMsg,
}

#[derive(Clone, PartialEq, Debug)]
pub struct RenderPlan {
    pub frame_revision: u64,
    pub active_screen: ScreenId,
    pub full_redraw: bool,
    pub dirty_rects: Vec<RectI16>,
    pub commands: Vec<DrawCmd>,
    pub touch_targets: Vec<RectI16>,
    pub hit_targets: Vec<TouchTarget>,
    /// Compact studio-density hit targets (e.g., 16 simultaneous Mixer strips across 800 px).
    pub compact_hit_targets: Vec<TouchTarget>,
    /// Continuous touch-drag regions (faders, S/L/E handles, EQ/ADSR/Motion curves, Touch Strip).
    pub drag_targets: Vec<DragTarget>,
    pub lamp_frame: LampFrame,
}

impl RenderPlan {
    /// Deterministic hit-testing in reverse Z-order (topmost primary overlay wins,
    /// then compact 16-strip targets).
    pub fn hit_test(&self, pt: TouchPoint) -> Option<UiMsg> {
        let scrim = RectI16::FULL_SCREEN;
        if let Some(scrim_pos) = self.hit_targets.iter().position(|t| t.rect == scrim) {
            if let Some(action) = self.hit_targets[(scrim_pos + 1)..]
                .iter()
                .rev()
                .find(|target| target.rect.contains_point(pt))
                .map(|target| target.action.clone())
            {
                return Some(action);
            }
            if let Some(action) = self
                .compact_hit_targets
                .iter()
                .rev()
                .find(|target| target.rect.contains_point(pt))
                .map(|target| target.action.clone())
            {
                return Some(action);
            }
            return self.hit_targets[..=scrim_pos]
                .iter()
                .rev()
                .find(|target| target.rect.contains_point(pt))
                .map(|target| target.action.clone());
        }
        if let Some(action) = self
            .hit_targets
            .iter()
            .rev()
            .find(|target| target.rect.contains_point(pt))
            .map(|target| target.action.clone())
        {
            return Some(action);
        }
        self.compact_hit_targets
            .iter()
            .rev()
            .find(|target| target.rect.contains_point(pt))
            .map(|target| target.action.clone())
    }

    /// Deterministic hit-test for continuous touch-drag regions (reverse Z-order).
    pub fn drag_hit_test(&self, pt: TouchPoint) -> Option<DragTarget> {
        self.drag_targets
            .iter()
            .rev()
            .find(|target| target.rect.contains_point(pt))
            .copied()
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
                plan_a.hit_test(TouchPoint::new_clamped(420, 40)),
                Some(UiMsg::NavScreen(ScreenId::FxBuses))
            );
            assert_eq!(
                plan_a.hit_test(TouchPoint::new_clamped(770, 40)),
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

        // Dual-Pane Home left Racks 4x4 grid: tapping R03 updates focused_rack cleanly.
        let home_plan = view(&model.snapshot());
        let r3_pt = require_target_center(
            &home_plan,
            UiMsg::SelectMiniRack(RackId::from_const(2)),
            "R03 tile on Dual-Pane Home",
        );
        let _ = update(&mut model, UiMsg::TouchDown(r3_pt));
        assert_eq!(model.focus().focused_rack, RackId::from_const(2));
    }

    #[test]
    fn home_matrix_follows_hardware_pad_order_and_utility_display_persists() {
        let mut model = AppModel::new();
        let home_plan = view(&model.snapshot());

        // Dual-Pane Home left pane = Racks 4x4 (R01 bottom-left at x=56, y=360).
        assert_eq!(
            home_plan.hit_test(TouchPoint::new_clamped(56, 360)),
            Some(UiMsg::SelectMiniRack(RackId::from_const(0)))
        );
        // Dual-Pane Home right pane = Tracks 4x4: Pad 1 (idx 0) bottom-left, Pad 16 (idx 15) top-right.
        assert_eq!(
            home_plan.hit_test(TouchPoint::new_clamped(454, 360)),
            Some(UiMsg::TapMatrixCell(0))
        );
        assert_eq!(
            home_plan.hit_test(TouchPoint::new_clamped(742, 155)),
            Some(UiMsg::TapMatrixCell(15))
        );

        // Tapping Pad 16 selects Track 16 (index 15).
        let _ = update(
            &mut model,
            UiMsg::TouchDown(TouchPoint::new_clamped(742, 155)),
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

    /// Verifies zero-overlap geometry inside Header (`y: 0..52`), Body (`y: 52..416`),
    /// and Footer (`y: 416..480`), respecting modal scrim Z-order separation.
    fn assert_strict_band_and_zero_overlap(plan: &RenderPlan) {
        assert_plan_invariants(plan);
        if plan.active_screen == ScreenId::TouchCal {
            for (i, a) in plan.hit_targets.iter().enumerate() {
                for b in &plan.hit_targets[(i + 1)..] {
                    assert!(
                        !a.rect.intersects(b.rect),
                        "TouchCal targets overlap: {:?} vs {:?}",
                        a.rect,
                        b.rect
                    );
                }
            }
            return;
        }

        let scrim = RectI16::FULL_SCREEN;
        let scrim_pos = plan.hit_targets.iter().position(|t| t.rect == scrim);

        let mut header_rects = Vec::new();
        let mut body_rects = Vec::new();
        let mut modal_rects = Vec::new();
        let mut footer_rects = Vec::new();

        for (idx, target) in plan.hit_targets.iter().enumerate() {
            let r = target.rect;
            if let Some(sp) = scrim_pos {
                if idx == sp {
                    continue;
                }
                if idx > sp {
                    assert!(
                        r.y >= HEADER_H as i16 && r.bottom() <= (HEADER_H + BODY_H) as i32,
                        "modal target {:?} escaped body band on {:?}",
                        r,
                        plan.active_screen
                    );
                    modal_rects.push(r);
                    continue;
                }
            }

            if r.bottom() <= HEADER_H as i32 {
                header_rects.push(r);
            } else if r.y >= HEADER_H as i16 && r.bottom() <= (HEADER_H + BODY_H) as i32 {
                body_rects.push(r);
            } else {
                assert!(
                    r.y >= (HEADER_H + BODY_H) as i16 && r.bottom() <= SCREEN_H as i32,
                    "target {:?} crossed chrome band boundary on {:?}",
                    r,
                    plan.active_screen
                );
                footer_rects.push(r);
            }
        }

        for (layer_name, rects) in [
            ("header", &header_rects),
            ("body", &body_rects),
            ("modal", &modal_rects),
            ("footer", &footer_rects),
        ] {
            for (i, a) in rects.iter().enumerate() {
                for b in &rects[(i + 1)..] {
                    assert!(
                        !a.intersects(*b),
                        "overlapping {layer_name} targets {:?} and {:?} on {:?}",
                        a,
                        b,
                        plan.active_screen
                    );
                }
            }
        }
    }

    fn plan_contains_text(plan: &RenderPlan, needle: &str) -> bool {
        plan.commands.iter().any(|cmd| match cmd {
            DrawCmd::TextLabel { text, .. } | DrawCmd::StyledText { text, .. } => {
                text.contains(needle)
            }
            _ => false,
        })
    }

    fn require_target_center(plan: &RenderPlan, expected: UiMsg, label: &str) -> TouchPoint {
        let found = plan.hit_targets.iter().rev().find_map(|t| {
            if t.action == expected && t.rect != RectI16::FULL_SCREEN {
                let cx = (t.rect.x + (t.rect.w as i16) / 2) as u16;
                let cy = (t.rect.y + (t.rect.h as i16) / 2) as u16;
                Some(TouchPoint::new_clamped(cx, cy))
            } else {
                None
            }
        });
        assert!(
            found.is_some(),
            "missing touch target {label} ({expected:?}) on {:?}",
            plan.active_screen
        );
        found.unwrap_or(TouchPoint::new_clamped(0, 0))
    }

    fn require_any_target_center(plan: &RenderPlan, expected: UiMsg, label: &str) -> TouchPoint {
        let found = plan
            .hit_targets
            .iter()
            .chain(plan.compact_hit_targets.iter())
            .rev()
            .find_map(|t| {
                if t.action == expected && t.rect != RectI16::FULL_SCREEN {
                    let cx = (t.rect.x + (t.rect.w as i16) / 2) as u16;
                    let cy = (t.rect.y + (t.rect.h as i16) / 2) as u16;
                    Some(TouchPoint::new_clamped(cx, cy))
                } else {
                    None
                }
            });
        assert!(
            found.is_some(),
            "missing touch target {label} ({expected:?}) on {:?}",
            plan.active_screen
        );
        found.unwrap_or(TouchPoint::new_clamped(0, 0))
    }

    #[test]
    fn m1_all_screens_modes_and_modals_enforce_zero_overlap_and_touch_bounds() {
        let mut model = AppModel::new();
        model.dispatch(Command::SetBrowserEntries(vec![
            sp16_model::BrowserEntry::sample("bd_909.wav", "BD_909.WAV", 420, 44100, 2),
            sp16_model::BrowserEntry::sample("sd_808.wav", "SD_808.WAV", 350, 44100, 2),
            sp16_model::BrowserEntry::sample("ch_hat.wav", "CH_HAT.WAV", 120, 44100, 1),
        ]));

        // Home: Tracks, Racks, Arm Mute Latch
        for rack_layer in [false, true] {
            let _ = update(&mut model, UiMsg::SetRackLayerView(rack_layer));
            assert_strict_band_and_zero_overlap(&view(&model.snapshot()));
        }
        let _ = update(&mut model, UiMsg::ToggleArmMuteLatch);
        assert_strict_band_and_zero_overlap(&view(&model.snapshot()));
        let _ = update(&mut model, UiMsg::ArmMuteCancel);

        // TrackView: SRC & FX2 focused + FxPickerSheet open
        let _ = update(&mut model, UiMsg::NavScreen(ScreenId::TrackView));
        assert_strict_band_and_zero_overlap(&view(&model.snapshot()));
        let _ = update(&mut model, UiMsg::SelectTrackFxSlot(1));
        assert_strict_band_and_zero_overlap(&view(&model.snapshot()));
        let _ = update(&mut model, UiMsg::SelectorPush);
        assert!(model.fx_picker().open);
        assert_strict_band_and_zero_overlap(&view(&model.snapshot()));
        let _ = update(&mut model, UiMsg::CloseFxPicker);

        // Mixer: Racks, RackTracks, Arm Mute Latch
        let _ = update(&mut model, UiMsg::NavScreen(ScreenId::Mixer));
        let _ = update(
            &mut model,
            UiMsg::SetMixerLevel(sp16_model::MixerLevel::Racks1To16),
        );
        assert_strict_band_and_zero_overlap(&view(&model.snapshot()));
        let _ = update(
            &mut model,
            UiMsg::SetMixerLevel(sp16_model::MixerLevel::RackTracks(RackId::from_const(1))),
        );
        assert_strict_band_and_zero_overlap(&view(&model.snapshot()));
        let _ = update(&mut model, UiMsg::ToggleArmMuteLatch);
        assert_strict_band_and_zero_overlap(&view(&model.snapshot()));
        let _ = update(&mut model, UiMsg::ArmMuteCancel);

        // Sequencer: Normal, Polymeter banner, Pattern Scope banner
        let _ = update(&mut model, UiMsg::NavScreen(ScreenId::Sequencer));
        assert_strict_band_and_zero_overlap(&view(&model.snapshot()));
        let _ = update(&mut model, UiMsg::TogglePolymeterBanner);
        assert_strict_band_and_zero_overlap(&view(&model.snapshot()));
        let _ = update(&mut model, UiMsg::TogglePolymeterBanner);
        let _ = update(&mut model, UiMsg::SetPatternHold(true));
        assert_strict_band_and_zero_overlap(&view(&model.snapshot()));
        let _ = update(&mut model, UiMsg::SetPatternHold(false));

        // SampleBrowser, FxBuses (both views), Arranger, Sampling, Utility tabs, PowerSheet
        for screen in [
            ScreenId::SampleBrowser,
            ScreenId::FxBuses,
            ScreenId::Arranger,
            ScreenId::Sampling,
            ScreenId::Utility,
        ] {
            let _ = update(&mut model, UiMsg::NavScreen(screen));
            assert_strict_band_and_zero_overlap(&view(&model.snapshot()));
        }
        let _ = update(&mut model, UiMsg::OpenPowerSheet);
        assert_strict_band_and_zero_overlap(&view(&model.snapshot()));
        let _ = update(&mut model, UiMsg::PowerCancel);
    }

    #[test]
    fn m1_home_renders_real_samples_active_pattern_and_muted_zero_cost() {
        let mut model = AppModel::new();
        let r0 = RackId::from_const(0);
        let r2 = RackId::from_const(2);
        let t0 = sp16_core::TrackId::from_const(0);

        model.dispatch(Command::SetTrackSample {
            rack: r0,
            track: t0,
            sample_id: Some("drums/kick_909.wav".to_owned()),
        });
        model.dispatch(Command::SetRackActivePattern {
            rack: r0,
            pattern: 3,
        });
        model.dispatch(Command::RackMute {
            rack: r2,
            muted: true,
        });
        model.dispatch(Command::TogglePlay);

        let snap = model.snapshot();
        let tel = TelemetrySnapshot::from_snapshot(&snap);
        assert!(tel.is_rack_zero_cost(2));
        assert_eq!(tel.rack_vu[2], 0);
        assert!(tel.rack_vu[0] > 0);
        assert!(tel.track_vu[0] > 0);

        let plan_tracks = view(&snap);
        assert!(plan_contains_text(&plan_tracks, "KICK_909"));
        assert!(plan_contains_text(&plan_tracks, "P04"));
        assert!(plan_contains_text(&plan_tracks, "R03Z"));

        let _ = update(&mut model, UiMsg::SetRackLayerView(true));
        let plan_racks = view(&model.snapshot());
        assert!(plan_contains_text(&plan_racks, "MUTED 0% CPU"));
    }

    #[test]
    fn m1_track_view_6_node_chain_fx2_picker_binding_and_swap() {
        use sp16_model::{FxCategoryChip, FxDescriptorId, FxPickerTab, FxSlotTarget};

        let mut model = AppModel::new();
        let r1 = RackId::from_const(1);
        let t3 = sp16_core::TrackId::from_const(3);
        model.dispatch(Command::SelectRack(r1));
        model.dispatch(Command::SelectTrack(t3));
        let _ = update(&mut model, UiMsg::NavScreen(ScreenId::TrackView));

        // Step rotary selector from SRC(0) -> ADSR(1) -> LFO(2) -> FX1(3) -> FX2(4).
        for _ in 0..4 {
            let _ = update(&mut model, UiMsg::SelectorStep(1));
        }
        assert_eq!(model.track(r1, t3).selected_fx_slot, 1);

        // Pressing SelectorPush on FX2 opens FxPickerSheet bound strictly to slot 1 (NEVER slot 0!).
        let _ = update(&mut model, UiMsg::SelectorPush);
        assert!(model.fx_picker().open);
        assert_eq!(
            model.fx_picker().target,
            FxSlotTarget::Track {
                rack: r1,
                track: t3,
                slot: 1,
            }
        );

        let picker_plan = view(&model.snapshot());
        assert!(plan_contains_text(&picker_plan, "R02·T04·FX2"));
        assert!(plan_contains_text(&picker_plan, "ALL"));
        assert!(plan_contains_text(&picker_plan, "STOCK"));
        assert!(plan_contains_text(&picker_plan, "STUDIO"));
        assert!(plan_contains_text(&picker_plan, "PLUGIN"));

        // Filter STUDIO + DELAY and tap [ASSIGN] -> assigns STUDIO_MULTI_DELAY strictly to FX2!
        let _ = update(&mut model, UiMsg::SetFxPickerTab(FxPickerTab::Studio));
        let _ = update(
            &mut model,
            UiMsg::SetFxPickerCategory(FxCategoryChip::Delay),
        );
        let picker_filtered = view(&model.snapshot());
        let assign_pt = require_target_center(
            &picker_filtered,
            UiMsg::AssignSelectedFxFromPicker,
            "ASSIGN button",
        );
        let _ = update(&mut model, UiMsg::TouchDown(assign_pt));

        assert!(!model.fx_picker().open);
        assert_eq!(model.track(r1, t3).fx_slots[0].descriptor, None);
        assert_eq!(
            model.track(r1, t3).fx_slots[1].descriptor,
            Some(FxDescriptorId::STUDIO_MULTI_DELAY)
        );
        assert_eq!(model.track(r1, t3).fx_slots[2].descriptor, None);

        // Verify TrackView renders actual loaded FX name on FX2 and EMPTY on FX1/FX3.
        let trk_plan = view(&model.snapshot());
        assert!(plan_contains_text(&trk_plan, "MULTI DELAY"));
        assert!(plan_contains_text(&trk_plan, "EMPTY"));

        // Tap [< SWAP] to swap FX2 (slot 1) -> FX1 (slot 0).
        let swap_left_pt = require_target_center(
            &trk_plan,
            UiMsg::SwapTrackFxSlots {
                slot_a: 0,
                slot_b: 1,
            },
            "< SWAP button",
        );
        let _ = update(&mut model, UiMsg::TouchDown(swap_left_pt));
        assert_eq!(
            model.track(r1, t3).fx_slots[0].descriptor,
            Some(FxDescriptorId::STUDIO_MULTI_DELAY)
        );
        assert_eq!(model.track(r1, t3).fx_slots[1].descriptor, None);

        // Direct tap on [FX3] card opens FxPickerSheet bound strictly to slot 2.
        let trk_after = view(&model.snapshot());
        let fx3_pt = require_target_center(
            &trk_after,
            UiMsg::OpenFxPicker(FxSlotTarget::Track {
                rack: r1,
                track: t3,
                slot: 2,
            }),
            "FX3 card",
        );
        let _ = update(&mut model, UiMsg::TouchDown(fx3_pt));
        assert!(model.fx_picker().open);
        assert_eq!(
            model.fx_picker().target,
            FxSlotTarget::Track {
                rack: r1,
                track: t3,
                slot: 2,
            }
        );
    }

    #[test]
    fn m1_live_kit_build_sample_browser_stays_open_across_pad_rack_and_load() {
        let mut model = AppModel::new();
        model.dispatch(Command::SetBrowserEntries(vec![
            sp16_model::BrowserEntry::sample("bd_909.wav", "BD_909.WAV", 420, 44100, 2),
            sp16_model::BrowserEntry::sample("sd_808.wav", "SD_808.WAV", 350, 44100, 2),
        ]));

        let _ = update(&mut model, UiMsg::OpenSampleBrowser);
        assert_eq!(model.active_screen(), ScreenId::SampleBrowser);

        // Press PAD 2 (track idx 1) -> updates SoundTarget WITHOUT closing SampleBrowser.
        let _ = update(
            &mut model,
            UiMsg::Surface(sp16_core::SurfaceAction::TriggerPad {
                index: 1,
                velocity: 110,
            }),
        );
        assert_eq!(model.active_screen(), ScreenId::SampleBrowser);
        assert_eq!(model.sample_browser().target.rack.get(), 0);
        assert_eq!(model.sample_browser().target.track.get(), 1);

        // HOLD SCENE + Pad R4 (rack idx 3) -> updates SoundTarget.rack WITHOUT closing SampleBrowser.
        let _ = update(
            &mut model,
            UiMsg::Surface(sp16_core::SurfaceAction::SetRack {
                rack: RackId::from_const(3),
            }),
        );
        assert_eq!(model.active_screen(), ScreenId::SampleBrowser);
        assert_eq!(model.sample_browser().target.rack.get(), 3);
        assert_eq!(model.sample_browser().target.track.get(), 1);

        let browser_plan = view(&model.snapshot());
        assert!(plan_contains_text(&browser_plan, "TARGET: R04 · T02"));

        // Tap [PREVIEW] then [LOAD] -> loads sample into R04·T02 AND stays open!
        let prev_pt =
            require_target_center(&browser_plan, UiMsg::ToggleBrowserPreview, "PREVIEW button");
        let _ = update(&mut model, UiMsg::TouchDown(prev_pt));
        assert!(model.sample_browser().preview_active);

        let load_pt =
            require_target_center(&browser_plan, UiMsg::BrowserLoadSelected, "LOAD button");
        let _ = update(&mut model, UiMsg::TouchDown(load_pt));
        assert_eq!(model.active_screen(), ScreenId::SampleBrowser);
        assert_eq!(
            model
                .track(RackId::from_const(3), sp16_core::TrackId::from_const(1))
                .sample_id
                .as_deref(),
            Some("bd_909.wav")
        );
    }

    #[test]
    fn m1_mixer_two_levels_routes_and_arm_mute_latch_banner() {
        use sp16_model::{MixerLevel, OutputRoute};

        let mut model = AppModel::new();
        let _ = update(&mut model, UiMsg::NavScreen(ScreenId::Mixer));

        // Switch to [R01 TRACKS] and cycle T01 output route MAIN -> 1-2.
        let r0 = RackId::from_const(0);
        let t0 = sp16_core::TrackId::from_const(0);
        let _ = update(&mut model, UiMsg::SetMixerLevel(MixerLevel::RackTracks(r0)));
        let mix_plan = view(&model.snapshot());
        assert!(plan_contains_text(&mix_plan, "RACKS"));
        assert!(plan_contains_text(&mix_plan, "TRACKS"));
        assert!(plan_contains_text(&mix_plan, "SPLIT"));

        let route_pt =
            require_any_target_center(&mix_plan, UiMsg::CycleTrackOutputRoute(t0), "route target");
        let _ = update(&mut model, UiMsg::TouchDown(route_pt));
        assert_eq!(model.track(r0, t0).output_route, OutputRoute::Out12);

        // Enter ARM MUTE latch via SHIFT + MUTE -> stages T01 & R02 without muting yet -> COMMIT flips both atomically!
        let _ = update(
            &mut model,
            UiMsg::Surface(sp16_core::SurfaceAction::ToggleArmMuteLatch),
        );
        assert!(model.arm_mute_latch().armed);
        let armed_plan = view(&model.snapshot());
        assert!(plan_contains_text(&armed_plan, "ARM MUTE"));

        let mute_t0_pt =
            require_target_center(&armed_plan, UiMsg::ToggleTrackMute(t0), "[M] button");
        let _ = update(&mut model, UiMsg::TouchDown(mute_t0_pt));
        assert!(!model.track(r0, t0).mute); // Staged only!
        assert!(model.arm_mute_latch().is_track_staged(r0, t0));

        let _ = update(&mut model, UiMsg::SetMixerLevel(MixerLevel::Racks1To16));
        let r1 = RackId::from_const(1);
        let _ = update(&mut model, UiMsg::ToggleRackMute(r1));
        assert!(!model.rack(r1).mute); // Staged only!
        assert!(model.arm_mute_latch().is_rack_staged(r1));

        let commit_pt = require_target_center(
            &view(&model.snapshot()),
            UiMsg::ArmMuteCommit,
            "COMMIT button",
        );
        let _ = update(&mut model, UiMsg::TouchDown(commit_pt));
        assert!(!model.arm_mute_latch().armed);
        assert!(model.track(r0, t0).mute);
        assert!(model.rack(r1).mute);
    }

    #[test]
    fn m1_sequencer_polymeter_and_pattern_scope_banners() {
        use sp16_model::PatternLaunchScope;

        let mut model = AppModel::new();
        let _ = update(&mut model, UiMsg::NavScreen(ScreenId::Sequencer));

        // SHIFT + PATTERN -> amber POLYMETER banner; tapping step 12 sets track length to 12.
        let _ = update(
            &mut model,
            UiMsg::Surface(sp16_core::SurfaceAction::TogglePolymeterMode),
        );
        let poly_plan = view(&model.snapshot());
        assert!(plan_contains_text(&poly_plan, "POLYMETER"));
        let step12_pt =
            require_target_center(&poly_plan, UiMsg::SetTrackPatternLength(12), "step 12 tile");
        let _ = update(&mut model, UiMsg::TouchDown(step12_pt));
        assert_eq!(
            model
                .track(RackId::from_const(0), sp16_core::TrackId::from_const(0))
                .pattern_length,
            12
        );
        let _ = update(&mut model, UiMsg::TogglePolymeterBanner);
        assert!(plan_contains_text(&view(&model.snapshot()), "LEN 12"));

        // HOLD PATTERN -> PATTERN SCOPE banner; select RACK scope & queue P03.
        let _ = update(&mut model, UiMsg::SetPatternHold(true));
        let scope_plan = view(&model.snapshot());
        assert!(plan_contains_text(&scope_plan, "PATTERN SCOPE:"));
        let rack_scope_pt = require_target_center(
            &scope_plan,
            UiMsg::SetPatternLaunchScope(PatternLaunchScope::Rack),
            "RACK scope button",
        );
        let _ = update(&mut model, UiMsg::TouchDown(rack_scope_pt));
        assert_eq!(model.pattern_launch_scope(), PatternLaunchScope::Rack);

        let pat3_pt =
            require_target_center(&view(&model.snapshot()), UiMsg::QueuePattern(2), "P03 tile");
        let _ = update(&mut model, UiMsg::TouchDown(pat3_pt));
        assert_eq!(model.rack(RackId::from_const(0)).queued_pattern, Some(2));
        assert_eq!(model.rack(RackId::from_const(1)).queued_pattern, None);
    }

    #[test]
    fn m2_wf13_fx_picker_studio_plugin_badges_clap_remote_controls_and_eq_fft() {
        use sp16_model::{
            ClapPluginDescriptor, ClapPluginKind, FxDescriptorId, FxPickerTab, FxSlotTarget,
        };

        let mut model = AppModel::new();
        let r0 = RackId::from_const(0);
        let t0 = sp16_core::TrackId::from_const(0);

        let inst_desc = ClapPluginDescriptor {
            id: "org.sp16.synth.acid303".to_owned(),
            name: "ACID 303".to_owned(),
            vendor: "SP16 LAB".to_owned(),
            kind: ClapPluginKind::Instrument,
            abi_verified: true,
            remote_controls: [
                "CUTOFF".to_owned(),
                "RESO".to_owned(),
                "ENV MOD".to_owned(),
                "DECAY".to_owned(),
                "ACCENT".to_owned(),
                "SLIDE".to_owned(),
            ],
        };
        let fx_desc = ClapPluginDescriptor {
            id: "org.sp16.fx.tape".to_owned(),
            name: "TAPE ECHO".to_owned(),
            vendor: "SP16 LAB".to_owned(),
            kind: ClapPluginKind::Effect,
            abi_verified: true,
            remote_controls: [
                "TIME".to_owned(),
                "FDBK".to_owned(),
                "WOW".to_owned(),
                "FLUTTR".to_owned(),
                "TONE".to_owned(),
                "MIX".to_owned(),
            ],
        };
        let inst_id = inst_desc.descriptor_id();
        let fx_id = fx_desc.descriptor_id();
        model.dispatch(Command::RegisterClapPlugin(inst_desc));
        model.dispatch(Command::RegisterClapPlugin(fx_desc));

        // Mark fx_desc quarantined on FX3 so QUARANTINED badge surfaces in [PLUGIN] tab.
        let fx3_target = FxSlotTarget::Track {
            rack: r0,
            track: t0,
            slot: 2,
        };
        model.dispatch(Command::SetClapSlotOpaqueState {
            target: fx3_target,
            plugin_id: "org.sp16.fx.tape".to_owned(),
            state: vec![1, 2, 3],
            missing: false,
        });
        model.dispatch(Command::SetClapSlotQuarantined {
            target: fx3_target,
            reason: "SIGSEGV sandbox fault".to_owned(),
        });

        let _ = update(&mut model, UiMsg::NavScreen(ScreenId::TrackView));
        let _ = update(&mut model, UiMsg::SelectTrackFxSlot(0));
        let _ = update(&mut model, UiMsg::SelectorPush);
        assert!(model.fx_picker().open);

        // [STUDIO] tab lists all 6 Studio FX dynamically.
        let _ = update(&mut model, UiMsg::SetFxPickerTab(FxPickerTab::Studio));
        let studio_plan = view(&model.snapshot());
        assert_strict_band_and_zero_overlap(&studio_plan);
        for name in [
            "STUDIO EQ",
            "STUDIO COMP",
            "DUCKER",
            "MULTI DELAY",
            "MULTI REVERB",
            "SATURATOR",
        ] {
            assert!(
                plan_contains_text(&studio_plan, name),
                "missing Studio FX {name}"
            );
        }

        // [PLUGIN] tab lists registered CLAP Instruments & Effects with INST/FX + QUARANTINED badges.
        let _ = update(&mut model, UiMsg::SetFxPickerTab(FxPickerTab::Plugin));
        let plugin_plan = view(&model.snapshot());
        assert_strict_band_and_zero_overlap(&plugin_plan);
        assert!(plan_contains_text(&plugin_plan, "ACID 303"));
        assert!(plan_contains_text(&plugin_plan, "TAPE ECHO"));
        assert!(plan_contains_text(&plugin_plan, "INST"));
        assert!(plan_contains_text(&plugin_plan, "FX"));
        assert!(plan_contains_text(&plugin_plan, "QUARANTINED"));

        // Assign ACID 303 via SelectorPush -> Track View bottom K1..K6 show its remote_controls!
        let _ = update(&mut model, UiMsg::SelectorPush);
        assert!(!model.fx_picker().open);
        assert_eq!(model.track(r0, t0).fx_slots[0].descriptor, Some(inst_id));
        let clap_trk_plan = view(&model.snapshot());
        assert_strict_band_and_zero_overlap(&clap_trk_plan);
        for lbl in ["CUTOFF", "RESO", "ENV MOD", "DECAY", "ACCENT", "SLIDE"] {
            assert!(
                plan_contains_text(&clap_trk_plan, lbl),
                "missing CLAP remote control label {lbl} on K1..K6"
            );
        }

        // Verify MISSING badge on missing CLAP slot.
        let fx2_target = FxSlotTarget::Track {
            rack: r0,
            track: t0,
            slot: 1,
        };
        model.dispatch(Command::SetClapSlotOpaqueState {
            target: fx2_target,
            plugin_id: "org.example.missing_synth".to_owned(),
            state: vec![9, 8, 7],
            missing: true,
        });
        let _ = update(&mut model, UiMsg::SelectTrackFxSlot(1));
        let missing_plan = view(&model.snapshot());
        assert!(plan_contains_text(&missing_plan, "MISSING"));
        assert_ne!(fx_id, inst_id);

        // Assign StudioEq on FX2 and verify real 32-bin FFT bar graph renders from TelemetrySnapshot::eq_spectrum.
        model.dispatch(Command::AssignFxSlot {
            target: fx2_target,
            descriptor: FxDescriptorId::STUDIO_EQ,
        });
        let snap = model.snapshot();
        let tel_zero = TelemetrySnapshot::from_snapshot(&snap);
        let plan_zero = view_with_telemetry(&snap, &tel_zero);
        let mut tel_active = tel_zero;
        tel_active.eq_spectrum = [0.75; 32];
        let plan_active = view_with_telemetry(&snap, &tel_active);
        assert_strict_band_and_zero_overlap(&plan_active);
        assert!(plan_contains_text(&plan_active, "STUDIO EQ · RESPONSE"));
        let fill_count = |p: &RenderPlan| {
            p.commands
                .iter()
                .filter(|c| matches!(c, DrawCmd::FillRect { .. }))
                .count()
        };
        assert_eq!(fill_count(&plan_active), fill_count(&plan_zero) + 32);
    }

    #[test]
    fn m2_wf14_arranger_visual_4x4_rack_mask_zero_hex_and_bar_controls() {
        let mut model = AppModel::new();
        let _ = update(&mut model, UiMsg::NavScreen(ScreenId::Arranger));

        // Tap [+ SECT] to add section 1, then [+ BAR] and [- BAR].
        let empty_plan = view(&model.snapshot());
        assert_strict_band_and_zero_overlap(&empty_plan);
        let add_pt =
            require_target_center(&empty_plan, UiMsg::ArrangerAddSection, "[+ SECT] button");
        let _ = update(&mut model, UiMsg::TouchDown(add_pt));
        assert_eq!(model.arranger().sections.len(), 1);
        assert_eq!(model.arranger().sections[0].bars, 4);

        let sec_plan = view(&model.snapshot());
        assert_strict_band_and_zero_overlap(&sec_plan);
        let plus_bar_pt = require_target_center(
            &sec_plan,
            UiMsg::ArrangerAdjustSectionBars {
                section: 0,
                delta: 1,
            },
            "[+ BAR] button",
        );
        let _ = update(&mut model, UiMsg::TouchDown(plus_bar_pt));
        assert_eq!(model.arranger().sections[0].bars, 5);

        let minus_bar_pt = require_target_center(
            &view(&model.snapshot()),
            UiMsg::ArrangerAdjustSectionBars {
                section: 0,
                delta: -1,
            },
            "[- BAR] button",
        );
        let _ = update(&mut model, UiMsg::TouchDown(minus_bar_pt));
        assert_eq!(model.arranger().sections[0].bars, 4);

        // Tap R01 and R16 cells in visual 4x4 rack mask grid.
        let r0 = RackId::from_const(0);
        let r15 = RackId::from_const(15);
        for rack in [r0, r15] {
            let p = view(&model.snapshot());
            let tile_pt = require_target_center(
                &p,
                UiMsg::ArrangerToggleRackMask { section: 0, rack },
                "Arranger rack tile",
            );
            let _ = update(&mut model, UiMsg::TouchDown(tile_pt));
        }
        assert!(model.arranger().sections[0].is_rack_enabled(r0));
        assert!(model.arranger().sections[0].is_rack_enabled(r15));

        let final_plan = view(&model.snapshot());
        assert_strict_band_and_zero_overlap(&final_plan);
        for cmd in &final_plan.commands {
            if let DrawCmd::TextLabel { text, .. } = cmd {
                assert!(
                    !text.contains("0x") && !text.contains("0X"),
                    "INV-V3-11 violation: raw hex string {text} on Arranger"
                );
            }
        }
    }

    #[test]
    fn m2_wf15_sampling_wave_editor_trim_norm_fade_rev_slice_scale() {
        let mut model = AppModel::new();
        model.dispatch(Command::WaveEditLoadBuffer {
            rack: RackId::from_const(0),
            track: sp16_core::TrackId::from_const(0),
            total_frames: 44_100,
        });
        let _ = update(&mut model, UiMsg::NavScreen(ScreenId::Sampling));

        // Toggle [REC] and [RESAMPLE] pills.
        let p0 = view(&model.snapshot());
        assert_strict_band_and_zero_overlap(&p0);
        let rec_pt = require_target_center(&p0, UiMsg::WaveEditToggleRecord, "[REC] button");
        let _ = update(&mut model, UiMsg::TouchDown(rec_pt));
        assert!(model.wave_edit().recording);

        let res_pt = require_target_center(
            &view(&model.snapshot()),
            UiMsg::WaveEditToggleResample,
            "[RESAMPLE] button",
        );
        let _ = update(&mut model, UiMsg::TouchDown(res_pt));
        assert!(model.wave_edit().resample_armed);

        // Execute all 6 Wave Edit actions: TRIM, NORM, FADE, REV, SLICE, SCALE.
        let p1 = view(&model.snapshot());
        let trim_pt = require_target_center(
            &p1,
            UiMsg::WaveEditTrim {
                start: 4_410,
                end: 39_690,
            },
            "[TRIM] button",
        );
        let _ = update(&mut model, UiMsg::TouchDown(trim_pt));
        assert_eq!(model.wave_edit().trim_start, 4_410);
        assert_eq!(model.wave_edit().trim_end, 39_690);

        let norm_pt =
            require_target_center(&view(&model.snapshot()), UiMsg::WaveEditNormalize, "[NORM]");
        let _ = update(&mut model, UiMsg::TouchDown(norm_pt));
        assert!(model.wave_edit().normalized);

        let fade_len = model.wave_edit().active_frames() / 16;
        let fade_pt = require_target_center(
            &view(&model.snapshot()),
            UiMsg::WaveEditFade {
                fade_in_frames: fade_len,
                fade_out_frames: fade_len,
            },
            "[FADE]",
        );
        let _ = update(&mut model, UiMsg::TouchDown(fade_pt));
        assert_eq!(model.wave_edit().fade_in_frames, fade_len);

        let rev_pt =
            require_target_center(&view(&model.snapshot()), UiMsg::WaveEditReverse, "[REV]");
        let _ = update(&mut model, UiMsg::TouchDown(rev_pt));
        assert!(model.wave_edit().reversed);

        let slice_pt = require_target_center(
            &view(&model.snapshot()),
            UiMsg::WaveEditAutoSlice,
            "[SLICE]",
        );
        let _ = update(&mut model, UiMsg::TouchDown(slice_pt));
        assert_eq!(model.wave_edit().slice_markers.len(), 8);

        let scale_pt = require_target_center(
            &view(&model.snapshot()),
            UiMsg::WaveEditScaleStep(25),
            "[SCALE]",
        );
        let _ = update(&mut model, UiMsg::TouchDown(scale_pt));
        assert_eq!(model.wave_edit().scale_pct, 125);

        let final_plan = view(&model.snapshot());
        assert_strict_band_and_zero_overlap(&final_plan);
        assert!(plan_contains_text(&final_plan, "REC: ON"));
        assert!(plan_contains_text(&final_plan, "RESAMPLE: ON"));
        assert!(plan_contains_text(&final_plan, "SLICES: 8"));
    }

    #[test]
    fn m2_wf16_prophet6_afs_panel_pin133_claim_release_and_k1_k4() {
        use sp16_model::Prophet6Owner;

        let mut model = AppModel::new();
        let _ = update(&mut model, UiMsg::NavScreen(ScreenId::FxBuses));
        let p0 = view(&model.snapshot());
        assert_strict_band_and_zero_overlap(&p0);
        assert!(plan_contains_text(&p0, "AFS: NONE"));
        assert!(plan_contains_text(&p0, "PROPHET-6 ANALOG FILTER"));
        assert!(plan_contains_text(&p0, "CUTOFF"));
        assert!(plan_contains_text(&p0, "RESO"));
        assert!(plan_contains_text(&p0, "DRIVE"));
        assert!(plan_contains_text(&p0, "HPF"));

        // Claim Master -> verify exclusive owner badge updates -> claim Track -> release.
        let claim_mst = require_target_center(
            &p0,
            UiMsg::Prophet6Claim(Prophet6Owner::Master),
            "[CLAIM MST]",
        );
        let _ = update(&mut model, UiMsg::TouchDown(claim_mst));
        assert_eq!(model.prophet6().owner, Prophet6Owner::Master);
        assert_eq!(model.prophet6().active_owner_count(), 1);
        assert!(plan_contains_text(&view(&model.snapshot()), "AFS: MASTER"));

        let claim_trk = require_target_center(
            &view(&model.snapshot()),
            UiMsg::Prophet6Claim(Prophet6Owner::Track(
                RackId::from_const(0),
                sp16_core::TrackId::from_const(0),
            )),
            "[CLAIM TRK]",
        );
        let _ = update(&mut model, UiMsg::TouchDown(claim_trk));
        assert_eq!(model.prophet6().active_owner_count(), 1);
        assert!(plan_contains_text(&view(&model.snapshot()), "AFS: R01·T01"));

        // Adjust K1 (CUTOFF) on FxBuses and reset via SHIFT + Tap K1.
        let _ = update(&mut model, UiMsg::TurnKnob { col: 0, delta: -10 });
        assert!(model.prophet6().cutoff < 1.0);
        let _ = update(&mut model, UiMsg::SetShift(true));
        let _ = update(&mut model, UiMsg::TapKnobCol(0));
        assert!((model.prophet6().cutoff - 1.0).abs() < 1e-6);

        let rel = require_target_center(&view(&model.snapshot()), UiMsg::Prophet6Release, "REL");
        let _ = update(&mut model, UiMsg::TouchDown(rel));
        assert_eq!(model.prophet6().owner, Prophet6Owner::None);
        assert!(model.prophet6().pin133_locked_zero);
    }

    #[test]
    fn m2_wf17_context_sheet_pro_dj_link_midi_settings_and_global_undo_panic() {
        use sp16_core::SurfaceAction;
        use sp16_model::{ContextAction, ModalSnapshot, Prophet6Owner};

        let mut model = AppModel::new();
        let r0 = RackId::from_const(0);
        let t0 = sp16_core::TrackId::from_const(0);
        model.dispatch(Command::SetTrackSample {
            rack: r0,
            track: t0,
            sample_id: Some("drums/kick.wav".to_owned()),
        });

        // SurfaceAction::OPEN_CONTEXT_SHEET -> ModalSnapshot::ContextSheet inside y: 52..416.
        let _ = update(
            &mut model,
            UiMsg::Surface(SurfaceAction::OPEN_CONTEXT_SHEET),
        );
        assert_eq!(
            model.snapshot().active_modal(),
            Some(ModalSnapshot::ContextSheet)
        );
        let ctx_plan = view(&model.snapshot());
        assert_strict_band_and_zero_overlap(&ctx_plan);
        for lbl in [
            "COPY TRACK",
            "PASTE TRACK",
            "CLEAR TRACK",
            "DUP RACK",
            "CLEAR PAT",
            "ASSIGN P6 AFS",
            "CLOSE",
        ] {
            assert!(
                plan_contains_text(&ctx_plan, lbl),
                "missing Context Sheet button {lbl}"
            );
        }

        // Tap [ASSIGN P6 AFS] -> assigns Prophet-6 to R01·T01 and closes sheet.
        let p6_pt = require_target_center(
            &ctx_plan,
            UiMsg::ExecuteContextAction(ContextAction::AssignProphet6),
            "[ASSIGN P6 AFS]",
        );
        let _ = update(&mut model, UiMsg::TouchDown(p6_pt));
        assert_eq!(model.prophet6().owner, Prophet6Owner::Track(r0, t0));
        assert!(!model.context_sheet().open);

        // SurfaceAction::GLOBAL_UNDO reverts the Prophet-6 claim cleanly.
        let _ = update(&mut model, UiMsg::Surface(SurfaceAction::GLOBAL_UNDO));
        assert_eq!(model.prophet6().owner, Prophet6Owner::None);

        // Pro DJ Link & MIDI Settings inside Utility -> MidiSync.
        let _ = update(&mut model, UiMsg::NavScreen(ScreenId::Utility));
        let _ = update(&mut model, UiMsg::SelectUtilityTab(UtilityTab::MidiSync));
        let midi_plan = view(&model.snapshot());
        assert_strict_band_and_zero_overlap(&midi_plan);
        assert!(plan_contains_text(&midi_plan, "SYNC GUARD: ON"));
        assert!(plan_contains_text(&midi_plan, "STAGE LOCK: OFF"));
        assert!(plan_contains_text(&midi_plan, "DIN IN: ON"));
        assert!(plan_contains_text(&midi_plan, "USB-B IN: ON"));
        assert!(plan_contains_text(&midi_plan, "CLOCK TX: OFF"));

        let sl_pt = require_target_center(&midi_plan, UiMsg::SetStageLock(true), "[STAGE LOCK]");
        let fx_sl = update(&mut model, UiMsg::TouchDown(sl_pt));
        assert!(fx_sl.save_config);
        assert!(model.pro_dj_link().stage_lock);
        assert!(plan_contains_text(
            &view(&model.snapshot()),
            "STAGE LOCK: ON"
        ));

        let clk_pt = require_target_center(&midi_plan, UiMsg::SetMidiClockTx(true), "[CLOCK TX]");
        let fx_clk = update(&mut model, UiMsg::TouchDown(clk_pt));
        assert!(fx_clk.save_config);
        assert!(model.midi().clock_tx);

        // SurfaceAction::GLOBAL_PANIC dispatches Command::GlobalPanic and sets request_panic.
        let _ = update(&mut model, UiMsg::TogglePlay);
        assert!(model.is_playing());
        let epoch_before = model.panic_epoch();
        let fx_panic = update(&mut model, UiMsg::Surface(SurfaceAction::GLOBAL_PANIC));
        assert!(fx_panic.request_panic);
        assert!(!model.is_playing());
        assert_eq!(model.panic_epoch(), epoch_before + 1);
    }

    #[test]
    fn m3_wf18_storage_lease_prj_and_p6_cal_wizard() {
        use sp16_model::{LaunchMode, ModelError, StorageLeasePhase, DEFAULT_PROPHET6_LAG_SAMPLES};

        let mut model = AppModel::new();
        let _ = update(&mut model, UiMsg::NavScreen(ScreenId::Utility));
        let _ = update(&mut model, UiMsg::SelectUtilityTab(UtilityTab::StorageUsb));

        // Initial Utility::StorageUsb view: LIVE MOUNTED, safety guard, CONCURRENT launch mode.
        let p0 = view(&model.snapshot());
        assert_strict_band_and_zero_overlap(&p0);
        assert!(plan_contains_text(&p0, "USB STOP LEASE: LIVE MOUNTED"));
        assert!(plan_contains_text(&p0, "FLASH PROTECTED · SAFE EJECT"));
        assert!(plan_contains_text(&p0, "LAUNCH: CONCURRENT"));
        assert!(plan_contains_text(&p0, "PRJ REPORT: NONE"));

        // Walk full StorageLease FSM via touch targets: [ENTER USB] -> [ADVANCE] x3 -> [RETURN LIVE].
        let enter_pt = require_target_center(&p0, UiMsg::StorageLeaseBegin, "[ENTER USB]");
        let _ = update(&mut model, UiMsg::TouchDown(enter_pt));
        assert_eq!(model.storage_lease().phase(), StorageLeasePhase::Quiescing);
        let p_q = view(&model.snapshot());
        assert_strict_band_and_zero_overlap(&p_q);
        assert!(plan_contains_text(&p_q, "USB STOP LEASE: QUIESCING"));

        for (expected_phase, expected_label) in [
            (StorageLeasePhase::Synced, "USB STOP LEASE: SYNCED"),
            (StorageLeasePhase::Unmounted, "USB STOP LEASE: UNMOUNTED"),
            (
                StorageLeasePhase::UsbExported,
                "USB STOP LEASE: USB EXPORTED",
            ),
        ] {
            let cur = view(&model.snapshot());
            let adv_pt = require_target_center(&cur, UiMsg::StorageLeaseAdvance, "[ADVANCE]");
            let _ = update(&mut model, UiMsg::TouchDown(adv_pt));
            assert_eq!(model.storage_lease().phase(), expected_phase);
            let next_plan = view(&model.snapshot());
            assert_strict_band_and_zero_overlap(&next_plan);
            assert!(plan_contains_text(&next_plan, expected_label));
        }

        let ret_pt = require_target_center(
            &view(&model.snapshot()),
            UiMsg::StorageLeaseReturnLive,
            "[RETURN LIVE]",
        );
        let _ = update(&mut model, UiMsg::TouchDown(ret_pt));
        assert_eq!(
            model.storage_lease().phase(),
            StorageLeasePhase::LiveMounted
        );
        assert!(plan_contains_text(
            &view(&model.snapshot()),
            "USB STOP LEASE: LIVE MOUNTED"
        ));

        // Export .prj while Concurrent -> warns about Concurrent downgrade and renders report summary.
        let exp_pt = require_target_center(
            &view(&model.snapshot()),
            UiMsg::RequestPrjExport,
            "[EXPORT .PRJ]",
        );
        let fx_exp = update(&mut model, UiMsg::TouchDown(exp_pt));
        assert!(fx_exp.request_prj_export);
        assert!(!fx_exp.request_prj_import);
        let rep_exp = model.last_prj_report();
        assert!(rep_exp.is_some());
        if let Some(rep) = rep_exp {
            assert_eq!(rep.exported_scenes, 16);
            assert_eq!(rep.exported_tracks, 256);
            assert!(!rep.warnings.is_empty());
        }
        let p_exp = view(&model.snapshot());
        assert_strict_band_and_zero_overlap(&p_exp);
        assert!(plan_contains_text(
            &p_exp,
            "PRJ REPORT: 16 SCENES · 256 TRK · 1 WARN"
        ));

        // Toggle LaunchMode via pill -> Exclusive -> back to Concurrent.
        let lm_pt = require_target_center(&p_exp, UiMsg::ToggleLaunchMode, "[LAUNCH]");
        let _ = update(&mut model, UiMsg::TouchDown(lm_pt));
        assert_eq!(model.launch_mode(), LaunchMode::Exclusive);
        assert!(plan_contains_text(
            &view(&model.snapshot()),
            "LAUNCH: EXCLUSIVE"
        ));
        let _ = update(&mut model, UiMsg::ToggleLaunchMode);
        assert_eq!(model.launch_mode(), LaunchMode::Concurrent);

        // Import .prj forces LaunchMode::Exclusive and emits request_prj_import effect.
        let imp_pt = require_target_center(
            &view(&model.snapshot()),
            UiMsg::RequestPrjImport,
            "[IMPORT .PRJ]",
        );
        let fx_imp = update(&mut model, UiMsg::TouchDown(imp_pt));
        assert!(fx_imp.request_prj_import);
        assert_eq!(model.launch_mode(), LaunchMode::Exclusive);
        assert!(plan_contains_text(
            &view(&model.snapshot()),
            "PRJ REPORT: 16 SCENES · 256 TRK · 0 WARN"
        ));

        // StageLock blocks PRJ import/export fail-closed.
        let _ = update(&mut model, UiMsg::SetStageLock(true));
        let fx_locked = update(&mut model, UiMsg::RequestPrjImport);
        assert!(!fx_locked.request_prj_import);
        assert_eq!(model.last_error(), Some(ModelError::StageLockActive));
        let _ = update(&mut model, UiMsg::SetStageLock(false));

        // Switch to Utility::SystemPower -> Analog Filter Calibration.
        let _ = update(&mut model, UiMsg::SelectUtilityTab(UtilityTab::SystemPower));
        let cal_ready = view(&model.snapshot());
        assert_strict_band_and_zero_overlap(&cal_ready);
        assert!(plan_contains_text(&cal_ready, "SYSTEM STATUS"));
        assert!(plan_contains_text(&cal_ready, "ANALOG FILTER: READY"));
        assert!(!plan_contains_text(&cal_ready, "PIN 133"));
        assert!(!plan_contains_text(&cal_ready, "180 DEG INV"));

        // Tap [CALIBRATE] -> emits real host RunProphet6PingCal effect (ZERO hardcoded -0.98!).
        let run_cal_pt =
            require_target_center(&cal_ready, UiMsg::RunProphet6PingCal, "[CALIBRATE]");
        let fx_ping = update(&mut model, UiMsg::TouchDown(run_cal_pt));
        assert!(fx_ping.request_prophet6_ping_cal);

        // Host measures real audio ping and feeds result into RunProphet6Calibration.
        let _ = update(
            &mut model,
            UiMsg::RunProphet6Calibration {
                lag_samples: DEFAULT_PROPHET6_LAG_SAMPLES,
                signed_corr: -0.96,
                polarity_ok: true,
            },
        );
        assert!(model.prophet6().calibration.calibrated);
        assert!(model.prophet6().calibration.inverted_polarity_ok);
        assert!(model.prophet6().pin133_locked_zero);

        let cal_pass = view(&model.snapshot());
        assert_strict_band_and_zero_overlap(&cal_pass);
        assert!(plan_contains_text(&cal_pass, "ANALOG FILTER: CALIBRATED"));
        assert!(!plan_contains_text(&cal_pass, "PIN 133"));

        // Positive correlation fails polarity check (no abs()) -> ANALOG FILTER: FAULT.
        let _ = update(
            &mut model,
            UiMsg::RunProphet6Calibration {
                lag_samples: 40,
                signed_corr: 0.95,
                polarity_ok: true,
            },
        );
        assert!(!model.prophet6().calibration.calibrated);
        let cal_fault = view(&model.snapshot());
        assert_strict_band_and_zero_overlap(&cal_fault);
        assert!(plan_contains_text(&cal_fault, "ANALOG FILTER: FAULT"));
        assert!(!plan_contains_text(&cal_fault, "PIN 133"));
    }

    #[test]
    fn m3_wf18_all_storage_lease_phases_and_p6_cal_states_geometry() {
        use sp16_core::SurfaceAction;
        use sp16_model::StorageLeasePhase;

        let mut model = AppModel::new();
        let _ = update(&mut model, UiMsg::NavScreen(ScreenId::Utility));
        let _ = update(&mut model, UiMsg::SelectUtilityTab(UtilityTab::StorageUsb));

        // Hardware USB STOP button (SurfaceAction::UsbSafeEject) enters QUIESCING.
        let _ = update(&mut model, UiMsg::Surface(SurfaceAction::UsbSafeEject));
        assert_eq!(model.storage_lease().phase(), StorageLeasePhase::Quiescing);

        // Advance through every phase including RECLAIMING and back to LIVE MOUNTED.
        let expected_sequence = [
            (StorageLeasePhase::Synced, "USB STOP LEASE: SYNCED"),
            (StorageLeasePhase::Unmounted, "USB STOP LEASE: UNMOUNTED"),
            (
                StorageLeasePhase::UsbExported,
                "USB STOP LEASE: USB EXPORTED",
            ),
            (StorageLeasePhase::Reclaiming, "USB STOP LEASE: RECLAIMING"),
            (
                StorageLeasePhase::LiveMounted,
                "USB STOP LEASE: LIVE MOUNTED",
            ),
        ];
        for (phase, badge) in expected_sequence {
            let _ = update(&mut model, UiMsg::StorageLeaseAdvance);
            assert_eq!(model.storage_lease().phase(), phase);
            let plan = view(&model.snapshot());
            assert_strict_band_and_zero_overlap(&plan);
            assert!(plan_contains_text(&plan, badge));
            assert!(plan_contains_text(&plan, "FLASH PROTECTED · SAFE EJECT"));
        }

        // Verify FAULTED phase snapshot rendering directly without mutating invariants.
        let mut fault_snap = model.snapshot();
        fault_snap
            .storage_lease
            .fail_closed("simulated media fault");
        assert_eq!(fault_snap.storage_lease.phase(), StorageLeasePhase::Faulted);
        let fault_plan = view(&fault_snap);
        assert_strict_band_and_zero_overlap(&fault_plan);
        assert!(plan_contains_text(&fault_plan, "USB STOP LEASE: FAULTED"));

        // Verify Utility::TouchCal remains 100% intact alongside M3 tabs.
        let _ = update(&mut model, UiMsg::SelectUtilityTab(UtilityTab::TouchCal));
        let tc_plan = view(&model.snapshot());
        assert_strict_band_and_zero_overlap(&tc_plan);
        assert_eq!(
            tc_plan.hit_test(TouchPoint::new_clamped(300, 200)),
            Some(UiMsg::StartTouchCal)
        );
    }

    #[test]
    fn wave2a_16ch_simultaneous_split_mixer_all_19_strips_and_fader_drag() {
        let mut model = AppModel::new();
        let mut ui = UiState::new();
        let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Mixer));
        assert_eq!(ui.mixer_mode, MixerViewMode::Split);

        let snap = model.snapshot();
        let tel = TelemetrySnapshot::from_snapshot(&snap);
        let plan = view_ui(&snap, &tel, &ui);
        assert_strict_band_and_zero_overlap(&plan);

        // Confirm ALL 16 Racks + ALL 16 Tracks + 3 Global Bus fader drag targets exist simultaneously (ZERO 1-8/9-16 paging!).
        let rack_faders = plan
            .drag_targets
            .iter()
            .filter(|d| matches!(d.kind, DragKind::RackFader(_)))
            .count();
        let track_faders = plan
            .drag_targets
            .iter()
            .filter(|d| matches!(d.kind, DragKind::TrackFader { .. }))
            .count();
        let bus_faders = plan
            .drag_targets
            .iter()
            .filter(|d| matches!(d.kind, DragKind::GlobalBusFader(_)))
            .count();
        assert_eq!(
            rack_faders, 16,
            "Split Mixer must render ALL 16 Racks simultaneously"
        );
        assert_eq!(
            track_faders, 16,
            "Split Mixer must render ALL 16 Tracks simultaneously"
        );
        assert_eq!(
            bus_faders, 3,
            "Split Mixer must render SND A, SND B, MST simultaneously"
        );
        assert!(
            !plan_contains_text(&plan, "9-16"),
            "ZERO 8-channel Mixer pagination allowed"
        );

        // Drag Rack 16 fader vertically -> real RackVolume update!
        let r16_drag = plan
            .drag_targets
            .iter()
            .find(|d| d.kind == DragKind::RackFader(RackId::from_const(15)))
            .copied();
        assert!(r16_drag.is_some());
        if let Some(dt) = r16_drag {
            let cx = (dt.rect.x + dt.rect.w as i16 / 2) as u16;
            let top_y = dt.rect.y as u16 + 2;
            let mid_y = (dt.rect.y + dt.rect.h as i16 / 2) as u16;
            let _ = update_ui(
                &mut model,
                &mut ui,
                UiMsg::TouchDown(TouchPoint::new_clamped(cx, mid_y)),
            );
            let _ = update_ui(
                &mut model,
                &mut ui,
                UiMsg::TouchMove(TouchPoint::new_clamped(cx, top_y)),
            );
            let _ = update_ui(
                &mut model,
                &mut ui,
                UiMsg::TouchUp(TouchPoint::new_clamped(cx, top_y)),
            );
            assert!(model.rack(RackId::from_const(15)).volume > 1.7);
        }

        // Verify zoom modes RACKS and TRACKS also show all 16 channels simultaneously with zero overlap.
        for mode in [MixerViewMode::Racks, MixerViewMode::Tracks] {
            let _ = update_ui(&mut model, &mut ui, UiMsg::SetMixerViewMode(mode));
            let s = model.snapshot();
            let t = TelemetrySnapshot::from_snapshot(&s);
            let p = view_ui(&s, &t, &ui);
            assert_strict_band_and_zero_overlap(&p);
            let count = p
                .drag_targets
                .iter()
                .filter(|d| matches!(d.kind, DragKind::RackFader(_) | DragKind::TrackFader { .. }))
                .count();
            assert_eq!(count, 16);
        }
    }

    #[test]
    fn wave2a_real_sequencer_motion_curve_euclid_adsr_lfo_keyboard_and_touch_strip() {
        let mut model = AppModel::new();
        let mut ui = UiState::new();
        let r0 = RackId::from_const(0);
        let t0 = sp16_core::TrackId::from_const(0);

        // 1. Sequencer: real TrackPatternData steps (zero fake step%4!), Motion curve drag, Euclid.
        let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Sequencer));
        assert_eq!(
            model
                .track(r0, t0)
                .pattern_or_default(0)
                .active_step_count(),
            0
        );
        let _ = update_ui(&mut model, &mut ui, UiMsg::ToggleSeqStep(3));
        assert!(model.track(r0, t0).pattern_or_default(0).steps[3].active);
        assert!(!model.track(r0, t0).pattern_or_default(0).steps[0].active);

        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::SetSeqSubmode(SeqSubmode::Motion),
        );
        let seq_plan = view_ui(
            &model.snapshot(),
            &TelemetrySnapshot::from_snapshot(&model.snapshot()),
            &ui,
        );
        assert_strict_band_and_zero_overlap(&seq_plan);
        let motion_drag = seq_plan
            .drag_targets
            .iter()
            .find(|d| matches!(d.kind, DragKind::MotionCurveLane { .. }))
            .copied();
        assert!(motion_drag.is_some());
        if let Some(md) = motion_drag {
            let pt = TouchPoint::new_clamped((md.rect.x + 20) as u16, (md.rect.y + 8) as u16);
            let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(pt));
            let _ = update_ui(&mut model, &mut ui, UiMsg::TouchUp(pt));
            assert!(model.track(r0, t0).pattern_or_default(0).motion_enabled[0]);
        }

        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::SetSeqSubmode(SeqSubmode::Euclid),
        );
        let _ = update_ui(&mut model, &mut ui, UiMsg::ApplyEuclidean);
        assert_eq!(
            model
                .track(r0, t0)
                .pattern_or_default(0)
                .active_step_count(),
            5
        );

        // 2. TrackView: real PCM Waveform, ADSR graph drag, LFO 8-shape graph, all DSP visualizers + K1..K6 KnobArcs.
        model.dispatch(Command::SetTrackWaveformPeaks {
            rack: r0,
            track: t0,
            peaks: vec![(-60, 80); 64],
        });
        let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::TrackView));
        let src_plan = view_ui(
            &model.snapshot(),
            &TelemetrySnapshot::from_snapshot(&model.snapshot()),
            &ui,
        );
        assert_strict_band_and_zero_overlap(&src_plan);
        assert!(src_plan
            .commands
            .iter()
            .any(|c| matches!(c, DrawCmd::Waveform { .. })));
        assert_eq!(
            src_plan
                .commands
                .iter()
                .filter(|c| matches!(c, DrawCmd::FooterSlider { .. }))
                .count(),
            6
        );
        assert_eq!(
            src_plan
                .commands
                .iter()
                .filter(|c| matches!(c, DrawCmd::KnobArc { .. }))
                .count(),
            0
        );

        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::SelectTrackChainNode(TrackChainNode::Adsr),
        );
        let adsr_plan = view_ui(
            &model.snapshot(),
            &TelemetrySnapshot::from_snapshot(&model.snapshot()),
            &ui,
        );
        assert_strict_band_and_zero_overlap(&adsr_plan);
        assert!(adsr_plan
            .commands
            .iter()
            .any(|c| matches!(c, DrawCmd::Polyline { .. })));

        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::SelectTrackChainNode(TrackChainNode::Lfo),
        );
        let _ = update_ui(&mut model, &mut ui, UiMsg::CycleLfoShape);
        let lfo_plan = view_ui(
            &model.snapshot(),
            &TelemetrySnapshot::from_snapshot(&model.snapshot()),
            &ui,
        );
        assert_strict_band_and_zero_overlap(&lfo_plan);
        assert!(lfo_plan
            .commands
            .iter()
            .any(|c| matches!(c, DrawCmd::Polyline { .. })));

        // 3. Hierarchical SampleBrowser + On-Screen SoftwareKeyboard search!
        let _ = update_ui(&mut model, &mut ui, UiMsg::OpenSampleBrowser);
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::OpenKeyboard(KeyboardTarget::BrowserSearch),
        );
        let kb_plan = view_ui(
            &model.snapshot(),
            &TelemetrySnapshot::from_snapshot(&model.snapshot()),
            &ui,
        );
        assert_strict_band_and_zero_overlap(&kb_plan);
        for ch in ['k', 'i', 'c', 'k'] {
            let _ = update_ui(&mut model, &mut ui, UiMsg::KeyboardChar(ch));
        }
        let _ = update_ui(&mut model, &mut ui, UiMsg::KeyboardSubmit);
        assert!(!ui.keyboard.open);
        assert_eq!(model.sample_browser().search_query, "kick");

        // 4. Touch Strip screen + live ribbon drag!
        let _ = update_ui(&mut model, &mut ui, UiMsg::OpenTouchStripScreen);
        let ts_plan = view_ui(
            &model.snapshot(),
            &TelemetrySnapshot::from_snapshot(&model.snapshot()),
            &ui,
        );
        assert_strict_band_and_zero_overlap(&ts_plan);
        assert!(ts_plan
            .drag_targets
            .iter()
            .any(|d| d.kind == DragKind::TouchStripBar));

        // 5. Utility -> Projects, Offline Render, CLAP Rescan!
        let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Utility));
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::SelectUtilityTab(UtilityTab::StorageUsb),
        );
        for sv in [
            UtilityStorageSubView::Projects,
            UtilityStorageSubView::OfflineRender,
        ] {
            let _ = update_ui(&mut model, &mut ui, UiMsg::SetUtilityStorageSubView(sv));
            let p = view_ui(
                &model.snapshot(),
                &TelemetrySnapshot::from_snapshot(&model.snapshot()),
                &ui,
            );
            assert_strict_band_and_zero_overlap(&p);
        }
        let fx_render = update_ui(&mut model, &mut ui, UiMsg::StartOfflineRender);
        assert!(fx_render.request_offline_render);

        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::SelectUtilityTab(UtilityTab::PluginsClap),
        );
        let fx_rescan = update_ui(&mut model, &mut ui, UiMsg::RescanClapPlugins);
        assert!(fx_rescan.request_clap_rescan);
    }

    #[test]
    fn wave2a_plock_cards_toggle_and_dualsplit_home_mute_symmetry_and_idle_redraw() {
        let mut model = AppModel::new();
        let mut ui = UiState::new();
        let r0 = RackId::from_const(0);
        let r1 = RackId::from_const(1);
        let t0 = sp16_core::TrackId::from_const(0);

        // 1. P-Lock card tap toggles real step.p_locks[i] via Command::SetStepPLock!
        let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Sequencer));
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::SetSeqSubmode(SeqSubmode::PLocks),
        );
        let _ = update_ui(&mut model, &mut ui, UiMsg::SelectSeqStep(2));
        let plock_plan = view_ui(
            &model.snapshot(),
            &TelemetrySnapshot::from_snapshot(&model.snapshot()),
            &ui,
        );
        assert_strict_band_and_zero_overlap(&plock_plan);
        let p0_pt = require_target_center(
            &plock_plan,
            UiMsg::ToggleStepPLock {
                step: 2,
                param_idx: 0,
            },
            "P-Lock card 0",
        );
        assert_eq!(
            model.track(r0, t0).pattern_or_default(0).steps[2].p_locks[0],
            None
        );
        let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(p0_pt));
        assert_eq!(
            model.track(r0, t0).pattern_or_default(0).steps[2].p_locks[0],
            Some(0.75)
        );
        let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(p0_pt));
        assert_eq!(
            model.track(r0, t0).pattern_or_default(0).steps[2].p_locks[0],
            None
        );

        // 2. DualSplit Home PadMode::Mute symmetry: left Rack tiles mute Racks, right Track tiles mute Tracks!
        let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Home));
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::Surface(sp16_core::SurfaceAction::ToggleMuteMode),
        );
        assert_eq!(model.focus().pad_mode, PadMode::Mute);
        let mute_home = view_ui(
            &model.snapshot(),
            &TelemetrySnapshot::from_snapshot(&model.snapshot()),
            &ui,
        );
        assert_strict_band_and_zero_overlap(&mute_home);
        let r2_mute_pt = require_target_center(
            &mute_home,
            UiMsg::ToggleRackMute(r1),
            "DualSplit Home Rack 2 mute target",
        );
        let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(r2_mute_pt));
        assert!(model.rack(r1).mute);

        // 3. Honest full_redraw: stateless view(&snap) & steady-state view_ui() emit full_redraw == false
        //    so FrameDiff can skip idle frames and compute minimal dirty rects!
        let steady_plan = view(&model.snapshot());
        assert!(!steady_plan.full_redraw);
        let _ = update_ui(&mut model, &mut ui, UiMsg::TogglePlay);
        let steady_ui_plan = view_ui(
            &model.snapshot(),
            &TelemetrySnapshot::from_snapshot(&model.snapshot()),
            &ui,
        );
        assert!(!steady_ui_plan.full_redraw);
    }

    #[test]
    fn utility_hub_and_all_15_subpages_render_cleanly() {
        let mut model = AppModel::new();
        let _ = update(&mut model, UiMsg::NavScreen(ScreenId::Utility));
        let pages = core::iter::once(UtilityPage::Hub).chain(UtilityPage::ALL_SUBPAGES);
        for page in pages {
            let mut ui = UiState::from_snapshot(&model.snapshot());
            ui.utility_page = page;
            let plan = view_ui(
                &model.snapshot(),
                &TelemetrySnapshot::from_snapshot(&model.snapshot()),
                &ui,
            );
            assert_eq!(plan.active_screen, ScreenId::Utility);
            assert_plan_invariants(&plan);
            assert!(
                !plan.hit_targets.is_empty(),
                "no hit targets for {:?}",
                page
            );
        }
    }

    #[test]
    fn polish_pass_global_bus_mixer_adsr_home_and_browser_labels() {
        let mut model = AppModel::new();
        let mut ui = UiState::default();

        // 1 & 2. Mixer global bus labels (`S-A`, `S-B`, `MST`) and dedicated GlobalBusFader drag
        let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Mixer));
        let mix_snap = model.snapshot();
        let mix_plan = view_ui(&mix_snap, &TelemetrySnapshot::from_snapshot(&mix_snap), &ui);
        assert!(plan_contains_text(&mix_plan, "SND A"));
        assert!(plan_contains_text(&mix_plan, "SND B"));
        assert!(plan_contains_text(&mix_plan, "MST"));
        assert!(plan_contains_text(&mix_plan, "SND A: POST"));
        assert!(plan_contains_text(&mix_plan, "SND B: POST"));

        let knob0_before = model.knobs()[0].value;
        for (bus, expected_idx) in [
            (GlobalBusId::SendA, 0u8),
            (GlobalBusId::SendB, 1u8),
            (GlobalBusId::Master, 2u8),
        ] {
            let dt = mix_plan
                .drag_targets
                .iter()
                .find(|d| d.kind == DragKind::GlobalBusFader(bus))
                .copied();
            assert!(dt.is_some());
            if let Some(target) = dt {
                let cx = (target.rect.x + target.rect.w as i16 / 2) as u16;
                let y_down = (target.rect.y + target.rect.h as i16 / 2) as u16;
                let y_move = (target.rect.y + target.rect.h as i16 - 4) as u16;
                let _ = update_ui(
                    &mut model,
                    &mut ui,
                    UiMsg::TouchDown(TouchPoint::new_clamped(cx, y_down)),
                );
                let _ = update_ui(
                    &mut model,
                    &mut ui,
                    UiMsg::TouchMove(TouchPoint::new_clamped(cx, y_move)),
                );
                let _ = update_ui(
                    &mut model,
                    &mut ui,
                    UiMsg::TouchUp(TouchPoint::new_clamped(cx, y_move)),
                );
                let cur = match expected_idx {
                    0 => model.send_a_vol(),
                    1 => model.send_b_vol(),
                    _ => model.master_vol(),
                };
                assert!(
                    cur < 25,
                    "bus {expected_idx} should drag near bottom, got {cur}"
                );
            }
        }
        assert_eq!(
            model.knobs()[0].value,
            knob0_before,
            "GlobalBusFader must never mutate Home knob 0"
        );

        // 3. ADSR graph reserves top 26 px for caption; A/H/D/S badges sit >= graph.y + 30 even at sustain == 100%
        let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::TrackView));
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::SelectTrackChainNode(TrackChainNode::Adsr),
        );
        let mut adsr = model.track(RackId::ZERO, sp16_core::TrackId::ZERO).adsr;
        adsr.sustain = 1.0;
        model.dispatch(Command::SetTrackAdsr {
            rack: RackId::ZERO,
            track: sp16_core::TrackId::ZERO,
            adsr,
        });
        let adsr_snap = model.snapshot();
        let adsr_plan = view_ui(
            &adsr_snap,
            &TelemetrySnapshot::from_snapshot(&adsr_snap),
            &ui,
        );
        let adsr_graph = adsr_plan
            .drag_targets
            .iter()
            .find(|d| d.kind == DragKind::AdsrGraph)
            .map(|d| d.rect);
        assert!(adsr_graph.is_some());
        if let Some(g) = adsr_graph {
            let mut found_badges = 0u8;
            for cmd in &adsr_plan.commands {
                if let DrawCmd::StyledText { rect, text, .. } = cmd {
                    if matches!(text.as_str(), "A" | "H" | "D" | "S" | "R") {
                        found_badges += 1;
                        assert!(
                            rect.y >= g.y + 30,
                            "ADSR badge {text} at y={} must be >= graph.y+30 ({})",
                            rect.y,
                            g.y + 30
                        );
                    }
                }
            }
            assert_eq!(found_badges, 5);
        }

        // 4. Home DualSplit right-pane track name rect leaves clean breathing room before right-edge stereo VU meter
        let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Home));
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::SetHomeViewMode(HomeViewMode::DualSplit),
        );
        model.dispatch(Command::SetTrackSample {
            rack: RackId::ZERO,
            track: sp16_core::TrackId::from_const(3),
            sample_id: Some("samples/HAT_CLOSED_LONG.wav".to_owned()),
        });
        let home_snap = model.snapshot();
        let home_plan = view_ui(
            &home_snap,
            &TelemetrySnapshot::from_snapshot(&home_snap),
            &ui,
        );
        let name_rect = home_plan.commands.iter().find_map(|cmd| match cmd {
            DrawCmd::StyledText { rect, text, .. } if text.starts_with("HAT_CLOSE") => Some(*rect),
            _ => None,
        });
        assert!(name_rect.is_some());
        if let Some(nr) = name_rect {
            // Tile width 92 -> meter starts at tile_x + 83; text rect starts at tile_x + 4, width 64 -> right = tile_x + 68 (15 px clear!)
            assert_eq!(nr.w, 64);
        }

        // 5. SampleBrowser K1 VOLUME renders crisp "EMMC" / "USB" (never truncated "INTERNAL")
        let _ = update_ui(&mut model, &mut ui, UiMsg::OpenSampleBrowser);
        let br_snap = model.snapshot();
        let br_plan = view_ui(&br_snap, &TelemetrySnapshot::from_snapshot(&br_snap), &ui);
        assert!(plan_contains_text(&br_plan, "EMMC"));
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::SetBrowserStorageRoot(sp16_model::BrowserStorageRoot::Usb),
        );
        let br_usb_snap = model.snapshot();
        let br_usb_plan = view_ui(
            &br_usb_snap,
            &TelemetrySnapshot::from_snapshot(&br_usb_snap),
            &ui,
        );
        assert!(plan_contains_text(&br_usb_plan, "USB"));
    }

    #[test]
    fn sixteen_ui_console_chrome_footer_and_mixer_primitives() {
        let mut model = AppModel::new();
        let mut ui = UiState::new();
        model.dispatch(Command::TogglePlay);

        // 1. Home: 2-row 52 px chrome includes Document icon + 6 FooterSlider columns + 0 KnobArc circles
        let home_snap = model.snapshot();
        let home_plan = view_ui(
            &home_snap,
            &TelemetrySnapshot::from_snapshot(&home_snap),
            &ui,
        );
        assert_strict_band_and_zero_overlap(&home_plan);
        assert!(home_plan.commands.iter().any(|c| matches!(
            c,
            DrawCmd::Icon {
                icon: UiIcon::Document,
                ..
            }
        )));
        assert_eq!(
            home_plan
                .commands
                .iter()
                .filter(|c| matches!(c, DrawCmd::FooterSlider { .. }))
                .count(),
            6
        );
        assert_eq!(
            home_plan
                .commands
                .iter()
                .filter(|c| matches!(c, DrawCmd::KnobArc { .. }))
                .count(),
            0
        );
        assert!(!plan_contains_text(&home_plan, "K1 "));
        assert!(!plan_contains_text(&home_plan, "R01 R01"));

        // 2. Split Mixer emits 35 ConsoleFader (16 Racks + 16 Tracks + 3 Global),
        //    70 LedMeter (dual L/R per channel), and 6 FooterSlider.
        let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Mixer));
        let mix_snap = model.snapshot();
        let mix_plan = view_ui(&mix_snap, &TelemetrySnapshot::from_snapshot(&mix_snap), &ui);
        assert_strict_band_and_zero_overlap(&mix_plan);
        assert_eq!(
            mix_plan
                .commands
                .iter()
                .filter(|c| matches!(c, DrawCmd::ConsoleFader { .. }))
                .count(),
            35
        );
        assert_eq!(
            mix_plan
                .commands
                .iter()
                .filter(|c| matches!(c, DrawCmd::LedMeter { .. }))
                .count(),
            70
        );
        assert_eq!(
            mix_plan
                .commands
                .iter()
                .filter(|c| matches!(c, DrawCmd::FooterSlider { .. }))
                .count(),
            6
        );

        // Mixer Tracks render plan contains >= 16 LedMeter commands and M/S buttons.
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::SetMixerViewMode(MixerViewMode::Tracks),
        );
        let tracks_snap = model.snapshot();
        let tracks_plan = view_ui(
            &tracks_snap,
            &TelemetrySnapshot::from_snapshot(&tracks_snap),
            &ui,
        );
        assert!(
            tracks_plan
                .commands
                .iter()
                .filter(|c| matches!(c, DrawCmd::LedMeter { .. }))
                .count()
                >= 16
        );
        assert!(tracks_plan.commands.iter().any(|c| matches!(
            c,
            DrawCmd::StyledText { text, .. } if text == "M"
        )));
        assert!(tracks_plan.commands.iter().any(|c| matches!(
            c,
            DrawCmd::StyledText { text, .. } if text == "S"
        )));
    }

    #[test]
    fn pass5_pass6_utility_frame_and_live_bpm_scale_popups() {
        let mut model = AppModel::new();
        let mut ui = UiState::default();

        // 1. Utility floating console frame + left-rail vector icons + X close button
        let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Utility));
        let util_snap = model.snapshot();
        let util_plan = view_ui(
            &util_snap,
            &TelemetrySnapshot::from_snapshot(&util_snap),
            &ui,
        );
        assert_strict_band_and_zero_overlap(&util_plan);
        assert!(plan_contains_text(&util_plan, "UTILITY"));
        let util_close_pt = require_target_center(
            &util_plan,
            UiMsg::NavScreen(ScreenId::Home),
            "Utility X close button",
        );
        let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(util_close_pt));
        assert_eq!(model.active_screen(), ScreenId::Home);

        // 2. Header BPM card opens floating BpmQuantizePopup
        let home_snap = model.snapshot();
        let home_plan = view_ui(
            &home_snap,
            &TelemetrySnapshot::from_snapshot(&home_snap),
            &ui,
        );
        let bpm_hdr_pt = require_target_center(&home_plan, UiMsg::OpenBpmPopup, "Header BPM card");
        let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(bpm_hdr_pt));
        assert!(ui.bpm_popup_open);

        let bpm_snap = model.snapshot();
        let bpm_plan = view_ui(&bpm_snap, &TelemetrySnapshot::from_snapshot(&bpm_snap), &ui);
        assert_plan_invariants(&bpm_plan);
        assert_strict_band_and_zero_overlap(&bpm_plan);
        assert!(plan_contains_text(&bpm_plan, "BPM / QUANTIZE"));
        assert!(plan_contains_text(&bpm_plan, "QUANTIZE"));
        assert!(plan_contains_text(&bpm_plan, "RACK LAUNCH"));

        // Hit-test BPM [+] nudge (+1.0 BPM), Quantize 1/8 (idx 5), Rack Launch BEAT (idx 2), and X close
        let bpm_before = model.bpm_x100();
        let plus_pt = require_target_center(&bpm_plan, UiMsg::AdjustBpm(100), "BPM popup + button");
        let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(plus_pt));
        assert_eq!(model.bpm_x100(), bpm_before + 100);

        let q_pt = require_target_center(
            &bpm_plan,
            UiMsg::SetRecordQuantize(5),
            "BPM popup 1/8 quantize button",
        );
        let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(q_pt));
        assert_eq!(ui.bpm_quantize_idx, 5);

        let rl_pt = require_target_center(
            &bpm_plan,
            UiMsg::SetRackLaunchQuantize(2),
            "BPM popup BEAT rack launch button",
        );
        let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(rl_pt));
        assert_eq!(ui.bpm_rack_launch_idx, 2);

        assert_eq!(
            bpm_plan.hit_test(TouchPoint::new_clamped(724, 55)),
            Some(UiMsg::CloseBpmPopup)
        );
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::TouchDown(TouchPoint::new_clamped(724, 55)),
        );
        assert!(!ui.bpm_popup_open);

        // 3. ScalePickerPopup opens, renders cleanly, selects Dorian, and closes cleanly
        let _ = update_ui(&mut model, &mut ui, UiMsg::OpenScalePopup);
        assert!(ui.scale_popup_open);
        let sc_snap = model.snapshot();
        let sc_plan = view_ui(&sc_snap, &TelemetrySnapshot::from_snapshot(&sc_snap), &ui);
        assert_plan_invariants(&sc_plan);
        assert_strict_band_and_zero_overlap(&sc_plan);
        assert!(plan_contains_text(&sc_plan, "SCALE"));
        assert!(plan_contains_text(&sc_plan, "CHROMATIC"));
        assert!(plan_contains_text(&sc_plan, "DORIAN"));

        // In the 4x4 16-scale grid, (320, 245) selects Lydian cleanly
        assert_eq!(
            sc_plan.hit_test(TouchPoint::new_clamped(320, 245)),
            Some(UiMsg::SelectScaleType(sp16_model::ScaleType::Lydian))
        );
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::TouchDown(TouchPoint::new_clamped(320, 245)),
        );
        assert_eq!(model.scale_chord().scale, sp16_model::ScaleType::Lydian);
        assert!(!ui.scale_popup_open);

        // Re-open and close via X button
        let _ = update_ui(&mut model, &mut ui, UiMsg::OpenScalePopup);
        let sc_snap2 = model.snapshot();
        let sc_plan2 = view_ui(&sc_snap2, &TelemetrySnapshot::from_snapshot(&sc_snap2), &ui);
        let sc_close_pt =
            require_target_center(&sc_plan2, UiMsg::CloseScalePopup, "Scale popup X close");
        let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(sc_close_pt));
        assert!(!ui.scale_popup_open);
    }

    #[test]
    fn pass9_preset_browser_and_project_floating_modals() {
        use sp16_model::{FxDescriptorId, PresetEntry};

        let mut model = AppModel::new();
        let mut ui = UiState::default();
        model.dispatch(Command::SetFxPresetsList(vec![PresetEntry {
            filename: "Dub_Tape.preset".to_owned(),
            name: "DUB TAPE".to_owned(),
            category: "DELAY".to_owned(),
            descriptor: FxDescriptorId::STUDIO_MULTI_DELAY,
            plugin_id: None,
        }]));

        // 1. TrackView DEVICE FX [PRESET] button opens floating Preset Browser modal.
        let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::TrackView));
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::SelectTrackChainNode(TrackChainNode::Fx1),
        );
        let trk_snap = model.snapshot();
        let trk_plan = view_ui(&trk_snap, &TelemetrySnapshot::from_snapshot(&trk_snap), &ui);
        let preset_btn_pt = require_target_center(
            &trk_plan,
            UiMsg::OpenPresetPopup,
            "DEVICE FX [PRESET] button",
        );
        let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(preset_btn_pt));
        assert!(ui.preset_popup_open);

        let snap = model.snapshot();
        let plan = view_ui(&snap, &TelemetrySnapshot::from_snapshot(&snap), &ui);
        assert_plan_invariants(&plan);
        assert_strict_band_and_zero_overlap(&plan);
        for label in [
            "PRESETS",
            "FACTORY",
            "CURRENT PRESET",
            "LOAD",
            "SAVE",
            "SAVE AS...",
            "RENAME...",
            "DELETE...",
            "Turn to browse · push or tap loads · BACK closes",
        ] {
            assert!(
                plan_contains_text(&plan, label),
                "missing preset modal text {label}"
            );
        }

        // Select user preset row, then hit LOAD -> applies preset & closes popup.
        let row1_pt = require_target_center(&plan, UiMsg::SelectPresetIndex(1), "user preset row");
        let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(row1_pt));
        assert_eq!(ui.preset_selected_idx, 1);
        let sel_snap = model.snapshot();
        let sel_plan = view_ui(&sel_snap, &TelemetrySnapshot::from_snapshot(&sel_snap), &ui);
        assert!(plan_contains_text(&sel_plan, "DUB TAPE"));

        let load_pt =
            require_target_center(&sel_plan, UiMsg::LoadSelectedPreset, "Preset LOAD button");
        let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(load_pt));
        assert!(!ui.preset_popup_open);
        let r0 = RackId::from_const(0);
        let t0 = sp16_core::TrackId::from_const(0);
        let slot_idx = usize::from(model.track(r0, t0).selected_fx_slot.min(2));
        assert_eq!(
            model.track(r0, t0).fx_slots[slot_idx].descriptor,
            Some(FxDescriptorId::STUDIO_MULTI_DELAY)
        );

        // Re-open, hit SAVE (closes cleanly), re-open and close via X.
        let _ = update_ui(&mut model, &mut ui, UiMsg::OpenPresetPopup);
        let save_snap = model.snapshot();
        let save_plan = view_ui(
            &save_snap,
            &TelemetrySnapshot::from_snapshot(&save_snap),
            &ui,
        );
        let save_pt =
            require_target_center(&save_plan, UiMsg::SaveSelectedPreset, "Preset SAVE button");
        let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(save_pt));
        assert!(!ui.preset_popup_open);

        let _ = update_ui(&mut model, &mut ui, UiMsg::OpenPresetPopup);
        let close_snap = model.snapshot();
        let close_plan = view_ui(
            &close_snap,
            &TelemetrySnapshot::from_snapshot(&close_snap),
            &ui,
        );
        let preset_close_pt =
            require_target_center(&close_plan, UiMsg::ClosePresetPopup, "Preset popup X close");
        let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(preset_close_pt));
        assert!(!ui.preset_popup_open);

        // BACK consumes and closes the preset modal without navigating.
        let _ = update_ui(&mut model, &mut ui, UiMsg::OpenPresetPopup);
        let _ = update_ui(&mut model, &mut ui, UiMsg::NavigateBack);
        assert!(!ui.preset_popup_open);
        assert_eq!(model.active_screen(), ScreenId::TrackView);

        // 2. Top-left [Doc] button opens floating PROJECT modal.
        let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Home));
        let home_snap = model.snapshot();
        let home_plan = view_ui(
            &home_snap,
            &TelemetrySnapshot::from_snapshot(&home_snap),
            &ui,
        );
        let doc_pt =
            require_target_center(&home_plan, UiMsg::OpenProjectPopup, "top-left [Doc] button");
        let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(doc_pt));
        assert!(ui.project_popup_open);

        let proj_snap = model.snapshot();
        let proj_plan = view_ui(
            &proj_snap,
            &TelemetrySnapshot::from_snapshot(&proj_snap),
            &ui,
        );
        assert_plan_invariants(&proj_plan);
        assert_strict_band_and_zero_overlap(&proj_plan);
        for label in [
            "PROJECT",
            "CURRENT PROJECT",
            "CREATE NEW",
            "OPEN",
            "SAVE",
            "SAVE AS",
            "DELETE",
            "SAVE AS PACKAGE",
            "RENDER AUDIO",
            "EXPORT RACK",
            "IMPORT RACK",
        ] {
            assert!(
                plan_contains_text(&proj_plan, label),
                "missing project modal text {label}"
            );
        }

        let create_pt = require_target_center(
            &proj_plan,
            UiMsg::OpenKeyboard(KeyboardTarget::ProjectNew),
            "CREATE NEW card",
        );
        assert_eq!(
            proj_plan.hit_test(create_pt),
            Some(UiMsg::OpenKeyboard(KeyboardTarget::ProjectNew))
        );
        let open_pt = require_target_center(&proj_plan, UiMsg::ProjectOpenSelected, "OPEN card");
        assert_eq!(
            proj_plan.hit_test(open_pt),
            Some(UiMsg::ProjectOpenSelected)
        );
        let save_card_pt =
            require_target_center(&proj_plan, UiMsg::ProjectSaveCurrent, "SAVE card");
        assert_eq!(
            proj_plan.hit_test(save_card_pt),
            Some(UiMsg::ProjectSaveCurrent)
        );
        let delete_pt =
            require_target_center(&proj_plan, UiMsg::ProjectDeleteSelected, "DELETE card");
        assert_eq!(
            proj_plan.hit_test(delete_pt),
            Some(UiMsg::ProjectDeleteSelected)
        );
        let exp_pt = require_target_center(&proj_plan, UiMsg::RequestPrjExport, "EXPORT RACK card");
        assert_eq!(proj_plan.hit_test(exp_pt), Some(UiMsg::RequestPrjExport));
        let imp_pt = require_target_center(&proj_plan, UiMsg::RequestPrjImport, "IMPORT RACK card");
        assert_eq!(proj_plan.hit_test(imp_pt), Some(UiMsg::RequestPrjImport));

        let close_pt = require_target_center(
            &proj_plan,
            UiMsg::CloseProjectPopup,
            "Project popup X close",
        );
        let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(close_pt));
        assert!(!ui.project_popup_open);

        // BACK closes project modal without navigating; NavScreen also resets both flags.
        let _ = update_ui(&mut model, &mut ui, UiMsg::OpenProjectPopup);
        let _ = update_ui(&mut model, &mut ui, UiMsg::NavigateBack);
        assert!(!ui.project_popup_open);
        assert_eq!(model.active_screen(), ScreenId::Home);

        let _ = update_ui(&mut model, &mut ui, UiMsg::OpenProjectPopup);
        let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Mixer));
        assert!(!ui.project_popup_open);
        assert_eq!(model.active_screen(), ScreenId::Mixer);

        let _ = update_ui(&mut model, &mut ui, UiMsg::OpenPresetPopup);
        let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Home));
        assert!(!ui.preset_popup_open);
    }

    fn compact_target_center(plan: &RenderPlan, expected: UiMsg) -> TouchPoint {
        let found = plan.compact_hit_targets.iter().rev().find_map(|t| {
            if t.action == expected {
                let cx = (t.rect.x + (t.rect.w as i16) / 2) as u16;
                let cy = (t.rect.y + (t.rect.h as i16) / 2) as u16;
                Some(TouchPoint::new_clamped(cx, cy))
            } else {
                None
            }
        });
        assert!(found.is_some(), "missing compact target {expected:?}");
        found.unwrap_or(TouchPoint::new_clamped(0, 0))
    }

    #[test]
    fn pass10_sidechain_strip_confirm_and_toast_overlays() {
        let mut model = AppModel::new();
        let mut ui = UiState::default();

        // 1. SIDECHAIN SOURCE floating vertical list modal.
        let _ = update_ui(&mut model, &mut ui, UiMsg::OpenSidechainPopup);
        assert!(ui.sidechain_popup_open);
        let snap = model.snapshot();
        let plan = view_ui(&snap, &TelemetrySnapshot::from_snapshot(&snap), &ui);
        assert_plan_invariants(&plan);
        assert_strict_band_and_zero_overlap(&plan);
        assert!(plan.full_redraw);
        for label in ["SIDECHAIN SOURCE", "OFF", "T01", "T08", "T09", "T16"] {
            assert!(
                plan_contains_text(&plan, label),
                "missing sidechain popup text {label}"
            );
        }
        let close_pt =
            require_target_center(&plan, UiMsg::CloseSidechainPopup, "sidechain popup X close");
        assert_eq!(plan.hit_test(close_pt), Some(UiMsg::CloseSidechainPopup));
        let row_pt = compact_target_center(&plan, UiMsg::SelectSidechainSource(5));
        assert_eq!(plan.hit_test(row_pt), Some(UiMsg::SelectSidechainSource(5)));
        let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(row_pt));
        assert_eq!(ui.sidechain_source_idx, 5);
        assert!(!ui.sidechain_popup_open);
        let r0 = RackId::from_const(0);
        let t0 = sp16_core::TrackId::from_const(0);
        assert_eq!(model.track(r0, t0).sidechain_source, Some((0, 4)));

        let _ = update_ui(&mut model, &mut ui, UiMsg::OpenSidechainPopup);
        let snap = model.snapshot();
        let plan = view_ui(&snap, &TelemetrySnapshot::from_snapshot(&snap), &ui);
        let close_pt = require_target_center(
            &plan,
            UiMsg::CloseSidechainPopup,
            "sidechain popup X close (reopen)",
        );
        let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(close_pt));
        assert!(!ui.sidechain_popup_open);

        // BACK closes sidechain popup without navigating.
        let _ = update_ui(&mut model, &mut ui, UiMsg::OpenSidechainPopup);
        let _ = update_ui(&mut model, &mut ui, UiMsg::NavigateBack);
        assert!(!ui.sidechain_popup_open);
        assert_eq!(model.active_screen(), ScreenId::Home);

        // 2. TOUCH STRIP PARAMETER floating grouped list modal.
        let _ = update_ui(&mut model, &mut ui, UiMsg::OpenStripParamPopup);
        assert!(ui.strip_param_popup_open);
        let snap = model.snapshot();
        let plan = view_ui(&snap, &TelemetrySnapshot::from_snapshot(&snap), &ui);
        assert_plan_invariants(&plan);
        assert_strict_band_and_zero_overlap(&plan);
        assert!(plan.full_redraw);
        for label in [
            "SELECT PARAMETER",
            "PAN",
            "SEND A",
            "SEND B",
            "PITCH",
            "CUTOFF",
            "RESONANCE",
            "AMP DECAY",
            "FX MIX",
        ] {
            assert!(
                plan_contains_text(&plan, label),
                "missing strip param popup text {label}"
            );
        }
        let close_pt = require_target_center(
            &plan,
            UiMsg::CloseStripParamPopup,
            "strip param popup X close",
        );
        assert_eq!(plan.hit_test(close_pt), Some(UiMsg::CloseStripParamPopup));
        let fx_row_pt = compact_target_center(&plan, UiMsg::SelectStripParam(7));
        assert_eq!(plan.hit_test(fx_row_pt), Some(UiMsg::SelectStripParam(7)));
        let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(fx_row_pt));
        assert_eq!(ui.strip_param_idx, 7);
        assert!(!ui.strip_param_popup_open);

        let _ = update_ui(&mut model, &mut ui, UiMsg::OpenStripParamPopup);
        let snap = model.snapshot();
        let plan = view_ui(&snap, &TelemetrySnapshot::from_snapshot(&snap), &ui);
        let close_pt = require_target_center(
            &plan,
            UiMsg::CloseStripParamPopup,
            "strip param popup X close (reopen)",
        );
        let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(close_pt));
        assert!(!ui.strip_param_popup_open);

        // 3. CONFIRM ACTION centered dialog over dimmed scrim.
        for kind in ConfirmDialogKind::ALL {
            let _ = update_ui(&mut model, &mut ui, UiMsg::OpenConfirmDialog(kind));
            assert_eq!(ui.confirm_dialog, Some(kind));
            let snap = model.snapshot();
            let plan = view_ui(&snap, &TelemetrySnapshot::from_snapshot(&snap), &ui);
            assert_plan_invariants(&plan);
            assert_strict_band_and_zero_overlap(&plan);
            assert!(plan.full_redraw);
            assert!(plan_contains_text(&plan, kind.title()));
            assert!(plan_contains_text(&plan, kind.message()));
            assert!(plan_contains_text(&plan, "CANCEL"));
            assert!(plan_contains_text(&plan, "CONFIRM"));
            let cancel_pt =
                require_target_center(&plan, UiMsg::CancelConfirmDialog, "confirm CANCEL");
            assert_eq!(plan.hit_test(cancel_pt), Some(UiMsg::CancelConfirmDialog));
            let confirm_pt =
                require_target_center(&plan, UiMsg::AcceptConfirmDialog, "confirm CONFIRM");
            assert_eq!(plan.hit_test(confirm_pt), Some(UiMsg::AcceptConfirmDialog));
            let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(confirm_pt));
            assert_eq!(ui.confirm_dialog, None);
        }
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::OpenConfirmDialog(ConfirmDialogKind::DeleteTrack),
        );
        let snap = model.snapshot();
        let plan = view_ui(&snap, &TelemetrySnapshot::from_snapshot(&snap), &ui);
        let cancel_pt = require_target_center(&plan, UiMsg::CancelConfirmDialog, "cancel button");
        let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(cancel_pt));
        assert_eq!(ui.confirm_dialog, None);

        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::OpenConfirmDialog(ConfirmDialogKind::DeleteProject),
        );
        let _ = update_ui(&mut model, &mut ui, UiMsg::NavigateBack);
        assert_eq!(ui.confirm_dialog, None);

        // 4. NON-BLOCKING TOAST BANNER (header targets stay live underneath).
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::ShowToast("TRACK COPIED".to_owned(), 1),
        );
        assert_eq!(ui.toast_message.as_deref(), Some("TRACK COPIED"));
        assert_eq!(ui.toast_kind, 1);
        let snap = model.snapshot();
        let plan = view_ui(&snap, &TelemetrySnapshot::from_snapshot(&snap), &ui);
        assert_plan_invariants(&plan);
        assert_strict_band_and_zero_overlap(&plan);
        assert!(plan.full_redraw);
        assert!(plan_contains_text(&plan, "TRACK COPIED"));
        assert_eq!(
            plan.hit_test(TouchPoint::new_clamped(420, 40)),
            Some(UiMsg::NavScreen(ScreenId::FxBuses))
        );
        let _ = update_ui(&mut model, &mut ui, UiMsg::DismissToast);
        assert!(ui.toast_message.is_none());
        assert_eq!(ui.toast_kind, 0);

        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::ShowToast("CHECK STORAGE".to_owned(), 99),
        );
        assert_eq!(ui.toast_kind, 3);
        let snap = model.snapshot();
        let plan = view_ui(&snap, &TelemetrySnapshot::from_snapshot(&snap), &ui);
        assert!(plan_contains_text(&plan, "CHECK STORAGE"));
        let _ = update_ui(&mut model, &mut ui, UiMsg::DismissToast);
        assert!(ui.toast_message.is_none());

        // NavScreen resets all transient popup/dialog flags cleanly.
        let _ = update_ui(&mut model, &mut ui, UiMsg::OpenSidechainPopup);
        let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Mixer));
        assert!(!ui.sidechain_popup_open);
        assert_eq!(ui.sidechain_source_idx, 0);
        let _ = update_ui(&mut model, &mut ui, UiMsg::OpenStripParamPopup);
        let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Home));
        assert!(!ui.strip_param_popup_open);
        assert_eq!(ui.strip_param_idx, 0);
    }

    #[test]
    fn pr7_copy_track_type_slice_motion_and_progress_popups() {
        use crate::msg::WaveSliceMode;
        let mut model = AppModel::new();
        let mut ui = UiState::default();

        // 1. COPY TARGET (Track + Rack 4x4 grids with colored top stripes).
        for kind in [CopyTargetKind::Track, CopyTargetKind::Rack] {
            let _ = update_ui(&mut model, &mut ui, UiMsg::OpenCopyPopup(kind));
            assert_eq!(ui.copy_popup, Some(kind));
            let snap = model.snapshot();
            let plan = view_ui(&snap, &TelemetrySnapshot::from_snapshot(&snap), &ui);
            assert_plan_invariants(&plan);
            assert_strict_band_and_zero_overlap(&plan);
            assert!(plan.full_redraw);
            assert!(plan_contains_text(&plan, kind.title()));
            let prefix = kind.prefix();
            for idx in [1u16, 8, 16] {
                assert!(
                    plan_contains_text(&plan, &format!("{prefix}{idx:02}")),
                    "missing copy destination {prefix}{idx:02}"
                );
            }
            let close_pt = require_target_center(&plan, UiMsg::CloseCopyPopup, "copy popup X");
            assert_eq!(plan.hit_test(close_pt), Some(UiMsg::CloseCopyPopup));
            let dest_pt = require_target_center(
                &plan,
                UiMsg::SelectCopyDestination(4),
                "copy destination pad 5",
            );
            assert_eq!(
                plan.hit_test(dest_pt),
                Some(UiMsg::SelectCopyDestination(4))
            );
            let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(dest_pt));
            assert!(ui.copy_popup.is_none());
            let expected_toast = format!("COPIED TO {prefix}05");
            assert_eq!(ui.toast_message.as_deref(), Some(expected_toast.as_str()));
            assert_eq!(ui.toast_kind, 1);

            let _ = update_ui(&mut model, &mut ui, UiMsg::OpenCopyPopup(kind));
            let snap = model.snapshot();
            let plan = view_ui(&snap, &TelemetrySnapshot::from_snapshot(&snap), &ui);
            let close_pt = require_target_center(&plan, UiMsg::CloseCopyPopup, "copy popup X");
            let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(close_pt));
            assert!(ui.copy_popup.is_none());
        }
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::OpenCopyPopup(CopyTargetKind::Track),
        );
        let _ = update_ui(&mut model, &mut ui, UiMsg::NavigateBack);
        assert!(ui.copy_popup.is_none());
        assert_eq!(model.active_screen(), ScreenId::Home);

        // 2. TRACK TYPE floating vertical picker.
        let _ = update_ui(&mut model, &mut ui, UiMsg::OpenTrackTypePopup);
        assert!(ui.track_type_popup_open);
        let snap = model.snapshot();
        let plan = view_ui(&snap, &TelemetrySnapshot::from_snapshot(&snap), &ui);
        assert_plan_invariants(&plan);
        assert_strict_band_and_zero_overlap(&plan);
        assert!(plan.full_redraw);
        for label in [
            "TRACK TYPE",
            "SAMPLE",
            "THRU",
            "MIDI",
            "AS-1",
            "CLAP INSTRUMENT",
        ] {
            assert!(
                plan_contains_text(&plan, label),
                "missing track type label {label}"
            );
        }
        let close_pt = require_target_center(&plan, UiMsg::CloseTrackTypePopup, "track type X");
        assert_eq!(plan.hit_test(close_pt), Some(UiMsg::CloseTrackTypePopup));
        let row_pt = compact_target_center(&plan, UiMsg::SelectTrackType(2));
        assert_eq!(plan.hit_test(row_pt), Some(UiMsg::SelectTrackType(2)));
        let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(row_pt));
        assert!(!ui.track_type_popup_open);

        let _ = update_ui(&mut model, &mut ui, UiMsg::OpenTrackTypePopup);
        let snap = model.snapshot();
        let plan = view_ui(&snap, &TelemetrySnapshot::from_snapshot(&snap), &ui);
        let close_pt = require_target_center(&plan, UiMsg::CloseTrackTypePopup, "track type X");
        let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(close_pt));
        assert!(!ui.track_type_popup_open);

        // 3. SLICE GRID floating picker.
        let _ = update_ui(&mut model, &mut ui, UiMsg::OpenSliceGridPopup);
        assert!(ui.slice_grid_popup_open);
        let snap = model.snapshot();
        let plan = view_ui(&snap, &TelemetrySnapshot::from_snapshot(&snap), &ui);
        assert_plan_invariants(&plan);
        assert_strict_band_and_zero_overlap(&plan);
        assert!(plan.full_redraw);
        for label in [
            "SLICE GRID",
            "4 SLICES",
            "8 SLICES",
            "16 SLICES",
            "32 SLICES",
            "64 SLICES",
            "TRANSIENT AUTO",
        ] {
            assert!(
                plan_contains_text(&plan, label),
                "missing slice grid label {label}"
            );
        }
        let close_pt = require_target_center(&plan, UiMsg::CloseSliceGridPopup, "slice grid X");
        assert_eq!(plan.hit_test(close_pt), Some(UiMsg::CloseSliceGridPopup));
        let row_pt = compact_target_center(&plan, UiMsg::SelectSliceGridCount(2));
        assert_eq!(plan.hit_test(row_pt), Some(UiMsg::SelectSliceGridCount(2)));
        let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(row_pt));
        assert!(!ui.slice_grid_popup_open);
        assert_eq!(ui.wave_slice_count, 16);
        assert_eq!(ui.wave_slice_mode, WaveSliceMode::Grid);

        let _ = update_ui(&mut model, &mut ui, UiMsg::OpenSliceGridPopup);
        let snap = model.snapshot();
        let plan = view_ui(&snap, &TelemetrySnapshot::from_snapshot(&snap), &ui);
        let transient_pt = compact_target_center(&plan, UiMsg::SelectSliceGridCount(5));
        assert_eq!(
            plan.hit_test(transient_pt),
            Some(UiMsg::SelectSliceGridCount(5))
        );
        let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(transient_pt));
        assert!(!ui.slice_grid_popup_open);
        assert_eq!(ui.wave_slice_mode, WaveSliceMode::Transient);

        let _ = update_ui(&mut model, &mut ui, UiMsg::OpenSliceGridPopup);
        let _ = update_ui(&mut model, &mut ui, UiMsg::NavigateBack);
        assert!(!ui.slice_grid_popup_open);
        assert_eq!(model.active_screen(), ScreenId::Home);

        // 4. ADD MOTION PARAMETER floating picker.
        let _ = update_ui(&mut model, &mut ui, UiMsg::OpenMotionParamPopup);
        assert!(ui.motion_param_popup_open);
        let snap = model.snapshot();
        let plan = view_ui(&snap, &TelemetrySnapshot::from_snapshot(&snap), &ui);
        assert_plan_invariants(&plan);
        assert_strict_band_and_zero_overlap(&plan);
        assert!(plan.full_redraw);
        for label in [
            "ADD MOTION PARAMETER",
            "LEVEL",
            "PAN",
            "PITCH",
            "CUTOFF",
            "RESONANCE",
            "AMP DECAY",
            "SEND A",
            "SEND B",
        ] {
            assert!(
                plan_contains_text(&plan, label),
                "missing motion param label {label}"
            );
        }
        let close_pt = require_target_center(&plan, UiMsg::CloseMotionParamPopup, "motion X");
        assert_eq!(plan.hit_test(close_pt), Some(UiMsg::CloseMotionParamPopup));
        let row_pt = compact_target_center(&plan, UiMsg::AddMotionParam(4));
        assert_eq!(plan.hit_test(row_pt), Some(UiMsg::AddMotionParam(4)));
        let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(row_pt));
        assert!(!ui.motion_param_popup_open);

        let _ = update_ui(&mut model, &mut ui, UiMsg::OpenMotionParamPopup);
        let snap = model.snapshot();
        let plan = view_ui(&snap, &TelemetrySnapshot::from_snapshot(&snap), &ui);
        let close_pt = require_target_center(&plan, UiMsg::CloseMotionParamPopup, "motion X");
        let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(close_pt));
        assert!(!ui.motion_param_popup_open);

        // 5. PROGRESS MODAL compact centered card.
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::ShowProgressModal("RENDERING STEMS".to_owned(), 65),
        );
        assert_eq!(
            ui.progress_modal.as_ref().map(|(t, p)| (t.as_str(), *p)),
            Some(("RENDERING STEMS", 65))
        );
        let snap = model.snapshot();
        let plan = view_ui(&snap, &TelemetrySnapshot::from_snapshot(&snap), &ui);
        assert_plan_invariants(&plan);
        assert_strict_band_and_zero_overlap(&plan);
        assert!(plan.full_redraw);
        assert!(plan_contains_text(&plan, "RENDERING STEMS"));
        assert!(plan_contains_text(&plan, "65%"));
        assert_eq!(
            plan.hit_test(TouchPoint::new_clamped(400, 240)),
            Some(UiMsg::NoOp)
        );

        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::ShowProgressModal("EXPORTING".to_owned(), 250),
        );
        assert_eq!(
            ui.progress_modal.as_ref().map(|(t, p)| (t.as_str(), *p)),
            Some(("EXPORTING", 100))
        );
        let _ = update_ui(&mut model, &mut ui, UiMsg::HideProgressModal);
        assert!(ui.progress_modal.is_none());

        // NavigateBack & NavScreen reset all PR #7 popups cleanly.
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::ShowProgressModal("RENDERING".to_owned(), 50),
        );
        let _ = update_ui(&mut model, &mut ui, UiMsg::NavigateBack);
        assert!(ui.progress_modal.is_none());
        assert_eq!(model.active_screen(), ScreenId::Home);

        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::OpenCopyPopup(CopyTargetKind::Rack),
        );
        let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Mixer));
        assert!(ui.copy_popup.is_none());
        let _ = update_ui(&mut model, &mut ui, UiMsg::OpenTrackTypePopup);
        let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Home));
        assert!(!ui.track_type_popup_open);
        let _ = update_ui(&mut model, &mut ui, UiMsg::OpenSliceGridPopup);
        let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Home));
        assert!(!ui.slice_grid_popup_open);
        let _ = update_ui(&mut model, &mut ui, UiMsg::OpenMotionParamPopup);
        let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Home));
        assert!(!ui.motion_param_popup_open);
    }

    #[test]
    fn pr8_ui01_sequencer_and_fxbuses_k5_k6_bindings_and_shift_reset() {
        use sp16_model::{DEFAULT_BUS_VOL, DEFAULT_PATTERN_LENGTH, DEFAULT_SWING_PCT};
        let mut model = AppModel::new();
        let mut ui = UiState::default();
        let r0 = RackId::from_const(0);
        let t0 = sp16_core::TrackId::from_const(0);

        // FxBuses K5 = SEND A and K6 = MASTER: turn adjusts global bus volumes, SHIFT+tap resets.
        let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::FxBuses));
        assert_eq!(model.send_a_vol(), DEFAULT_BUS_VOL);
        assert_eq!(model.master_vol(), DEFAULT_BUS_VOL);
        let _ = update_ui(&mut model, &mut ui, UiMsg::TurnKnob { col: 4, delta: -5 });
        let _ = update_ui(&mut model, &mut ui, UiMsg::TurnKnob { col: 5, delta: 5 });
        assert!(model.send_a_vol() < DEFAULT_BUS_VOL);
        assert!(model.master_vol() > DEFAULT_BUS_VOL);
        let _ = update_ui(&mut model, &mut ui, UiMsg::SetShift(true));
        let _ = update_ui(&mut model, &mut ui, UiMsg::TapKnobCol(4));
        let _ = update_ui(&mut model, &mut ui, UiMsg::TapKnobCol(5));
        let _ = update_ui(&mut model, &mut ui, UiMsg::SetShift(false));
        assert_eq!(model.send_a_vol(), DEFAULT_BUS_VOL);
        assert_eq!(model.master_vol(), DEFAULT_BUS_VOL);

        // Sequencer K1..K6 = VEL / PROB / MICRO / RATCHET / LENGTH / SWING.
        let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Sequencer));
        let _ = update_ui(&mut model, &mut ui, UiMsg::SelectSeqStep(5));
        let _ = update_ui(&mut model, &mut ui, UiMsg::TurnKnob { col: 0, delta: 10 });
        let _ = update_ui(&mut model, &mut ui, UiMsg::TurnKnob { col: 1, delta: -10 });
        let _ = update_ui(&mut model, &mut ui, UiMsg::TurnKnob { col: 2, delta: 4 });
        let _ = update_ui(&mut model, &mut ui, UiMsg::TurnKnob { col: 3, delta: 1 });
        let _ = update_ui(&mut model, &mut ui, UiMsg::TurnKnob { col: 4, delta: 1 });
        let _ = update_ui(&mut model, &mut ui, UiMsg::TurnKnob { col: 5, delta: 1 });
        let pat = model.rack(r0).active_pattern;
        let step = model.track(r0, t0).pattern_or_default(pat).steps[5];
        assert_eq!(step.velocity, 110);
        assert_eq!(step.probability, 90);
        assert_eq!(step.micro_offset, 4);
        assert_eq!(step.ratchet, 2);
        assert_eq!(model.track(r0, t0).pattern_length, 17);
        assert_eq!(
            model.track(r0, t0).pattern_or_default(pat).swing_pct,
            Some(51)
        );

        let _ = update_ui(&mut model, &mut ui, UiMsg::SetShift(true));
        for col in 0..=5u8 {
            let _ = update_ui(&mut model, &mut ui, UiMsg::TapKnobCol(col));
        }
        let _ = update_ui(&mut model, &mut ui, UiMsg::SetShift(false));
        let step = model.track(r0, t0).pattern_or_default(pat).steps[5];
        assert_eq!(step.velocity, 100);
        assert_eq!(step.probability, 100);
        assert_eq!(step.micro_offset, 0);
        assert_eq!(step.ratchet, 1);
        assert_eq!(model.track(r0, t0).pattern_length, DEFAULT_PATTERN_LENGTH);
        assert_eq!(
            model.track(r0, t0).pattern_or_default(pat).swing_pct,
            Some(DEFAULT_SWING_PCT)
        );
    }

    #[test]
    fn pr8_popup_triggers_and_real_model_actions() {
        use crate::msg::{ModSubTab, WaveSliceMode};
        let mut model = AppModel::new();
        let mut ui = UiState::default();
        let r0 = RackId::from_const(0);
        let t0 = sp16_core::TrackId::from_const(0);

        // 1. TRACK MENU track-type badge -> TrackTypePopup -> SelectTrackType mutates model.
        let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::TrackView));
        let snap = model.snapshot();
        let plan = view_ui(&snap, &TelemetrySnapshot::from_snapshot(&snap), &ui);
        let type_pt = require_target_center(
            &plan,
            UiMsg::OpenTrackTypePopup,
            "TRACK MENU track-type badge",
        );
        assert_eq!(plan.hit_test(type_pt), Some(UiMsg::OpenTrackTypePopup));
        let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(type_pt));
        assert!(ui.track_type_popup_open);

        let snap = model.snapshot();
        let plan = view_ui(&snap, &TelemetrySnapshot::from_snapshot(&snap), &ui);
        let midi_row = compact_target_center(&plan, UiMsg::SelectTrackType(2));
        let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(midi_row));
        assert!(!ui.track_type_popup_open);
        assert!(model.track(r0, t0).midi_track.is_midi_track);
        assert!(!model.track(r0, t0).midi_track.as1_mode);
        assert_eq!(
            model.track(r0, t0).output_route,
            sp16_model::OutputRoute::Main
        );
        assert_eq!(ui.toast_message.as_deref(), Some("TRACK TYPE: MIDI"));
        assert_eq!(ui.toast_kind, 1);

        let _ = update_ui(&mut model, &mut ui, UiMsg::SelectTrackType(3));
        assert!(model.track(r0, t0).midi_track.is_midi_track);
        assert!(model.track(r0, t0).midi_track.as1_mode);
        let _ = update_ui(&mut model, &mut ui, UiMsg::SelectTrackType(1));
        assert_eq!(
            model.track(r0, t0).output_route,
            sp16_model::OutputRoute::Cue
        );
        let _ = update_ui(&mut model, &mut ui, UiMsg::SelectTrackType(4));
        assert!(model.track(r0, t0).fx_slots[0]
            .descriptor
            .is_some_and(|d| d.is_plugin()));
        let _ = update_ui(&mut model, &mut ui, UiMsg::SelectTrackType(0));
        assert!(!model.track(r0, t0).midi_track.is_midi_track);
        assert!(!model.track(r0, t0).midi_track.as1_mode);
        assert_eq!(
            model.track(r0, t0).output_route,
            sp16_model::OutputRoute::Main
        );
        assert!(!model.track(r0, t0).fx_slots[0]
            .descriptor
            .is_some_and(|d| d.is_plugin()));

        // 2. MOTION lane "+ PARAM" triggers (Sequencer Motion + TrackView Motion tab).
        let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Sequencer));
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::SetSeqSubmode(SeqSubmode::Motion),
        );
        let snap = model.snapshot();
        let plan = view_ui(&snap, &TelemetrySnapshot::from_snapshot(&snap), &ui);
        let add_param_pt = require_target_center(
            &plan,
            UiMsg::OpenMotionParamPopup,
            "Sequencer Motion [+ PARAM]",
        );
        let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(add_param_pt));
        assert!(ui.motion_param_popup_open);
        let snap = model.snapshot();
        let plan = view_ui(&snap, &TelemetrySnapshot::from_snapshot(&snap), &ui);
        let param_row = compact_target_center(&plan, UiMsg::AddMotionParam(4));
        let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(param_row));
        assert!(!ui.motion_param_popup_open);
        let pat = model.rack(r0).active_pattern;
        assert!(model.track(r0, t0).pattern_or_default(pat).motion_enabled[4]);
        assert_eq!(ui.seq_motion_lane, 4);
        assert_eq!(ui.toast_message.as_deref(), Some("MOTION PARAM: RESONANCE"));

        let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::TrackView));
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::SelectTrackChainNode(TrackChainNode::Lfo),
        );
        let _ = update_ui(&mut model, &mut ui, UiMsg::SetModSubTab(ModSubTab::Motion));
        let snap = model.snapshot();
        let plan = view_ui(&snap, &TelemetrySnapshot::from_snapshot(&snap), &ui);
        let _ = require_target_center(
            &plan,
            UiMsg::OpenMotionParamPopup,
            "TrackView Motion [+ PARAM]",
        );

        // 3. SAMPLING slice-grid pill -> SliceGridPopup -> updates UI + model slice markers.
        model.dispatch(Command::WaveEditLoadBuffer {
            rack: r0,
            track: t0,
            total_frames: 44_100,
        });
        let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Sampling));
        let snap = model.snapshot();
        let plan = view_ui(&snap, &TelemetrySnapshot::from_snapshot(&snap), &ui);
        let grid_pt =
            require_target_center(&plan, UiMsg::OpenSliceGridPopup, "Sampling slice-grid pill");
        let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(grid_pt));
        assert!(ui.slice_grid_popup_open);
        let snap = model.snapshot();
        let plan = view_ui(&snap, &TelemetrySnapshot::from_snapshot(&snap), &ui);
        let slice_row = compact_target_center(&plan, UiMsg::SelectSliceGridCount(2));
        let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(slice_row));
        assert!(!ui.slice_grid_popup_open);
        assert_eq!(ui.wave_slice_count, 16);
        assert_eq!(ui.wave_slice_mode, WaveSliceMode::Grid);
        assert_eq!(model.track(r0, t0).slice_markers.len(), 16);
        assert_eq!(model.wave_edit().slice_markers.len(), 16);
        assert_eq!(ui.toast_message.as_deref(), Some("SLICES: 16"));
        assert_eq!(ui.toast_kind, 1);

        let _ = update_ui(&mut model, &mut ui, UiMsg::SelectSliceGridCount(5));
        assert_eq!(ui.wave_slice_mode, WaveSliceMode::Transient);
        assert_eq!(ui.toast_message.as_deref(), Some("SLICES: TRANSIENT"));

        // 4. COPY TARGET track & rack destinations perform real model copies + toast.
        model.dispatch(Command::SetTrackSample {
            rack: r0,
            track: t0,
            sample_id: Some("drums/kick.wav".to_owned()),
        });
        let dest_t = sp16_core::TrackId::from_const(3);
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::OpenCopyPopup(CopyTargetKind::Track),
        );
        let _ = update_ui(&mut model, &mut ui, UiMsg::SelectCopyDestination(3));
        assert_eq!(
            model.track(r0, dest_t).sample_id.as_deref(),
            Some("drums/kick.wav")
        );
        assert_eq!(model.focus().selected_track, t0);
        assert_eq!(ui.toast_message.as_deref(), Some("COPIED TO T04"));
        assert_eq!(ui.toast_kind, 1);

        let t1 = sp16_core::TrackId::from_const(1);
        model.dispatch(Command::SetTrackSample {
            rack: r0,
            track: t1,
            sample_id: Some("drums/snare.wav".to_owned()),
        });
        let dest_r = RackId::from_const(2);
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::OpenCopyPopup(CopyTargetKind::Rack),
        );
        let _ = update_ui(&mut model, &mut ui, UiMsg::SelectCopyDestination(2));
        assert_eq!(
            model.track(dest_r, t1).sample_id.as_deref(),
            Some("drums/snare.wav")
        );
        assert_eq!(ui.toast_message.as_deref(), Some("COPIED TO R03"));
        assert_eq!(ui.toast_kind, 1);
    }

    #[test]
    fn pr11_mixer_toolbar_utility_audit_and_midi_transport_toggles() {
        // 1. Mixer toolbar pills: exact labels, uniform 40 px height, balanced 4 px gaps, zero overlap.
        let mut model = AppModel::new();
        let mut ui = UiState::new();
        let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Mixer));
        let snap = model.snapshot();
        let plan = view_ui(&snap, &TelemetrySnapshot::from_snapshot(&snap), &ui);
        assert_strict_band_and_zero_overlap(&plan);
        for label in [
            "RACKS",
            "TRACKS",
            "SPLIT",
            "ARM MUTE",
            "SND A: POST",
            "SND B: POST",
            "AFS",
            "CLR",
        ] {
            assert!(
                plan_contains_text(&plan, label),
                "Mixer toolbar missing pill '{label}'"
            );
        }
        let toolbar_actions = [
            UiMsg::SetMixerViewMode(MixerViewMode::Racks),
            UiMsg::SetMixerViewMode(MixerViewMode::Tracks),
            UiMsg::SetMixerViewMode(MixerViewMode::Split),
            UiMsg::ToggleArmMuteLatch,
            UiMsg::ToggleSendAPost,
            UiMsg::ToggleSendBPost,
            UiMsg::SetMixerViewMode(MixerViewMode::Afs),
            UiMsg::ClearMixerSoloMute,
        ];
        let mut rects: Vec<RectI16> = Vec::new();
        for action in toolbar_actions {
            let found = plan.hit_targets.iter().find(|t| t.action == action);
            assert!(found.is_some(), "missing toolbar pill target {action:?}");
            if let Some(target) = found {
                assert_eq!(target.rect.y, 72, "toolbar pill {action:?} not aligned");
                assert_eq!(target.rect.h, 40, "toolbar pill {action:?} height != 40");
                assert!(target.rect.w >= 44, "toolbar pill {action:?} too narrow");
                rects.push(target.rect);
            }
        }
        for (i, a) in rects.iter().enumerate() {
            for b in &rects[(i + 1)..] {
                assert!(!a.intersects(*b), "toolbar pills overlap: {a:?} vs {b:?}");
            }
        }
        let send_a_pt = require_target_center(&plan, UiMsg::ToggleSendAPost, "[SND A: POST]");
        let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(send_a_pt));
        assert!(!ui.send_a_post);
        let snap = model.snapshot();
        let plan = view_ui(&snap, &TelemetrySnapshot::from_snapshot(&snap), &ui);
        assert!(plan_contains_text(&plan, "SND A: PRE"));

        // 2. Utility 7-tab audit: accurate settings counts and zero leftover dev/debug jargon.
        let _ = update(&mut model, UiMsg::NavScreen(ScreenId::Utility));
        let expected_counts = [
            (UtilityTab::Audio, "6 settings"),
            (UtilityTab::Display, "4 settings"),
            (UtilityTab::TouchCal, "4 settings"),
            (UtilityTab::MidiSync, "6 settings"),
            (UtilityTab::StorageUsb, "6 settings"),
            (UtilityTab::PluginsClap, "2 settings"),
            (UtilityTab::SystemPower, "4 settings"),
        ];
        let forbidden = [
            "PLL4",
            "RED-09",
            "DSX1128",
            "AFFINE",
            "DEBOUNCE",
            "JUMP MAX",
            "|DET|",
            "1E-6",
            "MMCBLK0",
            "MNT_DETACH",
            "B.COMMIT",
            "ELF32",
            "ARMHF",
            "TELEMETRY",
        ];
        for (tab, count_lbl) in expected_counts {
            let _ = update(&mut model, UiMsg::SelectUtilityTab(tab));
            let tab_plan = view(&model.snapshot());
            assert_strict_band_and_zero_overlap(&tab_plan);
            assert!(
                plan_contains_text(&tab_plan, count_lbl),
                "Utility {:?} missing '{count_lbl}'",
                tab
            );
            for word in forbidden {
                assert!(
                    !plan_contains_text(&tab_plan, word),
                    "Utility {:?} contains dev jargon '{word}'",
                    tab
                );
            }
            let mut texts: Vec<(RectI16, String)> = Vec::new();
            for cmd in &tab_plan.commands {
                if let DrawCmd::StyledText { rect, text, .. }
                | DrawCmd::TextLabel { rect, text, .. } = cmd
                {
                    if rect.y >= 70 && rect.bottom() <= 420 {
                        texts.push((*rect, text.clone()));
                    }
                }
            }
            for (i, (ra, ta)) in texts.iter().enumerate() {
                for (rb, tb) in &texts[(i + 1)..] {
                    assert!(
                        !ra.intersects(*rb),
                        "Utility {:?} overlapping text: {ta:?} {ra:?} vs {tb:?} {rb:?}",
                        tab
                    );
                }
            }
        }

        // Utility Storage subviews: Projects & Offline Render clean copy / zero overlap.
        let _ = update(&mut model, UiMsg::SelectUtilityTab(UtilityTab::StorageUsb));
        for sub in [
            UtilityStorageSubView::Projects,
            UtilityStorageSubView::OfflineRender,
        ] {
            let mut sub_ui = UiState::new();
            sub_ui.utility_storage_view = sub;
            let snap = model.snapshot();
            let sub_plan = view_ui(&snap, &TelemetrySnapshot::from_snapshot(&snap), &sub_ui);
            assert_strict_band_and_zero_overlap(&sub_plan);
            for word in forbidden {
                assert!(
                    !plan_contains_text(&sub_plan, word),
                    "Utility Storage {:?} contains dev jargon '{word}'",
                    sub
                );
            }
            let mut texts: Vec<(RectI16, String)> = Vec::new();
            for cmd in &sub_plan.commands {
                if let DrawCmd::StyledText { rect, text, .. }
                | DrawCmd::TextLabel { rect, text, .. } = cmd
                {
                    if rect.y >= 70 && rect.bottom() <= 420 {
                        texts.push((*rect, text.clone()));
                    }
                }
            }
            for (i, (ra, ta)) in texts.iter().enumerate() {
                for (rb, tb) in &texts[(i + 1)..] {
                    assert!(
                        !ra.intersects(*rb),
                        "Utility Storage {:?} overlapping text: {ta:?} {ra:?} vs {tb:?} {rb:?}",
                        sub
                    );
                }
            }
        }

        // 3. MidiSync TRANSPORT RX / TX toggles wired to MidiConfig + save_config.
        let _ = update(&mut model, UiMsg::SelectUtilityTab(UtilityTab::MidiSync));
        let midi_plan = view(&model.snapshot());
        assert!(plan_contains_text(&midi_plan, "TRANSPORT RX: ON"));
        assert!(plan_contains_text(&midi_plan, "TRANSPORT TX: ON"));
        let rx_pt = require_target_center(
            &midi_plan,
            UiMsg::SetMidiTransportRx(false),
            "TRANSPORT RX toggle",
        );
        let fx_rx = update(&mut model, UiMsg::TouchDown(rx_pt));
        assert!(fx_rx.save_config);
        assert!(!model.midi().transport_rx);
        assert!(model.midi().transport_tx);
        let tx_pt = require_target_center(
            &view(&model.snapshot()),
            UiMsg::SetMidiTransportTx(false),
            "TRANSPORT TX toggle",
        );
        let fx_tx = update(&mut model, UiMsg::TouchDown(tx_pt));
        assert!(fx_tx.save_config);
        assert!(!model.midi().transport_tx);
        let off_plan = view(&model.snapshot());
        assert!(plan_contains_text(&off_plan, "TRANSPORT RX: OFF"));
        assert!(plan_contains_text(&off_plan, "TRANSPORT TX: OFF"));
    }
}

#[cfg(test)]
mod pr25_wiring_tests {
    use sp16_core::{RackId, ScreenId, TrackId};
    use sp16_model::{
        AppModel, Command, FxDescriptorId, LfoDest, PresetEntry, ProjectBrowserAction,
        ProjectBrowserEntry, ProjectFormat, TouchStripMode, UtilityTab,
    };

    use crate::{
        update_ui, ConfirmDialogKind, KeyboardTarget, UiMsg, UiState, UtilityPage,
        UtilityStorageSubView,
    };

    const R0: RackId = RackId::from_const(0);
    const T0: TrackId = TrackId::from_const(0);

    #[test]
    fn g12_arranger_refuses_empty_song_and_allows_with_section() {
        let mut model = AppModel::new();
        let mut ui = UiState::new();
        let _ = update_ui(&mut model, &mut ui, UiMsg::ArrangerTogglePlayingSong);
        assert!(!model.arranger().playing_song);
        assert_eq!(ui.toast_message.as_deref(), Some("ADD A SECTION FIRST"));
        let _ = update_ui(&mut model, &mut ui, UiMsg::ArrangerAddSection);
        let _ = update_ui(&mut model, &mut ui, UiMsg::ArrangerTogglePlayingSong);
        assert!(model.arranger().playing_song);
        let _ = update_ui(&mut model, &mut ui, UiMsg::ArrangerTogglePlayingSong);
        assert!(!model.arranger().playing_song);
    }

    #[test]
    fn g15_select_strip_param_updates_active_user_target_and_toasts() {
        let mut model = AppModel::new();
        let mut ui = UiState::new();
        let _ = update_ui(&mut model, &mut ui, UiMsg::ToggleTouchStripTargetEnabled(2));
        let _ = update_ui(&mut model, &mut ui, UiMsg::OpenStripParamPopup);
        let _ = update_ui(&mut model, &mut ui, UiMsg::SelectStripParam(4));
        assert_eq!(ui.strip_param_idx, 4);
        assert!(!ui.strip_param_popup_open);
        assert_eq!(model.touch_strip().user_targets[2].dest, LfoDest::Cutoff);
        assert!(model.touch_strip().user_targets[2].enabled);
        assert!(ui
            .toast_message
            .as_deref()
            .is_some_and(|t| t.contains("CUTOFF")));

        let _ = update_ui(&mut model, &mut ui, UiMsg::OpenStripParamPopup);
        let _ = update_ui(&mut model, &mut ui, UiMsg::SelectStripParam(0));
        assert_eq!(model.touch_strip().user_targets[2].dest, LfoDest::Pan);
        assert!(ui
            .toast_message
            .as_deref()
            .is_some_and(|t| t.contains("PAN")));
    }

    #[test]
    fn g04_preset_delete_and_rename_emit_host_effects() {
        let mut model = AppModel::new();
        let mut ui = UiState::new();
        model.dispatch(Command::SetFxPresetsList(vec![PresetEntry {
            filename: "warm_bass.preset".to_owned(),
            name: "WARM BASS".to_owned(),
            category: "BASS".to_owned(),
            descriptor: FxDescriptorId::STOCK_FILTER,
            plugin_id: None,
        }]));

        let _ = update_ui(&mut model, &mut ui, UiMsg::OpenPresetPopup);
        let _ = update_ui(&mut model, &mut ui, UiMsg::SelectPresetIndex(1));
        let fx = update_ui(&mut model, &mut ui, UiMsg::DeleteSelectedPreset);
        assert!(fx.request_preset_delete);
        assert!(!ui.preset_popup_open);
        assert_eq!(
            ui.toast_message.as_deref(),
            Some("PRESET DELETED: WARM BASS")
        );

        let _ = update_ui(&mut model, &mut ui, UiMsg::OpenPresetPopup);
        let _ = update_ui(&mut model, &mut ui, UiMsg::SelectPresetIndex(1));
        let _ = update_ui(&mut model, &mut ui, UiMsg::RenameSelectedPreset);
        assert!(ui.keyboard.open);
        assert_eq!(ui.keyboard.target, Some(KeyboardTarget::PresetRename));
        assert_eq!(ui.keyboard.buffer, "WARM BASS");
        let _ = update_ui(&mut model, &mut ui, UiMsg::KeyboardClear);
        for ch in "LEAD".chars() {
            let _ = update_ui(&mut model, &mut ui, UiMsg::KeyboardChar(ch));
        }
        let fx = update_ui(&mut model, &mut ui, UiMsg::KeyboardSubmit);
        assert!(fx.request_preset_rename);
        assert!(!ui.keyboard.open);
    }

    #[test]
    fn g06_project_render_audio_closes_modal_and_navigates_offline_render() {
        let mut model = AppModel::new();
        let mut ui = UiState::new();
        let _ = update_ui(&mut model, &mut ui, UiMsg::OpenProjectPopup);
        assert!(ui.project_popup_open);
        let _ = update_ui(&mut model, &mut ui, UiMsg::ProjectRenderAudio);
        assert!(!ui.project_popup_open);
        assert_eq!(model.active_screen(), ScreenId::Utility);
        assert_eq!(model.utility_tab(), UtilityTab::StorageUsb);
        assert_eq!(
            ui.utility_storage_view,
            UtilityStorageSubView::OfflineRender
        );
        assert_eq!(ui.utility_page, UtilityPage::System);
    }

    #[test]
    fn g09_confirm_dialog_executes_destructive_actions_and_keeps_toasts() {
        let mut model = AppModel::new();
        let mut ui = UiState::new();

        // DeleteTrack clears pattern and resets sample.
        model.dispatch(Command::SetTrackSample {
            rack: R0,
            track: T0,
            sample_id: Some("samples/kick.wav".to_owned()),
        });
        model.dispatch(Command::ToggleStep {
            rack: R0,
            track: T0,
            pattern: 0,
            step: 0,
        });
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::OpenConfirmDialog(ConfirmDialogKind::DeleteTrack),
        );
        let _ = update_ui(&mut model, &mut ui, UiMsg::AcceptConfirmDialog);
        assert_eq!(model.track(R0, T0).sample_id, None);
        assert!(!model.track(R0, T0).pattern_or_default(0).steps[0].active);
        assert_eq!(ui.toast_message.as_deref(), Some("TRACK DELETED"));

        // DeleteRack mutes rack and clears its tracks.
        model.dispatch(Command::SetTrackSample {
            rack: R0,
            track: T0,
            sample_id: Some("samples/snare.wav".to_owned()),
        });
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::OpenConfirmDialog(ConfirmDialogKind::DeleteRack),
        );
        let _ = update_ui(&mut model, &mut ui, UiMsg::AcceptConfirmDialog);
        assert!(model.rack(R0).mute);
        assert_eq!(model.track(R0, T0).sample_id, None);
        assert_eq!(ui.toast_message.as_deref(), Some("RACK DELETED"));

        // DeleteProject requests project delete action.
        model.dispatch(Command::SetProjectBrowserEntries {
            root_dir: "/projects".to_owned(),
            entries: vec![ProjectBrowserEntry {
                name: "set_a.sixteen".to_owned(),
                path: "/projects/set_a.sixteen".to_owned(),
                format: ProjectFormat::SixteenV2,
                modified_unix_ms: 10,
                size_bytes: 4096,
            }],
        });
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::OpenConfirmDialog(ConfirmDialogKind::DeleteProject),
        );
        let _ = update_ui(&mut model, &mut ui, UiMsg::AcceptConfirmDialog);
        assert_eq!(
            model.project_browser().pending_action,
            Some(ProjectBrowserAction::Delete(
                "/projects/set_a.sixteen".to_owned()
            ))
        );
        assert_eq!(ui.toast_message.as_deref(), Some("PROJECT DELETED"));

        // DiscardSample stops recording and disarms resample.
        model.dispatch(Command::WaveEditSetResampleArmed(true));
        model.dispatch(Command::WaveEditStartRecord);
        assert!(model.wave_edit().recording);
        assert!(model.wave_edit().resample_armed);
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::OpenConfirmDialog(ConfirmDialogKind::DiscardSample),
        );
        let _ = update_ui(&mut model, &mut ui, UiMsg::AcceptConfirmDialog);
        assert!(!model.wave_edit().recording);
        assert!(!model.wave_edit().resample_armed);
        assert_eq!(ui.toast_message.as_deref(), Some("SAMPLE DISCARDED"));

        // Ensure constants remain usable in this regression surface.
        assert_eq!(TouchStripMode::User1.as_u8(), 3);
    }
}

#[cfg(test)]
mod pr26_wiring_tests {
    use sp16_core::{RackId, ScreenId};
    use sp16_model::{
        AlsaBufferFrames, AppModel, Command, ProjectBrowserAction, ProjectBrowserEntry,
        ProjectFormat,
    };

    use crate::{update_ui, view_ui, KeyboardTarget, TelemetrySnapshot, UiMsg, UiState};

    const R0: RackId = RackId::from_const(0);

    fn target_point(
        plan: &crate::RenderPlan,
        expected: UiMsg,
        label: &str,
    ) -> sp16_core::TouchPoint {
        let found = plan.hit_targets.iter().rev().find_map(|t| {
            if t.action == expected && t.rect != crate::RectI16::FULL_SCREEN {
                let cx = (t.rect.x + (t.rect.w as i16) / 2) as u16;
                let cy = (t.rect.y + (t.rect.h as i16) / 2) as u16;
                Some(sp16_core::TouchPoint::new_clamped(cx, cy))
            } else {
                None
            }
        });
        assert!(found.is_some(), "missing target {label} ({expected:?})");
        found.unwrap_or_else(|| sp16_core::TouchPoint::new_clamped(0, 0))
    }

    #[test]
    fn g11_arranger_shift_tile_cycles_rack_pattern_from_rendered_view() {
        let mut model = AppModel::new();
        let mut ui = UiState::new();
        let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Arranger));
        let _ = update_ui(&mut model, &mut ui, UiMsg::ArrangerAddSection);
        let _ = update_ui(&mut model, &mut ui, UiMsg::SetShift(true));
        let snap = model.snapshot();
        assert!(snap.shift_held);
        let plan = view_ui(&snap, &TelemetrySnapshot::from_snapshot(&snap), &ui);
        let pt = target_point(
            &plan,
            UiMsg::ArrangerCycleRackPattern {
                section: 0,
                rack: R0,
            },
            "arranger cycle rack pattern tile",
        );
        assert_eq!(
            plan.hit_test(pt),
            Some(UiMsg::ArrangerCycleRackPattern {
                section: 0,
                rack: R0,
            })
        );
        let before = model.arranger().sections[0].rack_pattern(R0);
        let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(pt));
        assert_eq!(
            model.arranger().sections[0].rack_pattern(R0),
            (before + 1) % (sp16_model::MAX_PATTERN_INDEX + 1)
        );
        // Normal (non-shift) tile still toggles mask for existing workflows.
        let _ = update_ui(&mut model, &mut ui, UiMsg::SetShift(false));
        let snap = model.snapshot();
        let plan = view_ui(&snap, &TelemetrySnapshot::from_snapshot(&snap), &ui);
        let pt = target_point(
            &plan,
            UiMsg::ArrangerToggleRackMask {
                section: 0,
                rack: R0,
            },
            "arranger toggle rack mask tile",
        );
        assert_eq!(
            plan.hit_test(pt),
            Some(UiMsg::ArrangerToggleRackMask {
                section: 0,
                rack: R0,
            })
        );
    }

    #[test]
    fn g14_audio_beat_sync_toggle_is_reachable_and_persists() {
        let mut model = AppModel::new();
        let mut ui = UiState::new();
        let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Utility));
        let _ = update_ui(
            &mut model,
            &mut ui,
            UiMsg::SelectUtilityTab(sp16_model::UtilityTab::MidiSync),
        );
        let before = model.pro_dj_link().audio_beat_sync_enabled;
        let snap = model.snapshot();
        let plan = view_ui(&snap, &TelemetrySnapshot::from_snapshot(&snap), &ui);
        let pt = target_point(&plan, UiMsg::ToggleAudioBeatSync, "audio beat sync toggle");
        let fx = update_ui(&mut model, &mut ui, UiMsg::TouchDown(pt));
        assert!(fx.save_config);
        assert_eq!(model.pro_dj_link().audio_beat_sync_enabled, !before);
        let has_text = |plan: &crate::RenderPlan, needle: &str| {
            plan.commands.iter().any(|cmd| match cmd {
                crate::DrawCmd::TextLabel { text, .. }
                | crate::DrawCmd::StyledText { text, .. } => text.contains(needle),
                _ => false,
            })
        };
        // Toggle back to the enabled state if needed, then verify real lock readout.
        if !model.pro_dj_link().audio_beat_sync_enabled {
            let _ = update_ui(&mut model, &mut ui, UiMsg::ToggleAudioBeatSync);
        }
        assert!(model.pro_dj_link().audio_beat_sync_enabled);
        let mut tel = TelemetrySnapshot::from_snapshot(&model.snapshot());
        tel.detected_input_bpm = Some(128.0);
        let plan = view_ui(&model.snapshot(), &tel, &ui);
        assert!(has_text(&plan, "IN 128.0 · LOCKED"));
        // Disabled state suppresses detected BPM display and shows OFF.
        let _ = update_ui(&mut model, &mut ui, UiMsg::ToggleAudioBeatSync);
        assert!(!model.pro_dj_link().audio_beat_sync_enabled);
        let plan = view_ui(&model.snapshot(), &tel, &ui);
        assert!(has_text(&plan, "IN -- · OFF"));
    }

    #[test]
    fn g13_buffer_size_change_toasts_applies_on_next_start() {
        let mut model = AppModel::new();
        let mut ui = UiState::new();
        let fx = update_ui(
            &mut model,
            &mut ui,
            UiMsg::SetBufferFrames(AlsaBufferFrames::F128),
        );
        assert!(fx.save_config);
        assert_eq!(model.config().buffer_frames, AlsaBufferFrames::F128);
        assert_eq!(
            ui.toast_message.as_deref(),
            Some("BUFFER SIZE SAVED · APPLIES ON NEXT START")
        );
        let _ = update_ui(&mut model, &mut ui, UiMsg::DismissToast);
        let fx = update_ui(
            &mut model,
            &mut ui,
            UiMsg::SetBufferFrames(AlsaBufferFrames::F128),
        );
        assert!(fx.save_config);
        assert!(ui.toast_message.is_none());
    }

    #[test]
    fn g05_g07_project_modal_selects_entries_and_saves_as_package() {
        let mut model = AppModel::new();
        let mut ui = UiState::new();
        model.dispatch(Command::SetProjectBrowserEntries {
            root_dir: "/projects".to_owned(),
            entries: vec![
                ProjectBrowserEntry {
                    name: "alpha.sixteen".to_owned(),
                    path: "/projects/alpha.sixteen".to_owned(),
                    format: ProjectFormat::SixteenV2,
                    modified_unix_ms: 10,
                    size_bytes: 4096,
                },
                ProjectBrowserEntry {
                    name: "beta.sixteen".to_owned(),
                    path: "/projects/beta.sixteen".to_owned(),
                    format: ProjectFormat::SixteenV2,
                    modified_unix_ms: 20,
                    size_bytes: 8192,
                },
            ],
        });
        let _ = update_ui(&mut model, &mut ui, UiMsg::OpenProjectPopup);
        let snap = model.snapshot();
        let plan = view_ui(&snap, &TelemetrySnapshot::from_snapshot(&snap), &ui);
        let text = |plan: &crate::RenderPlan, needle: &str| {
            plan.commands.iter().any(|cmd| match cmd {
                crate::DrawCmd::TextLabel { text, .. }
                | crate::DrawCmd::StyledText { text, .. } => text.contains(needle),
                _ => false,
            })
        };
        assert!(text(&plan, "SELECTED: alpha.sixteen (1/2)"));
        let next_pt = target_point(&plan, UiMsg::ProjectSelectCursor(1), "next project");
        let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(next_pt));
        assert_eq!(model.project_browser().cursor, 1);
        let snap = model.snapshot();
        let plan = view_ui(&snap, &TelemetrySnapshot::from_snapshot(&snap), &ui);
        assert!(text(&plan, "SELECTED: beta.sixteen (2/2)"));
        let prev_pt = target_point(&plan, UiMsg::ProjectSelectCursor(0), "prev project");
        let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(prev_pt));
        assert_eq!(model.project_browser().cursor, 0);

        let save_as_targets = plan
            .hit_targets
            .iter()
            .filter(|t| t.action == UiMsg::OpenKeyboard(KeyboardTarget::ProjectSaveAs))
            .count();
        assert!(
            save_as_targets >= 2,
            "SAVE AS PACKAGE must open SoftwareKeyboard Save-As"
        );
        let open_pt = target_point(&plan, UiMsg::ProjectOpenSelected, "open selected");
        let _ = update_ui(&mut model, &mut ui, UiMsg::TouchDown(open_pt));
        assert_eq!(
            model.project_browser().pending_action,
            Some(ProjectBrowserAction::Open(
                "/projects/alpha.sixteen".to_owned()
            ))
        );
    }
}
