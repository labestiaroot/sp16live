//! Triple-buffered `3 x 128 KiB` streaming VBO ring and GLES 2.0 `RenderPlan`
//! compiler with inverted-Y `eglSwapBuffersWithDamageKHR` damage payload (`ADR §4.1`).
//!
//! 100% safe Rust — compiles `RenderPlan` draw commands into GPU-ready NDC vertex
//! quads and bottom-left origin EGL/GL scissor damage rects without touching GL FFI.

use sp16_ui::{ColorRgba8, DrawCmd, RectI16, RenderPlan, SCREEN_H, SCREEN_W};

use crate::{validate_plan_and_damage, RenderError};

/// `etnaviv` GC2000 triple-buffered VBO slot count (`ADR §4.1`).
pub const VBO_RING_SLOTS: usize = 3;
/// Per-slot streaming VBO capacity: `128 KiB` (`ADR §4.1`).
pub const VBO_SLOT_CAPACITY_BYTES: usize = 128 * 1024;
/// Serialized byte stride per `UiVertex` (`4 * f32 + 4 * u8 = 20 B`).
pub const UI_VERTEX_STRIDE_BYTES: usize = 20;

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
}

impl Default for VboRing {
    fn default() -> Self {
        Self::new()
    }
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

fn rect_quad(rect: RectI16, color: ColorRgba8, textured: bool) -> [UiVertex; 6] {
    let x0 = to_ndc_x(f32::from(rect.x));
    let y0 = to_ndc_y(f32::from(rect.y));
    let x1 = to_ndc_x(rect.right() as f32);
    let y1 = to_ndc_y(rect.bottom() as f32);
    let rgba = [color.r, color.g, color.b, color.a];
    let (u1, v1) = if textured { (1.0, 1.0) } else { (0.0, 0.0) };

    let tl = UiVertex {
        x: x0,
        y: y0,
        u: 0.0,
        v: 0.0,
        rgba,
    };
    let tr = UiVertex {
        x: x1,
        y: y0,
        u: u1,
        v: 0.0,
        rgba,
    };
    let br = UiVertex {
        x: x1,
        y: y1,
        u: u1,
        v: v1,
        rgba,
    };
    let bl = UiVertex {
        x: x0,
        y: y1,
        u: 0.0,
        v: v1,
        rgba,
    };
    [tl, tr, br, tl, br, bl]
}

/// Compiles `RenderPlan` + `damage` rects into a triple-buffered `VboRing` vertex
/// batch and `eglSwapBuffersWithDamageKHR` damage rects.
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

    pub fn compile(
        &mut self,
        plan: &RenderPlan,
        damage: &[RectI16],
    ) -> Result<CompiledDrawBatch, RenderError> {
        validate_plan_and_damage(plan, damage)?;

        let slot_index = self.vbo_ring.advance_slot();
        let mut quad_count = 0usize;

        for cmd in &plan.commands {
            match cmd {
                DrawCmd::Clear { color } => {
                    self.vbo_ring
                        .push_quad(rect_quad(RectI16::FULL_SCREEN, *color, false))?;
                    quad_count += 1;
                }
                DrawCmd::FillRect { rect, color } => {
                    let clamped = rect.clamp_to_screen();
                    if !clamped.is_empty() {
                        self.vbo_ring.push_quad(rect_quad(clamped, *color, false))?;
                        quad_count += 1;
                    }
                }
                DrawCmd::StrokeRect {
                    rect,
                    color,
                    thickness,
                } => {
                    let clamped = rect.clamp_to_screen();
                    if !clamped.is_empty() {
                        let t = u16::from((*thickness).max(1)).min(clamped.w).min(clamped.h);
                        let top = RectI16::new(clamped.x, clamped.y, clamped.w, t);
                        self.vbo_ring.push_quad(rect_quad(top, *color, false))?;
                        quad_count += 1;

                        let bot = RectI16::new(
                            clamped.x,
                            clamped.y + (clamped.h - t) as i16,
                            clamped.w,
                            t,
                        );
                        self.vbo_ring.push_quad(rect_quad(bot, *color, false))?;
                        quad_count += 1;

                        let mid_h = clamped.h.saturating_sub(t.saturating_mul(2));
                        if mid_h > 0 {
                            let left = RectI16::new(clamped.x, clamped.y + t as i16, t, mid_h);
                            let right = RectI16::new(
                                clamped.x + (clamped.w - t) as i16,
                                clamped.y + t as i16,
                                t,
                                mid_h,
                            );
                            self.vbo_ring.push_quad(rect_quad(left, *color, false))?;
                            self.vbo_ring.push_quad(rect_quad(right, *color, false))?;
                            quad_count += 2;
                        }
                    }
                }
                DrawCmd::TextLabel {
                    rect, text, color, ..
                } => {
                    let clamped = rect.clamp_to_screen();
                    if !clamped.is_empty() && !text.is_empty() {
                        self.vbo_ring.push_quad(rect_quad(clamped, *color, true))?;
                        quad_count += 1;
                    }
                }
                DrawCmd::Crosshair {
                    cx,
                    cy,
                    radius,
                    color,
                } => {
                    let r = i32::from(*radius);
                    let span =
                        (r.saturating_mul(2).saturating_add(1)).min(i32::from(SCREEN_W)) as u16;
                    let h_bar = RectI16::new((i32::from(*cx) - r) as i16, *cy - 1, span, 3)
                        .clamp_to_screen();
                    let v_bar = RectI16::new(*cx - 1, (i32::from(*cy) - r) as i16, 3, span)
                        .clamp_to_screen();
                    if !h_bar.is_empty() {
                        self.vbo_ring.push_quad(rect_quad(h_bar, *color, false))?;
                        quad_count += 1;
                    }
                    if !v_bar.is_empty() {
                        self.vbo_ring.push_quad(rect_quad(v_bar, *color, false))?;
                        quad_count += 1;
                    }
                }
            }
        }

        let mut egl_damage_rects = Vec::with_capacity(damage.len());
        let mut full_swap = damage.is_empty() || plan.full_redraw;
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
}
