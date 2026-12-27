use sp16_core::{LampFrame, ScreenId};
use sp16_render::font::{
    font_metrics, glyph_bitmap, sample_scaled_glyph, GLYPH_SRC_H, GLYPH_SRC_W,
};
use sp16_render::png::{adler32, crc32_chunk, encode_png_rgba8, PNG_SIGNATURE};
use sp16_render::{
    DamageTracker, FrameDiff, GlyphAtlas, ProDrawCmd, ProRasterizer, ProRenderPlan, RenderError,
    RendererBackend, RgbaFramebuffer, SoftwareRasterizer, TextAlign, TextStyle, VectorIcons,
    FRAMEBUFFER_BYTES, MAX_CLIP_DEPTH, MAX_DAMAGE_RECTS,
};
use sp16_ui::{ColorRgba8, DrawCmd, FontSize, RectI16, RenderPlan, SCREEN_H, SCREEN_W};

fn blank_plan(commands: Vec<DrawCmd>) -> RenderPlan {
    RenderPlan {
        frame_revision: 1,
        active_screen: ScreenId::Home,
        full_redraw: true,
        dirty_rects: vec![RectI16::FULL_SCREEN],
        commands,
        touch_targets: Vec::new(),
        hit_targets: Vec::new(),
        compact_hit_targets: Vec::new(),
        drag_targets: Vec::new(),
        lamp_frame: LampFrame::new(),
    }
}

#[test]
fn framebuffer_bounds_clip_stack_and_degenerate_primitives() {
    let mut fb = RgbaFramebuffer::new_screen();
    assert_eq!((fb.width(), fb.height()), (SCREEN_W, SCREEN_H));
    assert_eq!(fb.pixels().len(), SCREEN_W as usize * SCREEN_H as usize * 4);
    assert_eq!(FRAMEBUFFER_BYTES, fb.pixels().len());
    assert_eq!(fb.bounds(), RectI16::FULL_SCREEN);
    assert_eq!(fb.pixel_at(SCREEN_W, 0), None);
    assert_eq!(fb.pixel_at(0, SCREEN_H), None);

    let red = ColorRgba8::rgb(255, 0, 0);
    let blue = ColorRgba8::rgba(0, 0, 255, 128);

    // Negative & beyond-screen rectangles are clipped, never panicking.
    fb.fill_rect(RectI16::new(-50, -50, 60, 60), red);
    assert_eq!(fb.pixel_at(0, 0), Some([255, 0, 0, 255]));
    assert_eq!(fb.pixel_at(9, 9), Some([255, 0, 0, 255]));
    assert_eq!(fb.pixel_at(10, 10), Some([0, 0, 0, 0]));
    fb.fill_rect(RectI16::new(790, 470, 100, 100), ColorRgba8::rgb(0, 255, 0));
    assert_eq!(fb.pixel_at(799, 479), Some([0, 255, 0, 255]));

    // Zero-area and fully off-screen primitives are no-ops.
    let before = fb.clone();
    fb.fill_rect(RectI16::new(5, 5, 0, 10), red);
    fb.fill_rect(RectI16::new(5, 5, 10, 0), red);
    fb.fill_rect(RectI16::new(900, 900, 10, 10), red);
    fb.fill_rect(RectI16::new(5, 5, 10, 10), ColorRgba8::rgba(1, 2, 3, 0));
    fb.stroke_rect(RectI16::new(5, 5, 0, 0), red, 0);
    fb.fill_rounded_rect(RectI16::new(5, 5, 0, 0), 5.0, red);
    fb.stroke_rounded_rect(RectI16::new(5, 5, 0, 0), 5.0, 1.0, red);
    fb.fill_vertical_gradient(RectI16::new(5, 5, 0, 0), 2.0, red, blue);
    fb.draw_drop_shadow(RectI16::new(5, 5, 0, 0), 2.0, 4.0, red);
    fb.fill_circle_aa(10.0, 10.0, 0.0, red);
    fb.fill_triangle_aa((0.0, 0.0), (0.0, 0.0), (0.0, 0.0), red);
    fb.draw_line_aa(0.0, 0.0, 0.0, 0.0, 0.0, red);
    fb.draw_polyline_aa(&[(0.0, 0.0)], 1.0, red, None);
    fb.draw_arc_aa(10.0, 10.0, 0.0, 1.0, 0.0, 90.0, red);
    fb.blit_rgba_scaled(&[], 0, 0, RectI16::new(0, 0, 10, 10));
    assert_eq!(fb, before);

    // Alpha blending and out-of-range coverage.
    fb.blend_pixel_alpha(0, 0, blue, 0);
    fb.blend_pixel_alpha(10000, 0, blue, 255);
    fb.blend_pixel_alpha(0, 10000, blue, 255);
    assert_eq!(fb.pixel_at(0, 0), Some([255, 0, 0, 255]));
    fb.blend_pixel_alpha(0, 0, blue, 128);
    if let Some(blended) = fb.pixel_at(0, 0) {
        assert!(blended[2] > 0 && blended[0] < 255 && blended[3] == 255);
    } else {
        return;
    }

    // Clip stack: intersection, nested depth cap, pop.
    fb.reset_clip();
    fb.set_clip(RectI16::new(10, 10, 100, 100));
    assert_eq!(fb.clip(), RectI16::new(10, 10, 100, 100));
    for i in 0..(MAX_CLIP_DEPTH + 4) {
        fb.push_clip(RectI16::new(10 + i as i16, 10 + i as i16, 50, 50));
    }
    let clipped = fb.clip();
    assert!(clipped.x >= 20 && clipped.y >= 20 && clipped.w <= 40);
    fb.fill_rect(RectI16::new(0, 0, 800, 480), ColorRgba8::rgb(7, 8, 9));
    assert_eq!(fb.pixel_at(5, 5), Some([255, 0, 0, 255]));
    for _ in 0..(MAX_CLIP_DEPTH + 4) {
        fb.pop_clip();
    }
    assert_eq!(fb.clip(), RectI16::new(10, 10, 100, 100));
    fb.set_clip(RectI16::new(-10, -10, 5, 5));
    assert!(fb.clip().is_empty());
    fb.reset_clip();
    assert_eq!(fb.clip(), RectI16::FULL_SCREEN);
    fb.pop_clip();
    assert_eq!(fb.clip(), RectI16::FULL_SCREEN);

    // Custom small surfaces + degenerate dimensions.
    let small = RgbaFramebuffer::new(3, 2);
    assert_eq!(small.pixels().len(), 24);
    let empty = RgbaFramebuffer::new(0, 0);
    assert!(empty.pixels().is_empty());
    assert_eq!(empty.pixel_at(0, 0), None);
}

