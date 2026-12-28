use std::collections::BTreeMap;
use std::f32::consts::TAU;
use std::fs;
use std::path::Path;

use sp16_audio::{
    build_test_clap_elf, validate_armhf_clap_elf, AudioEngine, ClapFaultMode, ClapFaultyPlugin,
    ClapPreflightError, ClapQuarantineReason, ClapSlotRuntime, Prophet6Arbiter,
    Prophet6Owner as AudioProphet6Owner, RtCommand, CLAP_SINGLE_BLOCK_TIMEOUT_US,
    EF_ARM_ABI_FLOAT_HARD, EF_ARM_ABI_FLOAT_SOFT, EF_ARM_EABI_VER5, ELF_CLASS_32, EM_ARM, ET_DYN,
    PIN133_LOCKED_ZERO, PROPHET6_MAX_ACTIVE,
};
use sp16_core::{
    encode_beat_packet, encode_keepalive_packet, encode_status_packet, modifier, parse_packet,
    ControlId, FxSlotId, FxSlotTarget as CoreFxSlotTarget, GestureTrigger, InputRouter,
    MidiMessage, PadMode, ProDjLinkPacket, RackId, RawMidiParser, ScreenId, StaleMidiFilter,
    SurfaceAction, SyncGuard, SyncGuardError, TrackId, MIDI_STALE_DROP_US, PRO_DJ_LINK_BEAT_LEN,
    PRO_DJ_LINK_BEAT_PORT, PRO_DJ_LINK_KEEPALIVE_LEN, PRO_DJ_LINK_KEEPALIVE_PORT,
    PRO_DJ_LINK_NEUTRAL_PITCH, PRO_DJ_LINK_STATUS_MIN_LEN, PRO_DJ_LINK_STATUS_PORT,
};
use sp16_dsp::{
    peak_abs, wave_auto_slice_transients, wave_fade_in_out, wave_normalize_peak,
    wave_resample_scale, wave_reverse_in_place, wave_trim_range, FadeCurve, ResampleQuality,
    StudioFxKind, BLOCK_FRAMES, P6_HANDOFF_SAMPLES, P6_LAG_SAMPLES, SAMPLE_RATE_F32,
};
use sp16_model::{
    crc32c, encode_cbor, import_v1_bundle_readonly, sha256_hex, AppModel, AtomicFs, BundleError,
    CborValue, ClapPluginDescriptor, ClapPluginKind, Command, ContextAction, FxDescriptorId,
    FxPickerTab, FxSlotTarget as ModelFxSlotTarget, ModalSnapshot,
    Prophet6Owner as ModelProphet6Owner, UtilityTab, WaveEditState, DEFAULT_FX_PARAM,
    FX_PARAM_COUNT, MAX_WAVEFORM_PEAKS,
};
use sp16_ui::{update, view_with_telemetry, DrawCmd, TelemetrySnapshot, UiMsg};

use crate::m1::{
    append_block_main_stereo, check_block_output_clean, cleanup_bundle_artifacts, find_hit_center,
    is_strictly_clean_f32, make_sine_sample, plan_contains_text, render_and_capture_png_checked,
    telemetry_from_rt, write_and_verify_wav, WavArtifactReport, WorkflowRecord,
};

pub const REQUIRED_M2_PNGS: [&str; 7] = [
    "wf13-studio-eq-fft.png",
    "wf13-clap-plugin.png",
    "wf14-arranger-mask.png",
    "wf15-wave-edit.png",
    "wf16-prophet6-afs.png",
    "wf17-context-sheet.png",
    "wf17-midi-sync.png",
];

pub const REQUIRED_M2_WAVS: [&str; 3] = [
    "wf13-clap-fault.wav",
    "wf15-wave-edited.wav",
    "wf16-prophet6-handoff.wav",
];

#[derive(Clone, Debug)]
pub struct M2SuiteResult {
    pub workflows: Vec<WorkflowRecord>,
    pub wav_artifacts: Vec<WavArtifactReport>,
}

