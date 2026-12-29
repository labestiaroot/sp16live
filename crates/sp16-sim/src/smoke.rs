use std::f32::consts::TAU;
use std::fs;
use std::path::{Path, PathBuf};

use sp16_audio::{run_dsp_neon_self_check, AudioIoSink, NullAudioSink, StreamRing};
use sp16_core::{
    crc16_x25, modifier, unswab32_rx, validate_gesture_rules, validate_no_home_timers, ControlId,
    GestureTrigger, InputRouter, PadMode, PanelRxFrame, PanelTxFrame, PowerKeyDebouncer,
    PowerKeyEvent, RackId, RawTouchSample, ScreenId, SurfaceAction, TouchCalError, TouchPoint,
    TrackId, GESTURE_RULES, MIN_CAL_DET, PANEL_CRC_LEN, PANEL_FRAME_LEN, PANEL_RX_HEADER,
    SPI_DIMMER_MAX, SPI_DIMMER_MIN, SPI_LED_RGB_MAX,
};
use sp16_model::{
    AppModel, Command, ExitRequest, PlatformConfig, TouchCalState, UtilityTab, WaveEditState,
    DEFAULT_BPM_X100, DEFAULT_HOME_KNOBS, KNOB_COUNT, MAX_WAVEFORM_PEAKS, TOUCH_CAL_TARGETS,
};
use sp16_render::{
    crc32_chunk, DamageTracker, HeadlessRenderer, RendererBackend, SoftwareRasterizer,
    MAX_DAMAGE_RECTS, PNG_SIGNATURE,
};
use sp16_ui::{
    update, view, DrawCmd, RectI16, RenderPlan, UiMsg, HEADER_H, MIN_FONT_PX, SCREEN_H, SCREEN_W,
};

use crate::m1::{
    run_m1_workflows, write_w2g_report_json, WavArtifactReport, WorkflowRecord, WorkflowScope,
    REQUIRED_M1_PNGS,
};
use crate::m2::{run_m2_workflows, REQUIRED_M2_PNGS};
use crate::m3::{run_m3_workflows, DEFAULT_SOAK_BLOCKS, REQUIRED_M3_PNGS};
use crate::w3::{run_w3_workflows, REQUIRED_W3_PNGS};
use crate::wav::{verify_wav_stereo_pcm16, write_wav_stereo_f32, WavStats, WAV_SAMPLE_RATE_HZ};

const SMOKE_AUDIO_FRAMES: usize = 22_050; // 0.5 s @ 44.1 kHz
const SMOKE_FADE_FRAMES: usize = 441; // 10 ms clickless crossfade ramp
const SMOKE_BLOCK_FRAMES: usize = 64;

pub const REQUIRED_SCREEN_PNGS: [&str; 10] = [
    "home.png",
    "track_view.png",
    "mixer.png",
    "fx_buses.png",
    "sequencer.png",
    "arranger.png",
    "sampling.png",
    "utility.png",
    "touch_cal.png",
    "power_sheet.png",
];

#[derive(Clone, Debug)]
pub struct SmokeReport {
    pub scope: WorkflowScope,
    pub out_dir: PathBuf,
    pub png_files: Vec<String>,
    pub wav_path: PathBuf,
    pub wav_stats: WavStats,
    pub wav_artifacts: Vec<WavArtifactReport>,
    pub config_path: Option<PathBuf>,
    pub bundle_path: Option<PathBuf>,
    pub prj_dir: Option<PathBuf>,
    pub soak_blocks: Option<usize>,
    pub rss_bytes: Option<u64>,
    pub report_json_path: PathBuf,
    pub workflows: Vec<WorkflowRecord>,
}

pub fn default_out_dir() -> PathBuf {
    std::env::temp_dir().join("sp16live-sim-m1")
}

#[derive(Clone, Debug)]
pub struct ParitySuiteReport {
    pub out_dir: PathBuf,
    pub png_files: Vec<String>,
    pub render_ms: f64,
}

fn render_parity_png(filename: &str, plan: &RenderPlan, out_dir: &Path) -> Result<String, String> {
    let mut tracker = DamageTracker::new();
    tracker.mark_full_screen();
    let mut rast = SoftwareRasterizer::new();
    rast.submit(plan, tracker.rects())
        .map_err(|err| format!("{filename}: SoftwareRasterizer failed: {err:?}"))?;
    let png = rast
        .to_png()
        .map_err(|err| format!("{filename}: PNG encode failed: {err:?}"))?;
    verify_png_bytes(&png, filename)?;
    fs::create_dir_all(out_dir)
        .map_err(|err| format!("{filename}: create out_dir failed: {err}"))?;
    let out_path = out_dir.join(filename);
    fs::write(&out_path, &png).map_err(|err| format!("{filename}: write failed: {err}"))?;
    let on_disk =
        fs::read(&out_path).map_err(|err| format!("{filename}: readback failed: {err}"))?;
    verify_png_bytes(&on_disk, filename)?;
    Ok(filename.to_owned())
}

fn sample_parity_telemetry(model: &AppModel) -> sp16_ui::TelemetrySnapshot {
    let snap = model.snapshot();
    let focused_rack = &snap.racks[snap.focus.focused_rack.index()];
    let mut tel = sp16_ui::TelemetrySnapshot::from_snapshot(&snap);
    for (i, v) in tel.rack_vu.iter_mut().enumerate() {
        if i < 6 {
            *v = (28 + ((i * 17 + 9) % 56)) as u8;
        } else {
            *v = 0;
        }
    }
    for (i, v) in tel.rack_vu_r.iter_mut().enumerate() {
        if i < 6 {
            *v = (22 + ((i * 13 + 5) % 52)) as u8;
        } else {
            *v = 0;
        }
    }
    for (i, v) in tel.track_vu.iter_mut().enumerate() {
        if focused_rack
            .tracks
            .get(i)
            .map(|t| t.sample_id.is_some())
            .unwrap_or(false)
        {
            *v = (24 + ((i * 19 + 7) % 64)) as u8;
        } else {
            *v = 0;
        }
    }
    for (i, v) in tel.track_vu_r.iter_mut().enumerate() {
        if focused_rack
            .tracks
            .get(i)
            .map(|t| t.sample_id.is_some())
            .unwrap_or(false)
        {
            *v = (18 + ((i * 11 + 3) % 58)) as u8;
        } else {
            *v = 0;
        }
    }
    tel.master_vu = 74;
    tel.master_vu_r = 69;
    tel.master_peak_hold = 82;
    tel.send_a_vu = 36;
    tel.send_a_vu_r = 31;
    tel.send_b_vu = 28;
    tel.send_b_vu_r = 24;
    tel.dsp_load_pct = 42;
    tel.thermal_c = 51.0;
    tel.ram_used_mib = 412;
    tel.ram_budget_mib = 832;
    tel.bar = 1;
    tel.beat = 4;
    tel.step = 4;
    tel.playhead_step = 6;
    for (i, s) in tel.eq_spectrum.iter_mut().enumerate() {
        let v = (i as f32 * 0.19).sin() * 0.35 + 0.45;
        *s = v.clamp(0.0, 1.0);
    }
    tel.fx_visual.input_level = 0.62;
    tel.fx_visual.output_level = 0.58;
    tel.fx_visual.gain_reduction_db = 3.5;
    tel.fx_visual.lfo_phase_01 = 0.37;
    tel
}

