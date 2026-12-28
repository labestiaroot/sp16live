#![forbid(unsafe_code)]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use sp16_core::{LampFrame, ScreenId, SPI_LED_RGB_MAX};
use sp16_render::pro::execute_pro_cmd;
use sp16_render::{
    rect_to_egl_damage, shader_sources, FontStyleMetrics, FrameDiff, Gles2PlanCompiler, GlyphAtlas,
    GlyphEntry, ProDrawCmd, ProRasterizer, ProRenderPlan, RgbaFramebuffer, ShaderKind, TextAlign,
    TextStyle, UiVertex, VboRing, MAX_DAMAGE_RECTS, UI_VERTEX_STRIDE_BYTES, VBO_RING_SLOTS,
    VBO_SLOT_CAPACITY_BYTES,
};
use sp16_ui::{ColorRgba8, DrawCmd, FontSize, RectI16, RenderPlan, SCREEN_H, SCREEN_W};

fn blank_plan(commands: Vec<DrawCmd>) -> RenderPlan {
    RenderPlan {
        frame_revision: 1,
        active_screen: ScreenId::Home,
        full_redraw: false,
        dirty_rects: vec![RectI16::FULL_SCREEN],
        commands,
        touch_targets: Vec::new(),
        hit_targets: Vec::new(),
        compact_hit_targets: Vec::new(),
        drag_targets: Vec::new(),
        lamp_frame: LampFrame::new(),
    }
}

fn pro_plan(commands: Vec<ProDrawCmd>) -> ProRenderPlan {
    let mut plan = ProRenderPlan::new(1, ScreenId::Home);
    for cmd in commands {
        plan.push(cmd);
    }
    plan
}

fn count_changed_pixels(a: &[u8], b: &[u8]) -> usize {
    a.chunks_exact(4)
        .zip(b.chunks_exact(4))
        .filter(|(pa, pb)| pa != pb)
        .count()
}

fn assert_any_pixel_changed(surface: &RgbaFramebuffer, before: &[u8]) {
    assert_ne!(surface.pixels(), before);
    assert!(count_changed_pixels(surface.pixels(), before) > 0);
}

fn assert_pixels_inside_rect_changed(surface: &RgbaFramebuffer, before: &[u8], rect: RectI16) {
    let clamped = rect.clamp_to_screen();
    assert!(!clamped.is_empty());
    let mut changed = 0usize;
    let w = usize::from(surface.width());
    let x0 = clamped.x.max(0) as usize;
    let y0 = clamped.y.max(0) as usize;
    let x1 = clamped.right().max(0) as usize;
    let y1 = clamped.bottom().max(0) as usize;
    for y in y0..y1 {
        for x in x0..x1 {
            let idx = (y * w + x) * 4;
            if before[idx..idx + 4] != surface.pixels()[idx..idx + 4] {
                changed += 1;
            }
        }
    }
    assert!(changed > 0, "expected pixels changed inside {clamped:?}");
}

#[test]
fn frame_diff_render_plan_behaviors_and_bounds() {
    let mut diff = FrameDiff::new();
    let base_cmd = DrawCmd::FillRect {
        rect: RectI16::new(10, 10, 40, 30),
        color: ColorRgba8::rgb(255, 0, 0),
    };
    let plan = blank_plan(vec![base_cmd.clone()]);

    let first = diff.diff_render_plan(&plan);
    assert_eq!(first.rects(), &[RectI16::FULL_SCREEN]);
    assert_eq!(diff.total_frames_diffed(), 1);
    assert_eq!(diff.idle_frames_skipped(), 0);

    let identical = diff.diff_render_plan(&plan);
    assert!(identical.is_empty());
    assert_eq!(diff.idle_frames_skipped(), 1);
    assert_eq!(diff.total_frames_diffed(), 2);

    let changed = blank_plan(vec![DrawCmd::FillRect {
        rect: RectI16::new(11, 10, 40, 30),
        color: ColorRgba8::rgb(255, 0, 0),
    }]);
    let dirty = diff.diff_render_plan(&changed);
    let rects = dirty.rects();
    assert!(!rects.is_empty());
    assert!(rects.iter().all(|r| !r.is_empty()));
    assert!(rects
        .iter()
        .any(|r| r.intersects(RectI16::new(10, 10, 41, 30))));

    // Multiple disjoint rects.
    let mut diff2 = FrameDiff::new();
    let base = blank_plan(vec![
        DrawCmd::FillRect {
            rect: RectI16::new(10, 10, 20, 20),
            color: ColorRgba8::rgb(10, 20, 30),
        },
        DrawCmd::FillRect {
            rect: RectI16::new(700, 400, 30, 30),
            color: ColorRgba8::rgb(40, 50, 60),
        },
    ]);
    let _ = diff2.diff_render_plan(&base);
    let moved = blank_plan(vec![
        DrawCmd::FillRect {
            rect: RectI16::new(10, 10, 20, 20),
            color: ColorRgba8::rgb(10, 20, 30),
        },
        DrawCmd::FillRect {
            rect: RectI16::new(710, 410, 30, 30),
            color: ColorRgba8::rgb(40, 50, 60),
        },
    ]);
    let dirty2 = diff2.diff_render_plan(&moved);
    assert!(!dirty2.is_empty());
    assert!(dirty2.rects().len() <= MAX_DAMAGE_RECTS);
    assert!(dirty2
        .rects()
        .iter()
        .any(|r| r.intersects(RectI16::new(700, 400, 40, 40))));

    // > MAX_DIRTY_RECTS coalescing / fallback to bounded rects.
    let mut diff3 = FrameDiff::new();
    let many: Vec<DrawCmd> = (0..40)
        .map(|i| DrawCmd::FillRect {
            rect: RectI16::new((i % 20) as i16 * 35, (i / 20) as i16 * 200, 10, 10),
            color: ColorRgba8::rgb(10, 20, 30),
        })
        .collect();
    let _ = diff3.diff_render_plan(&blank_plan(many.clone()));
    let changed_many: Vec<DrawCmd> = (0..40)
        .map(|i| DrawCmd::FillRect {
            rect: RectI16::new((i % 20) as i16 * 35 + 1, (i / 20) as i16 * 200, 10, 10),
            color: ColorRgba8::rgb(10, 20, 30),
        })
        .collect();
    let coalesced = diff3.diff_render_plan(&blank_plan(changed_many));
    assert!(!coalesced.is_empty());
    assert!(coalesced.rects().len() <= MAX_DAMAGE_RECTS);

    // 800x480 edge clamping.
    let mut diff4 = FrameDiff::new();
    let edge = blank_plan(vec![DrawCmd::FillRect {
        rect: RectI16::new(790, 470, 30, 30),
        color: ColorRgba8::rgb(1, 2, 3),
    }]);
    let edge_first = diff4.diff_render_plan(&edge);
    assert_eq!(edge_first.rects(), &[RectI16::FULL_SCREEN]);
    let edge2 = blank_plan(vec![DrawCmd::FillRect {
        rect: RectI16::new(791, 471, 30, 30),
        color: ColorRgba8::rgb(1, 2, 3),
    }]);
    let edge_dirty = diff4.diff_render_plan(&edge2);
    for r in edge_dirty.rects() {
        assert!(r.x >= 0);
        assert!(r.y >= 0);
        assert!(r.right() <= i32::from(SCREEN_W));
        assert!(r.bottom() <= i32::from(SCREEN_H));
    }

    // force-full-redraw/reset.
    let mut force_plan = plan.clone();
    force_plan.full_redraw = true;
    let forced = diff2.diff_render_plan(&force_plan);
    assert_eq!(forced.rects(), &[RectI16::FULL_SCREEN]);
    diff2.reset();
    let after_reset = diff2.diff_render_plan(&plan);
    assert_eq!(after_reset.rects(), &[RectI16::FULL_SCREEN]);
}