#[test]
fn aa_primitives_gradients_arcs_waveform_and_blit() {
    let mut fb = RgbaFramebuffer::new(400, 240);
    let accent = ColorRgba8::rgb(60, 180, 255);
    let bg = ColorRgba8::rgb(10, 12, 16);

    fb.fill_rect(RectI16::new(0, 0, 400, 240), bg);

    // Stroke rect + crosshair.
    fb.stroke_rect(RectI16::new(20, 20, 60, 40), accent, 3);
    assert_eq!(fb.pixel_at(20, 20), Some([60, 180, 255, 255]));
    assert_eq!(fb.pixel_at(50, 40), Some([10, 12, 16, 255]));
    fb.draw_crosshair(200, 120, 12, accent);
    assert_eq!(fb.pixel_at(200, 120), Some([60, 180, 255, 255]));

    // Rounded rects with radius incl. NaN/negative fallback.
    fb.fill_rounded_rect(RectI16::new(100, 20, 80, 50), 12.0, accent);
    assert_eq!(fb.pixel_at(140, 45), Some([60, 180, 255, 255]));
    fb.fill_rounded_rect(RectI16::new(100, 80, 30, 20), f32::NAN, accent);
    fb.fill_rounded_rect(RectI16::new(140, 80, 30, 20), -5.0, accent);
    fb.stroke_rounded_rect(RectI16::new(180, 80, 50, 30), 8.0, 2.0, accent);
    fb.stroke_rounded_rect(RectI16::new(180, 120, 50, 30), 8.0, 0.0, accent);
    fb.stroke_rounded_rect(RectI16::new(180, 120, 50, 30), f32::INFINITY, 2.0, accent);

    // Gradient with rounded corners and zero alpha endpoints.
    fb.fill_vertical_gradient(
        RectI16::new(20, 110, 60, 90),
        6.0,
        ColorRgba8::rgb(255, 0, 0),
        ColorRgba8::rgb(0, 0, 255),
    );
    if let (Some(top), Some(bot)) = (fb.pixel_at(50, 112), fb.pixel_at(50, 198)) {
        assert!(top[0] > top[2] && bot[2] > bot[0]);
    } else {
        return;
    }
    fb.fill_vertical_gradient(
        RectI16::new(250, 20, 30, 30),
        4.0,
        ColorRgba8::rgba(0, 0, 0, 0),
        ColorRgba8::rgba(0, 0, 0, 0),
    );

    // Drop shadow blur 0 (fallback fill) and blurred.
    fb.draw_drop_shadow(
        RectI16::new(250, 60, 40, 30),
        4.0,
        0.0,
        ColorRgba8::rgba(0, 0, 0, 90),
    );
    fb.draw_drop_shadow(
        RectI16::new(250, 110, 40, 30),
        4.0,
        6.0,
        ColorRgba8::rgba(0, 0, 0, 90),
    );
    fb.draw_drop_shadow(
        RectI16::new(250, 160, 40, 30),
        4.0,
        f32::NAN,
        ColorRgba8::rgb(0, 0, 0),
    );

    // Circle, triangle, line, polyline, arc (degenerate + full), knob arc.
    fb.fill_circle_aa(320.0, 40.0, 15.0, accent);
    assert_eq!(fb.pixel_at(320, 40), Some([60, 180, 255, 255]));
    fb.fill_triangle_aa((300.0, 80.0), (340.0, 100.0), (300.0, 120.0), accent);
    fb.fill_triangle_aa(
        (300.0, 80.0),
        (340.0, 100.0),
        (320.0, 90.0),
        ColorRgba8::rgba(0, 0, 0, 0),
    );
    fb.draw_line_aa(20.0, 220.0, 380.0, 220.0, 3.0, accent);
    fb.draw_polyline_aa(
        &[(20.0, 150.0), (60.0, 180.0), (100.0, 140.0)],
        2.0,
        accent,
        Some(ColorRgba8::rgba(60, 180, 255, 40)),
    );
    fb.draw_polyline_aa_in_rect(
        RectI16::new(120, 140, 80, 50),
        &[(120.0, 150.0), (160.0, 180.0), (200.0, 145.0)],
        2.0,
        accent,
        Some(ColorRgba8::rgba(60, 180, 255, 30)),
    );
    fb.draw_polyline_aa_in_rect(
        RectI16::new(0, 0, 0, 0),
        &[(0.0, 0.0), (1.0, 1.0)],
        1.0,
        accent,
        None,
    );
    fb.draw_arc_aa(200.0, 200.0, 25.0, 3.0, 30.0, 30.0, accent);
    fb.draw_arc_aa(200.0, 200.0, 25.0, 3.0, 0.0, 360.0, accent);
    fb.draw_arc_aa(250.0, 200.0, 20.0, 2.0, 90.0, 0.0, accent);
    fb.draw_knob_arc(
        330.0,
        200.0,
        20.0,
        0.5,
        false,
        accent,
        ColorRgba8::rgb(40, 44, 52),
    );
    fb.draw_knob_arc(
        330.0,
        200.0,
        20.0,
        0.5,
        true,
        accent,
        ColorRgba8::rgb(40, 44, 52),
    );
    fb.draw_knob_arc(
        330.0,
        200.0,
        3.0,
        0.5,
        true,
        accent,
        ColorRgba8::rgb(40, 44, 52),
    );
    fb.draw_knob_arc(
        330.0,
        200.0,
        20.0,
        f32::NAN,
        true,
        accent,
        ColorRgba8::rgb(40, 44, 52),
    );

    // Waveform: empty peaks and populated peaks.
    fb.draw_waveform(
        RectI16::new(20, 20, 60, 40),
        &[],
        accent,
        accent,
        ColorRgba8::rgb(80, 80, 80),
    );
    let peaks: Vec<(i8, i8)> = (0..16).map(|i| (-(i * 7) as i8, (i * 5) as i8)).collect();
    fb.draw_waveform(
        RectI16::new(20, 20, 60, 40),
        &peaks,
        ColorRgba8::rgb(40, 120, 200),
        accent,
        ColorRgba8::rgb(80, 80, 80),
    );

    // Blit 1:1 and scaled, plus truncated source no-op.
    let src_1x1 = [255u8, 255, 255, 255];
    fb.blit_rgba_scaled(&src_1x1, 1, 1, RectI16::new(10, 10, 1, 1));
    fb.blit_rgba_scaled(&src_1x1, 1, 1, RectI16::new(10, 12, 4, 4));
    fb.blit_rgba_scaled(&[1, 2], 2, 2, RectI16::new(10, 20, 4, 4));
    fb.blit_rgba_scaled(&src_1x1, 1, 1, RectI16::new(-5, -5, 10, 10));

    // Every vector icon renders into bounds without panicking.
    for icon in VectorIcons::ALL {
        fb.draw_icon(icon, RectI16::new(300, 20, 24, 24), accent);
    }
}