/// WF-13: Studio DSP + 32-bin FFT + CLAP Sandbox & Fault Containment.
///
/// - Assigns `StudioEq` on `R1 T1 FX1`, runs live audio verifying non-zero 32-bin FFT
///   `eq_spectrum`, and captures `wf13-studio-eq-fft.png`.
/// - Validates synthetic `armhf` CLAP ELF (`validate_armhf_clap_elf`), registers CLAP Instrument
///   and Effect in `AppModel`, opens `FxPickerSheet [PLUGIN]`, assigns to `FX2`, verifies
///   `K1..K6` remote controls render on screen (`wf13-clap-plugin.png`), and exercises
///   `ClapFaultyPlugin` auto-bypass/quarantine on `>= 10 ms` timeout and `5` NaN events while
///   keeping dry stereo audio clean and finite (`wf13-clap-fault.wav`).
fn run_wf13(
    out_dir: &Path,
    captured: &mut Vec<(String, Vec<u8>)>,
    wavs: &mut Vec<WavArtifactReport>,
) -> Result<WorkflowRecord, String> {
    let mut model = AppModel::new();
    let mut engine = AudioEngine::new();
    let r1 = RackId::from_const(0);
    let t1 = TrackId::from_const(0);

    // 1. Multi-harmonic tone so StudioEq 32-bin FFT lights multiple distinct frequency bins.
    let mut tone = Vec::with_capacity(4_096);
    for i in 0..4_096usize {
        let t = (i as f32) / SAMPLE_RATE_F32;
        let s = 0.40 * (TAU * 1_378.125 * t).sin() + 0.30 * (TAU * 2_756.25 * t).sin();
        tone.push(s);
    }
    engine
        .load_track_sample_mono(r1, t1, &tone)
        .map_err(|err| format!("WF-13: load_track_sample_mono failed: {err:?}"))?;

    let fx1_core = CoreFxSlotTarget::Track {
        rack: r1,
        track: t1,
        slot: FxSlotId::from_const(0),
    };
    let fx1_model = ModelFxSlotTarget::Track {
        rack: r1,
        track: t1,
        slot: 0,
    };
    engine
        .assign_studio_fx(fx1_core, StudioFxKind::Eq)
        .map_err(|err| format!("WF-13: assign_studio_fx StudioEq failed: {err:?}"))?;
    model.dispatch(Command::AssignFxSlot {
        target: fx1_model,
        descriptor: FxDescriptorId::STUDIO_EQ,
    });

    engine
        .push_command(RtCommand::TriggerTrack {
            rack: r1,
            track: t1,
            velocity: 127,
            pitch_semitones: 0,
            sample_offset: 0,
        })
        .map_err(|_| "WF-13: failed to enqueue TriggerTrack".to_owned())?;

    for blk in 0..8usize {
        let out = engine.process_block_with_elapsed_us(320.0);
        check_block_output_clean(out, &format!("WF-13 StudioEq block {blk}"))?;
    }

    let spec = *engine.last_eq_spectrum();
    let spec_peak = spec.iter().copied().fold(0.0f32, f32::max);
    if spec_peak <= 0.10 {
        return Err(format!(
            "WF-13: StudioEq 32-bin FFT eq_spectrum peak too low ({spec_peak:.4})"
        ));
    }
    if engine.last_telemetry().last_eq_spectrum != spec {
        return Err(
            "WF-13: RtTelemetry::last_eq_spectrum diverged from engine spectrum".to_owned(),
        );
    }

    let _ = update(&mut model, UiMsg::NavScreen(ScreenId::TrackView));
    let _ = update(&mut model, UiMsg::SelectTrackFxSlot(0));
    let live_tel = telemetry_from_rt(engine.last_telemetry());
    let eq_plan = view_with_telemetry(&model.snapshot(), &live_tel);
    if !plan_contains_text(&eq_plan, "RESPONSE") {
        return Err("WF-13: TrackView missing 'RESPONSE' StudioEq spectrum header".to_owned());
    }
    let eq_colors = render_and_capture_png_checked(
        &eq_plan,
        out_dir,
        "wf13-studio-eq-fft.png",
        true,
        captured,
    )?;

    // 2. Validate synthetic ELF32 armhf CLAP binary & reject non-armhf/softfp/missing-entry ELFs.
    let valid_elf = build_test_clap_elf(
        ELF_CLASS_32,
        ET_DYN,
        EM_ARM,
        EF_ARM_EABI_VER5 | EF_ARM_ABI_FLOAT_HARD,
        &["clap_entry"],
    );
    let parsed_elf = validate_armhf_clap_elf(&valid_elf)
        .map_err(|err| format!("WF-13: valid armhf CLAP ELF rejected: {err:?}"))?;
    if !parsed_elf.has_hard_float_abi || !parsed_elf.has_clap_entry {
        return Err(
            "WF-13: valid armhf CLAP ELF metadata missing hard-float/clap_entry".to_owned(),
        );
    }
    let x64_elf = build_test_clap_elf(2, ET_DYN, 62, 0, &["clap_entry"]);
    if validate_armhf_clap_elf(&x64_elf) != Err(ClapPreflightError::UnsupportedClass(2)) {
        return Err("WF-13: validate_armhf_clap_elf failed to reject x86_64 ELF".to_owned());
    }
    let softfp_elf = build_test_clap_elf(
        ELF_CLASS_32,
        ET_DYN,
        EM_ARM,
        EF_ARM_EABI_VER5 | EF_ARM_ABI_FLOAT_SOFT,
        &["clap_entry"],
    );
    if !matches!(
        validate_armhf_clap_elf(&softfp_elf),
        Err(ClapPreflightError::MissingHardFloatAbi(_))
    ) {
        return Err(
            "WF-13: validate_armhf_clap_elf failed to reject soft-float ARM ELF".to_owned(),
        );
    }

    // 3. Register CLAP Instrument & Effect in AppModel, open FxPickerSheet [PLUGIN], assign to FX2.
    let inst_desc = ClapPluginDescriptor {
        id: "org.sp16.synth.acid303".to_owned(),
        name: "ACID 303".to_owned(),
        vendor: "SP16 LAB".to_owned(),
        kind: ClapPluginKind::Instrument,
        abi_verified: true,
        remote_controls: [
            "CUTOFF".to_owned(),
            "RESO".to_owned(),
            "ENV MOD".to_owned(),
            "DECAY".to_owned(),
            "ACCENT".to_owned(),
            "SLIDE".to_owned(),
        ],
    };
    let fx_desc = ClapPluginDescriptor {
        id: "org.sp16.fx.tape".to_owned(),
        name: "TAPE ECHO".to_owned(),
        vendor: "SP16 LAB".to_owned(),
        kind: ClapPluginKind::Effect,
        abi_verified: true,
        remote_controls: [
            "TIME".to_owned(),
            "FDBK".to_owned(),
            "WOW".to_owned(),
            "FLUTTR".to_owned(),
            "TONE".to_owned(),
            "MIX".to_owned(),
        ],
    };
    let inst_id = inst_desc.descriptor_id();
    model.dispatch(Command::RegisterClapPlugin(inst_desc));
    model.dispatch(Command::RegisterClapPlugin(fx_desc));

    let _ = update(&mut model, UiMsg::SelectTrackFxSlot(1));
    let _ = update(&mut model, UiMsg::SelectorPush);
    let expected_fx2 = ModelFxSlotTarget::Track {
        rack: r1,
        track: t1,
        slot: 1,
    };
    if !model.fx_picker().open || model.fx_picker().target != expected_fx2 {
        return Err("WF-13: FxPickerSheet did not open bound to R1 T1 FX2".to_owned());
    }
    let _ = update(&mut model, UiMsg::SetFxPickerTab(FxPickerTab::Plugin));
    let picker_plan = view_with_telemetry(&model.snapshot(), &live_tel);
    for needle in ["ACID 303", "TAPE ECHO", "INST", "FX"] {
        if !plan_contains_text(&picker_plan, needle) {
            return Err(format!(
                "WF-13: FxPickerSheet [PLUGIN] tab missing '{needle}'"
            ));
        }
    }

    // Assign ACID 303 to FX2 and verify FX1 (StudioEq) stayed intact + K1..K6 labels render!
    let _ = update(&mut model, UiMsg::SelectorPush);
    if model.fx_picker().open
        || model.track(r1, t1).fx_slots[1].descriptor != Some(inst_id)
        || model.track(r1, t1).fx_slots[0].descriptor != Some(FxDescriptorId::STUDIO_EQ)
    {
        return Err("WF-13: assigning CLAP plugin to FX2 failed or overwrote FX1".to_owned());
    }

    let clap_plan = view_with_telemetry(&model.snapshot(), &live_tel);
    for lbl in ["CUTOFF", "RESO", "ENV MOD", "DECAY", "ACCENT", "SLIDE"] {
        if !plan_contains_text(&clap_plan, lbl) {
            return Err(format!(
                "WF-13: CLAP K1..K6 remote control label '{lbl}' missing on TrackView"
            ));
        }
    }
    let clap_colors = render_and_capture_png_checked(
        &clap_plan,
        out_dir,
        "wf13-clap-plugin.png",
        true,
        captured,
    )?;

    // 4. ClapFaultyPlugin quarantine verification: >= 10 ms single-block timeout & 5 NaN events
    //    while dry audio remains clean, finite, and clickless (`wf13-clap-fault.wav`).
    let mut timeout_slot = ClapSlotRuntime::new(Box::new(ClapFaultyPlugin::new(
        "org.sp16.fault.timeout10ms",
        ClapFaultMode::BlockOverrunUs(CLAP_SINGLE_BLOCK_TIMEOUT_US),
    )));
    let mut nan_slot = ClapSlotRuntime::new(Box::new(ClapFaultyPlugin::new(
        "org.sp16.fault.nan5",
        ClapFaultMode::EmitNanEveryBlock,
    )));

    let total_blocks = 128usize;
    let total_frames = total_blocks * BLOCK_FRAMES;
    let fade_frames = 128usize;
    let mut clap_audio = Vec::with_capacity(total_frames * 2);

    for blk in 0..total_blocks {
        let mut dry_l = [0.0f32; BLOCK_FRAMES];
        let mut dry_r = [0.0f32; BLOCK_FRAMES];
        for i in 0..BLOCK_FRAMES {
            let f = blk * BLOCK_FRAMES + i;
            let env_in = if f < fade_frames {
                (f as f32) / (fade_frames as f32)
            } else {
                1.0
            };
            let rem = total_frames - 1 - f;
            let env_out = if rem < fade_frames {
                (rem as f32) / (fade_frames as f32)
            } else {
                1.0
            };
            let env = env_in.min(env_out) * 0.55;
            let t = (f as f32) / SAMPLE_RATE_F32;
            dry_l[i] = (TAU * 220.0 * t).sin() * env;
            dry_r[i] = (TAU * 330.0 * t).sin() * env;
        }
        let orig_l = dry_l;
        let orig_r = dry_r;

        if blk < 64 {
            let res = timeout_slot.process_block(&mut dry_l, &mut dry_r);
            if blk == 0
                && (!res.newly_quarantined
                    || !timeout_slot.is_quarantined()
                    || !timeout_slot.is_auto_bypassed()
                    || timeout_slot.quarantine_reason()
                        != Some(ClapQuarantineReason::SingleBlockTimeout {
                            elapsed_us: CLAP_SINGLE_BLOCK_TIMEOUT_US,
                        }))
            {
                return Err(
                    "WF-13: >=10 ms ClapFaultyPlugin did not trigger immediate quarantine"
                        .to_owned(),
                );
            }
            for i in 0..BLOCK_FRAMES {
                if !is_strictly_clean_f32(dry_l[i])
                    || !is_strictly_clean_f32(dry_r[i])
                    || (dry_l[i] - orig_l[i]).abs() > 1e-5
                    || (dry_r[i] - orig_r[i]).abs() > 1e-5
                {
                    return Err(
                        "WF-13: timeout-quarantined CLAP slot corrupted dry passthrough audio"
                            .to_owned(),
                    );
                }
            }
        } else {
            let nan_blk = blk - 64;
            let res = nan_slot.process_block_with_elapsed_us(&mut dry_l, &mut dry_r, 60);
            for i in 0..BLOCK_FRAMES {
                if !is_strictly_clean_f32(dry_l[i]) || !is_strictly_clean_f32(dry_r[i]) {
                    return Err(
                        "WF-13: NaN/Inf escaped ClapSlotRuntime fault containment!".to_owned()
                    );
                }
            }
            if nan_blk < 4 && nan_slot.is_quarantined() {
                return Err("WF-13: NaN CLAP slot quarantined before 5 events".to_owned());
            }
            if nan_blk == 4
                && (!res.newly_quarantined
                    || !nan_slot.is_quarantined()
                    || !nan_slot.is_auto_bypassed()
                    || nan_slot.quarantine_reason()
                        != Some(ClapQuarantineReason::NanInfLimit { events: 5 }))
            {
                return Err(
                    "WF-13: 5-NaN ClapFaultyPlugin did not quarantine on 5th event".to_owned(),
                );
            }
            if nan_blk >= 4 {
                for i in 0..BLOCK_FRAMES {
                    if (dry_l[i] - orig_l[i]).abs() > 1e-5 || (dry_r[i] - orig_r[i]).abs() > 1e-5 {
                        return Err(
                            "WF-13: NaN-quarantined CLAP slot did not restore clean dry passthrough"
                                .to_owned(),
                        );
                    }
                }
            }
        }

        for i in 0..BLOCK_FRAMES {
            clap_audio.push(dry_l[i]);
            clap_audio.push(dry_r[i]);
        }
    }

    let wav_rep = write_and_verify_wav(out_dir, "wf13-clap-fault.wav", &clap_audio, 0.10)?;
    let summary = format!(
        "StudioEq 32-bin FFT peak={spec_peak:.3} (colors={eq_colors}); armhf CLAP ELF validated, ACID 303 K1..K6 bound to FX2 (colors={clap_colors}); 10 ms timeout & 5-NaN quarantined cleanly (WAV rms={:.3})",
        wav_rep.stats.rms
    );
    wavs.push(wav_rep);

    Ok(WorkflowRecord {
        id: "WF-13",
        milestone: "M2",
        name: "Studio DSP + 32-bin FFT + CLAP Sandbox & Fault Containment",
        pngs: vec![
            "wf13-studio-eq-fft.png".to_owned(),
            "wf13-clap-plugin.png".to_owned(),
        ],
        wavs: vec!["wf13-clap-fault.wav".to_owned()],
        summary,
    })
}

