//! Wave 3 Flagship Wire-to-Glass Certification Suite (`WF-19..WF-22`):
//! - `WF-19`: 16-Channel Simultaneous Split-Screen Two-Layer Mixer (0 paging, all 19 strips +
//!   TouchDown->TouchMove->TouchUp fader drag) & Dual-Pane Home (`wf19-mixer-split.png`, `wf19-home-dual.png`).
//! - `WF-20`: WSOLA + Phase Vocoder Time-Stretch + ScratchScrubber + All 7 Flagship FX +
//!   Studio EQ 32-bin FFT / 64-pt Bode + Studio Comp GR + ADSR/LFO visualizers
//!   (`wf20-fx-eq-bode.png`, `wf20-fx-comp-gr.png`, `wf20-adsr-lfo.png`, `wf20-stretch-fx.wav`).
//! - `WF-21`: Live Sequencer + P-Locks + Motion Curves + TrigConditions + Euclidean +
//!   Song Arranger RT + 4-Voice Chords (`wf21-seq-motion.png`, `wf21-seq-arranger.wav`).
//! - `WF-22`: FLAC/AIFF/WAV + Kaiser Resampler + LiveSampler Overdub + Persistent `MemoryBudget` +
//!   `FrameDiff` 0-Damage Idle Skip + TouchStrip + Browser/SoftwareKeyboard
//!   (`wf22-touchstrip.png`, `wf22-browser-kb.png`).

use std::f32::consts::TAU;
use std::path::Path;

use sp16_audio::{
    decode_audio_bytes, encode_extended_80, encode_wav_stereo_bytes, flac_crc16, flac_crc8,
    AudioEngine, LiveSampler, LiveSamplerSource, RtCommand, SampleBuffer, SampleFormat,
    WavBitDepth,
};
use sp16_core::{
    BudgetPool, FxSlotId, FxSlotTarget as CoreFxSlotTarget, MemoryBudget, PatternId, RackId,
    RackLayer, ScreenId, StepIdx, TouchPoint, TrackId, RACK_COUNT,
};
use sp16_dsp::{
    peak_abs, scrub_f32, FxParams, FxProcessor, MasterLimiterFx, PvocStretcher, ScratchScrubber,
    StockFxKind, StudioFxKind, TempoDivision, WsolaStretcher, BLOCK_FRAMES, SAMPLE_RATE_F32,
    SAMPLE_RATE_HZ,
};
use sp16_model::{
    AppModel, BrowserEntry, Command, FxDescriptorId, FxSlotTarget as ModelFxSlotTarget, StepData,
    TouchStripMode, TrigCondition,
};
use sp16_render::FrameDiff;
use sp16_seq::{
    euclidean_mask, ArrangerRtSection, ChordType, PatternData, ScaleEngine, ScaleKind, StepEvent,
    TrigCondition as SeqTrigCondition,
};
use sp16_ui::{
    update_ui, view_ui, DragKind, HomeViewMode, KeyboardTarget, MixerViewMode, SeqSubmode,
    TelemetrySnapshot, UiMsg, UiState,
};

use crate::m1::{
    append_block_main_stereo, check_block_output_clean, is_strictly_clean_f32, make_sine_sample,
    plan_contains_text, render_and_capture_png_checked, telemetry_from_rt, write_and_verify_wav,
    WavArtifactReport, WorkflowRecord,
};

pub const REQUIRED_W3_PNGS: [&str; 8] = [
    "wf19-mixer-split.png",
    "wf19-home-dual.png",
    "wf20-fx-eq-bode.png",
    "wf20-fx-comp-gr.png",
    "wf20-adsr-lfo.png",
    "wf21-seq-motion.png",
    "wf22-touchstrip.png",
    "wf22-browser-kb.png",
];

pub const REQUIRED_W3_WAVS: [&str; 2] = ["wf20-stretch-fx.wav", "wf21-seq-arranger.wav"];

#[derive(Clone, Debug)]
pub struct W3SuiteResult {
    pub workflows: Vec<WorkflowRecord>,
    pub wav_artifacts: Vec<WavArtifactReport>,
}