#[test]
fn text_rendering_ascii_utf8_fallback_ellipsis_and_bitmap_font() {
    let atlas = GlyphAtlas::global();
    assert_eq!((atlas.width(), atlas.height()), (512, 256));
    assert_eq!(atlas.alpha_pixels().len(), 512 * 256);
    assert_eq!(atlas.sample_alpha(512, 0), 0);
    assert_eq!(atlas.sample_alpha(0, 256), 0);
    assert_eq!(atlas.metrics(TextStyle::Body), TextStyle::Body.metrics());

    // Every printable ASCII glyph is addressable and measurable.
    for cp in 0x20u32..=0x7E {
        if let Some(ch) = char::from_u32(cp) {
            let g = atlas.glyph(TextStyle::Display, ch);
            assert_eq!(g.codepoint, cp);
            let uv = atlas.glyph_uv(g);
            assert!(uv.iter().all(|v| (0.0..=1.0).contains(v)));
        }
    }
    // UTF-8 symbol + unknown fallback to '?'.
    let ell = atlas.glyph(TextStyle::Body, '\u{2026}');
    assert_eq!(ell.codepoint, '\u{2026}' as u32);
    let fallback = atlas.glyph(TextStyle::Body, '\u{1F600}');
    assert_eq!(fallback.codepoint, '?' as u32);
    let (tw, th) = atlas.measure_text("SP16 Live 128.0 BPM", TextStyle::Value);
    assert!(tw > 0 && th > 0);
    let truncated = atlas.truncate_with_ellipsis("Long Sample Name 001", TextStyle::Caption, 20);
    assert!(truncated.ends_with('\u{2026}'));
    assert_eq!(
        atlas.truncate_with_ellipsis("OK", TextStyle::Body, 200),
        "OK"
    );
    assert_eq!(atlas.truncate_with_ellipsis("OK", TextStyle::Body, 1), "");

    let mut fb = RgbaFramebuffer::new(400, 180);
    let white = ColorRgba8::rgb(240, 246, 252);
    let mut y = 2;
    for style in TextStyle::ALL {
        for align in [TextAlign::Left, TextAlign::Center, TextAlign::Right] {
            fb.draw_text_styled(
                RectI16::new(4, y, 380, 24),
                "SP-16 LIVE 0.0 dB \u{00B7} \u{2192} \u{1F600}",
                white,
                style,
                align,
                true,
            );
            y += 4;
            if y > 150 {
                y = 150;
            }
        }
    }
    fb.draw_text_styled(
        RectI16::new(0, 0, 0, 0),
        "clipped",
        white,
        TextStyle::Body,
        TextAlign::Left,
        false,
    );
    fb.draw_text_styled(
        RectI16::new(0, 0, 100, 20),
        "",
        white,
        TextStyle::Body,
        TextAlign::Left,
        false,
    );
    fb.draw_text_styled(
        RectI16::new(0, 0, 100, 20),
        "alpha-zero",
        ColorRgba8::rgba(255, 255, 255, 0),
        TextStyle::Body,
        TextAlign::Left,
        false,
    );
    assert!(fb.pixels().iter().any(|&b| b > 0));

    // Legacy 5x7 bitmap font: all ASCII + UTF-8 aliases + fallback.
    for cp in 0x20u32..=0x7E {
        if let Some(ch) = char::from_u32(cp) {
            let bm = glyph_bitmap(ch);
            assert_eq!(bm.len(), GLYPH_SRC_H);
            assert_eq!(
                glyph_bitmap(ch.to_ascii_lowercase()),
                glyph_bitmap(ch.to_ascii_uppercase())
            );
        }
    }
    assert_eq!(glyph_bitmap('\u{2014}'), glyph_bitmap('-'));
    assert_eq!(glyph_bitmap('\u{2192}'), glyph_bitmap('>'));
    assert_eq!(glyph_bitmap(' '), [0u8; 7]);
    assert!(!sample_scaled_glyph(&glyph_bitmap('A'), 100, 100, 7, 13));
    assert!(!sample_scaled_glyph(&glyph_bitmap('A'), 0, 0, 0, 0));
    assert!(sample_scaled_glyph(&glyph_bitmap('A'), 3, 6, 7, 13));
    for size in [FontSize::Badge, FontSize::Body, FontSize::Value] {
        let (gw, gh, adv) = font_metrics(size);
        assert!(gw >= GLYPH_SRC_W && gh >= GLYPH_SRC_H && adv > 0);
    }
}

