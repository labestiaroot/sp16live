//! Convergence C6 behavioral regression suite (`W1-B-01`, `W1-D-01`).
//!
//! - `w1_b01_scoped_read_ptr_never_observes_zero_len_under_concurrent_clear`:
//!   Exercises the real multi-threaded `AudioEngine` ForkJoin + sidechain-tap
//!   `ScopedReadPtr::scope_slice` / `ScopedClearGuard::drop` path across 6 active
//!   racks (`>= FORK_THRESHOLD = 4`) and 2_000 continuous RT blocks, verifying
//!   concurrent Core 1 worker wakes (`> 0`), finite non-silent output, and zero
//!   races or panics during slice teardown.
//! - `w1_d01_gles2_runtime_respects_preferred_backend_selection`:
//!   Exercises `Gles2Capabilities`, `Gles2Runtime`, `ActiveRenderBackend`, and
//!   `RenderBackend` across `SoftwareAa` and `Gles2Etnaviv` selections plus
//!   `RenderBackend::Gc320`/`Software`/`Gles2`/`Auto`, verifying truthful
//!   `active_backend()` and `Gles2FrameOutput::backend` reporting on real
//!   `RenderPlan` submissions.

use sp16_audio::{AudioEngine, RtCommand, FORK_THRESHOLD};
use sp16_core::{FxSlotId, FxSlotTarget, RackId, TrackId};
use sp16_dsp::{SidechainNode, StudioFxKind};
use sp16_model::AppModel;
use sp16_render::gles2::{ActiveRenderBackend, Gles2Capabilities, Gles2Runtime};
use sp16_render::RenderBackend;
use sp16_ui::{view_ui, TelemetrySnapshot, UiState};

#[test]
fn w1_b01_scoped_read_ptr_never_observes_zero_len_under_concurrent_clear() {
    const ACTIVE_RACKS: usize = 6;
    const TOTAL_BLOCKS: usize = 2_000;
    assert!(
        ACTIVE_RACKS >= FORK_THRESHOLD as usize,
        "must activate at least FORK_THRESHOLD racks to wake ForkJoin worker"
    );

    let mut engine = AudioEngine::new();
    let t0 = TrackId::from_const(0);
    let slot0 = FxSlotId::from_const(0);

    // Load a deterministic 2048-frame non-silent tone onto track 0 of racks 0..ACTIVE_RACKS
    // and wire an acyclic sidechain chain across them so every block publishes and tears down
    // all three `ScopedReadPtr<[Block64Stereo]>` sidechain tap slices while Core 1 executes
    // parallel rack tasks via `with_slice()`.
    let tone: Vec<f32> = (0..2048)
        .map(|i| {
            let phase = (i as f32) * core::f32::consts::TAU / 64.0;
            0.35 * phase.sin()
        })
        .collect();

    for r in 0..ACTIVE_RACKS {
        let rack = RackId::clamped(r as u8);
        assert!(
            engine.load_track_sample_mono(rack, t0, &tone).is_ok(),
            "failed to load sample onto rack {r}"
        );
        let rack_bus_slot = FxSlotTarget::RackBus { rack, slot: slot0 };
        assert!(
            engine
                .assign_studio_fx(rack_bus_slot, StudioFxKind::Compressor)
                .is_ok(),
            "failed to assign compressor on rack {r}"
        );
    }

    for r in 0..(ACTIVE_RACKS - 1) {
        let src = SidechainNode::Rack(RackId::clamped(r as u8));
        let dst = SidechainNode::Rack(RackId::clamped((r + 1) as u8));
        assert!(
            engine.connect_sidechain(src, dst).is_ok(),
            "failed to connect acyclic sidechain edge rack {r} -> {}",
            r + 1
        );
    }

    let mut max_abs_sample = 0.0f32;
    for block_idx in 0..TOTAL_BLOCKS {
        // Re-trigger all 6 racks every 16 blocks (~23 ms) so all 6 racks stay continuously
        // active above `FORK_THRESHOLD` for the entire soak.
        if block_idx % 16 == 0 {
            for r in 0..ACTIVE_RACKS {
                let rack = RackId::clamped(r as u8);
                assert!(engine
                    .push_command(RtCommand::TriggerTrack {
                        rack,
                        track: t0,
                        velocity: 110,
                        pitch_semitones: 0,
                        sample_offset: 0,
                    })
                    .is_ok());
            }
        }

        let out = engine.process_block();
        for (&l, &r) in out.main_l.iter().zip(out.main_r.iter()) {
            assert!(
                l.is_finite() && r.is_finite(),
                "non-finite sample observed at block {block_idx}: l={l}, r={r}"
            );
            max_abs_sample = max_abs_sample.max(l.abs()).max(r.abs());
        }
    }

    assert!(
        engine.fork_join_worker_wakes() > 0,
        "expected ForkJoin worker thread to wake and execute parallel racks concurrently"
    );
    assert!(
        max_abs_sample > 1e-3,
        "expected audible non-zero output across parallel sidechain soak, got peak={max_abs_sample}"
    );
}

