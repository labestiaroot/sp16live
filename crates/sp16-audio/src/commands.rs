//! Lock-free RT command, MIDI output, and telemetry value types (`RtCommand`, `MidiOutEvent`,
//! `RtTelemetry`, `VuMeter`).
//!
//! All types are `Copy` and fixed-size so UI -> Audio and Audio -> UI rings
//! perform zero heap allocations on real-time paths (`INV-V3-13`).

use sp16_core::{
    FxSlotTarget, PatternId, RackId, SendBusId, StepIdx, TrackId, XyFxParams, RACK_COUNT,
    TRACK_COUNT,
};
use sp16_dsp::{
    peak_abs, scrub_f32, AhdsrParams, DelayMode, FxParams, FxVisualSnapshot, LfoMode, LfoShape,
    ModDest, ModSource, ModSourcesInput, PlaybackMode, SamplerQuality, SidechainNode, StockFxKind,
    StudioFxKind, SvfMode, TempoDivision, BLOCK_FRAMES,
};
use sp16_seq::{
    ChordType, LaunchQuantize, PatternLaunchScope, RecordQuantize, ScaleKind, StepEvent,
};

use crate::governor::BudgetGovernorState;
use crate::live_sampler::{LiveSamplerSource, LiveSamplerState};
use crate::prophet6::Prophet6Owner;
use crate::router::OutputRoute;
use crate::voice::{SliceRegion, StretchMode};

/// Lock-free RT MIDI output event emitted by `AudioEngine` onto `midi_out_ring`
/// (DIN + USB-B RawMIDI on Core 2).
#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
pub enum MidiOutEvent {
    NoteOn {
        channel: u8,
        note: u8,
        velocity: u8,
        sample_offset: u16,
    },
    NoteOff {
        channel: u8,
        note: u8,
        sample_offset: u16,
    },
    ControlChange {
        channel: u8,
        cc: u8,
        value: u8,
        sample_offset: u16,
    },
    /// 24 PPQN MIDI Clock pulse (`0xF8`).
    Clock { sample_offset: u16 },
    /// MIDI Transport Start (`0xFA`).
    Start,
    /// MIDI Transport Continue (`0xFB`).
    Continue,
    /// MIDI Transport Stop (`0xFC`).
    Stop,
    /// MIDI Song Position Pointer (`0xF2`, 14-bit count of 16th-note MIDI beats).
    SongPositionPointer { beats_16th: u16 },
    /// MIDI Song Position (`0xF2`, 14-bit count of 16th-note MIDI beats).
    SongPosition { beats16: u16 },
    /// NRPN as 4 CCs.
    Nrpn { channel: u8, param: u16, value: u16 },
    /// Bank select + program change.
    BankProgram {
        channel: u8,
        bank_msb: u8,
        bank_lsb: u8,
        program: u8,
    },
}

/// Stereo RMS and peak amplitude meter computed over a 64-frame audio block.
#[derive(Copy, Clone, PartialEq, Debug, Default)]
pub struct VuMeter {
    pub rms_l: f32,
    pub rms_r: f32,
    pub peak_l: f32,
    pub peak_r: f32,
}

impl VuMeter {
    pub const SILENT: Self = Self {
        rms_l: 0.0,
        rms_r: 0.0,
        peak_l: 0.0,
        peak_r: 0.0,
    };

    /// Compute NaN-safe stereo RMS and Peak values from a 64-frame stereo block.
    #[inline]
    pub fn from_stereo_block(left: &[f32; BLOCK_FRAMES], right: &[f32; BLOCK_FRAMES]) -> Self {
        let peak_l = scrub_f32(peak_abs(left));
        let peak_r = scrub_f32(peak_abs(right));

        let mut sum_sq_l = 0.0f32;
        let mut sum_sq_r = 0.0f32;
        for i in 0..BLOCK_FRAMES {
            let l = scrub_f32(left[i]);
            let r = scrub_f32(right[i]);
            sum_sq_l += l * l;
            sum_sq_r += r * r;
        }
        let inv_n = 1.0 / (BLOCK_FRAMES as f32);
        let rms_l = scrub_f32((sum_sq_l * inv_n).sqrt());
        let rms_r = scrub_f32((sum_sq_r * inv_n).sqrt());

        Self {
            rms_l,
            rms_r,
            peak_l,
            peak_r,
        }
    }

    #[inline]
    pub fn max_peak(self) -> f32 {
        if self.peak_l >= self.peak_r {
            self.peak_l
        } else {
            self.peak_r
        }
    }
}

