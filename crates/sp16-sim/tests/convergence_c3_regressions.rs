use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use sp16_core::{RackId, TrackId, XyFxMode, XyFxParams};
use sp16_dsp::{
    FxParams, FxProcessor, ModDest, ModMatrixGrid, ModSlot, ModSlotKind, ModSource,
    ModSourcesInput, SidechainGraph, SidechainNode, SidechainTapPoint, StockCompFx, XyFxProcessor,
    BLOCK_FRAMES, SAMPLE_RATE_F32,
};
use sp16_model::bundle::{list_project_bundles, BundleError};

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn unique_temp_dir(tag: &str) -> PathBuf {
    let pid = std::process::id();
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("sp16_c3_reg_{tag}_{pid}_{seq}"));
    let _ = fs::remove_dir_all(&dir);
    assert!(fs::create_dir_all(&dir).is_ok());
    dir
}

#[test]
fn w1_b04_sidechain_clear_destination_compacts_edge_meta() {
    let mut verified = false;
    if let (Some(r0), Some(t0), Some(t1), Some(t2), Some(t3)) = (
        RackId::new(0),
        TrackId::new(0),
        TrackId::new(1),
        TrackId::new(2),
        TrackId::new(3),
    ) {
        let src1 = SidechainNode::Track {
            rack: r0,
            track: t0,
        };
        let dst1 = SidechainNode::Track {
            rack: r0,
            track: t1,
        };
        let src2 = SidechainNode::Track {
            rack: r0,
            track: t2,
        };
        let dst2 = SidechainNode::Track {
            rack: r0,
            track: t3,
        };

        let mut graph = SidechainGraph::new();
        assert_eq!(
            graph.connect_tap(src1, dst1, SidechainTapPoint::PreFader),
            Ok(())
        );
        assert_eq!(
            graph.connect_tap(src2, dst2, SidechainTapPoint::PostInsert),
            Ok(())
        );
        assert_eq!(graph.edge_count(), 2);
        assert_eq!(graph.tap_for(src1, dst1), SidechainTapPoint::PreFader);
        assert_eq!(graph.tap_for(src2, dst2), SidechainTapPoint::PostInsert);

        // Clearing dst1 must compact edge_meta so the surviving edge (src2 -> dst2)
        // stays within 0..self.edges and retains its non-default PostInsert tap point.
        graph.clear_destination(dst1);

        assert_eq!(graph.edge_count(), 1);
        assert!(!graph.has_edge(src1, dst1));
        assert!(graph.has_edge(src2, dst2));
        assert_eq!(graph.tap_for(src2, dst2), SidechainTapPoint::PostInsert);
        verified = true;
    }
    assert!(verified);
}

#[test]
fn w1_b05_mod_matrix_grid_set_slot_entry_preserves_override_kind() {
    let mut verified = false;
    if let (Some(rack), Some(track)) = (RackId::new(2), TrackId::new(5)) {
        let mut grid = ModMatrixGrid::new();
        assert!(grid.set_slot_entry(
            rack,
            track,
            0,
            ModSlot::new_with_kind(
                ModSource::Lfo1,
                ModDest::Cutoff,
                0.5,
                true,
                ModSlotKind::Offset,
            ),
        ));

        let override_slot = ModSlot {
            source: ModSource::Macro1,
            dest: ModDest::Cutoff,
            depth: 0.75,
            enabled: true,
            kind: ModSlotKind::Override,
        };
        assert!(grid.set_slot_entry(rack, track, 1, override_slot));

        if let Some(stored) = grid.track(rack, track).slot(1) {
            assert_eq!(stored.kind, ModSlotKind::Override);
            assert_eq!(stored.source, ModSource::Macro1);
            assert_eq!(stored.dest, ModDest::Cutoff);
            assert!((stored.depth - 0.75).abs() < 1e-6);
            assert!(stored.enabled);

            // Confirm behavioral override: slot 1 replaces slot 0's Offset contribution.
            let inputs = ModSourcesInput {
                lfo1: 1.0,
                macro1: 0.4,
                ..ModSourcesInput::ZERO
            };
            let eval = grid.evaluate_track(rack, track, &inputs);
            assert!(
                (eval.cutoff - 0.3).abs() < 1e-5,
                "expected Override value 0.4 * 0.75 = 0.3, got {}",
                eval.cutoff
            );
            verified = true;
        }
    }
    assert!(verified);
}