pub fn render_parity_suite(out_dir: &Path) -> Result<ParitySuiteReport, String> {
    use sp16_model::{
        Command, FxDescriptorId, FxSlotTarget as ModelFxSlotTarget, OutputRoute, PresetEntry,
        UtilityTab,
    };
    use sp16_ui::{
        update_ui, view_ui, BusesTab, HomeViewMode, KeyboardTarget, MixerViewMode, UiMsg, UiState,
    };
    use std::time::Instant;

    fs::create_dir_all(out_dir)
        .map_err(|err| format!("failed to create out_dir '{}': {err}", out_dir.display()))?;

    let started = Instant::now();
    let mut png_files: Vec<String> = Vec::new();

    let mut model = AppModel::new();
    let mut ui = UiState::default();
    let r1 = RackId::from_const(0);
    let t1 = TrackId::from_const(0);

    // Seed a realistic project state for representative renders.
    model.dispatch(Command::SetBpmX100(12_800));
    model.dispatch(Command::TogglePlay);
    // Rename the six active racks; R07..R16 stay default empty racks.
    let rack_names = ["KICK", "PERC", "BASS", "ACID", "PADS", "FX VOX"];
    for (idx, name) in rack_names.iter().enumerate() {
        let rack = RackId::clamped(idx as u8);
        model.dispatch(Command::SetRackName {
            rack,
            name: (*name).to_owned(),
        });
    }

    // R01 (KICK): load samples only on tracks 0..3 (3 tracks + 13 empty).
    let r1_tracks = [
        "kits/Kick Main.wav",
        "kits/Kick Rumble.wav",
        "kits/Sub Thump.wav",
    ];
    for (t, sample) in r1_tracks.iter().enumerate() {
        let track = TrackId::clamped(t as u8);
        model.dispatch(Command::SetTrackSample {
            rack: r1,
            track,
            sample_id: Some((*sample).to_owned()),
        });
        model.dispatch(Command::TrackVolume {
            rack: r1,
            track,
            volume: 1.0,
        });
    }

    // R02..R06: load 2-4 tracks each.
    let rack_samples: [&[&str]; 5] = [
        &[
            "kits/Snare 808.wav",
            "kits/Clap.wav",
            "kits/Rim.wav",
            "kits/Tom.wav",
        ],
        &["kits/Hat C.wav", "kits/Hat O.wav", "kits/Perc.wav"],
        &[
            "kits/Bass.wav",
            "kits/Lead.wav",
            "kits/Stab.wav",
            "kits/Chord.wav",
        ],
        &["kits/Pad.wav", "kits/Vox.wav"],
        &["kits/Fx.wav", "kits/Stab.wav", "kits/Drone.wav"],
    ];
    for (ri, samples) in rack_samples.iter().enumerate() {
        let rack = RackId::clamped((ri + 1) as u8);
        for (t, sample) in samples.iter().enumerate() {
            let track = TrackId::clamped(t as u8);
            model.dispatch(Command::SetTrackSample {
                rack,
                track,
                sample_id: Some((*sample).to_owned()),
            });
            model.dispatch(Command::TrackVolume {
                rack,
                track,
                volume: 1.0,
            });
        }
    }

    model.dispatch(Command::SelectRack(r1));
    model.dispatch(Command::SelectTrack(t1));
    for t in 0..16u8 {
        let track = TrackId::clamped(t);
        model.dispatch(Command::TrackVolume {
            rack: r1,
            track,
            volume: 1.0,
        });
        model.dispatch(Command::TrackPan {
            rack: r1,
            track,
            pan: 0.0,
        });
        model.dispatch(Command::TrackOutputRoute {
            rack: r1,
            track,
            route: if t % 5 == 0 {
                OutputRoute::Out12
            } else {
                OutputRoute::Main
            },
        });
    }
    // Add some FX for device/fx screens.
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
        descriptor: FxDescriptorId::STUDIO_DUCKER,
    });

    // Seed a realistic 44,100-frame PCM waveform so `sampling-edit.png` shows a real rose
    // waveform overview instead of an empty 0-frame buffer.
    const PARITY_WAVE_FRAMES: usize = 44_100;
    let mut parity_pcm = Vec::with_capacity(PARITY_WAVE_FRAMES);
    for i in 0..PARITY_WAVE_FRAMES {
        let u = i as f32 / PARITY_WAVE_FRAMES as f32;
        let env = (1.0 - u).powf(0.45) * (0.55 + 0.45 * (u * TAU * 3.0).sin().abs());
        let carrier = (u * TAU * 14.0).sin() * 0.78 + (u * TAU * 29.0).sin() * 0.18;
        parity_pcm.push((carrier * env).clamp(-1.0, 1.0));
    }
    let parity_peaks = WaveEditState::compute_waveform_peaks(&parity_pcm, MAX_WAVEFORM_PEAKS);
    model.dispatch(Command::WaveEditLoadBuffer {
        rack: r1,
        track: t1,
        total_frames: PARITY_WAVE_FRAMES,
    });
    model.dispatch(Command::SetTrackWaveformPeaks {
        rack: r1,
        track: t1,
        peaks: parity_peaks.clone(),
    });
    model.dispatch(Command::WaveEditSetWaveformPeaks(parity_peaks));

    let tel = sample_parity_telemetry(&model);

    // HOME (global / rack-focused — both in flagship DualSplit 16 Racks + 16 Tracks)
    let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Home));
    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::SetHomeViewMode(HomeViewMode::DualSplit),
    );
    model.dispatch(Command::SetPadMode(PadMode::RackSelect));
    let p = view_ui(&model.snapshot(), &tel, &ui);
    verify_plan_invariants(&p, true)?;
    png_files.push(render_parity_png("home-global.png", &p, out_dir)?);

    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::SelectMiniRack(RackId::from_const(3)),
    );
    model.dispatch(Command::SetPadMode(PadMode::TrackTrigger));
    let p = view_ui(&model.snapshot(), &tel, &ui);
    verify_plan_invariants(&p, true)?;
    png_files.push(render_parity_png("home-rack-focused.png", &p, out_dir)?);
    let _ = update_ui(&mut model, &mut ui, UiMsg::SelectMiniRack(r1));

    // MIXER
    let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Mixer));
    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::SetMixerViewMode(MixerViewMode::Tracks),
    );
    let p = view_ui(&model.snapshot(), &tel, &ui);
    verify_plan_invariants(&p, true)?;
    png_files.push(render_parity_png("mixer-tracks.png", &p, out_dir)?);

    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::SetMixerViewMode(MixerViewMode::Racks),
    );
    let p = view_ui(&model.snapshot(), &tel, &ui);
    verify_plan_invariants(&p, true)?;
    png_files.push(render_parity_png("mixer-racks.png", &p, out_dir)?);

    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::SetMixerViewMode(MixerViewMode::Split),
    );
    let p = view_ui(&model.snapshot(), &tel, &ui);
    verify_plan_invariants(&p, true)?;
    png_files.push(render_parity_png("mixer-split.png", &p, out_dir)?);

    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::SetMixerViewMode(MixerViewMode::Afs),
    );
    let p = view_ui(&model.snapshot(), &tel, &ui);
    verify_plan_invariants(&p, true)?;
    png_files.push(render_parity_png("mixer-afs.png", &p, out_dir)?);

    // BUSES
    let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::FxBuses));
    let _ = update_ui(&mut model, &mut ui, UiMsg::SetBusesTab(BusesTab::Tracks));
    let p = view_ui(&model.snapshot(), &tel, &ui);
    verify_plan_invariants(&p, true)?;
    png_files.push(render_parity_png("buses-tracks.png", &p, out_dir)?);

    // XYFX
    let _ = update_ui(&mut model, &mut ui, UiMsg::OpenXyFx);
    let p = view_ui(&model.snapshot(), &tel, &ui);
    verify_plan_invariants(&p, true)?;
    png_files.push(render_parity_png("xyfx.png", &p, out_dir)?);
    let _ = update_ui(&mut model, &mut ui, UiMsg::SetXyFxOpen(false));

    // DEVICE FX (track view focused on each FX node)
    let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::TrackView));
    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::SelectTrackChainNode(sp16_ui::TrackChainNode::Fx1),
    );
    let p = view_ui(&model.snapshot(), &tel, &ui);
    verify_plan_invariants(&p, true)?;
    png_files.push(render_parity_png("device-fx-eq.png", &p, out_dir)?);

    model.dispatch(Command::AssignFxSlot {
        target: ModelFxSlotTarget::Track {
            rack: r1,
            track: t1,
            slot: 0,
        },
        descriptor: FxDescriptorId::STUDIO_COMP,
    });
    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::SelectTrackChainNode(sp16_ui::TrackChainNode::Fx1),
    );
    let p = view_ui(&model.snapshot(), &tel, &ui);
    verify_plan_invariants(&p, true)?;
    png_files.push(render_parity_png("device-fx-comp.png", &p, out_dir)?);

    model.dispatch(Command::AssignFxSlot {
        target: ModelFxSlotTarget::Track {
            rack: r1,
            track: t1,
            slot: 0,
        },
        descriptor: FxDescriptorId::STOCK_DELAY,
    });
    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::SelectTrackChainNode(sp16_ui::TrackChainNode::Fx1),
    );
    let p = view_ui(&model.snapshot(), &tel, &ui);
    verify_plan_invariants(&p, true)?;
    png_files.push(render_parity_png("device-fx-delay.png", &p, out_dir)?);

    // TRACK MENU (clean TrackView on Source node, no ContextActions modal)
    model.dispatch(Command::AssignFxSlot {
        target: ModelFxSlotTarget::Track {
            rack: r1,
            track: t1,
            slot: 0,
        },
        descriptor: FxDescriptorId::STUDIO_COMP,
    });
    model.dispatch(Command::RemoveFxSlot(ModelFxSlotTarget::Track {
        rack: r1,
        track: t1,
        slot: 1,
    }));
    let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::TrackView));
    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::SelectTrackChainNode(sp16_ui::TrackChainNode::Src),
    );
    let p = view_ui(&model.snapshot(), &tel, &ui);
    verify_plan_invariants(&p, true)?;
    png_files.push(render_parity_png("track-menu.png", &p, out_dir)?);

    // MOD views (TrackView ADSR/LFO/Motion)
    let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::TrackView));
    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::SelectTrackChainNode(sp16_ui::TrackChainNode::Adsr),
    );
    let p = view_ui(&model.snapshot(), &tel, &ui);
    verify_plan_invariants(&p, true)?;
    png_files.push(render_parity_png("mod-amp-env.png", &p, out_dir)?);

    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::SelectTrackChainNode(sp16_ui::TrackChainNode::Lfo),
    );
    let p = view_ui(&model.snapshot(), &tel, &ui);
    verify_plan_invariants(&p, true)?;
    png_files.push(render_parity_png("mod-lfo.png", &p, out_dir)?);

    for step in 0..16u8 {
        let t = f32::from(step) / 15.0;
        let ramp = (18.0 + t * 224.0 + (t * TAU * 2.0).sin() * 10.0).clamp(0.0, 255.0) as u8;
        model.dispatch(Command::SetMotionLaneStep {
            rack: r1,
            track: t1,
            pattern: 0,
            lane: 0,
            step,
            value: ramp,
        });
    }
    model.dispatch(Command::SetMotionLaneEnabled {
        rack: r1,
        track: t1,
        pattern: 0,
        lane: 0,
        enabled: false,
    });
    let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::TrackView));
    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::SelectTrackChainNode(sp16_ui::TrackChainNode::Lfo),
    );
    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::SetModSubTab(sp16_ui::msg::ModSubTab::Motion),
    );
    let p = view_ui(&model.snapshot(), &tel, &ui);
    verify_plan_invariants(&p, true)?;
    png_files.push(render_parity_png("mod-motion.png", &p, out_dir)?);

    // SAMPLING
    let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Sampling));
    let _ = update_ui(&mut model, &mut ui, UiMsg::WaveEditStopRecord);
    let _ = update_ui(&mut model, &mut ui, UiMsg::WaveEditToggleRecord);
    let p = view_ui(&model.snapshot(), &tel, &ui);
    verify_plan_invariants(&p, true)?;
    png_files.push(render_parity_png("sampling-live.png", &p, out_dir)?);

    let _ = update_ui(&mut model, &mut ui, UiMsg::WaveEditStopRecord);
    let p = view_ui(&model.snapshot(), &tel, &ui);
    verify_plan_invariants(&p, true)?;
    png_files.push(render_parity_png("sampling-edit.png", &p, out_dir)?);

    // SONG ARRANGER
    let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Arranger));
    let p = view_ui(&model.snapshot(), &tel, &ui);
    verify_plan_invariants(&p, true)?;
    png_files.push(render_parity_png("song-arranger.png", &p, out_dir)?);

    // UTILITY
    let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Utility));
    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::SelectUtilityTab(UtilityTab::SystemPower),
    );
    let p = view_ui(&model.snapshot(), &tel, &ui);
    verify_plan_invariants(&p, true)?;
    png_files.push(render_parity_png("utility-hub.png", &p, out_dir)?);

    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::SelectUtilityTab(UtilityTab::Display),
    );
    let p = view_ui(&model.snapshot(), &tel, &ui);
    verify_plan_invariants(&p, true)?;
    png_files.push(render_parity_png("utility-display.png", &p, out_dir)?);

    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::SelectUtilityTab(UtilityTab::SystemPower),
    );
    let p = view_ui(&model.snapshot(), &tel, &ui);
    verify_plan_invariants(&p, true)?;
    png_files.push(render_parity_png("utility-system.png", &p, out_dir)?);

    // OVERLAYS
    let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::TrackView));
    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::OpenFxPicker(ModelFxSlotTarget::Track {
            rack: r1,
            track: t1,
            slot: 0,
        }),
    );
    let p = view_ui(&model.snapshot(), &tel, &ui);
    verify_plan_invariants(&p, true)?;
    png_files.push(render_parity_png("overlay-fx-picker.png", &p, out_dir)?);
    let _ = update_ui(&mut model, &mut ui, UiMsg::CloseFxPicker);

    let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Home));
    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::SetHomeViewMode(HomeViewMode::DualSplit),
    );
    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::OpenKeyboard(KeyboardTarget::RenameTrack),
    );
    let p = view_ui(&model.snapshot(), &tel, &ui);
    verify_plan_invariants(&p, true)?;
    png_files.push(render_parity_png("overlay-keyboard.png", &p, out_dir)?);

    // EXTRA LIVE POPUP CAPTURES (BPM/QUANTIZE, PRESET BROWSER, PROJECT, SCALE)
    let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Home));
    let _ = update_ui(&mut model, &mut ui, UiMsg::OpenBpmPopup);
    let p = view_ui(&model.snapshot(), &tel, &ui);
    verify_plan_invariants(&p, true)?;
    png_files.push(render_parity_png("popup-bpm-quantize.png", &p, out_dir)?);
    let _ = update_ui(&mut model, &mut ui, UiMsg::CloseBpmPopup);

    model.dispatch(Command::SetFxPresetsList(vec![
        PresetEntry {
            filename: "Dub_Tape.preset".to_owned(),
            name: "DUB TAPE".to_owned(),
            category: "DELAY".to_owned(),
            descriptor: FxDescriptorId::STUDIO_MULTI_DELAY,
            plugin_id: None,
        },
        PresetEntry {
            filename: "Studio_Slap.preset".to_owned(),
            name: "STUDIO SLAP".to_owned(),
            category: "DELAY".to_owned(),
            descriptor: FxDescriptorId::STOCK_TAPE_DELAY,
            plugin_id: None,
        },
    ]));
    let _ = update_ui(&mut model, &mut ui, UiMsg::OpenPresetPopup);
    let p = view_ui(&model.snapshot(), &tel, &ui);
    verify_plan_invariants(&p, true)?;
    png_files.push(render_parity_png("popup-preset-browser.png", &p, out_dir)?);
    let _ = update_ui(&mut model, &mut ui, UiMsg::ClosePresetPopup);

    let _ = update_ui(&mut model, &mut ui, UiMsg::OpenProjectPopup);
    let p = view_ui(&model.snapshot(), &tel, &ui);
    verify_plan_invariants(&p, true)?;
    png_files.push(render_parity_png("popup-project.png", &p, out_dir)?);
    let _ = update_ui(&mut model, &mut ui, UiMsg::CloseProjectPopup);

    let _ = update_ui(&mut model, &mut ui, UiMsg::OpenScalePopup);
    let p = view_ui(&model.snapshot(), &tel, &ui);
    verify_plan_invariants(&p, true)?;
    png_files.push(render_parity_png("popup-scale.png", &p, out_dir)?);
    let _ = update_ui(&mut model, &mut ui, UiMsg::CloseScalePopup);

    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::OpenCopyPopup(sp16_ui::CopyTargetKind::Track),
    );
    let p = view_ui(&model.snapshot(), &tel, &ui);
    verify_plan_invariants(&p, true)?;
    png_files.push(render_parity_png("popup-copy-target.png", &p, out_dir)?);
    let _ = update_ui(&mut model, &mut ui, UiMsg::CloseCopyPopup);

    let _ = update_ui(&mut model, &mut ui, UiMsg::OpenTrackTypePopup);
    let p = view_ui(&model.snapshot(), &tel, &ui);
    verify_plan_invariants(&p, true)?;
    png_files.push(render_parity_png("popup-track-type.png", &p, out_dir)?);
    let _ = update_ui(&mut model, &mut ui, UiMsg::CloseTrackTypePopup);

    let _ = update_ui(&mut model, &mut ui, UiMsg::OpenSliceGridPopup);
    let p = view_ui(&model.snapshot(), &tel, &ui);
    verify_plan_invariants(&p, true)?;
    png_files.push(render_parity_png("popup-slice-grid.png", &p, out_dir)?);
    let _ = update_ui(&mut model, &mut ui, UiMsg::CloseSliceGridPopup);

    // BUSES (additional tabs)
    let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::FxBuses));
    for (tab, name) in [
        (BusesTab::GlobalBuses, "buses-global.png"),
        (BusesTab::Racks, "buses-racks.png"),
        (BusesTab::Outputs, "buses-outputs.png"),
    ] {
        let _ = update_ui(&mut model, &mut ui, UiMsg::SetBusesTab(tab));
        let p = view_ui(&model.snapshot(), &tel, &ui);
        verify_plan_invariants(&p, true)?;
        png_files.push(render_parity_png(name, &p, out_dir)?);
    }

    // TRACK MENU variants
    model.dispatch(Command::TrackOutputRoute {
        rack: r1,
        track: t1,
        route: OutputRoute::Cue,
    });
    let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::TrackView));
    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::SelectTrackChainNode(sp16_ui::TrackChainNode::Src),
    );
    let p = view_ui(&model.snapshot(), &tel, &ui);
    verify_plan_invariants(&p, true)?;
    png_files.push(render_parity_png("track-menu-thru.png", &p, out_dir)?);

    model.dispatch(Command::SetTrackMute {
        rack: r1,
        track: t1,
        muted: true,
    });
    let p = view_ui(&model.snapshot(), &tel, &ui);
    verify_plan_invariants(&p, true)?;
    png_files.push(render_parity_png("track-menu-bypass.png", &p, out_dir)?);

    let _ = update_ui(&mut model, &mut ui, UiMsg::SetShift(true));
    let p = view_ui(&model.snapshot(), &tel, &ui);
    verify_plan_invariants(&p, true)?;
    png_files.push(render_parity_png("track-menu-shift.png", &p, out_dir)?);
    let _ = update_ui(&mut model, &mut ui, UiMsg::SetShift(false));
    model.dispatch(Command::SetTrackMute {
        rack: r1,
        track: t1,
        muted: false,
    });
    model.dispatch(Command::TrackOutputRoute {
        rack: r1,
        track: t1,
        route: OutputRoute::Out12,
    });

    // MOD views (MIDI / AS-1 sub-tabs + sequence + browse)
    let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::TrackView));
    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::SelectTrackChainNode(sp16_ui::TrackChainNode::Lfo),
    );
    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::SetModSubTab(sp16_ui::msg::ModSubTab::MidiAs1),
    );
    for (sub, name) in [
        (sp16_ui::MidiAs1SubTab::MidiNote, "mod-midi-note.png"),
        (sp16_ui::MidiAs1SubTab::Cc1, "mod-midi-cc1.png"),
        (sp16_ui::MidiAs1SubTab::Cc2, "mod-midi-cc2.png"),
        (sp16_ui::MidiAs1SubTab::SetScale, "mod-midi-set-scale.png"),
    ] {
        let _ = update_ui(&mut model, &mut ui, UiMsg::SetMidiAs1SubTab(sub));
        let p = view_ui(&model.snapshot(), &tel, &ui);
        verify_plan_invariants(&p, true)?;
        png_files.push(render_parity_png(name, &p, out_dir)?);
    }
    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::SetModSubTab(sp16_ui::msg::ModSubTab::Sequence),
    );
    let p = view_ui(&model.snapshot(), &tel, &ui);
    verify_plan_invariants(&p, true)?;
    png_files.push(render_parity_png("mod-sequence.png", &p, out_dir)?);

    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::SetModSubTab(sp16_ui::msg::ModSubTab::Browse),
    );
    let p = view_ui(&model.snapshot(), &tel, &ui);
    verify_plan_invariants(&p, true)?;
    png_files.push(render_parity_png("mod-browse.png", &p, out_dir)?);

    // UTILITY additional pages
    let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::Utility));
    for (tab, name) in [
        (UtilityTab::Audio, "utility-audio.png"),
        (UtilityTab::MidiSync, "utility-midi-sync.png"),
    ] {
        let _ = update_ui(&mut model, &mut ui, UiMsg::SelectUtilityTab(tab));
        let p = view_ui(&model.snapshot(), &tel, &ui);
        verify_plan_invariants(&p, true)?;
        png_files.push(render_parity_png(name, &p, out_dir)?);
    }
    let _ = update_ui(&mut model, &mut ui, UiMsg::StartTouchCal);
    let p_tcal = view_ui(&model.snapshot(), &tel, &ui);
    verify_plan_invariants(&p_tcal, false)?;
    png_files.push(render_parity_png(
        "utility-touch-cal.png",
        &p_tcal,
        out_dir,
    )?);
    // POPUPS (additional) — capture over TrackView (matching livesp16 modal backdrops)
    let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::TrackView));
    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::SelectTrackChainNode(sp16_ui::TrackChainNode::Src),
    );
    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::OpenCopyPopup(sp16_ui::CopyTargetKind::Rack),
    );
    let p = view_ui(&model.snapshot(), &tel, &ui);
    verify_plan_invariants(&p, true)?;
    png_files.push(render_parity_png("popup-copy-rack.png", &p, out_dir)?);
    let _ = update_ui(&mut model, &mut ui, UiMsg::CloseCopyPopup);

    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::OpenConfirmDialog(sp16_ui::ConfirmDialogKind::DeleteTrack),
    );
    let p = view_ui(&model.snapshot(), &tel, &ui);
    verify_plan_invariants(&p, true)?;
    png_files.push(render_parity_png(
        "popup-confirm-delete-track.png",
        &p,
        out_dir,
    )?);
    let _ = update_ui(&mut model, &mut ui, UiMsg::CancelConfirmDialog);

    let _ = update_ui(&mut model, &mut ui, UiMsg::OpenMotionParamPopup);
    let p = view_ui(&model.snapshot(), &tel, &ui);
    verify_plan_invariants(&p, true)?;
    png_files.push(render_parity_png("popup-motion-param.png", &p, out_dir)?);
    let _ = update_ui(&mut model, &mut ui, UiMsg::CloseMotionParamPopup);

    // DEVICE FX (filter / reverb)
    let _ = update_ui(&mut model, &mut ui, UiMsg::NavScreen(ScreenId::TrackView));
    model.dispatch(Command::AssignFxSlot {
        target: ModelFxSlotTarget::Track {
            rack: r1,
            track: t1,
            slot: 0,
        },
        descriptor: FxDescriptorId::STOCK_FILTER,
    });
    model.dispatch(Command::AssignFxSlot {
        target: ModelFxSlotTarget::Track {
            rack: r1,
            track: t1,
            slot: 1,
        },
        descriptor: FxDescriptorId::STUDIO_DUCKER,
    });
    let _ = update_ui(
        &mut model,
        &mut ui,
        UiMsg::SelectTrackChainNode(sp16_ui::TrackChainNode::Fx1),
    );
    let p = view_ui(&model.snapshot(), &tel, &ui);
    verify_plan_invariants(&p, true)?;
    png_files.push(render_parity_png("device-fx-filter.png", &p, out_dir)?);

    model.dispatch(Command::AssignFxSlot {
        target: ModelFxSlotTarget::Track {
            rack: r1,
            track: t1,
            slot: 0,
        },
        descriptor: FxDescriptorId::STOCK_REVERB,
    });
    let p = view_ui(&model.snapshot(), &tel, &ui);
    verify_plan_invariants(&p, true)?;
    png_files.push(render_parity_png("device-fx-reverb.png", &p, out_dir)?);

    // restore slot 0
    model.dispatch(Command::AssignFxSlot {
        target: ModelFxSlotTarget::Track {
            rack: r1,
            track: t1,
            slot: 0,
        },
        descriptor: FxDescriptorId::STUDIO_EQ,
    });

    let elapsed = started.elapsed();
    let render_ms =
        (elapsed.as_secs() as f64) * 1000.0 + (elapsed.subsec_nanos() as f64) / 1_000_000.0;
    Ok(ParitySuiteReport {
        out_dir: out_dir.to_path_buf(),
        png_files,
        render_ms,
    })
}

