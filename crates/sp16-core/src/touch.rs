//! DSX1128 4-wire resistive touchscreen calibration and debounce pipeline (`#![no_std]`).
//!
//! Hardware truth (`docs/reference/hardware-atlas/01-hardware-protocols/touchscreen-and-display.md`):
//! - Native display canvas: `800 x 480 px` (`[0..=799] x [0..=479]`).
//! - Raw 10-bit ADC coordinates from M2 uCOM (`RX[0x2C..=0x2F]`): `0..=1023`, idle `<= 20`.
//! - Factory calibration: `rawLeft=940, rawRight=72, rawTop=87, rawBottom=866` mapped onto
//!   `720 x 405 + (40, 29)`.
//! - Debounce: `4`-sample (`12 ms` at `3 ms` SPI tick) steady window with `JUMP_MAX = 48`.

pub const SCREEN_WIDTH: u16 = 800;
pub const SCREEN_HEIGHT: u16 = 480;
pub const SCREEN_MAX_X: u16 = SCREEN_WIDTH - 1;
pub const SCREEN_MAX_Y: u16 = SCREEN_HEIGHT - 1;

pub const RAW_TOUCH_MAX: u16 = 1023;
pub const RAW_IDLE_THRESHOLD: u16 = 20;

pub const FACTORY_RAW_LEFT: f32 = 940.0;
pub const FACTORY_RAW_RIGHT: f32 = 72.0;
pub const FACTORY_RAW_TOP: f32 = 87.0;
pub const FACTORY_RAW_BOTTOM: f32 = 866.0;
pub const FACTORY_TARGET_WIDTH: f32 = 720.0;
pub const FACTORY_TARGET_HEIGHT: f32 = 405.0;
pub const FACTORY_OFFSET_X: f32 = 40.0;
pub const FACTORY_OFFSET_Y: f32 = 29.0;

pub const DEBOUNCE_SAMPLES: u8 = 4;
pub const JUMP_MAX: u16 = 48;
pub const JUMP_REACQUIRE_SAMPLES: u8 = 3;
pub const MIN_CAL_DET: f32 = 1e-6;
pub const MIN_CAL_RAW_SPAN: u16 = 200;

/// Calibrated native display coordinate strictly bounded to `[0..=799] x [0..=479]`.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub struct TouchPoint {
    pub x: u16,
    pub y: u16,
}

impl TouchPoint {
    #[inline]
    pub const fn new_clamped(x: u16, y: u16) -> Self {
        Self {
            x: if x > SCREEN_MAX_X { SCREEN_MAX_X } else { x },
            y: if y > SCREEN_MAX_Y { SCREEN_MAX_Y } else { y },
        }
    }

    #[inline]
    pub fn from_f32_clamped(x: f32, y: f32) -> Self {
        let cx = if !x.is_finite() || x <= 0.0 {
            0
        } else if x >= SCREEN_MAX_X as f32 {
            SCREEN_MAX_X
        } else {
            (x + 0.5) as u16
        };

        let cy = if !y.is_finite() || y <= 0.0 {
            0
        } else if y >= SCREEN_MAX_Y as f32 {
            SCREEN_MAX_Y
        } else {
            (y + 0.5) as u16
        };

        Self::new_clamped(cx, cy)
    }
}

/// Raw 10-bit ADC sample (`0..=1023`) from M2 uCOM `DSX1128` (`RX[0x2C..=0x2F]`).
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub struct RawTouchSample {
    pub x: u16,
    pub y: u16,
}

impl RawTouchSample {
    pub const IDLE: Self = Self { x: 0, y: 0 };

    #[inline]
    pub const fn new(x: u16, y: u16) -> Self {
        Self {
            x: if x > RAW_TOUCH_MAX { RAW_TOUCH_MAX } else { x },
            y: if y > RAW_TOUCH_MAX { RAW_TOUCH_MAX } else { y },
        }
    }

    #[inline]
    pub const fn from_raw_unclamped(x: u16, y: u16) -> Self {
        Self { x, y }
    }

    #[inline]
    pub const fn is_idle(self) -> bool {
        self.x <= RAW_IDLE_THRESHOLD && self.y <= RAW_IDLE_THRESHOLD
    }

    #[inline]
    pub const fn is_active(self) -> bool {
        !self.is_idle()
    }

    #[inline]
    pub const fn is_in_range(self) -> bool {
        self.x <= RAW_TOUCH_MAX && self.y <= RAW_TOUCH_MAX
    }

