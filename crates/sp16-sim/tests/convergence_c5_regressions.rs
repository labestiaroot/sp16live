use sp16_render::{RenderBackend, RgbaFramebuffer};
use sp16_ui::{ColorRgba8, RectI16};

#[test]
fn w1_c01_canvas_blit_rgba_scaled_overflow_and_valid_scaling() {
    let mut fb = RgbaFramebuffer::new(32, 32);
    let bg = ColorRgba8::rgb(17, 29, 43);
    fb.fill_rect(fb.bounds(), bg);
    let baseline = fb.pixels().to_vec();

    // Adversarial 32-bit overflow dimensions (32768 * 32768 * 4 == 2^32,
    // u16::MAX * u16::MAX * 4 > u32::MAX) with undersized slices must return
    // safely without panicking or mutating a single byte of the framebuffer.
    let tiny = [255u8; 64];
    let empty: [u8; 0] = [];
    for &(src_w, src_h, slice) in &[
        (32768u16, 32768u16, tiny.as_slice()),
        (u16::MAX, u16::MAX, tiny.as_slice()),
        (u16::MAX, 32768u16, empty.as_slice()),
        (32768u16, u16::MAX, tiny.as_slice()),
        (16u16, 16u16, tiny.as_slice()), // needs 1024 bytes, only 64 supplied
    ] {
        fb.blit_rgba_scaled(slice, src_w, src_h, RectI16::new(0, 0, 32, 32));
        assert_eq!(
            fb.pixels(),
            baseline.as_slice(),
            "framebuffer mutated on invalid/overflowing blit ({src_w}x{src_h})"
        );
    }

    // Valid 1:1 fast-path blit (4x4 distinct opaque pixels).
    let mut src_4x4 = [0u8; 4 * 4 * 4];
    for y in 0..4usize {
        for x in 0..4usize {
            let idx = (y * 4 + x) * 4;
            src_4x4[idx] = (40 + x * 50) as u8;
            src_4x4[idx + 1] = (20 + y * 55) as u8;
            src_4x4[idx + 2] = (100 + (x + y) * 20) as u8;
            src_4x4[idx + 3] = 255;
        }
    }
    fb.blit_rgba_scaled(&src_4x4, 4, 4, RectI16::new(4, 6, 4, 4));
    for y in 0..4u16 {
        for x in 0..4u16 {
            let idx = (usize::from(y) * 4 + usize::from(x)) * 4;
            assert_eq!(
                fb.pixel_at(4 + x, 6 + y),
                Some([
                    src_4x4[idx],
                    src_4x4[idx + 1],
                    src_4x4[idx + 2],
                    src_4x4[idx + 3],
                ])
            );
        }
    }
    // Neighboring pixels outside the 1:1 rect remain untouched.
    assert_eq!(fb.pixel_at(3, 6), Some([17, 29, 43, 255]));
    assert_eq!(fb.pixel_at(8, 9), Some([17, 29, 43, 255]));

    // Valid upscaled RGBA blit (2x2 -> 8x8) verifying exact corners and bilinear interior.
    let src_2x2: [u8; 16] = [
        255, 0, 0, 255, // (0,0) red
        0, 255, 0, 255, // (1,0) green
        0, 0, 255, 255, // (0,1) blue
        255, 255, 255, 255, // (1,1) white
    ];
    fb.blit_rgba_scaled(&src_2x2, 2, 2, RectI16::new(16, 16, 8, 8));
    assert_eq!(fb.pixel_at(16, 16), Some([255, 0, 0, 255]));
    assert_eq!(fb.pixel_at(23, 16), Some([0, 255, 0, 255]));
    assert_eq!(fb.pixel_at(16, 23), Some([0, 0, 255, 255]));
    assert_eq!(fb.pixel_at(23, 23), Some([255, 255, 255, 255]));

    let mid = fb.pixel_at(19, 19).unwrap_or([0; 4]);
    assert!(
        mid[0] > 0 && mid[1] > 0 && mid[2] > 0 && mid[3] == 255,
        "expected bilinearly blended interior pixel, got {mid:?}"
    );

    // Valid downscaled RGBA blit (4x4 uniform color -> 2x2).
    let mut uniform_4x4 = [0u8; 4 * 4 * 4];
    for px in uniform_4x4.chunks_exact_mut(4) {
        px.copy_from_slice(&[100, 150, 200, 255]);
    }
    fb.blit_rgba_scaled(&uniform_4x4, 4, 4, RectI16::new(2, 22, 2, 2));
    for y in 22..24u16 {
        for x in 2..4u16 {
            assert_eq!(fb.pixel_at(x, y), Some([100, 150, 200, 255]));
        }
    }
}