fn make_valid_rx(power_pressed: bool, hard_mute_echo: bool) -> [u8; PANEL_FRAME_LEN] {
    let mut raw = [0u8; PANEL_FRAME_LEN];
    raw[0] = PANEL_RX_HEADER;
    raw[1] = 0xFF;
    raw[2] = 0xFF;
    raw[3] = 0xFF;
    raw[4] = 0xFF;
    raw[5] = if power_pressed { !0x10u8 } else { 0xFF };
    raw[62] = u8::from(hard_mute_echo);
    let crc = crc16_x25(&raw[..PANEL_CRC_LEN]);
    raw[124..=125].copy_from_slice(&crc.to_le_bytes());
    raw
}

pub(crate) fn verify_plan_invariants(plan: &RenderPlan, expect_header: bool) -> Result<(), String> {
    if plan.touch_targets.len() != plan.hit_targets.len() || plan.hit_targets.is_empty() {
        return Err(format!(
            "invalid touch/hit targets on {:?}",
            plan.active_screen
        ));
    }

    for (rect, target) in plan.touch_targets.iter().zip(plan.hit_targets.iter()) {
        if *rect != target.rect || !rect.meets_touch_target() || rect.clamp_to_screen() != *rect {
            return Err(format!(
                "touch target {:?} failed 44x40 or 800x480 bounds on {:?}",
                rect, plan.active_screen
            ));
        }
    }

    for cmd in &plan.commands {
        match cmd {
            DrawCmd::TextLabel { size, rect, .. } => {
                if size.px() < MIN_FONT_PX {
                    return Err(format!(
                        "font size {} px below 13 px minimum on {:?}",
                        size.px(),
                        plan.active_screen
                    ));
                }
                if rect.clamp_to_screen() != *rect {
                    return Err(format!(
                        "text label {:?} escaped 800x480 on {:?}",
                        rect, plan.active_screen
                    ));
                }
            }
            DrawCmd::StyledText { rect, .. } => {
                if rect.is_empty() {
                    return Err(format!(
                        "styled text {:?} has zero size on {:?}",
                        rect, plan.active_screen
                    ));
                }
                if rect.clamp_to_screen() != *rect {
                    return Err(format!(
                        "styled text {:?} escaped 800x480 on {:?}",
                        rect, plan.active_screen
                    ));
                }
            }
            _ => {}
        }
    }

    for rgb in plan
        .lamp_frame
        .pads_rgb
        .iter()
        .chain(plan.lamp_frame.step_rgb.iter())
    {
        if rgb[0] > SPI_LED_RGB_MAX || rgb[1] > SPI_LED_RGB_MAX || rgb[2] > SPI_LED_RGB_MAX {
            return Err(format!(
                "LampFrame RGB {:?} exceeded 74 ceiling on {:?}",
                rgb, plan.active_screen
            ));
        }
    }
    if !(SPI_DIMMER_MIN..=SPI_DIMMER_MAX).contains(&plan.lamp_frame.dimmer) {
        return Err(format!(
            "LampFrame dimmer {} outside 1..=4 on {:?}",
            plan.lamp_frame.dimmer, plan.active_screen
        ));
    }

    let has_header = plan.commands.iter().any(|cmd| {
        matches!(
            cmd,
            DrawCmd::FillRect { rect, .. } if *rect == RectI16::new(0, 0, SCREEN_W, HEADER_H)
        )
    });
    if expect_header && !has_header {
        return Err(format!(
            "52 px Global Header missing on {:?}",
            plan.active_screen
        ));
    }
    if !expect_header && has_header {
        return Err(format!(
            "52 px Global Header was not suppressed on fullscreen {:?}",
            plan.active_screen
        ));
    }

    Ok(())
}