/// WF-14: Arranger Visual `4x4` Rack Mask (`INV-V3-11`).
///
/// Adds Arranger sections, toggles racks via `ArrangerToggleRackMask`, verifies `Undo`/`Redo`,
/// asserts ZERO raw `0x` hex mask strings in the `RenderPlan`, and renders `wf14-arranger-mask.png`.
fn run_wf14(
    out_dir: &Path,
    captured: &mut Vec<(String, Vec<u8>)>,
) -> Result<WorkflowRecord, String> {
    let mut model = AppModel::new();
    let _ = update(&mut model, UiMsg::NavScreen(ScreenId::Arranger));
    if model.active_screen() != ScreenId::Arranger {
        return Err("WF-14: failed to open Arranger screen".to_owned());
    }

    // Add 2 Arranger sections via touch hit-testing on [+ SECT].
    for expected_len in [1usize, 2usize] {
        let cur_plan = view_with_telemetry(
            &model.snapshot(),
            &TelemetrySnapshot::from_snapshot(&model.snapshot()),
        );
        let add_pt = find_hit_center(&cur_plan, UiMsg::ArrangerAddSection, "[+ SECT]")?;
        let _ = update(&mut model, UiMsg::TouchDown(add_pt));
        if model.arranger().sections.len() != expected_len {
            return Err(format!(
                "WF-14: expected {expected_len} arranger sections, got {}",
                model.arranger().sections.len()
            ));
        }
    }

    // Select section 0 and adjust bar length +1 -> 5 bars.
    let _ = update(&mut model, UiMsg::ArrangerSelectSection(0));
    let sec_plan = view_with_telemetry(
        &model.snapshot(),
        &TelemetrySnapshot::from_snapshot(&model.snapshot()),
    );
    let plus_bar_pt = find_hit_center(
        &sec_plan,
        UiMsg::ArrangerAdjustSectionBars {
            section: 0,
            delta: 1,
        },
        "[+ BAR]",
    )?;
    let _ = update(&mut model, UiMsg::TouchDown(plus_bar_pt));
    if model.arranger().sections[0].bars != 5 {
        return Err(format!(
            "WF-14: expected section 0 bars == 5, got {}",
            model.arranger().sections[0].bars
        ));
    }

    // Toggle racks R01, R02, R06, R16 via visual 4x4 grid touch targets.
    let toggle_racks = [
        RackId::from_const(0),
        RackId::from_const(1),
        RackId::from_const(5),
        RackId::from_const(15),
    ];
    for rack in toggle_racks {
        let p = view_with_telemetry(
            &model.snapshot(),
            &TelemetrySnapshot::from_snapshot(&model.snapshot()),
        );
        let tile_pt = find_hit_center(
            &p,
            UiMsg::ArrangerToggleRackMask { section: 0, rack },
            "Arranger 4x4 rack tile",
        )?;
        let _ = update(&mut model, UiMsg::TouchDown(tile_pt));
        if !model.arranger().sections[0].is_rack_enabled(rack) {
            return Err(format!(
                "WF-14: rack R{:02} did not enable via ArrangerToggleRackMask",
                rack.get() + 1
            ));
        }
    }

    // Verify Undo / Redo on ArrangerToggleRackMask (`R09`).
    let r9 = RackId::from_const(8);
    let mask_before = model.arranger().sections[0].rack_mask;
    let p_pre = view_with_telemetry(
        &model.snapshot(),
        &TelemetrySnapshot::from_snapshot(&model.snapshot()),
    );
    let r9_pt = find_hit_center(
        &p_pre,
        UiMsg::ArrangerToggleRackMask {
            section: 0,
            rack: r9,
        },
        "Arranger R09 tile",
    )?;
    let _ = update(&mut model, UiMsg::TouchDown(r9_pt));
    let mask_toggled = model.arranger().sections[0].rack_mask;
    if mask_toggled == mask_before || !model.arranger().sections[0].is_rack_enabled(r9) {
        return Err("WF-14: toggling R09 did not update Arranger rack_mask".to_owned());
    }

    model.dispatch(Command::Undo);
    if model.arranger().sections[0].rack_mask != mask_before {
        return Err("WF-14: Undo did not restore previous Arranger rack_mask".to_owned());
    }
    model.dispatch(Command::Redo);
    if model.arranger().sections[0].rack_mask != mask_toggled {
        return Err("WF-14: Redo did not reapply ArrangerToggleRackMask".to_owned());
    }

    let final_plan = view_with_telemetry(
        &model.snapshot(),
        &TelemetrySnapshot::from_snapshot(&model.snapshot()),
    );
    // Strict INV-V3-11: ZERO raw `0x` / `0X` hex strings anywhere in ViewTree!
    for cmd in &final_plan.commands {
        if let DrawCmd::TextLabel { text, .. } | DrawCmd::StyledText { text, .. } = cmd {
            if text.contains("0x") || text.contains("0X") {
                return Err(format!(
                    "WF-14: INV-V3-11 violation — raw hex string '{text}' rendered on Arranger"
                ));
            }
        }
    }

    let colors = render_and_capture_png_checked(
        &final_plan,
        out_dir,
        "wf14-arranger-mask.png",
        true,
        captured,
    )?;

    Ok(WorkflowRecord {
        id: "WF-14",
        milestone: "M2",
        name: "Arranger Visual 4x4 Rack Mask & Undo/Redo (INV-V3-11)",
        pngs: vec!["wf14-arranger-mask.png".to_owned()],
        wavs: Vec::new(),
        summary: format!(
            "2 sections created, 5 racks toggled via visual 4x4 grid, Undo/Redo exact, 0 raw '0x' hex strings in ViewTree, PNG colors={colors}"
        ),
    })
}