    #[inline]
    pub const fn clamped(self) -> Self {
        Self::new(self.x, self.y)
    }
}

/// Errors returned when solving or validating a 2x3 affine touch calibration matrix.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum TouchCalError {
    NonFiniteInput,
    RawOutOfRange,
    InsufficientRawSpan,
    SingularMatrix,
}

/// 2x3 affine touch calibration matrix `[a, b, c, d, e, f]`:
/// `x' = a * rx + b * ry + c`
/// `y' = d * rx + e * ry + f`
#[derive(Copy, Clone, PartialEq, Debug)]
pub struct TouchCalibration {
    matrix: [f32; 6],
}

impl TouchCalibration {
    /// Factory default mapping `rawLeft=940, rawRight=72, rawTop=87, rawBottom=866`
    /// onto `720 x 405 + (40, 29)`.
    #[inline]
    pub const fn factory_default() -> Self {
        let dx = FACTORY_RAW_LEFT - FACTORY_RAW_RIGHT; // 868.0
        let dy = FACTORY_RAW_BOTTOM - FACTORY_RAW_TOP; // 779.0

        let a = -FACTORY_TARGET_WIDTH / dx;
        let b = 0.0;
        let c = FACTORY_OFFSET_X + (FACTORY_RAW_LEFT * FACTORY_TARGET_WIDTH) / dx;

        let d = 0.0;
        let e = FACTORY_TARGET_HEIGHT / dy;
        let f = FACTORY_OFFSET_Y - (FACTORY_RAW_TOP * FACTORY_TARGET_HEIGHT) / dy;

        Self {
            matrix: [a, b, c, d, e, f],
        }
    }

    /// Constructs a calibration from explicit `[a, b, c, d, e, f]` coefficients,
    /// rejecting non-finite values or singular transforms (`|a*e - b*d| < 1e-6`).
    pub fn from_matrix(matrix: [f32; 6]) -> Result<Self, TouchCalError> {
        for coeff in matrix {
            if !coeff.is_finite() {
                return Err(TouchCalError::NonFiniteInput);
            }
        }
        let det = matrix[0] * matrix[4] - matrix[1] * matrix[3];
        if !det.is_finite() || det.abs() < MIN_CAL_DET {
            return Err(TouchCalError::SingularMatrix);
        }
        Ok(Self { matrix })
    }

    /// Solves the 2x3 affine transform from 5 calibration points using least-squares
    /// 3x3 normal equations.
    ///
    /// Rejects non-finite targets, out-of-range raw samples (`> 1023`), raw X or Y span
    /// `< 200`, and singular normal/affine matrices (`|det| < 1e-6`).
    pub fn solve_5_point(
        targets: [(f32, f32); 5],
        raw: [RawTouchSample; 5],
    ) -> Result<Self, TouchCalError> {
        let mut min_x = u16::MAX;
        let mut max_x = 0u16;
        let mut min_y = u16::MAX;
        let mut max_y = 0u16;

        for i in 0..5 {
            if !targets[i].0.is_finite() || !targets[i].1.is_finite() {
                return Err(TouchCalError::NonFiniteInput);
            }
            if !raw[i].is_in_range() {
                return Err(TouchCalError::RawOutOfRange);
            }
            if raw[i].x < min_x {
                min_x = raw[i].x;
            }
            if raw[i].x > max_x {
                max_x = raw[i].x;
            }
            if raw[i].y < min_y {
                min_y = raw[i].y;
            }
            if raw[i].y > max_y {
                max_y = raw[i].y;
            }
        }

        if max_x.saturating_sub(min_x) < MIN_CAL_RAW_SPAN
            || max_y.saturating_sub(min_y) < MIN_CAL_RAW_SPAN
        {
            return Err(TouchCalError::InsufficientRawSpan);
        }

        // Compute centered 3x3 normal equations A^T A * theta = A^T y in f64 for
        // numerical conditioning. Centering (u = rx - mean_x, v = ry - mean_y) keeps
        // det(A^T A) = 5 * det(S) algebraically exact without catastrophic cancellation.
        let mut sum_x = 0.0_f64;
        let mut sum_y = 0.0_f64;
        let mut sum_tx = 0.0_f64;
        let mut sum_ty = 0.0_f64;

        for i in 0..5 {
            sum_x += raw[i].x as f64;
            sum_y += raw[i].y as f64;
            sum_tx += targets[i].0 as f64;
            sum_ty += targets[i].1 as f64;
        }

        let mean_x = sum_x / 5.0;
        let mean_y = sum_y / 5.0;
        let mean_tx = sum_tx / 5.0;
        let mean_ty = sum_ty / 5.0;

        let mut s_uu = 0.0_f64;
        let mut s_uv = 0.0_f64;
        let mut s_vv = 0.0_f64;
        let mut s_utx = 0.0_f64;
        let mut s_vtx = 0.0_f64;
        let mut s_uty = 0.0_f64;
        let mut s_vty = 0.0_f64;

        for i in 0..5 {
            let u = raw[i].x as f64 - mean_x;
            let v = raw[i].y as f64 - mean_y;
            let dtx = targets[i].0 as f64 - mean_tx;
            let dty = targets[i].1 as f64 - mean_ty;

            s_uu += u * u;
            s_uv += u * v;
            s_vv += v * v;
            s_utx += u * dtx;
            s_vtx += v * dtx;
            s_uty += u * dty;
            s_vty += v * dty;
        }

        let det_s = s_uu * s_vv - s_uv * s_uv;
        let det_normal = 5.0 * det_s;
        if !det_normal.is_finite() || det_normal.abs() < MIN_CAL_DET as f64 {
            return Err(TouchCalError::SingularMatrix);
        }

        let a = (s_vv * s_utx - s_uv * s_vtx) / det_s;
        let b = (s_uu * s_vtx - s_uv * s_utx) / det_s;
        let c = mean_tx - a * mean_x - b * mean_y;

        let d = (s_vv * s_uty - s_uv * s_vty) / det_s;
        let e = (s_uu * s_vty - s_uv * s_uty) / det_s;
        let f = mean_ty - d * mean_x - e * mean_y;

        Self::from_matrix([a as f32, b as f32, c as f32, d as f32, e as f32, f as f32])
    }