pub(crate) fn verify_png_bytes(bytes: &[u8], label: &str) -> Result<(), String> {
    if bytes.len() < 45 {
        return Err(format!("{label}: PNG too short ({} bytes)", bytes.len()));
    }
    if &bytes[0..8] != PNG_SIGNATURE.as_slice() {
        return Err(format!("{label}: invalid PNG signature"));
    }
    if &bytes[12..16] != b"IHDR" {
        return Err(format!("{label}: missing IHDR chunk"));
    }
    let ihdr_data = &bytes[16..29];
    let stored_crc = u32::from_be_bytes([bytes[29], bytes[30], bytes[31], bytes[32]]);
    if crc32_chunk(b"IHDR", ihdr_data) != stored_crc {
        return Err(format!("{label}: invalid IHDR CRC-32"));
    }
    let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    if w != u32::from(SCREEN_W) || h != u32::from(SCREEN_H) || bytes[24] != 8 || bytes[25] != 6 {
        return Err(format!(
            "{label}: expected 800x480 8-bit RGBA, got {w}x{h} bpp={} ct={}",
            bytes[24], bytes[25]
        ));
    }
    if &bytes[bytes.len() - 8..bytes.len() - 4] != b"IEND" {
        return Err(format!("{label}: missing IEND trailer"));
    }
    Ok(())
}

