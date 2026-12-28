//! PR #16 Wave 4 exhaustive executable coverage for `AudioEngine` `RtCommand` surface,
//! `process_block` telemetry, `rt-audit` zero-allocation ticks, and `render_offline` edge cases.

use std::f32::consts::TAU;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(feature = "rt-audit")]
use sp16_audio::rt_audit;
use sp16_audio::{
    render_offline, AudioEngine, BlockOutput, FxSlotKind, LiveSamplerSource, LiveSamplerState,
    MidiOutEvent, OfflineRenderConfig, OfflineRenderMode, OfflineWavBitDepth, OutputRoute,
    Prophet6Owner, RenderTailMode, RtCommand, SliceRegion, StretchMode,
};
use sp16_core::{
    FxSlotId, FxSlotTarget, PatternId, RackId, SendBusId, StepIdx, TrackId, XyFxMode, XyFxParams,
};
use sp16_dsp::{
    AhdsrParams, DelayMode, FxParams, LfoMode, LfoShape, ModDest, ModSource, ModSourcesInput,
    PlaybackMode, SamplerQuality, SidechainNode, StockFxKind, StudioFxKind, SvfMode, TempoDivision,
};
use sp16_seq::{
    ChordType, LaunchQuantize, PatternLaunchScope, RecordQuantize, ScaleKind, StepEvent,
};

#[cfg(feature = "rt-audit")]
#[global_allocator]
static W4_AUDIO_RT_ALLOC: rt_audit::CountingRtAllocator = rt_audit::CountingRtAllocator::new();

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

trait TestUnwrap<T> {
    fn test(self, ctx: &str) -> Result<T, String>;
}

impl<T> TestUnwrap<T> for Option<T> {
    fn test(self, ctx: &str) -> Result<T, String> {
        match self {
            Some(v) => Ok(v),
            None => Err(format!("expected Some: {ctx}")),
        }
    }
}

impl<T, E: std::fmt::Debug> TestUnwrap<T> for Result<T, E> {
    fn test(self, ctx: &str) -> Result<T, String> {
        match self {
            Ok(v) => Ok(v),
            Err(e) => Err(format!("expected Ok: {ctx}: {e:?}")),
        }
    }
}

fn is_strictly_clean(x: f32) -> bool {
    let bits = x.to_bits();
    let exp = bits & 0x7F80_0000;
    if exp == 0x7F80_0000 {
        return false;
    }
    if exp == 0 && (bits & 0x007F_FFFF) != 0 {
        return false;
    }
    true
}

fn assert_slice_clean(samples: &[f32], name: &str) -> Result<(), String> {
    for (idx, &s) in samples.iter().enumerate() {
        if !is_strictly_clean(s) {
            return Err(format!(
                "dirty sample in {name}[{idx}]: {:#010x}",
                s.to_bits()
            ));
        }
    }
    Ok(())
}

fn assert_block_clean(out: &BlockOutput) -> Result<(), String> {
    for (ch_idx, ch) in out.tdm.iter().enumerate() {
        assert_slice_clean(ch, &format!("tdm[{ch_idx}]"))?;
    }
    assert_slice_clean(&out.main_l, "main_l")?;
    assert_slice_clean(&out.main_r, "main_r")?;
    assert_slice_clean(&out.cue_l, "cue_l")?;
    assert_slice_clean(&out.cue_r, "cue_r")?;
    assert_slice_clean(&out.p6_send_l, "p6_send_l")?;
    assert_slice_clean(&out.p6_send_r, "p6_send_r")?;
    Ok(())
}

fn process_one(engine: &mut AudioEngine) -> Result<(), String> {
    #[cfg(feature = "rt-audit")]
    rt_audit::reset_rt_alloc_count();
    let out = engine.process_block();
    #[cfg(feature = "rt-audit")]
    {
        let allocs = rt_audit::rt_alloc_count();
        if allocs != 0 {
            return Err(format!("RT allocation violation: {allocs} heap ops"));
        }
    }
    assert_block_clean(out)?;
    if !is_strictly_clean(engine.last_telemetry().dsp_load_pct) {
        return Err("telemetry dsp_load_pct is not finite".to_owned());
    }
    for (idx, &bin) in engine.last_eq_spectrum().iter().enumerate() {
        if !is_strictly_clean(bin) {
            return Err(format!("dirty eq spectrum bin {idx}"));
        }
    }
    Ok(())
}

fn run_cmds(engine: &mut AudioEngine, cmds: &[RtCommand]) -> Result<(), String> {
    for &cmd in cmds {
        engine
            .push_command(cmd)
            .map_err(|_ret| format!("command ring rejected {cmd:?}"))?;
    }
    process_one(engine)
}

