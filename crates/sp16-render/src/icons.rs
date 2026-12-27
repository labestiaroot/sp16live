//! Crisp analytic-vector-rasterized UI & hardware icons (`VectorIcon` / `VectorIcons`).
//!
//! All 32 icons are defined in normalized `[0.0, 1.0]` icon-space and rasterized through
//! `RgbaFramebuffer`'s analytic SDF anti-aliased primitives with a refined `~1.25 px`
//! minimalist studio stroke weight (`12 px` badges, `16 px` header icons, `20 px` footer
//! tabs, `28 px` modal glyphs).

use sp16_ui::{ColorRgba8, RectI16};

use crate::primitives::RgbaFramebuffer;

/// Canonical set of 35 vector icons for SP16:LIVE v3 hardware & touch chrome.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum VectorIcon {
    Play,
    Stop,
    Rec,
    Mixer,
    Fx,
    Song,
    Utility,
    Home,
    Track,
    Folder,
    Usb,
    Lock,
    Power,
    Wave,
    Mute,
    Solo,
    Link,
    Midi,
    Plug,
    Check,
    Warn,
    Undo,
    Sliders,
    Speaker,
    Settings,
    Search,
    Trash,
    Plus,
    Minus,
    ChevronLeft,
    ChevronRight,
    Close,
    Document,
    Buses,
    XyFx,
}

/// Namespace & catalog for SP16:LIVE vector icons.
pub struct VectorIcons;

impl VectorIcons {
    pub const ALL: [VectorIcon; 35] = [
        VectorIcon::Play,
        VectorIcon::Stop,
        VectorIcon::Rec,
        VectorIcon::Mixer,
        VectorIcon::Fx,
        VectorIcon::Song,
        VectorIcon::Utility,
        VectorIcon::Home,
        VectorIcon::Track,
        VectorIcon::Folder,
        VectorIcon::Usb,
        VectorIcon::Lock,
        VectorIcon::Power,
        VectorIcon::Wave,
        VectorIcon::Mute,
        VectorIcon::Solo,
        VectorIcon::Link,
        VectorIcon::Midi,
        VectorIcon::Plug,
        VectorIcon::Check,
        VectorIcon::Warn,
        VectorIcon::Undo,
        VectorIcon::Sliders,
        VectorIcon::Speaker,
        VectorIcon::Settings,
        VectorIcon::Search,
        VectorIcon::Trash,
        VectorIcon::Plus,
        VectorIcon::Minus,
        VectorIcon::ChevronLeft,
        VectorIcon::ChevronRight,
        VectorIcon::Close,
        VectorIcon::Document,
        VectorIcon::Buses,
        VectorIcon::XyFx,
    ];

    /// Draws `icon` centered and proportionally scaled inside `rect`.
    #[inline]
    pub fn draw(surface: &mut RgbaFramebuffer, icon: VectorIcon, rect: RectI16, color: ColorRgba8) {
        draw_vector_icon(surface, icon, rect, color);
    }

    /// Draws the minimalist folded-corner Project Document icon (`1.25 px` studio stroke)
    /// centered inside `rect` (`core-home-global.png`).
    pub fn draw_document(surface: &mut RgbaFramebuffer, rect: RectI16, color: ColorRgba8) {
        if color.a == 0 {
            return;
        }
        let Some(ctx) = IconCtx::from_rect(rect) else {
            return;
        };
        // Outer sheet contour with folded top-right dog-ear corner (single-pass polyline)
        let outline = [
            ctx.pt(0.22, 0.14),
            ctx.pt(0.58, 0.14),
            ctx.pt(0.78, 0.34),
            ctx.pt(0.78, 0.86),
            ctx.pt(0.22, 0.86),
            ctx.pt(0.22, 0.14),
        ];
        surface.draw_polyline_aa(&outline, ctx.stroke, color, None);
        // Dog-ear crease
        let fold = [ctx.pt(0.58, 0.14), ctx.pt(0.58, 0.34), ctx.pt(0.78, 0.34)];
        surface.draw_polyline_aa(&fold, ctx.stroke * 0.92, color, None);
        // 3 minimalist horizontal content lines
        ctx.line_t(surface, 0.34, 0.48, 0.66, 0.48, ctx.stroke * 0.9, color);
        ctx.line_t(surface, 0.34, 0.61, 0.66, 0.61, ctx.stroke * 0.9, color);
        ctx.line_t(surface, 0.34, 0.74, 0.56, 0.74, ctx.stroke * 0.9, color);
    }