fn render_and_capture_png(
    plan: &RenderPlan,
    out_dir: &Path,
    filename: &str,
    captured: &mut Vec<(String, Vec<u8>)>,
) -> Result<(), String> {
    let mut tracker = DamageTracker::new();
    tracker.mark_full_screen();

    let mut headless = HeadlessRenderer::new();
    headless
        .submit(plan, tracker.rects())
        .map_err(|err| format!("{filename}: HeadlessRenderer failed: {err:?}"))?;

    let mut rast = SoftwareRasterizer::new();
    rast.submit(plan, tracker.rects())
        .map_err(|err| format!("{filename}: SoftwareRasterizer failed: {err:?}"))?;

    let png = rast
        .to_png()
        .map_err(|err| format!("{filename}: PNG encode failed: {err:?}"))?;
    verify_png_bytes(&png, filename)?;

    let out_path = out_dir.join(filename);
    fs::write(&out_path, &png)
        .map_err(|err| format!("{filename}: failed to write PNG to disk: {err}"))?;

    let on_disk = fs::read(&out_path)
        .map_err(|err| format!("{filename}: failed to read back PNG from disk: {err}"))?;
    verify_png_bytes(&on_disk, filename)?;
    if on_disk != png {
        return Err(format!("{filename}: on-disk PNG mismatch after write"));
    }

    captured.push((filename.to_owned(), png));
    Ok(())
}

/// WF-01: Boot into Home -> PowerKeyDebouncer (idle -> >=17 CRC frames -> >=1500 ms hold) ->
/// opens PowerSheet (52 px Header visible) -> tap [RETURN TO SP16BOOT] -> assert
/// `write_next_target == Some("menu")`, valid hard-mute `PanelTxFrame` CRC, `LampFrame` LEDs <= 74.
fn run_wf01(out_dir: &Path, captured: &mut Vec<(String, Vec<u8>)>) -> Result<(), String> {
    let mut model = AppModel::new();
    if model.active_screen() != ScreenId::Home {
        return Err("WF-01: app did not boot into Home".to_owned());
    }

    let home_plan = view(&model.snapshot());
    verify_plan_invariants(&home_plan, true)?;
    render_and_capture_png(&home_plan, out_dir, "home.png", captured)?;

    let idle_rx = PanelRxFrame::parse(&make_valid_rx(false, true))
        .map_err(|err| format!("WF-01: failed to parse idle RX frame: {err:?}"))?;
    let pressed_rx = PanelRxFrame::parse(&make_valid_rx(true, false))
        .map_err(|err| format!("WF-01: failed to parse pressed RX frame: {err:?}"))?;
    if idle_rx.power_pressed() || !idle_rx.hard_mute_echo() || !pressed_rx.power_pressed() {
        return Err("WF-01: POWER RX[5] bit 4 decoding invariant failed".to_owned());
    }

    let mut debouncer = PowerKeyDebouncer::new();
    // Held at boot before idle observed must be ignored.
    for _ in 0..20 {
        if debouncer.update_3ms(&pressed_rx) != PowerKeyEvent::None {
            return Err("WF-01: PowerKeyDebouncer triggered before idle observed".to_owned());
        }
    }
    if debouncer.update_3ms(&idle_rx) != PowerKeyEvent::None || !debouncer.idle_observed() {
        return Err("WF-01: PowerKeyDebouncer failed to observe idle".to_owned());
    }
    // 16 frames (< 50 ms) must not confirm press.
    for _ in 0..16 {
        if debouncer.update_3ms(&pressed_rx) != PowerKeyEvent::None {
            return Err("WF-01: PowerKeyDebouncer confirmed press before 17 frames".to_owned());
        }
    }
    // 17th frame (51 ms) confirms debounced press.
    if debouncer.update_3ms(&pressed_rx) != PowerKeyEvent::DebouncedPress {
        return Err("WF-01: PowerKeyDebouncer failed to confirm press at 17 frames".to_owned());
    }
    // Continue holding until 1497 ms (frame 499): must not open sheet early.
    for _ in 17..499 {
        if debouncer.update_3ms(&pressed_rx) != PowerKeyEvent::None {
            return Err("WF-01: PowerKeyDebouncer opened PowerSheet before 1500 ms".to_owned());
        }
    }
    // Frame 500 (1500 ms): triggers PowerSheetRequested.
    if debouncer.update_3ms(&pressed_rx) != PowerKeyEvent::PowerSheetRequested {
        return Err("WF-01: PowerKeyDebouncer failed to emit PowerSheetRequested".to_owned());
    }

    let open_fx = update(&mut model, UiMsg::Surface(SurfaceAction::RequestPowerSheet));
    if open_fx.write_next_target.is_some() || !model.snapshot().power_sheet_open {
        return Err("WF-01: RequestPowerSheet did not open PowerSheet cleanly".to_owned());
    }

    let sheet_plan = view(&model.snapshot());
    verify_plan_invariants(&sheet_plan, true)?;
    render_and_capture_png(&sheet_plan, out_dir, "power_sheet.png", captured)?;

    // Tap [RETURN TO SP16BOOT] button via TouchDown hit-test.
    let return_pt = TouchPoint::new_clamped(400, 250);
    if sheet_plan.hit_test(return_pt) != Some(UiMsg::PowerReturnToBootmenu) {
        return Err("WF-01: [RETURN TO SP16BOOT] hit-test mismatch".to_owned());
    }
    let exit_fx = update(&mut model, UiMsg::TouchDown(return_pt));
    if exit_fx.write_next_target != Some("menu")
        || !exit_fx.save_config
        || model.snapshot().pending_exit != Some(ExitRequest::ReturnToBootmenu)
    {
        return Err("WF-01: [RETURN TO SP16BOOT] did not emit menu exit effect".to_owned());
    }

    let exit_plan = view(&model.snapshot());
    verify_plan_invariants(&exit_plan, true)?;
    if !exit_plan.lamp_frame.hard_mute || exit_plan.lamp_frame.standby_req {
        return Err("WF-01: exit LampFrame did not assert HardMute without Standby".to_owned());
    }

    let tx = PanelTxFrame::from_lamp_frame(&exit_plan.lamp_frame);
    let sealed = tx.seal();
    let expected_crc = crc16_x25(&sealed[..PANEL_CRC_LEN]);
    let wire_crc = u16::from_le_bytes([sealed[124], sealed[125]]);
    if sealed[0] != 0x02
        || sealed[102] != 1
        || sealed[103] != 0
        || sealed[119] != 0xAA
        || expected_crc != wire_crc
        || unswab32_rx(&tx.seal_swab32()) != sealed
    {
        return Err(
            "WF-01: sealed hard-mute PanelTxFrame failed CRC or flag verification".to_owned(),
        );
    }

    Ok(())
}