/// Fixed-size RT telemetry snapshot emitted by the Audio RT thread to UI/Model.
#[derive(Copy, Clone, Debug)]
pub struct RtTelemetry {
    /// Currently focused rack whose 16 track meters populate `active_rack_track_vu`.
    pub focused_rack: RackId,
    /// Stereo RMS/Peak VUs for all 16 concurrent Racks (`R01..R16`).
    pub rack_vu: [VuMeter; RACK_COUNT],
    /// Stereo RMS/Peak VUs for all 16 Tracks (`T01..T16`) of `focused_rack`.
    pub active_rack_track_vu: [VuMeter; TRACK_COUNT],
    /// Stereo RMS/Peak VU for the Master L/R output bus.
    pub master_vu: VuMeter,
    /// Number of currently active voices in the 64-voice global pool.
    pub active_voices: u16,
    /// Number of currently instantiated FX processors across Track/Rack/Send/Master.
    pub active_fx_count: u16,
    /// Bitmask (`bit r`) of racks currently active (awake; not sleeping in 2D Idle-Sleep / Zero-Cost Gate).
    pub active_racks_mask: u16,
    /// Bitmask (`bit r`) of racks that are genuinely non-audible (`!is_rack_audible(r)`)
    /// AND currently sleeping (`(active_racks_mask & (1 << r)) == 0`), used by UI `"MUTED 0% CPU"` / `"ZC"` badges.
    pub muted_zero_cost_mask: u16,
    /// Rolling EMA DSP utilization percentage (`0.0..=100.0`).
    pub dsp_load_pct: f32,
    /// Total XRUN blocks observed (`elapsed_us > 1,451.25 us`).
    pub xrun_count: u32,
    /// Current [`DspBudgetGovernor`] state (`Nominal | Warn | Guard`).
    pub budget_state: BudgetGovernorState,
    /// Total 64-frame audio blocks processed since engine reset.
    pub blocks_processed: u64,
    /// RT sequencer transport position in `960`-PPQ ticks (`0` on Stop/Start).
    pub global_tick: u64,
    /// Cumulative quantized pattern launches committed by the RT sequencer (`Bar`/`Beat`/`Immediate`).
    pub pattern_launches_committed: u32,
    /// Cumulative rack-blocks actually processed (excludes zero-cost gated muted racks).
    pub racks_processed_blocks: u64,
    /// Most recent 32-bin Hann-windowed FFT spectrum snapshot from `StudioEqFx`.
    pub last_eq_spectrum: [f32; 32],
    /// Live real-time [`FxVisualSnapshot`] captured from the currently focused FX slot.
    pub focused_fx_visual: FxVisualSnapshot,
    /// Most recent audio-in BPM estimate from `LiveSampler`'s `BpmDetector`.
    pub detected_input_bpm: Option<f32>,
    /// True while Live Recording is actively recording/overdubbing into patterns.
    pub live_rec_active: bool,
    /// Active Song Arranger section index when Arranger playback is running.
    pub arranger_section: Option<u8>,
    /// Current [`LiveSamplerState`] (`Idle`/`ArmedThreshold`/`ArmedQuantized`/`Recording`/`Overdubbing`).
    pub sampler_state: LiveSamplerState,
    /// Captured stereo frames currently stored in [`crate::LiveSampler`].
    pub sampler_captured_frames: u32,
}

impl Default for RtTelemetry {
    fn default() -> Self {
        Self {
            focused_rack: RackId::ZERO,
            rack_vu: [VuMeter::SILENT; RACK_COUNT],
            active_rack_track_vu: [VuMeter::SILENT; TRACK_COUNT],
            master_vu: VuMeter::SILENT,
            active_voices: 0,
            active_fx_count: 0,
            active_racks_mask: 0xFFFF,
            muted_zero_cost_mask: 0,
            dsp_load_pct: 0.0,
            xrun_count: 0,
            budget_state: BudgetGovernorState::Nominal,
            blocks_processed: 0,
            global_tick: 0,
            pattern_launches_committed: 0,
            racks_processed_blocks: 0,
            last_eq_spectrum: [0.0; 32],
            focused_fx_visual: FxVisualSnapshot::empty(),
            detected_input_bpm: None,
            live_rec_active: false,
            arranger_section: None,
            sampler_state: LiveSamplerState::Idle,
            sampler_captured_frames: 0,
        }
    }
}