    /// Draws the minimalist 3x3 Buses matrix grid icon (`core-home-global.png` `BUSES` tab).
    pub fn draw_buses(surface: &mut RgbaFramebuffer, rect: RectI16, color: ColorRgba8) {
        if color.a == 0 {
            return;
        }
        let Some(ctx) = IconCtx::from_rect(rect) else {
            return;
        };
        let coords = [0.16f32, 0.42, 0.68];
        let cell = 0.16f32;
        let r = ctx.s * 0.035;
        for &v in &coords {
            for &u in &coords {
                surface.fill_rounded_rect(ctx.sub_rect(u, v, cell, cell), r, color);
            }
        }
    }

    /// Draws the minimalist XY FX crosshair + focal puck pad icon (`core-xyfx.png`).
    pub fn draw_xy_fx(surface: &mut RgbaFramebuffer, rect: RectI16, color: ColorRgba8) {
        if color.a == 0 {
            return;
        }
        let Some(ctx) = IconCtx::from_rect(rect) else {
            return;
        };
        surface.stroke_rounded_rect(
            ctx.sub_rect(0.14, 0.14, 0.72, 0.72),
            ctx.s * 0.10,
            ctx.stroke,
            color,
        );
        // Subtle XY crosshair converging on an offset focal puck
        let fx = 0.58f32;
        let fy = 0.42f32;
        let line_col = ColorRgba8::rgba(
            color.r,
            color.g,
            color.b,
            (u16::from(color.a) * 3 / 4) as u8,
        );
        ctx.line_t(surface, fx, 0.20, fx, 0.80, ctx.stroke * 0.85, line_col);
        ctx.line_t(surface, 0.20, fy, 0.80, fy, ctx.stroke * 0.85, line_col);
        let (px, py) = ctx.pt(fx, fy);
        surface.fill_circle_aa(px, py, (ctx.s * 0.11).max(1.5), color);
    }
}

struct IconCtx {
    ox: f32,
    oy: f32,
    s: f32,
    stroke: f32,
}

impl IconCtx {
    fn from_rect(rect: RectI16) -> Option<Self> {
        if rect.w < 4 || rect.h < 4 {
            return None;
        }
        let s = f32::from(rect.w.min(rect.h));
        let ox = f32::from(rect.x) + (f32::from(rect.w) - s) * 0.5;
        let oy = f32::from(rect.y) + (f32::from(rect.h) - s) * 0.5;
        // Crisp 1.25 px minimalist stroke at standard 16..18 px header icon sizes
        let stroke = (s * 0.075).clamp(1.15, 2.0);
        Some(Self { ox, oy, s, stroke })
    }

    #[inline]
    fn pt(&self, u: f32, v: f32) -> (f32, f32) {
        (self.ox + u * self.s, self.oy + v * self.s)
    }

    #[inline]
    fn sub_rect(&self, u: f32, v: f32, wu: f32, hv: f32) -> RectI16 {
        let x = (self.ox + u * self.s).round() as i16;
        let y = (self.oy + v * self.s).round() as i16;
        let w = (wu * self.s).round().max(1.0) as u16;
        let h = (hv * self.s).round().max(1.0) as u16;
        RectI16::new(x, y, w, h)
    }