/// WF-02: SHIFT + HOME -> Utility -> tap TOUCH CAL -> tap [START 5-POINT CALIBRATION] ->
/// verify fullscreen TouchCal suppresses 52 px Header -> inject collinear singular samples
/// (rejected, saved cal untouched) -> inject valid 5-pt samples -> test all 4 corners <= 4 px ->
/// tap [SAVE] -> save_atomic & reload (`|det| >= 1e-6`) -> re-enter TouchCal & tap BACK
/// (saved calibration preserved).
fn run_wf02(out_dir: &Path, captured: &mut Vec<(String, Vec<u8>)>) -> Result<PathBuf, String> {
    let mut model = AppModel::new();
    let router = InputRouter::new();

    let Some(open_util) = router.resolve(
        ControlId::HomeBtn,
        GestureTrigger::Tap,
        modifier::SHIFT,
        PadMode::TrackTrigger,
    ) else {
        return Err("WF-02: SHIFT + HOME did not resolve".to_owned());
    };
    let _ = update(&mut model, UiMsg::Surface(open_util));
    if model.active_screen() != ScreenId::Utility {
        return Err("WF-02: SHIFT + HOME did not open Utility".to_owned());
    }

    // Tap TOUCH CAL tab (legacy utility tab target).
    let util_initial = view(&model.snapshot());
    let touch_cal_tab_pt = util_initial
        .hit_targets
        .iter()
        .find(|t| t.action == UiMsg::SelectUtilityTab(UtilityTab::TouchCal))
        .map(|t| {
            TouchPoint::new_clamped(
                (t.rect.x + (t.rect.w as i16 / 2)).max(0) as u16,
                (t.rect.y + (t.rect.h as i16 / 2)).max(0) as u16,
            )
        })
        .ok_or_else(|| "WF-02: TOUCH CAL tab hit-test mismatch".to_owned())?;
    if util_initial.hit_test(touch_cal_tab_pt)
        != Some(UiMsg::SelectUtilityTab(UtilityTab::TouchCal))
    {
        return Err("WF-02: TOUCH CAL tab hit-test mismatch".to_owned());
    }
    let _ = update(&mut model, UiMsg::TouchDown(touch_cal_tab_pt));
    if model.utility_tab() != UtilityTab::TouchCal {
        return Err("WF-02: Utility tab did not switch to TouchCal".to_owned());
    }

    let util_plan = view(&model.snapshot());
    verify_plan_invariants(&util_plan, true)?;
    render_and_capture_png(&util_plan, out_dir, "utility.png", captured)?;

    // Tap [START 5-POINT CALIBRATION].
    let start_btn_pt = TouchPoint::new_clamped(300, 200);
    if util_plan.hit_test(start_btn_pt) != Some(UiMsg::StartTouchCal) {
        return Err("WF-02: [START 5-POINT CALIBRATION] hit-test mismatch".to_owned());
    }
    let _ = update(&mut model, UiMsg::TouchDown(start_btn_pt));
    if model.active_screen() != ScreenId::TouchCal {
        return Err("WF-02: StartTouchCal did not enter fullscreen TouchCal".to_owned());
    }

    let cal_plan = view(&model.snapshot());
    verify_plan_invariants(&cal_plan, false)?;
    if cal_plan
        .hit_test(TouchPoint::new_clamped(520, 24))
        .is_some()
    {
        return Err("WF-02: TouchCal did not suppress Global Header nav pill targets".to_owned());
    }
    render_and_capture_png(&cal_plan, out_dir, "touch_cal.png", captured)?;

    // Inject collinear singular 5-point raw samples -> rejected & prior cal untouched.
    let prior_cal = model.config().touch_calibration;
    let collinear = [
        RawTouchSample::new(100, 100),
        RawTouchSample::new(250, 250),
        RawTouchSample::new(400, 400),
        RawTouchSample::new(550, 550),
        RawTouchSample::new(700, 700),
    ];
    for sample in collinear {
        let _ = update(&mut model, UiMsg::TouchCalRawSample(sample));
    }
    let Some(after_singular) = model.touch_cal() else {
        return Err("WF-02: TouchCal state disappeared after singular input".to_owned());
    };
    if after_singular.last_error != Some(TouchCalError::SingularMatrix)
        || after_singular.step != 0
        || after_singular.candidate.is_some()
        || model.config().touch_calibration != prior_cal
    {
        return Err("WF-02: singular calibration was not rejected cleanly".to_owned());
    }

    // Inject valid 5-point raw samples (distinct from factory default) and test all 4 corners.
    let valid_raw = [
        RawTouchSample::new(930, 95),
        RawTouchSample::new(82, 95),
        RawTouchSample::new(82, 875),
        RawTouchSample::new(930, 875),
        RawTouchSample::new(506, 485),
    ];
    for sample in valid_raw {
        let _ = update(&mut model, UiMsg::TouchCalRawSample(sample));
    }
    if !model
        .touch_cal()
        .is_some_and(TouchCalState::is_ready_to_save)
    {
        return Err("WF-02: valid 5-point samples did not solve calibration".to_owned());
    }

    for (idx, &raw) in valid_raw[0..4].iter().enumerate() {
        let _ = update(&mut model, UiMsg::TouchCalRawSample(raw));
        let Some(mapped) = model.touch_cal().and_then(|s| s.test_point) else {
            return Err("WF-02: test crosshair failed to map corner sample".to_owned());
        };
        let (tx, ty) = TOUCH_CAL_TARGETS[idx];
        if mapped.x.abs_diff(tx) > 4 || mapped.y.abs_diff(ty) > 4 {
            return Err(format!(
                "WF-02: corner {idx} exceeded 4 px accuracy ({:?} vs ({tx}, {ty}))",
                mapped
            ));
        }
    }

    // Tap [SAVE] button via TouchDown hit-test.
    let ready_plan = view(&model.snapshot());
    verify_plan_invariants(&ready_plan, false)?;
    let save_pt = TouchPoint::new_clamped(180, 420);
    if ready_plan.hit_test(save_pt) != Some(UiMsg::SaveTouchCal) {
        return Err("WF-02: [SAVE] button hit-test mismatch".to_owned());
    }
    let save_fx = update(&mut model, UiMsg::TouchDown(save_pt));
    if !save_fx.save_config || model.active_screen() != ScreenId::Utility {
        return Err("WF-02: [SAVE] did not trigger config save or return to Utility".to_owned());
    }

    let config_dir = out_dir.join("config");
    fs::create_dir_all(&config_dir)
        .map_err(|err| format!("WF-02: failed to create config dir: {err}"))?;
    let config_path = config_dir.join("sp16live.cbor");
    model
        .config()
        .save_atomic(&config_path)
        .map_err(|err| format!("WF-02: PlatformConfig::save_atomic failed: {err}"))?;

    let reloaded = PlatformConfig::load_from_file(&config_path)
        .map_err(|err| format!("WF-02: PlatformConfig::load_from_file failed: {err}"))?;
    if reloaded != *model.config()
        || reloaded.touch_calibration.determinant().abs() < MIN_CAL_DET
        || reloaded.touch_calibration == prior_cal
    {
        return Err("WF-02: reloaded PlatformConfig calibration validation failed".to_owned());
    }

    // Re-enter TouchCal, inject partial samples, and tap BACK -> saved calibration preserved.
    let _ = update(&mut model, UiMsg::StartTouchCal);
    let _ = update(
        &mut model,
        UiMsg::TouchCalRawSample(RawTouchSample::new(900, 120)),
    );
    let _ = update(
        &mut model,
        UiMsg::TouchCalRawSample(RawTouchSample::new(110, 120)),
    );
    let Some(back_act) = router.resolve(
        ControlId::BackBtn,
        GestureTrigger::Tap,
        modifier::NONE,
        PadMode::TrackTrigger,
    ) else {
        return Err("WF-02: BACK button did not resolve".to_owned());
    };
    let _ = update(&mut model, UiMsg::Surface(back_act));
    if model.active_screen() != ScreenId::Utility
        || model.touch_cal().is_some()
        || model.config().touch_calibration != reloaded.touch_calibration
    {
        return Err("WF-02: BACK abort corrupted saved touch calibration".to_owned());
    }

    Ok(config_path)
}

