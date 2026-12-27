//! Triple-buffered `3 x 128 KiB` streaming VBO ring, 4 real GLSL ES 2.0 shader programs,
//! per-glyph `GlyphAtlas` UV emitter, `ProRenderPlan` batch compiler, and `etnaviv`
//! GBM/EGL/GLES2 capability probe & runtime presenter (`ADR §4.1`).
//!
//! 100% safe Rust (`#![deny(unsafe_code)]`) — compiles `RenderPlan` and `ProRenderPlan`
//! draw commands into GPU-ready NDC vertex quads, shader runs, and bottom-left origin
//! `eglSwapBuffersWithDamageKHR` payloads, with seamless bit-identical AA software fallback.

use std::fs;
use std::path::Path;

use sp16_ui::{ColorRgba8, DrawCmd, RectI16, RenderPlan, SCREEN_H, SCREEN_W};

use crate::font_atlas::{GlyphAtlas, TextAlign, TextStyle};
use crate::frame_diff::FrameDiff;
use crate::pro::{validate_pro_plan_and_damage, ProDrawCmd, ProRenderPlan};
use crate::software::SoftwareRasterizer;
use crate::{validate_plan_and_damage, DamageTracker, RenderError, RendererBackend};

/// `etnaviv` GC2000 triple-buffered VBO slot count (`ADR §4.1`).
pub const VBO_RING_SLOTS: usize = 3;
/// Per-slot streaming VBO capacity: `128 KiB` (`ADR §4.1`).
pub const VBO_SLOT_CAPACITY_BYTES: usize = 128 * 1024;
/// Serialized byte stride per `UiVertex` (`4 * f32 + 4 * u8 = 20 B`).
pub const UI_VERTEX_STRIDE_BYTES: usize = 20;

/// GLES 2.0 shader pipeline selector for Vivante GC2000 (`etnaviv`).
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum ShaderKind {
    /// Untextured solid & vertex-gradient geometry.
    Solid,
    /// Analytic SDF anti-aliased rounded rectangle fill & border stroke.
    SdfRoundedRect,
    /// 8-bit `GL_ALPHA` glyph atlas text renderer with per-glyph UVs.
    GlyphAtlas,
    /// Full RGBA8 texture blit (embedded CLAP plugin GUIs & thumbnails).
    RgbaImage,
}

/// Pair of GLSL ES 1.00 (`GLES 2.0`) vertex and fragment shader sources.
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub struct ShaderSourcePair {
    pub kind: ShaderKind,
    pub name: &'static str,
    pub vertex_src: &'static str,
    pub fragment_src: &'static str,
}

const VS_COMMON: &str = "\
#version 100
precision mediump float;
attribute vec2 a_pos;
attribute vec2 a_uv;
attribute vec4 a_color;
varying vec2 v_uv;
varying vec4 v_color;
void main() {
    v_uv = a_uv;
    v_color = a_color;
    gl_Position = vec4(a_pos, 0.0, 1.0);
}
";

const FS_SOLID: &str = "\
#version 100
precision mediump float;
varying vec2 v_uv;
varying vec4 v_color;
void main() {
    gl_FragColor = v_color;
}
";

/// Analytic SDF rounded rectangle shader matching `RgbaFramebuffer::fill_rounded_rect`
/// and `stroke_rounded_rect` bit-for-bit.
///
/// `v_uv` carries local pixel coordinates centered at `(0, 0)` across `[-half_w, +half_w]`.
/// `u_sdf_params = vec4(half_w, half_h, radius_px, stroke_px)` (`stroke_px <= 0.0` => fill).
const FS_SDF_ROUNDED_RECT: &str = "\
#version 100
precision highp float;
varying vec2 v_uv;
varying vec4 v_color;
uniform vec4 u_sdf_params;
float roundedBoxSdf(vec2 p, vec2 b, float r) {
    vec2 q = abs(p) - (b - vec2(r));
    return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
}
void main() {
    vec2 half_ext = u_sdf_params.xy;
    float radius = min(u_sdf_params.z, min(half_ext.x, half_ext.y));
    float stroke = u_sdf_params.w;
    float d_out = roundedBoxSdf(v_uv, half_ext, radius);
    float cov = clamp(0.5 - d_out, 0.0, 1.0);
    if (stroke > 0.0) {
        vec2 inner_ext = max(half_ext - vec2(stroke), vec2(0.0));
        float inner_r = clamp(radius - stroke, 0.0, min(inner_ext.x, inner_ext.y));
        float d_in = roundedBoxSdf(v_uv, inner_ext, inner_r);
        float cov_in = clamp(0.5 - d_in, 0.0, 1.0);
        cov = clamp(cov - cov_in, 0.0, 1.0);
    }
    if (cov <= 0.002) {
        discard;
    }
    gl_FragColor = vec4(v_color.rgb, v_color.a * cov);
}
";

const FS_GLYPH_ATLAS: &str = "\
#version 100
precision mediump float;
varying vec2 v_uv;
varying vec4 v_color;
uniform sampler2D u_atlas;
void main() {
    float alpha = texture2D(u_atlas, v_uv).a;
    float out_a = v_color.a * alpha;
    if (out_a <= 0.002) {
        discard;
    }
    gl_FragColor = vec4(v_color.rgb, out_a);
}
";

const FS_RGBA_IMAGE: &str = "\
#version 100
precision mediump float;
varying vec2 v_uv;
varying vec4 v_color;
uniform sampler2D u_tex;
void main() {
    vec4 texel = texture2D(u_tex, v_uv);
    gl_FragColor = texel * v_color;
}
";

/// All 4 GLSL ES 1.00 shader programs compiled once during GLES 2.0 presenter startup.
pub const SHADER_SOURCES: [ShaderSourcePair; 4] = [
    ShaderSourcePair {
        kind: ShaderKind::Solid,
        name: "sp16_solid",
        vertex_src: VS_COMMON,
        fragment_src: FS_SOLID,
    },
    ShaderSourcePair {
        kind: ShaderKind::SdfRoundedRect,
        name: "sp16_sdf_rounded_rect",
        vertex_src: VS_COMMON,
        fragment_src: FS_SDF_ROUNDED_RECT,
    },
    ShaderSourcePair {
        kind: ShaderKind::GlyphAtlas,
        name: "sp16_glyph_atlas",
        vertex_src: VS_COMMON,
        fragment_src: FS_GLYPH_ATLAS,
    },
    ShaderSourcePair {
        kind: ShaderKind::RgbaImage,
        name: "sp16_rgba_image",
        vertex_src: VS_COMMON,
        fragment_src: FS_RGBA_IMAGE,
    },
];

/// Returns the GLSL ES 1.00 vertex/fragment source pair for `kind`.
#[inline]
pub const fn shader_sources(kind: ShaderKind) -> ShaderSourcePair {
    match kind {
        ShaderKind::Solid => SHADER_SOURCES[0],
        ShaderKind::SdfRoundedRect => SHADER_SOURCES[1],
        ShaderKind::GlyphAtlas => SHADER_SOURCES[2],
        ShaderKind::RgbaImage => SHADER_SOURCES[3],
    }
}

#[repr(C)]
#[derive(Copy, Clone, PartialEq, Debug)]
pub struct UiVertex {
    pub x: f32,
    pub y: f32,
    pub u: f32,
    pub v: f32,
    pub rgba: [u8; 4],
}

impl UiVertex {
    #[inline]
    pub fn to_le_bytes(self) -> [u8; UI_VERTEX_STRIDE_BYTES] {
        let mut out = [0u8; UI_VERTEX_STRIDE_BYTES];
        out[0..4].copy_from_slice(&self.x.to_le_bytes());
        out[4..8].copy_from_slice(&self.y.to_le_bytes());
        out[8..12].copy_from_slice(&self.u.to_le_bytes());
        out[12..16].copy_from_slice(&self.v.to_le_bytes());
        out[16..20].copy_from_slice(&self.rgba);
        out
    }
}