#[test]
fn png_encoding_roundtrip_and_error_paths() {
    let mut fb = RgbaFramebuffer::new(4, 3);
    fb.fill_rect(RectI16::new(0, 0, 4, 3), ColorRgba8::rgb(12, 34, 56));
    let png = fb.to_png();
    assert!(png.is_ok());
    if let Ok(bytes) = png {
        assert_eq!(&bytes[..8], &PNG_SIGNATURE);
        assert_eq!(&bytes[12..16], b"IHDR");
        assert_eq!(&bytes[37..41], b"IDAT");
        assert_eq!(&bytes[bytes.len() - 8..bytes.len() - 4], b"IEND");
        assert!(bytes.windows(4).any(|w| w == b"IEND"));
        // Verify IHDR CRC matches the CRC-32 implementation.
        let ihdr_len = u32::from_be_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
        let ihdr_data = &bytes[16..16 + ihdr_len];
        let ihdr_crc = u32::from_be_bytes([
            bytes[16 + ihdr_len],
            bytes[17 + ihdr_len],
            bytes[18 + ihdr_len],
            bytes[19 + ihdr_len],
        ]);
        assert_eq!(crc32_chunk(b"IHDR", ihdr_data), ihdr_crc);
    }
    assert_eq!(adler32(b"Wikipedia"), 0x11E6_0398);
    assert_eq!(crc32_chunk(b"IEND", &[]), 0xAE42_6082);

    assert_eq!(
        encode_png_rgba8(0, 2, &[]),
        Err(RenderError::InvalidDimensions)
    );
    assert_eq!(
        encode_png_rgba8(2, 0, &[]),
        Err(RenderError::InvalidDimensions)
    );
    assert_eq!(
        encode_png_rgba8(2, 2, &[0; 15]),
        Err(RenderError::InvalidFramebufferSize {
            expected: 16,
            actual: 15,
        })
    );
    let sw = SoftwareRasterizer::new();
    assert_eq!(sw.width(), SCREEN_W as u32);
    assert_eq!(sw.height(), SCREEN_H as u32);
    let full_png = sw.to_png();
    assert!(full_png.is_ok());
    if let Ok(bytes) = full_png {
        assert_eq!(&bytes[..8], &PNG_SIGNATURE);
        assert!(bytes.len() > 800 * 480);
    }
}