#[test]
fn frame_diff_pro_plan_clip_and_idle_behavior() {
    let mut diff = FrameDiff::new();
    let plan = pro_plan(vec![
        ProDrawCmd::PushClip {
            rect: RectI16::new(100, 100, 200, 100),
        },
        ProDrawCmd::FillRect {
            rect: RectI16::new(0, 0, 800, 480),
            color: ColorRgba8::rgb(200, 10, 10),
        },
        ProDrawCmd::PopClip,
    ]);

    let first = diff.diff_pro_plan(&plan);
    assert_eq!(first.rects(), &[RectI16::FULL_SCREEN]);
    let second = diff.diff_pro_plan(&plan);
    assert!(second.is_empty());
    assert_eq!(diff.idle_frames_skipped(), 1);

    let changed = pro_plan(vec![
        ProDrawCmd::PushClip {
            rect: RectI16::new(100, 100, 200, 100),
        },
        ProDrawCmd::FillRect {
            rect: RectI16::new(0, 0, 800, 480),
            color: ColorRgba8::rgb(10, 200, 10),
        },
        ProDrawCmd::PopClip,
    ]);
    let dirty = diff.diff_pro_plan(&changed);
    assert!(!dirty.is_empty());
    // Dirty rect should be constrained by clip intersection, not full screen.
    assert!(dirty
        .rects()
        .iter()
        .any(|r| r.intersects(RectI16::new(100, 100, 200, 100))));
    assert!(dirty
        .rects()
        .iter()
        .all(|r| r.right() <= 301 && r.bottom() <= 201));

    let mut screen_changed = changed.clone();
    screen_changed.active_screen = ScreenId::TrackView;
    let full = diff.diff_pro_plan(&screen_changed);
    assert_eq!(full.rects(), &[RectI16::FULL_SCREEN]);

    diff.reset();
    let reset_full = diff.diff_pro_plan(&changed);
    assert_eq!(reset_full.rects(), &[RectI16::FULL_SCREEN]);
}