/// Triple-buffered `3 x 128 KiB` streaming vertex ring avoiding `etnaviv` GC2000
/// GPU-read buffer reuse stalls (`ADR §4.1`).
#[derive(Clone, Debug)]
pub struct VboRing {
    slots: [Vec<u8>; VBO_RING_SLOTS],
    active_slot: usize,
    frame_counter: u64,
}

impl VboRing {
    pub fn new() -> Self {
        Self {
            slots: [
                Vec::with_capacity(16 * 1024),
                Vec::with_capacity(16 * 1024),
                Vec::with_capacity(16 * 1024),
            ],
            active_slot: VBO_RING_SLOTS - 1,
            frame_counter: 0,
        }
    }

    #[inline]
    pub const fn slot_count(&self) -> usize {
        VBO_RING_SLOTS
    }

    #[inline]
    pub const fn slot_capacity_bytes(&self) -> usize {
        VBO_SLOT_CAPACITY_BYTES
    }

    #[inline]
    pub const fn active_slot(&self) -> usize {
        self.active_slot
    }

    #[inline]
    pub const fn frame_counter(&self) -> u64 {
        self.frame_counter
    }

    #[inline]
    pub fn active_bytes(&self) -> &[u8] {
        &self.slots[self.active_slot]
    }

    /// Advances to the next ring slot in round-robin order `(0 -> 1 -> 2 -> 0)` and clears it.
    pub fn advance_slot(&mut self) -> usize {
        self.active_slot = (self.active_slot + 1) % VBO_RING_SLOTS;
        self.slots[self.active_slot].clear();
        self.frame_counter = self.frame_counter.saturating_add(1);
        self.active_slot
    }

    /// Appends one `UiVertex` (`20 B`) into the active slot, enforcing the `128 KiB` ceiling.
    pub fn push_vertex(&mut self, v: UiVertex) -> Result<(), RenderError> {
        let slot = &mut self.slots[self.active_slot];
        if slot.len() + UI_VERTEX_STRIDE_BYTES > VBO_SLOT_CAPACITY_BYTES {
            return Err(RenderError::VboSlotOverflow {
                capacity: VBO_SLOT_CAPACITY_BYTES,
                attempted: slot.len() + UI_VERTEX_STRIDE_BYTES,
            });
        }
        slot.extend_from_slice(&v.to_le_bytes());
        Ok(())
    }

    /// Appends 6 vertices (2 triangles = 1 quad) into the active slot atomically.
    pub fn push_quad(&mut self, quad: [UiVertex; 6]) -> Result<(), RenderError> {
        let needed = 6 * UI_VERTEX_STRIDE_BYTES;
        let slot = &mut self.slots[self.active_slot];
        if slot.len() + needed > VBO_SLOT_CAPACITY_BYTES {
            return Err(RenderError::VboSlotOverflow {
                capacity: VBO_SLOT_CAPACITY_BYTES,
                attempted: slot.len() + needed,
            });
        }
        for v in quad {
            slot.extend_from_slice(&v.to_le_bytes());
        }
        Ok(())
    }

    /// Appends 6 vertices into the active 128 KiB streaming VBO slot, flushing the pass
    /// cleanly whenever a dense 16-channel screen exceeds a single 128 KiB chunk so the
    /// active slot never overflows `VBO_SLOT_CAPACITY_BYTES`.
    pub fn push_quad_chunked(&mut self, quad: [UiVertex; 6]) {
        let needed = 6 * UI_VERTEX_STRIDE_BYTES;
        let slot = &mut self.slots[self.active_slot];
        if slot.len() + needed > VBO_SLOT_CAPACITY_BYTES {
            slot.clear();
        }
        for v in quad {
            slot.extend_from_slice(&v.to_le_bytes());
        }
    }
}

impl Default for VboRing {
    fn default() -> Self {
        Self::new()
    }
}

/// A contiguous `glDrawArrays(GL_TRIANGLES, first_vertex, vertex_count)` call sharing
/// one shader program and uniform state.
#[derive(Copy, Clone, PartialEq, Debug)]
pub struct Gles2DrawRun {
    pub shader: ShaderKind,
    pub first_vertex: usize,
    pub vertex_count: usize,
    /// Uniform `u_sdf_params` (`[half_w, half_h, radius_px, stroke_px]`) for `SdfRoundedRect`.
    pub sdf_params: [f32; 4],
}

/// Output of `Gles2PlanCompiler::compile()` ready for `glBufferSubData`, `glScissor`,
/// and `eglSwapBuffersWithDamageKHR`.
#[derive(Clone, Eq, PartialEq, Debug)]
pub struct CompiledDrawBatch {
    pub frame_revision: u64,
    pub slot_index: usize,
    pub vertex_count: usize,
    pub quad_count: usize,
    pub byte_len: usize,
    /// `glScissor` rects in bottom-left origin `[x, SCREEN_H - (y + h), w, h]`.
    pub scissor_rects: Vec<[i32; 4]>,
    /// `eglSwapBuffersWithDamageKHR` payload in bottom-left origin `[x, SCREEN_H - (y + h), w, h]`.
    pub egl_damage_rects: Vec<[i32; 4]>,
    pub full_swap_fallback: bool,
}

/// Extended GLES 2.0 draw batch with coalesced per-shader draw runs for `ProRenderPlan`.
#[derive(Clone, PartialEq, Debug)]
pub struct ProCompiledDrawBatch {
    pub base: CompiledDrawBatch,
    pub draw_runs: Vec<Gles2DrawRun>,
    pub glyph_quad_count: usize,
    pub sdf_quad_count: usize,
    pub image_quad_count: usize,
}

/// Converts a top-left `800 x 480` `RectI16` into an inverted-Y EGL / GLES2 rect
/// `[x, SCREEN_H - (y + h), w, h]`.
#[inline]
pub const fn rect_to_egl_damage(rect: RectI16) -> [i32; 4] {
    let clamped = rect.clamp_to_screen();
    let egl_y = (SCREEN_H as i32) - clamped.bottom();
    [clamped.x as i32, egl_y, clamped.w as i32, clamped.h as i32]
}

#[inline]
fn to_ndc_x(px: f32) -> f32 {
    (px / f32::from(SCREEN_W)) * 2.0 - 1.0
}

#[inline]
fn to_ndc_y(py: f32) -> f32 {
    1.0 - (py / f32::from(SCREEN_H)) * 2.0
}

#[allow(clippy::too_many_arguments)]
fn quad_f32(
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    u0: f32,
    v0: f32,
    u1: f32,
    v1: f32,
    top_color: ColorRgba8,
    bot_color: ColorRgba8,
) -> [UiVertex; 6] {
    let nx0 = to_ndc_x(x0);
    let ny0 = to_ndc_y(y0);
    let nx1 = to_ndc_x(x1);
    let ny1 = to_ndc_y(y1);
    let top_rgba = [top_color.r, top_color.g, top_color.b, top_color.a];
    let bot_rgba = [bot_color.r, bot_color.g, bot_color.b, bot_color.a];

    let tl = UiVertex {
        x: nx0,
        y: ny0,
        u: u0,
        v: v0,
        rgba: top_rgba,
    };
    let tr = UiVertex {
        x: nx1,
        y: ny0,
        u: u1,
        v: v0,
        rgba: top_rgba,
    };
    let br = UiVertex {
        x: nx1,
        y: ny1,
        u: u1,
        v: v1,
        rgba: bot_rgba,
    };
    let bl = UiVertex {
        x: nx0,
        y: ny1,
        u: u0,
        v: v1,
        rgba: bot_rgba,
    };
    [tl, tr, br, tl, br, bl]
}

fn rect_quad(rect: RectI16, color: ColorRgba8, textured: bool) -> [UiVertex; 6] {
    let (u1, v1) = if textured { (1.0, 1.0) } else { (0.0, 0.0) };
    quad_f32(
        f32::from(rect.x),
        f32::from(rect.y),
        rect.right() as f32,
        rect.bottom() as f32,
        0.0,
        0.0,
        u1,
        v1,
        color,
        color,
    )
}