    #[inline]
    pub const fn matrix(&self) -> [f32; 6] {
        self.matrix
    }

    #[inline]
    pub fn determinant(&self) -> f32 {
        self.matrix[0] * self.matrix[4] - self.matrix[1] * self.matrix[3]
    }

    /// Maps a raw 10-bit touch sample onto native `[0..=799] x [0..=479]` display coordinates.
    #[inline]
    pub fn map(&self, raw: RawTouchSample) -> TouchPoint {
        let clamped = raw.clamped();
        let rx = clamped.x as f32;
        let ry = clamped.y as f32;
        let x = self.matrix[0] * rx + self.matrix[1] * ry + self.matrix[2];
        let y = self.matrix[3] * rx + self.matrix[4] * ry + self.matrix[5];
        TouchPoint::from_f32_clamped(x, y)
    }

    /// Returns `true` if this calibration is plausible against a reference calibration.
    /// Rejects NaN/Inf, degenerate determinant (`|det| < 1e-6`), extreme scale delta
    /// vs reference (`scale < 0.5 || scale > 2.0`), or translation shift exceeding
    /// half screen (`> 400.0` px in X or `> 240.0` px in Y).
    /// Scale is compared via squared values to avoid `f32::sqrt()` in `#![no_std]`.
    pub fn is_plausible_against(&self, reference: &Self) -> bool {
        let det = self.determinant();
        if !det.is_finite() || det.abs() < 1e-6 {
            return false;
        }
        let ref_det = reference.determinant();
        if !ref_det.is_finite() || ref_det.abs() < 1e-6 {
            return false;
        }

        // Extract squared scale from both rows: X row = a^2 + b^2, Y row = d^2 + e^2.
        // Compare scale^2 < 0.25 (i.e. scale < 0.5) or scale^2 > 4.0 (i.e. scale > 2.0).
        let self_scale_sq = self.matrix[0] * self.matrix[0] + self.matrix[1] * self.matrix[1];
        let ref_scale_sq_x =
            reference.matrix[0] * reference.matrix[0] + reference.matrix[1] * reference.matrix[1];
        let self_scale_sq_y = self.matrix[3] * self.matrix[3] + self.matrix[4] * self.matrix[4];
        let ref_scale_sq_y =
            reference.matrix[3] * reference.matrix[3] + reference.matrix[4] * reference.matrix[4];
        if self_scale_sq < 0.25 || self_scale_sq > 4.0 {
            return false;
        }
        if ref_scale_sq_x < 0.25 || ref_scale_sq_x > 4.0 {
            return false;
        }
        if self_scale_sq_y < 0.25 || self_scale_sq_y > 4.0 {
            return false;
        }
        if ref_scale_sq_y < 0.25 || ref_scale_sq_y > 4.0 {
            return false;
        }
        // Relative scale ratio self/ref must stay within [0.25, 4.0] (linear 0.5x..=2.0x).
        if self_scale_sq < 0.25 * ref_scale_sq_x || self_scale_sq > 4.0 * ref_scale_sq_x {
            return false;
        }
        if self_scale_sq_y < 0.25 * ref_scale_sq_y || self_scale_sq_y > 4.0 * ref_scale_sq_y {
            return false;
        }

        // Translation shift: difference in the c,f offsets after normalizing for scale.
        let self_tx = self.matrix[2];
        let self_ty = self.matrix[5];
        let ref_tx = reference.matrix[2];
        let ref_ty = reference.matrix[5];

        // Avoid sqrt/div by comparing squared shifts against (400 * scale)^2 and (240 * scale)^2.
        // shift_x <= 400.0  <=>  shift_x^2 <= 400^2 * scale_sq  <=>  shift_x^2 / scale_sq <= 160000
        // But to avoid division, we compare: shift_x^2 <= 160000 * scale_sq
        let shift_x_sq = (self_tx - ref_tx).abs() * (self_tx - ref_tx).abs();
        let shift_y_sq = (self_ty - ref_ty).abs() * (self_ty - ref_ty).abs();
        let max_shift_sq_x = 160_000.0 * self_scale_sq; // 400^2
        let max_shift_sq_y = 57_600.0 * self_scale_sq_y; // 240^2

        shift_x_sq <= max_shift_sq_x && shift_y_sq <= max_shift_sq_y
    }