/// Lock-free UI/Model -> Audio RT command message (`Copy`, zero heap).
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum RtCommand {
    // Transport & global timing
    Play,
    /// Resume transport without resetting `global_tick` (MIDI Continue `0xFB`).
    Continue,
    Stop,
    /// Seek RT sequencer to a MIDI Song Position Pointer (`16th-note` beat count).
    SetSongPosition {
        beats_16th: u16,
    },
    SetBpmX100(u32),
    Panic,
    /// Global Panic (`SHIFT + STOP`): 16-sample anti-click fade on all voices and full
    /// reset of queued triggers, launches, and Arm Mute Latch without reallocating.
    GlobalPanic,
    SetFocusedRack(RackId),
    SetFocusedFxTarget(FxSlotTarget),

    // Live pad / note triggering
    TriggerTrack {
        rack: RackId,
        track: TrackId,
        velocity: u8,
        pitch_semitones: i8,
        sample_offset: u16,
    },
    ReleaseTrack {
        rack: RackId,
        track: TrackId,
    },

    // Track mix, routing, voice & DSP params
    SetTrackGain {
        rack: RackId,
        track: TrackId,
        gain: f32,
    },
    SetTrackPan {
        rack: RackId,
        track: TrackId,
        pan: f32,
    },
    SetTrackMute {
        rack: RackId,
        track: TrackId,
        muted: bool,
    },
    SetTrackSolo {
        rack: RackId,
        track: TrackId,
        solo: bool,
    },
    SetTrackChokeGroup {
        rack: RackId,
        track: TrackId,
        group: u8,
    },
    SetTrackSends {
        rack: RackId,
        track: TrackId,
        send_a: f32,
        send_b: f32,
    },
    /// Configure global Send A/B tap point (`true` = post-fader, `false` = pre-fader).
    SetSendPrePost {
        send_a_post: bool,
        send_b_post: bool,
    },
    SetTrackOutputRoute {
        rack: RackId,
        track: TrackId,
        route: OutputRoute,
    },
    SetTrackEnv {
        rack: RackId,
        track: TrackId,
        params: AhdsrParams,
    },
    SetTrackFilter {
        rack: RackId,
        track: TrackId,
        mode: SvfMode,
        cutoff_hz: f32,
        resonance: f32,
    },
    SetTrackPlaybackMode {
        rack: RackId,
        track: TrackId,
        mode: PlaybackMode,
    },
    SetTrackPitch {
        rack: RackId,
        track: TrackId,
        semitones: f32,
        fine_cents: f32,
    },
    SetTrackSampleSlot {
        rack: RackId,
        track: TrackId,
        sample_slot: Option<u16>,
    },
    SetTrackRegion {
        rack: RackId,
        track: TrackId,
        region: SliceRegion,
    },
    SetTrackSamplerQuality {
        rack: RackId,
        track: TrackId,
        quality: SamplerQuality,
    },
    SetTrackStretch {
        rack: RackId,
        track: TrackId,
        mode: StretchMode,
        ratio: f32,
    },
    SetTrackLfo {
        rack: RackId,
        track: TrackId,
        lfo_index: u8,
        shape: LfoShape,
        mode: LfoMode,
        rate_hz: f32,
        tempo_sync: bool,
        beats_per_cycle: f32,
    },
    SetTrackTouchStrip {
        rack: RackId,
        track: TrackId,
        value: f32,
    },

    // Touch-strip vinyl ScratchScrubber controls
    ScratchTouchDown {
        rack: RackId,
        track: TrackId,
        norm_pos: f32,
    },
    ScratchTouchMove {
        rack: RackId,
        track: TrackId,
        norm_pos: f32,
    },
    ScratchTouchRelease {
        rack: RackId,
        track: TrackId,
    },

    // Rack mix & mute/solo
    SetRackGain {
        rack: RackId,
        gain: f32,
    },
    SetRackPan {
        rack: RackId,
        pan: f32,
    },
    SetRackMute {
        rack: RackId,
        muted: bool,
    },
    SetRackSolo {
        rack: RackId,
        solo: bool,
    },
    SetRackSends {
        rack: RackId,
        send_a: f32,
        send_b: f32,
    },

    // Unified FX assignment (Stock + Flagship + Studio), parameters, tempo sync, bypass, removal & swap
    AssignFx {
        target: FxSlotTarget,
        kind: StockFxKind,
    },
    AssignStudioFx {
        target: FxSlotTarget,
        kind: StudioFxKind,
    },
    SetFxParams {
        target: FxSlotTarget,
        params: FxParams,
    },
    SetFxTempoSync {
        target: FxSlotTarget,
        enabled: bool,
        division: TempoDivision,
    },
    SetFxDelayMode {
        target: FxSlotTarget,
        mode: DelayMode,
    },
    SetFxCompLookaheadMs {
        target: FxSlotTarget,
        lookahead_ms: f32,
    },
    SetFxBypass {
        target: FxSlotTarget,
        bypassed: bool,
    },
    RemoveFx {
        target: FxSlotTarget,
    },
    SwapTrackFxSlots {
        rack: RackId,
        track: TrackId,
        slot_a: u8,
        slot_b: u8,
    },

    // Live CLAP plugin RT parameter & bypass controls
    SetClapParam {
        target: FxSlotTarget,
        knob: u8,
        value: f32,
    },
    SetClapParams {
        target: FxSlotTarget,
        values: [f32; 6],
    },
    SetClapBypass {
        target: FxSlotTarget,
        bypassed: bool,
    },
    SetClapInstrumentParam {
        rack: RackId,
        track: TrackId,
        knob: u8,
        value: f32,
    },
    SetClapInstrumentBypass {
        rack: RackId,
        track: TrackId,
        bypassed: bool,
    },

    // Cycle-guarded Sidechain DAG mutations (`INV-V3-15`)
    ConnectSidechain {
        src: SidechainNode,
        dst: SidechainNode,
    },
    DisconnectSidechain {
        src: SidechainNode,
        dst: SidechainNode,
    },

    // 2D Modulation Matrix (`16x16x16`)
    SetModSlot {
        rack: RackId,
        track: TrackId,
        slot_idx: u8,
        source: ModSource,
        dest: ModDest,
        depth: f32,
        enabled: bool,
    },
    ClearModSlot {
        rack: RackId,
        track: TrackId,
        slot_idx: u8,
    },
    SetTrackModSources {
        rack: RackId,
        track: TrackId,
        inputs: ModSourcesInput,
    },
    /// Update live pad poly-pressure / aftertouch (`0.0..=1.0`) WITHOUT enabling
    /// `manual_override` (preserving live LFO1, LFO2, AHDSR, Velocity, and TouchStrip!).
    SetTrackAftertouch {
        rack: RackId,
        track: TrackId,
        pressure: f32,
    },

    // Exclusive Prophet-6 AFS Arbitration (`WF-16`, `ERR-11`) & Hardware Ping Calibration
    ClaimProphet6(Prophet6Owner),
    ReleaseProphet6,
    SetProphet6Bypass(bool),
    /// Physical Prophet-6 `DRIVE` pot (`0.0..=1.0` -> `1.0..=4.0` send gain into analog filter).
    SetProphet6Drive(f32),
    StartProphet6PingCal,

    // Global Send/Master/Cue levels & off-RT BPM report
    SetSendReturnGain {
        bus: SendBusId,
        gain: f32,
    },
    SetMasterGain {
        gain: f32,
    },
    SetCueGain {
        gain: f32,
    },
    /// Amount of Main Master mix routed into Headphones Cue bus (`0.0..=1.0`, default `1.0`).
    SetCueMixGain {
        gain: f32,
    },
    /// Report an off-RT computed BPM estimate from `OffRtBpmAnalyzer` into `RtTelemetry`.
    SetDetectedInputBpm(Option<f32>),

    // Sequencer grid, rich PatternData, Arranger, Scale/Chord, LiveRec & Arm Mute Latch
    ToggleStep {
        rack: RackId,
        track: TrackId,
        step: StepIdx,
    },
    SetStepEvent {
        rack: RackId,
        track: TrackId,
        step: StepIdx,
        event: StepEvent,
    },
    ApplyEuclidean {
        rack: RackId,
        track: TrackId,
        pulses: u8,
        rotation: u8,
    },
    RotatePatternSteps {
        rack: RackId,
        track: TrackId,
        delta: i8,
    },
    SetPatternLength {
        rack: RackId,
        track: TrackId,
        length_steps: u8,
    },
    SetPatternSwing {
        rack: RackId,
        track: TrackId,
        swing_pct: u8,
    },
    QueuePatternLaunch {
        scope: PatternLaunchScope,
        pattern: PatternId,
        quantize: LaunchQuantize,
    },
    SetFillActive(bool),
    StartSongFromSection(u8),
    StopSong,
    SetArrangerLoop(bool),
    SetScale {
        kind: ScaleKind,
        root: u8,
        octave_shift: i8,
        chord: ChordType,
        inversion: u8,
    },
    TriggerScalePad {
        rack: RackId,
        track: TrackId,
        pad_index: u8,
        velocity: u8,
    },
    SetLiveRecArmed(bool),
    SetLiveRecQuantize(RecordQuantize),
    SetLiveRecPreCount(u8),
    SetLiveRecEraseHeld(bool),
    RecordPadHit {
        rack: RackId,
        track: TrackId,
        velocity: u8,
        pitch_semitones: i8,
    },
    ArmMuteLatch {
        armed: bool,
    },
    StageRackMute {
        rack: RackId,
    },
    StageTrackMute {
        rack: RackId,
        track: TrackId,
    },
    CommitArmMuteNow,

    // LiveSampler (Line In / Master Resample / Overdub) RT controls
    SetLiveSamplerSource(LiveSamplerSource),
    ArmLiveSamplerThreshold {
        threshold: f32,
        target_frames: Option<u32>,
    },
    ArmLiveSamplerQuantized {
        target_frames: Option<u32>,
    },
    StartLiveSamplerNow {
        target_frames: Option<u32>,
    },
    StartLiveSamplerOverdub,
    StopLiveSampler,
    SetXyFx(XyFxParams),
}
