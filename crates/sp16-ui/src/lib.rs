#![forbid(unsafe_code)]

use sp16_core::{LampFrame, ScreenId, SPI_LED_RGB_MAX};
use sp16_model::AppSnapshot;

pub const SCREEN_W: u16 = 800;
pub const SCREEN_H: u16 = 480;
pub const HEADER_H: u16 = 52;
pub const BODY_H: u16 = 364;
pub const FOOTER_H: u16 = 64;
pub const MIN_TOUCH_W: u16 = 44;
pub const MIN_TOUCH_H: u16 = 40;

const _: () = {
    assert!(
        HEADER_H + BODY_H + FOOTER_H == SCREEN_H,
        "Native 800x480 chrome bands must sum exactly to SCREEN_H"
    );
    assert!(
        MIN_TOUCH_W >= 44 && MIN_TOUCH_H >= 40,
        "Touch target minimum dimensions must be at least 44x40"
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
    },
}

#[derive(Clone, Eq, PartialEq, Debug)]
pub struct RenderPlan {
    pub frame_revision: u64,
    pub active_screen: ScreenId,
    pub full_redraw: bool,
    pub dirty_rects: Vec<RectI16>,
    pub commands: Vec<DrawCmd>,
    pub touch_targets: Vec<RectI16>,
    pub lamp_frame: LampFrame,
}

/// Pure Elm/TEA view projection from immutable `AppSnapshot` to `800x480` `RenderPlan`.
pub fn view(snap: &AppSnapshot) -> RenderPlan {
    let header_rect = RectI16::new(0, 0, SCREEN_W, HEADER_H);
    let body_rect = RectI16::new(0, HEADER_H as i16, SCREEN_W, BODY_H);
    let footer_y = (HEADER_H + BODY_H) as i16;
    let footer_rect = RectI16::new(0, footer_y, SCREEN_W, FOOTER_H);

    let bg = ColorRgba8::rgb(12, 14, 18);
    let header_bg = ColorRgba8::rgb(24, 28, 36);
    let body_bg = ColorRgba8::rgb(18, 20, 26);
    let footer_bg = ColorRgba8::rgb(28, 32, 42);
    let accent = if snap.playing {
        ColorRgba8::rgb(46, 204, 113)
    } else {
        ColorRgba8::rgb(230, 126, 34)
    };
    let fg = ColorRgba8::rgb(240, 244, 248);

    let bpm_whole = snap.bpm_x100 / 100;
    let bpm_frac = snap.bpm_x100 % 100;
    let header_text = format!(
        "R{:02} T{:02} | {:?} | {}.{:02} BPM | {}",
        snap.focus.focused_rack.get() + 1,
        snap.focus.selected_track.get() + 1,
        snap.active_screen,
        bpm_whole,
        bpm_frac,
        if snap.playing { "PLAY" } else { "STOP" }
    );

    let mut commands = vec![
        DrawCmd::Clear { color: bg },
        DrawCmd::FillRect {
            rect: header_rect,
            color: header_bg,
        },
        DrawCmd::TextLabel {
            rect: header_rect,
            text: header_text,
            color: fg,
        },
        DrawCmd::FillRect {
            rect: body_rect,
            color: body_bg,
        },
        DrawCmd::StrokeRect {
            rect: body_rect,
            color: accent,
            thickness: 2,
        },
        DrawCmd::FillRect {
            rect: footer_rect,
            color: footer_bg,
        },
    ];

    let mut touch_targets = Vec::with_capacity(4);
    let footer_labels = ["HOME", "MIXER", "SEQ", "FX"];
    let btn_w = SCREEN_W / 4;
    for (idx, label) in footer_labels.iter().enumerate() {
        let rect = RectI16::new((idx as u16 * btn_w) as i16, footer_y, btn_w, FOOTER_H);
        touch_targets.push(rect);
        commands.push(DrawCmd::StrokeRect {
            rect,
            color: fg,
            thickness: 1,
        });
        commands.push(DrawCmd::TextLabel {
            rect,
            text: (*label).to_string(),
            color: fg,
        });
    }

    let mut lamp_frame = LampFrame::new();
    let sel = snap.focus.selected_track.index();
    lamp_frame.pads_rgb[sel] = if snap.selected_track_muted {
        [SPI_LED_RGB_MAX, 0, 0]
    } else {
        [0, SPI_LED_RGB_MAX, 24]
    };
    lamp_frame.clamp_in_place();

    RenderPlan {
        frame_revision: snap.revision,
        active_screen: snap.active_screen,
        full_redraw: true,
        dirty_rects: vec![RectI16::FULL_SCREEN],
        commands,
        touch_targets,
        lamp_frame,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sp16_model::{AppModel, Command};

    #[test]
    fn pure_view_is_deterministic_and_satisfies_800x480_touch_rules() {
        let mut model = AppModel::new();
        model.dispatch(Command::TogglePlay);
        let snap = model.snapshot();

        let plan_a = view(&snap);
        let plan_b = view(&snap);
        assert_eq!(plan_a, plan_b);
        assert_eq!(plan_a.frame_revision, snap.revision);
        assert_eq!(plan_a.touch_targets.len(), 4);

        for target in &plan_a.touch_targets {
            assert!(target.meets_touch_target());
            assert_eq!(target.clamp_to_screen(), *target);
        }

        for rgb in plan_a
            .lamp_frame
            .pads_rgb
            .iter()
            .chain(plan_a.lamp_frame.step_rgb.iter())
        {
            assert!(rgb[0] <= SPI_LED_RGB_MAX);
            assert!(rgb[1] <= SPI_LED_RGB_MAX);
            assert!(rgb[2] <= SPI_LED_RGB_MAX);
        }
    }
}