#[test]
fn pro_primitives_render_into_framebuffer_with_nonzero_changes() {
    let mut surface = RgbaFramebuffer::new_screen();
    let before = surface.pixels().to_vec();

    execute_pro_cmd(
        &mut surface,
        &ProDrawCmd::Clear {
            color: ColorRgba8::rgb(10, 12, 16),
        },
    );
    assert_any_pixel_changed(&surface, &before);

    let waveform_rect = RectI16::new(20, 20, 200, 80);
    let before_wave = surface.pixels().to_vec();
    execute_pro_cmd(
        &mut surface,
        &ProDrawCmd::Waveform {
            rect: waveform_rect,
            peaks: (0..64).map(|i| (-(i as i8) / 2, (i as i8) / 2)).collect(),
            fill_color: ColorRgba8::rgb(40, 120, 220),
            crest_color: ColorRgba8::rgb(120, 220, 255),
            zero_color: ColorRgba8::rgb(80, 90, 100),
        },
    );
    assert_pixels_inside_rect_changed(&surface, &before_wave, waveform_rect);

    // EQ curve via polyline
    let eq_rect = RectI16::new(260, 20, 220, 100);
    let before_eq = surface.pixels().to_vec();
    let points = vec![(260.0, 90.0), (300.0, 50.0), (360.0, 70.0), (460.0, 40.0)];
    execute_pro_cmd(
        &mut surface,
        &ProDrawCmd::PolylineAa {
            bounds: eq_rect,
            points,
            thickness: 2.0,
            color: ColorRgba8::rgb(255, 180, 60),
            fill_under_color: Some(ColorRgba8::rgba(255, 180, 60, 50)),
        },
    );
    assert_pixels_inside_rect_changed(&surface, &before_eq, eq_rect);

    // Compressor GR meter
    let meter_rect = RectI16::new(520, 20, 30, 140);
    let before_meter = surface.pixels().to_vec();
    execute_pro_cmd(
        &mut surface,
        &ProDrawCmd::LedMeter {
            rect: meter_rect,
            level_01: 0.7,
            peak_01: 0.85,
            low_color: ColorRgba8::rgb(70, 200, 120),
            mid_color: ColorRgba8::rgb(240, 200, 60),
            high_color: ColorRgba8::rgb(255, 80, 80),
        },
    );
    assert_pixels_inside_rect_changed(&surface, &before_meter, meter_rect);

    // ADSR envelope as polyline
    let adsr_rect = RectI16::new(580, 20, 180, 120);
    let before_adsr = surface.pixels().to_vec();
    execute_pro_cmd(
        &mut surface,
        &ProDrawCmd::PolylineAa {
            bounds: adsr_rect,
            points: vec![
                (580.0, 140.0),
                (610.0, 30.0),
                (650.0, 70.0),
                (720.0, 70.0),
                (760.0, 140.0),
            ],
            thickness: 2.0,
            color: ColorRgba8::rgb(120, 255, 160),
            fill_under_color: Some(ColorRgba8::rgba(120, 255, 160, 35)),
        },
    );
    assert_pixels_inside_rect_changed(&surface, &before_adsr, adsr_rect);

    // LFO curve
    let lfo_rect = RectI16::new(20, 140, 200, 90);
    let before_lfo = surface.pixels().to_vec();
    let lfo_points: Vec<(f32, f32)> = (0..40)
        .map(|i| {
            let x = 20.0 + i as f32 * 5.0;
            let y = 185.0 + (i as f32 * 0.3).sin() * 30.0;
            (x, y)
        })
        .collect();
    execute_pro_cmd(
        &mut surface,
        &ProDrawCmd::PolylineAa {
            bounds: lfo_rect,
            points: lfo_points,
            thickness: 2.0,
            color: ColorRgba8::rgb(120, 180, 255),
            fill_under_color: None,
        },
    );
    assert_pixels_inside_rect_changed(&surface, &before_lfo, lfo_rect);

    // Rotary knob
    let knob_cx = 320.0;
    let knob_cy = 190.0;
    let knob_bounds = RectI16::new(280, 150, 80, 80);
    let before_knob = surface.pixels().to_vec();
    execute_pro_cmd(
        &mut surface,
        &ProDrawCmd::KnobArc {
            cx: knob_cx,
            cy: knob_cy,
            radius: 28.0,
            value_01: 0.65,
            bipolar: false,
            accent: ColorRgba8::rgb(255, 150, 60),
            track_bg: ColorRgba8::rgb(50, 55, 62),
        },
    );
    assert_pixels_inside_rect_changed(&surface, &before_knob, knob_bounds);

    // Peak meter (vertical segmented meter)
    let peak_rect = RectI16::new(400, 140, 24, 120);
    let before_peak = surface.pixels().to_vec();
    execute_pro_cmd(
        &mut surface,
        &ProDrawCmd::FillRect {
            rect: peak_rect,
            color: ColorRgba8::rgb(30, 32, 36),
        },
    );
    execute_pro_cmd(
        &mut surface,
        &ProDrawCmd::LedMeter {
            rect: RectI16::new(402, 142, 20, 116),
            level_01: 0.9,
            peak_01: 0.95,
            low_color: ColorRgba8::rgb(80, 220, 120),
            mid_color: ColorRgba8::rgb(240, 210, 70),
            high_color: ColorRgba8::rgb(255, 90, 80),
        },
    );
    assert_pixels_inside_rect_changed(&surface, &before_peak, peak_rect);

    // Pad grid (4x4) and badges
    for row in 0..4 {
        for col in 0..4 {
            let rect = RectI16::new(20 + col * 46, 260 + row * 46, 42, 42);
            let before_pad = surface.pixels().to_vec();
            execute_pro_cmd(
                &mut surface,
                &ProDrawCmd::FillRoundedRect {
                    rect,
                    radius_px: 6.0,
                    color: if (row + col) % 2 == 0 {
                        ColorRgba8::rgb(50, 56, 66)
                    } else {
                        ColorRgba8::rgb(80, 120, 200)
                    },
                },
            );
            execute_pro_cmd(
                &mut surface,
                &ProDrawCmd::StrokeRoundedRect {
                    rect,
                    radius_px: 6.0,
                    stroke_px: 1.0,
                    color: ColorRgba8::rgb(120, 130, 150),
                },
            );
            execute_pro_cmd(
                &mut surface,
                &ProDrawCmd::Text {
                    rect,
                    text: format!("P{}", row * 4 + col + 1),
                    color: ColorRgba8::rgb(240, 244, 250),
                    style: TextStyle::Badge,
                    align: TextAlign::Center,
                    ellipsis: false,
                },
            );
            assert_pixels_inside_rect_changed(&surface, &before_pad, rect);
        }
    }

    // Badges / labels
    let badge_rect = RectI16::new(260, 260, 90, 28);
    let before_badge = surface.pixels().to_vec();
    execute_pro_cmd(
        &mut surface,
        &ProDrawCmd::FillRoundedRect {
            rect: badge_rect,
            radius_px: 8.0,
            color: ColorRgba8::rgb(90, 40, 180),
        },
    );
    execute_pro_cmd(
        &mut surface,
        &ProDrawCmd::Text {
            rect: badge_rect,
            text: "FX1".to_string(),
            color: ColorRgba8::rgb(255, 255, 255),
            style: TextStyle::Badge,
            align: TextAlign::Center,
            ellipsis: false,
        },
    );
    assert_pixels_inside_rect_changed(&surface, &before_badge, badge_rect);

    // Out-of-bounds/clipped draw should be safe and not panic.
    execute_pro_cmd(
        &mut surface,
        &ProDrawCmd::PushClip {
            rect: RectI16::new(780, 460, 40, 40),
        },
    );
    let before_clip = surface.pixels().to_vec();
    execute_pro_cmd(
        &mut surface,
        &ProDrawCmd::FillRect {
            rect: RectI16::new(700, 400, 200, 200),
            color: ColorRgba8::rgb(255, 0, 255),
        },
    );
    execute_pro_cmd(&mut surface, &ProDrawCmd::PopClip);
    // Changed pixels must remain inside clipped screen bounds.
    let mut changed_outside_clip = 0usize;
    let w = usize::from(surface.width());
    for y in 0..usize::from(surface.height()) {
        for x in 0..w {
            let in_clip = (760..800).contains(&x) && (440..480).contains(&y);
            if in_clip {
                continue;
            }
            let idx = (y * w + x) * 4;
            if before_clip[idx..idx + 4] != surface.pixels()[idx..idx + 4] {
                changed_outside_clip += 1;
            }
        }
    }
    assert_eq!(changed_outside_clip, 0);

    // Full rasterizer pass via ProRasterizer auto-diff.
    let mut rasterizer = ProRasterizer::new();
    let plan = pro_plan(vec![
        ProDrawCmd::Clear {
            color: ColorRgba8::rgb(8, 9, 12),
        },
        ProDrawCmd::Waveform {
            rect: RectI16::new(20, 20, 300, 120),
            peaks: (0..100)
                .map(|i| (-(i % 30) as i8, (i % 30) as i8))
                .collect(),
            fill_color: ColorRgba8::rgb(30, 120, 220),
            crest_color: ColorRgba8::rgb(160, 220, 255),
            zero_color: ColorRgba8::rgb(90, 90, 100),
        },
        ProDrawCmd::KnobArc {
            cx: 420.0,
            cy: 100.0,
            radius: 36.0,
            value_01: 0.25,
            bipolar: true,
            accent: ColorRgba8::rgb(255, 160, 90),
            track_bg: ColorRgba8::rgb(45, 48, 56),
        },
    ]);
    let (cmds, damage) = rasterizer
        .submit_pro_auto_diff(&plan)
        .expect("pro auto diff should render");
    assert!(cmds > 0);
    assert_eq!(damage.rects(), &[RectI16::FULL_SCREEN]);
    let (cmds2, damage2) = rasterizer
        .submit_pro_auto_diff(&plan)
        .expect("second identical frame should be idle");
    assert_eq!(cmds2, 0);
    assert!(damage2.is_empty());
}