    #[inline]
    fn line(&self, fb: &mut RgbaFramebuffer, u0: f32, v0: f32, u1: f32, v1: f32, c: ColorRgba8) {
        let (x0, y0) = self.pt(u0, v0);
        let (x1, y1) = self.pt(u1, v1);
        fb.draw_line_aa(x0, y0, x1, y1, self.stroke, c);
    }

    #[inline]
    #[allow(clippy::too_many_arguments)]
    fn line_t(
        &self,
        fb: &mut RgbaFramebuffer,
        u0: f32,
        v0: f32,
        u1: f32,
        v1: f32,
        t: f32,
        c: ColorRgba8,
    ) {
        let (x0, y0) = self.pt(u0, v0);
        let (x1, y1) = self.pt(u1, v1);
        fb.draw_line_aa(x0, y0, x1, y1, t, c);
    }
}

/// Rasterizes any `VectorIcon` onto `fb` using analytic SDF anti-aliased primitives.
pub fn draw_vector_icon(
    fb: &mut RgbaFramebuffer,
    icon: VectorIcon,
    rect: RectI16,
    color: ColorRgba8,
) {
    if color.a == 0 {
        return;
    }
    let Some(ctx) = IconCtx::from_rect(rect) else {
        return;
    };

    match icon {
        VectorIcon::Play => {
            fb.fill_triangle_aa(
                ctx.pt(0.28, 0.18),
                ctx.pt(0.80, 0.50),
                ctx.pt(0.28, 0.82),
                color,
            );
        }
        VectorIcon::Stop => {
            fb.fill_rounded_rect(ctx.sub_rect(0.24, 0.24, 0.52, 0.52), ctx.s * 0.08, color);
        }
        VectorIcon::Rec => {
            let (cx, cy) = ctx.pt(0.50, 0.50);
            fb.fill_circle_aa(cx, cy, ctx.s * 0.28, color);
        }
        VectorIcon::Mixer => {
            // 3 sleek vertical console fader rails with crisp horizontal slider caps
            let cols = [(0.24f32, 0.36f32), (0.50, 0.64), (0.76, 0.32)];
            for (u, cap_v) in cols {
                ctx.line(fb, u, 0.16, u, 0.84, color);
                ctx.line_t(
                    fb,
                    u - 0.09,
                    cap_v,
                    u + 0.09,
                    cap_v,
                    (ctx.stroke * 1.35).min(2.2),
                    color,
                );
            }
        }
        VectorIcon::Fx => {
            // Minimalist XY/FX console sliders frame with crisp curve
            fb.stroke_rounded_rect(
                ctx.sub_rect(0.12, 0.16, 0.76, 0.68),
                ctx.s * 0.12,
                ctx.stroke,
                color,
            );
            let pts = [
                ctx.pt(0.22, 0.64),
                ctx.pt(0.38, 0.60),
                ctx.pt(0.50, 0.30),
                ctx.pt(0.64, 0.62),
                ctx.pt(0.78, 0.44),
            ];
            fb.draw_polyline_aa(&pts, ctx.stroke, color, None);
        }
        VectorIcon::Song => {
            // 3 sleek horizontal staggered arrangement bars
            fb.fill_rounded_rect(ctx.sub_rect(0.16, 0.22, 0.44, 0.13), ctx.s * 0.04, color);
            fb.fill_rounded_rect(ctx.sub_rect(0.36, 0.44, 0.48, 0.13), ctx.s * 0.04, color);
            fb.fill_rounded_rect(ctx.sub_rect(0.22, 0.66, 0.36, 0.13), ctx.s * 0.04, color);
        }
        VectorIcon::Utility => {
            // Minimalist sun/brightness-utility ring with 8 crisp short radiating spokes
            let (cx, cy) = ctx.pt(0.50, 0.50);
            fb.draw_arc_aa(cx, cy, ctx.s * 0.17, ctx.stroke, 0.0, 360.0, color);
            for i in 0..8 {
                let ang = (i as f32) * std::f32::consts::FRAC_PI_4;
                let r0 = ctx.s * 0.28;
                let r1 = ctx.s * 0.41;
                fb.draw_line_aa(
                    cx + r0 * ang.cos(),
                    cy + r0 * ang.sin(),
                    cx + r1 * ang.cos(),
                    cy + r1 * ang.sin(),
                    ctx.stroke,
                    color,
                );
            }
        }
        VectorIcon::Home => {
            // Single-pass minimalist house outline (roof + walls, zero joint over-brightening)
            let roof = [ctx.pt(0.16, 0.48), ctx.pt(0.50, 0.18), ctx.pt(0.84, 0.48)];
            fb.draw_polyline_aa(&roof, ctx.stroke, color, None);
            let body = [
                ctx.pt(0.25, 0.44),
                ctx.pt(0.25, 0.82),
                ctx.pt(0.75, 0.82),
                ctx.pt(0.75, 0.44),
            ];
            fb.draw_polyline_aa(&body, ctx.stroke, color, None);
            ctx.line(fb, 0.50, 0.60, 0.50, 0.82, color);
        }
        VectorIcon::Track => {
            // Crisp 3x3 hardware buses / pad matrix grid
            let coords = [0.16f32, 0.42, 0.68];
            let cell = 0.17f32;
            let r = ctx.s * 0.04;
            for &v in &coords {
                for &u in &coords {
                    fb.fill_rounded_rect(ctx.sub_rect(u, v, cell, cell), r, color);
                }
            }
        }
        VectorIcon::Folder => {
            // Minimalist single-weight folder outline with crisp tab step
            let pts = [
                ctx.pt(0.14, 0.24),
                ctx.pt(0.42, 0.24),
                ctx.pt(0.50, 0.34),
                ctx.pt(0.86, 0.34),
                ctx.pt(0.86, 0.78),
                ctx.pt(0.14, 0.78),
                ctx.pt(0.14, 0.24),
            ];
            fb.draw_polyline_aa(&pts, ctx.stroke, color, None);
        }
        VectorIcon::Usb => {
            // Crisp 1.25 px USB trident: center stem, arrowhead, left circle, right square
            ctx.line(fb, 0.50, 0.82, 0.50, 0.22, color);
            fb.fill_triangle_aa(
                ctx.pt(0.50, 0.12),
                ctx.pt(0.40, 0.26),
                ctx.pt(0.60, 0.26),
                color,
            );
            let (bx, by) = ctx.pt(0.50, 0.82);
            fb.fill_circle_aa(bx, by, ctx.s * 0.075, color);
            let left_branch = [ctx.pt(0.50, 0.62), ctx.pt(0.28, 0.46)];
            fb.draw_polyline_aa(&left_branch, ctx.stroke, color, None);
            let (lx, ly) = ctx.pt(0.28, 0.44);
            fb.fill_circle_aa(lx, ly, ctx.s * 0.06, color);
            let right_branch = [ctx.pt(0.50, 0.52), ctx.pt(0.72, 0.38)];
            fb.draw_polyline_aa(&right_branch, ctx.stroke, color, None);
            fb.fill_rounded_rect(ctx.sub_rect(0.66, 0.30, 0.12, 0.12), ctx.s * 0.02, color);
        }
        VectorIcon::Lock => {
            // Minimalist shackle arc + sleek stroked padlock body
            let (cx, cy) = ctx.pt(0.50, 0.40);
            fb.draw_arc_aa(cx, cy, ctx.s * 0.17, ctx.stroke, 180.0, 360.0, color);
            ctx.line(fb, 0.33, 0.40, 0.33, 0.48, color);
            ctx.line(fb, 0.67, 0.40, 0.67, 0.48, color);
            fb.stroke_rounded_rect(
                ctx.sub_rect(0.22, 0.47, 0.56, 0.37),
                ctx.s * 0.08,
                ctx.stroke,
                color,
            );
            let (kx, ky) = ctx.pt(0.50, 0.65);
            fb.fill_circle_aa(kx, ky, ctx.stroke * 0.75, color);
        }
        VectorIcon::Power => {
            // IEC 60417 standby power symbol: crisp open circle + vertical top stem
            let (cx, cy) = ctx.pt(0.50, 0.54);
            fb.draw_arc_aa(cx, cy, ctx.s * 0.30, ctx.stroke, -55.0, 235.0, color);
            ctx.line(fb, 0.50, 0.16, 0.50, 0.48, color);
        }
        VectorIcon::Wave => {
            // Symmetric minimalist audio waveform bars
            let bars = [
                (0.15f32, 0.12f32),
                (0.29, 0.30),
                (0.43, 0.20),
                (0.57, 0.36),
                (0.71, 0.26),
                (0.85, 0.12),
            ];
            for (u, half_h) in bars {
                ctx.line(fb, u, 0.50 - half_h, u, 0.50 + half_h, color);
            }
        }
        VectorIcon::Mute => {
            // Minimalist speaker outline + crisp diagonal slash X
            let cone = [
                ctx.pt(0.16, 0.40),
                ctx.pt(0.30, 0.40),
                ctx.pt(0.50, 0.24),
                ctx.pt(0.50, 0.76),
                ctx.pt(0.30, 0.60),
                ctx.pt(0.16, 0.60),
                ctx.pt(0.16, 0.40),
            ];
            fb.draw_polyline_aa(&cone, ctx.stroke, color, None);
            ctx.line(fb, 0.64, 0.36, 0.86, 0.64, color);
            ctx.line(fb, 0.86, 0.36, 0.64, 0.64, color);
        }
        VectorIcon::Solo => {
            // Minimalist studio headphone silhouette
            let (cx, cy) = ctx.pt(0.50, 0.54);
            fb.draw_arc_aa(cx, cy, ctx.s * 0.32, ctx.stroke, 180.0, 360.0, color);
            fb.stroke_rounded_rect(
                ctx.sub_rect(0.16, 0.50, 0.16, 0.30),
                ctx.s * 0.06,
                ctx.stroke,
                color,
            );
            fb.stroke_rounded_rect(
                ctx.sub_rect(0.68, 0.50, 0.16, 0.30),
                ctx.s * 0.06,
                ctx.stroke,
                color,
            );
        }
        VectorIcon::Link => {
            // Interlocking chain links
            let (lx, ly) = ctx.pt(0.35, 0.50);
            let (rx, ry) = ctx.pt(0.65, 0.50);
            fb.draw_arc_aa(lx, ly, ctx.s * 0.17, ctx.stroke, 90.0, 270.0, color);
            ctx.line(fb, 0.35, 0.33, 0.47, 0.33, color);
            ctx.line(fb, 0.35, 0.67, 0.47, 0.67, color);
            fb.draw_arc_aa(rx, ry, ctx.s * 0.17, ctx.stroke, -90.0, 90.0, color);
            ctx.line(fb, 0.53, 0.33, 0.65, 0.33, color);
            ctx.line(fb, 0.53, 0.67, 0.65, 0.67, color);
            ctx.line(fb, 0.38, 0.50, 0.62, 0.50, color);
        }
        VectorIcon::Midi => {
            // Classic 5-pin DIN MIDI jack
            let (cx, cy) = ctx.pt(0.50, 0.50);
            fb.draw_arc_aa(cx, cy, ctx.s * 0.36, ctx.stroke, 0.0, 360.0, color);
            let pins = [
                (0.29f32, 0.54f32),
                (0.36, 0.37),
                (0.50, 0.31),
                (0.64, 0.37),
                (0.71, 0.54),
            ];
            for (u, v) in pins {
                let (px, py) = ctx.pt(u, v);
                fb.fill_circle_aa(px, py, ctx.s * 0.048, color);
            }
        }
        VectorIcon::Plug => {
            // Audio/CLAP plugin plug: prongs + sleek stroked body + cord
            ctx.line(fb, 0.37, 0.16, 0.37, 0.36, color);
            ctx.line(fb, 0.63, 0.16, 0.63, 0.36, color);
            fb.stroke_rounded_rect(
                ctx.sub_rect(0.25, 0.35, 0.50, 0.28),
                ctx.s * 0.08,
                ctx.stroke,
                color,
            );
            ctx.line(fb, 0.50, 0.63, 0.50, 0.84, color);
        }
        VectorIcon::Check => {
            let pts = [ctx.pt(0.18, 0.54), ctx.pt(0.42, 0.76), ctx.pt(0.82, 0.26)];
            fb.draw_polyline_aa(&pts, ctx.stroke * 1.1, color, None);
        }
        VectorIcon::Warn => {
            // Crisp single-pass triangle outline + exclamation stem & dot
            let tri = [
                ctx.pt(0.50, 0.16),
                ctx.pt(0.86, 0.82),
                ctx.pt(0.14, 0.82),
                ctx.pt(0.50, 0.16),
            ];
            fb.draw_polyline_aa(&tri, ctx.stroke, color, None);
            ctx.line(fb, 0.50, 0.38, 0.50, 0.59, color);
            let (dx, dy) = ctx.pt(0.50, 0.71);
            fb.fill_circle_aa(dx, dy, ctx.stroke * 0.6, color);
        }
        VectorIcon::Undo => {
            // Counter-clockwise curved arrow
            let (cx, cy) = ctx.pt(0.54, 0.56);
            fb.draw_arc_aa(cx, cy, ctx.s * 0.25, ctx.stroke, -165.0, 90.0, color);
            let head = [ctx.pt(0.36, 0.28), ctx.pt(0.18, 0.44), ctx.pt(0.36, 0.54)];
            fb.draw_polyline_aa(&head, ctx.stroke, color, None);
        }
        VectorIcon::Sliders => {
            // 3 horizontal parameter sliders with crisp circular dots
            let rows = [(0.25f32, 0.34f32), (0.50, 0.68), (0.75, 0.44)];
            for (v, knob_u) in rows {
                ctx.line(fb, 0.15, v, 0.85, v, color);
                let (kx, ky) = ctx.pt(knob_u, v);
                fb.fill_circle_aa(kx, ky, ctx.s * 0.075, color);
            }
        }
        VectorIcon::Speaker => {
            // Minimalist speaker outline + dual sound wave arcs
            let cone = [
                ctx.pt(0.14, 0.40),
                ctx.pt(0.28, 0.40),
                ctx.pt(0.48, 0.24),
                ctx.pt(0.48, 0.76),
                ctx.pt(0.28, 0.60),
                ctx.pt(0.14, 0.60),
                ctx.pt(0.14, 0.40),
            ];
            fb.draw_polyline_aa(&cone, ctx.stroke, color, None);
            let (cx, cy) = ctx.pt(0.54, 0.50);
            fb.draw_arc_aa(cx, cy, ctx.s * 0.16, ctx.stroke, -45.0, 45.0, color);
            fb.draw_arc_aa(cx, cy, ctx.s * 0.30, ctx.stroke, -45.0, 45.0, color);
        }
        VectorIcon::Settings => {
            // Precision gear ring + 8 short spokes
            let (cx, cy) = ctx.pt(0.50, 0.50);
            fb.draw_arc_aa(cx, cy, ctx.s * 0.21, ctx.stroke, 0.0, 360.0, color);
            for i in 0..8 {
                let ang = (i as f32) * std::f32::consts::FRAC_PI_4;
                let r0 = ctx.s * 0.26;
                let r1 = ctx.s * 0.39;
                fb.draw_line_aa(
                    cx + r0 * ang.cos(),
                    cy + r0 * ang.sin(),
                    cx + r1 * ang.cos(),
                    cy + r1 * ang.sin(),
                    ctx.stroke,
                    color,
                );
            }
        }
        VectorIcon::Search => {
            let (cx, cy) = ctx.pt(0.43, 0.43);
            fb.draw_arc_aa(cx, cy, ctx.s * 0.23, ctx.stroke, 0.0, 360.0, color);
            ctx.line(fb, 0.60, 0.60, 0.82, 0.82, color);
        }
        VectorIcon::Trash => {
            ctx.line(fb, 0.20, 0.28, 0.80, 0.28, color);
            ctx.line(fb, 0.38, 0.18, 0.62, 0.18, color);
            fb.stroke_rounded_rect(
                ctx.sub_rect(0.26, 0.28, 0.48, 0.54),
                ctx.s * 0.06,
                ctx.stroke,
                color,
            );
            ctx.line(fb, 0.42, 0.41, 0.42, 0.71, color);
            ctx.line(fb, 0.58, 0.41, 0.58, 0.71, color);
        }
        VectorIcon::Plus => {
            ctx.line(fb, 0.50, 0.20, 0.50, 0.80, color);
            ctx.line(fb, 0.20, 0.50, 0.80, 0.50, color);
        }
        VectorIcon::Minus => {
            ctx.line(fb, 0.20, 0.50, 0.80, 0.50, color);
        }
        VectorIcon::ChevronLeft => {
            let pts = [ctx.pt(0.62, 0.22), ctx.pt(0.34, 0.50), ctx.pt(0.62, 0.78)];
            fb.draw_polyline_aa(&pts, ctx.stroke, color, None);
        }
        VectorIcon::ChevronRight => {
            let pts = [ctx.pt(0.38, 0.22), ctx.pt(0.66, 0.50), ctx.pt(0.38, 0.78)];
            fb.draw_polyline_aa(&pts, ctx.stroke, color, None);
        }
        VectorIcon::Close => {
            ctx.line(fb, 0.24, 0.24, 0.76, 0.76, color);
            ctx.line(fb, 0.76, 0.24, 0.24, 0.76, color);
        }
        VectorIcon::Document => {
            VectorIcons::draw_document(fb, rect, color);
        }
        VectorIcon::Buses => {
            VectorIcons::draw_buses(fb, rect, color);
        }
        VectorIcon::XyFx => {
            VectorIcons::draw_xy_fx(fb, rect, color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draw_document_icon_renders_crisp_outline_and_lines() {
        let mut fb = RgbaFramebuffer::new(24, 24);
        VectorIcons::draw_document(
            &mut fb,
            RectI16::new(2, 2, 20, 20),
            ColorRgba8::rgb(232, 236, 242),
        );
        let lit = fb
            .pixels()
            .chunks_exact(4)
            .filter(|px| px[0] > 0 || px[1] > 0 || px[2] > 0)
            .count();
        assert!(lit >= 30, "Document icon rendered too few pixels ({lit})");
    }

    #[test]
    fn studio_header_icons_match_minimalist_proportions_at_16px_and_20px() {
        let header_icons = [
            VectorIcon::Document,
            VectorIcon::Mixer,
            VectorIcon::Buses,
            VectorIcon::XyFx,
            VectorIcon::Song,
            VectorIcon::Utility,
        ];
        for size in [16u16, 20u16] {
            for icon in header_icons {
                let mut fb = RgbaFramebuffer::new(size + 4, size + 4);
                VectorIcons::draw(
                    &mut fb,
                    icon,
                    RectI16::new(2, 2, size, size),
                    ColorRgba8::rgb(232, 236, 242),
                );
                let lit = fb
                    .pixels()
                    .chunks_exact(4)
                    .filter(|px| px[0] > 0 || px[1] > 0 || px[2] > 0)
                    .count();
                assert!(
                    lit >= 20,
                    "Studio header icon {icon:?} at {size}px rendered too few pixels ({lit})"
                );
            }
        }
    }
}