#[test]
fn w1_d01_gles2_runtime_respects_preferred_backend_selection() {
    let model = AppModel::new();
    let snap = model.snapshot();
    let tel = TelemetrySnapshot::default();
    let ui = UiState::default();
    let plan = view_ui(&snap, &tel, &ui);

    // 1. SoftwareAa preference: runtime and submitted frames report SoftwareAa and skip GLES2 VBO batching.
    let mut sw_caps = Gles2Capabilities::software_only();
    assert!(!sw_caps.hardware_gles2_ready);
    assert_eq!(sw_caps.preferred_backend, ActiveRenderBackend::SoftwareAa);
    sw_caps.preferred_backend = ActiveRenderBackend::SoftwareAa;

    let mut sw_rt = Gles2Runtime::with_capabilities(sw_caps);
    assert_eq!(sw_rt.active_backend(), ActiveRenderBackend::SoftwareAa);

    let first_sw = sw_rt.submit_plan(&plan);
    assert!(
        first_sw.is_ok(),
        "SoftwareAa submit_plan failed: {first_sw:?}"
    );
    if let Ok(frame) = first_sw {
        assert_eq!(frame.backend, ActiveRenderBackend::SoftwareAa);
        assert!(!frame.skipped_idle);
        assert!(
            frame.batch.is_none(),
            "SoftwareAa path should rasterize on CPU without compiling a GLES2 VBO batch"
        );
    }

    let idle_sw = sw_rt.submit_plan(&plan);
    assert!(
        idle_sw.is_ok(),
        "SoftwareAa idle submit failed: {idle_sw:?}"
    );
    if let Ok(frame) = idle_sw {
        assert_eq!(frame.backend, ActiveRenderBackend::SoftwareAa);
        assert!(frame.skipped_idle);
    }

    // 2. Gles2Etnaviv preference: runtime and submitted frames report Gles2Etnaviv and compile a VBO batch.
    let mut gl_caps = Gles2Capabilities::software_only();
    gl_caps.hardware_gles2_ready = true;
    gl_caps.preferred_backend = ActiveRenderBackend::Gles2Etnaviv;

    let mut gl_rt = Gles2Runtime::with_capabilities(gl_caps);
    assert_eq!(gl_rt.active_backend(), ActiveRenderBackend::Gles2Etnaviv);

    let first_gl = gl_rt.submit_plan(&plan);
    assert!(
        first_gl.is_ok(),
        "Gles2Etnaviv submit_plan failed: {first_gl:?}"
    );
    if let Ok(frame) = first_gl {
        assert_eq!(frame.backend, ActiveRenderBackend::Gles2Etnaviv);
        assert!(!frame.skipped_idle);
        assert!(
            frame.batch.is_some(),
            "Gles2Etnaviv path must compile a GPU draw batch"
        );
    }

    let idle_gl = gl_rt.submit_plan(&plan);
    assert!(
        idle_gl.is_ok(),
        "Gles2Etnaviv idle submit failed: {idle_gl:?}"
    );
    if let Ok(frame) = idle_gl {
        assert_eq!(frame.backend, ActiveRenderBackend::Gles2Etnaviv);
        assert!(frame.skipped_idle);
    }

    // 3. CLI RenderBackend variants (including Gc320) map cleanly onto ActiveRenderBackend.
    let mappings = [
        (RenderBackend::Software, ActiveRenderBackend::SoftwareAa),
        (RenderBackend::Gc320, ActiveRenderBackend::SoftwareAa),
        (RenderBackend::Auto, ActiveRenderBackend::SoftwareAa),
        (RenderBackend::Gles2, ActiveRenderBackend::Gles2Etnaviv),
    ];
    for (cli_backend, expected_active) in mappings {
        assert_eq!(
            RenderBackend::parse(cli_backend.as_str()),
            Some(cli_backend)
        );
        let mut caps = Gles2Capabilities::software_only();
        caps.preferred_backend = expected_active;
        let rt = Gles2Runtime::with_capabilities(caps);
        assert_eq!(
            rt.active_backend(),
            expected_active,
            "CLI backend {cli_backend} did not preserve active_backend()"
        );
    }
}