#[test]
fn gles2_vertex_batching_scissor_clipping_and_color_conversion() {
    // Vertex layout / batching.
    let color = ColorRgba8::rgba(10, 20, 30, 200);
    let v = UiVertex {
        x: 0.5,
        y: -0.25,
        u: 0.125,
        v: 0.75,
        rgba: [color.r, color.g, color.b, color.a],
    };
    let bytes = v.to_le_bytes();
    assert_eq!(bytes.len(), UI_VERTEX_STRIDE_BYTES);
    assert_eq!(&bytes[0..4], &0.5f32.to_le_bytes());
    assert_eq!(&bytes[4..8], &(-0.25f32).to_le_bytes());
    assert_eq!(&bytes[8..12], &0.125f32.to_le_bytes());
    assert_eq!(&bytes[12..16], &0.75f32.to_le_bytes());
    assert_eq!(&bytes[16..20], &[10, 20, 30, 200]);

    let mut ring = VboRing::new();
    assert_eq!(ring.slot_count(), VBO_RING_SLOTS);
    assert_eq!(ring.slot_capacity_bytes(), VBO_SLOT_CAPACITY_BYTES);
    assert_eq!(ring.active_slot(), VBO_RING_SLOTS - 1);
    let slot0 = ring.advance_slot();
    assert_eq!(slot0, 0);
    let quad = [v; 6];
    ring.push_quad(quad).expect("quad fits");
    assert_eq!(ring.active_bytes().len(), 6 * UI_VERTEX_STRIDE_BYTES);
    let infos = ring.chunk_infos();
    assert_eq!(infos.len(), 1);
    assert_eq!(infos[0].slot_index, 0);
    assert_eq!(infos[0].vertex_count, 6);
    assert_eq!(infos[0].quad_count, 1);
    assert_eq!(infos[0].byte_len, 6 * UI_VERTEX_STRIDE_BYTES);

    // Fill to force chunk rotation.
    let mut ring2 = VboRing::new();
    ring2.advance_slot();
    let mut pushed = 0usize;
    while ring2.active_bytes().len() + (6 * UI_VERTEX_STRIDE_BYTES) <= VBO_SLOT_CAPACITY_BYTES {
        ring2.push_quad(quad).expect("quad fits in chunk");
        pushed += 1;
    }
    assert!(pushed > 0);
    ring2
        .push_quad_chunked(quad)
        .expect("rotation/chunked push should work");
    let infos2 = ring2.chunk_infos();
    assert!(infos2.len() >= 2);
    assert!(infos2.iter().all(|i| i.byte_len <= VBO_SLOT_CAPACITY_BYTES));
    assert!(infos2.iter().all(|i| i.vertex_count % 6 == 0));

    // Scissor / EGL damage conversion and clipping.
    let rect = RectI16::new(10, 20, 100, 50); // top-left
    let egl = rect_to_egl_damage(rect);
    assert_eq!(egl[0], 10);
    assert_eq!(egl[2], 100);
    assert_eq!(egl[3], 50);
    assert_eq!(egl[1], i32::from(SCREEN_H) - (20 + 50));
    let full = rect_to_egl_damage(RectI16::FULL_SCREEN);
    assert_eq!(full, [0, 0, i32::from(SCREEN_W), i32::from(SCREEN_H)]);
    let clamped = rect_to_egl_damage(RectI16::new(-10, -10, 900, 900));
    assert_eq!(clamped, [0, 0, i32::from(SCREEN_W), i32::from(SCREEN_H)]);

    // Compiler emits scissor/damage and coalesces into runs.
    let mut compiler = Gles2PlanCompiler::new();
    let plan = blank_plan(vec![
        DrawCmd::Clear {
            color: ColorRgba8::rgb(0, 0, 0),
        },
        DrawCmd::FillRect {
            rect: RectI16::new(10, 10, 30, 20),
            color: ColorRgba8::rgb(255, 0, 0),
        },
        DrawCmd::TextLabel {
            rect: RectI16::new(50, 10, 120, 20),
            text: "HELLO 123".to_string(),
            color: ColorRgba8::rgb(255, 255, 255),
            size: FontSize::Body,
        },
        DrawCmd::StrokeRect {
            rect: RectI16::new(200, 30, 60, 40),
            color: ColorRgba8::rgb(0, 255, 0),
            thickness: 2,
        },
    ]);
    let batch = compiler
        .compile(&plan, &[RectI16::FULL_SCREEN])
        .expect("compile should succeed");
    assert_eq!(batch.frame_revision, 1);
    assert!(batch.vertex_count > 0);
    assert!(batch.quad_count > 0);
    assert_eq!(batch.byte_len, batch.vertex_count * UI_VERTEX_STRIDE_BYTES);
    assert!(!batch.chunks.is_empty());
    assert!(!batch.draw_runs.is_empty());
    assert!(!batch.scissor_rects.is_empty());
    assert!(!batch.egl_damage_rects.is_empty());
    assert!(batch.scissor_rects.iter().all(|r| r[2] >= 0 && r[3] >= 0));
    assert!(batch
        .egl_damage_rects
        .iter()
        .all(|r| r[2] >= 0 && r[3] >= 0));
    assert!(batch
        .draw_runs
        .iter()
        .any(|r| r.shader == ShaderKind::Solid));
    assert!(batch
        .draw_runs
        .iter()
        .any(|r| r.shader == ShaderKind::GlyphAtlas));

    // Dirty-rect filtered compile (partial damage).
    let batch_partial = compiler
        .compile(&plan, &[RectI16::new(48, 8, 140, 30)])
        .expect("partial compile should succeed");
    assert!(batch_partial.vertex_count <= batch.vertex_count);
    assert!(!batch_partial.egl_damage_rects.is_empty());

    // Pro compile path with SDF/image kinds.
    let mut pro_compiler = Gles2PlanCompiler::new();
    let mut pro = pro_plan(vec![
        ProDrawCmd::Clear {
            color: ColorRgba8::rgb(10, 10, 10),
        },
        ProDrawCmd::FillRoundedRect {
            rect: RectI16::new(20, 20, 120, 60),
            radius_px: 10.0,
            color: ColorRgba8::rgb(40, 120, 220),
        },
        ProDrawCmd::StrokeRoundedRect {
            rect: RectI16::new(160, 20, 120, 60),
            radius_px: 10.0,
            stroke_px: 2.0,
            color: ColorRgba8::rgb(255, 200, 80),
        },
        ProDrawCmd::Text {
            rect: RectI16::new(20, 100, 200, 30),
            text: "Pro Text".to_string(),
            color: ColorRgba8::rgb(240, 240, 240),
            style: TextStyle::BodyStrong,
            align: TextAlign::Left,
            ellipsis: false,
        },
        ProDrawCmd::BlitRgba {
            dst_rect: RectI16::new(300, 20, 32, 32),
            src_w: 2,
            src_h: 2,
            rgba: vec![
                255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
            ],
        },
    ]);
    pro.full_redraw = true;
    let pro_batch = pro_compiler
        .compile_pro(&pro, &[RectI16::FULL_SCREEN])
        .expect("pro compile should succeed");
    assert!(pro_batch.base.vertex_count > 0);
    assert!(!pro_batch.draw_runs.is_empty());
    assert!(pro_batch.sdf_quad_count > 0);
    assert!(pro_batch.glyph_quad_count > 0);
    assert!(pro_batch.image_quad_count > 0);
    assert!(pro_batch
        .draw_runs
        .iter()
        .any(|r| r.shader == ShaderKind::SdfRoundedRect));
    assert!(pro_batch
        .draw_runs
        .iter()
        .any(|r| r.shader == ShaderKind::RgbaImage));

    // Shader sources / color conversion sanity.
    for kind in [
        ShaderKind::Solid,
        ShaderKind::SdfRoundedRect,
        ShaderKind::GlyphAtlas,
        ShaderKind::RgbaImage,
    ] {
        let src = shader_sources(kind);
        assert!(!src.name.is_empty());
        assert!(src.vertex_src.contains("gl_Position"));
        assert!(src.fragment_src.contains("gl_FragColor"));
    }
    let c = ColorRgba8::rgba(1, 2, 3, 4);
    assert_eq!([c.r, c.g, c.b, c.a], [1, 2, 3, 4]);
}