    /// Composes two calibrations: `other(self(raw))`, returning the combined calibration.
    /// Falls back to `*self` if the composed matrix has any non-finite coefficient or
    /// a degenerate determinant (`|det| < MIN_CAL_DET`).
    pub fn compose(&self, other: &Self) -> Self {
        let a = self.matrix[0];
        let b = self.matrix[1];
        let c = self.matrix[2];
        let d = self.matrix[3];
        let e = self.matrix[4];
        let f = self.matrix[5];

        let a2 = other.matrix[0];
        let b2 = other.matrix[1];
        let c2 = other.matrix[2];
        let d2 = other.matrix[3];
        let e2 = other.matrix[4];
        let f2 = other.matrix[5];

        let matrix = [
            a2 * a + b2 * d,
            a2 * b + b2 * e,
            a2 * c + b2 * f + c2,
            d2 * a + e2 * d,
            d2 * b + e2 * e,
            d2 * c + e2 * f + f2,
        ];

        for coeff in matrix {
            if !coeff.is_finite() {
                return *self;
            }
        }
        let det = matrix[0] * matrix[4] - matrix[1] * matrix[3];
        if !det.is_finite() || det.abs() < MIN_CAL_DET {
            return *self;
        }
        Self { matrix }
    }
}

impl Default for TouchCalibration {
    #[inline]
    fn default() -> Self {
        Self::factory_default()
    }
}

/// Output event from the `DSX1128` 4-sample resistive touch debouncer.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug, Default)]
pub enum TouchEvent {
    Down(TouchPoint),
    Move(TouchPoint),
    Up,
    #[default]
    None,
}

/// `DSX1128` 4-sample (`12 ms`) steady debouncer with `JUMP_MAX = 48` glitch rejection.
#[derive(Copy, Clone, PartialEq, Debug)]
pub struct Dsx1128Debouncer {
    calibration: TouchCalibration,
    pressed: bool,
    steady_count: u8,
    release_count: u8,
    jump_count: u8,
    last_raw: Option<RawTouchSample>,
    last_point: Option<TouchPoint>,
}

impl Dsx1128Debouncer {
    #[inline]
    pub const fn new(calibration: TouchCalibration) -> Self {
        Self {
            calibration,
            pressed: false,
            steady_count: 0,
            release_count: 0,
            jump_count: 0,
            last_raw: None,
            last_point: None,
        }
    }

    #[inline]
    pub const fn calibration(&self) -> TouchCalibration {
        self.calibration
    }