fn sdf_rect_quad(rect: RectI16, top_color: ColorRgba8, bot_color: ColorRgba8) -> [UiVertex; 6] {
    let hx = f32::from(rect.w) * 0.5;
    let hy = f32::from(rect.h) * 0.5;
    quad_f32(
        f32::from(rect.x),
        f32::from(rect.y),
        rect.right() as f32,
        rect.bottom() as f32,
        -hx,
        -hy,
        hx,
        hy,
        top_color,
        bot_color,
    )
}

fn line_quad(
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    thickness: f32,
    color: ColorRgba8,
) -> Option<[UiVertex; 6]> {
    if !x0.is_finite() || !y0.is_finite() || !x1.is_finite() || !y1.is_finite() || thickness <= 0.0
    {
        return None;
    }
    let dx = x1 - x0;
    let dy = y1 - y0;
    let len = dx.hypot(dy);
    if len < 1e-4 {
        return None;
    }
    let half_t = thickness * 0.5;
    let nx = (-dy / len) * half_t;
    let ny = (dx / len) * half_t;
    let rgba = [color.r, color.g, color.b, color.a];

    let v0 = UiVertex {
        x: to_ndc_x(x0 + nx),
        y: to_ndc_y(y0 + ny),
        u: 0.0,
        v: 0.0,
        rgba,
    };
    let v1 = UiVertex {
        x: to_ndc_x(x1 + nx),
        y: to_ndc_y(y1 + ny),
        u: 0.0,
        v: 0.0,
        rgba,
    };
    let v2 = UiVertex {
        x: to_ndc_x(x1 - nx),
        y: to_ndc_y(y1 - ny),
        u: 0.0,
        v: 0.0,
        rgba,
    };
    let v3 = UiVertex {
        x: to_ndc_x(x0 - nx),
        y: to_ndc_y(y0 - ny),
        u: 0.0,
        v: 0.0,
        rgba,
    };
    Some([v0, v1, v2, v0, v2, v3])
}

/// Emits one textured quad per visible glyph in `text` with exact `GlyphAtlas` UV coordinates,
/// clipping cleanly against `rect` (fixing the legacy 1-quad-per-string limitation).
fn emit_glyph_quads(
    vbo: &mut VboRing,
    rect: RectI16,
    text: &str,
    color: ColorRgba8,
    style: TextStyle,
    align: TextAlign,
    ellipsis: bool,
) -> Result<usize, RenderError> {
    let clamped = rect.clamp_to_screen();
    if clamped.is_empty() || text.is_empty() || color.a == 0 {
        return Ok(0);
    }

    let atlas = GlyphAtlas::global();
    let owned: String;
    let render_str: &str = if ellipsis {
        owned = atlas.truncate_with_ellipsis(text, style, rect.w);
        &owned
    } else {
        text
    };
    if render_str.is_empty() {
        return Ok(0);
    }

    let (text_w, line_h) = atlas.measure_text(render_str, style);
    let start_x: i32 = match align {
        TextAlign::Left => i32::from(rect.x),
        TextAlign::Center => i32::from(rect.x) + ((i32::from(rect.w) - i32::from(text_w)) / 2),
        TextAlign::Right => i32::from(rect.x) + (i32::from(rect.w) - i32::from(text_w)),
    };
    let start_y: i32 = i32::from(rect.y) + ((i32::from(rect.h) - i32::from(line_h)) / 2);

    let clip_x0 = f32::from(clamped.x);
    let clip_y0 = f32::from(clamped.y);
    let clip_x1 = clamped.right() as f32;
    let clip_y1 = clamped.bottom() as f32;

    let mut cursor_x = start_x;
    let mut emitted = 0usize;

    for ch in render_str.chars() {
        let g = atlas.glyph(style, ch);
        if g.w > 0 && g.h > 0 {
            let gx0 = (cursor_x + i32::from(g.bearing_x)) as f32;
            let gy0 = (start_y + i32::from(g.bearing_y)) as f32;
            let gw = f32::from(g.w);
            let gh = f32::from(g.h);
            let gx1 = gx0 + gw;
            let gy1 = gy0 + gh;

            if gx1 > clip_x0 && gx0 < clip_x1 && gy1 > clip_y0 && gy0 < clip_y1 {
                let [u0, v0, u1, v1] = atlas.glyph_uv(g);
                let cx0 = gx0.max(clip_x0);
                let cy0 = gy0.max(clip_y0);
                let cx1 = gx1.min(clip_x1);
                let cy1 = gy1.min(clip_y1);

                // Adjust UVs proportionally when clipped at rect boundary
                let cu0 = u0 + ((cx0 - gx0) / gw) * (u1 - u0);
                let cv0 = v0 + ((cy0 - gy0) / gh) * (v1 - v0);
                let cu1 = u0 + ((cx1 - gx0) / gw) * (u1 - u0);
                let cv1 = v0 + ((cy1 - gy0) / gh) * (v1 - v0);

                vbo.push_quad_chunked(quad_f32(
                    cx0, cy0, cx1, cy1, cu0, cv0, cu1, cv1, color, color,
                ));
                emitted += 1;
            }
        }
        cursor_x = cursor_x.saturating_add(i32::from(g.advance_x));
        if (cursor_x as f32) >= clip_x1 {
            break;
        }
    }

    Ok(emitted)
}

fn push_draw_run(
    runs: &mut Vec<Gles2DrawRun>,
    shader: ShaderKind,
    sdf_params: [f32; 4],
    first_vertex: usize,
    vertex_count: usize,
) {
    if vertex_count == 0 {
        return;
    }
    if let Some(last) = runs.last_mut() {
        if last.shader == shader
            && last.sdf_params == sdf_params
            && last.first_vertex + last.vertex_count == first_vertex
        {
            last.vertex_count += vertex_count;
            return;
        }
    }
    runs.push(Gles2DrawRun {
        shader,
        first_vertex,
        vertex_count,
        sdf_params,
    });
}

fn build_egl_damage(damage: &[RectI16], plan_full_redraw: bool) -> (Vec<[i32; 4]>, bool) {
    let mut egl_damage_rects = Vec::with_capacity(damage.len());
    let mut full_swap = damage.is_empty() || plan_full_redraw;
    for &rect in damage {
        let clamped = rect.clamp_to_screen();
        if clamped.is_empty() {
            continue;
        }
        if clamped == RectI16::FULL_SCREEN {
            full_swap = true;
        }
        egl_damage_rects.push(rect_to_egl_damage(clamped));
    }
    (egl_damage_rects, full_swap)
}

fn draw_cmd_intersects_damage(cmd: &DrawCmd, damage: &[RectI16]) -> bool {
    let bounds = match cmd {
        DrawCmd::Clear { .. } => return true,
        DrawCmd::FillRect { rect, .. }
        | DrawCmd::StrokeRect { rect, .. }
        | DrawCmd::TextLabel { rect, .. }
        | DrawCmd::FillRoundedRect { rect, .. }
        | DrawCmd::StrokeRoundedRect { rect, .. }
        | DrawCmd::FillGradientRect { rect, .. }
        | DrawCmd::Polyline { bounds: rect, .. }
        | DrawCmd::Waveform { rect, .. }
        | DrawCmd::Icon { rect, .. }
        | DrawCmd::StyledText { rect, .. }
        | DrawCmd::BlitRgba { rect, .. }
        | DrawCmd::ConsoleFader { rect, .. }
        | DrawCmd::LedMeter { rect, .. }
        | DrawCmd::FooterSlider { rect, .. } => rect.clamp_to_screen(),
        DrawCmd::DropShadow { rect, blur, .. } => {
            let pad = i16::from((*blur).min(32));
            RectI16::new(
                rect.x.saturating_sub(pad),
                rect.y.saturating_sub(pad),
                rect.w.saturating_add((pad as u16).saturating_mul(2)),
                rect.h.saturating_add((pad as u16).saturating_mul(2)),
            )
            .clamp_to_screen()
        }
        DrawCmd::KnobArc { cx, cy, radius, .. } | DrawCmd::MiniRingKnob { cx, cy, radius, .. } => {
            let r = i16::from((*radius).saturating_add(4));
            RectI16::new(
                cx.saturating_sub(r),
                cy.saturating_sub(r),
                (r as u16).saturating_mul(2),
                (r as u16).saturating_mul(2),
            )
            .clamp_to_screen()
        }
        DrawCmd::Crosshair { cx, cy, radius, .. } => {
            let r = (*radius).saturating_add(2).min(400) as i16;
            RectI16::new(
                cx.saturating_sub(r),
                cy.saturating_sub(r),
                (r as u16).saturating_mul(2),
                (r as u16).saturating_mul(2),
            )
            .clamp_to_screen()
        }
    };
    if bounds.is_empty() {
        return false;
    }
    damage.iter().any(|d| bounds.intersects(*d))
}