#[test]
fn font_atlas_metrics_text_measurement_and_fallback_glyphs() {
    let atlas = GlyphAtlas::decode_embedded();
    assert_eq!((atlas.width(), atlas.height()), (512, 256));
    assert_eq!(atlas.alpha_pixels().len(), 512 * 256);

    // Metrics and measurement.
    for style in TextStyle::ALL {
        let m: FontStyleMetrics = atlas.metrics(style);
        assert!(m.px_size > 0);
        assert!(m.line_height >= m.px_size);
        assert!(m.digit_advance > 0);
        let (w, h) = atlas.measure_text("0123456789", style);
        assert!(w > 0);
        assert_eq!(h, u16::from(m.line_height));
        let mono_w1 = atlas.measure_text("11111", style).0;
        let mono_w2 = atlas.measure_text("88888", style).0;
        assert_eq!(mono_w1, mono_w2, "digits must be tabular for {style:?}");

        let g_a: &GlyphEntry = atlas.glyph(style, 'A');
        let g_0 = atlas.glyph(style, '0');
        assert_eq!(g_a.codepoint, 'A' as u32);
        assert_eq!(g_0.codepoint, '0' as u32);
        assert!(g_a.w > 0 && g_a.h > 0);
        let uv = atlas.glyph_uv(g_a);
        assert!(uv[0] >= 0.0 && uv[1] >= 0.0 && uv[2] <= 1.0 && uv[3] <= 1.0);
        assert!(uv[2] >= uv[0]);
        assert!(uv[3] >= uv[1]);
    }

    // Fallback glyph behavior for unknown char.
    let fallback = atlas.glyph(TextStyle::Body, '\u{1F600}');
    let question = atlas.glyph(TextStyle::Body, '?');
    assert_eq!(fallback.codepoint, question.codepoint);
    assert_eq!(fallback.atlas_x, question.atlas_x);
    assert_eq!(fallback.atlas_y, question.atlas_y);

    // Text measurement edge cases + ellipsis.
    let (empty_w, empty_h) = atlas.measure_text("", TextStyle::Body);
    assert_eq!(empty_w, 0);
    assert_eq!(
        empty_h,
        u16::from(atlas.metrics(TextStyle::Body).line_height)
    );
    assert!(empty_h > 0);
    let (short_w, _) = atlas.measure_text("Hi", TextStyle::Body);
    let (long_w, _) = atlas.measure_text("Hi there", TextStyle::Body);
    assert!(long_w > short_w);
    let truncated = atlas.truncate_with_ellipsis("Long sample name 001", TextStyle::Caption, 24);
    assert!(truncated.ends_with('\u{2026}'));
    let not_truncated = atlas.truncate_with_ellipsis("OK", TextStyle::Body, 200);
    assert_eq!(not_truncated, "OK");
    let tiny = atlas.truncate_with_ellipsis("OK", TextStyle::Body, 1);
    assert!(tiny.is_empty() || tiny == "\u{2026}");

    // Render text through ProDrawCmd to ensure atlas path is exercised in framebuffer.
    let mut surface = RgbaFramebuffer::new(240, 80);
    let before = surface.pixels().to_vec();
    execute_pro_cmd(
        &mut surface,
        &ProDrawCmd::Text {
            rect: RectI16::new(8, 10, 220, 30),
            text: "Kick 01 -12.3 dB".to_string(),
            color: ColorRgba8::rgb(240, 244, 250),
            style: TextStyle::Value,
            align: TextAlign::Left,
            ellipsis: true,
        },
    );
    assert!(count_changed_pixels(surface.pixels(), &before) > 10);

    // Clipped/bounds-safe text render (no panic, clipped changes only).
    let mut surface2 = RgbaFramebuffer::new(120, 40);
    surface2.push_clip(RectI16::new(60, 0, 20, 40));
    let before2 = surface2.pixels().to_vec();
    execute_pro_cmd(
        &mut surface2,
        &ProDrawCmd::Text {
            rect: RectI16::new(0, 5, 120, 20),
            text: "CLIPPED TEXT".to_string(),
            color: ColorRgba8::rgb(255, 255, 255),
            style: TextStyle::Body,
            align: TextAlign::Left,
            ellipsis: false,
        },
    );
    let mut changed_outside = 0usize;
    let w = usize::from(surface2.width());
    for y in 0..usize::from(surface2.height()) {
        for x in 0..w {
            let in_clip = (60..80).contains(&x);
            let idx = (y * w + x) * 4;
            let changed = before2[idx..idx + 4] != surface2.pixels()[idx..idx + 4];
            if changed && !in_clip {
                changed_outside += 1;
            }
        }
    }
    assert_eq!(changed_outside, 0);

    // Also exercise a representative symbol fallback through measurement/render path.
    let sym = atlas.glyph(TextStyle::Caption, 'Ω'); // may fallback depending atlas
    assert!(sym.codepoint == 'Ω' as u32 || sym.codepoint == '?' as u32);
}