#[test]
fn w1_b06_stock_comp_lookahead_128_delays_by_128_samples() {
    let mut comp = StockCompFx::new_44k1();
    // Mild threshold (-30 dB), gentle ratio (~3.85:1), fast attack, slow release,
    // 0 dB makeup, 100% wet so the impulse is visible and gain_db stays active across block 1.
    comp.set_params(FxParams([0.5, 0.15, 0.05, 0.5, 0.0, 1.0]));
    comp.set_lookahead_samples(128);
    assert_eq!(comp.lookahead_samples(), 128);

    let mut out_l = [0.0f32; 256];
    let mut out_r = [0.0f32; 256];

    for blk in 0..4 {
        let mut l = [0.0f32; BLOCK_FRAMES];
        let mut r = [0.0f32; BLOCK_FRAMES];
        if blk == 0 {
            l[0] = 0.8;
            r[0] = 0.8;
        }
        comp.process_block(&mut l, &mut r);
        let base = blk * BLOCK_FRAMES;
        out_l[base..base + BLOCK_FRAMES].copy_from_slice(&l);
        out_r[base..base + BLOCK_FRAMES].copy_from_slice(&r);
    }

    assert!(
        out_l[0].abs() < 1e-6 && out_r[0].abs() < 1e-6,
        "sample 0 must be ~0.0 with 128-sample lookahead, got L={} R={}",
        out_l[0],
        out_r[0]
    );

    let mut peak_idx = 0usize;
    let mut peak_val = 0.0f32;
    for (idx, &val) in out_l.iter().enumerate() {
        if val.abs() > peak_val {
            peak_val = val.abs();
            peak_idx = idx;
        }
    }

    assert_eq!(
        peak_idx, 128,
        "expected delayed impulse peak at sample 128, got peak {peak_val} at sample {peak_idx}"
    );
    assert!(
        peak_val > 0.1,
        "expected visible impulse at sample 128, got {peak_val}"
    );
    assert!(
        (out_l[128] - out_r[128]).abs() < 1e-6,
        "stereo symmetry expected at sample 128"
    );
}

#[test]
fn w1_b07_xy_fx_lofi_decimates_across_samples() {
    let mut proc = XyFxProcessor::new();
    let params = XyFxParams {
        mode: XyFxMode::LoFi,
        x: 0.0,
        y: 1.0,
        mix: 1.0,
        touch: true,
        ..XyFxParams::default()
    };
    proc.set_params(params);

    // Warm up the 5 ms de-zipper envelopes so wet_s, x_s, and y_s converge cleanly.
    let mut warm_l = [0.0f32; BLOCK_FRAMES];
    let mut warm_r = [0.0f32; BLOCK_FRAMES];
    for _ in 0..160 {
        warm_l.fill(0.0);
        warm_r.fill(0.0);
        proc.process_block(&mut warm_l, &mut warm_r, 120.0, SAMPLE_RATE_F32);
    }

    let mut left = [0.0f32; BLOCK_FRAMES];
    let mut right = [0.0f32; BLOCK_FRAMES];
    for i in 0..BLOCK_FRAMES {
        let ramp = (i as f32) / (BLOCK_FRAMES as f32);
        left[i] = ramp;
        right[i] = ramp;
    }

    proc.process_block(&mut left, &mut right, 120.0, SAMPLE_RATE_F32);

    // With y = 1.0 (down ~= 16) and x = 0.0 (16-bit), consecutive held samples
    // must hold flat across per-sample chunks rather than tracking the linear ramp.
    let mut held_pairs = 0usize;
    let mut step_jumps = 0usize;
    for i in 1..BLOCK_FRAMES {
        let diff = (left[i] - left[i - 1]).abs();
        if diff < 1e-4 {
            held_pairs += 1;
        } else {
            step_jumps += 1;
        }
    }

    assert!(
        held_pairs >= 45,
        "expected >= 45 consecutive held pairs across 64 samples (down ~= 16), got {held_pairs}"
    );
    assert!(
        step_jumps >= 2,
        "expected staircase step transitions across linear ramp, got {step_jumps}"
    );
}

#[test]
fn w1_c01_bundle_project_root_helpers_reject_pioneer_and_symlink_ancestors() {
    let base = unique_temp_dir("bundle_root");

    // 1. Rejects stock Pioneer directory names (full name and 8.3 short alias).
    let pioneer_dir = base.join("PIONEER DJ SAMPLER").join("projects");
    assert!(fs::create_dir_all(&pioneer_dir).is_ok());
    assert_eq!(
        list_project_bundles(&pioneer_dir),
        Err(BundleError::ForbiddenPath)
    );

    let pioneer_short = base.join("PIONE~1").join("projects");
    assert!(fs::create_dir_all(&pioneer_short).is_ok());
    assert_eq!(
        list_project_bundles(&pioneer_short),
        Err(BundleError::ForbiddenPath)
    );

    // 2. Rejects parent-dir traversal (`..`).
    let real_child = base.join("projects");
    assert!(fs::create_dir_all(&real_child).is_ok());
    let traversal = real_child.join("..").join("projects");
    assert_eq!(
        list_project_bundles(&traversal),
        Err(BundleError::InvalidPath)
    );

    // 3. Rejects a symlinked parent directory ancestor.
    #[cfg(unix)]
    {
        let target_parent = base.join("real_parent");
        let nested = target_parent.join("projects");
        assert!(fs::create_dir_all(&nested).is_ok());
        let link_parent = base.join("link_parent");
        assert!(std::os::unix::fs::symlink(&target_parent, &link_parent).is_ok());
        let via_symlink_parent = link_parent.join("projects");
        assert_eq!(
            list_project_bundles(&via_symlink_parent),
            Err(BundleError::SymlinkNotAllowed)
        );
    }

    let _ = fs::remove_dir_all(&base);
}