fn sine(len: usize, freq_hz: f32) -> Vec<f32> {
    (0..len)
        .map(|i| 0.55 * (TAU * freq_hz * (i as f32) / 44_100.0).sin())
        .collect()
}

fn peak(buf: &[f32]) -> f32 {
    buf.iter().fold(0.0f32, |acc, &v| acc.max(v.abs()))
}

fn drain_midi(engine: &AudioEngine) -> Vec<MidiOutEvent> {
    let mut events = Vec::new();
    while let Some(ev) = engine.pop_midi_out() {
        events.push(ev);
    }
    events
}

fn target_track(rack: RackId, track: TrackId, slot: u8) -> Result<FxSlotTarget, String> {
    Ok(FxSlotTarget::Track {
        rack,
        track,
        slot: FxSlotId::new(slot).test("valid fx slot")?,
    })
}

#[test]
fn engine_transport_mix_monitor_and_live_sampler_commands() -> Result<(), String> {
    let mut engine = AudioEngine::new();
    let r0 = RackId::from_const(0);
    let t0 = TrackId::from_const(0);
    let fx_target = target_track(r0, t0, 0)?;

    // Transport: Play -> SetBpmX100 -> Continue/Stop -> SetSongPosition -> Panic.
    run_cmds(
        &mut engine,
        &[
            RtCommand::SetBpmX100(12_800),
            RtCommand::Play,
            RtCommand::SetFocusedRack(RackId::from_const(3)),
            RtCommand::SetFocusedFxTarget(fx_target),
        ],
    )?;
    assert!(engine.seq.playing);
    assert_eq!(engine.seq.bpm_x100, 12_800);
    assert_eq!(engine.last_telemetry().focused_rack, RackId::from_const(3));
    let midi = drain_midi(&engine);
    assert!(midi.iter().any(|ev| matches!(ev, MidiOutEvent::Start)));
    assert!(midi
        .iter()
        .any(|ev| matches!(ev, MidiOutEvent::SongPositionPointer { .. })));

    for _ in 0..6 {
        process_one(&mut engine)?;
    }
    assert!(engine.seq.global_tick > 0);

    run_cmds(&mut engine, &[RtCommand::Continue])?;
    assert!(drain_midi(&engine)
        .iter()
        .any(|ev| matches!(ev, MidiOutEvent::Continue)));

    run_cmds(&mut engine, &[RtCommand::Stop])?;
    assert!(!engine.seq.playing);
    assert_eq!(engine.seq.global_tick, 0);

    run_cmds(&mut engine, &[RtCommand::SetSongPosition { beats_16th: 8 }])?;
    assert_eq!(engine.seq.global_tick, 8 * 240);
    run_cmds(&mut engine, &[RtCommand::Play])?;
    assert!(engine.seq.playing);

    // NaN/Inf/out-of-range command sanitization stays strictly finite.
    run_cmds(
        &mut engine,
        &[
            RtCommand::SetBpmX100(1),
            RtCommand::SetTrackGain {
                rack: r0,
                track: t0,
                gain: f32::NAN,
            },
            RtCommand::SetTrackPan {
                rack: r0,
                track: t0,
                pan: 99.0,
            },
            RtCommand::SetTrackSends {
                rack: r0,
                track: t0,
                send_a: 9.0,
                send_b: -3.0,
            },
            RtCommand::SetTrackChokeGroup {
                rack: r0,
                track: t0,
                group: 250,
            },
            RtCommand::SetTrackOutputRoute {
                rack: r0,
                track: t0,
                route: OutputRoute::Out34,
            },
            RtCommand::SetTrackEnv {
                rack: r0,
                track: t0,
                params: AhdsrParams::new(12, 4, 32, 0.5, 64),
            },
            RtCommand::SetTrackFilter {
                rack: r0,
                track: t0,
                mode: SvfMode::HighPass,
                cutoff_hz: f32::INFINITY,
                resonance: 4.0,
            },
            RtCommand::SetTrackPlaybackMode {
                rack: r0,
                track: t0,
                mode: PlaybackMode::Loop,
            },
            RtCommand::SetTrackPitch {
                rack: r0,
                track: t0,
                semitones: 99.0,
                fine_cents: -200.0,
            },
            RtCommand::SetTrackSampleSlot {
                rack: r0,
                track: t0,
                sample_slot: Some(0),
            },
            RtCommand::SetTrackRegion {
                rack: r0,
                track: t0,
                region: SliceRegion::new(0, 128, 16),
            },
            RtCommand::SetTrackSamplerQuality {
                rack: r0,
                track: t0,
                quality: SamplerQuality::Sinc16,
            },
            RtCommand::SetTrackStretch {
                rack: r0,
                track: t0,
                mode: StretchMode::Wsola,
                ratio: 99.0,
            },
            RtCommand::SetTrackTouchStrip {
                rack: r0,
                track: t0,
                value: 4.0,
            },
        ],
    )?;
    let cfg = *engine.track_config(r0, t0);
    assert_eq!(cfg.gain, 0.0);
    assert_eq!(cfg.pan, 1.0);
    assert_eq!(cfg.send_a, 1.0);
    assert_eq!(cfg.send_b, 0.0);
    assert_eq!(cfg.choke_group, 8);
    assert_eq!(engine.router.route(r0, t0), OutputRoute::Out34);
    assert_eq!(cfg.filter_mode, SvfMode::HighPass);
    assert!((cfg.filter_cutoff_hz - 20.0).abs() < 1e-4);
    assert!((cfg.filter_resonance - 0.98).abs() < 1e-4);
    assert_eq!(cfg.pitch_semitones, 48.0);
    assert_eq!(cfg.fine_cents, -100.0);
    assert_eq!(cfg.sampler_quality, SamplerQuality::Sinc16);
    assert_eq!(cfg.stretch_mode, StretchMode::Wsola);
    assert_eq!(cfg.time_stretch_ratio, 4.0);

    // Rack mix/mute/solo/sends, buses, master/cue gains, BPM report.
    run_cmds(
        &mut engine,
        &[
            RtCommand::SetRackGain {
                rack: r0,
                gain: 0.75,
            },
            RtCommand::SetRackPan {
                rack: r0,
                pan: -0.5,
            },
            RtCommand::SetRackSends {
                rack: r0,
                send_a: 0.4,
                send_b: 0.2,
            },
            RtCommand::SetRackMute {
                rack: r0,
                muted: true,
            },
            RtCommand::SetRackSolo {
                rack: r0,
                solo: true,
            },
            RtCommand::SetSendReturnGain {
                bus: SendBusId::from_const(0),
                gain: 0.8,
            },
            RtCommand::SetSendReturnGain {
                bus: SendBusId::from_const(1),
                gain: 0.6,
            },
            RtCommand::SetSendReturnGain {
                bus: SendBusId::from_const(3),
                gain: 0.5,
            },
            RtCommand::SetMasterGain { gain: 0.9 },
            RtCommand::SetCueGain { gain: 0.7 },
            RtCommand::SetCueMixGain { gain: 0.5 },
            RtCommand::SetDetectedInputBpm(Some(127.5)),
            RtCommand::SetFocusedRack(r0),
        ],
    )?;
    assert!((engine.rack_config(r0).gain - 0.75).abs() < 1e-4);
    assert!((engine.rack_config(r0).pan + 0.5).abs() < 1e-4);
    assert!((engine.rack_config(r0).send_a - 0.4).abs() < 1e-4);
    assert!((engine.cue_mix_gain() - 0.5).abs() < 1e-4);
    assert_eq!(engine.last_telemetry().detected_input_bpm, Some(127.5));
    // Solo overrides mute while active; clearing solo restores mute gating.
    assert!(engine.seq.is_rack_audible(r0));
    assert!(!engine.seq.is_rack_audible(RackId::from_const(1)));
    run_cmds(
        &mut engine,
        &[
            RtCommand::SetRackSolo {
                rack: r0,
                solo: false,
            },
            RtCommand::SetRackMute {
                rack: r0,
                muted: false,
            },
            RtCommand::SetDetectedInputBpm(Some(f32::NAN)),
            RtCommand::SetDetectedInputBpm(None),
        ],
    )?;
    assert_eq!(engine.last_telemetry().detected_input_bpm, None);
    assert!(engine.seq.is_rack_audible(RackId::from_const(1)));

    // Live sampler arm/start/overdub/stop transitions.
    run_cmds(
        &mut engine,
        &[
            RtCommand::SetLiveSamplerSource(LiveSamplerSource::MasterResample),
            RtCommand::ArmLiveSamplerThreshold {
                threshold: 0.001,
                target_frames: Some(512),
            },
        ],
    )?;
    assert_eq!(
        engine.live_sampler.state(),
        LiveSamplerState::ArmedThreshold
    );
    run_cmds(
        &mut engine,
        &[RtCommand::ArmLiveSamplerQuantized {
            target_frames: None,
        }],
    )?;
    assert_eq!(
        engine.live_sampler.state(),
        LiveSamplerState::ArmedQuantized
    );
    run_cmds(
        &mut engine,
        &[RtCommand::StartLiveSamplerNow {
            target_frames: Some(128),
        }],
    )?;
    assert_eq!(engine.live_sampler.state(), LiveSamplerState::Recording);
    run_cmds(
        &mut engine,
        &[
            RtCommand::StopLiveSampler,
            RtCommand::StartLiveSamplerOverdub,
            RtCommand::StopLiveSampler,
        ],
    )?;
    assert_eq!(engine.live_sampler.state(), LiveSamplerState::Idle);

    // Panic / GlobalPanic reset transport and increment panic counter.
    run_cmds(
        &mut engine,
        &[RtCommand::Play, RtCommand::Panic, RtCommand::GlobalPanic],
    )?;
    assert!(!engine.seq.playing);
    assert_eq!(engine.global_panic_count(), 1);
    let midi = drain_midi(&engine);
    assert!(midi.iter().any(|ev| matches!(ev, MidiOutEvent::Stop)));
    Ok(())
}