/// WF-19: 16-Channel Simultaneous Split-Screen Two-Layer Mixer (ZERO 8-ch paging) +
/// Live Touch Fader Drag (`TouchDown` -> `TouchMove` -> `TouchUp`) + Dual-Pane Home.
fn run_wf19(
    out_dir: &Path,
    captured: &mut Vec<(String, Vec<u8>)>,
) -> Result<WorkflowRecord, String> {
    let mut model = AppModel::new();
    let mut ui = UiState::default();
    let r1 = RackId::from_const(0);
    let t1 = TrackId::from_const(0);

    // Populate recognizable drum/synth rack & track names for rich studio visuals.
    let rack_names = [
        "DRUMS 909",
        "ACID 303",
        "SUB BASS",
        "CHORD PAD",
        "PERC LOOP",
        "VOX CHOPS",
        "MOD LEAD",
        "TAPE KEYS",
    ];
    for (idx, name) in rack_names.iter().enumerate() {
        let r = RackId::clamped(idx as u8);
        model.dispatch(Command::SetTrackSample {
            rack: r,
            track: TrackId::from_const(0),
            sample_id: Some(format!(
                "kits/{}.wav",
                name.to_ascii_lowercase().replace(' ', "_")
            )),
        });
    }
    let track_samples = [
        "kits/kick_909.wav",
        "kits/snare_808.wav",
        "kits/clap_cr78.wav",
        "kits/hat_closed.wav",
        "kits/hat_open.wav",
        "kits/rim_shot.wav",
        "kits/tom_low.wav",
        "kits/perc_conga.wav",
    ];
    for (idx, sp) in track_samples.iter().enumerate() {
        model.dispatch(Command::SetTrackSample {
            rack: r1,
            track: TrackId::clamped(idx as u8),
            sample_id: Some((*sp).to_owned()),
        });
    }
    model.dispatch(Command::TogglePlay);
    model.dispatch(Command::SetBpmX100(12_600));

    // Build lively realistic multi-rack VU telemetry across all 16 Racks + 16 Tracks + Master.
    let mut tel = TelemetrySnapshot::from_snapshot(&model.snapshot());
    for (r, vu) in tel.rack_vu.iter_mut().enumerate() {
        *vu = (32 + ((r * 19 + 11) % 62)) as u8;
    }
    for (t, vu) in tel.track_vu.iter_mut().enumerate() {
        *vu = (24 + ((t * 23 + 7) % 68)) as u8;
    }
    tel.master_vu = 78;
    tel.dsp_load_pct = 38;

    // 1. Open Mixer in flagship default `MixerViewMode::Split` (ALL 19 strips simultaneous, 0 paging!).
    let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Mixer));
    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::SetMixerViewMode(MixerViewMode::Split),
    );
    let split_plan = view_ui(&model.snapshot(), &tel, &ui);

    // Strictly verify ZERO 8-channel paging labels ("1-8", "9-16") and ALL 19 strips simultaneous!
    if plan_contains_text(&split_plan, "1-8") || plan_contains_text(&split_plan, "9-16") {
        return Err("WF-19: forbidden 8-channel paging text found on Split Mixer".to_owned());
    }
    for needle in [
        "SPLIT",
        "RACKS",
        "TRACKS",
        "ARM MUTE",
        "SND A: POST",
        "SND B: POST",
        "AFS",
        "CLR",
        "R1",
        "R16",
        "16",
        "SND A",
        "SND B",
        "MST",
    ] {
        if !plan_contains_text(&split_plan, needle) {
            return Err(format!(
                "WF-19: Split Mixer missing expected simultaneous strip/label '{needle}'"
            ));
        }
    }
    let rack_faders = split_plan
        .drag_targets
        .iter()
        .filter(|d| matches!(d.kind, DragKind::RackFader(_)))
        .count();
    let track_faders = split_plan
        .drag_targets
        .iter()
        .filter(|d| matches!(d.kind, DragKind::TrackFader { .. }))
        .count();
    let bus_faders = split_plan
        .drag_targets
        .iter()
        .filter(|d| matches!(d.kind, DragKind::GlobalBusFader(_)))
        .count();
    if rack_faders != 16 || track_faders != 16 || bus_faders != 3 {
        return Err(format!(
            "WF-19: expected 16+16+3 simultaneous mixer faders, got {rack_faders}+{track_faders}+{bus_faders}"
        ));
    }

    // Exercise continuous fader drag (`TouchDown` -> `TouchMove` -> `TouchUp`) on Track 1 fader!
    let fader_drag = split_plan
        .drag_targets
        .iter()
        .find(|d| {
            d.kind
                == DragKind::TrackFader {
                    rack: r1,
                    track: t1,
                }
        })
        .copied()
        .ok_or_else(|| "WF-19: missing DragKind::TrackFader(R01, T01) on Split Mixer".to_owned())?;
    let vol_before = model.track(r1, t1).volume;
    let cx = (fader_drag.rect.x + (fader_drag.rect.w as i16) / 2) as u16;
    let y_start = (fader_drag.rect.y + 8) as u16;
    let y_end = (fader_drag.rect.bottom() as i16 - 8) as u16;
    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::TouchDown(TouchPoint::new_clamped(cx, y_start)),
    );
    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::TouchMove(TouchPoint::new_clamped(cx, y_end)),
    );
    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::TouchUp(TouchPoint::new_clamped(cx, y_end)),
    );
    let vol_after = model.track(r1, t1).volume;
    if (vol_after - vol_before).abs() < 0.05 {
        return Err(format!(
            "WF-19: continuous TrackFader drag did not adjust track volume (before={vol_before}, after={vol_after})"
        ));
    }

    // Also verify dedicated GlobalBusFader(Master) drag updates `master_vol` directly (0 knob[0] bleed)!
    let mst_drag = split_plan
        .drag_targets
        .iter()
        .find(|d| d.kind == DragKind::GlobalBusFader(sp16_ui::GlobalBusId::Master))
        .copied()
        .ok_or_else(|| {
            "WF-19: missing DragKind::GlobalBusFader(Master) on Split Mixer".to_owned()
        })?;
    let mst_before = model.master_vol();
    let knob0_before = model.knobs()[0].value;
    let mcx = (mst_drag.rect.x + (mst_drag.rect.w as i16) / 2) as u16;
    let my0 = (mst_drag.rect.y + 16) as u16;
    let my1 = (mst_drag.rect.y + (mst_drag.rect.h as i16) / 3) as u16;
    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::TouchDown(TouchPoint::new_clamped(mcx, my0)),
    );
    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::TouchMove(TouchPoint::new_clamped(mcx, my1)),
    );
    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::TouchUp(TouchPoint::new_clamped(mcx, my1)),
    );
    let mst_after = model.master_vol();
    if mst_after == mst_before || model.snapshot().master_vol != mst_after {
        return Err(format!(
            "WF-19: GlobalBusFader(Master) drag did not update master_vol (before={mst_before}, after={mst_after})"
        ));
    }
    if model.knobs()[0].value != knob0_before {
        return Err("WF-19: GlobalBusFader(Master) drag unexpectedly mutated knobs[0]".to_owned());
    }

    let post_drag_plan = view_ui(&model.snapshot(), &tel, &ui);
    let split_colors = render_and_capture_png_checked(
        &post_drag_plan,
        out_dir,
        "wf19-mixer-split.png",
        true,
        captured,
    )?;

    // 2. Capture flagship Dual-Pane Home (`HomeViewMode::DualSplit`) with live VUs & active steps.
    let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Home));
    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::SetHomeViewMode(HomeViewMode::DualSplit),
    );
    let home_plan = view_ui(&model.snapshot(), &tel, &ui);
    let home_colors =
        render_and_capture_png_checked(&home_plan, out_dir, "wf19-home-dual.png", true, captured)?;

    Ok(WorkflowRecord {
        id: "WF-19",
        milestone: "W3",
        name: "16-Ch Simultaneous Split-Screen Two-Layer Mixer & Dual-Pane Home",
        pngs: vec![
            "wf19-mixer-split.png".to_owned(),
            "wf19-home-dual.png".to_owned(),
        ],
        wavs: Vec::new(),
        summary: format!(
            "All 19 simultaneous mixer strips verified (0 paging), fader drag vol {vol_before:.2}->{vol_after:.2}; PNG colors split={split_colors}/home={home_colors}"
        ),
    })
}