#[test]
fn w1_c01_canvas_blit_rgba_scaled_clipping_bounds_and_alpha_edges() {
    let mut fb = RgbaFramebuffer::new(16, 16);
    let bg = ColorRgba8::rgb(20, 40, 60);
    fb.fill_rect(fb.bounds(), bg);
    let baseline = fb.pixels().to_vec();

    let solid_2x2: [u8; 16] = [
        220, 100, 40, 255, 220, 100, 40, 255, 220, 100, 40, 255, 220, 100, 40, 255,
    ];

    // Zero-dimension source or destination rects and completely out-of-bounds dst rects
    // must be no-ops.
    fb.blit_rgba_scaled(&solid_2x2, 0, 2, RectI16::new(0, 0, 4, 4));
    fb.blit_rgba_scaled(&solid_2x2, 2, 0, RectI16::new(0, 0, 4, 4));
    fb.blit_rgba_scaled(&solid_2x2, 2, 2, RectI16::new(0, 0, 0, 4));
    fb.blit_rgba_scaled(&solid_2x2, 2, 2, RectI16::new(0, 0, 4, 0));
    fb.blit_rgba_scaled(&solid_2x2, 2, 2, RectI16::new(16, 16, 4, 4));
    fb.blit_rgba_scaled(&solid_2x2, 2, 2, RectI16::new(-4, -4, 4, 4));
    assert_eq!(fb.pixels(), baseline.as_slice());

    // Partially out-of-bounds 1:1 blit at negative origin (-1, -1, 2, 2): only bottom-right
    // source pixel (1, 1) lands at framebuffer (0, 0).
    let distinct_2x2: [u8; 16] = [
        10, 10, 10, 255, // (0,0)
        20, 20, 20, 255, // (1,0)
        30, 30, 30, 255, // (0,1)
        240, 180, 90, 255, // (1,1)
    ];
    fb.blit_rgba_scaled(&distinct_2x2, 2, 2, RectI16::new(-1, -1, 2, 2));
    assert_eq!(fb.pixel_at(0, 0), Some([240, 180, 90, 255]));
    assert_eq!(fb.pixel_at(1, 0), Some([20, 40, 60, 255]));
    assert_eq!(fb.pixel_at(0, 1), Some([20, 40, 60, 255]));

    // Active clip rectangle strictly bounds both 1:1 and scaled blits.
    fb.push_clip(RectI16::new(6, 6, 2, 2));
    fb.blit_rgba_scaled(&solid_2x2, 2, 2, RectI16::new(5, 5, 4, 4));
    fb.pop_clip();
    assert_eq!(fb.pixel_at(6, 6), Some([220, 100, 40, 255]));
    assert_eq!(fb.pixel_at(7, 7), Some([220, 100, 40, 255]));
    assert_eq!(fb.pixel_at(5, 5), Some([20, 40, 60, 255]));
    assert_eq!(fb.pixel_at(8, 8), Some([20, 40, 60, 255]));

    // Alpha blending edge cases on 1:1 fast path: alpha=0 (transparent), alpha=128 (semi),
    // alpha=255 (opaque).
    fb.fill_rect(fb.bounds(), ColorRgba8::rgb(20, 40, 60));
    let alpha_3x1: [u8; 12] = [
        255, 0, 0, 0, // fully transparent
        220, 40, 60, 128, // ~50% translucent
        255, 200, 100, 255, // fully opaque
    ];
    fb.blit_rgba_scaled(&alpha_3x1, 3, 1, RectI16::new(2, 10, 3, 1));
    assert_eq!(fb.pixel_at(2, 10), Some([20, 40, 60, 255]));
    let semi_1to1 = fb.pixel_at(3, 10).unwrap_or([0; 4]);
    assert!(
        semi_1to1[0] > 100 && semi_1to1[0] < 140 && semi_1to1[3] == 255,
        "expected ~50% red blend in 1:1 path, got {semi_1to1:?}"
    );
    assert_eq!(fb.pixel_at(4, 10), Some([255, 200, 100, 255]));

    // Alpha blending edge cases on scaled path: transparent 2x2 leaves destination untouched;
    // semi-transparent 2x2 blends cleanly.
    let transparent_2x2 = [255, 255, 255, 0].repeat(4);
    fb.blit_rgba_scaled(&transparent_2x2, 2, 2, RectI16::new(10, 10, 4, 4));
    assert_eq!(fb.pixel_at(11, 11), Some([20, 40, 60, 255]));

    let semi_2x2 = [220, 40, 60, 128].repeat(4);
    fb.blit_rgba_scaled(&semi_2x2, 2, 2, RectI16::new(10, 10, 4, 4));
    let semi_scaled = fb.pixel_at(11, 11).unwrap_or([0; 4]);
    assert!(
        semi_scaled[0] > 100 && semi_scaled[0] < 140 && semi_scaled[3] == 255,
        "expected ~50% red blend in scaled path, got {semi_scaled:?}"
    );
}

#[test]
fn w1_d02_render_backend_cli_parsing_and_display() {
    for &(raw, expected) in &[
        ("auto", RenderBackend::Auto),
        ("gc320", RenderBackend::Gc320),
        ("software", RenderBackend::Software),
        ("gles2", RenderBackend::Gles2),
    ] {
        assert_eq!(RenderBackend::parse(raw), Some(expected));
        assert_eq!(RenderBackend::from_cli_str(raw), Some(expected));
        assert_eq!(
            RenderBackend::from_cli_str(&format!("  {}  ", raw.to_ascii_uppercase())),
            Some(expected)
        );
        assert_eq!(expected.as_str(), raw);
        assert_eq!(expected.to_string(), raw);
    }

    for invalid in ["", "   ", "vulkan", "opengl", "fbdev"] {
        assert_eq!(RenderBackend::parse(invalid), None);
        assert_eq!(RenderBackend::from_cli_str(invalid), None);
    }
}