/// WF-15: Live Sampling & Wave Edit.
///
/// Generates a real drum-transient audio buffer, executes `wave_trim_range`,
/// `wave_normalize_peak`, `wave_fade_in_out`, `wave_auto_slice_transients` (`>= 2` slices),
/// `wave_reverse_in_place`, and `wave_resample_scale`, mirrors into `AppModel` `WaveEdit*`
/// commands, renders `wf15-wave-edit.png`, and writes `wf15-wave-edited.wav`.
fn run_wf15(
    out_dir: &Path,
    captured: &mut Vec<(String, Vec<u8>)>,
    wavs: &mut Vec<WavArtifactReport>,
) -> Result<WorkflowRecord, String> {
    // 1. Generate real 12,288-frame drum loop with 4 crisp transients surrounded by trim padding.
    let raw_len = 12_288usize;
    let mut raw_buf = vec![0.0f32; raw_len];
    let hit_offsets = [1_024usize, 3_584, 6_144, 8_704];
    let hit_freqs = [110.0f32, 220.0, 440.0, 165.0];
    for (&offset, &freq) in hit_offsets.iter().zip(hit_freqs.iter()) {
        for k in 0..900usize {
            let env = (1.0 - (k as f32) / 900.0).powf(1.5);
            let tone = (TAU * freq * (k as f32) / SAMPLE_RATE_F32).sin();
            raw_buf[offset + k] = 0.42 * env * tone;
        }
    }

    // 2. Trim range [512..11_776) -> 11,264 frames.
    let trim_start = 512usize;
    let trim_end = 11_776usize;
    let mut trimmed = vec![0.0f32; trim_end - trim_start];
    let trimmed_len = wave_trim_range(&raw_buf, trim_start, trim_end, &mut trimmed);
    if trimmed_len != trim_end - trim_start {
        return Err(format!(
            "WF-15: wave_trim_range returned {trimmed_len}, expected {}",
            trim_end - trim_start
        ));
    }

    // 3. Normalize peak to 0.99.
    let norm_gain = wave_normalize_peak(&mut trimmed[..trimmed_len]);
    let norm_peak = peak_abs(&trimmed[..trimmed_len]);
    if norm_gain <= 1.5 || (norm_peak - 0.99).abs() > 0.02 {
        return Err(format!(
            "WF-15: wave_normalize_peak failed (gain={norm_gain:.3}, peak={norm_peak:.4})"
        ));
    }

    // 4. Equal-power fade in/out (64 frames each).
    wave_fade_in_out(&mut trimmed[..trimmed_len], 64, 64, FadeCurve::EqualPower);
    if trimmed[0].abs() > 1e-6 || trimmed[trimmed_len - 1].abs() > 1e-6 {
        return Err("WF-15: wave_fade_in_out did not zero endpoints".to_owned());
    }

    // 5. Auto-slice transients before reverse (assert >= 2 slices found!).
    let mut slice_buf = [0usize; 16];
    let found_slices = wave_auto_slice_transients(&trimmed[..trimmed_len], 0.55, &mut slice_buf);
    if found_slices < 2 {
        return Err(format!(
            "WF-15: wave_auto_slice_transients found {found_slices} slices (< 2)"
        ));
    }

    // 6. Reverse in place and verify reversal symmetry.
    let probe_idx = 520usize;
    let before_probe = trimmed[probe_idx];
    let before_mirror = trimmed[trimmed_len - 1 - probe_idx];
    wave_reverse_in_place(&mut trimmed[..trimmed_len]);
    if (trimmed[probe_idx] - before_mirror).abs() > 1e-6
        || (trimmed[trimmed_len - 1 - probe_idx] - before_probe).abs() > 1e-6
    {
        return Err("WF-15: wave_reverse_in_place did not reverse samples cleanly".to_owned());
    }

    // 7. Hermite resample scale (0.8x speed -> 125% duration).
    let target_cap = ((trimmed_len as f64) / 0.8).ceil() as usize + 16;
    let mut scaled = vec![0.0f32; target_cap];
    let scaled_len = wave_resample_scale(
        &trimmed[..trimmed_len],
        &mut scaled,
        0.8,
        ResampleQuality::Hermite,
    );
    let expected_scaled_len = ((trimmed_len as f64) / 0.8).round() as usize;
    if scaled_len <= trimmed_len || scaled_len.abs_diff(expected_scaled_len) > 2 {
        return Err(format!(
            "WF-15: wave_resample_scale(0.8) returned length {scaled_len}, expected ~{expected_scaled_len} (> {trimmed_len})"
        ));
    }
    let compare_len = trimmed_len.min(scaled_len);
    if !(0..compare_len).any(|i| (scaled[i] - trimmed[i]).abs() > 1e-4) {
        return Err("WF-15: wave_resample_scale(0.8) produced identity copy".to_owned());
    }
    for &s in &scaled[..scaled_len] {
        if !is_strictly_clean_f32(s) {
            return Err("WF-15: non-finite/subnormal sample after wave_resample_scale".to_owned());
        }
    }

    // Convert edited mono buffer to stereo interleaved f32 (scaled gently to keep headroom <= 0.80)
    // and write wf15-wave-edited.wav.
    let mut stereo_interleaved = Vec::with_capacity(scaled_len * 2);
    for &s in &scaled[..scaled_len] {
        let out_s = s * 0.75;
        stereo_interleaved.push(out_s);
        stereo_interleaved.push(out_s);
    }
    let wav_rep = write_and_verify_wav(out_dir, "wf15-wave-edited.wav", &stereo_interleaved, 0.05)?;

    // 8. Mirror full Wave Edit workflow into AppModel with REAL PCM waveform peaks & render wf15-wave-edit.png.
    let mut model = AppModel::new();
    let r1 = RackId::from_const(0);
    let t1 = TrackId::from_const(0);
    model.dispatch(Command::SetTrackSample {
        rack: r1,
        track: t1,
        sample_id: Some("drums/break_loop.wav".to_owned()),
    });
    model.dispatch(Command::WaveEditLoadBuffer {
        rack: r1,
        track: t1,
        total_frames: raw_len,
    });
    let waveform_peaks =
        WaveEditState::compute_waveform_peaks(&scaled[..scaled_len], MAX_WAVEFORM_PEAKS);
    if waveform_peaks.len() < 64 || !waveform_peaks.iter().any(|&(lo, hi)| lo < -20 || hi > 20) {
        return Err("WF-15: computed real PCM waveform_peaks are empty or silent".to_owned());
    }
    model.dispatch(Command::SetTrackWaveformPeaks {
        rack: r1,
        track: t1,
        peaks: waveform_peaks.clone(),
    });
    model.dispatch(Command::WaveEditSetWaveformPeaks(waveform_peaks));

    let _ = update(&mut model, UiMsg::NavScreen(ScreenId::Sampling));
    let _ = update(&mut model, UiMsg::WaveEditToggleRecord);
    let _ = update(&mut model, UiMsg::WaveEditToggleResample);
    model.dispatch(Command::WaveEditTrim {
        start: trim_start,
        end: trim_end,
    });
    model.dispatch(Command::WaveEditNormalize);
    model.dispatch(Command::WaveEditFade {
        fade_in_frames: 64,
        fade_out_frames: 64,
    });
    model.dispatch(Command::WaveEditReverse);
    let markers: Vec<usize> = slice_buf[..found_slices].to_vec();
    model.dispatch(Command::WaveEditAutoSlice(markers));
    model.dispatch(Command::WaveEditScale(125));

    if !model.wave_edit().normalized
        || !model.wave_edit().reversed
        || model.wave_edit().slice_markers.len() != found_slices
        || model.wave_edit().scale_pct != 125
        || model.wave_edit().waveform_peaks.is_empty()
    {
        return Err("WF-15: AppModel WaveEdit state mismatch after mirroring edits".to_owned());
    }

    let wave_plan = view_with_telemetry(
        &model.snapshot(),
        &TelemetrySnapshot::from_snapshot(&model.snapshot()),
    );
    let expected_slice_label = format!("SLICES: {found_slices}");
    if !plan_contains_text(&wave_plan, "REC: ON")
        || !plan_contains_text(&wave_plan, &expected_slice_label)
    {
        return Err(format!(
            "WF-15: Sampling ViewTree missing REC: ON or '{expected_slice_label}'"
        ));
    }
    let has_real_waveform = wave_plan
        .commands
        .iter()
        .any(|cmd| matches!(cmd, DrawCmd::Waveform { peaks, .. } if !peaks.is_empty()));
    if !has_real_waveform {
        return Err(
            "WF-15: Sampling ViewTree did not emit DrawCmd::Waveform with real PCM peaks"
                .to_owned(),
        );
    }
    let colors =
        render_and_capture_png_checked(&wave_plan, out_dir, "wf15-wave-edit.png", true, captured)?;

    let summary = format!(
        "Trimmed {trimmed_len} f, norm gain={norm_gain:.2}x, equal-power fade, {found_slices} slices detected, reversed & Hermite resampled to {scaled_len} f; WAV rms={:.3}, PNG colors={colors}",
        wav_rep.stats.rms
    );
    wavs.push(wav_rep);

    Ok(WorkflowRecord {
        id: "WF-15",
        milestone: "M2",
        name: "Live Sampling & Wave Edit (Trim/Norm/Fade/Rev/Slice/Scale)",
        pngs: vec!["wf15-wave-edit.png".to_owned()],
        wavs: vec!["wf15-wave-edited.wav".to_owned()],
        summary,
    })
}