/// WF-20: WSOLA + Phase Vocoder Time-Stretch + ScratchScrubber + All 7 Flagship FX +
/// Studio EQ 32-bin FFT / 64-pt Bode + Studio Comp GR + ADSR/LFO Visualizers.
fn run_wf20(
    out_dir: &Path,
    captured: &mut Vec<(String, Vec<u8>)>,
    wavs: &mut Vec<WavArtifactReport>,
) -> Result<WorkflowRecord, String> {
    let mut model = AppModel::new();
    let mut ui = UiState::default();
    let mut engine = AudioEngine::new();
    let r1 = RackId::from_const(0);
    let t1 = TrackId::from_const(0);

    // Rich harmonic source for stretch & visualizer audio.
    let mut harmonic = Vec::with_capacity(8_192);
    for i in 0..8_192usize {
        let t = (i as f32) / SAMPLE_RATE_F32;
        let s = 0.35 * (TAU * 220.0 * t).sin()
            + 0.22 * (TAU * 660.0 * t).sin()
            + 0.16 * (TAU * 1_760.0 * t).sin();
        harmonic.push(s);
    }

    // 1. Run WSOLA + PVoc + ScratchScrubber + MasterLimiter and capture stereo WAV!
    let mut wsola = WsolaStretcher::new();
    wsola.set_time_stretch(1.4);
    wsola.trigger(0, harmonic.len(), true);

    let mut pvoc = PvocStretcher::new();
    pvoc.set_time_stretch(0.8);
    pvoc.set_pitch_semitones(5.0);
    pvoc.trigger(0, harmonic.len(), true);

    let mut scratch = ScratchScrubber::new_44k1();
    scratch.set_region(0, harmonic.len(), true);
    scratch.touch_down(0.2);

    let mut limiter = MasterLimiterFx::new_44k1();
    limiter.set_ceiling_db(-1.0);
    limiter.set_input_gain_db(2.5);

    let mut stretch_audio = Vec::with_capacity(144 * BLOCK_FRAMES * 2);
    for blk in 0..144usize {
        let mut l = [0.0f32; BLOCK_FRAMES];
        let mut r = [0.0f32; BLOCK_FRAMES];
        if blk < 48 {
            let _ = wsola.process_block(&harmonic, &harmonic, &mut l, &mut r);
        } else if blk < 96 {
            let _ = pvoc.process_block(&harmonic, &harmonic, &mut l, &mut r);
        } else {
            let norm = 0.2 + ((blk - 96) as f32) * 0.014;
            scratch.touch_move(norm, BLOCK_FRAMES as f32);
            scratch.process_block(&harmonic, &harmonic, &mut l, &mut r);
        }
        limiter.process_block(&mut l, &mut r);
        for i in 0..BLOCK_FRAMES {
            if !is_strictly_clean_f32(l[i]) || !is_strictly_clean_f32(r[i]) {
                return Err(format!(
                    "WF-20: non-finite sample in stretch/FX block {blk}"
                ));
            }
            let env = if blk == 0 {
                (i as f32) / (BLOCK_FRAMES as f32)
            } else if blk == 143 {
                ((BLOCK_FRAMES - 1 - i) as f32) / (BLOCK_FRAMES as f32)
            } else {
                1.0
            };
            stretch_audio.push(scrub_f32((l[i] * env).clamp(-1.0, 1.0)));
            stretch_audio.push(scrub_f32((r[i] * env).clamp(-1.0, 1.0)));
        }
    }
    let wav_rep = write_and_verify_wav(out_dir, "wf20-stretch-fx.wav", &stretch_audio, 0.05)?;

    // 2. Wire all 7 Flagship FX + StudioEq + StudioComp in AudioEngine and generate live FFT/GR telemetry!
    engine
        .load_track_sample_mono(r1, t1, &harmonic)
        .map_err(|e| format!("WF-20: load sample: {e:?}"))?;
    engine
        .assign_studio_fx(
            CoreFxSlotTarget::Track {
                rack: r1,
                track: t1,
                slot: FxSlotId::from_const(0),
            },
            StudioFxKind::Eq,
        )
        .map_err(|e| format!("WF-20: assign StudioEq: {e:?}"))?;
    engine
        .assign_studio_fx(
            CoreFxSlotTarget::Track {
                rack: r1,
                track: t1,
                slot: FxSlotId::from_const(1),
            },
            StudioFxKind::Compressor,
        )
        .map_err(|e| format!("WF-20: assign StudioComp: {e:?}"))?;
    let comp_target = CoreFxSlotTarget::Track {
        rack: r1,
        track: t1,
        slot: FxSlotId::from_const(1),
    };
    let _ = engine.set_fx_params(comp_target, FxParams([0.10, 0.90, 0.02, 0.10, 0.0, 1.0]));
    engine.apply_command(RtCommand::SetFocusedFxTarget(comp_target));

    for (idx, kind) in [
        StockFxKind::Flanger,
        StockFxKind::Phaser,
        StockFxKind::VintagePitch,
        StockFxKind::AutoFilter,
        StockFxKind::MasterLimiter,
        StockFxKind::BeatRepeat,
        StockFxKind::Utility,
    ]
    .into_iter()
    .enumerate()
    {
        let trk = TrackId::clamped((idx + 1) as u8);
        let fx_tgt = CoreFxSlotTarget::Track {
            rack: r1,
            track: trk,
            slot: FxSlotId::from_const(0),
        };
        engine
            .assign_fx(fx_tgt, kind)
            .map_err(|e| format!("WF-20: assign flagship {kind:?}: {e:?}"))?;
        let _ = engine.set_fx_tempo_sync(fx_tgt, true, TempoDivision::Eighth);
        engine
            .load_track_sample_mono(r1, trk, &harmonic)
            .map_err(|e| format!("WF-20: load flagship track {trk:?}: {e:?}"))?;
        engine.apply_command(RtCommand::TriggerTrack {
            rack: r1,
            track: trk,
            velocity: 127,
            pitch_semitones: 0,
            sample_offset: 0,
        });
    }

    engine.apply_command(RtCommand::TriggerTrack {
        rack: r1,
        track: t1,
        velocity: 127,
        pitch_semitones: 0,
        sample_offset: 0,
    });
    let mut processed_peak = 0.0f32;
    for blk in 0..40usize {
        let out = engine.process_block_with_elapsed_us(320.0);
        check_block_output_clean(out, &format!("WF-20 engine block {blk}"))?;
        let peak = peak_abs(&out.main_l).max(peak_abs(&out.main_r));
        if peak > processed_peak {
            processed_peak = peak;
        }
    }
    if processed_peak <= 0.01 {
        return Err(format!(
            "WF-20: flagship FX engine render was silent (peak={processed_peak:.5})"
        ));
    }

    // 3. Mirror StudioEq (FX1) + StudioComp (FX2) into AppModel and capture all 3 crisp PNGs!
    model.dispatch(Command::SetTrackSample {
        rack: r1,
        track: t1,
        sample_id: Some("synths/prophet_lead.wav".to_owned()),
    });
    model.dispatch(Command::AssignFxSlot {
        target: ModelFxSlotTarget::Track {
            rack: r1,
            track: t1,
            slot: 0,
        },
        descriptor: FxDescriptorId::STUDIO_EQ,
    });
    model.dispatch(Command::AssignFxSlot {
        target: ModelFxSlotTarget::Track {
            rack: r1,
            track: t1,
            slot: 1,
        },
        descriptor: FxDescriptorId::STUDIO_COMP,
    });
    model.dispatch(Command::SetFxSlotParam {
        target: ModelFxSlotTarget::Track {
            rack: r1,
            track: t1,
            slot: 0,
        },
        param_idx: 0,
        value: 0.72,
    });
    model.dispatch(Command::SetFxSlotParam {
        target: ModelFxSlotTarget::Track {
            rack: r1,
            track: t1,
            slot: 0,
        },
        param_idx: 3,
        value: 0.25,
    });
    model.dispatch(Command::SetFxSlotParam {
        target: ModelFxSlotTarget::Track {
            rack: r1,
            track: t1,
            slot: 0,
        },
        param_idx: 5,
        value: 0.78,
    });

    let live_tel = telemetry_from_rt(engine.last_telemetry());
    if live_tel.fx_visual.gain_reduction_db <= 0.05
        || live_tel.fx_visual.input_level <= 0.0
        || live_tel.fx_visual.output_level <= 0.0
    {
        return Err(format!(
            "WF-20: real compressor telemetry missing (gr={:.3}dB in={:.3} out={:.3})",
            live_tel.fx_visual.gain_reduction_db,
            live_tel.fx_visual.input_level,
            live_tel.fx_visual.output_level
        ));
    }

    let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::TrackView));
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectTrackFxSlot(0));
    let eq_plan = view_ui(&model.snapshot(), &live_tel, &ui);
    let eq_colors =
        render_and_capture_png_checked(&eq_plan, out_dir, "wf20-fx-eq-bode.png", true, captured)?;

    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectTrackFxSlot(1));
    let comp_plan = view_ui(&model.snapshot(), &live_tel, &ui);
    let comp_colors =
        render_and_capture_png_checked(&comp_plan, out_dir, "wf20-fx-comp-gr.png", true, captured)?;

    // Switch to ADSR node (`RackLayer::Synth`) and capture interactive ADSR envelope visual!
    model.dispatch(Command::SetRackLayer(RackLayer::Synth));
    let adsr_plan = view_ui(&model.snapshot(), &live_tel, &ui);
    let adsr_colors =
        render_and_capture_png_checked(&adsr_plan, out_dir, "wf20-adsr-lfo.png", true, captured)?;

    let summary = format!(
        "WSOLA+PVoc+Scratch+7 Flagship FX WAV rms={:.3} peak={:.3}; EQ Bode ({eq_colors}c), Comp GR ({comp_colors}c), ADSR/LFO ({adsr_colors}c)",
        wav_rep.stats.rms, wav_rep.stats.peak_abs
    );
    wavs.push(wav_rep);

    Ok(WorkflowRecord {
        id: "WF-20",
        milestone: "W3",
        name: "WSOLA/PVoc Stretch, ScratchScrubber & Flagship DSP Visualizers",
        pngs: vec![
            "wf20-fx-eq-bode.png".to_owned(),
            "wf20-fx-comp-gr.png".to_owned(),
            "wf20-adsr-lfo.png".to_owned(),
        ],
        wavs: vec!["wf20-stretch-fx.wav".to_owned()],
        summary,
    })
}