#[test]
fn engine_voice_sequencer_arranger_and_mod_commands() -> Result<(), String> {
    let mut engine = AudioEngine::new();
    let r0 = RackId::from_const(0);
    let t0 = TrackId::from_const(0);
    let t1 = TrackId::from_const(1);
    let slot = engine
        .load_track_sample_mono(r0, t0, &sine(2_048, 220.0))
        .test("load track sample")?;
    assert_eq!(slot, 0);

    // Trigger/Release voice and Scratch touch controls.
    run_cmds(
        &mut engine,
        &[
            RtCommand::SetTrackSampleSlot {
                rack: r0,
                track: t0,
                sample_slot: Some(slot),
            },
            RtCommand::SetTrackGain {
                rack: r0,
                track: t0,
                gain: 1.0,
            },
            RtCommand::SetTrackPan {
                rack: r0,
                track: t0,
                pan: 0.0,
            },
            RtCommand::TriggerTrack {
                rack: r0,
                track: t0,
                velocity: 110,
                pitch_semitones: 0,
                sample_offset: 0,
            },
        ],
    )?;
    assert!(
        engine.last_telemetry().active_voices > 0,
        "trigger must allocate a voice"
    );
    assert!(peak(&engine.last_output().main_l) > 0.0001);
    let midi = drain_midi(&engine);
    assert!(midi
        .iter()
        .any(|ev| matches!(ev, MidiOutEvent::NoteOn { .. })));

    run_cmds(
        &mut engine,
        &[
            RtCommand::ScratchTouchDown {
                rack: r0,
                track: t0,
                norm_pos: 0.25,
            },
            RtCommand::ScratchTouchMove {
                rack: r0,
                track: t0,
                norm_pos: 0.35,
            },
            RtCommand::ScratchTouchRelease {
                rack: r0,
                track: t0,
            },
            RtCommand::ReleaseTrack {
                rack: r0,
                track: t0,
            },
        ],
    )?;
    assert!(drain_midi(&engine)
        .iter()
        .any(|ev| matches!(ev, MidiOutEvent::NoteOff { .. })));

    // Live LFO, aftertouch, mod matrix, and explicit mod sources.
    run_cmds(
        &mut engine,
        &[
            RtCommand::SetTrackLfo {
                rack: r0,
                track: t0,
                lfo_index: 0,
                shape: LfoShape::Triangle,
                mode: LfoMode::Trigger,
                rate_hz: 4.0,
                tempo_sync: true,
                beats_per_cycle: 1.0,
            },
            RtCommand::SetTrackAftertouch {
                rack: r0,
                track: t0,
                pressure: 0.6,
            },
            RtCommand::SetModSlot {
                rack: r0,
                track: t0,
                slot_idx: 0,
                source: ModSource::Lfo1,
                dest: ModDest::Cutoff,
                depth: 0.5,
                enabled: true,
            },
            RtCommand::SetTrackModSources {
                rack: r0,
                track: t0,
                inputs: ModSourcesInput::from_array([
                    0.5, -0.25, 0.75, 1.0, 0.2, 0.3, 0.4, 0.0, 0.0, 0.0,
                ]),
            },
        ],
    )?;
    let eval = engine.last_mod_eval(r0, t0);
    assert!(is_strictly_clean(eval.cutoff));
    let mods = engine.mod_matrix.total_active_slots();
    assert!(mods >= 1);
    run_cmds(
        &mut engine,
        &[RtCommand::ClearModSlot {
            rack: r0,
            track: t0,
            slot_idx: 0,
        }],
    )?;
    assert_eq!(engine.mod_matrix.total_active_slots(), 0);

    // Pattern editing commands + Euclidean + rotate + swing + length + queue launch.
    run_cmds(
        &mut engine,
        &[
            RtCommand::SetBpmX100(12_000),
            RtCommand::SetStepEvent {
                rack: r0,
                track: t0,
                step: StepIdx::from_const(0),
                event: StepEvent::trigger(100),
            },
            RtCommand::SetStepEvent {
                rack: r0,
                track: t0,
                step: StepIdx::from_const(2),
                event: StepEvent::tie(),
            },
            RtCommand::ToggleStep {
                rack: r0,
                track: t0,
                step: StepIdx::from_const(4),
            },
            RtCommand::ApplyEuclidean {
                rack: r0,
                track: t0,
                pulses: 5,
                rotation: 1,
            },
            RtCommand::RotatePatternSteps {
                rack: r0,
                track: t0,
                delta: 2,
            },
            RtCommand::SetPatternLength {
                rack: r0,
                track: t0,
                length_steps: 16,
            },
            RtCommand::SetPatternSwing {
                rack: r0,
                track: t0,
                swing_pct: 60,
            },
            RtCommand::SetFillActive(true),
            RtCommand::QueuePatternLaunch {
                scope: PatternLaunchScope::Rack(r0),
                pattern: PatternId::from_const(1),
                quantize: LaunchQuantize::Immediate,
            },
            RtCommand::SetScale {
                kind: ScaleKind::Major,
                root: 2,
                octave_shift: 1,
                chord: ChordType::Triad,
                inversion: 1,
            },
        ],
    )?;
    let pat = engine.pattern_data_for(r0, t0, PatternId::ZERO);
    assert_eq!(pat.length_steps, 16);
    assert_eq!(pat.swing_pct, 60);
    assert!(pat.active_steps_mask() != 0);
    assert!(engine.seq.fill_active);
    assert_eq!(engine.seq.track(r0, t0).pattern_index, 1);

    run_cmds(
        &mut engine,
        &[
            RtCommand::TriggerScalePad {
                rack: r0,
                track: t0,
                pad_index: 0,
                velocity: 96,
            },
            RtCommand::SetPatternLength {
                rack: r0,
                track: t0,
                length_steps: 12,
            },
            RtCommand::SetTrackSolo {
                rack: r0,
                track: t0,
                solo: true,
            },
            RtCommand::SetTrackSolo {
                rack: r0,
                track: t0,
                solo: false,
            },
            RtCommand::SetTrackMute {
                rack: r0,
                track: t0,
                muted: true,
            },
            RtCommand::SetTrackMute {
                rack: r0,
                track: t0,
                muted: false,
            },
        ],
    )?;

    // Live recording + recorded arm mute latch stage/commit and cancel.
    run_cmds(
        &mut engine,
        &[
            RtCommand::SetLiveRecQuantize(RecordQuantize::Sixteenth),
            RtCommand::SetLiveRecPreCount(2),
            RtCommand::SetLiveRecEraseHeld(true),
            RtCommand::SetLiveRecEraseHeld(false),
            RtCommand::SetLiveRecArmed(true),
            RtCommand::RecordPadHit {
                rack: r0,
                track: t1,
                velocity: 90,
                pitch_semitones: 1,
            },
            RtCommand::SetLiveRecArmed(false),
            RtCommand::ArmMuteLatch { armed: true },
            RtCommand::StageRackMute { rack: r0 },
            RtCommand::StageTrackMute {
                rack: r0,
                track: t1,
            },
        ],
    )?;
    assert!(engine.seq.arm_mute.armed);
    assert!(engine.seq.arm_mute.is_rack_staged(r0));
    assert!(engine.seq.arm_mute.is_track_staged(r0, t1));
    run_cmds(&mut engine, &[RtCommand::ArmMuteLatch { armed: false }])?;
    assert!(!engine.seq.arm_mute.armed);

    run_cmds(
        &mut engine,
        &[
            RtCommand::ArmMuteLatch { armed: true },
            RtCommand::StageRackMute { rack: r0 },
            RtCommand::StageTrackMute {
                rack: r0,
                track: t1,
            },
            RtCommand::CommitArmMuteNow,
        ],
    )?;
    assert!(!engine.seq.arm_mute.armed);
    assert!(!engine.seq.is_rack_audible(r0));
    assert!(!engine.seq.is_track_audible(r0, t1));
    // Restore audible state.
    run_cmds(
        &mut engine,
        &[
            RtCommand::SetRackMute {
                rack: r0,
                muted: false,
            },
            RtCommand::SetRackSolo {
                rack: r0,
                solo: false,
            },
            RtCommand::SetTrackMute {
                rack: r0,
                track: t1,
                muted: false,
            },
        ],
    )?;

    // Song arranger commands cleanly start, loop, and stop.
    run_cmds(
        &mut engine,
        &[
            RtCommand::StartSongFromSection(0),
            RtCommand::SetArrangerLoop(true),
            RtCommand::StopSong,
        ],
    )?;
    assert!(!engine.seq.playing);
    Ok(())
}