/// WF-03: Tap header nav targets exposed by the current 2-row chrome (`MIXER`, `BUSES (19)`,
/// `SONG`, `UTILITY`) plus Sequencer & Sampling screens, assert 52 px Header + >= 44x40 targets
/// + >= 13 px fonts -> tap physical HOME -> immediate Home return (0 ms timer) -> adjust K1..K6
/// > SHIFT + Tap K1..K6 resets every knob to exact default -> assert InputRouter rejects
/// > multi-modifier chords.
fn run_wf03(out_dir: &Path, captured: &mut Vec<(String, Vec<u8>)>) -> Result<(), String> {
    let mut model = AppModel::new();
    let router = InputRouter::new();

    if !validate_gesture_rules(GESTURE_RULES) || !validate_no_home_timers(GESTURE_RULES) {
        return Err("WF-03: GESTURE_RULES violated INV-V3-03 or INV-V3-04".to_owned());
    }

    fn find_nav_target(plan: &RenderPlan, screen: ScreenId) -> Option<TouchPoint> {
        let expected = UiMsg::NavScreen(screen);
        plan.hit_targets
            .iter()
            .chain(plan.compact_hit_targets.iter())
            .find(|t| t.action == expected)
            .map(|t| {
                let cx = (t.rect.x + (t.rect.w as i16) / 2).max(0) as u16;
                let cy = (t.rect.y + (t.rect.h as i16) / 2).max(0) as u16;
                TouchPoint::new_clamped(cx, cy)
            })
    }

    // Tap primary header nav targets present in the current two-layer chrome.
    let nav_targets: [(ScreenId, Option<&str>); 4] = [
        (ScreenId::Mixer, Some("mixer.png")),
        (ScreenId::FxBuses, Some("fx_buses.png")),
        (ScreenId::Arranger, Some("arranger.png")),
        (ScreenId::Utility, None),
    ];

    for (expected_screen, png_name) in nav_targets {
        let before_plan = view(&model.snapshot());
        let Some(pt) = find_nav_target(&before_plan, expected_screen) else {
            return Err(format!(
                "WF-03: header nav target missing for {:?}",
                expected_screen
            ));
        };
        if before_plan.hit_test(pt) != Some(UiMsg::NavScreen(expected_screen)) {
            return Err(format!(
                "WF-03: header nav target hit-test mismatch for {:?}",
                expected_screen
            ));
        }
        let _ = update(&mut model, UiMsg::TouchDown(pt));
        if model.active_screen() != expected_screen {
            return Err(format!(
                "WF-03: tapping header nav did not navigate to {:?}",
                expected_screen
            ));
        }
        let plan = view(&model.snapshot());
        verify_plan_invariants(&plan, true)?;
        if expected_screen == ScreenId::Arranger {
            for cmd in &plan.commands {
                if let DrawCmd::TextLabel { text, .. } | DrawCmd::StyledText { text, .. } = cmd {
                    if text.contains("0x") || text.contains("0X") {
                        return Err("WF-03: Arranger rendered raw uint16 hex string".to_owned());
                    }
                }
            }
        }
        if let Some(name) = png_name {
            render_and_capture_png(&plan, out_dir, name, captured)?;
        }
    }

    // Exercise TrackView navigation via the model (header chrome no longer exposes a TRK pill).
    let _ = update(&mut model, UiMsg::NavScreen(ScreenId::TrackView));
    if model.active_screen() != ScreenId::TrackView {
        return Err("WF-03: NavScreen(TrackView) did not navigate".to_owned());
    }
    let trk_plan = view(&model.snapshot());
    verify_plan_invariants(&trk_plan, true)?;
    render_and_capture_png(&trk_plan, out_dir, "track_view.png", captured)?;

    // Navigate to Sequencer and capture sequencer.png.
    let _ = update(&mut model, UiMsg::NavScreen(ScreenId::Sequencer));
    if model.active_screen() != ScreenId::Sequencer {
        return Err("WF-03: NavScreen(Sequencer) did not navigate".to_owned());
    }
    let seq_plan = view(&model.snapshot());
    verify_plan_invariants(&seq_plan, true)?;
    render_and_capture_png(&seq_plan, out_dir, "sequencer.png", captured)?;

    // Navigate to TrackView -> tap [SAMPLE] button -> capture sampling.png.
    let _ = update(&mut model, UiMsg::NavScreen(ScreenId::TrackView));
    let trk_plan = view(&model.snapshot());
    let Some(sample_btn_pt) = find_nav_target(&trk_plan, ScreenId::Sampling) else {
        return Err("WF-03: [SAMPLE] target missing on TrackView".to_owned());
    };
    if trk_plan.hit_test(sample_btn_pt) != Some(UiMsg::NavScreen(ScreenId::Sampling)) {
        return Err("WF-03: [SAMPLE] button hit-test mismatch on TrackView".to_owned());
    }
    let _ = update(&mut model, UiMsg::TouchDown(sample_btn_pt));
    if model.active_screen() != ScreenId::Sampling {
        return Err("WF-03: [SAMPLE] button did not navigate to Sampling".to_owned());
    }
    let samp_plan = view(&model.snapshot());
    verify_plan_invariants(&samp_plan, true)?;
    render_and_capture_png(&samp_plan, out_dir, "sampling.png", captured)?;

    // Tap physical HOME -> immediate return to Home in <= 1 frame (0 ms timer, INV-V3-04).
    let Some(home_act) = router.resolve(
        ControlId::HomeBtn,
        GestureTrigger::Tap,
        modifier::NONE,
        PadMode::TrackTrigger,
    ) else {
        return Err("WF-03: HOME tap did not resolve".to_owned());
    };
    let rev_before = model.snapshot().revision;
    let _ = update(&mut model, UiMsg::Surface(home_act));
    let rev_after = model.snapshot().revision;
    if model.active_screen() != ScreenId::Home || rev_after.wrapping_sub(rev_before) != 1 {
        return Err("WF-03: HOME tap did not return immediately in 1 frame".to_owned());
    }
    if router
        .resolve(
            ControlId::HomeBtn,
            GestureTrigger::DoubleTap,
            modifier::NONE,
            PadMode::TrackTrigger,
        )
        .is_some()
        || router
            .resolve(
                ControlId::HomeBtn,
                GestureTrigger::LongPressMs(500),
                modifier::NONE,
                PadMode::TrackTrigger,
            )
            .is_some()
    {
        return Err("WF-03: hidden timer bound to HOME (INV-V3-04)".to_owned());
    }

    // Adjust K1..K6 away from defaults, then SHIFT + Tap K1..K6 resets every knob (INV-V3-07).
    let deltas: [i16; KNOB_COUNT] = [-15, 15, 25, 25, -25, 10];
    for (col, &delta) in deltas.iter().enumerate() {
        let _ = update(
            &mut model,
            UiMsg::TurnKnob {
                col: col as u8,
                delta,
            },
        );
        if model.knobs()[col].value == DEFAULT_HOME_KNOBS[col].default_value {
            return Err(format!(
                "WF-03: knob K{} failed to move from default",
                col + 1
            ));
        }
    }

    let _ = update(&mut model, UiMsg::SetShift(true));
    for (col, knob_default) in DEFAULT_HOME_KNOBS.iter().enumerate() {
        if router.resolve(
            ControlId::EncoderTap(col as u8),
            GestureTrigger::Tap,
            modifier::SHIFT,
            PadMode::TrackTrigger,
        ) != Some(SurfaceAction::ResetBoundParam(col as u8))
        {
            return Err(format!(
                "WF-03: InputRouter SHIFT + EncoderTap({}) mismatch",
                col
            ));
        }
        let col_x = 2 + (col as u16) * 133 + 65;
        let _ = update(
            &mut model,
            UiMsg::TouchDown(TouchPoint::new_clamped(col_x, 456)),
        );
        if model.knobs()[col].value != knob_default.default_value {
            return Err(format!(
                "WF-03: SHIFT + Tap K{} failed to reset to default (got {}, expected {})",
                col + 1,
                model.knobs()[col].value,
                knob_default.default_value
            ));
        }
    }
    let _ = update(&mut model, UiMsg::SetShift(false));

    // Reject multi-modifier chords (INV-V3-03).
    let forbidden_chords = [
        modifier::SHIFT | modifier::FUNC,
        modifier::SHIFT | modifier::TRACK,
        modifier::COPY | modifier::DELETE,
        modifier::SCENE | modifier::PATTERN,
    ];
    for chord in forbidden_chords {
        if router
            .resolve(
                ControlId::HomeBtn,
                GestureTrigger::Tap,
                chord,
                PadMode::TrackTrigger,
            )
            .is_some()
        {
            return Err("WF-03: InputRouter accepted multi-modifier chord (INV-V3-03)".to_owned());
        }
    }

    // Verify UndoLog transaction + DamageTracker coalescing cap (<= 16 rects).
    model
        .begin_tx(1)
        .map_err(|_| "WF-03: UndoLog begin_tx failed".to_owned())?;
    model.dispatch(Command::SelectRack(RackId::from_const(2)));
    model.dispatch(Command::SelectTrack(TrackId::from_const(5)));
    model.dispatch(Command::SetPadMode(PadMode::Slice));
    model.dispatch(Command::SetScreen(ScreenId::Mixer));
    model.dispatch(Command::SetBpmX100(13_200));
    model
        .commit_tx()
        .map_err(|_| "WF-03: UndoLog commit_tx failed".to_owned())?;
    model.dispatch(Command::Undo);
    if model.bpm_x100() != DEFAULT_BPM_X100 || model.active_screen() != ScreenId::Home {
        return Err("WF-03: Undo did not restore previous state".to_owned());
    }
    model.dispatch(Command::Redo);
    if model.bpm_x100() != 13_200 || model.active_screen() != ScreenId::Mixer {
        return Err("WF-03: Redo did not reapply transaction".to_owned());
    }

    let mut tracker = DamageTracker::new();
    for i in 0..24i16 {
        tracker.mark_dirty(RectI16::new((i % 8) * 90, (i / 8) * 140, 48, 48));
    }
    if tracker.rects().len() > MAX_DAMAGE_RECTS {
        return Err("WF-03: DamageTracker exceeded MAX_DAMAGE_RECTS".to_owned());
    }

    Ok(())
}

/// Renders 0.5 s (22,050 frames @ 44.1 kHz) of clickless crossfaded stereo audio through
/// `StreamRing` + `NullAudioSink`, writes `<out_dir>/m0-smoke.wav`, and verifies header,
/// non-zero RMS, peak <= 1.0, and 0 NaN/Inf.
fn run_audio_verification(out_dir: &Path) -> Result<(PathBuf, WavStats), String> {
    if !run_dsp_neon_self_check() {
        return Err("sp16-dsp NEON/scalar self-check failed".to_owned());
    }

    let ring = StreamRing::new_power_of_two(512);
    let mut sink = NullAudioSink::new(WAV_SAMPLE_RATE_HZ, 2);
    let mut captured_audio = Vec::with_capacity(SMOKE_AUDIO_FRAMES * 2);

    let mut block_in = [0.0f32; SMOKE_BLOCK_FRAMES * 2];
    let mut block_out = [0.0f32; SMOKE_BLOCK_FRAMES * 2];
    let mut frame_cursor = 0usize;

    while frame_cursor < SMOKE_AUDIO_FRAMES {
        let frames_this_block = (SMOKE_AUDIO_FRAMES - frame_cursor).min(SMOKE_BLOCK_FRAMES);
        let samples_this_block = frames_this_block * 2;

        for i in 0..frames_this_block {
            let f = frame_cursor + i;
            let env_in = if f < SMOKE_FADE_FRAMES {
                (f as f32) / (SMOKE_FADE_FRAMES as f32)
            } else {
                1.0
            };
            let rem = SMOKE_AUDIO_FRAMES - 1 - f;
            let env_out = if rem < SMOKE_FADE_FRAMES {
                (rem as f32) / (SMOKE_FADE_FRAMES as f32)
            } else {
                1.0
            };
            let env = env_in.min(env_out) * 0.5;
            let t = (f as f32) / (WAV_SAMPLE_RATE_HZ as f32);
            block_in[i * 2] = (TAU * 220.0 * t).sin() * env;
            block_in[i * 2 + 1] = (TAU * 330.0 * t).sin() * env;
        }

        let pushed = ring.push(&block_in[..samples_this_block]);
        if pushed != samples_this_block {
            return Err("StreamRing push short write".to_owned());
        }
        let read = ring.read(&mut block_out[..samples_this_block]);
        if read != samples_this_block {
            return Err("StreamRing read short read".to_owned());
        }
        if ring.ack(read) != samples_this_block {
            return Err("StreamRing ack mismatch".to_owned());
        }

        let written_frames = sink
            .write_interleaved_f32(&block_out[..samples_this_block])
            .map_err(|_| "NullAudioSink write failed".to_owned())?;
        if written_frames != frames_this_block {
            return Err("NullAudioSink frame count mismatch".to_owned());
        }

        captured_audio.extend_from_slice(&block_out[..samples_this_block]);
        frame_cursor += frames_this_block;
    }

    if sink.frames_written() != SMOKE_AUDIO_FRAMES as u64 {
        return Err("NullAudioSink total frame count mismatch".to_owned());
    }
    if !sink.peak_observed().is_finite()
        || sink.peak_observed() > 1.0
        || sink.peak_observed() <= 0.1
    {
        return Err(format!(
            "NullAudioSink peak out of expected range: {}",
            sink.peak_observed()
        ));
    }

    let wav_path = out_dir.join("m0-smoke.wav");
    let write_stats = write_wav_stereo_f32(&wav_path, WAV_SAMPLE_RATE_HZ, &captured_audio)?;
    if write_stats.non_finite_scrubbed != 0 {
        return Err("non-finite samples detected in clean audio render".to_owned());
    }
    if write_stats.peak_abs > 1.0 || write_stats.rms <= 0.05 {
        return Err(format!(
            "WAV audio stats out of range (peak={}, rms={})",
            write_stats.peak_abs, write_stats.rms
        ));
    }

    let wav_bytes =
        fs::read(&wav_path).map_err(|err| format!("failed to read back WAV file: {err}"))?;
    let verified = verify_wav_stereo_pcm16(&wav_bytes, WAV_SAMPLE_RATE_HZ, SMOKE_AUDIO_FRAMES)?;
    if verified.peak_abs > 1.0 || verified.rms <= 0.05 {
        return Err(format!(
            "verified WAV stats out of range (peak={}, rms={})",
            verified.peak_abs, verified.rms
        ));
    }

    Ok((wav_path, write_stats))
}