/// WF-16: Prophet-6 AFS Exclusive Arbitration & Signed Ping Calibration (`RED-01`, `ERR-11`).
///
/// Claims Prophet-6 AFS on `Master`, switches exclusively to `R1 T1`, verifies `maxActive = 1`,
/// `pin133_locked_zero == true`, `256`-sample handoff smooth audio (`max_delta < 0.35`), and
/// strictly signed ping correlation detecting exact `36`-sample lag with negative polarity ->
/// renders `wf16-prophet6-afs.png` + writes `wf16-prophet6-handoff.wav`.
fn run_wf16(
    out_dir: &Path,
    captured: &mut Vec<(String, Vec<u8>)>,
    wavs: &mut Vec<WavArtifactReport>,
) -> Result<WorkflowRecord, String> {
    if !PIN133_LOCKED_ZERO || PROPHET6_MAX_ACTIVE != 1 {
        return Err("WF-16: compile-time Prophet-6 ERR-11 / maxActive invariant failed".to_owned());
    }

    let mut model = AppModel::new();
    let mut engine = AudioEngine::new();
    let r1 = RackId::from_const(0);
    let t1 = TrackId::from_const(0);

    let _ = update(&mut model, UiMsg::NavScreen(ScreenId::FxBuses));

    // 1. Claim Master via real UI touch hit-test and mirror in AudioEngine.
    let p0 = view_with_telemetry(
        &model.snapshot(),
        &TelemetrySnapshot::from_snapshot(&model.snapshot()),
    );
    let claim_mst_pt = find_hit_center(
        &p0,
        UiMsg::Prophet6Claim(ModelProphet6Owner::Master),
        "[CLAIM MST]",
    )?;
    let _ = update(&mut model, UiMsg::TouchDown(claim_mst_pt));
    engine.claim_prophet6(AudioProphet6Owner::Master);

    if model.prophet6().owner != ModelProphet6Owner::Master
        || model.prophet6().active_owner_count() != 1
        || !model.prophet6().pin133_locked_zero
        || engine.prophet6.owner() != AudioProphet6Owner::Master
        || engine.prophet6.active_count() != 1
        || !engine.prophet6.pin133_locked_zero()
        || engine.prophet6.handoff_remaining_samples() != P6_HANDOFF_SAMPLES
    {
        return Err("WF-16: Prophet-6 Master claim invariant failed".to_owned());
    }

    // 2. Load continuous smooth 220 Hz sine tone and process steady-state blocks on Master.
    let tone = make_sine_sample(220.0, 16_384, 0.55, 128);
    engine
        .load_track_sample_mono(r1, t1, &tone)
        .map_err(|err| format!("WF-16: failed to load Prophet-6 test tone: {err:?}"))?;
    engine
        .push_command(RtCommand::TriggerTrack {
            rack: r1,
            track: t1,
            velocity: 127,
            pitch_semitones: 0,
            sample_offset: 0,
        })
        .map_err(|_| "WF-16: failed to enqueue TriggerTrack".to_owned())?;

    let pre_blocks = 24usize;
    let post_blocks = 72usize;
    let mut handoff_audio = Vec::with_capacity((pre_blocks + post_blocks) * BLOCK_FRAMES * 2);

    let mut prev_l = 0.0f32;
    let mut prev_r = 0.0f32;
    for blk in 0..pre_blocks {
        let out = engine.process_block_with_elapsed_us(300.0);
        check_block_output_clean(out, &format!("WF-16 pre-handoff block {blk}"))?;
        append_block_main_stereo(out, &mut handoff_audio);
        prev_l = out.main_l[BLOCK_FRAMES - 1];
        prev_r = out.main_r[BLOCK_FRAMES - 1];
    }

    // 3. Switch exclusive ownership from Master -> R1 T1 via real touch target!
    let p_mst = view_with_telemetry(
        &model.snapshot(),
        &TelemetrySnapshot::from_snapshot(&model.snapshot()),
    );
    let claim_trk_pt = find_hit_center(
        &p_mst,
        UiMsg::Prophet6Claim(ModelProphet6Owner::Track(r1, t1)),
        "[CLAIM TRK]",
    )?;
    let _ = update(&mut model, UiMsg::TouchDown(claim_trk_pt));
    engine.claim_prophet6(AudioProphet6Owner::Track(r1, t1));

    if model.prophet6().owner != ModelProphet6Owner::Track(r1, t1)
        || model.prophet6().active_owner_count() != 1
        || !model.prophet6().pin133_locked_zero
        || engine.prophet6.owner() != AudioProphet6Owner::Track(r1, t1)
        || engine.prophet6.previous_owner() != AudioProphet6Owner::Master
        || engine.prophet6.active_count() != 1
        || !engine.prophet6.pin133_locked_zero()
        || !engine.prophet6.is_handoff_active()
        || engine.prophet6.handoff_remaining_samples() != P6_HANDOFF_SAMPLES
    {
        return Err(
            "WF-16: Prophet-6 exclusive Master -> R1 T1 handoff invariant failed".to_owned(),
        );
    }

    // Process across the 256-sample equal-power handoff and measure max sample-to-sample delta.
    let mut max_delta = 0.0f32;
    for blk in 0..post_blocks {
        let out = engine.process_block_with_elapsed_us(300.0);
        check_block_output_clean(out, &format!("WF-16 post-handoff block {blk}"))?;
        for i in 0..BLOCK_FRAMES {
            let dl = (out.main_l[i] - prev_l).abs();
            let dr = (out.main_r[i] - prev_r).abs();
            max_delta = max_delta.max(dl).max(dr);
            prev_l = out.main_l[i];
            prev_r = out.main_r[i];
        }
        append_block_main_stereo(out, &mut handoff_audio);
    }

    if engine.prophet6.is_handoff_active() {
        return Err("WF-16: Prophet-6 256-sample handoff did not complete".to_owned());
    }
    if max_delta >= 0.35 {
        return Err(format!(
            "WF-16: Prophet-6 handoff discontinuity max_delta={max_delta:.4} >= 0.35"
        ));
    }

    // Apply clickless 128-frame tail fade on the rendered WAV buffer.
    let total_wav_frames = handoff_audio.len() / 2;
    let tail_fade = 128usize.min(total_wav_frames);
    for i in 0..tail_fade {
        let frame_idx = total_wav_frames - tail_fade + i;
        let g = ((tail_fade - 1 - i) as f32) / (tail_fade as f32);
        handoff_audio[frame_idx * 2] *= g;
        handoff_audio[frame_idx * 2 + 1] *= g;
    }

    let wav_rep = write_and_verify_wav(out_dir, "wf16-prophet6-handoff.wav", &handoff_audio, 0.10)?;

    // 4. Strictly signed ping calibration (`RED-01`: exact 36-sample lag, negative polarity, no abs()).
    let mut ping_send = [0.0f32; 128];
    let mut ping_ret_inv = [0.0f32; 128];
    let mut ping_ret_pos = [0.0f32; 128];
    for (i, sample) in ping_send.iter_mut().enumerate().take(32) {
        *sample = (TAU * 4.0 * (i as f32) / 32.0).sin();
    }
    for i in 0..32 {
        ping_ret_inv[i + P6_LAG_SAMPLES] = -0.95 * ping_send[i];
        ping_ret_pos[i + P6_LAG_SAMPLES] = 0.95 * ping_send[i];
    }

    let ping_rep = engine.calibrate_prophet6_ping(&ping_send, &ping_ret_inv, 64);
    if ping_rep.measured_lag_samples != P6_LAG_SAMPLES
        || ping_rep.signed_correlation >= -0.95
        || !ping_rep.inverted_return_valid
    {
        return Err(format!(
            "WF-16: signed ping failed (lag={}, corr={:.4}, valid={})",
            ping_rep.measured_lag_samples,
            ping_rep.signed_correlation,
            ping_rep.inverted_return_valid
        ));
    }
    let pos_rep = Prophet6Arbiter::calibrate_signed_ping(&ping_send, &ping_ret_pos, 64);
    if pos_rep.inverted_return_valid {
        return Err("WF-16: signed ping accepted non-inverted positive return".to_owned());
    }

    // 5. Render FxBuses Prophet-6 AFS view with live telemetry (`wf16-prophet6-afs.png`).
    let _ = update(&mut model, UiMsg::TurnKnob { col: 0, delta: -8 });
    let live_tel = telemetry_from_rt(engine.last_telemetry());
    let p6_plan = view_with_telemetry(&model.snapshot(), &live_tel);
    if !plan_contains_text(&p6_plan, "AFS: R01·T01")
        || !plan_contains_text(&p6_plan, "ANALOG FILTER · SAFE DIGITAL SEND")
    {
        return Err(
            "WF-16: FxBuses missing 'AFS: R01·T01' or analog filter safe digital send badge"
                .to_owned(),
        );
    }
    let colors =
        render_and_capture_png_checked(&p6_plan, out_dir, "wf16-prophet6-afs.png", true, captured)?;

    let summary = format!(
        "Exclusive Master->R1T1 (maxActive=1, pin133=0); 256-smp handoff max_delta={max_delta:.4} (<0.35), WAV rms={:.3}; signed ping lag={} corr={:.3}; PNG colors={colors}",
        wav_rep.stats.rms, ping_rep.measured_lag_samples, ping_rep.signed_correlation
    );
    wavs.push(wav_rep);

    Ok(WorkflowRecord {
        id: "WF-16",
        milestone: "M2",
        name: "Prophet-6 AFS Exclusive Arbitration & Signed Ping (RED-01, ERR-11)",
        pngs: vec!["wf16-prophet6-afs.png".to_owned()],
        wavs: vec!["wf16-prophet6-handoff.wav".to_owned()],
        summary,
    })
}