#[test]
fn engine_fx_sidechain_prophet6_and_clap_command_surface() -> Result<(), String> {
    let mut engine = AudioEngine::new();
    let r0 = RackId::from_const(0);
    let t0 = TrackId::from_const(0);
    let t_track = target_track(r0, t0, 0)?;
    let t_track_b = target_track(r0, t0, 1)?;
    let t_rack = FxSlotTarget::RackBus {
        rack: r0,
        slot: FxSlotId::from_const(0),
    };
    let t_send = FxSlotTarget::SendBus {
        bus: SendBusId::from_const(0),
        slot: FxSlotId::from_const(0),
    };
    let t_master = FxSlotTarget::Master {
        slot: FxSlotId::from_const(0),
    };

    // Assign Stock + Studio FX across all bus/track targets and exercise all parameter controls.
    run_cmds(
        &mut engine,
        &[
            RtCommand::AssignFx {
                target: t_track,
                kind: StockFxKind::Filter,
            },
            RtCommand::AssignFx {
                target: t_track_b,
                kind: StockFxKind::Delay,
            },
            RtCommand::AssignStudioFx {
                target: t_rack,
                kind: StudioFxKind::Eq,
            },
            RtCommand::AssignStudioFx {
                target: t_send,
                kind: StudioFxKind::Compressor,
            },
            RtCommand::AssignStudioFx {
                target: t_master,
                kind: StudioFxKind::Compressor,
            },
            RtCommand::SetFxParams {
                target: t_track,
                params: FxParams::new([0.2, 0.3, 0.4, 0.5, 0.6, 0.7]),
            },
            RtCommand::SetFxTempoSync {
                target: t_track_b,
                enabled: true,
                division: TempoDivision::Quarter,
            },
            RtCommand::SetFxDelayMode {
                target: t_track_b,
                mode: DelayMode::Tape,
            },
            RtCommand::SetFxCompLookaheadMs {
                target: t_master,
                lookahead_ms: 1.5,
            },
            RtCommand::SetFxBypass {
                target: t_track,
                bypassed: true,
            },
        ],
    )?;
    assert!(matches!(
        engine.fx_slot_kind(t_track),
        Some(FxSlotKind::Stock(StockFxKind::Filter))
    ));
    assert!(matches!(
        engine.fx_slot_kind(t_rack),
        Some(FxSlotKind::Studio(StudioFxKind::Eq))
    ));
    assert_eq!(
        engine.track_fx.slot_params(r0, t0, 0).map(|p| p.0[0]),
        Some(0.2)
    );
    assert_eq!(engine.track_fx.slot_bypassed(r0, t0, 0), Some(true));
    assert!(matches!(
        engine.bus_fx_kind(t_track_b),
        Some(StockFxKind::Delay)
    ));
    assert!(engine.track_fx.slot_has_4s_delay_buffer(r0, t0, 1));
    assert!(engine.active_fx_count() >= 3);

    run_cmds(
        &mut engine,
        &[
            RtCommand::SetFxBypass {
                target: t_track,
                bypassed: false,
            },
            RtCommand::SwapTrackFxSlots {
                rack: r0,
                track: t0,
                slot_a: 0,
                slot_b: 1,
            },
        ],
    )?;
    assert!(matches!(
        engine.fx_slot_kind(t_track),
        Some(FxSlotKind::Stock(StockFxKind::Delay))
    ));
    assert!(matches!(
        engine.fx_slot_kind(t_track_b),
        Some(FxSlotKind::Stock(StockFxKind::Filter))
    ));

    run_cmds(
        &mut engine,
        &[
            RtCommand::RemoveFx { target: t_track },
            RtCommand::RemoveFx { target: t_master },
        ],
    )?;
    assert!(engine.fx_slot_kind(t_track).is_none());
    assert!(engine.fx_slot_kind(t_master).is_none());

    // CLAP control commands without a loaded plugin must be safe no-ops.
    run_cmds(
        &mut engine,
        &[
            RtCommand::SetClapParam {
                target: t_rack,
                knob: 0,
                value: 0.5,
            },
            RtCommand::SetClapParams {
                target: t_rack,
                values: [0.1, 0.2, 0.3, 0.4, 0.5, 0.6],
            },
            RtCommand::SetClapBypass {
                target: t_rack,
                bypassed: true,
            },
            RtCommand::SetClapInstrumentParam {
                rack: r0,
                track: t0,
                knob: 2,
                value: 0.25,
            },
            RtCommand::SetClapInstrumentBypass {
                rack: r0,
                track: t0,
                bypassed: false,
            },
        ],
    )?;

    // Sidechain connect/cycle-rejection/disconnect via direct API and RtCommand.
    let node_a = SidechainNode::Track {
        rack: r0,
        track: t0,
    };
    let node_b = SidechainNode::Track {
        rack: r0,
        track: TrackId::from_const(1),
    };
    engine
        .connect_sidechain(node_a, node_b)
        .test("connect sidechain")?;
    let cycle_err = engine.connect_sidechain(node_b, node_a);
    assert!(cycle_err.is_err(), "reverse sidechain must form a cycle");
    run_cmds(
        &mut engine,
        &[
            RtCommand::DisconnectSidechain {
                src: node_a,
                dst: node_b,
            },
            RtCommand::ConnectSidechain {
                src: node_a,
                dst: node_b,
            },
        ],
    )?;
    assert!(engine.sidechain_graph().has_edge(node_a, node_b));
    run_cmds(
        &mut engine,
        &[RtCommand::DisconnectSidechain {
            src: node_a,
            dst: node_b,
        }],
    )?;
    assert!(!engine.sidechain_graph().has_edge(node_a, node_b));

    // Prophet-6 exclusive ownership, drive, bypass, and live ping calibration.
    run_cmds(
        &mut engine,
        &[
            RtCommand::ClaimProphet6(Prophet6Owner::Master),
            RtCommand::SetProphet6Drive(0.5),
            RtCommand::SetProphet6Bypass(true),
            RtCommand::StartProphet6PingCal,
        ],
    )?;
    assert_eq!(engine.prophet6.owner(), Prophet6Owner::Master);
    assert!(engine.prophet6.pin133_locked_zero());
    assert!(engine.prophet6.is_bypassed());
    assert!((engine.prophet6.drive_gain() - 1.75).abs() < 1e-4);
    let silent = [0.0f32; 64];
    for _ in 0..8 {
        #[cfg(feature = "rt-audit")]
        rt_audit::reset_rt_alloc_count();
        let out = engine.process_block_io(&silent, &silent, &silent, &silent);
        #[cfg(feature = "rt-audit")]
        {
            let allocs = rt_audit::rt_alloc_count();
            if allocs != 0 {
                return Err(format!("RT allocation violation during ping IO: {allocs}"));
            }
        }
        assert_block_clean(out)?;
    }
    assert!(
        engine.prophet6.last_ping().is_some(),
        "8 blocks must complete live ping calibration"
    );
    run_cmds(
        &mut engine,
        &[
            RtCommand::ClaimProphet6(Prophet6Owner::Rack(r0)),
            RtCommand::ClaimProphet6(Prophet6Owner::Track(r0, t0)),
            RtCommand::SetProphet6Bypass(false),
            RtCommand::ReleaseProphet6,
        ],
    )?;
    assert_eq!(engine.prophet6.owner(), Prophet6Owner::None);
    assert_eq!(engine.prophet6.active_count(), 0);

    // XY FX multi-mode params survive next block cleanly.
    let xy = XyFxParams {
        mode: XyFxMode::Delay,
        x: 0.7,
        y: 0.2,
        touch: true,
        mix: 0.5,
        ..XyFxParams::default()
    };
    run_cmds(&mut engine, &[RtCommand::SetXyFx(xy)])?;
    assert_eq!(engine.xy_fx_params.mode, XyFxMode::Delay);
    assert!(engine.xy_fx_params.active());
    Ok(())
}