#[test]
fn gles2_compile_pro_covers_all_variants_clipping_culling_and_chunk_rotation() {
    let mut compiler = Gles2PlanCompiler::new();
    let mut plan = ProRenderPlan::new(7, ScreenId::Home);
    plan.full_redraw = false;
    plan.dirty_rects = vec![RectI16::FULL_SCREEN];

    let cmds: Vec<ProDrawCmd> = vec![
        ProDrawCmd::Clear {
            color: ColorRgba8::rgb(8, 9, 12),
        },
        ProDrawCmd::FillRect {
            rect: RectI16::new(0, 0, 120, 60),
            color: ColorRgba8::rgba(20, 30, 40, 200),
        },
        ProDrawCmd::StrokeRect {
            rect: RectI16::new(4, 4, 100, 40),
            color: ColorRgba8::rgb(255, 180, 0),
            thickness: 2,
        },
        ProDrawCmd::FillRoundedRect {
            rect: RectI16::new(130, 10, 90, 50),
            radius_px: 8.0,
            color: ColorRgba8::rgb(40, 90, 160),
        },
        ProDrawCmd::StrokeRoundedRect {
            rect: RectI16::new(230, 10, 90, 50),
            radius_px: 8.0,
            stroke_px: 2.0,
            color: ColorRgba8::rgb(255, 220, 120),
        },
        ProDrawCmd::FillVerticalGradient {
            rect: RectI16::new(330, 10, 90, 50),
            radius_px: 6.0,
            top_color: ColorRgba8::rgb(90, 40, 20),
            bottom_color: ColorRgba8::rgb(20, 10, 10),
        },
        ProDrawCmd::DropShadow {
            rect: RectI16::new(430, 10, 80, 40),
            radius_px: 6.0,
            blur_px: 8.0,
            color: ColorRgba8::rgba(0, 0, 0, 120),
        },
        ProDrawCmd::LineAa {
            x0: 10.0,
            y0: 80.0,
            x1: 120.0,
            y1: 120.0,
            thickness: 2.0,
            color: ColorRgba8::rgb(255, 255, 255),
        },
        ProDrawCmd::PolylineAa {
            bounds: RectI16::new(130, 70, 120, 60),
            points: vec![(130.0, 120.0), (150.0, 90.0), (180.0, 100.0), (240.0, 75.0)],
            thickness: 1.5,
            color: ColorRgba8::rgb(120, 220, 255),
            fill_under_color: Some(ColorRgba8::rgba(120, 220, 255, 40)),
        },
        ProDrawCmd::ArcAa {
            cx: 300.0,
            cy: 100.0,
            radius: 22.0,
            thickness: 3.0,
            start_deg: 0.0,
            end_deg: 270.0,
            color: ColorRgba8::rgb(255, 120, 60),
        },
        ProDrawCmd::KnobArc {
            cx: 360.0,
            cy: 100.0,
            radius: 24.0,
            value_01: 0.7,
            bipolar: true,
            accent: ColorRgba8::rgb(255, 160, 60),
            track_bg: ColorRgba8::rgb(50, 55, 62),
        },
        ProDrawCmd::Waveform {
            rect: RectI16::new(400, 70, 180, 60),
            peaks: (0..96).map(|i| (-(i as i8) / 2, (i as i8) / 2)).collect(),
            fill_color: ColorRgba8::rgb(40, 120, 220),
            crest_color: ColorRgba8::rgb(140, 220, 255),
            zero_color: ColorRgba8::rgb(90, 95, 100),
        },
        ProDrawCmd::Icon {
            icon: sp16_render::VectorIcon::Settings,
            rect: RectI16::new(590, 80, 24, 24),
            color: ColorRgba8::rgb(240, 240, 240),
        },
        ProDrawCmd::Text {
            rect: RectI16::new(620, 80, 120, 24),
            text: "HELLO 123".to_string(),
            color: ColorRgba8::rgb(255, 255, 255),
            style: TextStyle::BodyStrong,
            align: TextAlign::Left,
            ellipsis: false,
        },
        ProDrawCmd::Crosshair {
            cx: 760,
            cy: 100,
            radius: 10,
            color: ColorRgba8::rgb(0, 255, 128),
        },
        ProDrawCmd::BlitRgba {
            dst_rect: RectI16::new(10, 150, 32, 32),
            src_w: 2,
            src_h: 2,
            rgba: vec![
                255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 128,
            ],
        },
        ProDrawCmd::DocumentIcon {
            rect: RectI16::new(60, 150, 24, 32),
            color: ColorRgba8::rgb(220, 220, 230),
        },
        ProDrawCmd::ConsoleFader {
            rect: RectI16::new(100, 150, 24, 120),
            value_01: 0.65,
            active: true,
        },
        ProDrawCmd::LedMeter {
            rect: RectI16::new(140, 150, 20, 120),
            level_01: 0.8,
            peak_01: 0.92,
            low_color: ColorRgba8::rgb(80, 220, 120),
            mid_color: ColorRgba8::rgb(240, 210, 70),
            high_color: ColorRgba8::rgb(255, 90, 80),
        },
        ProDrawCmd::MiniRingKnob {
            cx: 210.0,
            cy: 190.0,
            radius: 18.0,
            value_01: 0.35,
            bipolar: false,
            letter: 'F',
            active_arc: ColorRgba8::rgb(120, 200, 255),
            bg: ColorRgba8::rgb(30, 34, 40),
        },
        ProDrawCmd::FooterSlider {
            rect: RectI16::new(250, 170, 140, 16),
            value_01: 0.4,
            bipolar: true,
            stepped_enum: false,
            active_color: ColorRgba8::rgb(120, 200, 255),
            track_color: ColorRgba8::rgb(50, 55, 62),
        },
        ProDrawCmd::FooterSlider {
            rect: RectI16::new(250, 200, 140, 16),
            value_01: 0.0,
            bipolar: false,
            stepped_enum: true,
            active_color: ColorRgba8::rgb(255, 180, 90),
            track_color: ColorRgba8::rgb(50, 55, 62),
        },
        // Clip stack: nested push/pop and out-of-bounds clip interaction.
        ProDrawCmd::PushClip {
            rect: RectI16::new(420, 150, 120, 100),
        },
        ProDrawCmd::FillRect {
            rect: RectI16::new(400, 130, 200, 160),
            color: ColorRgba8::rgb(255, 0, 255),
        },
        ProDrawCmd::PushClip {
            rect: RectI16::new(450, 170, 40, 40),
        },
        ProDrawCmd::StrokeRoundedRect {
            rect: RectI16::new(440, 160, 80, 80),
            radius_px: 6.0,
            stroke_px: 1.5,
            color: ColorRgba8::rgb(255, 255, 0),
        },
        ProDrawCmd::PopClip,
        ProDrawCmd::PopClip,
        // No-op/edge cases that should be safely ignored by compiler.
        ProDrawCmd::LineAa {
            x0: f32::NAN,
            y0: 0.0,
            x1: 1.0,
            y1: 1.0,
            thickness: 1.0,
            color: ColorRgba8::rgb(255, 0, 0),
        },
        ProDrawCmd::ArcAa {
            cx: 0.0,
            cy: 0.0,
            radius: 0.0,
            thickness: 1.0,
            start_deg: 0.0,
            end_deg: 90.0,
            color: ColorRgba8::rgb(255, 0, 0),
        },
        ProDrawCmd::FillRoundedRect {
            rect: RectI16::new(0, 0, 0, 0),
            radius_px: 4.0,
            color: ColorRgba8::rgb(1, 2, 3),
        },
        ProDrawCmd::BlitRgba {
            dst_rect: RectI16::new(900, 900, 10, 10),
            src_w: 1,
            src_h: 1,
            rgba: vec![0, 0, 0, 255],
        },
        ProDrawCmd::PopClip, // extra pop should be safe
    ];
    for cmd in cmds {
        plan.push(cmd);
    }

    // Full damage: exercises all command paths.
    let full = compiler
        .compile_pro(&plan, &[RectI16::FULL_SCREEN])
        .expect("compile_pro full");
    assert_eq!(full.base.frame_revision, 7);
    assert!(full.base.quad_count > 0);
    assert!(full.base.vertex_count == full.base.quad_count * 6);
    assert!(full.glyph_quad_count > 0);
    assert!(full.sdf_quad_count > 0);
    assert!(full.image_quad_count > 0);
    assert!(full.draw_runs.iter().any(|r| r.shader == ShaderKind::Solid));
    assert!(full
        .draw_runs
        .iter()
        .any(|r| r.shader == ShaderKind::SdfRoundedRect));
    assert!(full
        .draw_runs
        .iter()
        .any(|r| r.shader == ShaderKind::GlyphAtlas));
    assert!(full
        .draw_runs
        .iter()
        .any(|r| r.shader == ShaderKind::RgbaImage));
    assert!(full
        .base
        .chunks
        .iter()
        .all(|c| c.byte_len <= VBO_SLOT_CAPACITY_BYTES));
    assert!(full.base.chunks.iter().all(|c| c.vertex_count % 6 == 0));
    assert!(!full.base.egl_damage_rects.is_empty());
    assert_eq!(full.base.scissor_rects, full.base.egl_damage_rects);

    // Partial damage culling: only a small region intersects.
    let partial = compiler
        .compile_pro(&plan, &[RectI16::new(420, 150, 120, 100)])
        .expect("compile_pro partial");
    assert!(partial.base.quad_count > 0);
    assert!(partial.base.quad_count <= full.base.quad_count);
    assert!(!partial.base.full_swap_fallback);
    assert_eq!(partial.base.egl_damage_rects.len(), 1);

    // Force chunk rotation by compiling a plan dense enough to exceed 128 KiB.
    let mut dense = ProRenderPlan::new(8, ScreenId::Home);
    dense.full_redraw = true;
    for i in 0..1200u16 {
        let x = ((i % 40) * 20) as i16;
        let y = ((i / 40) * 8) as i16;
        dense.push(ProDrawCmd::FillRect {
            rect: RectI16::new(x, y.min(460), 18, 6),
            color: ColorRgba8::rgb((i % 255) as u8, 40, 80),
        });
    }
    let dense_batch = compiler
        .compile_pro(&dense, &[RectI16::FULL_SCREEN])
        .expect("dense compile");
    assert!(dense_batch.base.quad_count >= 1200);
    assert!(
        dense_batch.base.chunks.len() >= 2,
        "expected chunk rotation across 128KiB boundary"
    );
    assert!(dense_batch
        .base
        .chunks
        .iter()
        .all(|c| c.byte_len <= VBO_SLOT_CAPACITY_BYTES));
    let total_chunk_quads: usize = dense_batch.base.chunks.iter().map(|c| c.quad_count).sum();
    assert_eq!(total_chunk_quads, dense_batch.base.quad_count);
}