fn verify_distinct_pngs(
    captured: &[(String, Vec<u8>)],
    scope: WorkflowScope,
) -> Result<Vec<String>, String> {
    let mut required: Vec<&str> = Vec::new();
    if scope.includes_m0() {
        required.extend_from_slice(&REQUIRED_SCREEN_PNGS);
    }
    if scope.includes_m1() {
        required.extend_from_slice(&REQUIRED_M1_PNGS);
    }
    if scope.includes_m2() {
        required.extend_from_slice(&REQUIRED_M2_PNGS);
    }
    if scope.includes_m3() {
        required.extend_from_slice(&REQUIRED_M3_PNGS);
    }
    if scope.includes_w3() {
        required.extend_from_slice(&REQUIRED_W3_PNGS);
    }

    if captured.len() != required.len() {
        return Err(format!(
            "expected {} screen PNGs for scope '{}', captured {}",
            required.len(),
            scope.as_str(),
            captured.len()
        ));
    }

    for req in &required {
        if !captured.iter().any(|(name, _)| name == req) {
            return Err(format!("missing required screen PNG '{req}'"));
        }
    }

    for i in 0..captured.len() {
        for j in (i + 1)..captured.len() {
            if captured[i].1 == captured[j].1 {
                return Err(format!(
                    "screens '{}' and '{}' produced identical PNGs",
                    captured[i].0, captured[j].0
                ));
            }
        }
    }

    Ok(captured.iter().map(|(name, _)| name.clone()).collect())
}

pub fn run_headless_smoke(out_dir: &Path) -> Result<SmokeReport, String> {
    run_headless_smoke_with_options(out_dir, WorkflowScope::All, DEFAULT_SOAK_BLOCKS)
}

pub fn run_headless_smoke_with_scope(
    out_dir: &Path,
    scope: WorkflowScope,
) -> Result<SmokeReport, String> {
    run_headless_smoke_with_options(out_dir, scope, DEFAULT_SOAK_BLOCKS)
}

pub fn run_headless_smoke_with_options(
    out_dir: &Path,
    scope: WorkflowScope,
    soak_blocks: usize,
) -> Result<SmokeReport, String> {
    fs::create_dir_all(out_dir)
        .map_err(|err| format!("failed to create out_dir '{}': {err}", out_dir.display()))?;

    let expected_png_cap = REQUIRED_SCREEN_PNGS.len()
        + REQUIRED_M1_PNGS.len()
        + REQUIRED_M2_PNGS.len()
        + REQUIRED_M3_PNGS.len()
        + REQUIRED_W3_PNGS.len();
    let mut captured: Vec<(String, Vec<u8>)> = Vec::with_capacity(expected_png_cap);
    let mut workflows: Vec<WorkflowRecord> = Vec::with_capacity(22);
    let mut wav_artifacts: Vec<WavArtifactReport> = Vec::with_capacity(11);
    let mut config_path: Option<PathBuf> = None;
    let mut bundle_path: Option<PathBuf> = None;
    let mut prj_dir: Option<PathBuf> = None;
    let mut recorded_soak_blocks: Option<usize> = None;
    let mut rss_bytes: Option<u64> = None;

    if scope.includes_m0() {
        run_wf01(out_dir, &mut captured)?;
        workflows.push(WorkflowRecord {
            id: "WF-01",
            milestone: "M0",
            name: "Zero-Flash Boot & Clean sp16boot Round-Trip",
            pngs: vec!["home.png".to_owned(), "power_sheet.png".to_owned()],
            wavs: Vec::new(),
            summary: "Home boot, 1500 ms PowerKeyDebouncer, PowerSheet [RETURN TO SP16BOOT], sealed HardMute PanelTxFrame CRC verified".to_owned(),
        });

        let cfg = run_wf02(out_dir, &mut captured)?;
        workflows.push(WorkflowRecord {
            id: "WF-02",
            milestone: "M0",
            name: "5-Point DSX1128 Resistive Touch Calibration",
            pngs: vec!["utility.png".to_owned(), "touch_cal.png".to_owned()],
            wavs: Vec::new(),
            summary: "Collinear singular rejected, 5-pt affine solved (<=4 px), PlatformConfig CBOR atomic save/reload & BACK abort verified".to_owned(),
        });
        config_path = Some(cfg);

        run_wf03(out_dir, &mut captured)?;
        let (m0_wav_path, m0_wav_stats) = run_audio_verification(out_dir)?;
        workflows.push(WorkflowRecord {
            id: "WF-03",
            milestone: "M0",
            name: "1-Hand Persistent Chrome & Modifier Constitution",
            pngs: vec![
                "track_view.png".to_owned(),
                "mixer.png".to_owned(),
                "fx_buses.png".to_owned(),
                "arranger.png".to_owned(),
                "sequencer.png".to_owned(),
                "sampling.png".to_owned(),
            ],
            wavs: vec!["m0-smoke.wav".to_owned()],
            summary: format!(
                "All 6 header pills, 0 ms HOME return, SHIFT+Tap K1..K6 reset, chord rejection, UndoLog, DamageTracker & m0-smoke.wav rms={:.3}",
                m0_wav_stats.rms
            ),
        });
        wav_artifacts.push(WavArtifactReport {
            filename: "m0-smoke.wav".to_owned(),
            path: m0_wav_path,
            stats: m0_wav_stats,
        });
    }

    if scope.includes_m1() {
        let m1_res = run_m1_workflows(out_dir, &mut captured)?;
        workflows.extend(m1_res.workflows);
        wav_artifacts.extend(m1_res.wav_artifacts);
        bundle_path = Some(m1_res.bundle_path);
    }

    if scope.includes_m2() {
        let m2_res = run_m2_workflows(out_dir, &mut captured)?;
        workflows.extend(m2_res.workflows);
        wav_artifacts.extend(m2_res.wav_artifacts);
    }

    if scope.includes_m3() {
        let m3_res = run_m3_workflows(out_dir, soak_blocks, &mut captured)?;
        workflows.extend(m3_res.workflows);
        wav_artifacts.extend(m3_res.wav_artifacts);
        prj_dir = Some(m3_res.prj_dir);
        recorded_soak_blocks = Some(m3_res.soak_blocks);
        rss_bytes = Some(m3_res.rss_bytes);
    }

    if scope.includes_w3() {
        let w3_res = run_w3_workflows(out_dir, &mut captured)?;
        workflows.extend(w3_res.workflows);
        wav_artifacts.extend(w3_res.wav_artifacts);
    }

    let png_files = verify_distinct_pngs(&captured, scope)?;
    let primary_wav = wav_artifacts
        .first()
        .ok_or_else(|| "no WAV artifacts produced by workflow run".to_owned())?;
    let wav_path = primary_wav.path.clone();
    let wav_stats = primary_wav.stats;

    let report_json_path = write_w2g_report_json(
        out_dir,
        scope,
        &workflows,
        &png_files,
        &wav_artifacts,
        config_path.as_deref(),
        bundle_path.as_deref(),
    )?;

    Ok(SmokeReport {
        scope,
        out_dir: out_dir.to_path_buf(),
        png_files,
        wav_path,
        wav_stats,
        wav_artifacts,
        config_path,
        bundle_path,
        prj_dir,
        soak_blocks: recorded_soak_blocks,
        rss_bytes,
        report_json_path,
        workflows,
    })
}