#[test]
fn damage_tracker_frame_diff_and_software_plan_clipping() -> Result<(), String> {
    let mut tracker = DamageTracker::new();
    assert!(tracker.is_empty());
    tracker.mark_dirty(RectI16::new(-10, -10, 20, 20));
    assert_eq!(tracker.rects(), &[RectI16::new(0, 0, 10, 10)]);
    tracker.mark_dirty(RectI16::new(5, 5, 10, 10));
    assert_eq!(tracker.rects().len(), 1);
    tracker.mark_dirty(RectI16::new(900, 900, 10, 10));
    tracker.mark_dirty(RectI16::new(0, 0, 0, 0));
    assert_eq!(tracker.rects().len(), 1);
    for i in 0..40i16 {
        tracker.mark_dirty(RectI16::new((i % 8) * 100, (i / 8) * 90, 8, 8));
    }
    assert!(tracker.rects().len() <= MAX_DAMAGE_RECTS);
    tracker.clear();
    assert!(tracker.is_empty());
    tracker.mark_full_screen();
    assert_eq!(tracker.rects(), &[RectI16::FULL_SCREEN]);

    // Legacy RenderPlan with clipping at negative & over-screen bounds.
    let plan = blank_plan(vec![
        DrawCmd::Clear {
            color: ColorRgba8::rgb(10, 10, 10),
        },
        DrawCmd::FillRect {
            rect: RectI16::new(-20, -20, 60, 60),
            color: ColorRgba8::rgb(200, 0, 0),
        },
        DrawCmd::FillRect {
            rect: RectI16::new(760, 440, 80, 80),
            color: ColorRgba8::rgb(0, 0, 200),
        },
        DrawCmd::StrokeRect {
            rect: RectI16::new(100, 100, 80, 60),
            color: ColorRgba8::rgb(0, 200, 0),
            thickness: 3,
        },
        DrawCmd::FillRoundedRect {
            rect: RectI16::new(200, 100, 80, 60),
            radius: 10,
            color: ColorRgba8::rgb(250, 200, 0),
        },
        DrawCmd::StrokeRoundedRect {
            rect: RectI16::new(300, 100, 80, 60),
            radius: 12,
            stroke_width: 3,
            color: ColorRgba8::rgb(120, 200, 250),
        },
        DrawCmd::FillGradientRect {
            rect: RectI16::new(400, 100, 80, 60),
            radius: 8,
            top_color: ColorRgba8::rgb(255, 0, 0),
            bottom_color: ColorRgba8::rgb(0, 0, 255),
        },
        DrawCmd::DropShadow {
            rect: RectI16::new(500, 100, 80, 40),
            radius: 6,
            blur: 8,
            color: ColorRgba8::rgba(0, 0, 0, 120),
        },
        DrawCmd::Polyline {
            bounds: RectI16::new(20, 300, 200, 100),
            points: vec![(20, 380), (80, 320), (140, 360), (220, 310)],
            thickness: 2,
            color: ColorRgba8::rgb(80, 220, 180),
            fill_under: Some(ColorRgba8::rgba(40, 140, 110, 50)),
        },
        DrawCmd::KnobArc {
            cx: 600,
            cy: 320,
            radius: 28,
            value_01: 0.7,
            bipolar: true,
            accent: ColorRgba8::rgb(240, 200, 80),
            track_bg: ColorRgba8::rgb(40, 44, 52),
        },
        DrawCmd::Waveform {
            rect: RectI16::new(240, 300, 200, 60),
            peaks: vec![(-100, 90), (-60, 120), (-80, 40), (-20, 110)],
            fill_color: ColorRgba8::rgba(40, 120, 200, 180),
            crest_color: ColorRgba8::rgb(160, 220, 255),
            zero_color: ColorRgba8::rgb(90, 90, 90),
        },
        DrawCmd::Icon {
            icon: sp16_ui::UiIcon::Mixer,
            rect: RectI16::new(450, 300, 28, 28),
            color: ColorRgba8::rgb(240, 246, 252),
        },
        DrawCmd::StyledText {
            rect: RectI16::new(20, 20, 300, 30),
            text: "Mixer 16ch -0.0 dB".to_owned(),
            style: sp16_ui::UiTextStyle::Value,
            align: sp16_ui::UiTextAlign::Left,
            color: ColorRgba8::rgb(240, 246, 252),
        },
        DrawCmd::TextLabel {
            rect: RectI16::new(20, 60, 300, 24),
            text: "legacy label".to_owned(),
            color: ColorRgba8::rgb(200, 220, 240),
            size: FontSize::Body,
        },
        DrawCmd::Crosshair {
            cx: 700,
            cy: 60,
            radius: 12,
            color: ColorRgba8::rgb(255, 255, 255),
        },
        DrawCmd::BlitRgba {
            rect: RectI16::new(500, 200, 2, 2),
            width: 2,
            height: 2,
            pixels: vec![255; 16],
        },
        DrawCmd::ConsoleFader {
            rect: RectI16::new(20, 420, 20, 50),
            value_01: 0.5,
            active: true,
        },
        DrawCmd::LedMeter {
            rect: RectI16::new(60, 420, 10, 50),
            level_01: 0.9,
            peak_01: 0.95,
            low_color: ColorRgba8::rgb(70, 220, 140),
            mid_color: ColorRgba8::rgb(247, 184, 61),
            high_color: ColorRgba8::rgb(245, 60, 65),
        },
        DrawCmd::MiniRingKnob {
            cx: 120,
            cy: 440,
            radius: 16,
            value_01: 0.4,
            bipolar: false,
            letter: 'F',
            active_arc: ColorRgba8::rgb(80, 200, 255),
            bg: ColorRgba8::rgb(40, 44, 52),
        },
        DrawCmd::FooterSlider {
            rect: RectI16::new(200, 430, 120, 12),
            value_01: 0.25,
            bipolar: true,
            stepped_enum: false,
            active_color: ColorRgba8::rgb(80, 200, 255),
            track_color: ColorRgba8::rgb(50, 55, 65),
        },
    ]);

    let mut sw = SoftwareRasterizer::new();
    let damage = [RectI16::new(0, 0, 400, 240)];
    let res = sw.submit(&plan, &damage).map_err(|e| format!("{e:?}"))?;
    assert_eq!(res, plan.commands.len());
    assert_eq!(sw.frames_submitted(), 1);
    assert_eq!(sw.commands_executed(), plan.commands.len() as u64);
    assert_eq!(sw.last_revision(), 1);
    assert_eq!(sw.pixel_at(0, 0), Some([200, 0, 0, 255]));
    assert_eq!(sw.pixel_at(399, 239), Some([10, 10, 10, 255]));
    assert_eq!(sw.pixel_at(500, 100), Some([0, 0, 0, 0]));
    assert_eq!(sw.surface().clip(), RectI16::FULL_SCREEN);

    // Damage validation errors.
    let too_many = vec![RectI16::new(0, 0, 1, 1); MAX_DAMAGE_RECTS + 1];
    assert_eq!(
        sw.submit(&plan, &too_many),
        Err(RenderError::TooManyDamageRects(MAX_DAMAGE_RECTS + 1))
    );
    assert_eq!(
        sw.submit(&plan, &[RectI16::new(-1, 0, 10, 10)]),
        Err(RenderError::RectOutOfBounds(RectI16::new(-1, 0, 10, 10)))
    );
    assert_eq!(
        sw.submit(&plan, &[RectI16::new(790, 0, 20, 10)]),
        Err(RenderError::RectOutOfBounds(RectI16::new(790, 0, 20, 10)))
    );

    // FrameDiff: initial full, idle skip, changed rect, screen change, Pro push/pop clip.
    let mut diff = FrameDiff::new();
    let mut p1 = blank_plan(vec![DrawCmd::FillRect {
        rect: RectI16::new(10, 10, 50, 50),
        color: ColorRgba8::rgb(1, 2, 3),
    }]);
    p1.full_redraw = false;
    let d1 = diff.diff_render_plan(&p1);
    assert_eq!(d1.rects(), &[RectI16::FULL_SCREEN]);
    let d2 = diff.diff_render_plan(&p1);
    assert!(d2.is_empty());
    assert_eq!(diff.idle_frames_skipped(), 1);
    let mut p2 = p1.clone();
    p2.commands[0] = DrawCmd::FillRect {
        rect: RectI16::new(10, 10, 50, 50),
        color: ColorRgba8::rgb(1, 2, 4),
    };
    let d3 = diff.diff_render_plan(&p2);
    assert_eq!(d3.rects(), &[RectI16::new(10, 10, 50, 50)]);
    p2.active_screen = ScreenId::Mixer;
    let d4 = diff.diff_render_plan(&p2);
    assert_eq!(d4.rects(), &[RectI16::FULL_SCREEN]);
    diff.reset();
    assert_eq!(diff.diff_render_plan(&p2).rects(), &[RectI16::FULL_SCREEN]);
    assert!(diff.total_frames_diffed() >= 5);

    let mut pro_plan = ProRenderPlan::new(1, ScreenId::Home);
    pro_plan.push(ProDrawCmd::FillRect {
        rect: RectI16::new(10, 10, 40, 40),
        color: ColorRgba8::rgb(10, 20, 30),
    });
    pro_plan.push(ProDrawCmd::PushClip {
        rect: RectI16::new(20, 20, 60, 60),
    });
    pro_plan.push(ProDrawCmd::FillRoundedRect {
        rect: RectI16::new(30, 30, 40, 40),
        radius_px: 6.0,
        color: ColorRgba8::rgb(40, 80, 120),
    });
    pro_plan.push(ProDrawCmd::PopClip);
    pro_plan.push(ProDrawCmd::LineAa {
        x0: 0.0,
        y0: 0.0,
        x1: 100.0,
        y1: 100.0,
        thickness: 2.0,
        color: ColorRgba8::rgb(255, 255, 255),
    });
    pro_plan.push(ProDrawCmd::ArcAa {
        cx: 80.0,
        cy: 80.0,
        radius: 20.0,
        thickness: 3.0,
        start_deg: 0.0,
        end_deg: 180.0,
        color: ColorRgba8::rgb(255, 200, 0),
    });
    pro_plan.push(ProDrawCmd::DocumentIcon {
        rect: RectI16::new(100, 100, 20, 20),
        color: ColorRgba8::rgb(255, 255, 255),
    });
    let mut pdiff = FrameDiff::new();
    assert_eq!(
        pdiff.diff_pro_plan(&pro_plan).rects(),
        &[RectI16::FULL_SCREEN]
    );
    assert!(pdiff.diff_pro_plan(&pro_plan).is_empty());
    pro_plan.push(ProDrawCmd::Crosshair {
        cx: 300,
        cy: 200,
        radius: 8,
        color: ColorRgba8::rgb(255, 0, 0),
    });
    let pd = pdiff.diff_pro_plan(&pro_plan);
    assert!(!pd.is_empty());

    // ProRasterizer auto-diff idle skip renders zero commands on identical frame.
    let mut pro = ProRasterizer::new();
    let (cmds1, tracker1) = pro
        .submit_pro_auto_diff(&pro_plan)
        .map_err(|e| format!("{e:?}"))?;
    assert_eq!(cmds1, pro_plan.commands.len());
    assert_eq!(tracker1.rects(), &[RectI16::FULL_SCREEN]);
    let (cmds2, tracker2) = pro
        .submit_pro_auto_diff(&pro_plan)
        .map_err(|e| format!("{e:?}"))?;
    assert_eq!(cmds2, 0);
    assert!(tracker2.is_empty());

    // Pro plan LED safety validation rejects RGB channel > 74.
    let mut bad_lamp = ProRenderPlan::new(2, ScreenId::Home);
    bad_lamp.lamp_frame.step_rgb[0] = [0, 75, 0];
    assert_eq!(
        pro.submit_pro(&bad_lamp, &[RectI16::FULL_SCREEN]),
        Err(RenderError::UnsafeLedLevel(75))
    );
    assert_eq!(
        pro.submit_pro(&bad_lamp, &too_many),
        Err(RenderError::TooManyDamageRects(MAX_DAMAGE_RECTS + 1))
    );

    // Legacy HeadlessRenderer validation parity.
    let mut headless = sp16_render::HeadlessRenderer::new();
    assert_eq!(
        headless
            .submit(&p2, &[RectI16::FULL_SCREEN])
            .map_err(|e| format!("{e:?}"))?,
        p2.commands.len()
    );
    assert_eq!(headless.frames_submitted(), 1);
    Ok(())
}