/// WF-21: Live Sequencer + P-Locks + Motion Curves + TrigConditions + Euclidean +
/// Song Arranger RT + 4-Voice Chords.
fn run_wf21(
    out_dir: &Path,
    captured: &mut Vec<(String, Vec<u8>)>,
    wavs: &mut Vec<WavArtifactReport>,
) -> Result<WorkflowRecord, String> {
    let mut model = AppModel::new();
    let mut ui = UiState::default();
    let mut engine = AudioEngine::new();
    let r1 = RackId::from_const(0);
    let t1 = TrackId::from_const(0);

    // 1. Euclidean rhythm (5 hits in 16 steps) + ScaleEngine 4-voice Seventh chord voicing +
    //    ArrangerRtState 2-section progression -> real AudioEngine render!
    let euclid = euclidean_mask(16, 5, 0);
    if euclid.count_ones() != 5 {
        return Err(format!(
            "WF-21: euclidean_mask(16, 5, 0) produced {} hits",
            euclid.count_ones()
        ));
    }

    let mut scale_eng = ScaleEngine::new();
    scale_eng.set_scale(ScaleKind::NaturalMinor);
    scale_eng.set_root(0);
    scale_eng.set_chord(ChordType::Seventh);
    let chord = scale_eng.pad_chord_voicing(0);
    if chord.len != 4 {
        return Err(format!(
            "WF-21: expected 4-voice Seventh chord, got {}",
            chord.len
        ));
    }

    // Build rich PatternData with Euclidean steps, P-Locks, and Motion lane curve!
    let mut pat0 = PatternData::new();
    pat0.set_length_steps(16);
    for step_idx in 0..16u8 {
        if ((euclid >> step_idx) & 1) != 0 {
            let mut ev = StepEvent::trigger(115);
            ev.set_pitch_semitones(if step_idx % 4 == 0 { 0 } else { 7 });
            let _ = ev.set_plock(0, 0.35 + (step_idx as f32) * 0.03);
            pat0.steps[usize::from(step_idx)] = ev;
        }
        let motion_val = ((step_idx as f32 / 15.0) * 200.0 + 30.0).round() as u8;
        let _ = pat0.set_motion(0, StepIdx::clamped(step_idx), motion_val);
    }

    // Distinct section-1 pattern so arranger transitions are audible in the rendered WAV.
    let mut pat1 = PatternData::new();
    pat1.set_length_steps(16);
    for step_idx in 0..16u8 {
        if step_idx % 4 == 0 {
            let mut ev = StepEvent::trigger(122);
            ev.set_pitch_semitones(12);
            let _ = ev.set_plock(0, 0.80);
            pat1.steps[usize::from(step_idx)] = ev;
        }
    }

    let active_steps: Vec<u8> = (0..16u8).filter(|&s| ((euclid >> s) & 1) != 0).collect();
    if active_steps.len() < 2 {
        return Err("WF-21: expected at least 2 Euclidean active steps".to_owned());
    }
    let cond_step_a = active_steps[0];
    let cond_step_b = *active_steps
        .last()
        .ok_or_else(|| "WF-21: missing conditional step".to_owned())?;

    let kick = make_sine_sample(140.0, 3_072, 0.65, 24);
    engine
        .load_track_sample_mono(r1, t1, &kick)
        .map_err(|e| format!("WF-21: load kick: {e:?}"))?;
    engine.set_pattern_data_for(r1, t1, PatternId::from_const(0), pat0);
    engine.set_pattern_data_for(r1, t1, PatternId::from_const(1), pat1);

    // Drive trig conditions through AudioEngine's own RtCommand queue.
    for (step, condition) in [
        (cond_step_a, SeqTrigCondition::Ratio(1, 2)),
        (cond_step_b, SeqTrigCondition::Ratio(2, 2)),
    ] {
        let mut ev = engine.pattern_data(r1, t1).steps[usize::from(step)];
        ev.set_condition(condition);
        engine.apply_command(RtCommand::SetStepEvent {
            rack: r1,
            track: t1,
            step: StepIdx::clamped(step),
            event: ev,
        });
    }
    if engine.pattern_data(r1, t1).steps[usize::from(cond_step_a)].condition
        != (SeqTrigCondition::Ratio(1, 2))
        || engine.pattern_data(r1, t1).steps[usize::from(cond_step_b)].condition
            != (SeqTrigCondition::Ratio(2, 2))
    {
        return Err("WF-21: RtCommand::SetStepEvent did not apply TrigCondition::Ratio".to_owned());
    }

    // Real AudioEngine Song Arranger RT progression (section 0 -> section 1 -> loop):
    // section 0 = 2 bars P0 @ 240 BPM, section 1 = 1 bar P1 @ 280 BPM.
    let mut pats0 = [0u8; RACK_COUNT];
    pats0[0] = 0;
    let mut pats1 = [0u8; RACK_COUNT];
    pats1[0] = 1;
    let sections = [
        ArrangerRtSection::with_config(2, 1, 0x0001, pats0, Some(24_000)),
        ArrangerRtSection::with_config(1, 1, 0x0001, pats1, Some(28_000)),
    ];
    engine.sync_arranger_sections(&sections);
    engine.apply_command(RtCommand::SetArrangerLoop(true));
    engine.apply_command(RtCommand::StartSongFromSection(0));

    // Also fire all 4 chord voices onto track 0 for harmonic fullness.
    let mut seq_audio = Vec::with_capacity(2_200 * BLOCK_FRAMES * 2);
    let mut section_peak = [0.0f32; 2];
    let mut saw_section = [false; 2];
    for blk in 0..2_200usize {
        if blk == 0 {
            for &midi_note in &chord.midi_notes[..usize::from(chord.len)] {
                let pitch = (i16::from(midi_note) - 60).clamp(-24, 24) as i8;
                let _ = engine.push_command(RtCommand::TriggerTrack {
                    rack: r1,
                    track: t1,
                    velocity: 92,
                    pitch_semitones: pitch,
                    sample_offset: 0,
                });
            }
        }
        let out = engine.process_block_with_elapsed_us(320.0);
        check_block_output_clean(out, &format!("WF-21 block {blk}"))?;
        let peak = peak_abs(&out.main_l).max(peak_abs(&out.main_r));
        append_block_main_stereo(out, &mut seq_audio);
        if let Some(sec) = engine.last_telemetry().arranger_section {
            let idx = usize::from(sec);
            if idx < 2 {
                saw_section[idx] = true;
                if peak > section_peak[idx] {
                    section_peak[idx] = peak;
                }
            }
        }
    }
    if !saw_section[0] || !saw_section[1] {
        return Err(format!(
            "WF-21: AudioEngine arranger did not traverse sections 0->1 (saw={saw_section:?})"
        ));
    }
    if section_peak[0] <= 0.01 || section_peak[1] <= 0.01 {
        return Err(format!(
            "WF-21: arranger sections rendered silent audio (peaks={section_peak:?})"
        ));
    }
    let wav_rep = write_and_verify_wav(out_dir, "wf21-seq-arranger.wav", &seq_audio, 0.05)?;

    // 2. Mirror Euclidean steps + P-Locks + Motion Curve into AppModel and capture Sequencer Motion view!
    model.dispatch(Command::SetMotionLaneEnabled {
        rack: r1,
        track: t1,
        pattern: 0,
        lane: 0,
        enabled: true,
    });
    for step_idx in 0..16usize {
        if ((euclid >> step_idx) & 1) != 0 {
            let mut sd = StepData::trigger(115);
            sd.p_locks[0] = Some(0.35 + (step_idx as f32) * 0.03);
            sd.condition = if step_idx == 12 {
                TrigCondition::Ratio { num: 2, den: 2 }
            } else {
                TrigCondition::Always
            };
            model.dispatch(Command::SetStepData {
                rack: r1,
                track: t1,
                pattern: 0,
                step: step_idx as u8,
                data: sd,
            });
        }
        let mval = ((step_idx as f32 / 15.0) * 200.0 + 30.0).round() as u8;
        model.dispatch(Command::SetMotionLaneStep {
            rack: r1,
            track: t1,
            pattern: 0,
            lane: 0,
            step: step_idx as u8,
            value: mval,
        });
    }
    model.dispatch(Command::TogglePlay);
    let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Sequencer));
    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::SetSeqSubmode(SeqSubmode::Motion),
    );
    let live_tel = telemetry_from_rt(engine.last_telemetry());
    let seq_plan = view_ui(&model.snapshot(), &live_tel, &ui);
    let colors =
        render_and_capture_png_checked(&seq_plan, out_dir, "wf21-seq-motion.png", true, captured)?;

    let summary = format!(
        "Euclidean(5/16) + 4-voice Seventh chord + P-Locks + Motion Curve + ArrangerRT sec 0->1; WAV rms={:.3}, PNG colors={colors}",
        wav_rep.stats.rms
    );
    wavs.push(wav_rep);

    Ok(WorkflowRecord {
        id: "WF-21",
        milestone: "W3",
        name: "Live Sequencer P-Locks, Motion Curves, Euclidean & Song Arranger RT",
        pngs: vec!["wf21-seq-motion.png".to_owned()],
        wavs: vec!["wf21-seq-arranger.wav".to_owned()],
        summary,
    })
}