fn make_temp_dir(tag: &str) -> Result<PathBuf, String> {
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("sp16_w4_audio_{tag}_{}_{seq}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).map_err(|e| format!("create temp dir: {e}"))?;
    Ok(dir)
}

fn assert_wav_file(path: &PathBuf) -> Result<(), String> {
    let raw = fs::read(path).map_err(|e| format!("read wav {path:?}: {e}"))?;
    if raw.len() <= 44 {
        return Err(format!("wav too small: {path:?} ({} bytes)", raw.len()));
    }
    if !raw.starts_with(b"RIFF") {
        return Err(format!("missing RIFF header: {path:?}"));
    }
    Ok(())
}

#[test]
fn engine_offline_render_modes_tails_and_edge_configs() -> Result<(), String> {
    let dir = make_temp_dir("offline")?;
    let mut engine = AudioEngine::new();
    let r0 = RackId::from_const(0);
    let t0 = TrackId::from_const(0);
    let _slot = engine
        .load_track_sample_mono(r0, t0, &sine(4_096, 330.0))
        .test("load offline sample")?;
    engine.seq.set_bpm_x100(24_000);
    engine.set_pattern_data_for(r0, t0, PatternId::from_const(0), {
        let mut pattern = sp16_seq::PatternData::new();
        for step in 0..16u8 {
            pattern.set_step(StepIdx::from_const(step), StepEvent::trigger(110));
        }
        pattern.set_length_steps(16);
        pattern
    });

    // 1. MasterMix PCM16 TPDF + normalize + Leave tail with zero-bar fallback.
    let mut cfg = OfflineRenderConfig {
        mode: OfflineRenderMode::MasterMix,
        bit_depth: OfflineWavBitDepth::Pcm16Tpdf,
        tail_mode: RenderTailMode::Leave {
            max_tail_seconds: 0.05,
            silence_threshold_db: -80.0,
        },
        normalize: true,
        bars: 0,
        sample_rate: 8_000,
        output_dir: dir.join("mix"),
        base_name: "pr16mix".to_owned(),
    };
    let mut progress_seen = false;
    let report = render_offline(&mut engine, &cfg, |p| {
        if p > 0.0 {
            progress_seen = true;
        }
    })
    .test("render master mix")?;
    assert_eq!(report.output_paths.len(), 1);
    assert!(report.frames_rendered > 0);
    assert!(report.master_peak > 0.05 && report.master_peak <= 0.97);
    assert!(progress_seen);
    assert_wav_file(&report.output_paths[0])?;
    let decoded = sp16_audio::decode_audio_file(&report.output_paths[0])
        .test("decode rendered master wav")?;
    assert_eq!(decoded.original_sample_rate, 8_000);
    assert!(decoded.resampled);

    // 2. PerRackStems with 2 selected racks + Wrap tail + Float32 + zero sample rate fallback.
    cfg.mode = OfflineRenderMode::PerRackStems(0b0001_0001);
    cfg.bit_depth = OfflineWavBitDepth::Float32;
    cfg.tail_mode = RenderTailMode::Wrap;
    cfg.normalize = false;
    cfg.bars = 1;
    cfg.sample_rate = 0;
    cfg.output_dir = dir.join("racks");
    cfg.base_name = "stems".to_owned();
    let report = render_offline(&mut engine, &cfg, |_| {}).test("render rack stems")?;
    assert_eq!(report.output_paths.len(), 2);
    for path in &report.output_paths {
        assert_wav_file(path)?;
    }

    // 3. PerRackStems(mask=0) falls back to one master WAV.
    cfg.mode = OfflineRenderMode::PerRackStems(0);
    cfg.bit_depth = OfflineWavBitDepth::Pcm24;
    cfg.tail_mode = RenderTailMode::Cut;
    cfg.output_dir = dir.join("racks_empty");
    cfg.base_name = "empty".to_owned();
    let report = render_offline(&mut engine, &cfg, |_| {}).test("render empty rack stems")?;
    assert_eq!(report.output_paths.len(), 1);
    assert_wav_file(&report.output_paths[0])?;

    // 4. PerTrackStems selects matching tracks and mask=0 falls back to master.
    cfg.mode = OfflineRenderMode::PerTrackStems {
        rack: 0,
        track_mask: 0b11,
    };
    cfg.output_dir = dir.join("tracks");
    cfg.base_name = "trk".to_owned();
    let report = render_offline(&mut engine, &cfg, |_| {}).test("render track stems")?;
    assert_eq!(report.output_paths.len(), 2);
    for path in &report.output_paths {
        assert_wav_file(path)?;
    }

    cfg.mode = OfflineRenderMode::PerTrackStems {
        rack: 0,
        track_mask: 0,
    };
    cfg.output_dir = dir.join("tracks_empty");
    cfg.base_name = "trk0".to_owned();
    let report = render_offline(&mut engine, &cfg, |_| {}).test("render empty track stems")?;
    assert_eq!(report.output_paths.len(), 1);
    assert_wav_file(&report.output_paths[0])?;

    let _ = fs::remove_dir_all(&dir);
    Ok(())
}