    #[inline]
    pub fn set_calibration(&mut self, calibration: TouchCalibration) {
        self.calibration = calibration;
    }

    #[inline]
    pub const fn is_pressed(&self) -> bool {
        self.pressed
    }

    #[inline]
    pub const fn last_point(&self) -> Option<TouchPoint> {
        self.last_point
    }

    #[inline]
    pub fn reset(&mut self) {
        self.pressed = false;
        self.steady_count = 0;
        self.release_count = 0;
        self.jump_count = 0;
        self.last_raw = None;
        self.last_point = None;
    }

    /// Feeds one raw `DSX1128` sample (at `3 ms` panel SPI cadence) and emits
    /// `Down`, `Move`, `Up`, or `None`.
    pub fn process(&mut self, raw: RawTouchSample) -> TouchEvent {
        if raw.is_idle() || !raw.is_in_range() {
            if !self.pressed {
                self.steady_count = 0;
                self.jump_count = 0;
                self.last_raw = None;
                return TouchEvent::None;
            }

            self.release_count = self.release_count.saturating_add(1);
            if self.release_count >= DEBOUNCE_SAMPLES {
                self.reset();
                return TouchEvent::Up;
            }
            return TouchEvent::None;
        }

        if !self.pressed {
            if let Some(prev) = self.last_raw {
                if raw.x.abs_diff(prev.x) > JUMP_MAX || raw.y.abs_diff(prev.y) > JUMP_MAX {
                    self.last_raw = Some(raw);
                    self.steady_count = 1;
                    return TouchEvent::None;
                }
            }

            self.last_raw = Some(raw);
            self.steady_count = self.steady_count.saturating_add(1);
            if self.steady_count >= DEBOUNCE_SAMPLES {
                self.pressed = true;
                self.release_count = 0;
                self.jump_count = 0;
                let pt = self.calibration.map(raw);
                self.last_point = Some(pt);
                return TouchEvent::Down(pt);
            }
            return TouchEvent::None;
        }

        // Currently pressed: reset release counter and reject single-frame jump spikes.
        self.release_count = 0;
        if let Some(prev) = self.last_raw {
            if raw.x.abs_diff(prev.x) > JUMP_MAX || raw.y.abs_diff(prev.y) > JUMP_MAX {
                self.jump_count = self.jump_count.saturating_add(1);
                if self.jump_count < JUMP_REACQUIRE_SAMPLES {
                    return TouchEvent::None;
                }
                self.jump_count = 0;
                self.last_raw = Some(raw);
                let pt = self.calibration.map(raw);
                if let Some(prev) = self.last_point {
                    if pt.x.abs_diff(prev.x) <= 2 && pt.y.abs_diff(prev.y) <= 2 {
                        self.last_point = Some(pt);
                        return TouchEvent::None;
                    }
                }
                self.last_point = Some(pt);
                return TouchEvent::Move(pt);
            }
        }
        self.jump_count = 0;

        self.last_raw = Some(raw);
        let pt = self.calibration.map(raw);
        if let Some(prev) = self.last_point {
            if pt.x.abs_diff(prev.x) <= 2 && pt.y.abs_diff(prev.y) <= 2 {
                self.last_point = Some(pt);
                return TouchEvent::None;
            }
        }
        self.last_point = Some(pt);
        TouchEvent::Move(pt)
    }
}