/// WF-22: FLAC/AIFF/WAV + Kaiser Resampler + LiveSampler Overdub + Persistent `MemoryBudget` +
/// `FrameDiff` 0-Damage Idle Skip + TouchStrip + Browser/SoftwareKeyboard.
fn run_wf22(
    out_dir: &Path,
    captured: &mut Vec<(String, Vec<u8>)>,
) -> Result<WorkflowRecord, String> {
    // 1. Decode real WAV + AIFF (48kHz -> 44.1kHz Kaiser sinc) + FLAC (CRC-8/CRC-16)!
    let mono_f32 = make_sine_sample(440.0, 512, 0.60, 16);
    let wav_bytes =
        encode_wav_stereo_bytes(&mono_f32, &mono_f32, SAMPLE_RATE_HZ, WavBitDepth::Pcm16);
    let dec_wav =
        decode_audio_bytes(&wav_bytes).map_err(|e| format!("WF-22: WAV decode: {e:?}"))?;
    if dec_wav.format != SampleFormat::Wav || dec_wav.frame_count() != 512 {
        return Err("WF-22: WAV decode mismatch".to_owned());
    }

    // Minimal valid 48 kHz AIFF (big-endian PCM16 stereo)
    let mut aiff = Vec::new();
    let pcm_bytes = 256usize * 4;
    let ssnd_size = 8 + pcm_bytes;
    let form_size = 4 + (8 + 18) + (8 + ssnd_size);
    aiff.extend_from_slice(b"FORM");
    aiff.extend_from_slice(&(form_size as u32).to_be_bytes());
    aiff.extend_from_slice(b"AIFF");
    aiff.extend_from_slice(b"COMM");
    aiff.extend_from_slice(&18u32.to_be_bytes());
    aiff.extend_from_slice(&2u16.to_be_bytes());
    aiff.extend_from_slice(&256u32.to_be_bytes());
    aiff.extend_from_slice(&16u16.to_be_bytes());
    aiff.extend_from_slice(&encode_extended_80(48_000.0));
    aiff.extend_from_slice(b"SSND");
    aiff.extend_from_slice(&(ssnd_size as u32).to_be_bytes());
    aiff.extend_from_slice(&[0u8; 8]);
    for &s in &mono_f32[..256] {
        let v = (s * 32767.0).round() as i16;
        aiff.extend_from_slice(&v.to_be_bytes());
        aiff.extend_from_slice(&v.to_be_bytes());
    }
    let dec_aiff =
        decode_audio_bytes(&aiff).map_err(|e| format!("WF-22: AIFF 48kHz decode: {e:?}"))?;
    if dec_aiff.format != SampleFormat::Aiff || dec_aiff.sample_rate != SAMPLE_RATE_HZ {
        return Err("WF-22: AIFF 48kHz->44.1kHz Kaiser resample mismatch".to_owned());
    }

    // Minimal valid FLAC stream (64 mono 16-bit samples, VERBATIM subframe, real CRC-8/CRC-16)
    let mut flac = Vec::new();
    flac.extend_from_slice(b"fLaC");
    flac.push(0x80);
    flac.extend_from_slice(&[0, 0, 34]);
    flac.extend_from_slice(&64u16.to_be_bytes());
    flac.extend_from_slice(&64u16.to_be_bytes());
    flac.extend_from_slice(&[0u8; 6]);
    let packed: u64 = (44_100u64 << 44) | (15u64 << 36) | 64u64;
    flac.extend_from_slice(&packed.to_be_bytes());
    flac.extend_from_slice(&[0u8; 16]);
    let fstart = flac.len();
    flac.extend_from_slice(&[0xFF, 0xF8, 0x69, 0x08, 0x00, 63]);
    flac.push(flac_crc8(&flac[fstart..]));
    flac.push(0x02);
    for &s in &mono_f32[..64] {
        let v = (s * 24000.0).round() as i16;
        flac.extend_from_slice(&v.to_be_bytes());
    }
    let crc16 = flac_crc16(&flac[fstart..]);
    flac.extend_from_slice(&crc16.to_be_bytes());
    let dec_flac = decode_audio_bytes(&flac).map_err(|e| format!("WF-22: FLAC decode: {e:?}"))?;
    if dec_flac.format != SampleFormat::Flac || dec_flac.frame_count() != 64 {
        return Err("WF-22: FLAC decode mismatch".to_owned());
    }

    // 2. LiveSampler overdub + Persistent MemoryBudget guard retention & release on Drop!
    let mut ls = LiveSampler::with_capacities(4_096, 2_048);
    ls.set_source(LiveSamplerSource::LineIn);
    ls.start_recording_now(Some(1_024));
    let sig = [0.35f32; BLOCK_FRAMES];
    let z = [0.0f32; BLOCK_FRAMES];
    for _ in 0..16 {
        ls.process_block(&sig, &sig, &z, &z, false);
    }
    if !ls.start_overdub() {
        return Err("WF-22: LiveSampler start_overdub failed".to_owned());
    }
    ls.process_block(&sig, &sig, &z, &z, false);
    ls.stop();
    let captured_buf = ls
        .extract_sample_buffer()
        .ok_or_else(|| "WF-22: LiveSampler extract_sample_buffer returned None".to_owned())?;
    if peak_abs(captured_buf.left()) <= 0.30 {
        return Err("WF-22: LiveSampler overdub buffer energy too low".to_owned());
    }

    let budget = std::sync::Arc::new(MemoryBudget::new());
    {
        let expected_len = captured_buf.len();
        let held = SampleBuffer::from_stereo(captured_buf.left(), captured_buf.right())
            .try_with_arc_budget(std::sync::Arc::clone(&budget))
            .map_err(|e| format!("WF-22: persistent SampleBuffer budget reserve failed: {e:?}"))?;
        if budget.used(BudgetPool::SamplePool) == 0 || held.len() != expected_len {
            return Err("WF-22: persistent SampleBuffer did not charge MemoryBudget".to_owned());
        }
    }
    if budget.used(BudgetPool::SamplePool) != 0 {
        return Err(
            "WF-22: dropping persistent SampleBuffer did not release MemoryBudget".to_owned(),
        );
    }

    // 3. TouchStrip Performance view (`wf22-touchstrip.png`) + `FrameDiff` 0-Damage Idle Skip!
    let mut model = AppModel::new();
    let mut ui = UiState::default();
    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::SetHomeViewMode(HomeViewMode::PerfStrip),
    );
    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::SetTouchStripMode(TouchStripMode::User1),
    );
    let _ = update_ui(&mut model, &mut ui, UiMsg::SetTouchStripPosition(0.68));
    let _ = update_ui(&mut model, &mut ui, UiMsg::ToggleTouchStripHold);

    let tel = TelemetrySnapshot::from_snapshot(&model.snapshot());
    let strip_plan = view_ui(&model.snapshot(), &tel, &ui);
    let mut diff = FrameDiff::new();
    let first_damage = diff.diff_render_plan(&strip_plan);
    if first_damage.is_empty() {
        return Err("WF-22: FrameDiff first frame produced 0 damage rects".to_owned());
    }
    let idle_damage = diff.diff_render_plan(&strip_plan);
    if !idle_damage.is_empty() {
        return Err(format!(
            "WF-22: FrameDiff identical idle frame produced {} spurious damage rects (expected 0)",
            idle_damage.rects().len()
        ));
    }
    let strip_colors = render_and_capture_png_checked(
        &strip_plan,
        out_dir,
        "wf22-touchstrip.png",
        true,
        captured,
    )?;

    // 4. SampleBrowser + On-Screen Touch SoftwareKeyboard search overlay (`wf22-browser-kb.png`)!
    model.dispatch(Command::SetBrowserEntries(vec![
        BrowserEntry::sample("kits/kick_909.wav", "KICK_909.WAV", 420, SAMPLE_RATE_HZ, 2),
        BrowserEntry::sample("kits/kick_sub.wav", "KICK_SUB.WAV", 610, SAMPLE_RATE_HZ, 1),
        BrowserEntry::sample(
            "kits/snare_808.wav",
            "SNARE_808.WAV",
            310,
            SAMPLE_RATE_HZ,
            2,
        ),
    ]));
    let _ = update_ui(&mut model, &mut ui, UiMsg::OpenSampleBrowser);
    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::OpenKeyboard(KeyboardTarget::BrowserSearch),
    );
    for ch in "kick".chars() {
        let _ = update_ui(&mut model, &mut ui, UiMsg::KeyboardChar(ch));
    }
    let kb_plan = view_ui(&model.snapshot(), &tel, &ui);
    if !plan_contains_text(&kb_plan, "SEARCH SAMPLES") || !plan_contains_text(&kb_plan, "kick_") {
        return Err(
            "WF-22: SoftwareKeyboard overlay missing SEARCH SAMPLES or typed buffer".to_owned(),
        );
    }
    let kb_colors =
        render_and_capture_png_checked(&kb_plan, out_dir, "wf22-browser-kb.png", true, captured)?;

    Ok(WorkflowRecord {
        id: "WF-22",
        milestone: "W3",
        name: "WAV/AIFF/FLAC + LiveSampler + MemoryBudget + FrameDiff 0-Damage + TouchStrip & Keyboard",
        pngs: vec![
            "wf22-touchstrip.png".to_owned(),
            "wf22-browser-kb.png".to_owned(),
        ],
        wavs: Vec::new(),
        summary: format!(
            "WAV/AIFF(48k->44.1k Kaiser)/FLAC decoded; LiveSampler overdub + MemoryBudget reserve/drop=0; FrameDiff idle=0 rects; TouchStrip ({strip_colors}c) & SoftwareKeyboard ({kb_colors}c)"
        ),
    })
}

pub fn run_w3_workflows(
    out_dir: &Path,
    captured_pngs: &mut Vec<(String, Vec<u8>)>,
) -> Result<W3SuiteResult, String> {
    let mut workflows = Vec::with_capacity(4);
    let mut wav_artifacts = Vec::with_capacity(2);

    workflows.push(run_wf19(out_dir, captured_pngs)?);
    workflows.push(run_wf20(out_dir, captured_pngs, &mut wav_artifacts)?);
    workflows.push(run_wf21(out_dir, captured_pngs, &mut wav_artifacts)?);
    workflows.push(run_wf22(out_dir, captured_pngs)?);

    Ok(W3SuiteResult {
        workflows,
        wav_artifacts,
    })
}