fn encode_v1_fx_slot_cbor(descriptor: Option<FxDescriptorId>) -> CborValue {
    let desc_val = match descriptor {
        Some(id) => CborValue::Unsigned(u64::from(id.raw())),
        None => CborValue::Null,
    };
    let params = CborValue::Array(
        (0..FX_PARAM_COUNT)
            .map(|_| CborValue::Float64(f64::from(DEFAULT_FX_PARAM)))
            .collect(),
    );
    CborValue::Map(vec![
        (CborValue::Text("descriptor".to_owned()), desc_val),
        (
            CborValue::Text("bypassed".to_owned()),
            CborValue::Bool(false),
        ),
        (CborValue::Text("params".to_owned()), params),
    ])
}

fn snapshot_dir_sha256(dir: &Path) -> Result<BTreeMap<String, String>, String> {
    let mut map = BTreeMap::new();
    let entries =
        fs::read_dir(dir).map_err(|err| format!("WF-17: failed to read v1 bundle dir: {err}"))?;
    for entry_res in entries {
        let entry = entry_res.map_err(|err| format!("WF-17: read_dir entry error: {err}"))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let bytes =
            fs::read(entry.path()).map_err(|err| format!("WF-17: read file {name}: {err}"))?;
        map.insert(name, sha256_hex(&bytes));
    }
    Ok(map)
}

