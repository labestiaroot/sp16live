//! Lock-free RT command and telemetry value types (`RtCommand`, `RtTelemetry`, `VuMeter`).
//!
//! All types are `Copy` and fixed-size so UI -> Audio and Audio -> UI rings
//! perform zero heap allocations on real-time paths (`INV-V3-13`).

use sp16_core::{
    FxSlotTarget, PatternId, RackId, SendBusId, StepIdx, TrackId, RACK_COUNT, TRACK_COUNT,
};
use sp16_dsp::{
    peak_abs, scrub_f32, AhdsrParams, FxParams, ModDest, ModSource, ModSourcesInput, PlaybackMode,
    SidechainNode, StockFxKind, StudioFxKind, SvfMode, BLOCK_FRAMES,
};
use sp16_seq::{LaunchQuantize, PatternLaunchScope};

use crate::governor::BudgetGovernorState;
use crate::prophet6::Prophet6Owner;
use crate::router::OutputRoute;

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
    /// Bitmask (`bit r`) of racks currently active (not gated by Muted-Rack Zero-Cost Gate).
    pub active_racks_mask: u16,
    /// Rolling EMA DSP utilization percentage (`0.0..=100.0`).
    pub dsp_load_pct: f32,
    /// Total XRUN blocks observed (`elapsed_us > 1,451.25 us`).
    pub xrun_count: u32,
    /// Current [`DspBudgetGovernor`] state (`Nominal | Warn | Guard`).
    pub budget_state: BudgetGovernorState,
    /// Total 64-frame audio blocks processed since engine reset.
    pub blocks_processed: u64,
    /// Cumulative rack-blocks actually processed (excludes zero-cost gated muted racks).
    pub racks_processed_blocks: u64,
    /// Most recent 32-bin Hann-windowed FFT spectrum snapshot from `StudioEqFx`.
    pub last_eq_spectrum: [f32; 32],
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
            dsp_load_pct: 0.0,
            xrun_count: 0,
            budget_state: BudgetGovernorState::Nominal,
            blocks_processed: 0,
            racks_processed_blocks: 0,
            last_eq_spectrum: [0.0; 32],
        }
    }
}

/// Lock-free UI/Model -> Audio RT command message (`Copy`, zero heap).
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum RtCommand {
    // Transport & global timing
    Play,
    Stop,
    SetBpmX100(u32),
    Panic,
    /// Global Panic (`SHIFT + STOP`): 16-sample anti-click fade on all voices and full
    /// reset of queued triggers, launches, and Arm Mute Latch without reallocating.
    GlobalPanic,
    SetFocusedRack(RackId),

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

    // Unified FX assignment (Stock + Studio), parameters, bypass, removal & clickless slot swap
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

    // Exclusive Prophet-6 AFS Arbitration (`WF-16`, `ERR-11`)
    ClaimProphet6(Prophet6Owner),
    ReleaseProphet6,
    SetProphet6Bypass(bool),

    // Global Send/Master/Cue levels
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

    // Sequencer grid & Arm Mute Latch controls
    ToggleStep {
        rack: RackId,
        track: TrackId,
        step: StepIdx,
    },
    SetPatternLength {
        rack: RackId,
        track: TrackId,
        length_steps: u8,
    },
    QueuePatternLaunch {
        scope: PatternLaunchScope,
        pattern: PatternId,
        quantize: LaunchQuantize,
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
}