#[test]
fn gles2_compile_pro_validation_and_error_edges() {
    let mut compiler = Gles2PlanCompiler::new();

    // Invalid damage rect (out of bounds) is rejected.
    let mut bad = ProRenderPlan::new(1, ScreenId::Home);
    bad.push(ProDrawCmd::Clear {
        color: ColorRgba8::rgb(0, 0, 0),
    });
    let err = compiler
        .compile_pro(&bad, &[RectI16::new(790, 470, 50, 50)])
        .unwrap_err();
    assert!(matches!(err, sp16_render::RenderError::RectOutOfBounds(_)));

    // Too many damage rects rejected.
    let too_many = vec![RectI16::new(0, 0, 1, 1); MAX_DAMAGE_RECTS + 1];
    let err = compiler.compile_pro(&bad, &too_many).unwrap_err();
    assert!(
        matches!(err, sp16_render::RenderError::TooManyDamageRects(n) if n == MAX_DAMAGE_RECTS + 1)
    );

    // Invalid LED level in plan is rejected by validate_pro_plan_and_damage.
    let mut bad_led = ProRenderPlan::new(2, ScreenId::Home);
    bad_led.lamp_frame.pads_rgb[0] = [SPI_LED_RGB_MAX + 1, 0, 0];
    bad_led.push(ProDrawCmd::Clear {
        color: ColorRgba8::rgb(0, 0, 0),
    });
    let err = compiler
        .compile_pro(&bad_led, &[RectI16::FULL_SCREEN])
        .unwrap_err();
    assert!(matches!(err, sp16_render::RenderError::UnsafeLedLevel(v) if v == SPI_LED_RGB_MAX + 1));

    // Empty-damage valid plan compiles as full-swap fallback (no scissor rects required to draw).
    let mut ok = ProRenderPlan::new(3, ScreenId::Home);
    ok.push(ProDrawCmd::Clear {
        color: ColorRgba8::rgb(1, 2, 3),
    });
    ok.push(ProDrawCmd::FillRect {
        rect: RectI16::new(10, 10, 20, 20),
        color: ColorRgba8::rgb(9, 9, 9),
    });
    let batch = compiler
        .compile_pro(&ok, &[])
        .expect("empty damage compiles");
    assert!(batch.base.full_swap_fallback);
    assert!(batch.base.egl_damage_rects.is_empty());
    assert!(batch.base.quad_count > 0);

    // Rect->EGL clipping edges (negative / oversized / partial bottom edge).
    let clipped = rect_to_egl_damage(RectI16::new(-5, -5, 20, 20));
    assert_eq!(clipped, [0, i32::from(SCREEN_H) - 15, 15, 15]);
    let bottom = rect_to_egl_damage(RectI16::new(10, 470, 20, 30));
    assert_eq!(bottom[0], 10);
    assert_eq!(bottom[2], 20);
    assert_eq!(bottom[3], 10);
    assert_eq!(bottom[1], 0);

    // Shader source sanity for all kinds (guards against accidental empty/invalid strings).
    for kind in [
        ShaderKind::Solid,
        ShaderKind::SdfRoundedRect,
        ShaderKind::GlyphAtlas,
        ShaderKind::RgbaImage,
    ] {
        let src = shader_sources(kind);
        assert!(!src.name.is_empty());
        assert!(src.vertex_src.contains("attribute vec2 a_pos"));
        assert!(src.fragment_src.contains("precision"));
        assert!(src.fragment_src.contains("gl_FragColor"));
    }
}