/// WF-17: Context Action Sheet (`SHIFT+SelectorPush`), Global Undo (`SHIFT+BACK`), Global Panic
/// (`SHIFT+STOP`), Pro DJ Link `SYNC_GUARD`/`STAGE_LOCK`, RawMIDI `50 ms` stale drop, and
/// `.sixteen` CBOR v1 read-only migration.
fn run_wf17(
    out_dir: &Path,
    captured: &mut Vec<(String, Vec<u8>)>,
) -> Result<WorkflowRecord, String> {
    let mut model = AppModel::new();
    let mut engine = AudioEngine::new();
    let router = InputRouter::new();
    let r1 = RackId::from_const(0);
    let t1 = TrackId::from_const(0);
    let t2 = TrackId::from_const(1);

    // 1. Seed R1 T1 with a sample in both AppModel & AudioEngine.
    model.dispatch(Command::SetTrackSample {
        rack: r1,
        track: t1,
        sample_id: Some("drums/kick_909.wav".to_owned()),
    });
    let tone = make_sine_sample(220.0, 4_096, 0.60, 32);
    engine
        .load_track_sample_mono(r1, t1, &tone)
        .map_err(|err| format!("WF-17: load_track_sample_mono failed: {err:?}"))?;

    // 2. Drive real InputRouter gesture: SHIFT + SelectorPush -> ContextSheet!
    let Some(open_ctx) = router.resolve(
        ControlId::SelectorPush,
        GestureTrigger::Tap,
        modifier::SHIFT,
        PadMode::TrackTrigger,
    ) else {
        return Err("WF-17: SHIFT + SelectorPush did not resolve".to_owned());
    };
    if open_ctx != SurfaceAction::OPEN_CONTEXT_SHEET {
        return Err(format!(
            "WF-17: expected OPEN_CONTEXT_SHEET, got {open_ctx:?}"
        ));
    }
    let _ = update(&mut model, UiMsg::Surface(open_ctx));
    if model.snapshot().active_modal() != Some(ModalSnapshot::ContextSheet) {
        return Err("WF-17: SHIFT + SelectorPush did not open ContextSheet".to_owned());
    }

    let ctx_plan = view_with_telemetry(
        &model.snapshot(),
        &TelemetrySnapshot::from_snapshot(&model.snapshot()),
    );
    for lbl in [
        "COPY TRACK",
        "PASTE TRACK",
        "CLEAR TRACK",
        "DUP RACK",
        "CLEAR PAT",
        "ASSIGN P6 AFS",
    ] {
        if !plan_contains_text(&ctx_plan, lbl) {
            return Err(format!("WF-17: ContextSheet missing button '{lbl}'"));
        }
    }
    let ctx_colors = render_and_capture_png_checked(
        &ctx_plan,
        out_dir,
        "wf17-context-sheet.png",
        true,
        captured,
    )?;

    // Copy R1 T1 via real touch target, select R1 T2, reopen ContextSheet, and Paste onto R1 T2!
    let copy_pt = find_hit_center(
        &ctx_plan,
        UiMsg::ExecuteContextAction(ContextAction::CopyTrack),
        "[COPY TRACK]",
    )?;
    let _ = update(&mut model, UiMsg::TouchDown(copy_pt));
    if model.context_sheet().clipboard_track.is_none() || model.context_sheet().open {
        return Err("WF-17: [COPY TRACK] did not populate clipboard and close sheet".to_owned());
    }

    model.dispatch(Command::SelectTrack(t2));
    let _ = update(&mut model, UiMsg::Surface(open_ctx));
    let paste_plan = view_with_telemetry(
        &model.snapshot(),
        &TelemetrySnapshot::from_snapshot(&model.snapshot()),
    );
    let paste_pt = find_hit_center(
        &paste_plan,
        UiMsg::ExecuteContextAction(ContextAction::PasteTrack),
        "[PASTE TRACK]",
    )?;
    let _ = update(&mut model, UiMsg::TouchDown(paste_pt));
    if model.track(r1, t2).sample_id.as_deref() != Some("drums/kick_909.wav") {
        return Err("WF-17: [PASTE TRACK] did not copy sample onto R1 T2".to_owned());
    }

    // 3. Drive real InputRouter gesture: SHIFT + BACK -> Global Undo reverts PasteTrack!
    let Some(undo_act) = router.resolve(
        ControlId::BackBtn,
        GestureTrigger::Tap,
        modifier::SHIFT,
        PadMode::TrackTrigger,
    ) else {
        return Err("WF-17: SHIFT + BACK did not resolve".to_owned());
    };
    if undo_act != SurfaceAction::GLOBAL_UNDO {
        return Err(format!("WF-17: expected GLOBAL_UNDO, got {undo_act:?}"));
    }
    let _ = update(&mut model, UiMsg::Surface(undo_act));
    if model.track(r1, t2).sample_id.is_some() {
        return Err("WF-17: SHIFT + BACK Global Undo did not revert PasteTrack".to_owned());
    }

    // 4. Drive real InputRouter gesture: SHIFT + STOP -> Global Panic silences live voices!
    let _ = update(&mut model, UiMsg::TogglePlay);
    engine.seq.play();
    engine
        .push_command(RtCommand::TriggerTrack {
            rack: r1,
            track: t1,
            velocity: 127,
            pitch_semitones: 0,
            sample_offset: 0,
        })
        .map_err(|_| "WF-17: TriggerTrack ring full".to_owned())?;
    let live_blk = engine.process_block_with_elapsed_us(300.0).clone();
    check_block_output_clean(&live_blk, "WF-17 pre-panic")?;
    if engine.voices.active_voice_count() == 0 || peak_abs(&live_blk.main_l) <= 0.10 {
        return Err("WF-17: live voice did not sound before Global Panic".to_owned());
    }

    let Some(panic_act) = router.resolve(
        ControlId::TransportStop,
        GestureTrigger::Tap,
        modifier::SHIFT,
        PadMode::TrackTrigger,
    ) else {
        return Err("WF-17: SHIFT + STOP did not resolve".to_owned());
    };
    if panic_act != SurfaceAction::GLOBAL_PANIC {
        return Err(format!("WF-17: expected GLOBAL_PANIC, got {panic_act:?}"));
    }
    let fx_panic = update(&mut model, UiMsg::Surface(panic_act));
    if !fx_panic.request_panic || model.is_playing() {
        return Err("WF-17: SHIFT + STOP did not emit request_panic and stop model".to_owned());
    }
    engine
        .push_command(RtCommand::GlobalPanic)
        .map_err(|_| "WF-17: GlobalPanic ring full".to_owned())?;
    let panic_blk = engine.process_block_with_elapsed_us(300.0).clone();
    check_block_output_clean(&panic_blk, "WF-17 panic block")?;
    let silent_blk = engine.process_block_with_elapsed_us(300.0).clone();
    check_block_output_clean(&silent_blk, "WF-17 post-panic block")?;
    if engine.voices.active_voice_count() != 0
        || engine.seq.playing
        || engine.global_panic_count() != 1
        || peak_abs(&silent_blk.main_l) >= 1e-6
    {
        return Err("WF-17: RtCommand::GlobalPanic did not silence live voices".to_owned());
    }

    // 5. Pro DJ Link packet round-trip + SyncGuard / STAGE_LOCK (`TM-V3-12`).
    let mut ka_buf = [0u8; PRO_DJ_LINK_BEAT_LEN];
    let link_local_ip = [169, 254, 16, 16];
    let ka_len = encode_keepalive_packet(&mut ka_buf, 2, link_local_ip, b"TORAIZ SP-16")
        .map_err(|err| format!("WF-17: encode_keepalive_packet failed: {err:?}"))?;
    if ka_len != PRO_DJ_LINK_KEEPALIVE_LEN {
        return Err(format!("WF-17: unexpected KeepAlive length {ka_len}"));
    }
    let ka_pkt = parse_packet(PRO_DJ_LINK_KEEPALIVE_PORT, &ka_buf[..ka_len])
        .map_err(|err| format!("WF-17: parse KeepAlive failed: {err:?}"))?;

    let mut beat_buf = [0u8; PRO_DJ_LINK_BEAT_LEN];
    encode_beat_packet(&mut beat_buf, 1, b"CDJ-3000", 12_800, 1, 468)
        .map_err(|err| format!("WF-17: encode_beat_packet failed: {err:?}"))?;
    let beat_pkt = parse_packet(PRO_DJ_LINK_BEAT_PORT, &beat_buf)
        .map_err(|err| format!("WF-17: parse Beat failed: {err:?}"))?;

    let mut status_buf = [0u8; PRO_DJ_LINK_STATUS_MIN_LEN];
    encode_status_packet(
        &mut status_buf,
        1,
        b"CDJ-3000",
        true,
        true,
        12_800,
        PRO_DJ_LINK_NEUTRAL_PITCH,
    )
    .map_err(|err| format!("WF-17: encode_status_packet failed: {err:?}"))?;
    let status_pkt = parse_packet(PRO_DJ_LINK_STATUS_PORT, &status_buf)
        .map_err(|err| format!("WF-17: parse Status failed: {err:?}"))?;

    if !matches!(
        ka_pkt,
        ProDjLinkPacket::KeepAlive {
            device_num: 2,
            ip_v4,
            ..
        } if ip_v4 == link_local_ip
    ) || !matches!(
        beat_pkt,
        ProDjLinkPacket::Beat {
            bpm_x100: 12_800,
            ..
        }
    ) || !matches!(
        status_pkt,
        ProDjLinkPacket::Status {
            playing: true,
            master: true,
            bpm_x100: 12_800,
            ..
        }
    ) {
        return Err("WF-17: Pro DJ Link packet round-trip mismatch".to_owned());
    }

    let mut guard = SyncGuard::new(12_000);
    if guard.evaluate_packet(&ka_pkt, 1_000) != Ok(None)
        || guard.evaluate_packet(&beat_pkt, 2_000) != Err(SyncGuardError::StageLocked)
        || guard.evaluate_packet(&status_pkt, 3_000) != Err(SyncGuardError::StageLocked)
    {
        return Err("WF-17: SyncGuard STAGE_LOCK did not block external Beat/Status".to_owned());
    }
    guard.set_stage_lock(false);
    if guard.evaluate_packet(&beat_pkt, 10_000) != Ok(Some(12_800))
        || !matches!(
            guard.evaluate_bpm(15_500),
            Err(SyncGuardError::BpmJumpRejected { .. })
        )
    {
        return Err(
            "WF-17: SyncGuard unlocked BPM acceptance / >15 BPM jump guard failed".to_owned(),
        );
    }

    // 6. RawMIDI byte-stream parser + 50 ms StaleMidiFilter.
    let mut midi_parser = RawMidiParser::new();
    let raw_bytes: [u8; 10] = [0x91, 60, 118, 0xF8, 64, 102, 0xF0, 0x7E, 0x01, 0xF7];
    let mut parsed_msgs = Vec::new();
    for b in raw_bytes {
        if let Some(msg) = midi_parser.feed(b) {
            parsed_msgs.push(msg);
        }
    }
    if parsed_msgs
        != vec![
            MidiMessage::NoteOn {
                ch: 1,
                note: 60,
                vel: 118,
            },
            MidiMessage::Clock,
            MidiMessage::NoteOn {
                ch: 1,
                note: 64,
                vel: 102,
            },
        ]
    {
        return Err(format!(
            "WF-17: RawMidiParser output mismatch: {parsed_msgs:?}"
        ));
    }

    let mut stale_filter = StaleMidiFilter::new();
    let note_ev = MidiMessage::NoteOn {
        ch: 1,
        note: 60,
        vel: 118,
    };
    if stale_filter.max_age_us() != MIDI_STALE_DROP_US
        || stale_filter.filter(note_ev, 50_000, 62_000) != Some(note_ev)
        || stale_filter.filter(note_ev, 50_000, 105_000).is_some()
        || stale_filter.dropped_count() != 1
        || stale_filter.filter(MidiMessage::Clock, 50_000, 130_000) != Some(MidiMessage::Clock)
    {
        return Err("WF-17: StaleMidiFilter 50 ms stale-drop check failed".to_owned());
    }

    // 7. Navigate to Utility -> MIDI/SYNC, enable STAGE LOCK + CLOCK TX, capture wf17-midi-sync.png.
    let _ = update(&mut model, UiMsg::NavScreen(ScreenId::Utility));
    let _ = update(&mut model, UiMsg::SelectUtilityTab(UtilityTab::MidiSync));
    let midi_before = view_with_telemetry(
        &model.snapshot(),
        &TelemetrySnapshot::from_snapshot(&model.snapshot()),
    );
    let sl_pt = find_hit_center(&midi_before, UiMsg::SetStageLock(true), "[STAGE LOCK]")?;
    let fx_sl = update(&mut model, UiMsg::TouchDown(sl_pt));
    let clk_pt = find_hit_center(&midi_before, UiMsg::SetMidiClockTx(true), "[CLOCK TX]")?;
    let fx_clk = update(&mut model, UiMsg::TouchDown(clk_pt));
    if !fx_sl.save_config
        || !fx_clk.save_config
        || !model.pro_dj_link().stage_lock
        || !model.midi().clock_tx
    {
        return Err("WF-17: Utility MidiSync STAGE LOCK / CLOCK TX toggles failed".to_owned());
    }
    let midi_after = view_with_telemetry(
        &model.snapshot(),
        &TelemetrySnapshot::from_snapshot(&model.snapshot()),
    );
    if !plan_contains_text(&midi_after, "STAGE LOCK: ON")
        || !plan_contains_text(&midi_after, "SYNC GUARD: ON")
        || !plan_contains_text(&midi_after, "CLOCK TX: ON")
    {
        return Err(
            "WF-17: MidiSync screen missing active STAGE LOCK / SYNC GUARD / CLOCK TX badges"
                .to_owned(),
        );
    }
    let midi_colors =
        render_and_capture_png_checked(&midi_after, out_dir, "wf17-midi-sync.png", true, captured)?;

    // 8. Strictly read-only `.sixteen` CBOR v1 bundle migration (`import_v1_bundle_readonly`).
    let v1_stem = "wf17-legacy-v1.sixteen";
    cleanup_bundle_artifacts(out_dir, v1_stem);
    let v1_dir = out_dir.join(v1_stem);
    fs::create_dir_all(&v1_dir)
        .map_err(|err| format!("WF-17: failed to create v1 bundle dir: {err}"))?;

    let project_cbor = CborValue::Map(vec![
        (
            CborValue::Text("schema_version".to_owned()),
            CborValue::Unsigned(1),
        ),
        (
            CborValue::Text("bpm_x100".to_owned()),
            CborValue::Unsigned(12_650),
        ),
        (
            CborValue::Text("swing_pct".to_owned()),
            CborValue::Unsigned(56),
        ),
    ]);
    let project_bytes =
        encode_cbor(&project_cbor).map_err(|err| format!("WF-17: encode v1 project: {err}"))?;

    let track0_cbor = CborValue::Map(vec![
        (
            CborValue::Text("track_index".to_owned()),
            CborValue::Unsigned(0),
        ),
        (
            CborValue::Text("name".to_owned()),
            CborValue::Text("V1_KICK".to_owned()),
        ),
        (
            CborValue::Text("sample_id".to_owned()),
            CborValue::Text("samples/v1_kick.wav".to_owned()),
        ),
        (
            CborValue::Text("pattern_length".to_owned()),
            CborValue::Unsigned(12),
        ),
        (
            CborValue::Text("fx_slots".to_owned()),
            CborValue::Array(vec![
                encode_v1_fx_slot_cbor(Some(FxDescriptorId::STOCK_FILTER)),
                encode_v1_fx_slot_cbor(Some(FxDescriptorId::STOCK_DELAY)),
            ]),
        ),
    ]);
    let scene01_cbor = CborValue::Map(vec![
        (
            CborValue::Text("schema_version".to_owned()),
            CborValue::Unsigned(1),
        ),
        (
            CborValue::Text("rack_index".to_owned()),
            CborValue::Unsigned(0),
        ),
        (
            CborValue::Text("name".to_owned()),
            CborValue::Text("DRUMS_V1".to_owned()),
        ),
        (
            CborValue::Text("tracks".to_owned()),
            CborValue::Array(vec![track0_cbor]),
        ),
    ]);
    let scene01_bytes =
        encode_cbor(&scene01_cbor).map_err(|err| format!("WF-17: encode v1 scene01: {err}"))?;

    let manifest_cbor = CborValue::Map(vec![
        (
            CborValue::Text("magic".to_owned()),
            CborValue::Text("SP16V1".to_owned()),
        ),
        (
            CborValue::Text("format_version".to_owned()),
            CborValue::Unsigned(1),
        ),
        (
            CborValue::Text("project_name".to_owned()),
            CborValue::Text("WF17-LegacyV1".to_owned()),
        ),
        (
            CborValue::Text("chunks".to_owned()),
            CborValue::Array(vec![
                CborValue::Map(vec![
                    (
                        CborValue::Text("path".to_owned()),
                        CborValue::Text("project.cbor".to_owned()),
                    ),
                    (
                        CborValue::Text("bytes".to_owned()),
                        CborValue::Unsigned(project_bytes.len() as u64),
                    ),
                    (
                        CborValue::Text("crc32c".to_owned()),
                        CborValue::Unsigned(u64::from(crc32c(&project_bytes))),
                    ),
                    (
                        CborValue::Text("sha256".to_owned()),
                        CborValue::Text(sha256_hex(&project_bytes)),
                    ),
                ]),
                CborValue::Map(vec![
                    (
                        CborValue::Text("path".to_owned()),
                        CborValue::Text("scene-01.cbor".to_owned()),
                    ),
                    (
                        CborValue::Text("bytes".to_owned()),
                        CborValue::Unsigned(scene01_bytes.len() as u64),
                    ),
                    (
                        CborValue::Text("crc32c".to_owned()),
                        CborValue::Unsigned(u64::from(crc32c(&scene01_bytes))),
                    ),
                    (
                        CborValue::Text("sha256".to_owned()),
                        CborValue::Text(sha256_hex(&scene01_bytes)),
                    ),
                ]),
            ]),
        ),
    ]);
    let manifest_bytes =
        encode_cbor(&manifest_cbor).map_err(|err| format!("WF-17: encode v1 manifest: {err}"))?;

    fs::write(v1_dir.join("manifest.cbor"), &manifest_bytes)
        .map_err(|err| format!("WF-17: write v1 manifest: {err}"))?;
    fs::write(v1_dir.join("project.cbor"), &project_bytes)
        .map_err(|err| format!("WF-17: write v1 project: {err}"))?;
    fs::write(v1_dir.join("scene-01.cbor"), &scene01_bytes)
        .map_err(|err| format!("WF-17: write v1 scene-01: {err}"))?;

    let digests_before = snapshot_dir_sha256(&v1_dir)?;
    let migrated = import_v1_bundle_readonly(&v1_dir)
        .map_err(|err| format!("WF-17: import_v1_bundle_readonly failed: {err}"))?;
    let digests_after = snapshot_dir_sha256(&v1_dir)?;

    if digests_before != digests_after {
        return Err("WF-17: import_v1_bundle_readonly modified source v1 bundle!".to_owned());
    }
    if migrated.project_name() != "WF17-LegacyV1"
        || migrated.bpm_x100() != 12_650
        || migrated.swing_pct() != 56
        || migrated.track(r1, t1).fx_slots[0].descriptor != Some(FxDescriptorId::STOCK_FILTER)
        || migrated.track(r1, t1).fx_slots[1].descriptor != Some(FxDescriptorId::STOCK_DELAY)
        || migrated.track(r1, t1).fx_slots[2].descriptor.is_some()
    {
        return Err("WF-17: migrated v1 AppModel fields/FX slots mismatch".to_owned());
    }
    if AtomicFs::load_bundle(&v1_dir).err() != Some(BundleError::InvalidMagic) {
        return Err("WF-17: v2 AtomicFs::load_bundle did not reject v1 bundle".to_owned());
    }

    Ok(WorkflowRecord {
        id: "WF-17",
        milestone: "M2",
        name: "ContextSheet + Global Undo/Panic + Pro DJ Link/MIDI + v1 Migration",
        pngs: vec![
            "wf17-context-sheet.png".to_owned(),
            "wf17-midi-sync.png".to_owned(),
        ],
        wavs: Vec::new(),
        summary: format!(
            "SHIFT+SelectorPush/BACK/STOP verified (voices silenced); Pro DJ Link STAGE_LOCK + RawMIDI 50 ms drop + read-only CBOR v1 migration exact; PNG colors={ctx_colors}/{midi_colors}"
        ),
    })
}

pub fn run_m2_workflows(
    out_dir: &Path,
    captured_pngs: &mut Vec<(String, Vec<u8>)>,
) -> Result<M2SuiteResult, String> {
    let mut workflows = Vec::with_capacity(5);
    let mut wav_artifacts = Vec::with_capacity(3);

    workflows.push(run_wf13(out_dir, captured_pngs, &mut wav_artifacts)?);
    workflows.push(run_wf14(out_dir, captured_pngs)?);
    workflows.push(run_wf15(out_dir, captured_pngs, &mut wav_artifacts)?);
    workflows.push(run_wf16(out_dir, captured_pngs, &mut wav_artifacts)?);
    workflows.push(run_wf17(out_dir, captured_pngs)?);

    Ok(M2SuiteResult {
        workflows,
        wav_artifacts,
    })
}