impl Default for Dsx1128Debouncer {
    #[inline]
    fn default() -> Self {
        Self::new(TouchCalibration::factory_default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn touch_point_clamps_strictly_to_800x480() {
        assert_eq!(TouchPoint::new_clamped(0, 0), TouchPoint { x: 0, y: 0 });
        assert_eq!(
            TouchPoint::new_clamped(999, 600),
            TouchPoint { x: 799, y: 479 }
        );
        assert_eq!(
            TouchPoint::from_f32_clamped(-10.0, 999.9),
            TouchPoint { x: 0, y: 479 }
        );
        assert_eq!(
            TouchPoint::from_f32_clamped(f32::NAN, f32::INFINITY),
            TouchPoint { x: 0, y: 0 }
        );
    }

    #[test]
    fn raw_touch_idle_threshold_and_range() {
        assert!(RawTouchSample { x: 0, y: 0 }.is_idle());
        assert!(RawTouchSample { x: 4, y: 3 }.is_idle());
        assert!(RawTouchSample { x: 20, y: 20 }.is_idle());
        assert!(!RawTouchSample { x: 21, y: 20 }.is_idle());
        assert!(!RawTouchSample { x: 20, y: 21 }.is_idle());
        assert!(!RawTouchSample { x: 1024, y: 500 }.is_in_range());
    }

    #[test]
    fn factory_default_maps_calibrated_box_exactly() {
        let cal = TouchCalibration::factory_default();
        assert!(cal.determinant().abs() >= MIN_CAL_DET);

        let top_left = cal.map(RawTouchSample::new(940, 87));
        let top_right = cal.map(RawTouchSample::new(72, 87));
        let bot_left = cal.map(RawTouchSample::new(940, 866));
        let bot_right = cal.map(RawTouchSample::new(72, 866));

        assert_eq!(top_left, TouchPoint { x: 40, y: 29 });
        assert_eq!(top_right, TouchPoint { x: 760, y: 29 });
        assert_eq!(bot_left, TouchPoint { x: 40, y: 434 });
        assert_eq!(bot_right, TouchPoint { x: 760, y: 434 });

        // Out-of-box raw values still clamp strictly within [0..799] x [0..479].
        let extreme_a = cal.map(RawTouchSample::new(1023, 0));
        let extreme_b = cal.map(RawTouchSample::new(0, 1023));
        assert!(extreme_a.x <= 799 && extreme_a.y <= 479);
        assert!(extreme_b.x <= 799 && extreme_b.y <= 479);
    }

    #[test]
    fn solve_5_point_recovers_factory_affine_and_rejects_degenerate_inputs() {
        let targets = [
            (40.0, 29.0),
            (760.0, 29.0),
            (40.0, 434.0),
            (760.0, 434.0),
            (400.0, 231.5),
        ];
        let raw = [
            RawTouchSample::new(940, 87),
            RawTouchSample::new(72, 87),
            RawTouchSample::new(940, 866),
            RawTouchSample::new(72, 866),
            RawTouchSample::new(506, 477),
        ];

        let solved = TouchCalibration::solve_5_point(targets, raw);
        assert!(solved.is_ok());
        if let Ok(cal) = solved {
            assert!(cal.determinant().abs() >= MIN_CAL_DET);
            let p_tl = cal.map(raw[0]);
            let p_br = cal.map(raw[3]);
            let p_mid = cal.map(raw[4]);
            assert!(p_tl.x.abs_diff(40) <= 1 && p_tl.y.abs_diff(29) <= 1);
            assert!(p_br.x.abs_diff(760) <= 1 && p_br.y.abs_diff(434) <= 1);
            assert!(p_mid.x.abs_diff(400) <= 1 && p_mid.y.abs_diff(232) <= 1);
        }

        // Collinear raw points -> SingularMatrix.
        let collinear_raw = [
            RawTouchSample::new(100, 100),
            RawTouchSample::new(250, 250),
            RawTouchSample::new(400, 400),
            RawTouchSample::new(550, 550),
            RawTouchSample::new(700, 700),
        ];
        assert_eq!(
            TouchCalibration::solve_5_point(targets, collinear_raw),
            Err(TouchCalError::SingularMatrix)
        );

        // Raw span < 200 -> InsufficientRawSpan.
        let tiny_span = [
            RawTouchSample::new(500, 500),
            RawTouchSample::new(550, 500),
            RawTouchSample::new(500, 550),
            RawTouchSample::new(550, 550),
            RawTouchSample::new(525, 525),
        ];
        assert_eq!(
            TouchCalibration::solve_5_point(targets, tiny_span),
            Err(TouchCalError::InsufficientRawSpan)
        );

        // Non-finite target -> NonFiniteInput.
        let mut bad_targets = targets;
        bad_targets[2].0 = f32::NAN;
        assert_eq!(
            TouchCalibration::solve_5_point(bad_targets, raw),
            Err(TouchCalError::NonFiniteInput)
        );
    }

    #[test]
    fn dsx1128_debouncer_enforces_4_sample_window_and_jump_max() {
        let mut db = Dsx1128Debouncer::default();

        // Idle noise stays None.
        for _ in 0..8 {
            assert_eq!(db.process(RawTouchSample::new(4, 3)), TouchEvent::None);
        }

        // 3 steady samples are not yet Down.
        assert_eq!(db.process(RawTouchSample::new(506, 477)), TouchEvent::None);
        assert_eq!(db.process(RawTouchSample::new(507, 478)), TouchEvent::None);
        assert_eq!(db.process(RawTouchSample::new(506, 476)), TouchEvent::None);
        assert!(!db.is_pressed());

        // 4th steady sample triggers Down.
        let down = db.process(RawTouchSample::new(505, 477));
        assert!(matches!(down, TouchEvent::Down(_)));
        assert!(db.is_pressed());

        // Normal drag within JUMP_MAX emits Move.
        let mv = db.process(RawTouchSample::new(520, 480));
        assert!(matches!(mv, TouchEvent::Move(_)));

        // Single-frame glitch exceeding JUMP_MAX=48 is rejected.
        assert_eq!(db.process(RawTouchSample::new(900, 100)), TouchEvent::None);

        // Next valid sample resumes Move seamlessly.
        let mv2 = db.process(RawTouchSample::new(525, 482));
        assert!(matches!(mv2, TouchEvent::Move(_)));

        // Transient 1-frame idle bounce does not emit Up.
        assert_eq!(db.process(RawTouchSample::IDLE), TouchEvent::None);
        assert!(db.is_pressed());
        assert_eq!(db.process(RawTouchSample::new(526, 483)), TouchEvent::None);

        // 4 consecutive idle frames emit Up.
        assert_eq!(db.process(RawTouchSample::IDLE), TouchEvent::None);
        assert_eq!(db.process(RawTouchSample::IDLE), TouchEvent::None);
        assert_eq!(db.process(RawTouchSample::IDLE), TouchEvent::None);
        assert_eq!(db.process(RawTouchSample::IDLE), TouchEvent::Up);
        assert!(!db.is_pressed());
    }

    #[test]
    fn dsx1128_debouncer_reacquires_after_fast_drag() {
        let mut db = Dsx1128Debouncer::default();
        for _ in 0..DEBOUNCE_SAMPLES {
            let ev = db.process(RawTouchSample::new(200, 200));
            let _ = ev;
        }
        assert!(db.is_pressed());

        // Fast drag: successive samples exceed JUMP_MAX=48 from the last accepted point.
        assert_eq!(db.process(RawTouchSample::new(300, 200)), TouchEvent::None);
        assert_eq!(db.process(RawTouchSample::new(400, 200)), TouchEvent::None);
        assert!(matches!(
            db.process(RawTouchSample::new(500, 200)),
            TouchEvent::Move(_)
        ));

        // Subsequent normal movement continues emitting Move.
        assert!(matches!(
            db.process(RawTouchSample::new(520, 210)),
            TouchEvent::Move(_)
        ));
    }

    #[test]
    fn dsx1128_debouncer_suppresses_2px_jitter_while_held() {
        let mut db = Dsx1128Debouncer::default();
        for _ in 0..DEBOUNCE_SAMPLES {
            let _ = db.process(RawTouchSample::new(506, 477));
        }
        assert!(db.is_pressed());
        let first = db.process(RawTouchSample::new(507, 478));
        // small jitter <= 2px suppressed
        assert_eq!(first, TouchEvent::None);
        // larger move emits
        let mv = db.process(RawTouchSample::new(520, 490));
        assert!(matches!(mv, TouchEvent::Move(_)));
    }

    #[test]
    fn touch_calibration_is_plausible_against() {
        let cal = TouchCalibration::factory_default();
        let ref_cal = TouchCalibration::factory_default();

        // Same calibration is plausible.
        assert!(cal.is_plausible_against(&ref_cal));

        // Slightly shifted calibration should be plausible within half-screen bounds.
        let mut shifted = TouchCalibration::factory_default();
        shifted.matrix[2] += 100.0; // shift x by +100 px (<= 400)
        shifted.matrix[5] += 50.0; // shift y by +50 px (<= 240)
        assert!(cal.is_plausible_against(&shifted));

        // Large shift (> half screen) must fail.
        let mut large_shift = TouchCalibration::factory_default();
        large_shift.matrix[2] += 500.0; // shift x by +500 px > 400
        large_shift.matrix[5] += 300.0; // shift y by +300 px > 240
        assert!(!cal.is_plausible_against(&large_shift));
    }

    #[test]
    fn touch_calibration_plausibility_validates_both_x_and_y_rows() -> Result<(), TouchCalError> {
        let unit = TouchCalibration::from_matrix([1.0, 0.0, 10.0, 0.0, 1.0, 20.0])?;

        // X row is plausible (a^2+b^2=1.0 both), but Y row is degenerate/too large.
        let y_too_large = TouchCalibration::from_matrix([1.0, 0.0, 10.0, 0.0, 10.0, 20.0])?;
        assert!(!y_too_large.is_plausible_against(&unit));
        assert!(!unit.is_plausible_against(&y_too_large));

        // X row is plausible, but Y row is too small (0.1^2=0.01 < 0.25).
        let y_too_small = TouchCalibration::from_matrix([1.0, 0.0, 10.0, 0.0, 0.1, 20.0])?;
        assert!(!y_too_small.is_plausible_against(&unit));
        assert!(!unit.is_plausible_against(&y_too_small));

        // Both rows inside absolute bounds, but relative Y ratio (2^2 / 1^2 = 4.0 ok;
        // 2.1^2 = 4.41 > 4.0 is already absolute, use 0.4x relative: (0.4)^2 = 0.16 < 0.25
        // of unit Y while absolute is within [0.25, 4.0] via 0.6 vs 2.0: ratio 9/4 > 4).
        let ref_y_2 = TouchCalibration::from_matrix([1.0, 0.0, 10.0, 0.0, 2.0, 20.0])?;
        let self_y_06 = TouchCalibration::from_matrix([1.0, 0.0, 10.0, 0.0, 0.6, 20.0])?;
        assert!(!self_y_06.is_plausible_against(&ref_y_2));
        assert!(!ref_y_2.is_plausible_against(&self_y_06));

        // Exact Y-row scale lower/upper squared boundaries pass.
        let min_y = TouchCalibration::from_matrix([1.0, 0.0, 10.0, 0.0, 0.5, 20.0])?;
        let max_y = TouchCalibration::from_matrix([1.0, 0.0, 10.0, 0.0, 2.0, 20.0])?;
        assert!(min_y.is_plausible_against(&unit));
        assert!(max_y.is_plausible_against(&unit));
        Ok(())
    }

    #[test]
    fn raw_touch_sample_unclamped_preserves_out_of_range_hardware_frames() {
        let raw = RawTouchSample::from_raw_unclamped(0xFFFF, 1024);
        assert_eq!(raw.x, 0xFFFF);
        assert_eq!(raw.y, 1024);
        assert!(!raw.is_in_range());

        // Debouncer rejects out-of-range frames instead of treating clamped (1023,1023) as touch.
        let mut db = Dsx1128Debouncer::default();
        for _ in 0..8 {
            assert_eq!(db.process(raw), TouchEvent::None);
        }
        assert!(!db.is_pressed());
    }

    #[test]
    fn touch_calibration_rejects_relative_scale_ratio_out_of_range() -> Result<(), TouchCalError> {
        let small_scale = TouchCalibration::from_matrix([0.5, 0.0, 10.0, 0.0, 0.5, 20.0])?;
        let large_scale = TouchCalibration::from_matrix([2.0, 0.0, 10.0, 0.0, 2.0, 20.0])?;
        assert!(!small_scale.is_plausible_against(&large_scale));
        assert!(!large_scale.is_plausible_against(&small_scale));
        Ok(())
    }

    #[test]
    fn touch_calibration_compose() {
        let cal = TouchCalibration::factory_default();
        let identity = TouchCalibration {
            matrix: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
        };

        // Composing with the true 2D affine identity matrix yields the original calibration.
        assert_eq!(cal.compose(&identity), cal);

        // Composing with a +50 px X translation shifts matrix[2] by +50.
        let after_shift = TouchCalibration {
            matrix: [1.0, 0.0, 50.0, 0.0, 1.0, 0.0],
        };
        let composed = cal.compose(&after_shift);
        assert!((composed.matrix[2] - (cal.matrix[2] + 50.0)).abs() < 1e-4);
    }

    #[test]
    fn touch_calibration_compose_falls_back_on_invalid_result() {
        let base = TouchCalibration::factory_default();
        let singular = TouchCalibration {
            matrix: [0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        };
        assert_eq!(base.compose(&singular), base);

        let non_finite = TouchCalibration {
            matrix: [f32::NAN, 0.0, 0.0, 0.0, 1.0, 0.0],
        };
        assert_eq!(base.compose(&non_finite), base);

        let tiny_det = TouchCalibration {
            matrix: [1.0e-7, 0.0, 0.0, 0.0, 1.0, 0.0],
        };
        assert_eq!(base.compose(&tiny_det), base);
    }
}