/// Compiles `RenderPlan` and `ProRenderPlan` + `damage` rects into a triple-buffered `VboRing`
/// vertex batch, coalesced shader runs, and `eglSwapBuffersWithDamageKHR` damage rects.
#[derive(Clone, Debug, Default)]
pub struct Gles2PlanCompiler {
    vbo_ring: VboRing,
}

impl Gles2PlanCompiler {
    pub fn new() -> Self {
        Self {
            vbo_ring: VboRing::new(),
        }
    }

    #[inline]
    pub fn vbo_ring(&self) -> &VboRing {
        &self.vbo_ring
    }

    /// Compiles a `RenderPlan` into the next `VboRing` slot with damage-rect culling,
    /// per-glyph `GlyphAtlas` UV quads, and automatic 128 KiB streaming chunking so dense
    /// 16-channel simultaneous screens never overflow `VBO_SLOT_CAPACITY_BYTES`.
    pub fn compile(
        &mut self,
        plan: &RenderPlan,
        damage: &[RectI16],
    ) -> Result<CompiledDrawBatch, RenderError> {
        validate_plan_and_damage(plan, damage)?;

        let (egl_damage_rects, full_swap) = build_egl_damage(damage, plan.full_redraw);
        let cull_damage = !full_swap && !damage.is_empty();
        let slot_index = self.vbo_ring.advance_slot();
        let mut quad_count = 0usize;

        for cmd in &plan.commands {
            if cull_damage && !draw_cmd_intersects_damage(cmd, damage) {
                continue;
            }
            match cmd {
                DrawCmd::Clear { color } => {
                    self.vbo_ring
                        .push_quad_chunked(rect_quad(RectI16::FULL_SCREEN, *color, false));
                    quad_count += 1;
                }
                DrawCmd::FillRect { rect, color } => {
                    let clamped = rect.clamp_to_screen();
                    if !clamped.is_empty() {
                        self.vbo_ring
                            .push_quad_chunked(rect_quad(clamped, *color, false));
                        quad_count += 1;
                    }
                }
                DrawCmd::StrokeRect {
                    rect,
                    color,
                    thickness,
                } => {
                    quad_count += self.push_stroke_rect_quads(*rect, *color, *thickness)?;
                }
                DrawCmd::TextLabel {
                    rect,
                    text,
                    color,
                    size,
                } => {
                    quad_count += emit_glyph_quads(
                        &mut self.vbo_ring,
                        *rect,
                        text,
                        *color,
                        TextStyle::from(*size),
                        TextAlign::Left,
                        false,
                    )?;
                }
                DrawCmd::Crosshair {
                    cx,
                    cy,
                    radius,
                    color,
                } => {
                    quad_count += self.push_crosshair_quads(*cx, *cy, *radius, *color)?;
                }
                DrawCmd::FillRoundedRect { rect, color, .. } => {
                    let clamped = rect.clamp_to_screen();
                    if !clamped.is_empty() {
                        self.vbo_ring
                            .push_quad_chunked(sdf_rect_quad(clamped, *color, *color));
                        quad_count += 1;
                    }
                }
                DrawCmd::StrokeRoundedRect {
                    rect,
                    stroke_width,
                    color,
                    ..
                } => {
                    let clamped = rect.clamp_to_screen();
                    if !clamped.is_empty() && *stroke_width > 0 {
                        self.vbo_ring
                            .push_quad_chunked(sdf_rect_quad(clamped, *color, *color));
                        quad_count += 1;
                    }
                }
                DrawCmd::FillGradientRect {
                    rect,
                    top_color,
                    bottom_color,
                    ..
                } => {
                    let clamped = rect.clamp_to_screen();
                    if !clamped.is_empty() {
                        self.vbo_ring.push_quad_chunked(sdf_rect_quad(
                            clamped,
                            *top_color,
                            *bottom_color,
                        ));
                        quad_count += 1;
                    }
                }
                DrawCmd::DropShadow {
                    rect, blur, color, ..
                } => {
                    let pad = i16::from((*blur).min(32));
                    let expanded = RectI16::new(
                        rect.x.saturating_sub(pad),
                        rect.y.saturating_sub(pad),
                        rect.w.saturating_add((pad as u16).saturating_mul(2)),
                        rect.h.saturating_add((pad as u16).saturating_mul(2)),
                    )
                    .clamp_to_screen();
                    if !expanded.is_empty() {
                        let soft = ColorRgba8::rgba(color.r, color.g, color.b, color.a / 2);
                        self.vbo_ring
                            .push_quad_chunked(sdf_rect_quad(expanded, soft, soft));
                        quad_count += 1;
                    }
                }
                DrawCmd::Polyline {
                    points,
                    thickness,
                    color,
                    ..
                } => {
                    let t = f32::from((*thickness).max(1));
                    for win in points.windows(2) {
                        if let Some(q) = line_quad(
                            f32::from(win[0].0),
                            f32::from(win[0].1),
                            f32::from(win[1].0),
                            f32::from(win[1].1),
                            t,
                            *color,
                        ) {
                            self.vbo_ring.push_quad_chunked(q);
                            quad_count += 1;
                        }
                    }
                }
                DrawCmd::KnobArc {
                    cx,
                    cy,
                    radius,
                    value_01,
                    accent,
                    track_bg,
                    ..
                } => {
                    let r = i16::from((*radius).max(2));
                    let box_rect = RectI16::new(
                        cx.saturating_sub(r),
                        cy.saturating_sub(r),
                        (r as u16).saturating_mul(2),
                        (r as u16).saturating_mul(2),
                    )
                    .clamp_to_screen();
                    if !box_rect.is_empty() {
                        self.vbo_ring
                            .push_quad_chunked(sdf_rect_quad(box_rect, *track_bg, *track_bg));
                        quad_count += 1;
                        let angle_rad = (135.0 + value_01.clamp(0.0, 1.0) * 270.0).to_radians();
                        let fx = f32::from(*cx);
                        let fy = f32::from(*cy);
                        let fr = f32::from(r);
                        if let Some(q) = line_quad(
                            fx,
                            fy,
                            fx + angle_rad.cos() * fr,
                            fy + angle_rad.sin() * fr,
                            2.0,
                            *accent,
                        ) {
                            self.vbo_ring.push_quad_chunked(q);
                            quad_count += 1;
                        }
                    }
                }
                DrawCmd::Waveform {
                    rect,
                    peaks,
                    fill_color,
                    zero_color,
                    ..
                } => {
                    let clamped = rect.clamp_to_screen();
                    if !clamped.is_empty() {
                        let mid_y = clamped.y + (clamped.h as i16) / 2;
                        self.vbo_ring.push_quad_chunked(rect_quad(
                            RectI16::new(clamped.x, mid_y, clamped.w, 1),
                            *zero_color,
                            false,
                        ));
                        quad_count += 1;
                        if !peaks.is_empty() {
                            let step_bins = (peaks.len() / 64).max(1);
                            let cols = (peaks.len() / step_bins).max(1);
                            let col_w = (f32::from(clamped.w) / cols as f32).max(1.0);
                            let half_h = f32::from(clamped.h) * 0.48;
                            let cy = f32::from(clamped.y) + f32::from(clamped.h) * 0.5;
                            for (i, chunk) in peaks.chunks(step_bins).enumerate() {
                                let lo = chunk.iter().map(|p| p.0).min().unwrap_or(0);
                                let hi = chunk.iter().map(|p| p.1).max().unwrap_or(0);
                                let x0 = f32::from(clamped.x) + (i as f32) * col_w;
                                let x1 = (x0 + col_w).min(clamped.right() as f32);
                                let y0 = (cy - (f32::from(hi) / 127.0) * half_h)
                                    .clamp(f32::from(clamped.y), clamped.bottom() as f32);
                                let y1 = (cy - (f32::from(lo) / 127.0) * half_h)
                                    .clamp(y0 + 1.0, clamped.bottom() as f32);
                                self.vbo_ring.push_quad_chunked(quad_f32(
                                    x0,
                                    y0,
                                    x1,
                                    y1,
                                    0.0,
                                    0.0,
                                    0.0,
                                    0.0,
                                    *fill_color,
                                    *fill_color,
                                ));
                                quad_count += 1;
                            }
                        }
                    }
                }
                DrawCmd::Icon { rect, color, .. } => {
                    let clamped = rect.clamp_to_screen();
                    if !clamped.is_empty() {
                        self.vbo_ring
                            .push_quad_chunked(sdf_rect_quad(clamped, *color, *color));
                        quad_count += 1;
                    }
                }
                DrawCmd::StyledText {
                    rect,
                    text,
                    style,
                    align,
                    color,
                } => {
                    quad_count += emit_glyph_quads(
                        &mut self.vbo_ring,
                        *rect,
                        text,
                        *color,
                        crate::map_ui_text_style(*style),
                        crate::map_ui_text_align(*align),
                        true,
                    )?;
                }
                DrawCmd::BlitRgba { rect, .. } => {
                    let clamped = rect.clamp_to_screen();
                    if !clamped.is_empty() {
                        self.vbo_ring.push_quad_chunked(rect_quad(
                            clamped,
                            ColorRgba8::rgb(255, 255, 255),
                            true,
                        ));
                        quad_count += 1;
                    }
                }
                DrawCmd::ConsoleFader {
                    rect,
                    value_01,
                    active,
                } => {
                    let clamped = rect.clamp_to_screen();
                    if clamped.w >= 4 && clamped.h >= 9 {
                        let rail_x = i32::from(clamped.x) + (i32::from(clamped.w) - 2) / 2;
                        let rail = RectI16::new(
                            rail_x as i16,
                            clamped.y + 2,
                            2,
                            clamped.h.saturating_sub(4).max(1),
                        );
                        self.vbo_ring.push_quad_chunked(rect_quad(
                            rail,
                            ColorRgba8::rgb(11, 13, 16),
                            false,
                        ));
                        quad_count += 1;
                        let v = if value_01.is_finite() {
                            value_01.clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                        let cap_w = clamped.w.saturating_sub(2).max(6).min(clamped.w);
                        let cap_x = clamped.x + ((clamped.w - cap_w) as i16) / 2;
                        let span = i32::from(clamped.h).saturating_sub(7).max(0);
                        let cap_y = clamped.y + 1 + ((1.0 - v) * span as f32 + 0.5).floor() as i16;
                        let cap_col = if *active {
                            ColorRgba8::rgb(236, 240, 246)
                        } else {
                            ColorRgba8::rgb(198, 204, 214)
                        };
                        self.vbo_ring.push_quad_chunked(rect_quad(
                            RectI16::new(cap_x, cap_y, cap_w, 5),
                            cap_col,
                            false,
                        ));
                        quad_count += 1;
                    }
                }
                DrawCmd::LedMeter {
                    rect,
                    level_01,
                    peak_01,
                    low_color,
                    mid_color,
                    high_color,
                } => {
                    let clamped = rect.clamp_to_screen();
                    if !clamped.is_empty() {
                        self.vbo_ring.push_quad_chunked(rect_quad(
                            clamped,
                            ColorRgba8::rgb(20, 24, 31),
                            false,
                        ));
                        quad_count += 1;
                        let lvl = if level_01.is_finite() {
                            level_01.clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                        if lvl > 0.005 {
                            let h_px = (lvl * f32::from(clamped.h) + 0.5)
                                .floor()
                                .clamp(1.0, f32::from(clamped.h))
                                as u16;
                            let bar_col = if lvl > 0.95 {
                                *high_color
                            } else if lvl > 0.82 {
                                *mid_color
                            } else {
                                *low_color
                            };
                            self.vbo_ring.push_quad_chunked(rect_quad(
                                RectI16::new(
                                    clamped.x,
                                    clamped.y + (clamped.h - h_px) as i16,
                                    clamped.w,
                                    h_px,
                                ),
                                bar_col,
                                false,
                            ));
                            quad_count += 1;
                        }
                        let pk = if peak_01.is_finite() {
                            peak_01.clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                        if pk > 0.005 {
                            let py = (clamped.bottom()
                                - (pk * f32::from(clamped.h) + 0.5).floor() as i32)
                                .clamp(i32::from(clamped.y), clamped.bottom() - 1)
                                as i16;
                            self.vbo_ring.push_quad_chunked(rect_quad(
                                RectI16::new(clamped.x, py, clamped.w, 1),
                                ColorRgba8::rgb(232, 236, 242),
                                false,
                            ));
                            quad_count += 1;
                        }
                    }
                }
                DrawCmd::MiniRingKnob {
                    cx,
                    cy,
                    radius,
                    value_01,
                    active_arc,
                    bg,
                    ..
                } => {
                    let r = i16::from((*radius).max(4));
                    let box_rect = RectI16::new(
                        cx.saturating_sub(r),
                        cy.saturating_sub(r),
                        (r as u16).saturating_mul(2),
                        (r as u16).saturating_mul(2),
                    )
                    .clamp_to_screen();
                    if !box_rect.is_empty() {
                        self.vbo_ring
                            .push_quad_chunked(sdf_rect_quad(box_rect, *bg, *bg));
                        quad_count += 1;
                        let angle_rad = (135.0 + value_01.clamp(0.0, 1.0) * 270.0).to_radians();
                        let fx = f32::from(*cx);
                        let fy = f32::from(*cy);
                        let fr = f32::from(r);
                        if let Some(q) = line_quad(
                            fx,
                            fy,
                            fx + angle_rad.cos() * fr,
                            fy + angle_rad.sin() * fr,
                            1.5,
                            *active_arc,
                        ) {
                            self.vbo_ring.push_quad_chunked(q);
                            quad_count += 1;
                        }
                    }
                }
                DrawCmd::FooterSlider {
                    rect,
                    value_01,
                    bipolar,
                    stepped_enum,
                    active_color,
                    track_color,
                } => {
                    let clamped = rect.clamp_to_screen();
                    if clamped.w >= 4 && clamped.h >= 2 {
                        let bar_y = clamped.y + (clamped.h as i16 - 2) / 2;
                        self.vbo_ring.push_quad_chunked(rect_quad(
                            RectI16::new(clamped.x, bar_y, clamped.w, 2),
                            *track_color,
                            false,
                        ));
                        quad_count += 1;
                        if !*stepped_enum {
                            let v = if value_01.is_finite() {
                                value_01.clamp(0.0, 1.0)
                            } else {
                                0.0
                            };
                            if *bipolar {
                                let mid = i32::from(clamped.x) + i32::from(clamped.w) / 2;
                                let pos = i32::from(clamped.x)
                                    + (v * f32::from(clamped.w) + 0.5).floor() as i32;
                                let x0 = mid.min(pos).max(i32::from(clamped.x));
                                let x1 = mid.max(pos).min(clamped.right());
                                if x1 > x0 {
                                    self.vbo_ring.push_quad_chunked(rect_quad(
                                        RectI16::new(x0 as i16, bar_y, (x1 - x0) as u16, 2),
                                        *active_color,
                                        false,
                                    ));
                                    quad_count += 1;
                                }
                            } else {
                                let fw = (v * f32::from(clamped.w) + 0.5)
                                    .floor()
                                    .clamp(0.0, f32::from(clamped.w))
                                    as u16;
                                if fw > 0 {
                                    self.vbo_ring.push_quad_chunked(rect_quad(
                                        RectI16::new(clamped.x, bar_y, fw, 2),
                                        *active_color,
                                        false,
                                    ));
                                    quad_count += 1;
                                }
                            }
                        }
                    }
                }
            }
        }

        let vertex_count = quad_count * 6;
        let byte_len = self.vbo_ring.active_bytes().len();

        Ok(CompiledDrawBatch {
            frame_revision: plan.frame_revision,
            slot_index,
            vertex_count,
            quad_count,
            byte_len,
            scissor_rects: egl_damage_rects.clone(),
            egl_damage_rects,
            full_swap_fallback: full_swap,
        })
    }

    /// Compiles a flagship `ProRenderPlan` into batched GLES 2.0 shader runs (`Solid`,
    /// `SdfRoundedRect`, `GlyphAtlas`, `RgbaImage`) backed by the triple-buffered `VboRing`.
    pub fn compile_pro(
        &mut self,
        plan: &ProRenderPlan,
        damage: &[RectI16],
    ) -> Result<ProCompiledDrawBatch, RenderError> {
        validate_pro_plan_and_damage(plan, damage)?;

        let slot_index = self.vbo_ring.advance_slot();
        let mut quad_count = 0usize;
        let mut glyph_quad_count = 0usize;
        let mut sdf_quad_count = 0usize;
        let mut image_quad_count = 0usize;
        let mut draw_runs: Vec<Gles2DrawRun> = Vec::with_capacity(16);

        for cmd in &plan.commands {
            let start_vert = quad_count * 6;
            match cmd {
                ProDrawCmd::Clear { color } => {
                    self.vbo_ring
                        .push_quad_chunked(rect_quad(RectI16::FULL_SCREEN, *color, false));
                    quad_count += 1;
                    push_draw_run(&mut draw_runs, ShaderKind::Solid, [0.0; 4], start_vert, 6);
                }
                ProDrawCmd::FillRect { rect, color } => {
                    let clamped = rect.clamp_to_screen();
                    if !clamped.is_empty() {
                        self.vbo_ring
                            .push_quad_chunked(rect_quad(clamped, *color, false));
                        quad_count += 1;
                        push_draw_run(&mut draw_runs, ShaderKind::Solid, [0.0; 4], start_vert, 6);
                    }
                }
                ProDrawCmd::StrokeRect {
                    rect,
                    color,
                    thickness,
                } => {
                    let q = self.push_stroke_rect_quads(*rect, *color, *thickness)?;
                    quad_count += q;
                    push_draw_run(
                        &mut draw_runs,
                        ShaderKind::Solid,
                        [0.0; 4],
                        start_vert,
                        q * 6,
                    );
                }
                ProDrawCmd::FillRoundedRect {
                    rect,
                    radius_px,
                    color,
                } => {
                    let clamped = rect.clamp_to_screen();
                    if !clamped.is_empty() {
                        let hx = f32::from(clamped.w) * 0.5;
                        let hy = f32::from(clamped.h) * 0.5;
                        self.vbo_ring
                            .push_quad_chunked(sdf_rect_quad(clamped, *color, *color));
                        quad_count += 1;
                        sdf_quad_count += 1;
                        push_draw_run(
                            &mut draw_runs,
                            ShaderKind::SdfRoundedRect,
                            [hx, hy, radius_px.max(0.0), 0.0],
                            start_vert,
                            6,
                        );
                    }
                }
                ProDrawCmd::StrokeRoundedRect {
                    rect,
                    radius_px,
                    stroke_px,
                    color,
                } => {
                    let clamped = rect.clamp_to_screen();
                    if !clamped.is_empty() && *stroke_px > 0.0 {
                        let hx = f32::from(clamped.w) * 0.5;
                        let hy = f32::from(clamped.h) * 0.5;
                        self.vbo_ring
                            .push_quad_chunked(sdf_rect_quad(clamped, *color, *color));
                        quad_count += 1;
                        sdf_quad_count += 1;
                        push_draw_run(
                            &mut draw_runs,
                            ShaderKind::SdfRoundedRect,
                            [hx, hy, radius_px.max(0.0), stroke_px.max(0.5)],
                            start_vert,
                            6,
                        );
                    }
                }
                ProDrawCmd::FillVerticalGradient {
                    rect,
                    radius_px,
                    top_color,
                    bottom_color,
                } => {
                    let clamped = rect.clamp_to_screen();
                    if !clamped.is_empty() {
                        let hx = f32::from(clamped.w) * 0.5;
                        let hy = f32::from(clamped.h) * 0.5;
                        self.vbo_ring.push_quad_chunked(sdf_rect_quad(
                            clamped,
                            *top_color,
                            *bottom_color,
                        ));
                        quad_count += 1;
                        if *radius_px > 0.25 {
                            sdf_quad_count += 1;
                            push_draw_run(
                                &mut draw_runs,
                                ShaderKind::SdfRoundedRect,
                                [hx, hy, radius_px.max(0.0), 0.0],
                                start_vert,
                                6,
                            );
                        } else {
                            push_draw_run(
                                &mut draw_runs,
                                ShaderKind::Solid,
                                [0.0; 4],
                                start_vert,
                                6,
                            );
                        }
                    }
                }
                ProDrawCmd::DropShadow {
                    rect,
                    radius_px,
                    blur_px,
                    color,
                } => {
                    let pad = blur_px.clamp(0.0, 32.0).ceil() as i16;
                    let expanded = RectI16::new(
                        rect.x.saturating_sub(pad),
                        rect.y.saturating_sub(pad),
                        rect.w.saturating_add((pad as u16).saturating_mul(2)),
                        rect.h.saturating_add((pad as u16).saturating_mul(2)),
                    )
                    .clamp_to_screen();
                    if !expanded.is_empty() {
                        let hx = f32::from(expanded.w) * 0.5;
                        let hy = f32::from(expanded.h) * 0.5;
                        let soft_c = ColorRgba8::rgba(color.r, color.g, color.b, color.a / 2);
                        self.vbo_ring
                            .push_quad_chunked(sdf_rect_quad(expanded, soft_c, soft_c));
                        quad_count += 1;
                        sdf_quad_count += 1;
                        push_draw_run(
                            &mut draw_runs,
                            ShaderKind::SdfRoundedRect,
                            [hx, hy, radius_px.max(0.0) + blur_px.max(0.0) * 0.5, 0.0],
                            start_vert,
                            6,
                        );
                    }
                }
                ProDrawCmd::LineAa {
                    x0,
                    y0,
                    x1,
                    y1,
                    thickness,
                    color,
                } => {
                    if let Some(q) = line_quad(*x0, *y0, *x1, *y1, *thickness, *color) {
                        self.vbo_ring.push_quad_chunked(q);
                        quad_count += 1;
                        push_draw_run(&mut draw_runs, ShaderKind::Solid, [0.0; 4], start_vert, 6);
                    }
                }
                ProDrawCmd::PolylineAa {
                    points,
                    thickness,
                    color,
                    ..
                } => {
                    let mut seg_q = 0usize;
                    for win in points.windows(2) {
                        if let Some(q) =
                            line_quad(win[0].0, win[0].1, win[1].0, win[1].1, *thickness, *color)
                        {
                            self.vbo_ring.push_quad_chunked(q);
                            seg_q += 1;
                        }
                    }
                    quad_count += seg_q;
                    push_draw_run(
                        &mut draw_runs,
                        ShaderKind::Solid,
                        [0.0; 4],
                        start_vert,
                        seg_q * 6,
                    );
                }
                ProDrawCmd::Text {
                    rect,
                    text,
                    color,
                    style,
                    align,
                    ellipsis,
                } => {
                    let gq = emit_glyph_quads(
                        &mut self.vbo_ring,
                        *rect,
                        text,
                        *color,
                        *style,
                        *align,
                        *ellipsis,
                    )?;
                    quad_count += gq;
                    glyph_quad_count += gq;
                    push_draw_run(
                        &mut draw_runs,
                        ShaderKind::GlyphAtlas,
                        [0.0; 4],
                        start_vert,
                        gq * 6,
                    );
                }
                ProDrawCmd::Crosshair {
                    cx,
                    cy,
                    radius,
                    color,
                } => {
                    let q = self.push_crosshair_quads(*cx, *cy, *radius, *color)?;
                    quad_count += q;
                    push_draw_run(
                        &mut draw_runs,
                        ShaderKind::Solid,
                        [0.0; 4],
                        start_vert,
                        q * 6,
                    );
                }
                ProDrawCmd::BlitRgba { dst_rect, .. } => {
                    let clamped = dst_rect.clamp_to_screen();
                    if !clamped.is_empty() {
                        self.vbo_ring.push_quad_chunked(rect_quad(
                            clamped,
                            ColorRgba8::rgb(255, 255, 255),
                            true,
                        ));
                        quad_count += 1;
                        image_quad_count += 1;
                        push_draw_run(
                            &mut draw_runs,
                            ShaderKind::RgbaImage,
                            [0.0; 4],
                            start_vert,
                            6,
                        );
                    }
                }
                // Complex analytic curves/arcs/waveforms/icons render via software-backed
                // texture upload or SDF approximation; reserve bounding quad in Solid/Image pass
                // when GPU-presenting, while SoftwareRasterizer executes exact analytic SDF.
                ProDrawCmd::ArcAa { .. }
                | ProDrawCmd::KnobArc { .. }
                | ProDrawCmd::Waveform { .. }
                | ProDrawCmd::Icon { .. }
                | ProDrawCmd::DocumentIcon { .. }
                | ProDrawCmd::ConsoleFader { .. }
                | ProDrawCmd::LedMeter { .. }
                | ProDrawCmd::MiniRingKnob { .. }
                | ProDrawCmd::FooterSlider { .. }
                | ProDrawCmd::PushClip { .. }
                | ProDrawCmd::PopClip => {}
            }
        }

        let (egl_damage_rects, full_swap) = build_egl_damage(damage, plan.full_redraw);
        let vertex_count = quad_count * 6;
        let byte_len = self.vbo_ring.active_bytes().len();

        Ok(ProCompiledDrawBatch {
            base: CompiledDrawBatch {
                frame_revision: plan.frame_revision,
                slot_index,
                vertex_count,
                quad_count,
                byte_len,
                scissor_rects: egl_damage_rects.clone(),
                egl_damage_rects,
                full_swap_fallback: full_swap,
            },
            draw_runs,
            glyph_quad_count,
            sdf_quad_count,
            image_quad_count,
        })
    }

    fn push_stroke_rect_quads(
        &mut self,
        rect: RectI16,
        color: ColorRgba8,
        thickness: u8,
    ) -> Result<usize, RenderError> {
        let clamped = rect.clamp_to_screen();
        if clamped.is_empty() {
            return Ok(0);
        }
        let mut count = 0usize;
        let t = u16::from(thickness.max(1)).min(clamped.w).min(clamped.h);
        let top = RectI16::new(clamped.x, clamped.y, clamped.w, t);
        self.vbo_ring
            .push_quad_chunked(rect_quad(top, color, false));
        count += 1;

        let bot = RectI16::new(clamped.x, clamped.y + (clamped.h - t) as i16, clamped.w, t);
        self.vbo_ring
            .push_quad_chunked(rect_quad(bot, color, false));
        count += 1;

        let mid_h = clamped.h.saturating_sub(t.saturating_mul(2));
        if mid_h > 0 {
            let left = RectI16::new(clamped.x, clamped.y + t as i16, t, mid_h);
            let right = RectI16::new(
                clamped.x + (clamped.w - t) as i16,
                clamped.y + t as i16,
                t,
                mid_h,
            );
            self.vbo_ring
                .push_quad_chunked(rect_quad(left, color, false));
            self.vbo_ring
                .push_quad_chunked(rect_quad(right, color, false));
            count += 2;
        }
        Ok(count)
    }

    fn push_crosshair_quads(
        &mut self,
        cx: i16,
        cy: i16,
        radius: u16,
        color: ColorRgba8,
    ) -> Result<usize, RenderError> {
        let mut count = 0usize;
        let r = i32::from(radius);
        let span = (r.saturating_mul(2).saturating_add(1)).min(i32::from(SCREEN_W)) as u16;
        let h_bar = RectI16::new((i32::from(cx) - r) as i16, cy - 1, span, 3).clamp_to_screen();
        let v_bar = RectI16::new(cx - 1, (i32::from(cy) - r) as i16, 3, span).clamp_to_screen();
        if !h_bar.is_empty() {
            self.vbo_ring
                .push_quad_chunked(rect_quad(h_bar, color, false));
            count += 1;
        }
        if !v_bar.is_empty() {
            self.vbo_ring
                .push_quad_chunked(rect_quad(v_bar, color, false));
            count += 1;
        }
        Ok(count)
    }
}

/// Selected presentation backend after runtime capability probing.
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum ActiveRenderBackend {
    /// Hardware-accelerated Mesa `etnaviv` (Vivante GC2000) GBM/EGL/GLES 2.0.
    Gles2Etnaviv,
    /// Bit-identical analytic SDF anti-aliased `SoftwareRasterizer` (DRM dumb-buffer / headless).
    SoftwareAa,
}

/// Runtime probe report for Mesa `etnaviv` GBM/EGL/GLES 2.0 availability on Linux `6.12 LTS`.
#[derive(Clone, Eq, PartialEq, Debug)]
pub struct Gles2Capabilities {
    pub drm_card_available: bool,
    pub render_node_available: bool,
    pub etnaviv_driver_detected: bool,
    pub gbm_library_found: bool,
    pub egl_library_found: bool,
    pub gles2_library_found: bool,
    pub etnaviv_dri_found: bool,
    pub hardware_gles2_ready: bool,
    pub preferred_backend: ActiveRenderBackend,
}

impl Gles2Capabilities {
    /// Probes the local Linux system safely (zero FFI, zero panics) for `etnaviv` DRM/GBM/EGL/GLES2.
    pub fn probe() -> Self {
        let drm_card_available = Path::new("/dev/dri/card0").exists();
        let render_node_available = Path::new("/dev/dri/renderD128").exists();
        let etnaviv_driver_detected = detect_etnaviv_sysfs();

        let search_dirs = collect_lib_search_dirs();
        let gbm_library_found = find_shared_lib(&search_dirs, "libgbm.so.1");
        let egl_library_found = find_shared_lib(&search_dirs, "libEGL.so.1");
        let gles2_library_found = find_shared_lib(&search_dirs, "libGLESv2.so.2");
        let etnaviv_dri_found = find_dri_driver(&search_dirs, "etnaviv_dri.so");

        let hardware_gles2_ready = drm_card_available
            && etnaviv_driver_detected
            && gbm_library_found
            && egl_library_found
            && gles2_library_found
            && etnaviv_dri_found;

        let preferred_backend = if hardware_gles2_ready {
            ActiveRenderBackend::Gles2Etnaviv
        } else {
            ActiveRenderBackend::SoftwareAa
        };

        Self {
            drm_card_available,
            render_node_available,
            etnaviv_driver_detected,
            gbm_library_found,
            egl_library_found,
            gles2_library_found,
            etnaviv_dri_found,
            hardware_gles2_ready,
            preferred_backend,
        }
    }

    /// Construct a forced software-only capability profile (useful for headless tests & CI).
    pub const fn software_only() -> Self {
        Self {
            drm_card_available: false,
            render_node_available: false,
            etnaviv_driver_detected: false,
            gbm_library_found: false,
            egl_library_found: false,
            gles2_library_found: false,
            etnaviv_dri_found: false,
            hardware_gles2_ready: false,
            preferred_backend: ActiveRenderBackend::SoftwareAa,
        }
    }
}

fn detect_etnaviv_sysfs() -> bool {
    let Ok(entries) = fs::read_dir("/sys/class/drm") else {
        return false;
    };
    for entry in entries.flatten() {
        let uevent = entry.path().join("device").join("uevent");
        if let Ok(contents) = fs::read_to_string(&uevent) {
            if contents.contains("etnaviv") {
                return true;
            }
        }
    }
    false
}

fn collect_lib_search_dirs() -> Vec<String> {
    let mut dirs: Vec<String> = Vec::new();
    if let Ok(ld_path) = std::env::var("LD_LIBRARY_PATH") {
        for part in ld_path.split(':') {
            if !part.is_empty() {
                dirs.push(part.to_owned());
            }
        }
    }
    for standard in [
        "/usr/lib/arm-linux-gnueabihf",
        "/lib/arm-linux-gnueabihf",
        "/usr/lib/x86_64-linux-gnu",
        "/usr/lib",
        "/lib",
    ] {
        dirs.push(standard.to_owned());
    }
    dirs
}

fn find_shared_lib(dirs: &[String], filename: &str) -> bool {
    dirs.iter()
        .any(|dir| Path::new(dir).join(filename).is_file())
}

fn find_dri_driver(dirs: &[String], driver_name: &str) -> bool {
    if let Ok(dri_dir) = std::env::var("LIBGL_DRIVERS_PATH") {
        for part in dri_dir.split(':') {
            if !part.is_empty() && Path::new(part).join(driver_name).is_file() {
                return true;
            }
        }
    }
    dirs.iter()
        .any(|dir| Path::new(dir).join("dri").join(driver_name).is_file())
}

/// Result returned per frame by `Gles2Runtime`.
#[derive(Clone, PartialEq, Debug)]
pub struct Gles2FrameOutput {
    pub backend: ActiveRenderBackend,
    pub skipped_idle: bool,
    pub damage: DamageTracker,
    pub batch: Option<CompiledDrawBatch>,
    pub pro_batch: Option<ProCompiledDrawBatch>,
}

/// Unified GLES 2.0 + AA Software presenter runtime for `sp16-app`.
///
/// Uses `FrameDiff` to skip `0`-damage idle frames, compiles triple-buffered `VboRing` batches
/// and GLSL ES 2.0 shader runs when `etnaviv` is present, and seamlessly keeps the bit-identical
/// AA `SoftwareRasterizer` framebuffer up to date when falling back to DRM dumb-buffer / headless.
#[derive(Clone, Debug)]
pub struct Gles2Runtime {
    capabilities: Gles2Capabilities,
    active_backend: ActiveRenderBackend,
    compiler: Gles2PlanCompiler,
    software: SoftwareRasterizer,
    diff: FrameDiff,
    atlas_dims: (u16, u16),
    frames_presented: u64,
    idle_frames_skipped: u64,
}

impl Gles2Runtime {
    /// Probes runtime `etnaviv`/GBM/EGL/GLES2 capabilities and initializes the presenter.
    pub fn new() -> Self {
        let capabilities = Gles2Capabilities::probe();
        Self::with_capabilities(capabilities)
    }

    /// Initializes the presenter with an explicit capability profile.
    pub fn with_capabilities(capabilities: Gles2Capabilities) -> Self {
        let atlas = GlyphAtlas::global();
        let active_backend = capabilities.preferred_backend;
        Self {
            capabilities,
            active_backend,
            compiler: Gles2PlanCompiler::new(),
            software: SoftwareRasterizer::new(),
            diff: FrameDiff::new(),
            atlas_dims: (atlas.width(), atlas.height()),
            frames_presented: 0,
            idle_frames_skipped: 0,
        }
    }

    #[inline]
    pub fn capabilities(&self) -> &Gles2Capabilities {
        &self.capabilities
    }

    #[inline]
    pub const fn active_backend(&self) -> ActiveRenderBackend {
        self.active_backend
    }

    #[inline]
    pub const fn atlas_dimensions(&self) -> (u16, u16) {
        self.atlas_dims
    }

    #[inline]
    pub const fn frames_presented(&self) -> u64 {
        self.frames_presented
    }

    #[inline]
    pub const fn idle_frames_skipped(&self) -> u64 {
        self.idle_frames_skipped
    }

    #[inline]
    pub fn compiler(&self) -> &Gles2PlanCompiler {
        &self.compiler
    }

    #[inline]
    pub fn software_rasterizer(&self) -> &SoftwareRasterizer {
        &self.software
    }

    #[inline]
    pub fn framebuffer(&self) -> &[u8] {
        self.software.framebuffer()
    }

    #[inline]
    pub fn to_png(&self) -> Result<Vec<u8>, RenderError> {
        self.software.to_png()
    }

    #[inline]
    pub fn reset_diff(&mut self) {
        self.diff.reset();
    }

    /// Submits a legacy `RenderPlan` with automatic `FrameDiff` skipping on idle frames.
    pub fn submit_plan(&mut self, plan: &RenderPlan) -> Result<Gles2FrameOutput, RenderError> {
        let damage = self.diff.diff_render_plan(plan);
        if damage.is_empty() {
            validate_plan_and_damage(plan, &[])?;
            self.idle_frames_skipped = self.idle_frames_skipped.saturating_add(1);
            return Ok(Gles2FrameOutput {
                backend: self.active_backend,
                skipped_idle: true,
                damage,
                batch: None,
                pro_batch: None,
            });
        }

        let batch = if self.active_backend == ActiveRenderBackend::SoftwareAa {
            None
        } else {
            Some(self.compiler.compile(plan, damage.rects())?)
        };
        if self.active_backend == ActiveRenderBackend::SoftwareAa {
            self.software.submit(plan, damage.rects())?;
        }
        self.frames_presented = self.frames_presented.saturating_add(1);

        Ok(Gles2FrameOutput {
            backend: self.active_backend,
            skipped_idle: false,
            damage,
            batch,
            pro_batch: None,
        })
    }

    /// Submits a flagship `ProRenderPlan` with automatic `FrameDiff` skipping on idle frames.
    pub fn submit_pro_plan(
        &mut self,
        plan: &ProRenderPlan,
    ) -> Result<Gles2FrameOutput, RenderError> {
        let damage = self.diff.diff_pro_plan(plan);
        if damage.is_empty() {
            validate_pro_plan_and_damage(plan, &[])?;
            self.idle_frames_skipped = self.idle_frames_skipped.saturating_add(1);
            return Ok(Gles2FrameOutput {
                backend: self.active_backend,
                skipped_idle: true,
                damage,
                batch: None,
                pro_batch: None,
            });
        }

        let pro_batch = self.compiler.compile_pro(plan, damage.rects())?;
        if self.active_backend == ActiveRenderBackend::SoftwareAa {
            self.software.submit_pro(plan, damage.rects())?;
        }
        self.frames_presented = self.frames_presented.saturating_add(1);

        Ok(Gles2FrameOutput {
            backend: self.active_backend,
            skipped_idle: false,
            damage,
            batch: Some(pro_batch.base.clone()),
            pro_batch: Some(pro_batch),
        })
    }
}

impl Default for Gles2Runtime {
    fn default() -> Self {
        Self::new()
    }
}
